//! RShell portable sessions protected by a master password.
#[path = "rsh_encrypted.rs"]
mod encrypted;
pub use encrypted::{
    ImportedSession, check_encrypted_file, export_encrypted, import_encrypted,
    valid_master_password,
};

use crate::config::{AuthMethod, Folder, KeepAlive, Profile, Protocol, SerialSettings};
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::path::Path;
use uuid::Uuid;

const MAX_FILE: u64 = 32 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SessionFile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    folder_id: Option<Uuid>,
    format: String,
    version: u32,
    protocol: Protocol,
    serial: SerialSettings,
    name: String,
    host: String,
    port: u16,
    username: String,
    auth: AuthMethod,
    keep_alive: KeepAlive,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    tunnels: Vec<crate::tunnel::Rule>,
    #[serde(default, skip_serializing_if = "is_false")]
    tunnel_only: bool,
}

fn is_false(value: &bool) -> bool {
    !value
}

fn check_extension(path: &Path) -> Result<()> {
    ensure!(
        path.extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("rsh")),
        "请选择 .rsh 文件"
    );
    Ok(())
}

fn session_file(profile: &Profile) -> Result<SessionFile> {
    profile.validate_portable()?;
    // A private-key session must select its key again after import.
    let file = SessionFile {
        folder_id: profile.folder_id,
        format: "RShell session".into(),
        version: if profile.tunnels.is_empty() && !profile.tunnel_only {
            1
        } else {
            3
        },
        protocol: profile.protocol,
        serial: profile.serial.clone(),
        name: profile.name.clone(),
        host: profile.host.clone(),
        port: profile.port,
        username: profile.username.clone(),
        auth: if profile.auth == AuthMethod::PrivateKey {
            AuthMethod::Password
        } else {
            profile.auth.clone()
        },
        keep_alive: profile.keep_alive.clone().unwrap_or_default(),
        tunnels: profile.tunnels.clone(),
        tunnel_only: profile.tunnel_only,
    };
    Ok(file)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SessionCollection {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    folders: Vec<Folder>,
    format: String,
    version: u32,
    sessions: Vec<SessionFile>,
}

fn collection(profiles: &[Profile], folders: &[Folder]) -> Result<SessionCollection> {
    ensure!(folders.len() <= 4096, "文件夹超过 4096 个");
    ensure!(!profiles.is_empty(), "暂无可导出的会话");
    ensure!(profiles.len() <= 4096, "会话超过 4096 个");
    Ok(SessionCollection {
        format: "RShell sessions".into(),
        version: if folders.is_empty() { 2 } else { 3 },
        folders: folders.to_vec(),
        sessions: profiles.iter().map(session_file).collect::<Result<_>>()?,
    })
}

impl SessionCollection {
    fn restore_folders(&mut self, target: &mut Vec<Folder>) -> Result<()> {
        ensure!(self.folders.len() <= 4096, "文件夹超过 4096 个");
        let source = crate::config::Config {
            folders: std::mem::take(&mut self.folders),
            ..Default::default()
        };
        source.validate_folders()?;
        // A child may precede its parent in the saved configuration.
        let mut mapped = std::collections::HashMap::new();
        while mapped.len() < source.folders.len() {
            for folder in &source.folders {
                if mapped.contains_key(&folder.id) {
                    continue;
                }
                let parent_id = match folder.parent_id {
                    Some(id) => match mapped.get(&id) {
                        Some(&parent) => Some(parent),
                        None => continue,
                    },
                    None => None,
                };
                let id = target
                    .iter()
                    .find(|f| f.parent_id == parent_id && f.name == folder.name)
                    .map(|f| f.id)
                    .unwrap_or_else(|| {
                        let id = Uuid::new_v4();
                        target.push(Folder {
                            id,
                            parent_id,
                            name: folder.name.clone(),
                        });
                        id
                    });
                mapped.insert(folder.id, id);
            }
        }
        for session in &mut self.sessions {
            if let Some(id) = session.folder_id {
                session.folder_id = Some(*mapped.get(&id).context("会话所属文件夹不存在")?);
            }
        }
        Ok(())
    }
}

fn into_profile(file: SessionFile) -> Result<Profile> {
    if file.format != "RShell session" || !matches!(file.version, 1 | 3) {
        bail!("不支持的 .rsh 会话格式或版本");
    }
    let profile = Profile {
        id: Uuid::new_v4(),
        protocol: file.protocol,
        serial: file.serial,
        name: file.name,
        host: file.host,
        port: file.port,
        username: file.username,
        auth: file.auth,
        keep_alive: Some(file.keep_alive),
        login_command_enabled: false,
        login_command: String::new(),
        tunnels: file.tunnels,
        tunnel_only: file.tunnel_only,
        key_path: String::new(),
        remember_secret: false,
        folder_id: file.folder_id,
        group: String::new(),
    };
    profile.validate_portable()?;
    Ok(profile)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_session_config_retains_tunnel_rules() {
        let profile = Profile {
            host: "server.test".into(),
            ..Default::default()
        };
        let ordinary = serde_json::to_value(session_file(&profile).unwrap()).unwrap();
        assert_eq!(ordinary["version"], 1);
        assert!(ordinary.get("tunnels").is_none());
        assert!(ordinary.get("tunnel_only").is_none());
        let tunnel = Profile {
            tunnels: vec![crate::tunnel::Rule::default()],
            tunnel_only: true,
            ..profile
        };
        let file = session_file(&tunnel).unwrap();
        assert_eq!(file.version, 3);
        let restored = into_profile(file).unwrap();
        assert_eq!(restored.tunnels, tunnel.tunnels);
        assert!(restored.tunnel_only);
    }

    #[test]
    fn portable_session_config_excludes_key_material_and_local_identity() {
        let ssh = Profile {
            name: "同名会话".into(),
            host: "example.test".into(),
            auth: AuthMethod::PrivateKey,
            key_path: "C:/secret/private.key".into(),
            remember_secret: true,
            ..Profile::default()
        };
        let serial = Profile {
            protocol: Protocol::Serial,
            name: ssh.name.clone(),
            ..Profile::default()
        };
        let telnet = Profile {
            protocol: Protocol::Telnet,
            remember_secret: false,
            ..ssh.clone()
        };
        let profiles = vec![ssh, serial, telnet];
        let collection = collection(&profiles, &[]).unwrap();
        let json = serde_json::to_string(&collection).unwrap();
        for item in [
            "private.key",
            "\"key_path\"",
            "\"remember_secret\"",
            "\"folder_id\"",
            "\"id\"",
        ] {
            assert!(!json.contains(item));
        }
        let imported: Vec<_> = collection
            .sessions
            .into_iter()
            .map(|s| into_profile(s).unwrap())
            .collect();
        assert_eq!(imported.len(), profiles.len());
        for (before, after) in profiles.iter().zip(&imported) {
            assert_eq!(before.name, after.name);
            assert_eq!(before.protocol, after.protocol);
            assert_ne!(before.id, after.id);
            assert!(after.key_path.is_empty());
            assert!(!after.remember_secret);
        }
        assert_eq!(imported[0].auth, AuthMethod::Password);
    }

    #[test]
    fn master_password_length_limits() {
        assert!(!valid_master_password("测试用七个字符"));
        assert!(valid_master_password("测试用八个字符啊"));
        assert!(valid_master_password("12345678"));
        assert!(!valid_master_password("        "));
        assert!(valid_master_password(&"a".repeat(1024)));
        assert!(!valid_master_password(&"密".repeat(342)));
    }

    #[test]
    fn legacy_collection_keeps_sessions_at_root_and_rejects_unknown_folders() {
        let profile = Profile {
            host: "example.test".into(),
            ..Profile::default()
        };
        let json = serde_json::to_string(&collection(&[profile], &[]).unwrap()).unwrap();
        assert!(!json.contains("folders"));
        let mut legacy: SessionCollection = serde_json::from_str(&json).unwrap();
        assert_eq!(legacy.version, 2);
        let mut target = vec![Folder {
            id: Uuid::new_v4(),
            name: "existing".into(),
            parent_id: None,
        }];
        legacy.restore_folders(&mut target).unwrap();
        assert_eq!(legacy.sessions[0].folder_id, None);
        legacy.sessions[0].folder_id = Some(target[0].id);
        assert!(legacy.restore_folders(&mut target).is_err());
    }

    #[test]
    fn rejects_unsupported_or_injected_fields() {
        let profile = Profile {
            host: "example.test".into(),
            ..Profile::default()
        };
        let mut value = serde_json::to_value(session_file(&profile).unwrap()).unwrap();
        value["version"] = 2.into();
        assert!(into_profile(serde_json::from_value(value.clone()).unwrap()).is_err());
        value["secret"] = "unexpected".into();
        assert!(serde_json::from_value::<SessionFile>(value).is_err());
    }
}
