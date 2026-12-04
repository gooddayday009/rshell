use super::dpapi;
use anyhow::{Context, Result, ensure};
use ml_kem::{B32, Ciphertext, Decapsulate, MlKem1024, Seed, ml_kem_1024::DecapsulationKey};
use ring::{
    aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey},
    rand::{SecureRandom, SystemRandom},
};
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

pub(crate) fn seal(identity: &[u8], plaintext: &[u8]) -> Result<Vec<u8>> {
    seal_bound(&binding(identity, &system_disk_serial()?), plaintext)
}

pub(crate) fn open(identity: &[u8], envelope: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    open_bound(&binding(identity, &system_disk_serial()?), envelope)
}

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

fn system_disk_serial() -> Result<Vec<u8>> {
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
    // STORAGE_PROPERTY_QUERY with StorageDeviceProperty and PropertyStandardQuery.
    let query = [StorageDeviceProperty, PropertyStandardQuery, 0];
    let mut descriptor = [0u8; 4096];
    let len = query_device(
        &disk,
        IOCTL_STORAGE_QUERY_PROPERTY,
        &query,
        descriptor.as_mut_ptr(),
        descriptor.len(),
    )
    .context("无法查询 Windows 系统盘设备序列号")?;
    let offset_field = offset_of!(STORAGE_DEVICE_DESCRIPTOR, SerialNumberOffset);
    ensure!(
        len >= offset_field + 4 && len <= descriptor.len(),
        "系统盘设备描述符无效"
    );
    let offset = u32::from_le_bytes(descriptor[offset_field..][..4].try_into()?) as usize;
    ensure!(
        offset >= offset_field + 4 && offset < len,
        "Windows 系统盘未提供设备序列号"
    );
    let serial = CStr::from_bytes_until_nul(&descriptor[offset..len])
        .context("Windows 系统盘设备序列号格式无效")?
        .to_bytes()
        .trim_ascii();
    ensure!(!serial.is_empty(), "Windows 系统盘设备序列号为空");
    Ok(serial.to_vec())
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
}
