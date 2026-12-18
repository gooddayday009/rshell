//! Windows U 盘 16MB 无盘符隐藏分区（`\\?\Volume{GUID}\`）免 UAC 密钥槽读写、热插拔检测与分区初始化助手。
//!
//! 设计要点：
//! - 仅识别 `BusType == BusTypeUsb` 的 USB 物理磁盘，并强制排除 Windows 系统盘（防误操作硬边界）。
//! - 16MB FAT 隐藏分区在 GPT 下标记 `GPT_BASIC_DATA_ATTRIBUTE_NO_DRIVE_LETTER`（0x8000_0000_0000_0000），
//!   在 MBR 下移除全部盘符挂载点（`DeleteVolumeMountPointW`），在资源管理器“此电脑”中不可见，
//!   但内核 `fastfat.sys` 仍将其挂载于 `\\?\Volume{GUID}\`，普通非提权进程可直接通过 `std::fs` 读写，零 UAC 弹窗。
//! - 密钥槽格式（93 字节）：`b"\xffRSHELL-USB1\0"` (13B) + `slot_id` (16B) + `secret` (32B) + `sha256` (32B)。
//! - 所有密钥材料全程包裹于 `Zeroizing`，拔出或校验失败时不留明文残余。

use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};
#[cfg(any(windows, test))]
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
};
use uuid::Uuid;
use zeroize::Zeroizing;

#[cfg(windows)]
use ring::rand::{SecureRandom, SystemRandom};
#[cfg(windows)]
use std::{
    ffi::CStr,
    mem::{offset_of, size_of},
    os::windows::{
        ffi::{OsStrExt, OsStringExt},
        fs::OpenOptionsExt,
        io::AsRawHandle,
        process::CommandExt,
    },
    ptr,
    sync::Mutex,
    time::Duration,
};
#[cfg(windows)]
use windows_sys::Win32::{
    Foundation::{
        ERROR_MORE_DATA, ERROR_NO_MORE_FILES, GetLastError, HANDLE, INVALID_HANDLE_VALUE,
    },
    Storage::FileSystem::{
        BusTypeUsb, DeleteVolumeMountPointW, FILE_SHARE_READ, FILE_SHARE_WRITE, FindFirstVolumeW,
        FindNextVolumeW, FindVolumeClose, GetDiskFreeSpaceExW, GetVolumeInformationW,
        GetVolumePathNamesForVolumeNameW, IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS,
    },
    System::{
        IO::DeviceIoControl,
        Ioctl::{
            DISK_EXTENT, DISK_GEOMETRY_EX, DRIVE_LAYOUT_INFORMATION_EX,
            DRIVE_LAYOUT_INFORMATION_GPT, GPT_BASIC_DATA_ATTRIBUTE_NO_DRIVE_LETTER,
            IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, IOCTL_DISK_GET_DRIVE_LAYOUT_EX,
            IOCTL_STORAGE_QUERY_PROPERTY, PARTITION_INFORMATION_EX, PARTITION_INFORMATION_GPT,
            PARTITION_INFORMATION_MBR, PARTITION_STYLE_GPT, PARTITION_STYLE_MBR,
            PropertyStandardQuery, STORAGE_DEVICE_DESCRIPTOR, StorageDeviceProperty,
            VOLUME_DISK_EXTENTS,
        },
        SystemInformation::GetSystemWindowsDirectoryW,
    },
};

/// U 盘密钥槽文件魔数（13 字节）。
pub const SLOT_MAGIC: &[u8; 13] = b"\xffRSHELL-USB1\0";
/// U 盘密钥槽文件固定字节长度：13 (Magic) + 16 (UUID) + 32 (256-bit Secret) + 32 (SHA-256) = 93 字节。
pub const SLOT_FILE_LEN: usize = 13 + 16 + 32 + 32;
/// 隐藏分区标准容量（16 MiB）。
pub const HIDDEN_VOLUME_BYTES: u64 = 16 * 1024 * 1024;
/// 优先匹配的隐藏卷最小容量（8 MiB）。
pub const HIDDEN_VOLUME_MIN_PREF_BYTES: u64 = 8 * 1024 * 1024;
/// 优先匹配的隐藏卷最大容量（64 MiB）。
pub const HIDDEN_VOLUME_MAX_PREF_BYTES: u64 = 64 * 1024 * 1024;
/// 隐藏分区内的密钥目录名。
pub const HIDDEN_VAULT_DIR: &str = ".rshell-vault";
/// 隐藏分区标识文件名。
pub const HIDDEN_VAULT_MARKER: &str = "marker";
/// 提权分区初始化 CLI 参数标志。
pub const PROVISION_CLI_FLAG: &str = "--provision-usb-key";

#[cfg(any(windows, test))]
const HIDDEN_VOLUME_LABEL: &str = "RSHKEY";
#[cfg(any(windows, test))]
const MIN_NTFS_FREE_FOR_SHRINK_BYTES: u64 = 32 * 1024 * 1024;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// 磁盘分区表类型摘要。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum PartitionStyleSummary {
    Gpt,
    Mbr,
    Raw,
}

/// U 盘隐藏卷规划方案。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum UsbProvisionPlan {
    /// 已存在 RShell 隐藏分区，直接免 UAC 写入新密钥槽。
    ReuseExistingHiddenVolume,
    /// 磁盘尾部已有 >= 16 MiB 未分配空间，可无损新建 16 MiB 隐藏分区。
    CreateFromTailFreeSpace,
    /// 磁盘尾部不足 16 MiB，但末尾分区为可用空间充足的 NTFS，可无损压缩 16 MiB 后新建。
    ShrinkNtfsAndCreate,
    /// 无法无损腾出尾部 16 MiB（如整盘 FAT32/exFAT 无剩余未分配区），需提示用户确认整盘重新初始化。
    RequiresFullReinitWarning,
}

/// 提权分区创建模式（用于需要新建 16 MiB 隐藏分区的场景）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum UsbProvisionMode {
    Tail,
    ShrinkNtfs,
    Reinit,
}

impl UsbProvisionMode {
    pub fn as_cli_arg(self) -> &'static str {
        match self {
            Self::Tail => "tail",
            Self::ShrinkNtfs => "shrink-ntfs",
            Self::Reinit => "reinit",
        }
    }

    pub fn from_cli_arg(value: &str) -> Result<Self> {
        match value {
            "tail" => Ok(Self::Tail),
            "shrink-ntfs" => Ok(Self::ShrinkNtfs),
            "reinit" => Ok(Self::Reinit),
            other => bail!("未知的 U 盘分区初始化模式: {other}"),
        }
    }
}

/// 可选 U 盘物理设备候选信息。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsbDiskCandidate {
    pub disk_number: u32,
    pub vendor_model: String,
    pub total_bytes: u64,
    pub partition_style: PartitionStyleSummary,
    pub mounted_letters: Vec<String>,
    pub has_existing_rshell_hidden_volume: Option<String>,
    pub tail_free_bytes: u64,
    pub shrinkable_ntfs_volume: Option<String>,
    pub provisioning_plan: UsbProvisionPlan,
}

#[cfg(any(windows, test))]
#[derive(Clone, Debug, Serialize, Deserialize)]
struct ProvisionHelperResult {
    ok: bool,
    volume_guid: Option<String>,
    error: Option<String>,
}

#[cfg(any(windows, test))]
#[derive(Clone, Debug, PartialEq, Eq)]
struct ProvisionCliArgs {
    disk_number: u32,
    mode: UsbProvisionMode,
    slot_id: Uuid,
    result_file: PathBuf,
    confirm_reinit: bool,
}

#[cfg(any(windows, test))]
#[derive(Clone, Debug, PartialEq, Eq)]
struct ParsedDeviceDescriptor {
    bus_type: i32,
    removable_media: bool,
    vendor_model: String,
}

#[cfg(any(windows, test))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct ParsedPartitionEntry {
    partition_number: u32,
    starting_offset: u64,
    length: u64,
    gpt_no_drive_letter: bool,
}

#[cfg(any(windows, test))]
impl ParsedPartitionEntry {
    fn end_offset(self) -> u64 {
        self.starting_offset.saturating_add(self.length)
    }
}

#[cfg(any(windows, test))]
#[derive(Clone, Debug, PartialEq, Eq)]
struct ParsedDriveLayout {
    style: PartitionStyleSummary,
    partitions: Vec<ParsedPartitionEntry>,
    tail_free_bytes: u64,
}

#[cfg(any(windows, test))]
#[derive(Clone, Debug, PartialEq, Eq)]
struct VolumeSnapshot {
    volume_guid_root: String,
    disk_number: u32,
    starting_offset: u64,
    extent_length: u64,
    drive_letters: Vec<String>,
    has_any_mount_path: bool,
    filesystem: String,
    volume_label: String,
    total_bytes: u64,
    free_bytes: u64,
    has_rshell_vault: bool,
    has_rshell_marker: bool,
}

#[cfg(windows)]
#[derive(Clone, Debug)]
struct CachedSlotLocation {
    slot_id: Uuid,
    volume_guid_root: PathBuf,
    disk_number: u32,
}

#[cfg(windows)]
static LAST_SLOT_CACHE: Mutex<Option<CachedSlotLocation>> = Mutex::new(None);

/// 生成密钥槽文件名：`slot_<uuid_simple>.ukey`。
pub fn slot_file_name(slot_id: Uuid) -> String {
    format!("slot_{}.ukey", slot_id.simple())
}

/// 生成指定卷根目录下的密钥槽完整路径：`<volume_root>\.rshell-vault\slot_<uuid_simple>.ukey`。
pub fn slot_file_path(volume_root: &Path, slot_id: Uuid) -> PathBuf {
    volume_root
        .join(HIDDEN_VAULT_DIR)
        .join(slot_file_name(slot_id))
}

/// 将 `slot_id` 与 256-bit `secret` 编码为 93 字节密钥槽二进制格式（包裹于 `Zeroizing`）。
pub fn encode_slot_bytes(slot_id: Uuid, secret: &[u8; 32]) -> Zeroizing<[u8; SLOT_FILE_LEN]> {
    let mut out = Zeroizing::new([0u8; SLOT_FILE_LEN]);
    out[..13].copy_from_slice(SLOT_MAGIC);
    out[13..29].copy_from_slice(slot_id.as_bytes());
    out[29..61].copy_from_slice(secret);

    let mut hasher = Sha256::new();
    hasher.update(&out[..61]);
    let digest: [u8; 32] = hasher.finalize().into();
    out[61..93].copy_from_slice(&digest);
    out
}

/// 校验并解码 93 字节密钥槽数据，常量时间比对 SHA-256 校验和并返回 `Zeroizing<[u8; 32]>`。
pub fn decode_slot_bytes(bytes: &[u8], expected_slot_id: Uuid) -> Result<Zeroizing<[u8; 32]>> {
    ensure!(
        bytes.len() == SLOT_FILE_LEN,
        "U 盘密钥槽文件长度无效（期望 {} 字节，实际 {} 字节）",
        SLOT_FILE_LEN,
        bytes.len()
    );
    ensure!(&bytes[..13] == SLOT_MAGIC, "U 盘密钥槽文件头标识无效");

    let mut diff_id = 0u8;
    for (&a, &b) in bytes[13..29].iter().zip(expected_slot_id.as_bytes().iter()) {
        diff_id |= a ^ b;
    }
    ensure!(diff_id == 0, "U 盘密钥槽 ID 不匹配");

    let mut hasher = Sha256::new();
    hasher.update(&bytes[..61]);
    let expected_digest: [u8; 32] = hasher.finalize().into();
    let mut diff_hash = 0u8;
    for (&a, &b) in bytes[61..93].iter().zip(expected_digest.iter()) {
        diff_hash |= a ^ b;
    }
    ensure!(diff_hash == 0, "U 盘密钥槽 SHA-256 完整性校验失败");

    let mut secret = Zeroizing::new([0u8; 32]);
    secret.copy_from_slice(&bytes[29..61]);
    Ok(secret)
}

#[cfg(any(windows, test))]
fn read_slot_from_volume_root(
    volume_root: &Path,
    slot_id: Uuid,
) -> Result<Option<Zeroizing<[u8; 32]>>> {
    let path = slot_file_path(volume_root, slot_id);
    let file = match File::open(&path) {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err).context("打开 U 盘密钥槽文件失败"),
    };
    let mut raw = Zeroizing::new(Vec::with_capacity(SLOT_FILE_LEN + 1));
    file.take((SLOT_FILE_LEN + 1) as u64)
        .read_to_end(&mut raw)
        .context("读取 U 盘密钥槽文件失败")?;
    let secret = decode_slot_bytes(&raw, slot_id)?;
    Ok(Some(secret))
}

#[cfg(any(windows, test))]
fn write_slot_bytes_to_volume_root(
    volume_root: &Path,
    slot_id: Uuid,
    secret: &[u8; 32],
) -> Result<()> {
    let vault_dir = volume_root.join(HIDDEN_VAULT_DIR);
    fs::create_dir_all(&vault_dir).context("无法在 U 盘隐藏分区创建 .rshell-vault 目录")?;

    let marker_path = vault_dir.join(HIDDEN_VAULT_MARKER);
    if !marker_path.exists() {
        let mut marker = OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&marker_path)
            .context("无法写入 U 盘隐藏分区 marker 标识文件")?;
        marker
            .write_all(b"RSHELL-USB-VAULT-V1\n")
            .context("写入 U 盘 marker 内容失败")?;
        marker.sync_all().context("刷新 U 盘 marker 文件失败")?;
    }

    let encoded = encode_slot_bytes(slot_id, secret);
    let target_path = vault_dir.join(slot_file_name(slot_id));
    let temp_path = vault_dir.join(format!("slot_{}.tmp", Uuid::new_v4().simple()));

    let write_res = (|| -> Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)
            .context("创建 U 盘临时密钥槽文件失败")?;
        file.write_all(encoded.as_slice())
            .context("写入 U 盘密钥槽数据失败")?;
        file.sync_all().context("刷新 U 盘密钥槽数据到闪存失败")?;
        drop(file);
        if target_path.exists() {
            let _ = fs::remove_file(&target_path);
        }
        fs::rename(&temp_path, &target_path).context("提交 U 盘密钥槽文件失败")?;
        Ok(())
    })();

    if write_res.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    write_res
}

/// 枚举当前连接的全部可移动/外置 USB 磁盘（严格仅限 `BusTypeUsb`，并强制排除 Windows 系统盘）。
#[cfg(windows)]
pub fn list_usb_disks() -> Result<Vec<UsbDiskCandidate>> {
    let sys_disks = system_disk_numbers()?;
    let volumes = enumerate_all_volumes(&sys_disks);

    let mut disk_numbers: Vec<u32> = (0..64).collect();
    for vol in &volumes {
        disk_numbers.push(vol.disk_number);
    }
    disk_numbers.sort_unstable();
    disk_numbers.dedup();

    let mut candidates = Vec::new();
    for disk_number in disk_numbers {
        if sys_disks.contains(&disk_number) {
            continue;
        }
        let Ok(disk_file) = open_device(&format!(r"\\.\PhysicalDrive{disk_number}")) else {
            continue;
        };
        let Ok(desc) = query_storage_device_descriptor(&disk_file) else {
            continue;
        };
        if desc.bus_type != BusTypeUsb {
            continue;
        }
        let disk_vols: Vec<&VolumeSnapshot> = volumes
            .iter()
            .filter(|v| v.disk_number == disk_number)
            .collect();
        let total_bytes = query_disk_total_bytes(&disk_file, &disk_vols);
        if total_bytes == 0 {
            // 空读卡器插槽（无介质），跳过。
            continue;
        }
        let layout = query_drive_layout(&disk_file, total_bytes).unwrap_or(ParsedDriveLayout {
            style: PartitionStyleSummary::Raw,
            partitions: Vec::new(),
            tail_free_bytes: total_bytes,
        });

        candidates.push(build_usb_disk_candidate(
            disk_number,
            desc.vendor_model,
            total_bytes,
            &layout,
            &disk_vols,
        ));
    }
    Ok(candidates)
}

#[cfg(not(windows))]
pub fn list_usb_disks() -> Result<Vec<UsbDiskCandidate>> {
    bail!("U 盘隐藏分区钥匙仅支持 Windows")
}

/// 免 UAC 枚举所有位于非系统 USB 磁盘上的 RShell 隐藏分区根目录（如 `\\?\Volume{...}\`）。
///
/// 排序优先级：无盘符且容量处于 `8 MiB..=64 MiB` 并包含 `.rshell-vault\marker` 的卷优先。
#[cfg(windows)]
pub fn find_hidden_volumes() -> Vec<PathBuf> {
    let Ok(sys_disks) = system_disk_numbers() else {
        return Vec::new();
    };
    let mut matched: Vec<(u8, PathBuf)> = enumerate_all_volumes(&sys_disks)
        .into_iter()
        .filter_map(|vol| {
            let score = hidden_volume_match_rank(&vol)?;
            Some((score, PathBuf::from(vol.volume_guid_root)))
        })
        .collect();
    matched.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    matched.into_iter().map(|(_, path)| path).collect()
}

#[cfg(not(windows))]
pub fn find_hidden_volumes() -> Vec<PathBuf> {
    Vec::new()
}

/// 免 UAC 扫描当前插入的 USB 隐藏卷并读取指定 `slot_id` 的 256-bit 密钥（全程 `Zeroizing`）。
#[cfg(windows)]
pub fn read_usb_slot(slot_id: Uuid) -> Result<Zeroizing<[u8; 32]>> {
    let sys_disks = system_disk_numbers()?;

    if let Some(cached) = get_cached_slot(slot_id)
        && !sys_disks.contains(&cached.disk_number)
        && is_disk_usb(cached.disk_number)
        && verify_volume_on_disk(&cached.volume_guid_root, cached.disk_number)
    {
        match read_slot_from_volume_root(&cached.volume_guid_root, slot_id) {
            Ok(Some(secret)) => return Ok(secret),
            Ok(None) => clear_cached_slot_if_matches(slot_id),
            Err(err) => {
                clear_cached_slot_if_matches(slot_id);
                return Err(err);
            }
        }
    }

    let mut volumes = enumerate_all_volumes(&sys_disks);
    volumes.sort_by_key(|v| hidden_volume_match_rank(v).unwrap_or(u8::MAX));

    let mut last_integrity_err = None;
    for vol in volumes {
        let root = PathBuf::from(&vol.volume_guid_root);
        match read_slot_from_volume_root(&root, slot_id) {
            Ok(Some(secret)) => {
                set_cached_slot(CachedSlotLocation {
                    slot_id,
                    volume_guid_root: root,
                    disk_number: vol.disk_number,
                });
                return Ok(secret);
            }
            Ok(None) => continue,
            Err(err) => {
                last_integrity_err = Some(err);
            }
        }
    }

    if let Some(err) = last_integrity_err {
        return Err(err);
    }
    bail!("未检测到包含对应密钥槽 ({slot_id}) 的 U 盘钥匙，请插入正确的 U 盘")
}

#[cfg(not(windows))]
pub fn read_usb_slot(_slot_id: Uuid) -> Result<Zeroizing<[u8; 32]>> {
    bail!("U 盘隐藏分区钥匙仅支持 Windows")
}

/// 面向 1 秒级热插拔轮询（“插入可读 · 拔出即锁”）的超轻量存在性检测（缓存命中 < 1ms）。
///
/// 拔出瞬间清空路径缓存并返回 `false`；校验读取的 93 字节全部在 `Zeroizing` 缓冲中完成后立即擦除。
#[cfg(windows)]
pub fn is_usb_slot_present(slot_id: Uuid) -> bool {
    let Ok(sys_disks) = system_disk_numbers() else {
        return false;
    };

    if let Some(cached) = get_cached_slot(slot_id) {
        if !sys_disks.contains(&cached.disk_number)
            && is_disk_usb(cached.disk_number)
            && verify_volume_on_disk(&cached.volume_guid_root, cached.disk_number)
            && matches!(
                read_slot_from_volume_root(&cached.volume_guid_root, slot_id),
                Ok(Some(_))
            )
        {
            return true;
        }
        clear_cached_slot_if_matches(slot_id);
    }

    for vol in enumerate_all_volumes(&sys_disks) {
        let root = PathBuf::from(&vol.volume_guid_root);
        if matches!(read_slot_from_volume_root(&root, slot_id), Ok(Some(_))) {
            set_cached_slot(CachedSlotLocation {
                slot_id,
                volume_guid_root: root,
                disk_number: vol.disk_number,
            });
            return true;
        }
    }
    false
}

#[cfg(not(windows))]
pub fn is_usb_slot_present(_slot_id: Uuid) -> bool {
    false
}

/// 当 U 盘已存在 RShell 隐藏卷时，免 UAC 直接向该 `\\?\Volume{GUID}\` 写入新的 256-bit 随机密钥槽。
#[cfg(windows)]
pub fn write_usb_slot_to_existing_volume(
    volume_guid_path: &Path,
    slot_id: Uuid,
) -> Result<Zeroizing<[u8; 32]>> {
    let sys_disks = system_disk_numbers()?;
    let vol_str = volume_guid_path
        .to_str()
        .context("U 盘隐藏卷 GUID 路径编码无效")?;
    let normalized_root = ensure_trailing_backslash(vol_str);
    let extent = query_volume_primary_extent(&normalized_root)
        .context("无法查询目标隐藏卷所属的物理磁盘")?;
    ensure!(
        !sys_disks.contains(&extent.DiskNumber),
        "安全拦截：禁止在 Windows 系统盘上写入 U 盘密钥槽"
    );
    ensure!(
        is_disk_usb(extent.DiskNumber),
        "安全拦截：目标卷所在磁盘 (Disk {}) 不是 USB 设备",
        extent.DiskNumber
    );

    let rng = SystemRandom::new();
    let mut secret = Zeroizing::new([0u8; 32]);
    rng.fill(secret.as_mut_slice())
        .map_err(|_| anyhow::anyhow!("生成 256-bit U 盘随机密钥失败"))?;

    let root_path = PathBuf::from(&normalized_root);
    write_slot_bytes_to_volume_root(&root_path, slot_id, &secret)?;

    set_cached_slot(CachedSlotLocation {
        slot_id,
        volume_guid_root: root_path,
        disk_number: extent.DiskNumber,
    });
    Ok(secret)
}

#[cfg(not(windows))]
pub fn write_usb_slot_to_existing_volume(
    _volume_guid_path: &Path,
    _slot_id: Uuid,
) -> Result<Zeroizing<[u8; 32]>> {
    bail!("U 盘隐藏分区钥匙仅支持 Windows")
}

/// 智能一键配置 U 盘钥匙：
/// - 若目标 U 盘已有 RShell 隐藏分区，**零 UAC** 直接生成并写入新密钥槽；
/// - 若尚无隐藏分区，根据磁盘分区方案发起一次性 UAC 提权助手创建 16 MiB 无盘符 FAT 隐藏卷并写入密钥槽。
#[cfg(windows)]
pub fn provision_usb_key(
    disk_number: u32,
    allow_destructive_reinit: bool,
) -> Result<(Uuid, Zeroizing<[u8; 32]>)> {
    let candidates = list_usb_disks()?;
    let candidate = candidates
        .into_iter()
        .find(|c| c.disk_number == disk_number)
        .with_context(|| {
            format!("未找到编号为 Disk {disk_number} 的可用 USB 磁盘（已排除系统盘与非 USB 磁盘）")
        })?;

    if let Some(existing_guid) = candidate.has_existing_rshell_hidden_volume {
        let slot_id = Uuid::new_v4();
        let secret = write_usb_slot_to_existing_volume(Path::new(&existing_guid), slot_id)?;
        return Ok((slot_id, secret));
    }

    let mode = match candidate.provisioning_plan {
        UsbProvisionPlan::ReuseExistingHiddenVolume => UsbProvisionMode::Tail,
        UsbProvisionPlan::CreateFromTailFreeSpace => UsbProvisionMode::Tail,
        UsbProvisionPlan::ShrinkNtfsAndCreate => UsbProvisionMode::ShrinkNtfs,
        UsbProvisionPlan::RequiresFullReinitWarning => {
            ensure!(
                allow_destructive_reinit,
                "该 U 盘无可用尾部空间且无法无损压缩，必须勾选确认整盘重新初始化后才能继续"
            );
            UsbProvisionMode::Reinit
        }
    };

    request_usb_provision(disk_number, mode, allow_destructive_reinit)
}

#[cfg(not(windows))]
pub fn provision_usb_key(
    _disk_number: u32,
    _allow_destructive_reinit: bool,
) -> Result<(Uuid, Zeroizing<[u8; 32]>)> {
    bail!("U 盘隐藏分区钥匙仅支持 Windows")
}

/// 发起一次性 UAC 提权（`Start-Process -Verb RunAs -Wait`）在目标 USB 磁盘创建 16 MiB 隐藏卷并写入密钥槽。
///
/// 安全设计：状态临时文件仅回传非敏感的 `{ ok, volume_guid, error }`，**绝不在系统盘 `%TEMP%` 落盘任何密钥明文**；
/// 提权进程将 256-bit 密钥直接写入 U 盘隐藏卷后，当前非提权进程立即通过免 UAC `read_usb_slot` 读回并端到端验签。
#[cfg(windows)]
pub fn request_usb_provision(
    disk_number: u32,
    mode: UsbProvisionMode,
    allow_destructive_reinit: bool,
) -> Result<(Uuid, Zeroizing<[u8; 32]>)> {
    verify_target_is_safe_usb_disk(disk_number)?;
    if mode == UsbProvisionMode::Reinit {
        ensure!(
            allow_destructive_reinit,
            "整盘重新初始化模式必须显式确认清空风险"
        );
    }

    // 若调用时该盘已存在隐藏卷，则直接走免 UAC 写入，避免多余弹窗。
    if let Ok(candidates) = list_usb_disks()
        && let Some(existing) = candidates
            .into_iter()
            .find(|c| c.disk_number == disk_number)
            .and_then(|c| c.has_existing_rshell_hidden_volume)
    {
        let slot_id = Uuid::new_v4();
        let secret = write_usb_slot_to_existing_volume(Path::new(&existing), slot_id)?;
        return Ok((slot_id, secret));
    }

    let slot_id = Uuid::new_v4();
    let exe = std::env::current_exe().context("无法获取当前 RShell 可执行文件路径")?;
    let result_file =
        std::env::temp_dir().join(format!("rshell-usb-prov-{}.json", Uuid::new_v4().simple()));

    let mut helper_args = vec![
        PROVISION_CLI_FLAG.to_owned(),
        "--disk".to_owned(),
        disk_number.to_string(),
        "--mode".to_owned(),
        mode.as_cli_arg().to_owned(),
        "--slot-id".to_owned(),
        slot_id.to_string(),
        "--result-file".to_owned(),
        result_file
            .to_str()
            .context("临时状态文件路径包含非 UTF-8 字符")?
            .to_owned(),
    ];
    if allow_destructive_reinit {
        helper_args.push("--confirm-reinit".to_owned());
    }

    let ps_script = format_start_process_runas_script(
        exe.to_str()
            .context("RShell 可执行文件路径包含非 UTF-8 字符")?,
        &helper_args,
    )?;

    let status = std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            &ps_script,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .status()
        .context("无法启动 Windows PowerShell 发起 UAC 提权")?;

    let raw_result = fs::read_to_string(&result_file).ok();
    let _ = fs::remove_file(&result_file);

    let reported_guid = if let Some(json_text) = raw_result {
        let parsed: ProvisionHelperResult =
            serde_json::from_str(&json_text).context("解析 U 盘分区助手返回状态失败")?;
        if !parsed.ok {
            bail!(
                "{}",
                parsed
                    .error
                    .unwrap_or_else(|| "创建 U 盘隐藏分区失败".to_owned())
            );
        }
        parsed.volume_guid
    } else if !status.success() {
        bail!("未获得 UAC 管理员授权或分区助手异常退出，未创建 U 盘隐藏分区");
    } else {
        bail!("U 盘分区助手未返回执行结果");
    };

    if let Some(guid) = reported_guid {
        let normalized = ensure_trailing_backslash(&guid);
        let root_path = PathBuf::from(&normalized);
        if verify_volume_on_disk(&root_path, disk_number) {
            set_cached_slot(CachedSlotLocation {
                slot_id,
                volume_guid_root: root_path,
                disk_number,
            });
        }
    }

    // 在当前非提权进程直接通过 `\\?\Volume{GUID}\` 免 UAC 读回并校验刚刚写入的 256-bit 密钥。
    let secret = read_usb_slot(slot_id)
        .context("U 盘 16MB 隐藏分区已创建，但当前非提权进程免 UAC 读取校验失败")?;
    Ok((slot_id, secret))
}

#[cfg(not(windows))]
pub fn request_usb_provision(
    _disk_number: u32,
    _mode: UsbProvisionMode,
    _allow_destructive_reinit: bool,
) -> Result<(Uuid, Zeroizing<[u8; 32]>)> {
    bail!("U 盘隐藏分区钥匙仅支持 Windows")
}

/// 提权子进程入口：`rshell.exe --provision-usb-key --disk <N> --mode <tail|shrink-ntfs|reinit> ...`
///
/// 无论传入参数切片是否已剥离 `argv[0]` 或 `--provision-usb-key`，均可正确解析。
#[cfg(windows)]
pub fn run_elevated_usb_provision_cli(args: &[OsString]) -> Result<()> {
    let parsed = parse_provision_cli_args(args)?;
    let outcome = execute_elevated_provision(&parsed);
    let report = match &outcome {
        Ok(vol_guid) => ProvisionHelperResult {
            ok: true,
            volume_guid: Some(vol_guid.clone()),
            error: None,
        },
        Err(err) => ProvisionHelperResult {
            ok: false,
            volume_guid: None,
            error: Some(format!("{err:#}")),
        },
    };
    if let Ok(serialized) = serde_json::to_vec(&report) {
        let _ = fs::write(&parsed.result_file, serialized);
    }
    outcome.map(|_| ())
}

#[cfg(not(windows))]
pub fn run_elevated_usb_provision_cli(_args: &[OsString]) -> Result<()> {
    bail!("U 盘隐藏分区钥匙仅支持 Windows")
}

#[cfg(any(windows, test))]
fn parse_provision_cli_args(args: &[OsString]) -> Result<ProvisionCliArgs> {
    let mut strings = Vec::with_capacity(args.len());
    for arg in args {
        strings.push(
            arg.to_str()
                .context("U 盘分区助手命令行参数编码无效")?
                .to_owned(),
        );
    }

    let mut idx = 0;
    if let Some(pos) = strings.iter().position(|s| s == PROVISION_CLI_FLAG) {
        idx = pos + 1;
    }

    let mut disk_number = None;
    let mut mode = None;
    let mut slot_id = None;
    let mut result_file = None;
    let mut confirm_reinit = false;

    while idx < strings.len() {
        match strings[idx].as_str() {
            "--disk" => {
                idx += 1;
                let val = strings.get(idx).context("--disk 缺少磁盘编号参数")?;
                disk_number = Some(val.parse::<u32>().context("--disk 参数必须为非负整数")?);
            }
            "--mode" => {
                idx += 1;
                let val = strings.get(idx).context("--mode 缺少分区模式参数")?;
                mode = Some(UsbProvisionMode::from_cli_arg(val)?);
            }
            "--slot-id" => {
                idx += 1;
                let val = strings.get(idx).context("--slot-id 缺少 UUID 参数")?;
                slot_id = Some(Uuid::parse_str(val).context("--slot-id UUID 格式无效")?);
            }
            "--result-file" => {
                idx += 1;
                let val = strings.get(idx).context("--result-file 缺少路径参数")?;
                let path = PathBuf::from(val);
                ensure!(path.is_absolute(), "--result-file 必须为绝对路径");
                result_file = Some(path);
            }
            "--confirm-reinit" => {
                confirm_reinit = true;
            }
            other => bail!("U 盘分区助手包含未知参数: {other}"),
        }
        idx += 1;
    }

    let mode = mode.context("缺少 --mode 参数")?;
    if mode == UsbProvisionMode::Reinit {
        ensure!(
            confirm_reinit,
            "整盘重新初始化模式缺少 --confirm-reinit 确认标志"
        );
    }

    Ok(ProvisionCliArgs {
        disk_number: disk_number.context("缺少 --disk 参数")?,
        mode,
        slot_id: slot_id.context("缺少 --slot-id 参数")?,
        result_file: result_file.context("缺少 --result-file 参数")?,
        confirm_reinit,
    })
}

#[cfg(any(windows, test))]
fn quote_windows_cmd_arg(arg: &str) -> Result<String> {
    ensure!(
        !arg.contains(['"', '\r', '\n', '\0']),
        "命令行参数包含非法控制字符或引号"
    );
    Ok(format!("\"{arg}\""))
}

#[cfg(any(windows, test))]
fn escape_ps_single_quoted(value: &str) -> Result<String> {
    ensure!(
        !value.contains(['\r', '\n', '\0']),
        "PowerShell 参数包含非法换行或空字符"
    );
    Ok(value.replace('\'', "''"))
}

#[cfg(any(windows, test))]
fn format_start_process_runas_script(exe_path: &str, args: &[String]) -> Result<String> {
    let mut quoted_args = Vec::with_capacity(args.len());
    for arg in args {
        quoted_args.push(quote_windows_cmd_arg(arg)?);
    }
    let joined_args = quoted_args.join(" ");
    let escaped_exe = escape_ps_single_quoted(exe_path)?;
    let escaped_args = escape_ps_single_quoted(&joined_args)?;
    Ok(format!(
        "$ErrorActionPreference = 'Stop'; \
         $p = Start-Process -FilePath '{escaped_exe}' -ArgumentList '{escaped_args}' -Verb RunAs -WindowStyle Hidden -Wait -PassThru; \
         exit $p.ExitCode"
    ))
}

#[cfg(any(windows, test))]
fn build_provision_powershell_script(disk_number: u32, mode: UsbProvisionMode) -> String {
    let prep_block = match mode {
        UsbProvisionMode::Tail => String::new(),
        UsbProvisionMode::ShrinkNtfs => r#"
$parts = @(Get-Partition -DiskNumber $DiskNumber -ErrorAction Stop | Where-Object { $_.Size -gt 0 } | Sort-Object Offset)
if ($parts.Count -eq 0) {
    throw "未找到可无损压缩的 NTFS 分区"
}
$lastPart = $parts[$parts.Count - 1]
$lastVol = $lastPart | Get-Volume -ErrorAction SilentlyContinue
if ($null -eq $lastVol -or $lastVol.FileSystem -ne 'NTFS') {
    throw "U 盘末尾分区不是 NTFS 文件系统，无法执行无损压缩"
}
$shrinkBytes = 18874368
$supported = Get-PartitionSupportedSize -DiskNumber $DiskNumber -PartitionNumber $lastPart.PartitionNumber -ErrorAction Stop
$targetSize = $lastPart.Size - $shrinkBytes
if ($targetSize -lt $supported.SizeMin) {
    $altTarget = $lastPart.Size - 16777216
    if ($altTarget -ge $supported.SizeMin) {
        $targetSize = $altTarget
    } else {
        throw "NTFS 分区尾部连续空闲空间不足 16MB，请先清理 U 盘空间后重试"
    }
}
Resize-Partition -DiskNumber $DiskNumber -PartitionNumber $lastPart.PartitionNumber -Size $targetSize -ErrorAction Stop
Update-Disk -Number $DiskNumber -ErrorAction SilentlyContinue
"#
        .to_owned(),
        UsbProvisionMode::Reinit => r#"
$hasParts = @(Get-Partition -DiskNumber $DiskNumber -ErrorAction SilentlyContinue).Count -gt 0
if ($disk.PartitionStyle -ne 'RAW') {
    if ($hasParts) {
        Clear-Disk -Number $DiskNumber -RemoveData -RemoveOEM -Confirm:$false -ErrorAction Stop
    } else {
        Clear-Disk -Number $DiskNumber -RemoveOEM -Confirm:$false -ErrorAction Stop
    }
}
Initialize-Disk -Number $DiskNumber -PartitionStyle GPT -Confirm:$false -ErrorAction Stop
Update-Disk -Number $DiskNumber -ErrorAction SilentlyContinue
$disk = Get-Disk -Number $DiskNumber -ErrorAction Stop
if ($disk.Size -gt 67108864) {
    $reserveBytes = 19922944
    if ($disk.LargestFreeExtent -gt ($reserveBytes + 16777216)) {
        $mainSize = $disk.LargestFreeExtent - $reserveBytes
        $mainPart = New-Partition -DiskNumber $DiskNumber -Size $mainSize -AssignDriveLetter -ErrorAction Stop
        $mainFs = 'exFAT'
        if ($mainSize -le 34359738368) {
            $mainFs = 'FAT32'
        }
        $null = Format-Volume -Partition $mainPart -FileSystem $mainFs -NewFileSystemLabel 'USB' -Confirm:$false -Force -ErrorAction Stop
    }
}
"#
        .to_owned(),
    };

    format!(
        r#"$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$DiskNumber = {disk_number}
$HiddenBytes = {HIDDEN_VOLUME_BYTES}

$disk = Get-Disk -Number $DiskNumber -ErrorAction Stop
if ($disk.BusType -ne 'USB') {{
    throw "安全拦截：拒绝操作非 USB 总线磁盘 (Disk $DiskNumber, BusType=$($disk.BusType))"
}}
if ($disk.IsSystem -or $disk.IsBoot) {{
    throw "安全拦截：拒绝操作 Windows 系统盘或启动盘 (Disk $DiskNumber)"
}}
if ($disk.IsReadOnly) {{
    throw "U 盘处于只读写保护状态，请解除写保护开关后重试"
}}
if ($disk.IsOffline) {{
    Set-Disk -Number $DiskNumber -IsOffline $false -ErrorAction Stop
}}
{prep_block}
$disk = Get-Disk -Number $DiskNumber -ErrorAction Stop
if ($disk.PartitionStyle -eq 'RAW') {{
    Initialize-Disk -Number $DiskNumber -PartitionStyle GPT -Confirm:$false -ErrorAction Stop
    Update-Disk -Number $DiskNumber -ErrorAction SilentlyContinue
    $disk = Get-Disk -Number $DiskNumber -ErrorAction Stop
}}
if ($disk.PartitionStyle -eq 'MBR') {{
    $primaries = @(Get-Partition -DiskNumber $DiskNumber -ErrorAction SilentlyContinue | Where-Object {{ $_.Type -ne 'Extended' -and $_.Type -ne 'Logical' -and $_.Size -gt 0 }})
    if ($primaries.Count -ge 4) {{
        throw "该 MBR U 盘已有 4 个主分区，无法在不重初始化的情况下新增隐藏分区"
    }}
}}
$newPart = $null
try {{
    $newPart = New-Partition -DiskNumber $DiskNumber -Size $HiddenBytes -AssignDriveLetter:$false -ErrorAction Stop
}} catch {{
    $disk = Get-Disk -Number $DiskNumber -ErrorAction Stop
    if ($disk.LargestFreeExtent -ge 12582912 -and $disk.LargestFreeExtent -le 25165824) {{
        $newPart = New-Partition -DiskNumber $DiskNumber -UseMaximumSize -AssignDriveLetter:$false -ErrorAction Stop
    }} else {{
        throw
    }}
}}
if ($disk.PartitionStyle -eq 'GPT') {{
    Set-Partition -DiskNumber $DiskNumber -PartitionNumber $newPart.PartitionNumber -NoDefaultDriveLetter $true -ErrorAction SilentlyContinue
}}
$null = Format-Volume -Partition $newPart -FileSystem FAT -NewFileSystemLabel '{HIDDEN_VOLUME_LABEL}' -Confirm:$false -Force -ErrorAction Stop
$refreshed = Get-Partition -DiskNumber $DiskNumber -PartitionNumber $newPart.PartitionNumber -ErrorAction Stop
if ($refreshed.DriveLetter) {{
    $letterPath = "$($refreshed.DriveLetter):\"
    Remove-PartitionAccessPath -DiskNumber $DiskNumber -PartitionNumber $refreshed.PartitionNumber -AccessPath $letterPath -ErrorAction SilentlyContinue
}}
if ($disk.PartitionStyle -eq 'GPT') {{
    Set-Partition -DiskNumber $DiskNumber -PartitionNumber $refreshed.PartitionNumber -NoDefaultDriveLetter $true -ErrorAction SilentlyContinue
}}
$guidPath = ($refreshed.AccessPaths | Where-Object {{ $_ -like '\\?\Volume{{*}}*' }} | Select-Object -First 1)
if (-not $guidPath) {{
    $vol = $refreshed | Get-Volume -ErrorAction SilentlyContinue
    if ($vol -and $vol.UniqueId -like '\\?\Volume{{*}}*') {{
        $guidPath = $vol.UniqueId
    }}
}}
if ($guidPath) {{
    Write-Output "RSHELL_VOL_GUID=$guidPath"
}}
"#
    )
}

#[cfg(windows)]
fn execute_elevated_provision(args: &ProvisionCliArgs) -> Result<String> {
    // 提权进程内再次强制执行 Win32 底层总线与系统盘安全核验！
    verify_target_is_safe_usb_disk(args.disk_number)?;
    if args.mode == UsbProvisionMode::Reinit {
        ensure!(args.confirm_reinit, "整盘重新初始化必须带有明确确认标志");
    }

    let script = build_provision_powershell_script(args.disk_number, args.mode);
    let output = std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-Command",
            &script,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .context("执行 U 盘隐藏分区创建脚本失败")?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        let detail = if !stderr.is_empty() {
            stderr
        } else if !stdout.is_empty() {
            stdout
        } else {
            format!("退出码 {:?}", output.status.code())
        };
        bail!("创建 U 盘 16MB 隐藏分区失败：{detail}");
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let hinted_guid = stdout
        .lines()
        .find_map(|line| line.trim().strip_prefix("RSHELL_VOL_GUID="))
        .map(ensure_trailing_backslash);

    let sys_disks = system_disk_numbers()?;
    let mut target_guid = None;

    for attempt in 0..15 {
        if let Some(ref guid) = hinted_guid
            && verify_volume_on_disk(Path::new(guid), args.disk_number)
        {
            target_guid = Some(guid.clone());
            break;
        }
        let vols = enumerate_all_volumes(&sys_disks);
        if let Some(found) = vols
            .into_iter()
            .filter(|v| v.disk_number == args.disk_number)
            .find(|v| {
                v.volume_label.eq_ignore_ascii_case(HIDDEN_VOLUME_LABEL)
                    || v.has_rshell_vault
                    || (!v.has_any_mount_path
                        && (HIDDEN_VOLUME_MIN_PREF_BYTES..=HIDDEN_VOLUME_MAX_PREF_BYTES)
                            .contains(&v.total_bytes))
            })
        {
            target_guid = Some(found.volume_guid_root);
            break;
        }
        if attempt < 14 {
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    let volume_guid =
        target_guid.context("已创建 U 盘 16MB 分区，但未能定位其 Volume GUID 挂载路径")?;

    // 确保移除任何自动分配的盘符（在 MBR 与开启 automount 的系统上双重保障“此电脑不可见”）。
    strip_volume_drive_letters(&volume_guid);

    // 写入 `.rshell-vault\marker` 与 256-bit CSPRNG 密钥槽。
    let _secret = write_usb_slot_to_existing_volume(Path::new(&volume_guid), args.slot_id)?;
    Ok(volume_guid)
}

#[cfg(windows)]
fn verify_target_is_safe_usb_disk(disk_number: u32) -> Result<()> {
    let sys_disks = system_disk_numbers()?;
    ensure!(
        !sys_disks.contains(&disk_number),
        "安全拦截：禁止对 Windows 系统盘 (Disk {disk_number}) 执行 U 盘钥匙操作"
    );
    let disk = open_device(&format!(r"\\.\PhysicalDrive{disk_number}"))
        .with_context(|| format!("无法打开物理磁盘 Disk {disk_number}"))?;
    let desc = query_storage_device_descriptor(&disk)
        .with_context(|| format!("无法查询物理磁盘 Disk {disk_number} 的总线属性"))?;
    ensure!(
        desc.bus_type == BusTypeUsb,
        "安全拦截：物理磁盘 Disk {disk_number} 不是 USB 总线设备 (BusType={})",
        desc.bus_type
    );
    let total = query_disk_total_bytes(&disk, &[]);
    ensure!(
        total >= 2 * HIDDEN_VOLUME_BYTES,
        "USB 磁盘 Disk {disk_number} 容量过小或未插入存储介质"
    );
    Ok(())
}

#[cfg(any(windows, test))]
fn ensure_trailing_backslash(volume_guid: &str) -> String {
    let trimmed = volume_guid.trim();
    if trimmed.ends_with('\\') {
        trimmed.to_owned()
    } else {
        format!("{trimmed}\\")
    }
}

#[cfg(any(windows, test))]
fn volume_device_path(volume_guid: &str) -> String {
    volume_guid.trim().trim_end_matches('\\').to_owned()
}

#[cfg(any(windows, test))]
fn hidden_volume_match_rank(vol: &VolumeSnapshot) -> Option<u8> {
    let in_pref_size = (HIDDEN_VOLUME_MIN_PREF_BYTES..=HIDDEN_VOLUME_MAX_PREF_BYTES)
        .contains(&vol.total_bytes)
        || (HIDDEN_VOLUME_MIN_PREF_BYTES..=HIDDEN_VOLUME_MAX_PREF_BYTES)
            .contains(&vol.extent_length);
    let is_rshkey_label = vol.volume_label.eq_ignore_ascii_case(HIDDEN_VOLUME_LABEL);
    if !vol.has_rshell_vault && !(is_rshkey_label && !vol.has_any_mount_path && in_pref_size) {
        return None;
    }
    let rank = match (!vol.has_any_mount_path, in_pref_size, vol.has_rshell_marker) {
        (true, true, true) => 0,
        (true, true, false) => 1,
        (true, false, true) => 2,
        (true, false, false) => 3,
        (false, true, _) => 4,
        (false, false, _) => 5,
    };
    Some(rank)
}

#[cfg(any(windows, test))]
fn build_usb_disk_candidate(
    disk_number: u32,
    vendor_model: String,
    total_bytes: u64,
    layout: &ParsedDriveLayout,
    disk_vols: &[&VolumeSnapshot],
) -> UsbDiskCandidate {
    let mut mounted_letters = Vec::new();
    for vol in disk_vols {
        for letter in &vol.drive_letters {
            if !mounted_letters.contains(letter) {
                mounted_letters.push(letter.clone());
            }
        }
    }
    mounted_letters.sort();

    let mut existing_hidden: Vec<(u8, String)> = disk_vols
        .iter()
        .filter_map(|v| {
            let mut rank = hidden_volume_match_rank(v)?;
            if layout.partitions.iter().any(|p| {
                p.gpt_no_drive_letter
                    && (p.partition_number > 0 || p.length > 0)
                    && offsets_roughly_match(p.starting_offset, v.starting_offset)
            }) {
                rank = rank.saturating_sub(1);
            }
            Some((rank, v.volume_guid_root.clone()))
        })
        .collect();
    existing_hidden.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let has_existing_rshell_hidden_volume = existing_hidden.into_iter().next().map(|(_, g)| g);

    let last_partition = layout.partitions.iter().max_by_key(|p| p.end_offset());

    let shrinkable_ntfs_volume = if layout.tail_free_bytes < HIDDEN_VOLUME_BYTES {
        last_partition.and_then(|last_part| {
            disk_vols
                .iter()
                .find(|v| {
                    offsets_roughly_match(v.starting_offset, last_part.starting_offset)
                        && v.filesystem.eq_ignore_ascii_case("NTFS")
                        && v.free_bytes >= MIN_NTFS_FREE_FOR_SHRINK_BYTES
                })
                .and_then(|v| v.drive_letters.first().cloned())
        })
    } else {
        None
    };

    let provisioning_plan = determine_provision_plan(
        has_existing_rshell_hidden_volume.is_some(),
        layout.tail_free_bytes,
        shrinkable_ntfs_volume.is_some(),
    );

    UsbDiskCandidate {
        disk_number,
        vendor_model,
        total_bytes,
        partition_style: layout.style,
        mounted_letters,
        has_existing_rshell_hidden_volume,
        tail_free_bytes: layout.tail_free_bytes,
        shrinkable_ntfs_volume,
        provisioning_plan,
    }
}

#[cfg(any(windows, test))]
fn offsets_roughly_match(a: u64, b: u64) -> bool {
    a.abs_diff(b) <= 1024 * 1024
}

#[cfg(any(windows, test))]
fn determine_provision_plan(
    has_existing_hidden_volume: bool,
    tail_free_bytes: u64,
    has_shrinkable_ntfs: bool,
) -> UsbProvisionPlan {
    if has_existing_hidden_volume {
        UsbProvisionPlan::ReuseExistingHiddenVolume
    } else if tail_free_bytes >= HIDDEN_VOLUME_BYTES {
        UsbProvisionPlan::CreateFromTailFreeSpace
    } else if has_shrinkable_ntfs {
        UsbProvisionPlan::ShrinkNtfsAndCreate
    } else {
        UsbProvisionPlan::RequiresFullReinitWarning
    }
}

#[cfg(windows)]
fn parse_storage_device_descriptor(descriptor: &[u8]) -> Result<ParsedDeviceDescriptor> {
    let bus_offset = offset_of!(STORAGE_DEVICE_DESCRIPTOR, BusType);
    let removable_offset = offset_of!(STORAGE_DEVICE_DESCRIPTOR, RemovableMedia);
    let vendor_offset_field = offset_of!(STORAGE_DEVICE_DESCRIPTOR, VendorIdOffset);
    let product_offset_field = offset_of!(STORAGE_DEVICE_DESCRIPTOR, ProductIdOffset);

    let min_len = bus_offset + 4;
    ensure!(
        descriptor.len() >= min_len,
        "STORAGE_DEVICE_DESCRIPTOR 长度不足"
    );

    let bus_type = i32::from_le_bytes(descriptor[bus_offset..bus_offset + 4].try_into()?);
    let removable_media = descriptor[removable_offset] != 0;
    let vendor_off =
        u32::from_le_bytes(descriptor[vendor_offset_field..vendor_offset_field + 4].try_into()?)
            as usize;
    let product_off =
        u32::from_le_bytes(descriptor[product_offset_field..product_offset_field + 4].try_into()?)
            as usize;

    let extract_cstr = |off: usize| -> Option<String> {
        if off == 0 || off >= descriptor.len() {
            return None;
        }
        let raw = CStr::from_bytes_until_nul(&descriptor[off..]).ok()?;
        let text = String::from_utf8_lossy(raw.to_bytes()).trim().to_owned();
        (!text.is_empty()).then_some(text)
    };

    let default_label = if removable_media {
        "USB Removable Drive"
    } else {
        "USB External Disk"
    };
    let vendor = extract_cstr(vendor_off);
    let product = extract_cstr(product_off);
    let combined = match (vendor, product) {
        (Some(v), Some(p)) => {
            if p.to_ascii_lowercase().starts_with(&v.to_ascii_lowercase()) {
                p
            } else {
                format!("{v} {p}")
            }
        }
        (Some(v), None) => v,
        (None, Some(p)) => p,
        (None, None) => default_label.to_owned(),
    };
    let collapsed = combined.split_whitespace().collect::<Vec<_>>().join(" ");
    let vendor_model = if collapsed.is_empty() {
        default_label.to_owned()
    } else {
        collapsed
    };

    Ok(ParsedDeviceDescriptor {
        bus_type,
        removable_media,
        vendor_model,
    })
}

#[cfg(windows)]
fn parse_drive_layout(layout: &[u8], total_disk_bytes: u64) -> Result<ParsedDriveLayout> {
    let header_len = offset_of!(DRIVE_LAYOUT_INFORMATION_EX, PartitionEntry);
    ensure!(
        layout.len() >= header_len,
        "DRIVE_LAYOUT_INFORMATION_EX 长度不足"
    );

    let raw_style = u32::from_le_bytes(
        layout[offset_of!(DRIVE_LAYOUT_INFORMATION_EX, PartitionStyle)..][..4].try_into()?,
    ) as i32;
    let count = u32::from_le_bytes(
        layout[offset_of!(DRIVE_LAYOUT_INFORMATION_EX, PartitionCount)..][..4].try_into()?,
    ) as usize;

    let style = if raw_style == PARTITION_STYLE_GPT {
        PartitionStyleSummary::Gpt
    } else if raw_style == PARTITION_STYLE_MBR {
        PartitionStyleSummary::Mbr
    } else {
        return Ok(ParsedDriveLayout {
            style: PartitionStyleSummary::Raw,
            partitions: Vec::new(),
            tail_free_bytes: total_disk_bytes,
        });
    };

    let union_offset = offset_of!(DRIVE_LAYOUT_INFORMATION_EX, Anonymous);
    let (usable_start, usable_end) = if raw_style == PARTITION_STYLE_GPT {
        let start_off =
            union_offset + offset_of!(DRIVE_LAYOUT_INFORMATION_GPT, StartingUsableOffset);
        let len_off = union_offset + offset_of!(DRIVE_LAYOUT_INFORMATION_GPT, UsableLength);
        let start = i64::from_le_bytes(layout[start_off..start_off + 8].try_into()?).max(0) as u64;
        let len = i64::from_le_bytes(layout[len_off..len_off + 8].try_into()?).max(0) as u64;
        let computed_end = start.saturating_add(len);
        let end = if computed_end > 0 && total_disk_bytes > 0 {
            computed_end.min(total_disk_bytes)
        } else if computed_end > 0 {
            computed_end
        } else {
            total_disk_bytes
        };
        (start, end)
    } else {
        (0, total_disk_bytes)
    };

    let entry_size = size_of::<PARTITION_INFORMATION_EX>();
    let mut partitions = Vec::new();
    for i in 0..count.min(256) {
        let base = header_len + i * entry_size;
        if base + entry_size > layout.len() {
            break;
        }
        let item = &layout[base..base + entry_size];
        let part_style = i32::from_le_bytes(
            item[offset_of!(PARTITION_INFORMATION_EX, PartitionStyle)..][..4].try_into()?,
        );
        let start = i64::from_le_bytes(
            item[offset_of!(PARTITION_INFORMATION_EX, StartingOffset)..][..8].try_into()?,
        );
        let length = i64::from_le_bytes(
            item[offset_of!(PARTITION_INFORMATION_EX, PartitionLength)..][..8].try_into()?,
        );
        let part_num = u32::from_le_bytes(
            item[offset_of!(PARTITION_INFORMATION_EX, PartitionNumber)..][..4].try_into()?,
        );
        if start < 0 || length <= 0 {
            continue;
        }
        let part_union = offset_of!(PARTITION_INFORMATION_EX, Anonymous);
        let mut gpt_no_drive_letter = false;
        if part_style == PARTITION_STYLE_MBR {
            let mbr_type = item[part_union + offset_of!(PARTITION_INFORMATION_MBR, PartitionType)];
            // 跳过未使用的 MBR 表项（0x00）与扩展分区容器项（0x05 / 0x0F 且无分区号）。
            if mbr_type == 0 || ((mbr_type == 0x05 || mbr_type == 0x0F) && part_num == 0) {
                continue;
            }
        } else if part_style == PARTITION_STYLE_GPT {
            let type_off = part_union + offset_of!(PARTITION_INFORMATION_GPT, PartitionType);
            if item[type_off..type_off + 16].iter().all(|&b| b == 0) {
                continue;
            }
            let attr_off = part_union + offset_of!(PARTITION_INFORMATION_GPT, Attributes);
            let attrs = u64::from_le_bytes(item[attr_off..attr_off + 8].try_into()?);
            gpt_no_drive_letter = (attrs & GPT_BASIC_DATA_ATTRIBUTE_NO_DRIVE_LETTER) != 0;
        }

        partitions.push(ParsedPartitionEntry {
            partition_number: part_num,
            starting_offset: start as u64,
            length: length as u64,
            gpt_no_drive_letter,
        });
    }

    partitions.sort_by_key(|p| (p.starting_offset, p.end_offset()));
    let max_end = partitions
        .iter()
        .map(|p| p.end_offset())
        .max()
        .unwrap_or(usable_start);
    let tail_free_bytes = usable_end.saturating_sub(max_end);

    Ok(ParsedDriveLayout {
        style,
        partitions,
        tail_free_bytes,
    })
}

#[cfg(windows)]
fn system_disk_numbers() -> Result<Vec<u32>> {
    let mut directory = [0u16; 260];
    let len = unsafe { GetSystemWindowsDirectoryW(directory.as_mut_ptr(), directory.len() as u32) };
    ensure!(
        len >= 3
            && (len as usize) < directory.len()
            && directory[1..3] == [b':' as u16, b'\\' as u16],
        "无法识别 Windows 系统卷目录"
    );
    let drive = String::from_utf16(&directory[..2]).context("Windows 系统盘符编码无效")?;
    let volume =
        open_device(&format!(r"\\.\{drive}")).context("无法打开 Windows 系统卷以核验物理磁盘号")?;
    let extents =
        query_device_disk_extents(&volume).context("无法查询 Windows 系统卷物理盘分布")?;
    ensure!(!extents.is_empty(), "Windows 系统卷未关联任何物理磁盘");
    let mut nums: Vec<u32> = extents.into_iter().map(|e| e.DiskNumber).collect();
    nums.sort_unstable();
    nums.dedup();
    Ok(nums)
}

#[cfg(windows)]
fn query_device_disk_extents(volume: &File) -> Result<Vec<DISK_EXTENT>> {
    let mut buf = [0u8; 512];
    let len = query_device(
        volume,
        IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS,
        &[],
        buf.as_mut_ptr(),
        buf.len(),
    )?;
    let extents_offset = offset_of!(VOLUME_DISK_EXTENTS, Extents);
    ensure!(len >= extents_offset, "VOLUME_DISK_EXTENTS 响应过短");
    let count = u32::from_le_bytes(
        buf[offset_of!(VOLUME_DISK_EXTENTS, NumberOfDiskExtents)..][..4].try_into()?,
    ) as usize;
    let extent_size = size_of::<DISK_EXTENT>();
    let mut out = Vec::with_capacity(count.min(16));
    for i in 0..count.min(16) {
        let base = extents_offset + i * extent_size;
        if base + extent_size > len {
            break;
        }
        let item = &buf[base..base + extent_size];
        let disk_number =
            u32::from_le_bytes(item[offset_of!(DISK_EXTENT, DiskNumber)..][..4].try_into()?);
        let starting_offset =
            i64::from_le_bytes(item[offset_of!(DISK_EXTENT, StartingOffset)..][..8].try_into()?);
        let extent_length =
            i64::from_le_bytes(item[offset_of!(DISK_EXTENT, ExtentLength)..][..8].try_into()?);
        out.push(DISK_EXTENT {
            DiskNumber: disk_number,
            StartingOffset: starting_offset,
            ExtentLength: extent_length,
        });
    }
    Ok(out)
}

#[cfg(windows)]
fn query_volume_primary_extent(volume_guid_root: &str) -> Result<DISK_EXTENT> {
    let dev = open_device(&volume_device_path(volume_guid_root))?;
    let extents = query_device_disk_extents(&dev)?;
    ensure!(extents.len() == 1, "不支持跨多块物理磁盘的动态卷");
    Ok(extents[0])
}

#[cfg(windows)]
fn verify_volume_on_disk(volume_guid_root: &Path, expected_disk_number: u32) -> bool {
    let Some(s) = volume_guid_root.to_str() else {
        return false;
    };
    query_volume_primary_extent(s)
        .map(|ext| ext.DiskNumber == expected_disk_number)
        .unwrap_or(false)
}

#[cfg(windows)]
fn is_disk_usb(disk_number: u32) -> bool {
    open_device(&format!(r"\\.\PhysicalDrive{disk_number}"))
        .ok()
        .and_then(|disk| query_storage_device_descriptor(&disk).ok())
        .is_some_and(|desc| desc.bus_type == BusTypeUsb)
}

#[cfg(windows)]
fn query_storage_device_descriptor(disk: &File) -> Result<ParsedDeviceDescriptor> {
    let query = [StorageDeviceProperty, PropertyStandardQuery, 0];
    let mut descriptor = [0u8; 4096];
    let len = query_device(
        disk,
        IOCTL_STORAGE_QUERY_PROPERTY,
        &query,
        descriptor.as_mut_ptr(),
        descriptor.len(),
    )?;
    parse_storage_device_descriptor(&descriptor[..len])
}

#[cfg(windows)]
fn query_disk_total_bytes(disk: &File, disk_vols: &[&VolumeSnapshot]) -> u64 {
    let mut buf = [0u8; 256];
    let size_offset = offset_of!(DISK_GEOMETRY_EX, DiskSize);
    if let Ok(len) = query_device(
        disk,
        IOCTL_DISK_GET_DRIVE_GEOMETRY_EX,
        &[],
        buf.as_mut_ptr(),
        buf.len(),
    ) && len >= size_offset + 8
        && let Ok(bytes) = buf[size_offset..size_offset + 8].try_into()
    {
        let size = i64::from_le_bytes(bytes);
        if size > 0 {
            return size as u64;
        }
    }
    disk_vols
        .iter()
        .map(|v| v.starting_offset.saturating_add(v.extent_length))
        .max()
        .unwrap_or(0)
}

#[cfg(windows)]
fn query_drive_layout(disk: &File, total_disk_bytes: u64) -> Result<ParsedDriveLayout> {
    let mut buf = vec![0u8; 32 * 1024];
    let len = query_device(
        disk,
        IOCTL_DISK_GET_DRIVE_LAYOUT_EX,
        &[],
        buf.as_mut_ptr(),
        buf.len(),
    )?;
    parse_drive_layout(&buf[..len], total_disk_bytes)
}

#[cfg(windows)]
struct VolumeFindGuard(HANDLE);

#[cfg(windows)]
impl Drop for VolumeFindGuard {
    fn drop(&mut self) {
        if self.0 != INVALID_HANDLE_VALUE && !self.0.is_null() {
            unsafe {
                FindVolumeClose(self.0);
            }
        }
    }
}

#[cfg(windows)]
fn enumerate_all_volumes(sys_disks: &[u32]) -> Vec<VolumeSnapshot> {
    let mut name_buf = [0u16; 260];
    let handle = unsafe { FindFirstVolumeW(name_buf.as_mut_ptr(), name_buf.len() as u32) };
    if handle == INVALID_HANDLE_VALUE || handle.is_null() {
        return Vec::new();
    }
    let _guard = VolumeFindGuard(handle);

    let mut out = Vec::new();
    loop {
        if let Some(vol_guid) = utf16_nul_to_string(&name_buf)
            && let Some(snapshot) = inspect_usb_volume(&vol_guid, sys_disks)
        {
            out.push(snapshot);
        }

        name_buf.fill(0);
        let ok = unsafe { FindNextVolumeW(handle, name_buf.as_mut_ptr(), name_buf.len() as u32) };
        if ok == 0 {
            let err = unsafe { GetLastError() };
            if err == ERROR_NO_MORE_FILES {
                break;
            }
            break;
        }
    }
    out
}

#[cfg(windows)]
fn inspect_usb_volume(volume_guid: &str, sys_disks: &[u32]) -> Option<VolumeSnapshot> {
    let root = ensure_trailing_backslash(volume_guid);
    let extent = query_volume_primary_extent(&root).ok()?;
    if sys_disks.contains(&extent.DiskNumber) {
        return None;
    }
    if !is_disk_usb(extent.DiskNumber) {
        return None;
    }

    let mount_paths = get_volume_mount_paths(&root);
    let has_any_mount_path = !mount_paths.is_empty();
    let mut drive_letters = Vec::new();
    for mp in &mount_paths {
        let trimmed = mp.trim_end_matches('\\');
        if trimmed.len() == 2 && trimmed.as_bytes()[1] == b':' {
            let upper = trimmed.to_ascii_uppercase();
            if !drive_letters.contains(&upper) {
                drive_letters.push(upper);
            }
        }
    }

    let (volume_label, filesystem) = get_volume_label_and_fs(&root).unwrap_or_default();
    let (total_bytes, free_bytes) =
        get_volume_space(&root).unwrap_or((extent.ExtentLength.max(0) as u64, 0));

    let vault_dir = Path::new(&root).join(HIDDEN_VAULT_DIR);
    let has_rshell_vault = vault_dir.is_dir();
    let has_rshell_marker = has_rshell_vault && vault_dir.join(HIDDEN_VAULT_MARKER).is_file();

    Some(VolumeSnapshot {
        volume_guid_root: root,
        disk_number: extent.DiskNumber,
        starting_offset: extent.StartingOffset.max(0) as u64,
        extent_length: extent.ExtentLength.max(0) as u64,
        drive_letters,
        has_any_mount_path,
        filesystem,
        volume_label,
        total_bytes,
        free_bytes,
        has_rshell_vault,
        has_rshell_marker,
    })
}

#[cfg(windows)]
fn get_volume_mount_paths(volume_guid_root: &str) -> Vec<String> {
    let wide_root = to_wide_nul(volume_guid_root);
    let mut buf = vec![0u16; 512];
    let mut return_len = 0u32;
    let mut ok = unsafe {
        GetVolumePathNamesForVolumeNameW(
            wide_root.as_ptr(),
            buf.as_mut_ptr(),
            buf.len() as u32,
            &mut return_len,
        )
    };
    if ok == 0 && unsafe { GetLastError() } == ERROR_MORE_DATA && return_len > 0 {
        buf.resize(return_len as usize + 2, 0);
        ok = unsafe {
            GetVolumePathNamesForVolumeNameW(
                wide_root.as_ptr(),
                buf.as_mut_ptr(),
                buf.len() as u32,
                &mut return_len,
            )
        };
    }
    if ok == 0 {
        return Vec::new();
    }
    parse_multi_sz_utf16(&buf)
}

#[cfg(windows)]
fn strip_volume_drive_letters(volume_guid_root: &str) {
    for mount in get_volume_mount_paths(volume_guid_root) {
        let with_slash = ensure_trailing_backslash(&mount);
        let wide = to_wide_nul(&with_slash);
        unsafe {
            let _ = DeleteVolumeMountPointW(wide.as_ptr());
        }
    }
}

#[cfg(windows)]
fn get_volume_label_and_fs(volume_guid_root: &str) -> Option<(String, String)> {
    let wide_root = to_wide_nul(volume_guid_root);
    let mut label_buf = [0u16; 260];
    let mut fs_buf = [0u16; 64];
    let ok = unsafe {
        GetVolumeInformationW(
            wide_root.as_ptr(),
            label_buf.as_mut_ptr(),
            label_buf.len() as u32,
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            fs_buf.as_mut_ptr(),
            fs_buf.len() as u32,
        )
    };
    if ok == 0 {
        return None;
    }
    let label = utf16_nul_to_string(&label_buf).unwrap_or_default();
    let fs_name = utf16_nul_to_string(&fs_buf).unwrap_or_default();
    Some((label, fs_name))
}

#[cfg(windows)]
fn get_volume_space(volume_guid_root: &str) -> Option<(u64, u64)> {
    let wide_root = to_wide_nul(volume_guid_root);
    let mut free_avail = 0u64;
    let mut total = 0u64;
    let mut total_free = 0u64;
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide_root.as_ptr(),
            &mut free_avail,
            &mut total,
            &mut total_free,
        )
    };
    if ok == 0 {
        return None;
    }
    Some((total, free_avail))
}

#[cfg(windows)]
fn to_wide_nul(text: &str) -> Vec<u16> {
    std::ffi::OsStr::new(text)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

#[cfg(windows)]
fn utf16_nul_to_string(buf: &[u16]) -> Option<String> {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    if end == 0 {
        return None;
    }
    Some(
        OsString::from_wide(&buf[..end])
            .to_string_lossy()
            .into_owned(),
    )
}

#[cfg(windows)]
fn parse_multi_sz_utf16(buf: &[u16]) -> Vec<String> {
    let mut out = Vec::new();
    let mut start = 0;
    while start < buf.len() {
        let rel_end = buf[start..]
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(buf.len() - start);
        if rel_end == 0 {
            break;
        }
        let s = OsString::from_wide(&buf[start..start + rel_end])
            .to_string_lossy()
            .into_owned();
        if !s.is_empty() {
            out.push(s);
        }
        start += rel_end + 1;
    }
    out
}

#[cfg(windows)]
fn open_device(path: &str) -> std::io::Result<File> {
    OpenOptions::new()
        .access_mode(0)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(path)
}

#[cfg(windows)]
fn query_device(
    device: &File,
    code: u32,
    query: &[i32],
    output: *mut u8,
    output_len: usize,
) -> std::io::Result<usize> {
    let mut written = 0u32;
    let input = if query.is_empty() {
        ptr::null()
    } else {
        query.as_ptr().cast()
    };
    let success = unsafe {
        DeviceIoControl(
            device.as_raw_handle(),
            code,
            input,
            std::mem::size_of_val(query) as u32,
            output.cast(),
            output_len as u32,
            &mut written,
            ptr::null_mut(),
        )
    };
    if success == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(written as usize)
}

#[cfg(windows)]
fn get_cached_slot(slot_id: Uuid) -> Option<CachedSlotLocation> {
    LAST_SLOT_CACHE
        .lock()
        .ok()
        .and_then(|g| g.as_ref().filter(|c| c.slot_id == slot_id).cloned())
}

#[cfg(windows)]
fn set_cached_slot(entry: CachedSlotLocation) {
    if let Ok(mut guard) = LAST_SLOT_CACHE.lock() {
        *guard = Some(entry);
    }
}

#[cfg(windows)]
fn clear_cached_slot_if_matches(slot_id: Uuid) {
    if let Ok(mut guard) = LAST_SLOT_CACHE.lock()
        && guard.as_ref().is_some_and(|c| c.slot_id == slot_id)
    {
        *guard = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeroize::Zeroize;

    fn test_temp_dir() -> tempfile::TempDir {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/usb-key-tests");
        fs::create_dir_all(&root).unwrap();
        tempfile::tempdir_in(root).unwrap()
    }

    #[test]
    fn slot_encode_decode_roundtrip_and_tamper_rejection() {
        let slot_id = Uuid::new_v4();
        let other_id = Uuid::new_v4();
        let secret = [0x5Au8; 32];

        let encoded = encode_slot_bytes(slot_id, &secret);
        assert_eq!(encoded.len(), SLOT_FILE_LEN);
        assert_eq!(&encoded[..13], SLOT_MAGIC);
        assert_eq!(&encoded[13..29], slot_id.as_bytes());
        assert_eq!(&encoded[29..61], &secret);

        let decoded = decode_slot_bytes(encoded.as_slice(), slot_id).unwrap();
        assert_eq!(&*decoded, &secret);

        // 错误的 slot_id 必须拒绝
        assert!(decode_slot_bytes(encoded.as_slice(), other_id).is_err());

        // 篡改 Magic / UUID / Secret / SHA-256 任意字节均必须拒绝
        for tamper_idx in [0usize, 12, 13, 28, 29, 45, 60, 61, 92] {
            let mut tampered = *encoded;
            tampered[tamper_idx] ^= 0x01;
            assert!(
                decode_slot_bytes(&tampered, slot_id).is_err(),
                "byte {tamper_idx} tampering should fail"
            );
        }

        // 截断或超长均必须拒绝
        assert!(decode_slot_bytes(&encoded[..SLOT_FILE_LEN - 1], slot_id).is_err());
        let mut longer = encoded.to_vec();
        longer.push(0);
        assert!(decode_slot_bytes(&longer, slot_id).is_err());
    }

    #[test]
    fn slot_directory_io_and_oversized_file_protection() {
        let temp = test_temp_dir();
        let slot_a = Uuid::new_v4();
        let slot_b = Uuid::new_v4();
        let secret_a = [0x11u8; 32];
        let secret_b = [0x22u8; 32];

        assert!(
            read_slot_from_volume_root(temp.path(), slot_a)
                .unwrap()
                .is_none()
        );

        write_slot_bytes_to_volume_root(temp.path(), slot_a, &secret_a).unwrap();
        write_slot_bytes_to_volume_root(temp.path(), slot_b, &secret_b).unwrap();

        assert!(
            temp.path()
                .join(HIDDEN_VAULT_DIR)
                .join(HIDDEN_VAULT_MARKER)
                .is_file()
        );
        assert_eq!(
            &*read_slot_from_volume_root(temp.path(), slot_a)
                .unwrap()
                .unwrap(),
            &secret_a
        );
        assert_eq!(
            &*read_slot_from_volume_root(temp.path(), slot_b)
                .unwrap()
                .unwrap(),
            &secret_b
        );

        // 覆写超大异常文件时必须安全拒绝且不无界分配内存
        let bogus_path = slot_file_path(temp.path(), slot_a);
        fs::write(&bogus_path, vec![0xAAu8; 4096]).unwrap();
        assert!(read_slot_from_volume_root(temp.path(), slot_a).is_err());
    }

    #[test]
    fn zeroizing_wipes_secret_buffer() {
        let mut secret = Zeroizing::new([0xCCu8; 32]);
        assert_eq!(secret[0], 0xCC);
        secret.zeroize();
        assert_eq!(&*secret, &[0u8; 32]);
    }

    #[test]
    fn cli_args_and_powershell_quoting_handle_spaces_and_reinit_guard() {
        let result_path = if cfg!(windows) {
            r"C:\Users\Li Wenjian\AppData\Local\Temp\rshell-usb-result.json"
        } else {
            "/tmp/li wenjian/rshell-usb-result.json"
        };
        let slot_id = Uuid::new_v4();
        let raw_args: Vec<OsString> = vec![
            OsString::from(r"C:\Program Files\RShell\rshell.exe"),
            OsString::from(PROVISION_CLI_FLAG),
            OsString::from("--disk"),
            OsString::from("2"),
            OsString::from("--mode"),
            OsString::from("shrink-ntfs"),
            OsString::from("--slot-id"),
            OsString::from(slot_id.to_string()),
            OsString::from("--result-file"),
            OsString::from(result_path),
        ];
        let parsed = parse_provision_cli_args(&raw_args).unwrap();
        assert_eq!(parsed.disk_number, 2);
        assert_eq!(parsed.mode, UsbProvisionMode::ShrinkNtfs);
        assert_eq!(parsed.slot_id, slot_id);
        assert_eq!(parsed.result_file, PathBuf::from(result_path));
        assert!(!parsed.confirm_reinit);

        // main.rs 使用 skip(2) 剥离前两个参数后同样可正确解析
        let skipped = parse_provision_cli_args(&raw_args[2..]).unwrap();
        assert_eq!(skipped, parsed);

        // reinit 模式未带 --confirm-reinit 必须拒绝
        let unconfirmed_reinit: Vec<OsString> = vec![
            OsString::from("--disk"),
            OsString::from("3"),
            OsString::from("--mode"),
            OsString::from("reinit"),
            OsString::from("--slot-id"),
            OsString::from(slot_id.to_string()),
            OsString::from("--result-file"),
            OsString::from(result_path),
        ];
        assert!(parse_provision_cli_args(&unconfirmed_reinit).is_err());

        let mut confirmed_reinit = unconfirmed_reinit;
        confirmed_reinit.push(OsString::from("--confirm-reinit"));
        assert_eq!(
            parse_provision_cli_args(&confirmed_reinit).unwrap().mode,
            UsbProvisionMode::Reinit
        );

        // 含空格与单引号路径的 Start-Process 脚本转义
        let script = format_start_process_runas_script(
            r"C:\Users\O'Connor\RShell App\rshell.exe",
            &[
                PROVISION_CLI_FLAG.to_owned(),
                "--result-file".to_owned(),
                result_path.to_owned(),
            ],
        )
        .unwrap();
        assert!(script.contains("O''Connor"));
        assert!(script.contains(&format!("\"{result_path}\"")));
        assert!(quote_windows_cmd_arg("bad\"quote").is_err());

        // PowerShell 磁盘脚本必须包含 USB 总线与系统盘双重强校验
        let ps = build_provision_powershell_script(4, UsbProvisionMode::Tail);
        assert!(ps.contains("$disk.BusType -ne 'USB'"));
        assert!(ps.contains("$disk.IsSystem -or $disk.IsBoot"));
    }

    #[cfg(windows)]
    #[test]
    fn storage_device_descriptor_parses_usb_and_rejects_non_usb() {
        let min_len = offset_of!(STORAGE_DEVICE_DESCRIPTOR, RawDeviceProperties) + 4;
        let mut buf = vec![0u8; min_len];
        buf[offset_of!(STORAGE_DEVICE_DESCRIPTOR, RemovableMedia)] = 1;
        buf[offset_of!(STORAGE_DEVICE_DESCRIPTOR, BusType)..][..4]
            .copy_from_slice(&BusTypeUsb.to_le_bytes());

        let vendor_off = buf.len() as u32;
        buf.extend_from_slice(b"  SanDisk \0");
        let product_off = buf.len() as u32;
        buf.extend_from_slice(b" Ultra   Fit \0");

        buf[offset_of!(STORAGE_DEVICE_DESCRIPTOR, VendorIdOffset)..][..4]
            .copy_from_slice(&vendor_off.to_le_bytes());
        buf[offset_of!(STORAGE_DEVICE_DESCRIPTOR, ProductIdOffset)..][..4]
            .copy_from_slice(&product_off.to_le_bytes());

        let parsed = parse_storage_device_descriptor(&buf).unwrap();
        assert_eq!(parsed.bus_type, BusTypeUsb);
        assert!(parsed.removable_media);
        assert_eq!(parsed.vendor_model, "SanDisk Ultra Fit");

        // 模拟 NVMe 固定硬盘（BusTypeNvme = 17）
        let mut nvme = buf.clone();
        nvme[offset_of!(STORAGE_DEVICE_DESCRIPTOR, BusType)..][..4]
            .copy_from_slice(&17i32.to_le_bytes());
        let parsed_nvme = parse_storage_device_descriptor(&nvme).unwrap();
        assert_ne!(parsed_nvme.bus_type, BusTypeUsb);
    }

    #[cfg(windows)]
    #[test]
    fn drive_layout_and_provision_plan_classification() {
        let header_len = offset_of!(DRIVE_LAYOUT_INFORMATION_EX, PartitionEntry);
        let union_off = offset_of!(DRIVE_LAYOUT_INFORMATION_EX, Anonymous);
        let entry_size = size_of::<PARTITION_INFORMATION_EX>();
        let part_union = offset_of!(PARTITION_INFORMATION_EX, Anonymous);

        let disk_total = 1024 * 1024 * 1024u64; // 1 GiB
        let usable_start = 1024 * 1024u64;
        let usable_len = disk_total - 2 * 1024 * 1024; // 留出 GPT 头尾

        // 1) GPT 磁盘尾部剩余 32 MiB -> CreateFromTailFreeSpace
        let mut gpt_buf = vec![0u8; header_len + entry_size];
        gpt_buf[offset_of!(DRIVE_LAYOUT_INFORMATION_EX, PartitionStyle)..][..4]
            .copy_from_slice(&(PARTITION_STYLE_GPT as u32).to_le_bytes());
        gpt_buf[offset_of!(DRIVE_LAYOUT_INFORMATION_EX, PartitionCount)..][..4]
            .copy_from_slice(&1u32.to_le_bytes());
        gpt_buf[union_off + offset_of!(DRIVE_LAYOUT_INFORMATION_GPT, StartingUsableOffset)..][..8]
            .copy_from_slice(&(usable_start as i64).to_le_bytes());
        gpt_buf[union_off + offset_of!(DRIVE_LAYOUT_INFORMATION_GPT, UsableLength)..][..8]
            .copy_from_slice(&(usable_len as i64).to_le_bytes());

        let p1_len = usable_len - 32 * 1024 * 1024;
        let entry = &mut gpt_buf[header_len..header_len + entry_size];
        entry[offset_of!(PARTITION_INFORMATION_EX, PartitionStyle)..][..4]
            .copy_from_slice(&PARTITION_STYLE_GPT.to_le_bytes());
        entry[offset_of!(PARTITION_INFORMATION_EX, StartingOffset)..][..8]
            .copy_from_slice(&(usable_start as i64).to_le_bytes());
        entry[offset_of!(PARTITION_INFORMATION_EX, PartitionLength)..][..8]
            .copy_from_slice(&(p1_len as i64).to_le_bytes());
        entry[offset_of!(PARTITION_INFORMATION_EX, PartitionNumber)..][..4]
            .copy_from_slice(&1u32.to_le_bytes());
        entry[part_union + offset_of!(PARTITION_INFORMATION_GPT, PartitionType)] = 0xAA;

        let parsed_gpt = parse_drive_layout(&gpt_buf, disk_total).unwrap();
        assert_eq!(parsed_gpt.style, PartitionStyleSummary::Gpt);
        assert_eq!(parsed_gpt.partitions.len(), 1);
        assert_eq!(parsed_gpt.tail_free_bytes, 32 * 1024 * 1024);

        let candidate_tail = build_usb_disk_candidate(
            2,
            "SanDisk Extreme".to_owned(),
            disk_total,
            &parsed_gpt,
            &[],
        );
        assert_eq!(
            candidate_tail.provisioning_plan,
            UsbProvisionPlan::CreateFromTailFreeSpace
        );

        // 2) 同一磁盘若已存在 RShell 隐藏卷 -> ReuseExistingHiddenVolume 优先
        let hidden_vol = VolumeSnapshot {
            volume_guid_root: r"\\?\Volume{11111111-2222-3333-4444-555555555555}\".to_owned(),
            disk_number: 2,
            starting_offset: usable_start + p1_len,
            extent_length: HIDDEN_VOLUME_BYTES,
            drive_letters: Vec::new(),
            has_any_mount_path: false,
            filesystem: "FAT".to_owned(),
            volume_label: "RSHKEY".to_owned(),
            total_bytes: HIDDEN_VOLUME_BYTES,
            free_bytes: 15 * 1024 * 1024,
            has_rshell_vault: true,
            has_rshell_marker: true,
        };
        let candidate_reuse = build_usb_disk_candidate(
            2,
            "SanDisk Extreme".to_owned(),
            disk_total,
            &parsed_gpt,
            &[&hidden_vol],
        );
        assert_eq!(
            candidate_reuse.provisioning_plan,
            UsbProvisionPlan::ReuseExistingHiddenVolume
        );
        assert_eq!(
            candidate_reuse.has_existing_rshell_hidden_volume.as_deref(),
            Some(r"\\?\Volume{11111111-2222-3333-4444-555555555555}\")
        );

        // 3) MBR 磁盘（含 3 个空的 MBR 槽位）占满整盘，末尾分区为 NTFS 且剩余 200 MiB -> ShrinkNtfsAndCreate
        let mut mbr_buf = vec![0u8; header_len + 4 * entry_size];
        mbr_buf[offset_of!(DRIVE_LAYOUT_INFORMATION_EX, PartitionStyle)..][..4]
            .copy_from_slice(&(PARTITION_STYLE_MBR as u32).to_le_bytes());
        mbr_buf[offset_of!(DRIVE_LAYOUT_INFORMATION_EX, PartitionCount)..][..4]
            .copy_from_slice(&4u32.to_le_bytes());

        let m_entry = &mut mbr_buf[header_len..header_len + entry_size];
        m_entry[offset_of!(PARTITION_INFORMATION_EX, PartitionStyle)..][..4]
            .copy_from_slice(&PARTITION_STYLE_MBR.to_le_bytes());
        m_entry[offset_of!(PARTITION_INFORMATION_EX, StartingOffset)..][..8]
            .copy_from_slice(&(1024 * 1024i64).to_le_bytes());
        m_entry[offset_of!(PARTITION_INFORMATION_EX, PartitionLength)..][..8]
            .copy_from_slice(&((disk_total - 2 * 1024 * 1024) as i64).to_le_bytes());
        m_entry[offset_of!(PARTITION_INFORMATION_EX, PartitionNumber)..][..4]
            .copy_from_slice(&1u32.to_le_bytes());
        m_entry[part_union + offset_of!(PARTITION_INFORMATION_MBR, PartitionType)] = 0x07; // NTFS/exFAT

        let parsed_mbr = parse_drive_layout(&mbr_buf, disk_total).unwrap();
        assert_eq!(parsed_mbr.style, PartitionStyleSummary::Mbr);
        assert_eq!(parsed_mbr.partitions.len(), 1);
        assert!(parsed_mbr.tail_free_bytes < HIDDEN_VOLUME_BYTES);

        let ntfs_vol = VolumeSnapshot {
            volume_guid_root: r"\\?\Volume{aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee}\".to_owned(),
            disk_number: 3,
            starting_offset: 1024 * 1024,
            extent_length: disk_total - 2 * 1024 * 1024,
            drive_letters: vec!["E:".to_owned()],
            has_any_mount_path: true,
            filesystem: "NTFS".to_owned(),
            volume_label: "WORK_USB".to_owned(),
            total_bytes: disk_total - 2 * 1024 * 1024,
            free_bytes: 200 * 1024 * 1024,
            has_rshell_vault: false,
            has_rshell_marker: false,
        };
        let candidate_shrink = build_usb_disk_candidate(
            3,
            "Kingston DataTraveler".to_owned(),
            disk_total,
            &parsed_mbr,
            &[&ntfs_vol],
        );
        assert_eq!(
            candidate_shrink.provisioning_plan,
            UsbProvisionPlan::ShrinkNtfsAndCreate
        );
        assert_eq!(
            candidate_shrink.shrinkable_ntfs_volume.as_deref(),
            Some("E:")
        );
        assert_eq!(candidate_shrink.mounted_letters, vec!["E:".to_owned()]);

        // 4) 若占满整盘的末尾分区为 FAT32 -> RequiresFullReinitWarning
        let mut fat32_vol = ntfs_vol;
        fat32_vol.filesystem = "FAT32".to_owned();
        let candidate_reinit = build_usb_disk_candidate(
            3,
            "Kingston DataTraveler".to_owned(),
            disk_total,
            &parsed_mbr,
            &[&fat32_vol],
        );
        assert_eq!(
            candidate_reinit.provisioning_plan,
            UsbProvisionPlan::RequiresFullReinitWarning
        );
        assert!(candidate_reinit.shrinkable_ntfs_volume.is_none());
    }

    #[cfg(windows)]
    #[test]
    fn live_windows_system_disk_is_identified_and_excluded_from_usb_candidates() {
        let sys_disks = system_disk_numbers().unwrap();
        assert!(!sys_disks.is_empty());

        for &sys_disk in &sys_disks {
            assert!(verify_target_is_safe_usb_disk(sys_disk).is_err());
        }

        let candidates = list_usb_disks().unwrap();
        for c in &candidates {
            assert!(
                !sys_disks.contains(&c.disk_number),
                "Windows 系统盘绝不能出现在 USB 候选列表中"
            );
        }
        assert!(!is_usb_slot_present(Uuid::new_v4()));
    }
}
