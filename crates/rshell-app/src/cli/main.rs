mod jumpserver;
mod options;

use anyhow::{Context, Result, bail};
use directories::ProjectDirs;
use options::{Action, Options};
use rshell_core::{
    cmd_history::{
        BoundedLineCollector, CommandRecord, CommandSource, HistoryJournal, detect_error_hint,
        host_identity, now_timestamp_ms, redact_command, redact_output, should_ignore_command,
    },
    config::{AuthMethod, Config, Profile, Protocol},
    headless::Session,
    transfer::{Outcome, Request},
};
use std::{
    io::IsTerminal,
    path::PathBuf,
    pin::Pin,
    sync::{Arc, Mutex},
    task::{Context as TaskContext, Poll},
    time::{Duration, Instant},
};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use zeroize::Zeroizing;

fn main() {
    let options = match Options::parse(std::env::args_os().skip(1).collect()) {
        Ok(options) => options,
        Err(error) => {
            eprintln!("RShell CLI: {error:#}\n使用 rshell-cli --help 查看用法。");
            std::process::exit(2);
        }
    };
    match options.action {
        Action::Help => {
            println!("{}", options::HELP);
            return;
        }
        Action::Version => {
            println!("rshell-cli {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        _ => {}
    }
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("RShell CLI: {error}");
            std::process::exit(255);
        }
    };
    let code = runtime.block_on(async {
        tokio::select! {
            result = tokio::time::timeout(Duration::from_secs(options.timeout), run(options)) => {
                match result {
                    Ok(Ok(code)) => code,
                    Ok(Err(error)) => { eprintln!("RShell CLI: {error:#}"); 255 }
                    Err(_) => { eprintln!("RShell CLI: 操作超时；远端命令可能仍在运行，传输临时文件可能保留"); 124 }
                }
            }
            result = tokio::signal::ctrl_c() => {
                if let Err(error) = result { eprintln!("RShell CLI: 无法监听 Ctrl+C：{error}"); return 255; }
                eprintln!("RShell CLI: 已取消；远端命令可能仍在运行，传输临时文件可能保留");
                130
            }
        }
    });
    runtime.shutdown_timeout(Duration::from_secs(3));
    std::process::exit(code as i32);
}

async fn run(options: Options) -> Result<u32> {
    let directory = options
        .config_dir
        .clone()
        .or_else(|| std::env::var_os("RSHELL_CONFIG_DIR").map(PathBuf::from))
        .or_else(|| {
            ProjectDirs::from("com", "RShell", "RShell").map(|dirs| dirs.config_dir().to_path_buf())
        })
        .context("找不到配置目录")?;
    let history_dir = directory.clone();
    let path = directory.join("config.json");
    let load_path = path.clone();
    let config = tokio::task::spawn_blocking(move || Config::load(&load_path)).await??;
    let history_settings = config.command_history.clone();
    if !config.cli_enabled {
        bail!(
            "CLI 默认关闭。请在 RShell 设置 → 会话 中启用“启用命令行（CLI）”；未读取凭据、未连接服务器"
        );
    }
    if options.host.is_some() {
        bail!(
            "CLI 不支持通过普通 IP、账号、密码直接连接 SSH；建议使用系统 ssh 命令：ssh -p <端口> <账号>@<IP>（密码由 ssh 提示输入）；文件传输请使用系统 sftp 或 scp。未读取凭据、未连接服务器"
        );
    }
    ensure_cli_vault_ready(
        &directory,
        options.password_stdin,
        matches!(options.action, Action::Search(_)) && config.jumpserver.is_none(),
    )
    .await?;
    if matches!(options.action, Action::JumpServerLogin) {
        jumpserver::login_command(&config, path, &options).await?;
        return Ok(0);
    }
    if let Action::Search(ref query) = options.action {
        search_sessions(&config, query.as_deref(), &options).await?;
        return Ok(0);
    }
    let (profile, secret, is_jumpserver, saved_profile_id) =
        if let Some(asset) = options.jumpserver_asset.as_deref() {
            let settings = config
                .jumpserver
                .context("请先在 RShell 中配置 JumpServer")?
                .settings;
            let (profile, secret) = jumpserver::resolve(settings, asset, &options).await?;
            (profile, secret, true, None)
        } else if let Some(selector) = options.profile.as_deref() {
            let force_jumpserver =
                options.jumpserver_ip.is_some() || options.jumpserver_account.is_some();
            let local = if force_jumpserver {
                None
            } else {
                options.find_local_profile(&config, selector)?
            };
            if let Some(profile) = local {
                if profile.protocol != Protocol::Ssh {
                    bail!("CLI 仅支持 SSH 会话");
                }
                profile.validate()?;
                let pid = profile.id;
                let secret = if options.password_stdin {
                    stdin_secret().await?
                } else {
                    saved_secret(directory, profile.clone()).await?
                };
                (profile, secret, false, Some(pid))
            } else if let Some(jumpserver_config) = config.jumpserver {
                options.validate_jumpserver_sftp_path()?;
                let (profile, secret) =
                    jumpserver::resolve(jumpserver_config.settings, selector, &options).await?;
                (profile, secret, true, None)
            } else {
                bail!("找不到已保存会话；--profile 使用完整名称、UUID 或 IP");
            }
        } else {
            let profile = options.profile(&config)?;
            let secret = if options.password_stdin {
                stdin_secret().await?
            } else {
                saved_secret(directory, profile.clone()).await?
            };
            (profile, secret, false, None)
        };
    let history_profile = profile.clone();
    let connecting = Session::connect(profile, secret, path).await;
    let session = if is_jumpserver {
        connecting.context("KoKo SSH 连接或认证失败")?
    } else {
        connecting?
    };
    let jumpserver_sftp = is_jumpserver && !matches!(options.action, Action::Exec(_));
    let result = async {
        match options.action {
            Action::Exec(command) => {
                let started_ms = now_timestamp_ms();
                let started_inst = Instant::now();
                let collector = Arc::new(Mutex::new(BoundedLineCollector::new()));
                let mut stdout_tee = TeeWriter {
                    inner: tokio::io::stdout(),
                    collector: if history_settings.enabled && history_settings.capture_output {
                        Some(collector.clone())
                    } else {
                        None
                    },
                };
                let mut stderr_tee = TeeWriter {
                    inner: tokio::io::stderr(),
                    collector: if history_settings.enabled && history_settings.capture_output {
                        Some(collector.clone())
                    } else {
                        None
                    },
                };
                let raw_result = session
                    .exec(&command, &mut stdout_tee, &mut stderr_tee)
                    .await;
                let final_result = if is_jumpserver {
                    raw_result
                        .context("KoKo 无 PTY 的 SSH exec 未完成，请检查服务端支持、权限和远端输出")
                } else {
                    raw_result
                };
                let compiled_ignore = history_settings.compile_ignore_rules().unwrap_or_default();
                if history_settings.enabled
                    && !should_ignore_command(&command, None, &compiled_ignore)
                {
                    let duration_ms = Some(started_inst.elapsed().as_millis() as u64);
                    let mut excerpt = if history_settings.capture_output {
                        collector.lock().unwrap().finish_excerpt()
                    } else {
                        String::new()
                    };
                    let (exit_code, has_error_hint) = match &final_result {
                        Ok(code) => {
                            let c = *code as i32;
                            (Some(c), detect_error_hint(&excerpt, Some(c)))
                        }
                        Err(err) => {
                            if history_settings.capture_output {
                                let err_text = redact_output(&format!("{err:#}"));
                                if !excerpt.is_empty() && !err_text.is_empty() {
                                    excerpt = redact_output(&format!("{excerpt}\n{err_text}"));
                                } else if !err_text.is_empty() {
                                    excerpt = err_text;
                                }
                            }
                            (None, true)
                        }
                    };
                    let js_asset = is_jumpserver.then_some(history_profile.name.as_str());
                    let (host_key, host_label) = host_identity(&history_profile, false, js_asset);
                    let record = CommandRecord {
                        id: uuid::Uuid::new_v4(),
                        timestamp_ms: started_ms,
                        duration_ms,
                        host_key,
                        host_label,
                        profile_id: saved_profile_id,
                        cwd_hint: None,
                        command: redact_command(&command),
                        source: CommandSource::Cli,
                        is_tui: false,
                        exit_code,
                        has_error_hint,
                        output_excerpt: excerpt,
                    };
                    let _ = tokio::task::spawn_blocking(move || {
                        let _ = HistoryJournal(history_dir).append(&record);
                    })
                    .await;
                }
                final_result
            }
            Action::List(remote) => {
                let Outcome::Listed { path, entries } = session.sftp(Request::List(remote)).await?
                else {
                    unreachable!()
                };
                let text = if options.json {
                    let entries: Vec<_> = entries.into_iter().map(|entry| serde_json::json!({
                        "name": entry.name, "directory": entry.directory, "size": entry.size,
                    })).collect();
                    serde_json::to_string(&serde_json::json!({"path": path, "entries": entries}))?
                        + "\n"
                } else {
                    let mut text = String::from("TYPE\tSIZE\tNAME\n");
                    for entry in entries {
                        // Escape untrusted names in human-readable output, including ANSI controls.
                        let name: String = entry
                            .name
                            .chars()
                            .flat_map(|c| {
                                if c.is_control() {
                                    c.escape_default().collect::<Vec<_>>()
                                } else {
                                    vec![c]
                                }
                            })
                            .collect();
                        text.push_str(&format!(
                            "{}\t{}\t{name}\n",
                            if entry.directory { "dir" } else { "file" },
                            entry.size
                        ));
                    }
                    text
                };
                let mut stdout = tokio::io::stdout();
                stdout.write_all(text.as_bytes()).await?;
                stdout.flush().await?;
                Ok(0)
            }
            Action::Upload { local, remote } => {
                session.sftp(Request::Upload { local, remote }).await?;
                Ok(0)
            }
            Action::Download { remote, local } => {
                session.sftp(Request::Download { remote, local }).await?;
                Ok(0)
            }
            Action::Sync {
                local,
                remote,
                upload,
            } => {
                let report = session
                    .sync_directory(rshell_core::sftp_sync::Request {
                        local,
                        remote,
                        upload,
                        dry_run: options.dry_run,
                        delete: options.delete,
                    })
                    .await?;
                let text = if options.json {
                    serde_json::to_string(&report)? + "\n"
                } else {
                    let mut text = format!(
                        "{}\t{}\tdelete={}\nACTION\tBYTES\tRELATIVE_PATH\n",
                        if report.dry_run { "PLAN" } else { "DONE" },
                        if report.upload { "upload" } else { "download" },
                        report.delete
                    );
                    for op in report.operations {
                        text.push_str(&format!(
                            "{:?}\t{}\t{:?}\n",
                            op.kind,
                            op.bytes,
                            if op.path.is_empty() { "." } else { &op.path }
                        ));
                    }
                    text
                };
                let mut stdout = tokio::io::stdout();
                stdout.write_all(text.as_bytes()).await?;
                stdout.flush().await?;
                Ok(0)
            }
            Action::Help | Action::Version | Action::JumpServerLogin | Action::Search(_) => {
                unreachable!()
            }
        }
    }
    .await;
    session.disconnect().await;
    if jumpserver_sftp {
        result.context("KoKo SFTP 操作失败")
    } else {
        result
    }
}

struct TeeWriter<W> {
    inner: W,
    collector: Option<Arc<Mutex<BoundedLineCollector>>>,
}

impl<W: AsyncWrite + Unpin> AsyncWrite for TeeWriter<W> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let poll = Pin::new(&mut self.inner).poll_write(cx, buf);
        if let Poll::Ready(Ok(n)) = poll
            && n > 0
            && let Some(collector) = &self.collector
            && let Ok(mut guard) = collector.lock()
        {
            guard.push_bytes(&buf[..n]);
        }
        poll
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
    ) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

async fn stdin_secret() -> Result<Zeroizing<String>> {
    if std::io::stdin().is_terminal() {
        bail!("--password-stdin 需要重定向或管道输入，不能在可回显的终端输入密码");
    }
    read_secret(tokio::io::stdin()).await
}

async fn ensure_cli_vault_ready(
    directory: &std::path::Path,
    password_stdin: bool,
    local_metadata_only: bool,
) -> Result<()> {
    let dir = directory.to_path_buf();
    let status = tokio::task::spawn_blocking(move || -> Result<rshell_core::vault::VaultStatus> {
        let vault = rshell_core::vault::Vault::init_global(&dir);
        vault.ensure_initialized()
    })
    .await??;

    if status.unlocked || local_metadata_only {
        return Ok(());
    }

    match status.mode {
        rshell_core::vault::ProtectionMode::WindowsDpapi => {
            bail!(
                "无法通过 Windows DPAPI 解封主密钥 pqc_master.key，请在 RShell 数据加密设置中检查或从 .rkm 备份恢复"
            )
        }
        rshell_core::vault::ProtectionMode::UsbHiddenVolume => {
            let dir = directory.to_path_buf();
            let unlocked = tokio::task::spawn_blocking(move || {
                rshell_core::vault::Vault::for_dir(&dir).unlock_with_usb()
            })
            .await?;
            match unlocked {
                Ok(_) => Ok(()),
                Err(_) => bail!(
                    "数据保险库已锁定（U 盘隐藏分区加密）：未检测到绑定的钥匙 U 盘，请插入钥匙 U 盘后重试"
                ),
            }
        }
        rshell_core::vault::ProtectionMode::MasterPassword => {
            let interactive = !password_stdin
                && std::io::stdin().is_terminal()
                && std::io::stderr().is_terminal();
            if !interactive {
                bail!(
                    "数据保险库已锁定（主密码加密）：当前 Windows 登录会话尚未解锁，请先打开 RShell 或在交互式终端运行 rshell-cli 输入主密码"
                );
            }
            let dir = directory.to_path_buf();
            tokio::task::spawn_blocking(move || -> Result<()> {
                let password = prompt_console_master_password(
                    "RShell 数据保险库已锁定，请输入主密码解锁当前登录会话: ",
                )?;
                rshell_core::vault::Vault::for_dir(&dir)
                    .unlock_with_password(&password)
                    .context("主密码验证未通过")?;
                Ok(())
            })
            .await??;
            Ok(())
        }
    }
}

fn prompt_console_master_password(prompt: &str) -> Result<Zeroizing<String>> {
    use std::io::{BufRead, Write};
    let mut stderr = std::io::stderr();
    stderr.write_all(prompt.as_bytes())?;
    stderr.flush()?;

    #[cfg(windows)]
    struct EchoRestoreGuard {
        handle: *mut std::ffi::c_void,
        original_mode: u32,
    }
    #[cfg(windows)]
    impl Drop for EchoRestoreGuard {
        fn drop(&mut self) {
            #[link(name = "kernel32")]
            unsafe extern "system" {
                fn SetConsoleMode(handle: *mut std::ffi::c_void, mode: u32) -> i32;
            }
            unsafe {
                let _ = SetConsoleMode(self.handle, self.original_mode);
            }
        }
    }

    #[cfg(windows)]
    let _guard = {
        const STD_INPUT_HANDLE: u32 = (-10i32) as u32;
        const ENABLE_ECHO_INPUT: u32 = 0x0004;
        #[link(name = "kernel32")]
        unsafe extern "system" {
            fn GetStdHandle(std_handle: u32) -> *mut std::ffi::c_void;
            fn GetConsoleMode(handle: *mut std::ffi::c_void, mode: *mut u32) -> i32;
            fn SetConsoleMode(handle: *mut std::ffi::c_void, mode: u32) -> i32;
        }
        let handle = unsafe { GetStdHandle(STD_INPUT_HANDLE) };
        let mut mode = 0u32;
        if !handle.is_null() && unsafe { GetConsoleMode(handle, &mut mode) } != 0 {
            let _ = unsafe { SetConsoleMode(handle, mode & !ENABLE_ECHO_INPUT) };
            Some(EchoRestoreGuard {
                handle,
                original_mode: mode,
            })
        } else {
            None
        }
    };

    let mut line = Zeroizing::new(String::new());
    let read_res = std::io::stdin().lock().read_line(&mut line);
    let _ = stderr.write_all(b"\n");
    let _ = stderr.flush();
    read_res?;
    while line.ends_with('\n') || line.ends_with('\r') {
        line.pop();
    }
    if line.is_empty() {
        bail!("未输入主密码，已取消解锁");
    }
    Ok(line)
}

async fn saved_secret(directory: PathBuf, profile: Profile) -> Result<Zeroizing<String>> {
    #[cfg(windows)]
    if profile.remember_secret {
        use rshell_core::{credentials::EncryptedCredentials, store::Credentials};
        let id = profile.id;
        if let Some(secret) = tokio::task::spawn_blocking(move || {
            EncryptedCredentials(directory.join("credentials")).read(id)
        })
        .await??
        {
            return Ok(secret);
        }
    }
    #[cfg(not(windows))]
    let _ = directory;
    if profile.auth == AuthMethod::PrivateKey {
        return Ok(Zeroizing::new(String::new()));
    }
    bail!("没有可用的已保存密码，请通过 --password-stdin 提供密码")
}

async fn read_secret(input: impl tokio::io::AsyncRead + Unpin) -> Result<Zeroizing<String>> {
    let mut bytes = Zeroizing::new(Vec::new());
    // A bounded first line, preserving spaces and supporting Windows CRLF.
    let count = tokio::io::BufReader::new(input)
        .take(16387)
        .read_until(b'\n', &mut bytes)
        .await?;
    if count == 0 {
        bail!("标准输入未提供密码或私钥口令");
    }
    if bytes.last() == Some(&b'\n') {
        bytes.pop();
        if bytes.last() == Some(&b'\r') {
            bytes.pop();
        }
    }
    if bytes.len() > 16384 || bytes.contains(&0) {
        bail!("密码或口令过长或包含 NUL");
    }
    Ok(Zeroizing::new(
        std::str::from_utf8(&bytes)
            .context("密码或口令必须为 UTF-8")?
            .to_owned(),
    ))
}

async fn search_sessions(config: &Config, query: Option<&str>, options: &Options) -> Result<()> {
    let needle = query.map(|value| value.trim().to_lowercase());
    let mut rows: Vec<(&'static str, String, String, String)> = config
        .profiles
        .iter()
        .filter(|profile| {
            profile.protocol == Protocol::Ssh
                && needle.as_ref().is_none_or(|q| {
                    profile.name.to_lowercase().contains(q)
                        || profile.host.to_lowercase().contains(q)
                })
        })
        .map(|profile| {
            (
                "local",
                profile.name.clone(),
                profile.host.clone(),
                profile.id.to_string(),
            )
        })
        .collect();
    if let Some(jumpserver_config) = config.jumpserver.clone() {
        let assets = jumpserver::search_assets(jumpserver_config.settings, query, options).await?;
        for asset in assets {
            rows.push((
                "jumpserver",
                asset.name,
                asset.address,
                asset.id.to_string(),
            ));
        }
    }
    if options.json {
        let items: Vec<serde_json::Value> = rows
            .iter()
            .map(|(source, name, address, id)| {
                serde_json::json!({
                    "source": source,
                    "name": name,
                    "address": address,
                    "id": id,
                })
            })
            .collect();
        println!("{}", serde_json::to_string_pretty(&items)?);
    } else if rows.is_empty() {
        eprintln!("未找到匹配的会话");
    } else {
        println!("SOURCE\tNAME\tADDRESS\tID");
        for (source, name, address, id) in &rows {
            let escape = |value: &str| -> String {
                value
                    .chars()
                    .flat_map(|c| {
                        if c.is_control() {
                            c.escape_default().collect::<Vec<_>>()
                        } else {
                            vec![c]
                        }
                    })
                    .collect()
            };
            println!(
                "{}\t{}\t{}\t{}",
                escape(source),
                escape(name),
                escape(address),
                escape(id)
            );
        }
    }
    Ok(())
}

impl Options {
    fn find_local_profile(&self, config: &Config, selector: &str) -> Result<Option<Profile>> {
        if let Some(profile) = uuid::Uuid::parse_str(selector)
            .ok()
            .and_then(|id| config.profiles.iter().find(|profile| profile.id == id))
        {
            return Ok(Some(profile.clone()));
        }
        let matches: Vec<_> = config
            .profiles
            .iter()
            .filter(|profile| profile.name == selector)
            .collect();
        match matches.as_slice() {
            [profile] => return Ok(Some((*profile).clone())),
            [] => {}
            _ => bail!("会话名称重复，请使用 UUID 指定连接"),
        }
        if let Ok(ip) = selector.parse::<std::net::IpAddr>() {
            let ip_matches: Vec<_> = config
                .profiles
                .iter()
                .filter(|profile| {
                    profile.protocol == Protocol::Ssh
                        && profile
                            .host
                            .trim()
                            .parse::<std::net::IpAddr>()
                            .is_ok_and(|host_ip| host_ip == ip)
                })
                .collect();
            match ip_matches.as_slice() {
                [profile] => return Ok(Some((*profile).clone())),
                [] => {}
                _ => bail!("IP {ip} 匹配到多个本地会话，请使用名称或 UUID 指定连接"),
            }
        }
        Ok(None)
    }

    fn profile(&self, config: &Config) -> Result<Profile> {
        let profile = if let Some(selector) = &self.profile {
            self.find_local_profile(config, selector)?
                .context("找不到已保存会话；--profile 使用完整名称、UUID 或 IP")?
        } else {
            Profile {
                name: "CLI".into(),
                host: self.host.clone().context("缺少 --host")?,
                username: self.user.clone().context("缺少 --user")?,
                port: self.port.unwrap_or(22),
                auth: if self.identity.is_some() {
                    AuthMethod::PrivateKey
                } else {
                    AuthMethod::Password
                },
                key_path: self.identity.clone().unwrap_or_default(),
                ..Default::default()
            }
        };
        if profile.protocol != Protocol::Ssh {
            bail!("CLI 仅支持 SSH 会话");
        }
        profile.validate()?;
        Ok(profile)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn secret_is_bounded_and_preserves_spaces_without_echoing() {
        assert_eq!(
            &*read_secret(&b"  test only  \r\nignored"[..]).await.unwrap(),
            "  test only  "
        );
        assert!(read_secret(&b""[..]).await.is_err());
        assert!(read_secret(&vec![b'x'; 16385][..]).await.is_err());
        assert!(read_secret(&b"bad\0secret"[..]).await.is_err());
    }
    #[test]
    fn ambiguous_profile_names_require_uuid_and_non_ssh_is_rejected() {
        let first = Profile {
            name: "demo".into(),
            host: "127.0.0.1".into(),
            ..Default::default()
        };
        let second = Profile {
            id: uuid::Uuid::new_v4(),
            ..first.clone()
        };
        let mut config = Config {
            profiles: vec![first.clone(), second],
            ..Default::default()
        };
        let mut options = Options::parse(
            ["exec", "--profile", "demo", "--", "whoami"]
                .map(Into::into)
                .to_vec(),
        )
        .unwrap();
        assert!(options.profile(&config).is_err());
        options.profile = Some(first.id.to_string());
        assert_eq!(options.profile(&config).unwrap().id, first.id);
        config.profiles[0].protocol = Protocol::Telnet;
        assert!(options.profile(&config).is_err());
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn cli_vault_gate_allows_dpapi_and_reports_clear_error_when_master_password_locked() {
        let root =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/cli-vault-gate-tests");
        std::fs::create_dir_all(&root).unwrap();
        let temp = tempfile::tempdir_in(root).unwrap();
        ensure_cli_vault_ready(temp.path(), true, false)
            .await
            .expect("Mode 1 DPAPI should auto-initialize and unlock in CLI");

        let vault = rshell_core::vault::Vault::for_dir(temp.path());
        vault
            .switch_to_master_password("StrongMaster#2026", None)
            .unwrap();
        vault.lock_with_options(true).unwrap();

        // With password_stdin=true (non-interactive for master password prompt), returns clear actionable message.
        let err = ensure_cli_vault_ready(temp.path(), true, false)
            .await
            .unwrap_err()
            .to_string();
        assert!(
            err.contains("数据保险库已锁定"),
            "unexpected error message: {err}"
        );
        // Metadata-only local search remains allowed even while locked.
        ensure_cli_vault_ready(temp.path(), true, true)
            .await
            .expect("local metadata-only search should succeed while locked");
    }
}
