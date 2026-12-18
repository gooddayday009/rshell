use super::{MAX_FILE, SessionCollection, check_extension, collection, into_profile};
use crate::{
    config::{AuthMethod, Folder, Profile, Protocol},
    store::Credentials,
};
use anyhow::{Context, Result, ensure};
use argon2::{Algorithm, Argon2, Block, Params, Version};
use ring::{
    aead::{AES_256_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey},
    rand::{SecureRandom, SystemRandom},
};
use std::{
    fs::File,
    io::{Read, Write},
    path::Path,
};
use zeroize::Zeroizing;

const MAGIC: &[u8] = b"RSHELL-SESSION-BACKUP-1\0";
const SALT_LEN: usize = 16;
const HEADER_LEN: usize = MAGIC.len() + SALT_LEN + NONCE_LEN;
const MAX_SECRET: usize = 16384;
const NO_SECRET: u16 = u16::MAX;

pub struct ImportedSession {
    pub profile: Profile,
    pub secret: Option<Zeroizing<String>>,
}

pub fn valid_master_password(password: &str) -> bool {
    password.len() <= 1024 && password.chars().count() >= 8 && !password.trim().is_empty()
}

pub fn check_encrypted_file(path: &Path) -> Result<()> {
    check_extension(path)?;
    let mut file = File::open(path).context("无法打开 .rsh 文件")?;
    read_header(&mut file)?;
    Ok(())
}

pub fn export_encrypted(
    path: &Path,
    profiles: &[Profile],
    folders: &[Folder],
    credentials: &mut impl Credentials,
    password: &str,
) -> Result<()> {
    check_extension(path)?;
    ensure!(
        valid_master_password(password),
        "主密码须至少 8 个字符且不超过 1024 字节"
    );
    let config = serde_json::to_vec(&collection(profiles, folders)?)?;
    let mut size = 4 + config.len() + profiles.len() * 2;
    ensure!(size as u64 <= MAX_FILE, "会话文件过大");
    let mut secrets = Vec::with_capacity(profiles.len());
    for profile in profiles {
        let secret = if profile.protocol == Protocol::Ssh
            && profile.auth == AuthMethod::Password
            && profile.remember_secret
        {
            credentials
                .read(profile.id)
                .with_context(|| format!("无法读取会话「{}」的已保存密码", profile.name))?
        } else {
            None
        };
        if let Some(secret) = &secret {
            ensure!(secret.len() <= MAX_SECRET, "会话密码过长");
            size += secret.len();
            ensure!(size as u64 <= MAX_FILE, "会话文件过大");
        }
        secrets.push(secret);
    }

    // The portable JSON representation contains configuration only. Password
    // records are encoded separately and the full payload is encrypted in RAM.
    let mut payload = Zeroizing::new(Vec::with_capacity(size));
    payload.extend_from_slice(&u32::try_from(config.len())?.to_le_bytes());
    payload.extend_from_slice(&config);
    for secret in secrets {
        match secret {
            Some(secret) => {
                payload.extend_from_slice(&u16::try_from(secret.len())?.to_le_bytes());
                payload.extend_from_slice(secret.as_bytes());
            }
            None => payload.extend_from_slice(&NO_SECRET.to_le_bytes()),
        }
    }

    let mut header = [0; HEADER_LEN];
    let (prefix, random) = header.split_at_mut(MAGIC.len());
    prefix.copy_from_slice(MAGIC);
    SystemRandom::new()
        .fill(random)
        .map_err(|_| anyhow::anyhow!("生成导出加密随机数失败"))?;
    let (key, nonce) = key_and_nonce(password, &header)?;
    let tag = key
        .seal_in_place_separate_tag(nonce, Aad::from(header), &mut payload)
        .map_err(|_| anyhow::anyhow!("会话导出加密失败"))?;

    let folder = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let mut output = tempfile::NamedTempFile::new_in(folder).context("无法创建加密导出文件")?;
    output.write_all(&header)?;
    output.write_all(&payload)?;
    output.write_all(tag.as_ref())?;
    output.as_file().sync_all()?;
    output
        .persist_noclobber(path)
        .map_err(|error| error.error)
        .context("无法保存 .rsh 文件；已有同名文件时请另选名称")?;
    Ok(())
}

pub fn import_encrypted(
    path: &Path,
    password: &str,
    folders: &[Folder],
) -> Result<(Vec<ImportedSession>, Vec<Folder>)> {
    check_extension(path)?;
    ensure!(
        valid_master_password(password),
        "主密码须至少 8 个字符且不超过 1024 字节"
    );
    let mut file = File::open(path).context("无法打开 .rsh 文件")?;
    let header = read_header(&mut file)?;
    let tag_len = AES_256_GCM.tag_len() as u64;
    let mut data = Zeroizing::new(Vec::new());
    file.take(MAX_FILE + tag_len + 1).read_to_end(&mut data)?;
    ensure!(
        (tag_len..=MAX_FILE + tag_len).contains(&(data.len() as u64)),
        "加密 .rsh 文件大小无效"
    );
    let (key, nonce) = key_and_nonce(password, &header)?;
    let plaintext = key
        .open_in_place(nonce, Aad::from(header), &mut data)
        .map_err(|_| anyhow::anyhow!("主密码错误或加密 .rsh 文件已损坏"))?;
    let (config_len, payload) = plaintext
        .split_first_chunk::<4>()
        .context("会话文件内容不完整")?;
    let (config, mut records) = payload
        .split_at_checked(u32::from_le_bytes(*config_len) as usize)
        .context("会话配置长度无效")?;
    let mut collection: SessionCollection =
        serde_json::from_slice(config).context("会话配置无效")?;
    ensure!(
        collection.format == "RShell sessions"
            && (collection.version == 3
                || (collection.version == 2 && collection.folders.is_empty()))
            && (1..=4096).contains(&collection.sessions.len()),
        "不支持的会话配置格式或数量"
    );
    let mut merged = folders.to_vec();
    collection.restore_folders(&mut merged)?;
    let mut result = Vec::with_capacity(collection.sessions.len());
    for session in collection.sessions {
        let mut profile = into_profile(session)?;
        let (length, next) = records
            .split_first_chunk::<2>()
            .context("缺少会话密码记录")?;
        records = next;
        let length = u16::from_le_bytes(*length);
        let secret = if length == NO_SECRET {
            None
        } else {
            ensure!(
                profile.protocol == Protocol::Ssh
                    && profile.auth == AuthMethod::Password
                    && length as usize <= MAX_SECRET,
                "会话密码记录无效"
            );
            let (secret, next) = records
                .split_at_checked(length as usize)
                .context("密码记录长度无效")?;
            records = next;
            Some(Zeroizing::new(std::str::from_utf8(secret)?.to_owned()))
        };
        profile.remember_secret = secret.is_some();
        result.push(ImportedSession { profile, secret });
    }
    ensure!(records.is_empty(), "会话文件包含多余的密码记录");
    Ok((result, merged))
}

fn read_header(file: &mut File) -> Result<[u8; HEADER_LEN]> {
    let mut header = [0; HEADER_LEN];
    file.read_exact(&mut header)
        .context("请选择新版加密 .rsh 文件")?;
    ensure!(header.starts_with(MAGIC), "请选择新版加密 .rsh 文件");
    Ok(header)
}

fn key_and_nonce(password: &str, header: &[u8; HEADER_LEN]) -> Result<(LessSafeKey, Nonce)> {
    let (salt, nonce) = header[MAGIC.len()..].split_at(SALT_LEN);
    // Format v1 uses the RFC 9106 memory-constrained recommendation.
    let params = Params::new(65536, 3, 4, Some(32)).map_err(anyhow::Error::msg)?;
    let mut memory = Zeroizing::new(vec![Block::default(); params.block_count()]);
    let mut key = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into_with_memory(
            password.as_bytes(),
            salt,
            key.as_mut(),
            memory.as_mut_slice(),
        )
        .map_err(anyhow::Error::msg)?;
    let key = UnboundKey::new(&AES_256_GCM, key.as_ref())
        .map(LessSafeKey::new)
        .map_err(|_| anyhow::anyhow!("会话文件加密密钥无效"))?;
    let nonce = Nonce::try_assume_unique_for_key(nonce)
        .map_err(|_| anyhow::anyhow!("会话文件加密随机数无效"))?;
    Ok((key, nonce))
}
