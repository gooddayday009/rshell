use super::dpapi;
use anyhow::{Context, Result, ensure};
#[cfg(test)]
use ml_kem::B32;
use ml_kem::{Ciphertext, Decapsulate, MlKem1024, Seed, ml_kem_1024::DecapsulationKey};
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
#[cfg(test)]
use ring::rand::{SecureRandom, SystemRandom};
use sha2::{Digest, Sha256};
use std::{
    ffi::CStr,
    fs::{File, OpenOptions},
    mem::{offset_of, size_of},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    ptr,
};
use windows_sys::Win32::{
    Storage::FileSystem::{
        FILE_SHARE_READ, FILE_SHARE_WRITE, IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS,
    },
    System::{IO::DeviceIoControl, Ioctl::*, SystemInformation::GetSystemWindowsDirectoryW},
};
use zeroize::Zeroizing;

pub(crate) const MAGIC: &[u8] = b"\xffRSHELL-PQ-1\0";
const KEM_CT_LEN: usize = size_of::<Ciphertext<MlKem1024>>();

#[cfg(test)]
pub(crate) fn seal(identity: &[u8], plaintext: &[u8]) -> Result<Vec<u8>> {
    seal_bound(&binding(identity, &system_disk_serial()?), plaintext)
}

pub(crate) fn open(identity: &[u8], envelope: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    open_bound(&binding(identity, &system_disk_serial()?), envelope)
}

#[cfg(test)]
fn seal_bound(binding: &[u8], plaintext: &[u8]) -> Result<Vec<u8>> {
    let rng = SystemRandom::new();
    let mut seed = Zeroizing::new(Seed::default());
    let mut randomness = Zeroizing::new(B32::default());
    let mut nonce = [0; NONCE_LEN];
    rng.fill(seed.as_mut_slice())
        .and_then(|_| rng.fill(randomness.as_mut_slice()))
        .and_then(|_| rng.fill(&mut nonce))
        .map_err(|_| anyhow::anyhow!("生成凭据加密随机数失败"))?;

    let wrapped_seed = dpapi(binding, seed.as_slice(), true)?;
    let private_key = DecapsulationKey::from_seed(*seed);
    let (kem_ciphertext, shared_secret) = private_key
        .encapsulation_key()
        .encapsulate_deterministic(&randomness);
    let shared_secret = Zeroizing::new(shared_secret);
    let key = aead_key(shared_secret.as_slice())?;
    let mut header = MAGIC.to_vec();
    header.extend_from_slice(&u16::try_from(wrapped_seed.len())?.to_le_bytes());
    header.extend_from_slice(&wrapped_seed);
    header.extend_from_slice(&kem_ciphertext);
    header.extend_from_slice(&nonce);
    let mut ciphertext = Zeroizing::new(plaintext.to_vec());
    let tag = key
        .seal_in_place_separate_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(header.as_slice()),
            &mut ciphertext,
        )
        .map_err(|_| anyhow::anyhow!("RShell 凭据加密失败"))?;
    header.extend_from_slice(&ciphertext);
    header.extend_from_slice(tag.as_ref());
    Ok(header)
}

fn open_bound(binding: &[u8], envelope: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    let (seed_len, payload) = envelope
        .strip_prefix(MAGIC)
        .and_then(|payload| payload.split_first_chunk::<2>())
        .context("RShell 后量子凭据格式无效")?;
    let (wrapped_seed, payload) = payload
        .split_at_checked(u16::from_le_bytes(*seed_len) as usize)
        .context("RShell 后量子凭据密钥格式无效")?;
    let (kem_bytes, payload) = payload
        .split_first_chunk::<KEM_CT_LEN>()
        .context("RShell 后量子凭据封装格式无效")?;
    let (nonce, ciphertext) = payload
        .split_first_chunk::<NONCE_LEN>()
        .context("RShell 后量子凭据随机数格式无效")?;
    let seed = dpapi(binding, wrapped_seed, false)
        .context("无法解锁 RShell 凭据，请确认 Windows 用户和系统盘，或重新录入凭据")?;
    let seed = Zeroizing::new(
        Seed::try_from(seed.as_slice()).map_err(|_| anyhow::anyhow!("RShell 凭据密钥格式无效"))?,
    );
    let private_key = DecapsulationKey::from_seed(*seed);
    let shared_secret = Zeroizing::new(private_key.decapsulate(&(*kem_bytes).into()));
    let key = aead_key(shared_secret.as_slice())?;
    let aad = &envelope[..envelope.len() - ciphertext.len()];
    let mut plaintext = Zeroizing::new(ciphertext.to_vec());
    let len = key
        .open_in_place(
            Nonce::assume_unique_for_key(*nonce),
            Aad::from(aad),
            &mut plaintext,
        )
        .map_err(|_| anyhow::anyhow!("RShell 凭据完整性验证失败"))?
        .len();
    plaintext.truncate(len);
    Ok(plaintext)
}

fn aead_key(bytes: &[u8]) -> Result<LessSafeKey> {
    UnboundKey::new(&AES_256_GCM, bytes)
        .map(LessSafeKey::new)
        .map_err(|_| anyhow::anyhow!("RShell 凭据数据密钥格式无效"))
}

fn binding(identity: &[u8], serial: &[u8]) -> [u8; 32] {
    let mut hash = Sha256::new();
    hash.update(b"rshell/password/system-disk/v1\0");
    hash.update((identity.len() as u64).to_le_bytes());
    hash.update(identity);
    hash.update(serial);
    hash.finalize().into()
}

pub(crate) fn system_disk_serial() -> Result<Vec<u8>> {
    let mut directory = [0u16; 260];
    let len = unsafe { GetSystemWindowsDirectoryW(directory.as_mut_ptr(), directory.len() as u32) };
    ensure!(
        len >= 3
            && (len as usize) < directory.len()
            && directory[1..3] == [b':' as u16, b'\\' as u16],
        "无法识别 Windows 系统卷"
    );
    let drive = String::from_utf16(&directory[..2]).context("Windows 系统卷盘符无效")?;
    let volume = open_device(&format!(r"\\.\{drive}")).context("无法打开 Windows 系统卷")?;
    let mut extents = VOLUME_DISK_EXTENTS::default();
    let len = query_device(
        &volume,
        IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS,
        &[],
        (&mut extents as *mut VOLUME_DISK_EXTENTS).cast(),
        size_of::<VOLUME_DISK_EXTENTS>(),
    )
    .context("无法查询 Windows 系统卷对应的单块磁盘")?;
    ensure!(
        len == size_of::<VOLUME_DISK_EXTENTS>() && extents.NumberOfDiskExtents == 1,
        "无法识别 Windows 系统卷对应的单块磁盘"
    );

    let number = extents.Extents[0].DiskNumber;
    let disk =
        open_device(&format!(r"\\.\PhysicalDrive{number}")).context("无法打开 Windows 系统盘")?;
    if let Ok(Some(serial)) = query_storage_serial(&disk) {
        return Ok(serial);
    }
    if let Some(vpd_id) = query_storage_vpd_id(&disk) {
        return Ok(vpd_id);
    }
    if let Some(layout_id) = query_disk_layout_id(&disk) {
        return Ok(layout_id);
    }
    anyhow::bail!("Windows 系统盘未提供设备序列号")
}

fn query_storage_serial(disk: &File) -> Result<Option<Vec<u8>>> {
    // STORAGE_PROPERTY_QUERY with StorageDeviceProperty and PropertyStandardQuery.
    let query = [StorageDeviceProperty, PropertyStandardQuery, 0];
    let mut descriptor = [0u8; 4096];
    let len = query_device(
        disk,
        IOCTL_STORAGE_QUERY_PROPERTY,
        &query,
        descriptor.as_mut_ptr(),
        descriptor.len(),
    )
    .context("无法查询 Windows 系统盘设备序列号")?;
    parse_storage_serial(&descriptor[..len])
}

fn parse_storage_serial(descriptor: &[u8]) -> Result<Option<Vec<u8>>> {
    let offset_field = offset_of!(STORAGE_DEVICE_DESCRIPTOR, SerialNumberOffset);
    ensure!(descriptor.len() >= offset_field + 4, "系统盘设备描述符无效");
    let offset = u32::from_le_bytes(descriptor[offset_field..][..4].try_into()?) as usize;
    if offset < offset_field + 4 || offset >= descriptor.len() {
        return Ok(None);
    }
    let serial = CStr::from_bytes_until_nul(&descriptor[offset..])
        .context("Windows 系统盘设备序列号格式无效")?
        .to_bytes()
        .trim_ascii();
    if serial.is_empty() {
        return Ok(None);
    }
    Ok(Some(serial.to_vec()))
}

fn query_storage_vpd_id(disk: &File) -> Option<Vec<u8>> {
    let query = [StorageDeviceIdProperty, PropertyStandardQuery, 0];
    let mut descriptor = [0u8; 4096];
    let len = query_device(
        disk,
        IOCTL_STORAGE_QUERY_PROPERTY,
        &query,
        descriptor.as_mut_ptr(),
        descriptor.len(),
    )
    .ok()?;
    parse_storage_vpd_id(&descriptor[..len])
}

fn parse_storage_vpd_id(descriptor: &[u8]) -> Option<Vec<u8>> {
    let count_field = offset_of!(STORAGE_DEVICE_ID_DESCRIPTOR, NumberOfIdentifiers);
    let ids_field = offset_of!(STORAGE_DEVICE_ID_DESCRIPTOR, Identifiers);
    if descriptor.len() < ids_field {
        return None;
    }
    let count = u32::from_le_bytes(descriptor[count_field..][..4].try_into().ok()?) as usize;
    let id_header = offset_of!(STORAGE_IDENTIFIER, Identifier);
    let mut pos = ids_field;
    let mut entries = Vec::new();
    for _ in 0..count.min(64) {
        if pos + id_header > descriptor.len() {
            break;
        }
        let item = &descriptor[pos..];
        let code_set = i32::from_le_bytes(
            item[offset_of!(STORAGE_IDENTIFIER, CodeSet)..][..4]
                .try_into()
                .ok()?,
        );
        let id_type = i32::from_le_bytes(
            item[offset_of!(STORAGE_IDENTIFIER, Type)..][..4]
                .try_into()
                .ok()?,
        );
        let id_size = u16::from_le_bytes(
            item[offset_of!(STORAGE_IDENTIFIER, IdentifierSize)..][..2]
                .try_into()
                .ok()?,
        ) as usize;
        let next_offset = u16::from_le_bytes(
            item[offset_of!(STORAGE_IDENTIFIER, NextOffset)..][..2]
                .try_into()
                .ok()?,
        ) as usize;
        let assoc = i32::from_le_bytes(
            item[offset_of!(STORAGE_IDENTIFIER, Association)..][..4]
                .try_into()
                .ok()?,
        );
        if id_header.saturating_add(id_size) > item.len() {
            break;
        }
        if assoc == StorageIdAssocDevice && id_size > 0 {
            let raw = &item[id_header..id_header + id_size];
            let value = if code_set == StorageIdCodeSetAscii || code_set == StorageIdCodeSetUtf8 {
                let trimmed = raw
                    .split(|&b| b == 0)
                    .next()
                    .unwrap_or_default()
                    .trim_ascii();
                (!trimmed.is_empty()).then(|| trimmed.to_vec())
            } else {
                raw.iter().any(|&b| b != 0).then(|| raw.to_vec())
            };
            if let Some(value) = value {
                entries.push((code_set, id_type, value));
            }
        }
        if next_offset == 0 {
            break;
        }
        if next_offset < id_header.saturating_add(id_size)
            || pos.saturating_add(next_offset) > descriptor.len()
        {
            break;
        }
        pos += next_offset;
    }
    entries.sort();
    entries.dedup();
    if entries.is_empty() {
        return None;
    }
    let mut encoded = b"rshell-vpd83\0".to_vec();
    encoded.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    for (code_set, id_type, value) in entries {
        encoded.extend_from_slice(&code_set.to_le_bytes());
        encoded.extend_from_slice(&id_type.to_le_bytes());
        encoded.extend_from_slice(&(value.len() as u32).to_le_bytes());
        encoded.extend_from_slice(&value);
    }
    Some(encoded)
}

fn query_disk_layout_id(disk: &File) -> Option<Vec<u8>> {
    let mut layout = [0u8; 4096];
    let len = query_device(
        disk,
        IOCTL_DISK_GET_DRIVE_LAYOUT_EX,
        &[],
        layout.as_mut_ptr(),
        layout.len(),
    )
    .ok()?;
    parse_disk_layout_id(&layout[..len])
}

fn parse_disk_layout_id(layout: &[u8]) -> Option<Vec<u8>> {
    let header_len = offset_of!(DRIVE_LAYOUT_INFORMATION_EX, PartitionEntry);
    if layout.len() < header_len {
        return None;
    }
    let style = u32::from_le_bytes(
        layout[offset_of!(DRIVE_LAYOUT_INFORMATION_EX, PartitionStyle)..][..4]
            .try_into()
            .ok()?,
    ) as i32;
    let union_offset = offset_of!(DRIVE_LAYOUT_INFORMATION_EX, Anonymous);
    if style == PARTITION_STYLE_GPT {
        let guid_offset = union_offset + offset_of!(DRIVE_LAYOUT_INFORMATION_GPT, DiskId);
        let guid = layout.get(guid_offset..guid_offset + 16)?;
        if guid.iter().all(|&b| b == 0) {
            return None;
        }
        let mut encoded = b"rshell-gpt\0".to_vec();
        encoded.extend_from_slice(guid);
        Some(encoded)
    } else if style == PARTITION_STYLE_MBR {
        let sig_offset = union_offset + offset_of!(DRIVE_LAYOUT_INFORMATION_MBR, Signature);
        let sig = layout.get(sig_offset..sig_offset + 4)?;
        if sig == [0; 4] {
            return None;
        }
        let mut encoded = b"rshell-mbr\0".to_vec();
        encoded.extend_from_slice(sig);
        Some(encoded)
    } else {
        None
    }
}

fn open_device(path: &str) -> std::io::Result<File> {
    OpenOptions::new()
        .access_mode(0)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(path)
}

fn query_device(
    device: &File,
    code: u32,
    query: &[i32],
    output: *mut u8,
    output_len: usize,
) -> std::io::Result<usize> {
    let mut written = 0;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn password_envelope_rejects_other_disk_and_tampering() {
        let bound = binding(b"test credential", b"synthetic disk A");
        let wrong_disk = binding(b"test credential", b"synthetic disk B");
        let plaintext = b"synthetic password";
        let mut envelope = seal_bound(&bound, plaintext).unwrap();
        assert_eq!(open_bound(&bound, &envelope).unwrap().as_slice(), plaintext);
        assert!(open_bound(&wrong_disk, &envelope).is_err());
        assert_ne!(envelope, seal_bound(&bound, plaintext).unwrap());
        let last = envelope.last_mut().unwrap();
        *last ^= 1;
        assert!(open_bound(&bound, &envelope).is_err());
        assert!(open_bound(&bound, &envelope[..MAGIC.len() + 1]).is_err());
    }

    #[test]
    fn virtual_disk_fallbacks_parse_and_reject_empty_identifiers() {
        let offset_field = offset_of!(STORAGE_DEVICE_DESCRIPTOR, SerialNumberOffset);
        let mut no_serial = vec![0u8; offset_field + 8];
        no_serial[offset_field..offset_field + 4].copy_from_slice(&0u32.to_le_bytes());
        assert_eq!(parse_storage_serial(&no_serial).unwrap(), None);

        let serial_offset = (offset_field + 4) as u32;
        let mut with_serial = vec![0u8; offset_field + 4];
        with_serial[offset_field..offset_field + 4].copy_from_slice(&serial_offset.to_le_bytes());
        with_serial.extend_from_slice(b"  SN-001 \0");
        assert_eq!(
            parse_storage_serial(&with_serial).unwrap().as_deref(),
            Some(b"SN-001".as_slice())
        );

        let ids_field = offset_of!(STORAGE_DEVICE_ID_DESCRIPTOR, Identifiers);
        let id_header = offset_of!(STORAGE_IDENTIFIER, Identifier);
        let mut vpd = vec![0u8; ids_field];
        vpd[offset_of!(STORAGE_DEVICE_ID_DESCRIPTOR, NumberOfIdentifiers)..][..4]
            .copy_from_slice(&2u32.to_le_bytes());

        let push_identifier = |buf: &mut Vec<u8>, assoc: i32, payload: &[u8], last: bool| {
            let start = buf.len();
            buf.resize(start + id_header, 0);
            buf[start + offset_of!(STORAGE_IDENTIFIER, CodeSet)..][..4]
                .copy_from_slice(&StorageIdCodeSetBinary.to_le_bytes());
            buf[start + offset_of!(STORAGE_IDENTIFIER, Type)..][..4]
                .copy_from_slice(&StorageIdTypeEUI64.to_le_bytes());
            buf[start + offset_of!(STORAGE_IDENTIFIER, IdentifierSize)..][..2]
                .copy_from_slice(&(payload.len() as u16).to_le_bytes());
            let next = if last {
                0u16
            } else {
                (id_header + payload.len()) as u16
            };
            buf[start + offset_of!(STORAGE_IDENTIFIER, NextOffset)..][..2]
                .copy_from_slice(&next.to_le_bytes());
            buf[start + offset_of!(STORAGE_IDENTIFIER, Association)..][..4]
                .copy_from_slice(&assoc.to_le_bytes());
            buf.extend_from_slice(payload);
        };
        push_identifier(&mut vpd, StorageIdAssocPort, &[1, 2, 3, 4], false);
        push_identifier(
            &mut vpd,
            StorageIdAssocDevice,
            &[0xaa, 0xbb, 0xcc, 0xdd],
            true,
        );
        let parsed_vpd = parse_storage_vpd_id(&vpd).unwrap();
        assert!(parsed_vpd.starts_with(b"rshell-vpd83\0"));

        let mut port_only = vec![0u8; ids_field];
        port_only[offset_of!(STORAGE_DEVICE_ID_DESCRIPTOR, NumberOfIdentifiers)..][..4]
            .copy_from_slice(&1u32.to_le_bytes());
        push_identifier(&mut port_only, StorageIdAssocPort, &[1, 2, 3, 4], true);
        assert!(parse_storage_vpd_id(&port_only).is_none());

        let header_len = offset_of!(DRIVE_LAYOUT_INFORMATION_EX, PartitionEntry);
        let union_offset = offset_of!(DRIVE_LAYOUT_INFORMATION_EX, Anonymous);
        let mut gpt = vec![0u8; header_len];
        gpt[offset_of!(DRIVE_LAYOUT_INFORMATION_EX, PartitionStyle)..][..4]
            .copy_from_slice(&(PARTITION_STYLE_GPT as u32).to_le_bytes());
        assert!(parse_disk_layout_id(&gpt).is_none());
        gpt[union_offset + offset_of!(DRIVE_LAYOUT_INFORMATION_GPT, DiskId)] = 0x42;
        assert!(
            parse_disk_layout_id(&gpt)
                .unwrap()
                .starts_with(b"rshell-gpt\0")
        );

        let mut mbr = vec![0u8; header_len];
        mbr[offset_of!(DRIVE_LAYOUT_INFORMATION_EX, PartitionStyle)..][..4]
            .copy_from_slice(&(PARTITION_STYLE_MBR as u32).to_le_bytes());
        assert!(parse_disk_layout_id(&mbr).is_none());
        mbr[union_offset + offset_of!(DRIVE_LAYOUT_INFORMATION_MBR, Signature)..][..4]
            .copy_from_slice(&0x1234_5678u32.to_le_bytes());
        assert_eq!(
            parse_disk_layout_id(&mbr).unwrap(),
            [b"rshell-mbr\0".as_slice(), &0x1234_5678u32.to_le_bytes()].concat()
        );

        assert!(!system_disk_serial().unwrap().is_empty());
    }
}
