//! RShell portable sessions protected by a master password.
#[path = "rsh_encrypted.rs"]
mod encrypted;
pub use encrypted::{
    ImportedSession, check_encrypted_file, export_encrypted, import_encrypted,
    valid_master_password,
};

use crate::config::{AuthMethod, KeepAlive, Profile, Protocol, SerialSettings};
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};
use std::path::Path;
use uuid::Uuid;

const MAX_FILE: u64 = 32 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SessionFile {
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
    format: String,
    version: u32,
    sessions: Vec<SessionFile>,
}

fn collection(profiles: &[Profile]) -> Result<SessionCollection> {
    ensure!(!profiles.is_empty(), "暂无可导出的会话");
    ensure!(profiles.len() <= 4096, "会话超过 4096 个");
    Ok(SessionCollection {
        format: "RShell sessions".into(),
        version: 2,
        sessions: profiles.iter().map(session_file).collect::<Result<_>>()?,
    })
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
        folder_id: None,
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
        let collection = collection(&profiles).unwrap();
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
