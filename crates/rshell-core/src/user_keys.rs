//! Managed private keys use platform-protected encryption; only public properties reach the UI.
use anyhow::{Context, Result, bail};
use russh::keys::{Algorithm, HashAlg, PrivateKey, ssh_key};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};
use uuid::Uuid;
use zeroize::Zeroizing;

const MAGIC: &[u8] = b"RSHELL-KEY-1\0";
const MAGIC_V2: &[u8] = b"RSHELL-KEY-2\0";
const MAX_SIZE: u64 = 65536;

#[derive(Clone)]
pub struct KeyInfo {
    pub path: PathBuf,
    pub name: String,
    pub algorithm: String,
    pub bits: u32,
    pub fingerprint: String,
    pub public_key: String,
    pub encrypted: bool,
}

fn read_bounded(path: &Path) -> Result<Zeroizing<Vec<u8>>> {
    let mut bytes = Zeroizing::new(Vec::new());
    fs::File::open(path)?
        .take(MAX_SIZE + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_SIZE {
        bail!("密钥文件超过 64 KiB 上限");
    }
    Ok(bytes)
}

fn is_managed_bytes(bytes: &[u8]) -> bool {
    bytes.starts_with(MAGIC) || bytes.starts_with(MAGIC_V2)
}

#[cfg(windows)]
fn vault_for_keys_dir(keys_dir: &Path) -> std::sync::Arc<crate::vault::Vault> {
    if keys_dir.join(crate::vault::MASTER_KEY_FILE).exists()
        || keys_dir.join("config.json").exists()
    {
        return crate::vault::Vault::for_dir(keys_dir);
    }
    if let Some(parent) = keys_dir.parent().filter(|p| !p.as_os_str().is_empty())
        && (parent.join(crate::vault::MASTER_KEY_FILE).exists()
            || parent.join("config.json").exists()
            || keys_dir.file_name().is_some_and(|n| n == "keys"))
    {
        return crate::vault::Vault::for_dir(parent);
    }
    crate::vault::Vault::for_dir(keys_dir)
}

#[cfg(windows)]
fn open_managed_payload(keys_dir: &Path, id: Uuid, stored: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    if crate::vault::is_pq2(stored) {
        let local_vault = vault_for_keys_dir(keys_dir);
        if let Some(env_kid) = crate::vault::pq2_key_id(stored)
            && local_vault.current_key_id().ok() != Some(env_kid)
            && let Some(matched) = crate::vault::Vault::find_by_key_id(&env_kid)
        {
            return matched.open_pq2(id.as_bytes(), stored);
        }
        return local_vault.open_pq2(id.as_bytes(), stored);
    }
    if stored.starts_with(crate::credentials::windows_password_encryption::MAGIC) {
        return crate::credentials::windows_password_encryption::open(id.as_bytes(), stored);
    }
    crate::credentials::crypt(id, stored, false)
}

fn read_managed_raw(key_path: &Path, bytes: &[u8]) -> Result<(Uuid, String, PrivateKey)> {
    let (v2, rest) = if let Some(rest) = bytes.strip_prefix(MAGIC_V2) {
        (true, rest)
    } else if let Some(rest) = bytes.strip_prefix(MAGIC) {
        (false, rest)
    } else {
        bail!("不是有效的 RShell 托管密钥文件");
    };
    if rest.len() < 16 {
        bail!("密钥文件损坏");
    }
    let id = Uuid::from_slice(&rest[..16])?;
    let stored = &rest[16..];
    let keys_dir = key_path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    #[cfg(windows)]
    let plain = open_managed_payload(keys_dir, id, stored)?;
    #[cfg(not(windows))]
    let _ = keys_dir;
    #[cfg(not(windows))]
    let plain = crate::credentials::crypt(id, stored, false)?;
    if v2 {
        if plain.len() < 2 {
            bail!("密钥文件损坏");
        }
        let name_len = u16::from_be_bytes([plain[0], plain[1]]) as usize;
        if plain.len() < 2 + name_len {
            bail!("密钥文件损坏");
        }
        let name = std::str::from_utf8(&plain[2..2 + name_len])
            .context("密钥名称编码无效")?
            .to_string();
        let key = PrivateKey::from_openssh(&plain[2 + name_len..])?;
        Ok((id, name, key))
    } else {
        let key = PrivateKey::from_openssh(&*plain)?;
        let name = key.comment().to_string();
        Ok((id, name, key))
    }
}

fn encode_managed_v2(keys_dir: &Path, id: Uuid, name: &str, key: &PrivateKey) -> Result<Vec<u8>> {
    let plain_pem = key.to_openssh(ssh_key::LineEnding::LF)?;
    let name_bytes = name.as_bytes();
    let name_len = u16::try_from(name_bytes.len()).context("密钥名称过长")?;
    let mut payload = Zeroizing::new(Vec::with_capacity(2 + name_bytes.len() + plain_pem.len()));
    payload.extend_from_slice(&name_len.to_be_bytes());
    payload.extend_from_slice(name_bytes);
    payload.extend_from_slice(plain_pem.as_bytes());
    #[cfg(windows)]
    let encrypted = vault_for_keys_dir(keys_dir).seal_pq2(id.as_bytes(), &payload)?;
    #[cfg(not(windows))]
    let _ = keys_dir;
    #[cfg(not(windows))]
    let encrypted = crate::credentials::crypt(id, &payload, true)?;
    let mut out = Vec::with_capacity(MAGIC_V2.len() + 16 + encrypted.len());
    out.extend_from_slice(MAGIC_V2);
    out.extend_from_slice(id.as_bytes());
    out.extend_from_slice(&encrypted);
    Ok(out)
}

fn decrypt_if_needed(key: PrivateKey, password: Option<&str>) -> Result<PrivateKey> {
    if !key.is_encrypted() {
        return Ok(key);
    }
    let Some(password) = password.filter(|p| !p.is_empty()) else {
        bail!("该私钥受口令保护，请输入私钥口令");
    };
    key.decrypt(password).context("私钥口令错误或解密失败")
}

pub fn load(path: impl AsRef<Path>, password: Option<&str>) -> Result<PrivateKey> {
    let path = path.as_ref();
    let bytes = read_bounded(path)?;
    if is_managed_bytes(&bytes) {
        let (_, _, key) = read_managed_raw(path, &bytes)?;
        return decrypt_if_needed(key, password);
    }
    let text = std::str::from_utf8(&bytes).context("私钥必须是 OpenSSH 或 PEM 文本格式")?;
    Ok(russh::keys::decode_secret_key(text, password)?)
}

pub fn generate(name: &str, rsa_bits: Option<usize>) -> Result<PrivateKey> {
    let mut rng = rand::rng();
    let mut key = if let Some(bits) = rsa_bits {
        if ![2048, 3072, 4096].contains(&bits) {
            bail!("不支持的 RSA 长度");
        }
        PrivateKey::new(
            ssh_key::private::RsaKeypair::random(&mut rng, bits)?.into(),
            name,
        )?
    } else {
        PrivateKey::random(&mut rng, Algorithm::Ed25519)?
    };
    key.set_comment(name);
    Ok(key)
}

pub fn save(directory: &Path, key: &PrivateKey, name: &str) -> Result<PathBuf> {
    save_with_password(directory, key, name, None)
}

pub fn save_with_password(
    directory: &Path,
    key: &PrivateKey,
    name: &str,
    password: Option<&str>,
) -> Result<PathBuf> {
    let trimmed = name.trim();
    if trimmed.is_empty() || name.len() > 256 || name.chars().any(char::is_control) {
        bail!("请输入 1–256 字节的名称，且不能包含控制字符");
    }
    let mut key = key.clone();
    key.set_comment(trimmed);
    if let Some(password) = password.filter(|p| !p.is_empty()) {
        if key.is_encrypted() {
            bail!("请先解密私钥后再设置新口令");
        }
        key = key.encrypt(&mut rand::rng(), password)?;
    }
    let id = Uuid::new_v4();
    let encoded = encode_managed_v2(directory, id, trimmed, &key)?;
    fs::create_dir_all(directory)?;
    let path = directory.join(format!("{id}.rkey"));
    let result = (|| -> Result<()> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        file.write_all(&encoded)?;
        file.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&path);
    }
    result?;
    Ok(path)
}

pub fn change_password(
    path: &Path,
    current_password: Option<&str>,
    new_password: Option<&str>,
) -> Result<()> {
    let bytes = read_bounded(path)?;
    let (id, name, raw_key) = read_managed_raw(path, &bytes)?;
    let mut key = decrypt_if_needed(raw_key, current_password)?;
    if !name.is_empty() {
        key.set_comment(name.as_str());
    }
    if let Some(password) = new_password.filter(|p| !p.is_empty()) {
        key = key.encrypt(&mut rand::rng(), password)?;
    }
    let keys_dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let encoded = encode_managed_v2(keys_dir, id, &name, &key)?;
    let tmp = path.with_extension(format!("rkey.{}.tmp", Uuid::new_v4()));
    let write_tmp = (|| -> Result<()> {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        file.write_all(&encoded)?;
        file.sync_all()?;
        Ok(())
    })();
    if write_tmp.is_err() {
        let _ = fs::remove_file(&tmp);
        return write_tmp;
    }
    if let Err(error) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(error).context("替换管理的用户密钥失败");
    }
    Ok(())
}

pub fn list(directory: &Path) -> Result<Vec<KeyInfo>> {
    if !directory.exists() {
        return Ok(Vec::new());
    }
    let mut keys = Vec::new();
    for entry in fs::read_dir(directory)? {
        let path = entry?.path();
        if path.extension().is_none_or(|ext| ext != "rkey") {
            continue;
        }
        if keys.len() >= 1000 {
            bail!("用户密钥数量超过 1000 上限");
        }
        let Ok(bytes) = read_bounded(&path) else {
            continue;
        };
        let Ok((_, name, key)) = read_managed_raw(&path, &bytes) else {
            continue;
        };
        let bits = match key.public_key().key_data() {
            ssh_key::public::KeyData::Rsa(rsa) => rsa.key_size(),
            ssh_key::public::KeyData::Ed25519(_) => 256,
            _ => 0,
        };
        let mut public_key = key.public_key().clone();
        if !name.is_empty() {
            public_key.set_comment(name.as_str());
        }
        keys.push(KeyInfo {
            path,
            name,
            algorithm: key.algorithm().to_string(),
            bits,
            fingerprint: key.fingerprint(HashAlg::Sha256).to_string(),
            public_key: public_key.to_openssh()?,
            encrypted: key.is_encrypted(),
        });
    }
    keys.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(keys)
}

pub fn export_private(
    source: &Path,
    destination: &Path,
    current_password: Option<&str>,
    export_password: &str,
) -> Result<()> {
    if export_password.is_empty() {
        bail!("导出私钥必须设置保护口令");
    }
    let key = load(source, current_password)?.encrypt(&mut rand::rng(), export_password)?;
    let pem = key.to_openssh(ssh_key::LineEnding::LF)?;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(destination)
        .context("导出目标必须是不存在的新文件")?;
    file.write_all(pem.as_bytes())?;
    file.sync_all()?;
    Ok(())
}

#[cfg(windows)]
pub(crate) fn migrate_directory_to_pq2(
    keys_dir: &Path,
    current_key_id: &[u8; 16],
) -> Result<usize> {
    if !keys_dir.exists() {
        return Ok(0);
    }
    let mut migrated = 0usize;
    for entry in fs::read_dir(keys_dir)? {
        let path = entry?.path();
        if path.extension().is_none_or(|ext| ext != "rkey") {
            continue;
        }
        let bytes = read_bounded(&path)?;
        if !is_managed_bytes(&bytes) {
            continue;
        }
        if let Some(rest) = bytes.strip_prefix(MAGIC_V2)
            && rest.len() >= 16
            && crate::vault::pq2_key_id(&rest[16..]) == Some(*current_key_id)
        {
            continue;
        }
        let (id, name, raw_key) = read_managed_raw(&path, &bytes)?;
        let encoded = encode_managed_v2(keys_dir, id, &name, &raw_key)?;
        let tmp = path.with_extension(format!("rkey.{}.tmp", Uuid::new_v4()));
        let write_res = (|| -> Result<()> {
            let mut file = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&tmp)?;
            file.write_all(&encoded)?;
            file.sync_all()?;
            drop(file);
            fs::rename(&tmp, &path)?;
            Ok(())
        })();
        if let Err(err) = write_res {
            let _ = fs::remove_file(&tmp);
            return Err(err);
        }
        migrated += 1;
    }
    Ok(migrated)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rsa_generation_and_input_limits() {
        let key = generate("rsa-test", Some(2048)).unwrap();
        assert_eq!(key.public_key().key_data().rsa().unwrap().key_size(), 2048);
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/key-tests");
        fs::create_dir_all(&root).unwrap();
        let dir = tempfile::tempdir_in(root).unwrap();
        assert!(save(dir.path(), &key, "").is_err());
        assert!(save(dir.path(), &key, "bad\nname").is_err());
        let path = save(dir.path(), &key, "rsa-test").unwrap();
        assert_eq!(list(dir.path()).unwrap()[0].bits, 2048);
        assert_eq!(load(&path, None).unwrap().public_key(), key.public_key());
        fs::write(&path, vec![0; MAX_SIZE as usize + 1]).unwrap();
        assert!(load(&path, None).is_err());
    }

    #[test]
    #[cfg_attr(target_os = "macos", ignore = "requires unlocked macOS Keychain")]
    fn managed_keys_roundtrip() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/key-tests");
        fs::create_dir_all(&root).unwrap();
        let dir = tempfile::tempdir_in(root).unwrap();
        let key = generate("test key", None).unwrap();
        let path = save(dir.path(), &key, "test key").unwrap();
        assert!(!fs::read(&path).unwrap().windows(7).any(|w| w == b"PRIVATE"));
        assert_eq!(load(&path, None).unwrap().public_key(), key.public_key());
        assert_eq!(list(dir.path()).unwrap()[0].bits, 256);
        let export = dir.path().join("export.key");
        assert!(export_private(&path, &export, None, "").is_err());
        export_private(&path, &export, None, "test-only").unwrap();
        assert!(load(&export, Some("wrong")).is_err());
        assert_eq!(
            load(&export, Some("test-only")).unwrap().public_key(),
            key.public_key()
        );
        assert!(export_private(&path, &export, None, "test-only").is_err());
        fs::write(&path, MAGIC).unwrap();
        assert!(load(&path, None).is_err());
        assert!(generate("x", Some(1024)).is_err());
    }

    #[test]
    #[cfg_attr(target_os = "macos", ignore = "requires unlocked macOS Keychain")]
    fn managed_key_passphrase_lifecycle() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/key-tests");
        fs::create_dir_all(&root).unwrap();
        let dir = tempfile::tempdir_in(root).unwrap();
        let key = generate("protected-key", None).unwrap();
        let path = save_with_password(dir.path(), &key, "protected-key", Some("pass-1")).unwrap();
        #[cfg(windows)]
        {
            let raw = fs::read(&path).unwrap();
            assert!(raw.starts_with(MAGIC_V2));
            assert!(raw[MAGIC_V2.len() + 16..].starts_with(crate::vault::PQ2_MAGIC));
            let mut tampered_id = raw.clone();
            tampered_id[MAGIC_V2.len()] ^= 1;
            let tampered_path = dir.path().join("tampered-id.rkey");
            fs::write(&tampered_path, &tampered_id).unwrap();
            assert!(load(&tampered_path, Some("pass-1")).is_err());
            let _ = fs::remove_file(&tampered_path);
        }

        let items = list(dir.path()).unwrap();
        assert_eq!(items.len(), 1);
        assert!(items[0].encrypted);
        assert_eq!(items[0].name, "protected-key");
        assert_eq!(items[0].public_key, key.public_key().to_openssh().unwrap());

        assert!(load(&path, None).is_err());
        assert!(load(&path, Some("")).is_err());
        assert!(load(&path, Some("wrong")).is_err());
        assert_eq!(
            load(&path, Some("pass-1")).unwrap().public_key(),
            key.public_key()
        );

        let export = dir.path().join("export-protected.key");
        assert!(export_private(&path, &export, None, "export-pass").is_err());
        assert!(export_private(&path, &export, Some("wrong"), "export-pass").is_err());
        export_private(&path, &export, Some("pass-1"), "export-pass").unwrap();
        assert_eq!(
            load(&export, Some("export-pass")).unwrap().public_key(),
            key.public_key()
        );

        assert!(change_password(&path, Some("wrong"), Some("pass-2")).is_err());
        change_password(&path, Some("pass-1"), Some("pass-2")).unwrap();
        assert!(load(&path, Some("pass-1")).is_err());
        assert_eq!(
            load(&path, Some("pass-2")).unwrap().public_key(),
            key.public_key()
        );
        assert!(list(dir.path()).unwrap()[0].encrypted);

        change_password(&path, Some("pass-2"), None).unwrap();
        assert!(!list(dir.path()).unwrap()[0].encrypted);
        assert_eq!(load(&path, None).unwrap().public_key(), key.public_key());

        change_password(&path, None, Some("pass-3")).unwrap();
        #[cfg(windows)]
        {
            let raw = fs::read(&path).unwrap();
            assert!(raw[MAGIC_V2.len() + 16..].starts_with(crate::vault::PQ2_MAGIC));
        }
        assert!(list(dir.path()).unwrap()[0].encrypted);
        assert!(load(&path, None).is_err());
        assert_eq!(
            load(&path, Some("pass-3")).unwrap().public_key(),
            key.public_key()
        );
    }

    #[cfg(windows)]
    #[test]
    fn reads_legacy_dpapi_managed_key() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/key-tests");
        fs::create_dir_all(&root).unwrap();
        let dir = tempfile::tempdir_in(root).unwrap();
        let plain_key = generate("legacy-key", None).unwrap();
        let key = plain_key
            .clone()
            .encrypt(&mut rand::rng(), "legacy-pass")
            .unwrap();
        let id = Uuid::new_v4();
        let pem = key.to_openssh(ssh_key::LineEnding::LF).unwrap();
        let name = b"legacy-key";
        let mut payload = Vec::new();
        payload.extend_from_slice(&(name.len() as u16).to_be_bytes());
        payload.extend_from_slice(name);
        payload.extend_from_slice(pem.as_bytes());
        let legacy_encrypted = crate::credentials::crypt(id, &payload, true).unwrap();
        let mut raw = Vec::new();
        raw.extend_from_slice(MAGIC_V2);
        raw.extend_from_slice(id.as_bytes());
        raw.extend_from_slice(&legacy_encrypted);
        let path = dir.path().join(format!("{id}.rkey"));
        fs::write(&path, &raw).unwrap();

        assert_eq!(
            load(&path, Some("legacy-pass")).unwrap().public_key(),
            plain_key.public_key()
        );
        assert!(list(dir.path()).unwrap()[0].encrypted);

        // Verify legacy RSHELL-PQ-1 key also loads and migrates to RSHELL-PQ-2 without user passphrase.
        let pq1_encrypted =
            crate::credentials::windows_password_encryption::seal(id.as_bytes(), &payload).unwrap();
        let mut pq1_raw = Vec::new();
        pq1_raw.extend_from_slice(MAGIC_V2);
        pq1_raw.extend_from_slice(id.as_bytes());
        pq1_raw.extend_from_slice(&pq1_encrypted);
        fs::write(&path, &pq1_raw).unwrap();
        assert_eq!(
            load(&path, Some("legacy-pass")).unwrap().public_key(),
            plain_key.public_key()
        );

        let vault = vault_for_keys_dir(dir.path());
        let key_id = vault.current_key_id().unwrap();
        assert_eq!(migrate_directory_to_pq2(dir.path(), &key_id).unwrap(), 1);
        assert_eq!(migrate_directory_to_pq2(dir.path(), &key_id).unwrap(), 0);
        assert!(
            fs::read(&path).unwrap()[MAGIC_V2.len() + 16..].starts_with(crate::vault::PQ2_MAGIC)
        );
        assert_eq!(
            load(&path, Some("legacy-pass")).unwrap().public_key(),
            plain_key.public_key()
        );
    }
}
