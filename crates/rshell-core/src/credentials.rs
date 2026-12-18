//! RShell-owned encrypted files, protected by Windows DPAPI or a macOS Keychain key.
use anyhow::{Context, Result, bail};
#[cfg(windows)]
use std::ptr;
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};
use uuid::Uuid;
#[cfg(windows)]
use windows_sys::Win32::{Foundation::LocalFree, Security::Cryptography::*};
use zeroize::Zeroizing;

#[cfg(windows)]
#[path = "windows_password_encryption.rs"]
pub(crate) mod windows_password_encryption;

pub struct EncryptedCredentials(pub PathBuf);
const MAX_FILE_SIZE: u64 = 65536;
const MAGIC: &[u8] = b"RSHELL-SECRET-1\0";

#[cfg(windows)]
pub(crate) fn crypt(id: Uuid, bytes: &[u8], protect: bool) -> Result<Zeroizing<Vec<u8>>> {
    dpapi(id.as_bytes(), bytes, protect)
}

#[cfg(windows)]
pub(crate) fn dpapi(entropy: &[u8], bytes: &[u8], protect: bool) -> Result<Zeroizing<Vec<u8>>> {
    let mut input_bytes = Zeroizing::new(bytes.to_vec());
    let input = CRYPT_INTEGER_BLOB {
        cbData: input_bytes.len().try_into()?,
        pbData: input_bytes.as_mut_ptr(),
    };
    let mut entropy_bytes = entropy.to_vec();
    let entropy = CRYPT_INTEGER_BLOB {
        cbData: entropy_bytes.len().try_into()?,
        pbData: entropy_bytes.as_mut_ptr(),
    };
    let mut output: CRYPT_INTEGER_BLOB = unsafe { std::mem::zeroed() };
    // DPAPI allocates output; copy it, wipe it, then release with LocalFree.
    let success = unsafe {
        if protect {
            CryptProtectData(
                &input,
                ptr::null(),
                &entropy,
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                ptr::null_mut(),
                &entropy,
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
    };
    if success == 0 {
        return Err(std::io::Error::last_os_error()).context("RShell 凭据加密或解密失败");
    }
    let result = unsafe {
        let result = if output.cbData == 0 {
            Vec::new()
        } else {
            std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec()
        };
        if !output.pbData.is_null() {
            ptr::write_bytes(output.pbData, 0, output.cbData as usize);
            LocalFree(output.pbData.cast());
        }
        Zeroizing::new(result)
    };
    Ok(result)
}

impl EncryptedCredentials {
    fn path(&self, id: Uuid) -> PathBuf {
        self.0.join(format!("{id}.bin"))
    }

    #[cfg(windows)]
    fn vault(&self) -> std::sync::Arc<crate::vault::Vault> {
        let config_dir = self
            .0
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(self.0.as_path());
        crate::vault::Vault::for_dir(config_dir)
    }
}
impl crate::store::Credentials for EncryptedCredentials {
    fn read(&mut self, id: Uuid) -> Result<Option<Zeroizing<String>>> {
        let file = match fs::File::open(self.path(id)) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e).context("读取 RShell 加密凭据失败"),
        };
        let mut bytes = Vec::new();
        file.take(MAX_FILE_SIZE + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_FILE_SIZE || !bytes.starts_with(MAGIC) {
            bail!("RShell 加密凭据文件格式无效");
        }
        let stored = &bytes[MAGIC.len()..];
        #[cfg(windows)]
        let plaintext = if crate::vault::is_pq2(stored) {
            self.vault().open_pq2(id.as_bytes(), stored)?
        } else if stored.starts_with(windows_password_encryption::MAGIC) {
            windows_password_encryption::open(id.as_bytes(), stored)?
        } else {
            crypt(id, stored, false)?
        };
        #[cfg(target_os = "macos")]
        let plaintext = crypt(id, stored, false)?;
        let text = std::str::from_utf8(&plaintext).context("RShell 凭据内容格式无效")?;
        Ok(Some(Zeroizing::new(text.to_owned())))
    }
    fn write(&mut self, id: Uuid, value: &str) -> Result<()> {
        if value.len() > 16384 {
            bail!("密码或口令过长");
        }
        #[cfg(windows)]
        let encrypted = self.vault().seal_pq2(id.as_bytes(), value.as_bytes())?;
        #[cfg(target_os = "macos")]
        let encrypted = crypt(id, value.as_bytes(), true)?;
        fs::create_dir_all(&self.0)?;
        let path = self.path(id);
        let temporary = self.0.join(format!("{}.tmp", Uuid::new_v4()));
        let result = write_file(&temporary, &path, &encrypted);
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        result
    }
    fn delete(&mut self, id: Uuid) -> Result<()> {
        match fs::remove_file(self.path(id)) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e).context("删除 RShell 加密凭据失败"),
        }
    }
}
fn write_file(temporary: &Path, path: &Path, encrypted: &[u8]) -> Result<()> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(temporary)?;
    file.write_all(MAGIC)?;
    file.write_all(encrypted)?;
    file.sync_all()?;
    drop(file);
    fs::rename(temporary, path).context("替换 RShell 加密凭据失败")
}

#[cfg(windows)]
pub(crate) fn migrate_directory_to_pq2(
    credentials_dir: &Path,
    current_key_id: &[u8; 16],
) -> Result<usize> {
    if !credentials_dir.exists() {
        return Ok(0);
    }
    let mut store = EncryptedCredentials(credentials_dir.to_path_buf());
    let mut migrated = 0usize;
    for entry in fs::read_dir(credentials_dir)? {
        let path = entry?.path();
        if path.extension().is_none_or(|ext| ext != "bin") {
            continue;
        }
        let Some(id) = path
            .file_stem()
            .and_then(|s| s.to_str())
            .and_then(|s| Uuid::parse_str(s).ok())
        else {
            continue;
        };
        let mut bytes = Vec::new();
        fs::File::open(&path)?
            .take(MAX_FILE_SIZE + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_FILE_SIZE || !bytes.starts_with(MAGIC) {
            continue;
        }
        let stored = &bytes[MAGIC.len()..];
        if crate::vault::pq2_key_id(stored) == Some(*current_key_id) {
            continue;
        }
        if let Some(secret) = crate::store::Credentials::read(&mut store, id)? {
            crate::store::Credentials::write(&mut store, id, &secret)?;
            migrated += 1;
        }
    }
    Ok(migrated)
}

#[cfg(target_os = "macos")]
pub(crate) use crate::macos_credentials::crypt;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Credentials;
    #[test]
    #[cfg_attr(target_os = "macos", ignore = "requires unlocked macOS Keychain")]
    fn encrypted_credentials_roundtrip() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/credential-tests");
        fs::create_dir_all(&root).unwrap();
        let temp = tempfile::tempdir_in(root).unwrap();
        let mut store = EncryptedCredentials(temp.path().join("credentials"));
        let id = Uuid::new_v4();
        assert!(store.read(id).unwrap().is_none());
        #[cfg(windows)]
        {
            fs::create_dir_all(&store.0).unwrap();
            let legacy = crypt(id, b"legacy test password", true).unwrap();
            write_file(&store.0.join("legacy.tmp"), &store.path(id), &legacy).unwrap();
            assert_eq!(
                store.read(id).unwrap().unwrap().as_str(),
                "legacy test password"
            );

            let legacy_pq1 =
                windows_password_encryption::seal(id.as_bytes(), b"legacy pq1 password").unwrap();
            write_file(&store.0.join("pq1.tmp"), &store.path(id), &legacy_pq1).unwrap();
            assert_eq!(
                store.read(id).unwrap().unwrap().as_str(),
                "legacy pq1 password"
            );

            let vault = crate::vault::Vault::for_dir(temp.path());
            let key_id = vault.current_key_id().unwrap();
            assert_eq!(migrate_directory_to_pq2(&store.0, &key_id).unwrap(), 1);
            // Second pass touches 0 files.
            assert_eq!(migrate_directory_to_pq2(&store.0, &key_id).unwrap(), 0);
            assert_eq!(
                store.read(id).unwrap().unwrap().as_str(),
                "legacy pq1 password"
            );
        }
        store.write(id, "仅测试-secret").unwrap();
        assert_eq!(store.read(id).unwrap().unwrap().as_str(), "仅测试-secret");
        let ciphertext = fs::read(store.path(id)).unwrap();
        #[cfg(windows)]
        assert!(ciphertext[MAGIC.len()..].starts_with(crate::vault::PQ2_MAGIC));
        assert!(!ciphertext.windows(b"secret".len()).any(|w| w == b"secret"));
        let other = Uuid::new_v4();
        fs::write(store.path(other), &ciphertext).unwrap();
        assert!(store.read(other).is_err());
        store.write(id, "replacement").unwrap();
        assert_eq!(store.read(id).unwrap().unwrap().as_str(), "replacement");
        store.write(id, "").unwrap();
        assert_eq!(store.read(id).unwrap().unwrap().as_str(), "");
        fs::write(store.path(id), b"damaged").unwrap();
        assert!(store.read(id).is_err());
        store.delete(id).unwrap();
        assert!(store.read(id).unwrap().is_none());
        store.delete(id).unwrap();
    }
}
