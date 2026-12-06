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

fn read_managed_raw(bytes: &[u8]) -> Result<(Uuid, String, PrivateKey)> {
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
    #[cfg(windows)]
    let plain = if stored.starts_with(crate::credentials::windows_password_encryption::MAGIC) {
        crate::credentials::windows_password_encryption::open(id.as_bytes(), stored)?
    } else {
        crate::credentials::crypt(id, stored, false)?
    };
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

fn encode_managed_v2(id: Uuid, name: &str, key: &PrivateKey) -> Result<Vec<u8>> {
    let plain_pem = key.to_openssh(ssh_key::LineEnding::LF)?;
    let name_bytes = name.as_bytes();
    let name_len = u16::try_from(name_bytes.len()).context("密钥名称过长")?;
    let mut payload = Zeroizing::new(Vec::with_capacity(2 + name_bytes.len() + plain_pem.len()));
    payload.extend_from_slice(&name_len.to_be_bytes());
    payload.extend_from_slice(name_bytes);
    payload.extend_from_slice(plain_pem.as_bytes());
    #[cfg(windows)]
    let encrypted = crate::credentials::windows_password_encryption::seal(id.as_bytes(), &payload)?;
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
    let bytes = read_bounded(path.as_ref())?;
    if is_managed_bytes(&bytes) {
        let (_, _, key) = read_managed_raw(&bytes)?;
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
    let encoded = encode_managed_v2(id, trimmed, &key)?;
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
    let (id, name, raw_key) = read_managed_raw(&bytes)?;
    let mut key = decrypt_if_needed(raw_key, current_password)?;
    if !name.is_empty() {
        key.set_comment(name.as_str());
    }
    if let Some(password) = new_password.filter(|p| !p.is_empty()) {
        key = key.encrypt(&mut rand::rng(), password)?;
    }
    let encoded = encode_managed_v2(id, &name, &key)?;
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
        let Ok((_, name, key)) = read_managed_raw(&bytes) else {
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
            assert!(
                raw[MAGIC_V2.len() + 16..]
                    .starts_with(crate::credentials::windows_password_encryption::MAGIC)
            );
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
            assert!(
                raw[MAGIC_V2.len() + 16..]
                    .starts_with(crate::credentials::windows_password_encryption::MAGIC)
            );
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
    }
}
