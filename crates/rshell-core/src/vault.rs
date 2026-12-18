//! Two-tier post-quantum master key vault (`pqc_master.key`), cross-PC `.rkm` backup,
//! and `RSHELL-PQ-2` data encryption envelope.
//!
//! Security invariants:
//! 1. All three protection modes (`WindowsDpapi`, `MasterPassword`, `UsbHiddenVolume`) enforce
//!    an outer hardware-bound layer: `ML-KEM-1024 Seed + DPAPI(system_disk_serial)`.
//! 2. Mode switching (`1 <-> 2 <-> 3`) ONLY rewraps `pqc_master.key` while keeping `key_id`
//!    and `master_kem_seed` unchanged (zero re-encryption of `credentials/*.bin` or `command-history.db`).
//! 3. `lock_now()` immediately drops `UnlockedMaster`, zeroizing `master_kem_seed`,
//!    `DecapsulationKey`, and cached `DB_DEK` in RAM.
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, OnceLock, RwLock,
        atomic::{AtomicU64, Ordering},
    },
};
use uuid::Uuid;
use zeroize::Zeroizing;

#[cfg(windows)]
use argon2::{Algorithm, Argon2, Block, Params, Version};
#[cfg(windows)]
use ml_kem::{
    B32, Ciphertext, Decapsulate, KeyExport, MlKem1024, Seed,
    ml_kem_1024::{DecapsulationKey, EncapsulationKey},
};
#[cfg(windows)]
use ring::{
    aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey},
    hkdf::{HKDF_SHA256, KeyType, Salt},
    rand::{SecureRandom, SystemRandom},
};
#[cfg(windows)]
use sha2::{Digest, Sha256};
#[cfg(windows)]
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    mem::size_of,
};

pub const MASTER_KEY_FILE: &str = "pqc_master.key";
pub const MASTER_KEY_MAGIC: &[u8] = b"\xffRSHELL-MK-1\0";
pub const PQ2_MAGIC: &[u8] = b"\xffRSHELL-PQ-2\0";
pub const RKM_MAGIC: &[u8] = b"\xffRSHELL-RKM-1\0";

pub const KEM_EK_LEN: usize = 1568;
pub const KEM_CT_LEN: usize = 1568;
const SALT_LEN: usize = 16;
const TAG_LEN: usize = 16;
const MAX_MASTER_KEY_FILE: u64 = 16384;
const MAX_RKM_FILE: u64 = 4096;

#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProtectionMode {
    #[default]
    WindowsDpapi = 1,
    MasterPassword = 2,
    UsbHiddenVolume = 3,
}

impl ProtectionMode {
    pub fn from_u8(value: u8) -> Result<Self> {
        match value {
            1 => Ok(Self::WindowsDpapi),
            2 => Ok(Self::MasterPassword),
            3 => Ok(Self::UsbHiddenVolume),
            _ => bail!("不支持的主密钥保护模式：{value}"),
        }
    }

    pub fn as_u8(self) -> u8 {
        self as u8
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VaultStatus {
    pub initialized: bool,
    pub unlocked: bool,
    pub mode: ProtectionMode,
    pub key_id: Option<Uuid>,
    pub key_fingerprint: String,
    pub usb_slot_id: Option<Uuid>,
    pub usb_key_present: bool,
    pub master_key_path: PathBuf,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UsbPollOutcome {
    NoChange,
    LockedOnUnplug(VaultStatus),
    UnlockedOnInsert(VaultStatus),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MigrationReport {
    pub credentials_migrated: usize,
    pub user_keys_migrated: usize,
    pub ai_history_migrated: bool,
    pub jumpserver_migrated: usize,
    pub cmd_history_rows_migrated: usize,
}

pub fn valid_password(password: &str) -> bool {
    crate::rsh::valid_master_password(password)
}

pub fn is_pq2(bytes: &[u8]) -> bool {
    bytes.starts_with(PQ2_MAGIC)
}

pub fn pq2_key_id(bytes: &[u8]) -> Option<[u8; 16]> {
    let rest = bytes.strip_prefix(PQ2_MAGIC)?;
    let (id, _) = rest.split_first_chunk::<16>()?;
    Some(*id)
}

#[cfg(windows)]
struct HkdfLen32;

#[cfg(windows)]
impl KeyType for HkdfLen32 {
    fn len(&self) -> usize {
        32
    }
}

#[cfg(windows)]
fn hkdf_sha256_32(ikm: &[u8], salt_bytes: &[u8], info: &[&[u8]]) -> Result<Zeroizing<[u8; 32]>> {
    let salt = Salt::new(HKDF_SHA256, salt_bytes);
    let prk = salt.extract(ikm);
    let okm = prk
        .expand(info, HkdfLen32)
        .map_err(|_| anyhow::anyhow!("HKDF 密钥派生失败"))?;
    let mut out = Zeroizing::new([0u8; 32]);
    okm.fill(out.as_mut())
        .map_err(|_| anyhow::anyhow!("HKDF 输出填充失败"))?;
    Ok(out)
}

#[cfg(windows)]
fn argon2id_derive_32(password: &str, salt: &[u8; SALT_LEN]) -> Result<Zeroizing<[u8; 32]>> {
    ensure!(
        valid_password(password),
        "密码须至少 8 个字符且不超过 1024 字节，且不能全为空白"
    );
    let params = Params::new(65536, 3, 4, Some(32)).map_err(anyhow::Error::msg)?;
    let mut memory = Zeroizing::new(vec![Block::default(); params.block_count()]);
    let mut out = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into_with_memory(
            password.as_bytes(),
            salt,
            out.as_mut(),
            memory.as_mut_slice(),
        )
        .map_err(anyhow::Error::msg)?;
    Ok(out)
}

#[cfg(windows)]
fn aead_key(bytes: &[u8; 32]) -> Result<LessSafeKey> {
    UnboundKey::new(&AES_256_GCM, bytes)
        .map(LessSafeKey::new)
        .map_err(|_| anyhow::anyhow!("AES-256-GCM 密钥格式无效"))
}

#[cfg(windows)]
fn ek_fingerprint(ek_bytes: &[u8; KEM_EK_LEN]) -> String {
    let digest = Sha256::digest(ek_bytes);
    let mut hex = String::with_capacity(16);
    for b in &digest[..8] {
        use std::fmt::Write as _;
        let _ = write!(hex, "{b:02x}");
    }
    hex
}

#[cfg(windows)]
fn outer_disk_entropy(key_id: &[u8; 16], disk_serial: &[u8]) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(b"rshell/mk/disk/v1\0");
    hash.update(key_id);
    hash.update(disk_serial);
    hash.finalize().into()
}

#[cfg(windows)]
#[derive(Clone)]
struct ParsedMasterHeader {
    mode: ProtectionMode,
    key_id: [u8; 16],
    usb_slot_id: [u8; 16],
    kdf_salt: [u8; SALT_LEN],
    nonce: [u8; NONCE_LEN],
    master_ek: [u8; KEM_EK_LEN],
    wrapped_outer_seed: Vec<u8>,
    outer_kem_ct: [u8; KEM_CT_LEN],
    header_len: usize,
}

#[cfg(windows)]
impl ParsedMasterHeader {
    fn usb_slot_uuid(&self) -> Option<Uuid> {
        if self.mode == ProtectionMode::UsbHiddenVolume && self.usb_slot_id != [0u8; 16] {
            Some(Uuid::from_bytes(self.usb_slot_id))
        } else {
            None
        }
    }
}

#[cfg(windows)]
fn parse_master_envelope(bytes: &[u8]) -> Result<(ParsedMasterHeader, &[u8])> {
    const _ASSERT_SIZES: () = {
        assert!(size_of::<Ciphertext<MlKem1024>>() == KEM_CT_LEN);
    };
    let rest = bytes
        .strip_prefix(MASTER_KEY_MAGIC)
        .context("pqc_master.key 文件头无效")?;
    ensure!(
        rest.len() >= 1 + 16 + 16 + SALT_LEN + NONCE_LEN + KEM_EK_LEN + 2,
        "pqc_master.key 长度不足"
    );
    let mode = ProtectionMode::from_u8(rest[0])?;
    let rest = &rest[1..];
    let (key_id, rest) = rest.split_first_chunk::<16>().unwrap();
    let (usb_slot_id, rest) = rest.split_first_chunk::<16>().unwrap();
    let (kdf_salt, rest) = rest.split_first_chunk::<SALT_LEN>().unwrap();
    let (nonce, rest) = rest.split_first_chunk::<NONCE_LEN>().unwrap();
    let (master_ek, rest) = rest.split_first_chunk::<KEM_EK_LEN>().unwrap();
    let (wrapped_len_le, rest) = rest.split_first_chunk::<2>().unwrap();
    let wrapped_len = u16::from_le_bytes(*wrapped_len_le) as usize;
    ensure!(
        (1..=4096).contains(&wrapped_len),
        "pqc_master.key 外层封装长度无效"
    );
    let (wrapped_outer_seed, rest) = rest
        .split_at_checked(wrapped_len)
        .context("pqc_master.key 外层种子数据截断")?;
    let (outer_kem_ct, inner_ct_and_tag) = rest
        .split_first_chunk::<KEM_CT_LEN>()
        .context("pqc_master.key 外层 ML-KEM-1024 密文截断")?;
    ensure!(
        inner_ct_and_tag.len() == 80 + TAG_LEN,
        "pqc_master.key 内层载荷长度无效"
    );
    let header_len = bytes.len() - inner_ct_and_tag.len();
    Ok((
        ParsedMasterHeader {
            mode,
            key_id: *key_id,
            usb_slot_id: *usb_slot_id,
            kdf_salt: *kdf_salt,
            nonce: *nonce,
            master_ek: *master_ek,
            wrapped_outer_seed: wrapped_outer_seed.to_vec(),
            outer_kem_ct: *outer_kem_ct,
            header_len,
        },
        inner_ct_and_tag,
    ))
}

#[cfg(windows)]
enum ModeFactor<'a> {
    DpapiOnly,
    MasterPasswordFactor(&'a [u8; 32]),
    UsbFactor { slot_id: Uuid, k_usb: &'a [u8; 32] },
}

#[cfg(windows)]
fn seal_master_envelope_with_disk(
    key_id: &[u8; 16],
    master_kem_seed: &[u8; 64],
    factor: ModeFactor<'_>,
    kdf_salt_override: Option<[u8; SALT_LEN]>,
    disk_serial: &[u8],
) -> Result<Vec<u8>> {
    let rng = SystemRandom::new();
    let mut outer_seed = Zeroizing::new(Seed::default());
    let mut outer_rand = Zeroizing::new(B32::default());
    let mut kdf_salt = [0u8; SALT_LEN];
    let mut nonce = [0u8; NONCE_LEN];
    rng.fill(outer_seed.as_mut_slice())
        .and_then(|_| rng.fill(outer_rand.as_mut_slice()))
        .and_then(|_| rng.fill(&mut kdf_salt))
        .and_then(|_| rng.fill(&mut nonce))
        .map_err(|_| anyhow::anyhow!("生成主密钥封装随机数失败"))?;
    if let Some(fixed_salt) = kdf_salt_override {
        kdf_salt = fixed_salt;
    }

    // 1. Derive Master ML-KEM-1024 public encapsulation key for header AAD.
    let mut seed_arr = Zeroizing::new(Seed::default());
    seed_arr.as_mut_slice().copy_from_slice(master_kem_seed);
    let master_dk = DecapsulationKey::from_seed(*seed_arr);
    let master_ek_bytes = master_dk.encapsulation_key().to_bytes();

    // 2. Outer hardware-bound layer (ALL 3 MODES): DPAPI(disk_serial) + ML-KEM-1024.
    let disk_entropy = outer_disk_entropy(key_id, disk_serial);
    let wrapped_outer_seed = crate::credentials::dpapi(&disk_entropy, outer_seed.as_slice(), true)
        .context("封装本机系统盘绑定层失败")?;
    let outer_dk = DecapsulationKey::from_seed(*outer_seed);
    let (outer_kem_ct, ss_disk_pq) = outer_dk
        .encapsulation_key()
        .encapsulate_deterministic(&outer_rand);
    let ss_disk_pq = Zeroizing::new(ss_disk_pq);

    // 3. Mode-specific KEK derivation via HKDF-SHA256.
    let (mode, usb_slot_bytes, kek) = match factor {
        ModeFactor::DpapiOnly => {
            let kek = hkdf_sha256_32(ss_disk_pq.as_slice(), &kdf_salt, &[b"rshell/mk/mode1/v1"])?;
            (ProtectionMode::WindowsDpapi, [0u8; 16], kek)
        }
        ModeFactor::MasterPasswordFactor(k_pwd) => {
            let mut ikm = Zeroizing::new([0u8; 64]);
            ikm[..32].copy_from_slice(ss_disk_pq.as_slice());
            ikm[32..].copy_from_slice(k_pwd);
            let kek = hkdf_sha256_32(ikm.as_ref(), &kdf_salt, &[b"rshell/mk/mode2/v1"])?;
            (ProtectionMode::MasterPassword, [0u8; 16], kek)
        }
        ModeFactor::UsbFactor { slot_id, k_usb } => {
            let mut ikm = Zeroizing::new([0u8; 64]);
            ikm[..32].copy_from_slice(ss_disk_pq.as_slice());
            ikm[32..].copy_from_slice(k_usb);
            let kek = hkdf_sha256_32(ikm.as_ref(), &kdf_salt, &[b"rshell/mk/mode3/v1"])?;
            (ProtectionMode::UsbHiddenVolume, *slot_id.as_bytes(), kek)
        }
    };

    // 4. Assemble full header (protected by AES-256-GCM AAD).
    let wrapped_len =
        u16::try_from(wrapped_outer_seed.len()).context("外层 DPAPI 封装超出长度上限")?;
    let mut out = Vec::with_capacity(
        MASTER_KEY_MAGIC.len()
            + 1
            + 16
            + 16
            + SALT_LEN
            + NONCE_LEN
            + KEM_EK_LEN
            + 2
            + wrapped_outer_seed.len()
            + KEM_CT_LEN
            + 80
            + TAG_LEN,
    );
    out.extend_from_slice(MASTER_KEY_MAGIC);
    out.push(mode.as_u8());
    out.extend_from_slice(key_id);
    out.extend_from_slice(&usb_slot_bytes);
    out.extend_from_slice(&kdf_salt);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(master_ek_bytes.as_slice());
    out.extend_from_slice(&wrapped_len.to_le_bytes());
    out.extend_from_slice(&wrapped_outer_seed);
    out.extend_from_slice(outer_kem_ct.as_slice());

    // 5. Encrypt inner master payload: master_kem_seed (64B) || verify_key_id (16B).
    let mut inner_buf = Zeroizing::new([0u8; 80]);
    inner_buf[..64].copy_from_slice(master_kem_seed);
    inner_buf[64..80].copy_from_slice(key_id);

    let key = aead_key(&kek)?;
    let tag = key
        .seal_in_place_separate_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(out.as_slice()),
            inner_buf.as_mut(),
        )
        .map_err(|_| anyhow::anyhow!("加密 pqc_master.key 内层载荷失败"))?;
    out.extend_from_slice(inner_buf.as_ref());
    out.extend_from_slice(tag.as_ref());
    Ok(out)
}

#[cfg(windows)]
fn open_master_envelope_with_disk(
    envelope: &[u8],
    extra_factor: Option<&[u8; 32]>,
    disk_serial: &[u8],
) -> Result<(ParsedMasterHeader, Zeroizing<[u8; 64]>)> {
    let (header, inner_ct_and_tag) = parse_master_envelope(envelope)?;

    // 1. Unseal outer hardware-bound layer (mandatory in ALL 3 modes).
    let disk_entropy = outer_disk_entropy(&header.key_id, disk_serial);
    let outer_seed_raw =
        crate::credentials::dpapi(&disk_entropy, &header.wrapped_outer_seed, false).context(
            "无法解封 pqc_master.key 的本机硬件绑定层；请确认当前 Windows 用户与系统盘未变更，跨电脑迁移请导入 .rkm 密钥备份",
        )?;
    let outer_seed = Zeroizing::new(
        Seed::try_from(outer_seed_raw.as_slice())
            .map_err(|_| anyhow::anyhow!("pqc_master.key 外层 ML-KEM 种子长度无效"))?,
    );
    let outer_dk = DecapsulationKey::from_seed(*outer_seed);
    let ss_disk_pq = Zeroizing::new(outer_dk.decapsulate(&header.outer_kem_ct.into()));

    // 2. Derive Mode KEK.
    let kek = match header.mode {
        ProtectionMode::WindowsDpapi => hkdf_sha256_32(
            ss_disk_pq.as_slice(),
            &header.kdf_salt,
            &[b"rshell/mk/mode1/v1"],
        )?,
        ProtectionMode::MasterPassword => {
            let k_pwd = extra_factor.context("当前已启用主密码加密，请输入主密码解锁")?;
            let mut ikm = Zeroizing::new([0u8; 64]);
            ikm[..32].copy_from_slice(ss_disk_pq.as_slice());
            ikm[32..].copy_from_slice(k_pwd);
            hkdf_sha256_32(ikm.as_ref(), &header.kdf_salt, &[b"rshell/mk/mode2/v1"])?
        }
        ProtectionMode::UsbHiddenVolume => {
            let k_usb =
                extra_factor.context("当前已启用 U 盘隐藏分区加密，请插入绑定的 U 盘钥匙解锁")?;
            let mut ikm = Zeroizing::new([0u8; 64]);
            ikm[..32].copy_from_slice(ss_disk_pq.as_slice());
            ikm[32..].copy_from_slice(k_usb);
            hkdf_sha256_32(ikm.as_ref(), &header.kdf_salt, &[b"rshell/mk/mode3/v1"])?
        }
    };

    // 3. Authenticate full header AAD and decrypt inner payload.
    let aad = &envelope[..header.header_len];
    let mut buf = Zeroizing::new(inner_ct_and_tag.to_vec());
    let key = aead_key(&kek)?;
    let plain = key
        .open_in_place(
            Nonce::assume_unique_for_key(header.nonce),
            Aad::from(aad),
            buf.as_mut_slice(),
        )
        .map_err(|_| match header.mode {
            ProtectionMode::MasterPassword => {
                anyhow::anyhow!("主密码错误或主密钥文件完整性校验失败")
            }
            ProtectionMode::UsbHiddenVolume => {
                anyhow::anyhow!("U 盘钥匙不匹配或主密钥文件完整性校验失败")
            }
            ProtectionMode::WindowsDpapi => anyhow::anyhow!("主密钥文件完整性校验失败"),
        })?;
    ensure!(plain.len() == 80, "pqc_master.key 解密载荷长度无效");
    ensure!(
        plain[64..80] == header.key_id,
        "pqc_master.key Key ID 校验不匹配"
    );

    let mut master_seed = Zeroizing::new([0u8; 64]);
    master_seed.copy_from_slice(&plain[..64]);

    // Verify header's public encapsulation key matches the seed.
    let mut seed_arr = Zeroizing::new(Seed::default());
    seed_arr
        .as_mut_slice()
        .copy_from_slice(master_seed.as_ref());
    let dk = DecapsulationKey::from_seed(*seed_arr);
    ensure!(
        dk.encapsulation_key().to_bytes().as_slice() == header.master_ek.as_slice(),
        "pqc_master.key 公钥与主密钥种子不一致"
    );

    Ok((header, master_seed))
}

#[cfg(windows)]
fn atomic_write_file(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let tmp = parent.join(format!(
        ".{}.{}.tmp",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("vault"),
        Uuid::new_v4()
    ));
    let result = (|| -> Result<()> {
        let mut f = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

#[cfg(windows)]
fn read_bounded_file(path: &Path, max_bytes: u64) -> Result<Vec<u8>> {
    let f = File::open(path)?;
    let mut buf = Vec::new();
    f.take(max_bytes + 1).read_to_end(&mut buf)?;
    ensure!(buf.len() as u64 <= max_bytes, "密钥文件超出大小上限");
    Ok(buf)
}

#[cfg(windows)]
struct UnlockedMaster {
    key_id: [u8; 16],
    master_seed: Zeroizing<[u8; 64]>,
    master_dk: DecapsulationKey,
    master_ek_bytes: [u8; KEM_EK_LEN],
    /// Cached `(sha256(wrapped_dek), db_dek)` wiped automatically on `lock_now()`.
    cached_db_dek: Option<([u8; 32], Zeroizing<[u8; 32]>)>,
}

#[cfg(windows)]
impl UnlockedMaster {
    fn from_seed(key_id: [u8; 16], master_seed: Zeroizing<[u8; 64]>) -> Self {
        let mut seed_arr = Zeroizing::new(Seed::default());
        seed_arr
            .as_mut_slice()
            .copy_from_slice(master_seed.as_ref());
        let master_dk = DecapsulationKey::from_seed(*seed_arr);
        let ek = master_dk.encapsulation_key().to_bytes();
        let mut master_ek_bytes = [0u8; KEM_EK_LEN];
        master_ek_bytes.copy_from_slice(ek.as_slice());
        Self {
            key_id,
            master_seed,
            master_dk,
            master_ek_bytes,
            cached_db_dek: None,
        }
    }
}

#[cfg(windows)]
#[derive(Default)]
struct VaultInner {
    header: Option<ParsedMasterHeader>,
    unlocked: Option<UnlockedMaster>,
}

#[cfg(not(windows))]
#[derive(Default)]
struct VaultInner;

/// Thread-safe directory-scoped post-quantum master key vault.
pub struct Vault {
    config_dir: PathBuf,
    inner: RwLock<VaultInner>,
}

pub type LockListenerId = u64;
type LockCallback = Arc<Mutex<Box<dyn Fn() + Send + 'static>>>;

struct VaultRegistry {
    by_dir: HashMap<PathBuf, Arc<Vault>>,
    active_dir: Option<PathBuf>,
}

fn registry() -> &'static Mutex<VaultRegistry> {
    static REGISTRY: OnceLock<Mutex<VaultRegistry>> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        Mutex::new(VaultRegistry {
            by_dir: HashMap::new(),
            active_dir: None,
        })
    })
}

fn lock_listeners() -> &'static Mutex<Vec<(LockListenerId, LockCallback)>> {
    static LISTENERS: OnceLock<Mutex<Vec<(LockListenerId, LockCallback)>>> = OnceLock::new();
    LISTENERS.get_or_init(|| Mutex::new(Vec::new()))
}

fn normalize_dir_key(dir: &Path) -> PathBuf {
    std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf())
}

impl Vault {
    /// Initialize or retrieve the `Vault` for `config_dir` and mark it as the process-wide active vault.
    pub fn init_global(config_dir: &Path) -> Arc<Self> {
        let vault = Self::for_dir(config_dir);
        let key = normalize_dir_key(config_dir);
        if let Ok(mut reg) = registry().lock() {
            reg.active_dir = Some(key);
        }
        vault
    }

    /// Return the currently active global `Vault`, if initialized.
    pub fn active() -> Option<Arc<Self>> {
        let reg = registry().lock().ok()?;
        let active = reg.active_dir.as_ref()?;
        reg.by_dir.get(active).cloned()
    }

    /// Look up any registered `Vault` in this process whose `key_id` matches `target_key_id`.
    pub fn find_by_key_id(target_key_id: &[u8; 16]) -> Option<Arc<Self>> {
        #[cfg(windows)]
        {
            let candidates: Vec<Arc<Self>> =
                registry().lock().ok()?.by_dir.values().cloned().collect();
            candidates.into_iter().find(|v| {
                v.inner
                    .read()
                    .ok()
                    .and_then(|g| g.header.as_ref().map(|h| h.key_id == *target_key_id))
                    .unwrap_or(false)
            })
        }
        #[cfg(not(windows))]
        {
            let _ = target_key_id;
            None
        }
    }

    /// Register a callback invoked whenever a Windows session lock (`Win + L`), disconnect,
    /// or logoff event auto-locks active Mode 2 (`MasterPassword`) vaults.
    pub fn register_lock_listener(callback: impl Fn() + Send + 'static) -> LockListenerId {
        static NEXT_ID: AtomicU64 = AtomicU64::new(1);
        #[cfg(windows)]
        let _ = crate::windows_luid_session::ensure_session_lock_watcher();
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let wrapped: LockCallback = Arc::new(Mutex::new(Box::new(callback)));
        if let Ok(mut list) = lock_listeners().lock() {
            list.push((id, wrapped));
        }
        id
    }

    pub fn unregister_lock_listener(id: LockListenerId) {
        if let Ok(mut list) = lock_listeners().lock() {
            list.retain(|(entry_id, _)| *entry_id != id);
        }
    }

    /// Invoked automatically on `WM_WTSSESSION_CHANGE` (`WTS_SESSION_LOCK` / `Win + L`,
    /// `WTS_SESSION_LOGOFF`, `WTS_CONSOLE_DISCONNECT`, `WTS_REMOTE_DISCONNECT`).
    /// Immediately wipes `unlocked` key material (`Zeroizing`) for all Mode 2 (`MasterPassword`)
    /// vaults in the registry, deletes their `CRED_PERSIST_SESSION` token from Windows LSA,
    /// and notifies registered UI / Store listeners to repaint and scrub drafts.
    pub fn handle_windows_session_lock_event() {
        #[cfg(windows)]
        {
            let vaults: Vec<Arc<Self>> = registry()
                .lock()
                .map(|r| r.by_dir.values().cloned().collect())
                .unwrap_or_default();
            let mut any_mode2 = false;
            for vault in vaults {
                let mode2_key_id = if let Ok(mut guard) = vault.inner.write() {
                    if let Some(kid) = guard
                        .header
                        .as_ref()
                        .filter(|h| h.mode == ProtectionMode::MasterPassword)
                        .map(|h| h.key_id)
                    {
                        guard.unlocked = None;
                        Some(kid)
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some(key_id) = mode2_key_id {
                    any_mode2 = true;
                    let _ = crate::windows_luid_session::clear_luid_factor(&key_id);
                }
            }
            if any_mode2 {
                let callbacks: Vec<LockCallback> = lock_listeners()
                    .lock()
                    .map(|list| list.iter().map(|(_, cb)| cb.clone()).collect())
                    .unwrap_or_default();
                for cb in callbacks {
                    if let Ok(f) = cb.lock() {
                        f();
                    }
                }
            }
        }
    }

    /// Get or open the `Vault` scoped to `config_dir`.
    /// If `pqc_master.key` already exists on disk, loads its header and auto-unlocks
    /// when Mode 1 (DPAPI), Mode 2 (active LUID session token), or Mode 3 (inserted USB key) permits.
    pub fn for_dir(config_dir: &Path) -> Arc<Self> {
        #[cfg(windows)]
        let _ = crate::windows_luid_session::ensure_session_lock_watcher();
        let key = normalize_dir_key(config_dir);
        if let Ok(reg) = registry().lock()
            && let Some(existing) = reg.by_dir.get(&key)
        {
            return existing.clone();
        }
        let vault = Arc::new(Self {
            config_dir: config_dir.to_path_buf(),
            inner: RwLock::new(VaultInner::default()),
        });
        #[cfg(windows)]
        let _ = vault.reload_from_disk();
        let mut reg = registry().lock().unwrap();
        let entry = reg
            .by_dir
            .entry(key.clone())
            .or_insert_with(|| vault.clone())
            .clone();
        if reg.active_dir.is_none() {
            reg.active_dir = Some(key);
        }
        entry
    }

    pub fn config_dir(&self) -> &Path {
        &self.config_dir
    }

    pub fn master_key_path(&self) -> PathBuf {
        self.config_dir.join(MASTER_KEY_FILE)
    }

    /// Immediately wipe all unlocked master key material and cached `DB_DEK` from RAM (`Zeroizing`).
    pub fn lock_now(&self) {
        #[cfg(windows)]
        if let Ok(mut guard) = self.inner.write() {
            guard.unlocked = None;
        }
    }

    /// Lock vault in RAM and optionally purge Mode 2's volatile LUID session token.
    pub fn lock_with_options(&self, clear_session_token: bool) -> Result<VaultStatus> {
        #[cfg(windows)]
        {
            let key_id = {
                let mut guard = self
                    .inner
                    .write()
                    .map_err(|_| anyhow::anyhow!("主密钥锁异常"))?;
                guard.unlocked = None;
                guard.header.as_ref().map(|h| h.key_id)
            };
            if clear_session_token && let Some(id) = key_id {
                crate::windows_luid_session::clear_luid_factor(&id)?;
            }
            Ok(self.status())
        }
        #[cfg(not(windows))]
        {
            let _ = clear_session_token;
            Ok(self.status())
        }
    }

    pub fn is_unlocked(&self) -> bool {
        #[cfg(windows)]
        {
            self.inner
                .read()
                .map(|g| g.unlocked.is_some())
                .unwrap_or(false)
        }
        #[cfg(not(windows))]
        {
            false
        }
    }

    pub fn mode(&self) -> ProtectionMode {
        #[cfg(windows)]
        {
            self.inner
                .read()
                .ok()
                .and_then(|g| g.header.as_ref().map(|h| h.mode))
                .unwrap_or(ProtectionMode::WindowsDpapi)
        }
        #[cfg(not(windows))]
        {
            ProtectionMode::WindowsDpapi
        }
    }

    pub fn status(&self) -> VaultStatus {
        #[cfg(windows)]
        {
            let path = self.master_key_path();
            if let Ok(g) = self.inner.read()
                && g.header.is_none()
                && path.exists()
            {
                drop(g);
                let _ = self.reload_from_disk();
            }
            let guard = self.inner.read().unwrap();
            if let Some(header) = &guard.header {
                let usb_slot_id = header.usb_slot_uuid();
                let usb_key_present = usb_slot_id.is_some_and(usb_slot_present_check);
                return VaultStatus {
                    initialized: true,
                    unlocked: guard.unlocked.is_some(),
                    mode: header.mode,
                    key_id: Some(Uuid::from_bytes(header.key_id)),
                    key_fingerprint: ek_fingerprint(&header.master_ek),
                    usb_slot_id,
                    usb_key_present,
                    master_key_path: path,
                };
            }
            VaultStatus {
                initialized: false,
                unlocked: false,
                mode: ProtectionMode::WindowsDpapi,
                key_id: None,
                key_fingerprint: String::new(),
                usb_slot_id: None,
                usb_key_present: false,
                master_key_path: path,
            }
        }
        #[cfg(not(windows))]
        {
            VaultStatus {
                initialized: false,
                unlocked: false,
                mode: ProtectionMode::WindowsDpapi,
                key_id: None,
                key_fingerprint: String::new(),
                usb_slot_id: None,
                usb_key_present: false,
                master_key_path: self.master_key_path(),
            }
        }
    }
}

#[cfg(windows)]
fn usb_slot_present_check(slot_id: Uuid) -> bool {
    #[cfg(test)]
    if let Some(present) = test_usb_hook::check_present(slot_id) {
        return present;
    }
    usb_backend::is_slot_present(slot_id)
}

#[cfg(windows)]
fn usb_slot_read_key(slot_id: Uuid) -> Result<Zeroizing<[u8; 32]>> {
    #[cfg(test)]
    if let Some(res) = test_usb_hook::read_slot(slot_id) {
        return res;
    }
    usb_backend::read_slot(slot_id)
}

#[cfg(windows)]
mod usb_backend {
    use anyhow::Result;
    use uuid::Uuid;
    use zeroize::Zeroizing;

    pub(super) fn is_slot_present(slot_id: Uuid) -> bool {
        crate::windows_usb_key::is_usb_slot_present(slot_id)
    }

    pub(super) fn read_slot(slot_id: Uuid) -> Result<Zeroizing<[u8; 32]>> {
        crate::windows_usb_key::read_usb_slot(slot_id)
    }
}

#[cfg(all(windows, test))]
mod test_usb_hook {
    use anyhow::Result;
    use std::{
        collections::HashMap,
        sync::{Mutex, OnceLock},
    };
    use uuid::Uuid;
    use zeroize::Zeroizing;

    fn slots() -> &'static Mutex<HashMap<Uuid, Option<[u8; 32]>>> {
        static SLOTS: OnceLock<Mutex<HashMap<Uuid, Option<[u8; 32]>>>> = OnceLock::new();
        SLOTS.get_or_init(|| Mutex::new(HashMap::new()))
    }

    pub(super) fn register_inserted(slot_id: Uuid, key: [u8; 32]) {
        slots().lock().unwrap().insert(slot_id, Some(key));
    }

    pub(super) fn simulate_unplug(slot_id: Uuid) {
        slots().lock().unwrap().insert(slot_id, None);
    }

    pub(super) fn unregister(slot_id: Uuid) {
        slots().lock().unwrap().remove(&slot_id);
    }

    pub(super) fn check_present(slot_id: Uuid) -> Option<bool> {
        slots().lock().unwrap().get(&slot_id).map(Option::is_some)
    }

    pub(super) fn read_slot(slot_id: Uuid) -> Option<Result<Zeroizing<[u8; 32]>>> {
        let map = slots().lock().unwrap();
        let entry = map.get(&slot_id)?;
        Some(match entry {
            Some(bytes) => Ok(Zeroizing::new(*bytes)),
            None => Err(anyhow::anyhow!("模拟 U 盘已拔出")),
        })
    }
}

#[cfg(windows)]
impl Vault {
    /// Ensure `pqc_master.key` exists on disk (creating a Mode 1 DPAPI hardware-bound master key on
    /// first run) and return its current status. Does NOT bypass a locked Mode 2 or Mode 3 vault.
    pub fn ensure_initialized(&self) -> Result<VaultStatus> {
        let path = self.master_key_path();
        if path.exists() {
            let has_header = self
                .inner
                .read()
                .map(|g| g.header.is_some())
                .unwrap_or(false);
            if !has_header {
                self.reload_from_disk()?;
            }
            return Ok(self.status());
        }

        let rng = SystemRandom::new();
        let key_id = *Uuid::new_v4().as_bytes();
        let mut master_seed = Zeroizing::new([0u8; 64]);
        rng.fill(master_seed.as_mut())
            .map_err(|_| anyhow::anyhow!("生成后量子主密钥种子失败"))?;
        let disk_serial = crate::credentials::windows_password_encryption::system_disk_serial()?;
        let envelope = seal_master_envelope_with_disk(
            &key_id,
            &master_seed,
            ModeFactor::DpapiOnly,
            None,
            &disk_serial,
        )?;
        atomic_write_file(&path, &envelope)?;
        let (header, _) = parse_master_envelope(&envelope)?;
        let unlocked = UnlockedMaster::from_seed(key_id, master_seed);
        let mut guard = self
            .inner
            .write()
            .map_err(|_| anyhow::anyhow!("主密钥锁异常"))?;
        guard.header = Some(header);
        guard.unlocked = Some(unlocked);
        drop(guard);
        Ok(self.status())
    }

    /// Reload `pqc_master.key` from disk and auto-unlock if Mode 1, or Mode 2 with active LUID session,
    /// or Mode 3 with inserted USB key.
    pub fn reload_from_disk(&self) -> Result<VaultStatus> {
        let path = self.master_key_path();
        if !path.exists() {
            if let Ok(mut guard) = self.inner.write() {
                guard.header = None;
                guard.unlocked = None;
            }
            return Ok(self.status());
        }
        let raw = read_bounded_file(&path, MAX_MASTER_KEY_FILE)?;
        let (header, _) = parse_master_envelope(&raw)?;
        let disk_serial = crate::credentials::windows_password_encryption::system_disk_serial()?;

        let unlocked = match header.mode {
            ProtectionMode::WindowsDpapi => {
                let (_, seed) = open_master_envelope_with_disk(&raw, None, &disk_serial)?;
                Some(UnlockedMaster::from_seed(header.key_id, seed))
            }
            ProtectionMode::MasterPassword => {
                if let Ok(Some(k_pwd)) =
                    crate::windows_luid_session::load_luid_factor(&header.key_id)
                    && let Ok((_, seed)) =
                        open_master_envelope_with_disk(&raw, Some(&k_pwd), &disk_serial)
                {
                    Some(UnlockedMaster::from_seed(header.key_id, seed))
                } else {
                    None
                }
            }
            ProtectionMode::UsbHiddenVolume => {
                if let Some(slot_id) = header.usb_slot_uuid()
                    && let Ok(k_usb) = usb_slot_read_key(slot_id)
                    && let Ok((_, seed)) =
                        open_master_envelope_with_disk(&raw, Some(&k_usb), &disk_serial)
                {
                    Some(UnlockedMaster::from_seed(header.key_id, seed))
                } else {
                    None
                }
            }
        };

        let mut guard = self
            .inner
            .write()
            .map_err(|_| anyhow::anyhow!("主密钥锁异常"))?;
        guard.header = Some(header);
        guard.unlocked = unlocked;
        drop(guard);
        Ok(self.status())
    }

    /// Unlock a Mode 2 (`MasterPassword`) vault using the user's master password,
    /// saving the derived `K_pwd` into the current Windows Logon LUID `CRED_PERSIST_SESSION` store.
    pub fn unlock_with_password(&self, password: &str) -> Result<VaultStatus> {
        let path = self.master_key_path();
        let raw =
            read_bounded_file(&path, MAX_MASTER_KEY_FILE).context("读取 pqc_master.key 失败")?;
        let (header, _) = parse_master_envelope(&raw)?;
        ensure!(
            header.mode == ProtectionMode::MasterPassword,
            "当前主密钥并非主密码保护模式"
        );
        let k_pwd = argon2id_derive_32(password, &header.kdf_salt)?;
        let disk_serial = crate::credentials::windows_password_encryption::system_disk_serial()?;
        let (verified_header, seed) =
            open_master_envelope_with_disk(&raw, Some(&k_pwd), &disk_serial)?;
        crate::windows_luid_session::save_luid_factor(&verified_header.key_id, &k_pwd)?;

        let unlocked = UnlockedMaster::from_seed(verified_header.key_id, seed);
        let mut guard = self
            .inner
            .write()
            .map_err(|_| anyhow::anyhow!("主密钥锁异常"))?;
        guard.header = Some(verified_header);
        guard.unlocked = Some(unlocked);
        drop(guard);
        Ok(self.status())
    }

    /// Verify `password` against an on-disk Mode 2 `pqc_master.key` without altering session state.
    pub fn verify_master_password(&self, password: &str) -> Result<()> {
        let raw = read_bounded_file(&self.master_key_path(), MAX_MASTER_KEY_FILE)
            .context("读取 pqc_master.key 失败")?;
        let (header, _) = parse_master_envelope(&raw)?;
        ensure!(
            header.mode == ProtectionMode::MasterPassword,
            "当前主密钥并非主密码保护模式"
        );
        let k_pwd = argon2id_derive_32(password, &header.kdf_salt)?;
        let disk_serial = crate::credentials::windows_password_encryption::system_disk_serial()?;
        let _ = open_master_envelope_with_disk(&raw, Some(&k_pwd), &disk_serial)?;
        Ok(())
    }

    /// Unlock a Mode 3 (`UsbHiddenVolume`) vault by reading the bound 256-bit USB hidden volume slot.
    pub fn unlock_with_usb(&self) -> Result<VaultStatus> {
        let raw = read_bounded_file(&self.master_key_path(), MAX_MASTER_KEY_FILE)
            .context("读取 pqc_master.key 失败")?;
        let (header, _) = parse_master_envelope(&raw)?;
        let slot_id = header
            .usb_slot_uuid()
            .context("当前主密钥并非 U 盘隐藏分区加密模式")?;
        let k_usb = usb_slot_read_key(slot_id)
            .context("未检测到匹配的 U 盘隐藏分区钥匙，请插入绑定的 U 盘")?;
        self.unlock_with_usb_factor(&k_usb)
    }

    pub fn unlock_with_usb_factor(&self, k_usb: &[u8; 32]) -> Result<VaultStatus> {
        let raw = read_bounded_file(&self.master_key_path(), MAX_MASTER_KEY_FILE)
            .context("读取 pqc_master.key 失败")?;
        let (header, _) = parse_master_envelope(&raw)?;
        ensure!(
            header.mode == ProtectionMode::UsbHiddenVolume,
            "当前主密钥并非 U 盘隐藏分区加密模式"
        );
        let disk_serial = crate::credentials::windows_password_encryption::system_disk_serial()?;
        let (verified_header, seed) =
            open_master_envelope_with_disk(&raw, Some(k_usb), &disk_serial)?;
        let unlocked = UnlockedMaster::from_seed(verified_header.key_id, seed);
        let mut guard = self
            .inner
            .write()
            .map_err(|_| anyhow::anyhow!("主密钥锁异常"))?;
        guard.header = Some(verified_header);
        guard.unlocked = Some(unlocked);
        drop(guard);
        Ok(self.status())
    }

    /// Poll Mode 3 USB key presence (for 1s hotplug check):
    /// - If unlocked in Mode 3 and USB key was unplugged -> immediately calls `lock_now()` (`Zeroizing` wipe)!
    /// - If locked in Mode 3 and matching USB key was plugged back in -> automatically unlocks!
    pub fn poll_usb_hotplug(&self) -> Result<UsbPollOutcome> {
        let (mode, is_unlocked, slot_id) = {
            let guard = self
                .inner
                .read()
                .map_err(|_| anyhow::anyhow!("主密钥锁异常"))?;
            let Some(h) = &guard.header else {
                return Ok(UsbPollOutcome::NoChange);
            };
            (h.mode, guard.unlocked.is_some(), h.usb_slot_uuid())
        };
        if mode != ProtectionMode::UsbHiddenVolume {
            return Ok(UsbPollOutcome::NoChange);
        }
        let Some(slot_id) = slot_id else {
            return Ok(UsbPollOutcome::NoChange);
        };
        let present = usb_slot_present_check(slot_id);
        if is_unlocked && !present {
            self.lock_now();
            return Ok(UsbPollOutcome::LockedOnUnplug(self.status()));
        }
        if !is_unlocked && present && self.unlock_with_usb().is_ok() {
            return Ok(UsbPollOutcome::UnlockedOnInsert(self.status()));
        }
        Ok(UsbPollOutcome::NoChange)
    }

    fn current_unlocked_seed_and_mode(
        &self,
    ) -> Result<([u8; 16], Zeroizing<[u8; 64]>, ProtectionMode)> {
        let _ = self.ensure_initialized()?;
        let guard = self
            .inner
            .read()
            .map_err(|_| anyhow::anyhow!("主密钥锁异常"))?;
        let unlocked = guard
            .unlocked
            .as_ref()
            .context("数据保险库已锁定，请先解锁主密钥后再切换保护方式或导出密钥")?;
        let mode = guard
            .header
            .as_ref()
            .map(|h| h.mode)
            .unwrap_or(ProtectionMode::WindowsDpapi);
        Ok((unlocked.key_id, unlocked.master_seed.clone(), mode))
    }

    fn verify_current_mode_before_rewrap(
        &self,
        prev_mode: ProtectionMode,
        current_password: Option<&str>,
    ) -> Result<()> {
        if prev_mode == ProtectionMode::MasterPassword {
            let cur = current_password
                .filter(|s| !s.is_empty())
                .context("当前已启用主密码加密，修改或切换保护方式前必须验证当前主密码")?;
            self.verify_master_password(cur)?;
        }
        Ok(())
    }

    /// Zero-reencryption mode switch back to Mode 1 (`WindowsDpapi`).
    /// Keeps `key_id` and `master_kem_seed` unchanged, rewrapping only `pqc_master.key`.
    pub fn switch_to_dpapi(&self, current_password: Option<&str>) -> Result<VaultStatus> {
        let (key_id, master_seed, prev_mode) = self.current_unlocked_seed_and_mode()?;
        self.verify_current_mode_before_rewrap(prev_mode, current_password)?;
        let disk_serial = crate::credentials::windows_password_encryption::system_disk_serial()?;
        let envelope = seal_master_envelope_with_disk(
            &key_id,
            &master_seed,
            ModeFactor::DpapiOnly,
            None,
            &disk_serial,
        )?;
        atomic_write_file(&self.master_key_path(), &envelope)?;
        let _ = crate::windows_luid_session::clear_luid_factor(&key_id);
        let (header, _) = parse_master_envelope(&envelope)?;
        let mut guard = self
            .inner
            .write()
            .map_err(|_| anyhow::anyhow!("主密钥锁异常"))?;
        guard.header = Some(header);
        if guard.unlocked.is_none() {
            guard.unlocked = Some(UnlockedMaster::from_seed(key_id, master_seed));
        }
        drop(guard);
        Ok(self.status())
    }

    /// Zero-reencryption mode switch (or master password change) to Mode 2 (`MasterPassword`).
    /// Automatically migrates any legacy `RSHELL-PQ-1` / DPAPI / plaintext SQLite records first
    /// (touching 0 bytes if already migrated), then rewraps `pqc_master.key` with unchanged `key_id`.
    pub fn switch_to_master_password(
        &self,
        new_password: &str,
        current_password: Option<&str>,
    ) -> Result<VaultStatus> {
        ensure!(
            valid_password(new_password),
            "主密码须至少 8 个字符且不超过 1024 字节，且不能全为空白"
        );
        let (key_id, master_seed, prev_mode) = self.current_unlocked_seed_and_mode()?;
        self.verify_current_mode_before_rewrap(prev_mode, current_password)?;
        let _ = migrate_all_to_pq2(&self.config_dir)?;

        let rng = SystemRandom::new();
        let mut kdf_salt = [0u8; SALT_LEN];
        rng.fill(&mut kdf_salt)
            .map_err(|_| anyhow::anyhow!("生成 Argon2id 盐值失败"))?;
        let k_pwd = argon2id_derive_32(new_password, &kdf_salt)?;
        let disk_serial = crate::credentials::windows_password_encryption::system_disk_serial()?;
        let envelope = seal_master_envelope_with_disk(
            &key_id,
            &master_seed,
            ModeFactor::MasterPasswordFactor(&k_pwd),
            Some(kdf_salt),
            &disk_serial,
        )?;
        atomic_write_file(&self.master_key_path(), &envelope)?;
        crate::windows_luid_session::save_luid_factor(&key_id, &k_pwd)?;

        let (header, _) = parse_master_envelope(&envelope)?;
        let mut guard = self
            .inner
            .write()
            .map_err(|_| anyhow::anyhow!("主密钥锁异常"))?;
        guard.header = Some(header);
        if guard.unlocked.is_none() {
            guard.unlocked = Some(UnlockedMaster::from_seed(key_id, master_seed));
        }
        drop(guard);
        Ok(self.status())
    }

    /// Provision a 256-bit random slot on `disk_number` (reusing an existing 16MB hidden volume
    /// without UAC, or invoking the elevated 16MB hidden volume helper) and switch `pqc_master.key`
    /// to Mode 3 (`UsbHiddenVolume`) with zero data re-encryption.
    pub fn provision_and_switch_to_usb_key(
        &self,
        disk_number: u32,
        allow_destructive_reinit: bool,
        current_password: Option<&str>,
    ) -> Result<VaultStatus> {
        let (key_id, master_seed, prev_mode) = self.current_unlocked_seed_and_mode()?;
        self.verify_current_mode_before_rewrap(prev_mode, current_password)?;
        let _ = migrate_all_to_pq2(&self.config_dir)?;
        let (slot_id, k_usb) =
            crate::windows_usb_key::provision_usb_key(disk_number, allow_destructive_reinit)?;
        self.rewrap_to_usb_key_verified(key_id, master_seed, slot_id, &k_usb)
    }

    /// Zero-reencryption mode switch to Mode 3 (`UsbHiddenVolume`) using a provisioned USB key slot.
    /// Automatically migrates any legacy records first (touching 0 bytes if already migrated),
    /// then rewraps `pqc_master.key` with unchanged `key_id`.
    pub fn switch_to_usb_key_with_factor(
        &self,
        slot_id: Uuid,
        k_usb: &[u8; 32],
        current_password: Option<&str>,
    ) -> Result<VaultStatus> {
        ensure!(!slot_id.is_nil(), "U 盘密钥槽 ID 不能为空");
        let (key_id, master_seed, prev_mode) = self.current_unlocked_seed_and_mode()?;
        self.verify_current_mode_before_rewrap(prev_mode, current_password)?;
        let _ = migrate_all_to_pq2(&self.config_dir)?;
        self.rewrap_to_usb_key_verified(key_id, master_seed, slot_id, k_usb)
    }

    fn rewrap_to_usb_key_verified(
        &self,
        key_id: [u8; 16],
        master_seed: Zeroizing<[u8; 64]>,
        slot_id: Uuid,
        k_usb: &[u8; 32],
    ) -> Result<VaultStatus> {
        ensure!(!slot_id.is_nil(), "U 盘密钥槽 ID 不能为空");
        let disk_serial = crate::credentials::windows_password_encryption::system_disk_serial()?;
        let envelope = seal_master_envelope_with_disk(
            &key_id,
            &master_seed,
            ModeFactor::UsbFactor { slot_id, k_usb },
            None,
            &disk_serial,
        )?;
        atomic_write_file(&self.master_key_path(), &envelope)?;
        let _ = crate::windows_luid_session::clear_luid_factor(&key_id);

        let (header, _) = parse_master_envelope(&envelope)?;
        let mut guard = self
            .inner
            .write()
            .map_err(|_| anyhow::anyhow!("主密钥锁异常"))?;
        guard.header = Some(header);
        if guard.unlocked.is_none() {
            guard.unlocked = Some(UnlockedMaster::from_seed(key_id, master_seed));
        }
        drop(guard);
        Ok(self.status())
    }

    /// Export `{ key_id, master_kem_seed }` to a portable `.rkm` backup file encrypted purely with
    /// `Argon2id(65536 KiB, t=3, p=4) + AES-256-GCM` (NO local DPAPI, safe for cross-PC migration).
    /// Re-verifies master password if Mode 2, or checks physical USB key presence if Mode 3.
    pub fn export_portable_key(
        &self,
        destination: &Path,
        transfer_password: &str,
        current_master_password: Option<&str>,
    ) -> Result<()> {
        ensure!(
            valid_password(transfer_password),
            "传输保护密码须至少 8 个字符且不超过 1024 字节，且不能全为空白"
        );
        let (key_id, master_seed, mode) = self.current_unlocked_seed_and_mode()?;
        match mode {
            ProtectionMode::WindowsDpapi => {}
            ProtectionMode::MasterPassword => {
                let cur = current_master_password
                    .filter(|s| !s.is_empty())
                    .context("当前已启用主密码加密，导出密钥前必须重新验证当前主密码")?;
                self.verify_master_password(cur)?;
            }
            ProtectionMode::UsbHiddenVolume => {
                let slot_id = self
                    .inner
                    .read()
                    .ok()
                    .and_then(|g| {
                        g.header
                            .as_ref()
                            .and_then(ParsedMasterHeader::usb_slot_uuid)
                    })
                    .context("U 盘密钥槽元数据缺失")?;
                let k_usb = usb_slot_read_key(slot_id)
                    .context("导出密钥前必须插入当前绑定的 U 盘钥匙进行在位校验")?;
                let raw = read_bounded_file(&self.master_key_path(), MAX_MASTER_KEY_FILE)?;
                let disk_serial =
                    crate::credentials::windows_password_encryption::system_disk_serial()?;
                let _ = open_master_envelope_with_disk(&raw, Some(&k_usb), &disk_serial)?;
            }
        }

        let rkm_bytes = encode_rkm_bytes(&key_id, &master_seed, transfer_password)?;
        atomic_write_file(destination, &rkm_bytes).context("保存便携密钥备份文件 (.rkm) 失败")
    }

    /// Import `{ key_id, master_kem_seed }` from a portable `.rkm` backup file and bind it to
    /// the local machine's `pqc_master.key` in Mode 1 (`ML-KEM-1024 Seed + DPAPI(local_disk_serial)`).
    pub fn import_portable_key(
        &self,
        source: &Path,
        transfer_password: &str,
    ) -> Result<VaultStatus> {
        ensure!(
            valid_password(transfer_password),
            "传输保护密码须至少 8 个字符且不超过 1024 字节"
        );
        let raw = read_bounded_file(source, MAX_RKM_FILE).context("无法读取 .rkm 密钥备份文件")?;
        let (key_id, master_seed) = decode_rkm_bytes(&raw, transfer_password)?;

        let prev_key_id = self
            .inner
            .read()
            .ok()
            .and_then(|g| g.header.as_ref().map(|h| h.key_id));
        let disk_serial = crate::credentials::windows_password_encryption::system_disk_serial()?;
        let envelope = seal_master_envelope_with_disk(
            &key_id,
            &master_seed,
            ModeFactor::DpapiOnly,
            None,
            &disk_serial,
        )?;
        atomic_write_file(&self.master_key_path(), &envelope)?;

        if let Some(old_id) = prev_key_id {
            let _ = crate::windows_luid_session::clear_luid_factor(&old_id);
        }
        let _ = crate::windows_luid_session::clear_luid_factor(&key_id);

        let (header, _) = parse_master_envelope(&envelope)?;
        let unlocked = UnlockedMaster::from_seed(key_id, master_seed);
        let mut guard = self
            .inner
            .write()
            .map_err(|_| anyhow::anyhow!("主密钥锁异常"))?;
        guard.header = Some(header);
        guard.unlocked = Some(unlocked);
        drop(guard);
        Ok(self.status())
    }

    /// Seal `plaintext` into an `RSHELL-PQ-2` envelope bound to `identity`:
    /// `b"\xffRSHELL-PQ-2\0" || key_id [16B] || kem_ct [1568B] || nonce [12B] || ciphertext || tag [16B]`.
    pub fn seal_pq2(&self, identity: &[u8], plaintext: &[u8]) -> Result<Vec<u8>> {
        let _ = self.ensure_initialized()?;
        let (key_id, master_ek_bytes) = {
            let guard = self
                .inner
                .read()
                .map_err(|_| anyhow::anyhow!("主密钥锁异常"))?;
            let unlocked = guard
                .unlocked
                .as_ref()
                .context("数据保险库已锁定，请先输入主密码或插入 U 盘钥匙解锁")?;
            (unlocked.key_id, unlocked.master_ek_bytes)
        };
        seal_pq2_with_public_key(&key_id, &master_ek_bytes, identity, plaintext)
    }

    /// Open an `RSHELL-PQ-2` envelope bound to `identity`, requiring an unlocked vault with matching `key_id`.
    pub fn open_pq2(&self, identity: &[u8], envelope: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
        let _ = self.ensure_initialized()?;
        let guard = self
            .inner
            .read()
            .map_err(|_| anyhow::anyhow!("主密钥锁异常"))?;
        let unlocked = guard
            .unlocked
            .as_ref()
            .context("数据保险库已锁定，请先输入主密码或插入 U 盘钥匙解锁")?;
        open_pq2_with_unlocked(unlocked, identity, envelope)
    }

    /// Unseal (or retrieve from `Zeroizing` RAM cache while unlocked) the 32B `DB_DEK` for `command-history.db`.
    pub fn unseal_or_cache_db_dek(&self, wrapped_dek: &[u8]) -> Result<Zeroizing<[u8; 32]>> {
        let _ = self.ensure_initialized()?;
        let digest: [u8; 32] = Sha256::digest(wrapped_dek).into();
        {
            let guard = self
                .inner
                .read()
                .map_err(|_| anyhow::anyhow!("主密钥锁异常"))?;
            let unlocked = guard
                .unlocked
                .as_ref()
                .context("数据保险库已锁定，请先输入主密码或插入 U 盘钥匙解锁")?;
            if let Some((cached_digest, cached_dek)) = &unlocked.cached_db_dek
                && cached_digest == &digest
            {
                return Ok(cached_dek.clone());
            }
        }
        let plain = self.open_pq2(b"rshell/cmd-history/db-dek/v1", wrapped_dek)?;
        ensure!(plain.len() == 32, "SQLite 数据加密密钥 (DB_DEK) 长度无效");
        let mut dek = Zeroizing::new([0u8; 32]);
        dek.copy_from_slice(&plain);
        if let Ok(mut guard) = self.inner.write()
            && let Some(unlocked) = guard.unlocked.as_mut()
        {
            unlocked.cached_db_dek = Some((digest, dek.clone()));
        }
        Ok(dek)
    }

    pub fn current_key_id(&self) -> Result<[u8; 16]> {
        let _ = self.ensure_initialized()?;
        let guard = self
            .inner
            .read()
            .map_err(|_| anyhow::anyhow!("主密钥锁异常"))?;
        guard
            .header
            .as_ref()
            .map(|h| h.key_id)
            .context("主密钥尚未初始化")
    }
}

#[cfg(not(windows))]
impl Vault {
    pub fn ensure_initialized(&self) -> Result<VaultStatus> {
        bail!("后量子主密钥保险库当前仅支持 Windows x64")
    }
    pub fn reload_from_disk(&self) -> Result<VaultStatus> {
        Ok(self.status())
    }
    pub fn unlock_with_password(&self, _password: &str) -> Result<VaultStatus> {
        bail!("后量子主密钥保险库当前仅支持 Windows x64")
    }
    pub fn verify_master_password(&self, _password: &str) -> Result<()> {
        bail!("后量子主密钥保险库当前仅支持 Windows x64")
    }
    pub fn unlock_with_usb(&self) -> Result<VaultStatus> {
        bail!("后量子主密钥保险库当前仅支持 Windows x64")
    }
    pub fn poll_usb_hotplug(&self) -> Result<UsbPollOutcome> {
        Ok(UsbPollOutcome::NoChange)
    }
    pub fn switch_to_dpapi(&self, _current_password: Option<&str>) -> Result<VaultStatus> {
        bail!("后量子主密钥保险库当前仅支持 Windows x64")
    }
    pub fn switch_to_master_password(
        &self,
        _new_password: &str,
        _current_password: Option<&str>,
    ) -> Result<VaultStatus> {
        bail!("后量子主密钥保险库当前仅支持 Windows x64")
    }
    pub fn provision_and_switch_to_usb_key(
        &self,
        _disk_number: u32,
        _allow_destructive_reinit: bool,
        _current_password: Option<&str>,
    ) -> Result<VaultStatus> {
        bail!("后量子主密钥保险库当前仅支持 Windows x64")
    }
    pub fn switch_to_usb_key_with_factor(
        &self,
        _slot_id: Uuid,
        _k_usb: &[u8; 32],
        _current_password: Option<&str>,
    ) -> Result<VaultStatus> {
        bail!("后量子主密钥保险库当前仅支持 Windows x64")
    }
    pub fn export_portable_key(
        &self,
        _destination: &Path,
        _transfer_password: &str,
        _current_master_password: Option<&str>,
    ) -> Result<()> {
        bail!("后量子主密钥保险库当前仅支持 Windows x64")
    }
    pub fn import_portable_key(
        &self,
        _source: &Path,
        _transfer_password: &str,
    ) -> Result<VaultStatus> {
        bail!("后量子主密钥保险库当前仅支持 Windows x64")
    }
}

#[cfg(windows)]
fn encode_rkm_bytes(
    key_id: &[u8; 16],
    master_seed: &[u8; 64],
    transfer_password: &str,
) -> Result<Vec<u8>> {
    let rng = SystemRandom::new();
    let mut salt = [0u8; SALT_LEN];
    let mut nonce = [0u8; NONCE_LEN];
    rng.fill(&mut salt)
        .and_then(|_| rng.fill(&mut nonce))
        .map_err(|_| anyhow::anyhow!("生成 .rkm 导出随机数失败"))?;

    let derived = argon2id_derive_32(transfer_password, &salt)?;
    let key = aead_key(&derived)?;

    let mut header = Vec::with_capacity(RKM_MAGIC.len() + SALT_LEN + NONCE_LEN + 96 + TAG_LEN);
    header.extend_from_slice(RKM_MAGIC);
    header.extend_from_slice(&salt);
    header.extend_from_slice(&nonce);

    let mut payload = Zeroizing::new([0u8; 96]);
    payload[..16].copy_from_slice(key_id);
    payload[16..80].copy_from_slice(master_seed);
    payload[80..96].copy_from_slice(key_id);

    let tag = key
        .seal_in_place_separate_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(header.as_slice()),
            payload.as_mut(),
        )
        .map_err(|_| anyhow::anyhow!("加密 .rkm 便携密钥失败"))?;
    header.extend_from_slice(payload.as_ref());
    header.extend_from_slice(tag.as_ref());
    Ok(header)
}

#[cfg(windows)]
fn decode_rkm_bytes(
    raw: &[u8],
    transfer_password: &str,
) -> Result<([u8; 16], Zeroizing<[u8; 64]>)> {
    let rest = raw
        .strip_prefix(RKM_MAGIC)
        .context("不是有效的 RShell .rkm 密钥备份文件")?;
    let (salt, rest) = rest
        .split_first_chunk::<SALT_LEN>()
        .context(".rkm 盐值格式无效")?;
    let (nonce, ct_and_tag) = rest
        .split_first_chunk::<NONCE_LEN>()
        .context(".rkm 随机数格式无效")?;
    ensure!(
        ct_and_tag.len() == 96 + TAG_LEN,
        ".rkm 密钥备份文件长度无效"
    );

    let derived = argon2id_derive_32(transfer_password, salt)?;
    let key = aead_key(&derived)?;
    let aad_len = RKM_MAGIC.len() + SALT_LEN + NONCE_LEN;
    let mut buf = Zeroizing::new(ct_and_tag.to_vec());
    let plain = key
        .open_in_place(
            Nonce::assume_unique_for_key(*nonce),
            Aad::from(&raw[..aad_len]),
            buf.as_mut_slice(),
        )
        .map_err(|_| anyhow::anyhow!("传输保护密码错误或 .rkm 文件已损坏"))?;
    ensure!(
        plain.len() == 96 && plain[..16] == plain[80..96],
        ".rkm 密钥校验失败"
    );

    let mut key_id = [0u8; 16];
    key_id.copy_from_slice(&plain[..16]);
    let mut master_seed = Zeroizing::new([0u8; 64]);
    master_seed.copy_from_slice(&plain[16..80]);
    Ok((key_id, master_seed))
}

#[cfg(windows)]
fn seal_pq2_with_public_key(
    key_id: &[u8; 16],
    master_ek_bytes: &[u8; KEM_EK_LEN],
    identity: &[u8],
    plaintext: &[u8],
) -> Result<Vec<u8>> {
    let ek = EncapsulationKey::new(&(*master_ek_bytes).into())
        .map_err(|_| anyhow::anyhow!("主密钥 ML-KEM-1024 公钥格式无效"))?;
    let rng = SystemRandom::new();
    let mut randomness = Zeroizing::new(B32::default());
    let mut nonce = [0u8; NONCE_LEN];
    rng.fill(randomness.as_mut_slice())
        .and_then(|_| rng.fill(&mut nonce))
        .map_err(|_| anyhow::anyhow!("生成 RSHELL-PQ-2 随机数失败"))?;

    let (kem_ct, shared_secret) = ek.encapsulate_deterministic(&randomness);
    let shared_secret = Zeroizing::new(shared_secret);
    let derived_key = hkdf_sha256_32(
        shared_secret.as_slice(),
        &nonce,
        &[b"rshell/pq2/v1\0", identity],
    )?;
    let key = aead_key(&derived_key)?;

    let header_len = PQ2_MAGIC.len() + 16 + KEM_CT_LEN + NONCE_LEN;
    let mut out = Vec::with_capacity(header_len + plaintext.len() + TAG_LEN);
    out.extend_from_slice(PQ2_MAGIC);
    out.extend_from_slice(key_id);
    out.extend_from_slice(kem_ct.as_slice());
    out.extend_from_slice(&nonce);

    let mut ciphertext = Zeroizing::new(plaintext.to_vec());
    let tag = key
        .seal_in_place_separate_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(&out[..header_len]),
            ciphertext.as_mut_slice(),
        )
        .map_err(|_| anyhow::anyhow!("RSHELL-PQ-2 数据加密失败"))?;
    out.extend_from_slice(&ciphertext);
    out.extend_from_slice(tag.as_ref());
    Ok(out)
}

#[cfg(windows)]
fn open_pq2_with_unlocked(
    unlocked: &UnlockedMaster,
    identity: &[u8],
    envelope: &[u8],
) -> Result<Zeroizing<Vec<u8>>> {
    let rest = envelope
        .strip_prefix(PQ2_MAGIC)
        .context("RSHELL-PQ-2 凭据文件头无效")?;
    let (env_key_id, rest) = rest
        .split_first_chunk::<16>()
        .context("RSHELL-PQ-2 Key ID 格式无效")?;
    ensure!(
        env_key_id == &unlocked.key_id,
        "加密数据所属主密钥（Key ID）与当前本机主密钥不匹配；如从其他电脑迁移配置，请先导入对应的 .rkm 密钥备份"
    );
    let (kem_ct, rest) = rest
        .split_first_chunk::<KEM_CT_LEN>()
        .context("RSHELL-PQ-2 ML-KEM-1024 密文格式无效")?;
    let (nonce, ct_and_tag) = rest
        .split_first_chunk::<NONCE_LEN>()
        .context("RSHELL-PQ-2 随机数格式无效")?;
    ensure!(ct_and_tag.len() >= TAG_LEN, "RSHELL-PQ-2 认证标签缺失");

    let shared_secret = Zeroizing::new(unlocked.master_dk.decapsulate(&(*kem_ct).into()));
    let derived_key = hkdf_sha256_32(
        shared_secret.as_slice(),
        nonce,
        &[b"rshell/pq2/v1\0", identity],
    )?;
    let key = aead_key(&derived_key)?;
    let header_len = PQ2_MAGIC.len() + 16 + KEM_CT_LEN + NONCE_LEN;
    let mut plaintext = Zeroizing::new(ct_and_tag.to_vec());
    let plain_len = key
        .open_in_place(
            Nonce::assume_unique_for_key(*nonce),
            Aad::from(&envelope[..header_len]),
            plaintext.as_mut_slice(),
        )
        .map_err(|_| anyhow::anyhow!("RSHELL-PQ-2 完整性校验失败"))?
        .len();
    plaintext.truncate(plain_len);
    Ok(plaintext)
}

/// Migrate any legacy `RSHELL-PQ-1`, legacy DPAPI, or plaintext `command-history.db` rows
/// under `config_dir` to `RSHELL-PQ-2` / `DB_DEK`.
/// Files and SQLite rows already encrypted under the current `key_id` are untouched (0 bytes written).
pub fn migrate_all_to_pq2(config_dir: &Path) -> Result<MigrationReport> {
    #[cfg(windows)]
    {
        let vault = Vault::for_dir(config_dir);
        let _ = vault.ensure_initialized()?;
        ensure!(
            vault.is_unlocked(),
            "数据保险库已锁定，请先解锁后再执行加密迁移"
        );
        let key_id = vault.current_key_id()?;
        let credentials_migrated =
            crate::credentials::migrate_directory_to_pq2(&config_dir.join("credentials"), &key_id)?;
        let user_keys_migrated =
            crate::user_keys::migrate_directory_to_pq2(&config_dir.join("keys"), &key_id)?;
        let ai_history_migrated =
            crate::ai::migrate_history_to_pq2(&config_dir.join("ai-history.bin"), &key_id)?;
        let cfg_path = config_dir.join("config.json");
        let jumpserver_migrated = if cfg_path.exists()
            && let Ok(cfg) = crate::config::Config::load(&cfg_path)
            && let Some(saved) = cfg.jumpserver
        {
            crate::jumpserver::credentials::migrate_profile_to_pq2(
                saved.settings.id,
                &vault,
                &key_id,
            )?
        } else {
            0
        };
        let cmd_history_rows_migrated =
            crate::cmd_history::HistoryJournal(config_dir.to_path_buf())
                .migrate_plaintext_to_encrypted()?;

        Ok(MigrationReport {
            credentials_migrated,
            user_keys_migrated,
            ai_history_migrated,
            jumpserver_migrated,
            cmd_history_rows_migrated,
        })
    }
    #[cfg(not(windows))]
    {
        let _ = config_dir;
        Ok(MigrationReport::default())
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::store::Credentials as _;

    static MODE2_TEST_GUARD: Mutex<()> = Mutex::new(());

    fn temp_vault_dir() -> tempfile::TempDir {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/vault-tests");
        std::fs::create_dir_all(&root).unwrap();
        tempfile::tempdir_in(root).unwrap()
    }

    #[test]
    fn all_three_modes_enforce_outer_system_disk_dpapi_binding() {
        let key_id = *Uuid::new_v4().as_bytes();
        let master_seed = [0x5au8; 64];
        let disk_a = b"PHYSICAL-NVME-SN-AAA111";
        let disk_b = b"PHYSICAL-NVME-SN-BBB222";

        // Mode 1: WindowsDpapi
        let env_m1 = seal_master_envelope_with_disk(
            &key_id,
            &master_seed,
            ModeFactor::DpapiOnly,
            None,
            disk_a,
        )
        .unwrap();
        assert_eq!(
            &*open_master_envelope_with_disk(&env_m1, None, disk_a)
                .unwrap()
                .1,
            &master_seed
        );
        assert!(open_master_envelope_with_disk(&env_m1, None, disk_b).is_err());

        // Mode 2: MasterPassword — EVEN WITH THE RIGHT K_pwd, wrong disk_serial MUST fail!
        let salt = [0x33u8; SALT_LEN];
        let k_pwd = argon2id_derive_32("CorrectHorse88!", &salt).unwrap();
        let env_m2 = seal_master_envelope_with_disk(
            &key_id,
            &master_seed,
            ModeFactor::MasterPasswordFactor(&k_pwd),
            Some(salt),
            disk_a,
        )
        .unwrap();
        assert_eq!(
            &*open_master_envelope_with_disk(&env_m2, Some(&k_pwd), disk_a)
                .unwrap()
                .1,
            &master_seed
        );
        assert!(open_master_envelope_with_disk(&env_m2, Some(&k_pwd), disk_b).is_err());
        let wrong_pwd = argon2id_derive_32("WrongPassword99!", &salt).unwrap();
        assert!(open_master_envelope_with_disk(&env_m2, Some(&wrong_pwd), disk_a).is_err());

        // Mode 3: UsbHiddenVolume — EVEN WITH THE RIGHT 256-bit USB key, wrong disk_serial MUST fail!
        let slot_id = Uuid::new_v4();
        let k_usb = [0x9cu8; 32];
        let env_m3 = seal_master_envelope_with_disk(
            &key_id,
            &master_seed,
            ModeFactor::UsbFactor {
                slot_id,
                k_usb: &k_usb,
            },
            None,
            disk_a,
        )
        .unwrap();
        assert_eq!(
            &*open_master_envelope_with_disk(&env_m3, Some(&k_usb), disk_a)
                .unwrap()
                .1,
            &master_seed
        );
        assert!(open_master_envelope_with_disk(&env_m3, Some(&k_usb), disk_b).is_err());
        assert!(open_master_envelope_with_disk(&env_m3, Some(&[0x11u8; 32]), disk_a).is_err());

        // Header AAD tampering must fail AEAD verification.
        let mut tampered = env_m2.clone();
        tampered[MASTER_KEY_MAGIC.len() + 1] ^= 0x01;
        assert!(open_master_envelope_with_disk(&tampered, Some(&k_pwd), disk_a).is_err());
    }

    #[test]
    fn mode_switching_rewraps_only_master_key_with_zero_data_reencryption_and_hotplug_locks() {
        let _guard = MODE2_TEST_GUARD.lock().unwrap_or_else(|e| e.into_inner());
        let dir = temp_vault_dir();
        let vault = Vault::for_dir(dir.path());
        let st1 = vault.ensure_initialized().unwrap();
        assert!(st1.initialized && st1.unlocked);
        assert_eq!(st1.mode, ProtectionMode::WindowsDpapi);
        let original_key_id = st1.key_id.unwrap();

        // Write a credential and a SQLite command history record in Mode 1.
        let cred_id = Uuid::new_v4();
        let mut cred_store =
            crate::credentials::EncryptedCredentials(dir.path().join("credentials"));
        cred_store.write(cred_id, "prod-ssh-secret-pw").unwrap();
        let cred_path = dir
            .path()
            .join("credentials")
            .join(format!("{cred_id}.bin"));
        let cred_bytes_before = std::fs::read(&cred_path).unwrap();

        let journal = crate::cmd_history::HistoryJournal(dir.path().to_path_buf());
        let rec = crate::cmd_history::CommandRecord {
            id: Uuid::new_v4(),
            timestamp_ms: 1_700_000_123_000,
            duration_ms: Some(42),
            host_key: "ssh:root@10.0.0.5:22".into(),
            host_label: "web-01".into(),
            profile_id: Some(cred_id),
            cwd_hint: Some("/srv/app".into()),
            command: "systemctl restart app".into(),
            source: crate::cmd_history::CommandSource::Manual,
            is_tui: false,
            exit_code: Some(0),
            has_error_hint: false,
            output_excerpt: "restarted ok".into(),
        };
        journal.append(&rec).unwrap();
        let db_bytes_before = std::fs::read(journal.db_path()).unwrap();
        let mk_bytes_m1 = std::fs::read(vault.master_key_path()).unwrap();

        // Switch Mode 1 -> Mode 2 (MasterPassword).
        let st2 = vault
            .switch_to_master_password("MasterPass#2026", None)
            .unwrap();
        assert_eq!(st2.mode, ProtectionMode::MasterPassword);
        assert_eq!(st2.key_id, Some(original_key_id));
        assert!(st2.unlocked);

        // Verify 0 bytes changed in credentials/*.bin and command-history.db!
        assert_eq!(std::fs::read(&cred_path).unwrap(), cred_bytes_before);
        assert_eq!(std::fs::read(journal.db_path()).unwrap(), db_bytes_before);
        assert_ne!(std::fs::read(vault.master_key_path()).unwrap(), mk_bytes_m1);

        // Simulate app restart WITHIN same Windows Logon LUID -> auto-unlocks via CRED_PERSIST_SESSION!
        vault.lock_now();
        assert!(!vault.is_unlocked());
        let st_reloaded = vault.reload_from_disk().unwrap();
        assert!(
            st_reloaded.unlocked,
            "Same Logon LUID session must auto-unlock via CRED_PERSIST_SESSION"
        );

        // Simulate logoff / manual session token clear -> vault stays LOCKED on reload!
        vault.lock_with_options(true).unwrap();
        let st_locked = vault.reload_from_disk().unwrap();
        assert!(!st_locked.unlocked);
        assert!(cred_store.read(cred_id).is_err());
        assert!(journal.load().is_err());
        assert!(vault.unlock_with_password("WrongMasterPass!").is_err());

        // Unlock with right master password -> data readable immediately!
        let st_unlocked = vault.unlock_with_password("MasterPass#2026").unwrap();
        assert!(st_unlocked.unlocked);
        assert_eq!(
            cred_store.read(cred_id).unwrap().unwrap().as_str(),
            "prod-ssh-secret-pw"
        );
        assert_eq!(journal.load().unwrap()[0].command, "systemctl restart app");

        // Mode 2 MUST reject downgrading or changing modes without verifying current master password!
        let slot_id = Uuid::new_v4();
        let k_usb = [0x77u8; 32];
        assert!(vault.switch_to_dpapi(None).is_err());
        assert!(vault.switch_to_dpapi(Some("")).is_err());
        assert!(vault.switch_to_dpapi(Some("WrongMasterPass!")).is_err());
        assert!(
            vault
                .switch_to_master_password("AnotherPass#99", None)
                .is_err()
        );
        assert!(
            vault
                .switch_to_usb_key_with_factor(slot_id, &k_usb, None)
                .is_err()
        );
        assert!(
            vault
                .switch_to_usb_key_with_factor(slot_id, &k_usb, Some("WrongMasterPass!"))
                .is_err()
        );
        assert_eq!(vault.mode(), ProtectionMode::MasterPassword);

        // Switch Mode 2 -> Mode 3 (UsbHiddenVolume) -> still 0 bytes changed in data files!
        test_usb_hook::register_inserted(slot_id, k_usb);
        let st3 = vault
            .switch_to_usb_key_with_factor(slot_id, &k_usb, Some("MasterPass#2026"))
            .unwrap();
        assert_eq!(st3.mode, ProtectionMode::UsbHiddenVolume);
        assert_eq!(st3.key_id, Some(original_key_id));
        assert_eq!(st3.usb_slot_id, Some(slot_id));
        assert!(st3.usb_key_present);
        assert_eq!(std::fs::read(&cred_path).unwrap(), cred_bytes_before);
        assert_eq!(std::fs::read(journal.db_path()).unwrap(), db_bytes_before);

        // Simulate USB unplug -> poll_usb_hotplug immediately zeroizes RAM & locks!
        test_usb_hook::simulate_unplug(slot_id);
        let poll1 = vault.poll_usb_hotplug().unwrap();
        assert!(matches!(poll1, UsbPollOutcome::LockedOnUnplug(_)));
        assert!(!vault.is_unlocked());
        assert!(cred_store.read(cred_id).is_err());

        // Simulate USB replug -> poll_usb_hotplug automatically unlocks!
        test_usb_hook::register_inserted(slot_id, k_usb);
        let poll2 = vault.poll_usb_hotplug().unwrap();
        assert!(matches!(poll2, UsbPollOutcome::UnlockedOnInsert(_)));
        assert!(vault.is_unlocked());
        assert_eq!(
            cred_store.read(cred_id).unwrap().unwrap().as_str(),
            "prod-ssh-secret-pw"
        );

        // Switch Mode 3 -> Mode 1 -> still 0 bytes changed in data files!
        let st_back = vault.switch_to_dpapi(None).unwrap();
        assert_eq!(st_back.mode, ProtectionMode::WindowsDpapi);
        assert_eq!(st_back.key_id, Some(original_key_id));
        assert_eq!(std::fs::read(&cred_path).unwrap(), cred_bytes_before);
        assert_eq!(std::fs::read(journal.db_path()).unwrap(), db_bytes_before);
        test_usb_hook::unregister(slot_id);
    }

    #[test]
    fn portable_rkm_export_and_import_roundtrip_without_local_dpapi() {
        let _guard = MODE2_TEST_GUARD.lock().unwrap_or_else(|e| e.into_inner());
        let pc_a = temp_vault_dir();
        let pc_b = temp_vault_dir();

        let vault_a = Vault::for_dir(pc_a.path());
        vault_a.ensure_initialized().unwrap();
        vault_a
            .switch_to_master_password("MyMaster#1234", None)
            .unwrap();

        let envelope_data = vault_a
            .seal_pq2(b"cross-pc-secret", b"portable-ssh-key-payload")
            .unwrap();
        let rkm_path = pc_a.path().join("backup.rkm");

        // Mode 2 export MUST require re-verifying master password!
        assert!(
            vault_a
                .export_portable_key(&rkm_path, "Transfer#5678", None)
                .is_err()
        );
        assert!(
            vault_a
                .export_portable_key(&rkm_path, "Transfer#5678", Some("WrongMaster!"))
                .is_err()
        );
        // Transfer password < 8 chars must be rejected.
        assert!(
            vault_a
                .export_portable_key(&rkm_path, "short", Some("MyMaster#1234"))
                .is_err()
        );

        vault_a
            .export_portable_key(&rkm_path, "Transfer#5678", Some("MyMaster#1234"))
            .unwrap();
        let raw_rkm = std::fs::read(&rkm_path).unwrap();
        assert!(raw_rkm.starts_with(RKM_MAGIC));
        assert_eq!(
            raw_rkm.len(),
            RKM_MAGIC.len() + SALT_LEN + NONCE_LEN + 96 + TAG_LEN
        );

        // Import onto PC B: wrong transfer password rejected, right transfer password binds to Mode 1!
        let vault_b = Vault::for_dir(pc_b.path());
        assert!(
            vault_b
                .import_portable_key(&rkm_path, "WrongTransfer!")
                .is_err()
        );
        let st_b = vault_b
            .import_portable_key(&rkm_path, "Transfer#5678")
            .unwrap();
        assert_eq!(st_b.mode, ProtectionMode::WindowsDpapi);
        assert_eq!(st_b.key_id, vault_a.status().key_id);
        assert!(st_b.unlocked);

        let opened_on_b = vault_b
            .open_pq2(b"cross-pc-secret", &envelope_data)
            .unwrap();
        assert_eq!(opened_on_b.as_slice(), b"portable-ssh-key-payload");

        let _ = vault_a.lock_with_options(true);
    }

    #[test]
    fn win_l_wts_session_lock_message_immediately_wipes_mode2_vault_and_lsa_token() {
        use std::sync::atomic::AtomicUsize;
        use windows_sys::Win32::{
            Foundation::HWND,
            UI::WindowsAndMessaging::{SendMessageW, WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK},
        };

        let _guard = MODE2_TEST_GUARD.lock().unwrap_or_else(|e| e.into_inner());
        let mode2_dir = temp_vault_dir();
        let mode1_dir = temp_vault_dir();

        let vault_m2 = Vault::for_dir(mode2_dir.path());
        vault_m2.ensure_initialized().unwrap();
        let st_m2 = vault_m2
            .switch_to_master_password("WinLockTest#2026", None)
            .unwrap();
        let m2_key_id = *st_m2.key_id.unwrap().as_bytes();
        assert!(vault_m2.is_unlocked());
        assert!(
            crate::windows_luid_session::load_luid_factor(&m2_key_id)
                .unwrap()
                .is_some()
        );

        let vault_m1 = Vault::for_dir(mode1_dir.path());
        vault_m1.ensure_initialized().unwrap();
        assert!(vault_m1.is_unlocked());

        let notified = Arc::new(AtomicUsize::new(0));
        let notified_clone = notified.clone();
        let listener_id = Vault::register_lock_listener(move || {
            notified_clone.fetch_add(1, Ordering::SeqCst);
        });

        // Deliver a real Win32 WM_WTSSESSION_CHANGE(WTS_SESSION_LOCK) message to the background watcher HWND!
        let hwnd = crate::windows_luid_session::ensure_session_lock_watcher()
            .expect("WTS watcher HWND must exist") as HWND;
        unsafe {
            SendMessageW(hwnd, WM_WTSSESSION_CHANGE, WTS_SESSION_LOCK as usize, 0);
        }

        Vault::unregister_lock_listener(listener_id);

        // Mode 2 vault MUST be immediately locked in RAM, its LSA CRED_PERSIST_SESSION token deleted,
        // reload_from_disk() MUST stay locked, and UI/Store notify listener MUST have fired!
        assert!(!vault_m2.is_unlocked());
        assert!(
            crate::windows_luid_session::load_luid_factor(&m2_key_id)
                .unwrap()
                .is_none()
        );
        assert!(!vault_m2.reload_from_disk().unwrap().unlocked);
        assert!(notified.load(Ordering::SeqCst) >= 1);

        // Mode 1 (WindowsDpapi) vault stays unaffected.
        assert!(vault_m1.is_unlocked());
    }
}
