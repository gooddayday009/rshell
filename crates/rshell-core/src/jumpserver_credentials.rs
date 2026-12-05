//! Windows Credential Manager; call only from a blocking worker.
use crate::credentials::windows_password_encryption as encryption;
use anyhow::{Context, Result, ensure};
use uuid::Uuid;
use windows_sys::Win32::{Foundation::ERROR_NOT_FOUND, Security::Credentials::*};
use zeroize::Zeroizing;

const BLOB_LIMIT: usize = CRED_MAX_CREDENTIAL_BLOB_SIZE as usize;
const ATTRIBUTE_LIMIT: usize = CRED_MAX_VALUE_SIZE as usize;
const CHUNK_SIZE: usize = ATTRIBUTE_LIMIT - 1;
const MAX_CHUNKS: usize = 8;

fn target(id: Uuid) -> String {
    format!("RShell/JumpServer/{id}")
}

pub fn read(id: Uuid) -> Result<Option<Zeroizing<String>>> {
    read_target(target(id))
}

struct DecodedCredential {
    value: Zeroizing<String>,
    encrypted: bool,
}

fn read_target(target: String) -> Result<Option<Zeroizing<String>>> {
    let name: Vec<u16> = target.encode_utf16().chain(Some(0)).collect();
    let mut credential = std::ptr::null_mut();
    if unsafe { CredReadW(name.as_ptr(), CRED_TYPE_GENERIC, 0, &mut credential) } == 0 {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() == Some(ERROR_NOT_FOUND as i32) {
            return Ok(None);
        }
        return Err(error).context("读取 JumpServer Windows 凭据失败");
    }
    let decoded = unsafe {
        let c = &*credential;
        let bytes = if c.CredentialBlobSize > 0 && !c.CredentialBlob.is_null() {
            std::slice::from_raw_parts_mut(c.CredentialBlob, c.CredentialBlobSize as usize)
        } else {
            &mut []
        };
        let value = read_blob(target.as_bytes(), bytes, c);
        bytes.fill(0);
        CredFree(credential.cast());
        value
    }?;
    if !decoded.encrypted && !decoded.value.is_empty() && decoded.value.len() <= BLOB_LIMIT {
        // Automatically migrate legacy plaintext credentials to ML-KEM-1024 + system disk + DPAPI.
        let _ = write_target(target, &decoded.value);
    }
    Ok(Some(decoded.value))
}

fn read_blob(identity: &[u8], blob: &[u8], credential: &CREDENTIALW) -> Result<DecodedCredential> {
    let (plaintext, encrypted) = if blob.starts_with(encryption::MAGIC) {
        let count = credential.AttributeCount as usize;
        ensure!(count <= MAX_CHUNKS, "JumpServer 凭据分段数量无效");
        let mut envelope = blob.to_vec();
        if count != 0 {
            ensure!(
                blob.len() == BLOB_LIMIT && !credential.Attributes.is_null(),
                "JumpServer 凭据分段格式无效"
            );
            // The attributes belong to the live CredReadW allocation.
            let attributes = unsafe { std::slice::from_raw_parts(credential.Attributes, count) };
            let mut chunks = [None; MAX_CHUNKS];
            for attribute in attributes {
                let len = attribute.ValueSize as usize;
                ensure!(
                    (2..=ATTRIBUTE_LIMIT).contains(&len) && !attribute.Value.is_null(),
                    "JumpServer 凭据分段长度无效"
                );
                let bytes = unsafe { std::slice::from_raw_parts(attribute.Value, len) };
                let index = bytes[0] as usize;
                ensure!(
                    index < count && chunks[index].replace(&bytes[1..]).is_none(),
                    "JumpServer 凭据分段索引无效"
                );
            }
            for chunk in &chunks[..count] {
                envelope.extend_from_slice(chunk.context("JumpServer 凭据分段缺失")?);
            }
        }
        (encryption::open(identity, &envelope)?, true)
    } else {
        ensure!(credential.AttributeCount == 0, "JumpServer 凭据格式无效");
        (Zeroizing::new(blob.to_vec()), false)
    };
    let value = Zeroizing::new(
        std::str::from_utf8(&plaintext)
            .context("JumpServer 凭据格式无效")?
            .to_owned(),
    );
    Ok(DecodedCredential { value, encrypted })
}

pub fn write(id: Uuid, token: &str) -> Result<()> {
    write_target(target(id), token)
}

type SealedCredentialParts = (Vec<u8>, Vec<(Vec<u16>, Vec<u8>)>);

fn seal_credential_parts(identity: &[u8], token: &str) -> Result<SealedCredentialParts> {
    ensure!(
        !token.is_empty() && token.len() <= BLOB_LIMIT,
        "JumpServer 凭据超过 Windows 凭据容量限制"
    );
    let bytes = encryption::seal(identity, token.as_bytes())?;
    let blob_len = bytes.len().min(BLOB_LIMIT);
    let (blob, overflow) = bytes.split_at(blob_len);
    ensure!(
        overflow.len() <= MAX_CHUNKS * CHUNK_SIZE,
        "JumpServer 加密凭据超过存储容量"
    );
    // Keep the original plaintext capacity by storing overflow in the same
    // Windows credential. A single CredWriteW replaces the blob and attributes.
    let chunks = overflow
        .chunks(CHUNK_SIZE)
        .enumerate()
        .map(|(index, chunk)| {
            let keyword: Vec<u16> = format!("RShell_PQ_{index}")
                .encode_utf16()
                .chain(Some(0))
                .collect();
            let mut value = Vec::with_capacity(chunk.len() + 1);
            value.push(index as u8);
            value.extend_from_slice(chunk);
            (keyword, value)
        })
        .collect();
    Ok((blob.to_vec(), chunks))
}

fn write_target(target: String, token: &str) -> Result<()> {
    let (mut blob, mut chunks) = seal_credential_parts(target.as_bytes(), token)?;
    let mut attributes: Vec<_> = chunks
        .iter_mut()
        .map(|(keyword, value)| CREDENTIAL_ATTRIBUTEW {
            Keyword: keyword.as_mut_ptr(),
            Value: value.as_mut_ptr(),
            ValueSize: value.len() as u32,
            Flags: 0,
        })
        .collect();
    let mut name: Vec<u16> = target.encode_utf16().chain(Some(0)).collect();
    let credential = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: name.as_mut_ptr(),
        CredentialBlobSize: blob.len() as u32,
        CredentialBlob: blob.as_mut_ptr(),
        AttributeCount: attributes.len() as u32,
        Attributes: if attributes.is_empty() {
            std::ptr::null_mut()
        } else {
            attributes.as_mut_ptr()
        },
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        ..Default::default()
    };
    if unsafe { CredWriteW(&credential, 0) } == 0 {
        return Err(std::io::Error::last_os_error()).context("保存 JumpServer Windows 凭据失败");
    }
    Ok(())
}

pub fn delete(id: Uuid) -> Result<()> {
    delete_target(target(id))
}

fn delete_target(target: String) -> Result<()> {
    let name: Vec<u16> = target.encode_utf16().chain(Some(0)).collect();
    if unsafe { CredDeleteW(name.as_ptr(), CRED_TYPE_GENERIC, 0) } == 0 {
        let error = std::io::Error::last_os_error();
        if error.raw_os_error() != Some(ERROR_NOT_FOUND as i32) {
            return Err(error).context("删除 JumpServer Windows 凭据失败");
        }
    }
    Ok(())
}

fn password_target(id: Uuid) -> String {
    format!("RShell/JumpServer/{id}/Password")
}
pub fn read_password(id: Uuid) -> Result<Option<Zeroizing<String>>> {
    read_target(password_target(id))
}
pub fn write_password(id: Uuid, password: &str) -> Result<()> {
    write_target(password_target(id), password)
}
pub fn delete_password(id: Uuid) -> Result<()> {
    delete_target(password_target(id))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "explicit Windows Credential Manager validation"]
    fn jumpserver_credentials_roundtrip() {
        let id = Uuid::new_v4();
        assert!(read(id).unwrap().is_none());
        write(id, "rshell-test-token").unwrap();
        let long_password = "x".repeat(BLOB_LIMIT);
        write_password(id, &long_password).unwrap();
        assert_eq!(read_password(id).unwrap().unwrap().as_str(), long_password);
        write_password(id, "synthetic-password-only").unwrap();
        assert_eq!(
            read_password(id).unwrap().unwrap().as_str(),
            "synthetic-password-only"
        );
        assert!(write_password(id, "").is_err());
        assert!(write_password(id, &"x".repeat(2561)).is_err());
        let result = read(id);
        delete(id).unwrap();
        assert!(read_password(id).unwrap().is_some());
        delete_password(id).unwrap();
        assert!(read_password(id).unwrap().is_none());
        delete_password(id).unwrap();
        assert_eq!(result.unwrap().unwrap().as_str(), "rshell-test-token");
        assert!(read(id).unwrap().is_none());
    }

    #[test]
    fn reads_legacy_jumpserver_credential() {
        let decoded = read_blob(
            b"test identity",
            b"legacy password",
            &CREDENTIALW::default(),
        )
        .unwrap();
        assert!(!decoded.encrypted);
        assert_eq!(decoded.value.as_str(), "legacy password");
    }

    #[test]
    fn jumpserver_password_uses_pq_and_disk_bound_encryption() {
        let id = Uuid::new_v4();
        let identity = password_target(id);
        let secret = "jumpserver-synthetic-password";
        let (mut blob, chunks) = seal_credential_parts(identity.as_bytes(), secret).unwrap();
        assert!(blob.starts_with(encryption::MAGIC));
        assert!(!blob.windows(secret.len()).any(|w| w == secret.as_bytes()));
        assert!(chunks.is_empty());

        let credential = CREDENTIALW {
            CredentialBlobSize: blob.len() as u32,
            CredentialBlob: blob.as_mut_ptr(),
            ..Default::default()
        };
        let decoded = read_blob(identity.as_bytes(), &blob, &credential).unwrap();
        assert!(decoded.encrypted);
        assert_eq!(decoded.value.as_str(), secret);

        // Wrong target identity (e.g. token target or another profile ID) must fail to decrypt.
        assert!(read_blob(target(id).as_bytes(), &blob, &credential).is_err());
        assert!(
            read_blob(
                password_target(Uuid::new_v4()).as_bytes(),
                &blob,
                &credential
            )
            .is_err()
        );

        // Tampering must fail AEAD verification.
        *blob.last_mut().unwrap() ^= 1;
        assert!(read_blob(identity.as_bytes(), &blob, &credential).is_err());

        // Long password spanning overflow attributes must roundtrip via PQ encryption.
        let long_secret = "p".repeat(BLOB_LIMIT);
        let (mut long_blob, mut long_chunks) =
            seal_credential_parts(identity.as_bytes(), &long_secret).unwrap();
        assert!(long_blob.starts_with(encryption::MAGIC));
        assert!(!long_chunks.is_empty());
        let mut attrs: Vec<_> = long_chunks
            .iter_mut()
            .map(|(keyword, value)| CREDENTIAL_ATTRIBUTEW {
                Keyword: keyword.as_mut_ptr(),
                Value: value.as_mut_ptr(),
                ValueSize: value.len() as u32,
                Flags: 0,
            })
            .collect();
        let long_credential = CREDENTIALW {
            CredentialBlobSize: long_blob.len() as u32,
            CredentialBlob: long_blob.as_mut_ptr(),
            AttributeCount: attrs.len() as u32,
            Attributes: attrs.as_mut_ptr(),
            ..Default::default()
        };
        let decoded_long = read_blob(identity.as_bytes(), &long_blob, &long_credential).unwrap();
        assert!(decoded_long.encrypted);
        assert_eq!(decoded_long.value.as_str(), long_secret);
    }
}
