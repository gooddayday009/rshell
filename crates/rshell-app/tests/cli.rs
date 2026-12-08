#[path = "../../rshell-core/tests/support/headless.rs"]
mod server;
#[path = "../../rshell-core/tests/support/mod.rs"]
mod support;
use rshell_core::config::Config;
use std::{
    path::Path,
    process::{Output, Stdio},
    sync::atomic::Ordering,
    time::Duration,
};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::Command,
};

async fn cli(dir: &Path, args: &[&str], secret: Option<&[u8]>) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_rshell-cli"))
        .args(args)
        .env("RSHELL_CONFIG_DIR", dir)
        .stdin(if secret.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    if let Some(secret) = secret {
        child.stdin.take().unwrap().write_all(secret).await.unwrap();
    }
    tokio::time::timeout(Duration::from_secs(15), child.wait_with_output())
        .await
        .unwrap()
        .unwrap()
}
fn save_profile(dir: &Path, server: &server::Server) {
    Config {
        cli_enabled: true,
        profiles: vec![server.profile.clone()],
        ..Default::default()
    }
    .save(&dir.join("config.json"))
    .unwrap();
}

#[tokio::test]
async fn process_jumpserver_uses_live_permissions_and_koko_token() {
    use rshell_core::jumpserver::{Saved, Settings};
    use serde_json::{Value, json};

    const ASSET: &str = "00000000-0000-0000-0000-000000000030";
    const ORG: &str = "00000000-0000-0000-0000-000000000020";
    const TOKEN: &str = "00000000-0000-0000-0000-000000000040";
    let koko = server::start_with_username("JMS-00000000-0000-0000-0000-000000000040").await;
    let api = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let dir = support::tempdir();
    let config_path = dir.path().join("config.json");
    Config {
        cli_enabled: true,
        jumpserver: Some(Saved {
            settings: Settings {
                url: format!("http://{}", api.local_addr().unwrap()),
                allow_http: true,
                username: "alice".into(),
                ssh_host: "127.0.0.1".into(),
                ssh_port: koko.profile.port,
                ..Default::default()
            },
            snapshot: None,
        }),
        ..Default::default()
    }
    .save(&config_path)
    .unwrap();

    let scenarios = [
        ("ssh", "ssh_client", true),
        ("sftp", "sftp_client", true),
        ("sftp", "sftp_client", true),
        ("sftp", "sftp_client", true),
        ("sftp", "sftp_client", true),
        ("sftp", "sftp_client", false),
        ("sftp", "sftp_client", true),
        ("sftp", "sftp_client", true),
        ("sftp", "sftp_client", false),
    ];
    let mock = tokio::spawn(async move {
        let asset_details = format!("GET /api/v1/perms/users/self/assets/{ASSET}/ HTTP/1.1");
        for (index, (protocol, method, issue_token)) in scenarios.into_iter().enumerate() {
            let details = json!({"permed_protocols":[{"name":protocol}],"permed_accounts":[
                {"alias":"deploy","name":"Deploy","username":"ops","has_secret":true,"has_username":true,
                 "actions":["connect", {"value":"upload"}, {"value":"download"}]},
                {"alias":"other","name":"Other","username":"ops","has_secret":true,"has_username":true,"actions":["connect"]}
            ]});
            let mut rechecked = details.clone();
            if index == 5 {
                rechecked["permed_accounts"][0]["actions"] = json!(["connect", "download"]);
            }
            let mut steps = vec![
                (
                    "POST /api/v1/authentication/auth/ HTTP/1.1",
                    json!({"token":"synthetic-login-token","date_expired":"2099/01/01 08:00:00 +0800"}),
                ),
                (
                    "GET /api/v1/users/profile/permissions/ HTTP/1.1",
                    json!({"id":"alice-id","username":"alice","workbench_orgs":[{"id":ORG,"name":"Test"}]}),
                ),
                (
                    "GET /api/v1/perms/users/self/assets/?limit=200&offset=0 HTTP/1.1",
                    json!([{"id":ASSET,"name":"asset","address":"192.0.2.10"}]),
                ),
                (asset_details.as_str(), details),
                (asset_details.as_str(), rechecked),
            ];
            if issue_token {
                steps.push((
                    "POST /api/v1/authentication/connection-token/ HTTP/1.1",
                    json!({"id":TOKEN,"value":"test-only-secret","is_active":true}),
                ));
            }
            for (expected, response) in steps {
                let (socket, _) = api.accept().await.unwrap();
                let mut socket = BufReader::new(socket);
                let mut line = String::new();
                socket.read_line(&mut line).await.unwrap();
                assert_eq!(line.trim_end(), expected);
                let mut headers = String::new();
                loop {
                    line.clear();
                    assert_ne!(socket.read_line(&mut line).await.unwrap(), 0);
                    if line == "\r\n" {
                        break;
                    }
                    headers.push_str(&line.to_ascii_lowercase());
                }
                let length = headers
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length: "))
                    .map_or(0, |len| len.parse().unwrap());
                let mut body = vec![0; length];
                socket.read_exact(&mut body).await.unwrap();
                if expected.starts_with("POST /api/v1/authentication/auth/") {
                    assert_eq!(
                        serde_json::from_slice::<Value>(&body).unwrap(),
                        json!({"username":"alice","password":"synthetic-password"})
                    );
                } else {
                    assert!(headers.contains("authorization: bearer synthetic-login-token"));
                    if expected.starts_with("POST") {
                        assert_eq!(
                            serde_json::from_slice::<Value>(&body).unwrap(),
                            json!({"asset":ASSET,"account":"deploy","protocol":protocol,"connect_method":method,"input_username":"","input_secret":"","is_reusable":false})
                        );
                    }
                }
                let response = response.to_string();
                socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", response.len(), response).as_bytes()).await.unwrap();
            }
        }
    });
    let output = cli(
        dir.path(),
        &[
            "exec",
            "--jumpserver-asset",
            ASSET,
            "--jumpserver-account",
            "deploy",
            "--password-stdin",
            "--",
            "id",
        ],
        Some(b"synthetic-password\n"),
    )
    .await;
    assert_eq!(
        output.status.code(),
        Some(7),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let source = dir.path().join("上传.bin");
    let destination = dir.path().join("下载.bin");
    let contents = b"\x00\x01\x02\xff";
    std::fs::write(&source, contents).unwrap();
    let remote = "/测试 file.bin";
    let upload_paths = [source.to_str().unwrap(), remote];
    let download_paths = [remote, destination.to_str().unwrap()];
    for (operation, paths, expected_code, revoked) in [
        ("upload", upload_paths.as_slice(), 0, false),
        ("ls", &["/"][..], 0, false),
        ("download", download_paths.as_slice(), 0, false),
        ("upload", upload_paths.as_slice(), 255, false),
        ("upload", upload_paths.as_slice(), 255, true),
    ] {
        if expected_code != 0 {
            std::fs::write(&source, b"must not replace the first upload").unwrap();
        }
        let mut args = vec![
            "sftp",
            operation,
            "--jumpserver-asset",
            ASSET,
            "--jumpserver-account",
            "deploy",
            "--password-stdin",
        ];
        if operation == "ls" {
            args.push("--json");
        }
        args.push("--");
        args.extend_from_slice(paths);
        let output = cli(dir.path(), &args, Some(b"synthetic-password\n")).await;
        assert_eq!(
            output.status.code(),
            Some(expected_code),
            "{operation}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        if revoked {
            assert!(String::from_utf8_lossy(&output.stderr).contains("未授权上传"));
        }
        if operation == "ls" {
            let listing: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(listing["path"], "/");
            assert_eq!(listing["entries"][0]["name"], "测试 file.bin");
            assert_eq!(listing["entries"][0]["size"], contents.len());
        }
    }
    let sync_source = dir.path().join("sync-source");
    let sync_target = dir.path().join("sync-target");
    std::fs::create_dir(&sync_source).unwrap();
    std::fs::create_dir(&sync_target).unwrap();
    std::fs::write(sync_source.join("同步.txt"), contents).unwrap();
    for (direction, flags, paths, expected_code) in [
        (
            "upload",
            &[][..],
            [sync_source.to_str().unwrap(), "/sync"],
            0,
        ),
        (
            "download",
            &[][..],
            ["/sync", sync_target.to_str().unwrap()],
            0,
        ),
        (
            "upload",
            &["--delete"][..],
            [sync_source.to_str().unwrap(), "/sync"],
            255,
        ),
    ] {
        let mut args = vec![
            "sftp",
            "sync",
            direction,
            "--jumpserver-asset",
            ASSET,
            "--jumpserver-account",
            "deploy",
            "--password-stdin",
        ];
        args.extend_from_slice(flags);
        args.push("--");
        args.extend(paths);
        let output = cli(dir.path(), &args, Some(b"synthetic-password\n")).await;
        assert_eq!(
            output.status.code(),
            Some(expected_code),
            "{direction}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        if expected_code != 0 {
            assert!(String::from_utf8_lossy(&output.stderr).contains("未授权删除"));
        }
    }
    assert_eq!(
        std::fs::read(sync_target.join("同步.txt")).unwrap(),
        contents
    );
    tokio::time::timeout(Duration::from_secs(5), mock)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(std::fs::read(&destination).unwrap(), contents);
    assert_eq!(koko.state.files.lock().unwrap()[remote], contents);
    assert_eq!(koko.state.auth_calls.load(Ordering::SeqCst), 7);
    assert_eq!(koko.state.commands.lock().unwrap().as_slice(), [b"id"]);
    let raw = std::fs::read_to_string(&config_path).unwrap();
    for secret in [
        TOKEN,
        "test-only-secret",
        "synthetic-login-token",
        "synthetic-password",
    ] {
        assert!(!raw.contains(secret));
    }
    let config = Config::load(&config_path).unwrap();
    assert!(config.profiles.is_empty());
    assert_eq!(config.known_hosts[0].port, koko.profile.port);
}

#[tokio::test]
async fn process_help_errors_and_output_contract() {
    let dir = support::tempdir();
    let help = cli(dir.path(), &["--help"], None).await;
    assert!(help.status.success());
    assert!(String::from_utf8_lossy(&help.stdout).contains("sftp upload"));
    assert!(!dir.path().join("config.json").exists());
    let error = cli(dir.path(), &["exec", "--password", "do-not-log-this"], None).await;
    assert_eq!(error.status.code(), Some(2));
    assert!(!String::from_utf8_lossy(&error.stderr).contains("do-not-log-this"));
    let server = server::start().await;
    save_profile(dir.path(), &server);
    let output = cli(
        dir.path(),
        &[
            "exec",
            "--profile",
            "CLI loopback",
            "--password-stdin",
            "--",
            "quoted 'a b'; exit 7",
        ],
        Some(b"test-only-secret\r\n"),
    )
    .await;
    assert_eq!(
        output.status.code(),
        Some(7),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.stdout, "hello 你好\n".as_bytes());
    assert_eq!(output.stderr, b"remote error\n");
    assert_eq!(
        server.state.commands.lock().unwrap()[0],
        b"quoted 'a b'; exit 7"
    );
    let config = Config::load(&dir.path().join("config.json")).unwrap();
    assert_eq!(config.known_hosts.len(), 1);
    assert_eq!(config.profiles.len(), 1);
    let bad_auth = cli(
        dir.path(),
        &[
            "exec",
            "--profile",
            "CLI loopback",
            "--password-stdin",
            "--",
            "id",
        ],
        Some(b"incorrect-secret\n"),
    )
    .await;
    assert_eq!(bad_auth.status.code(), Some(255));
    assert!(!String::from_utf8_lossy(&bad_auth.stderr).contains("incorrect-secret"));
    let no_exit = cli(
        dir.path(),
        &[
            "exec",
            "--profile",
            "CLI loopback",
            "--password-stdin",
            "--",
            "missing-exit",
        ],
        Some(b"test-only-secret\n"),
    )
    .await;
    assert_eq!(no_exit.status.code(), Some(255));
    let timed = cli(
        dir.path(),
        &[
            "exec",
            "--profile",
            "CLI loopback",
            "--password-stdin",
            "--timeout",
            "1",
            "--",
            "hang",
        ],
        Some(b"test-only-secret\n"),
    )
    .await;
    assert_eq!(timed.status.code(), Some(124));
    tokio::time::timeout(Duration::from_secs(5), async {
        while server.state.connections.load(Ordering::SeqCst) != 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn direct_ip_credentials_are_rejected_before_input_or_network() {
    let server = server::start().await;
    let dir = support::tempdir();
    save_profile(dir.path(), &server);
    let before = std::fs::read(dir.path().join("config.json")).unwrap();
    for operation in [vec!["exec"], vec!["sftp", "ls"], vec!["sftp", "upload"]] {
        let mut args = operation.clone();
        let port = server.profile.port.to_string();
        args.extend([
            "--host",
            "127.0.0.1",
            "--user",
            "tester",
            "--port",
            &port,
            "--password-stdin",
            "--",
        ]);
        if operation.last() == Some(&"upload") {
            args.extend(["missing", "/target"]);
        } else {
            args.push(if operation[0] == "exec" { "id" } else { "/" });
        }
        // Empty stdin proves rejection precedes credential reads.
        let output = cli(dir.path(), &args, None).await;
        assert_eq!(output.status.code(), Some(255));
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(error.contains("建议使用系统 ssh"), "{error}");
        assert!(!error.contains("标准输入未提供"));
        assert!(output.stdout.is_empty());
    }
    assert_eq!(server.state.auth_calls.load(Ordering::SeqCst), 0);
    assert_eq!(
        std::fs::read(dir.path().join("config.json")).unwrap(),
        before
    );
}

#[tokio::test]
async fn cli_disabled_by_default_and_after_revocation_before_credentials_or_network() {
    let dir = support::tempdir();
    let server = server::start().await;
    let args = [
        "exec",
        "--host",
        "127.0.0.1",
        "--user",
        "tester",
        "--port",
        &server.profile.port.to_string(),
        "--password-stdin",
        "--",
        "id",
    ];
    // No stdin secret: a disabled invocation must reject before trying to read it.
    let output = cli(dir.path(), &args, None).await;
    assert_eq!(output.status.code(), Some(255));
    assert!(String::from_utf8_lossy(&output.stderr).contains("CLI 默认关闭"));
    assert!(!dir.path().join("config.json").exists());
    save_profile(dir.path(), &server);
    let path = dir.path().join("config.json");
    let mut config = Config::load(&path).unwrap();
    config.cli_enabled = false;
    config.profiles[0].remember_secret = true;
    config.save(&path).unwrap();
    std::fs::create_dir(dir.path().join("credentials")).unwrap();
    std::fs::write(
        dir.path()
            .join("credentials")
            .join(format!("{}.bin", server.profile.id)),
        b"deliberately invalid credential fixture",
    )
    .unwrap();
    for args in [
        vec!["exec", "--profile", "CLI loopback", "--", "id"],
        vec![
            "sftp",
            "sync",
            "upload",
            "--profile",
            "CLI loopback",
            "--delete",
            "--",
            "missing",
            "/target",
        ],
    ] {
        let output = cli(dir.path(), &args, None).await;
        assert_eq!(output.status.code(), Some(255));
        assert!(String::from_utf8_lossy(&output.stderr).contains("CLI 默认关闭"));
    }
    assert_eq!(server.state.auth_calls.load(Ordering::SeqCst), 0);
    assert!(Config::load(&path).unwrap().known_hosts.is_empty());
}

#[cfg(windows)]
#[tokio::test]
#[ignore = "requires current-user DPAPI; run scripts/test.ps1 -WithCredentials"]
async fn cli_saved_credentials_read_without_password_arguments() {
    use rshell_core::{credentials::EncryptedCredentials, store::Credentials};
    let mut server = server::start().await;
    server.profile.remember_secret = true;
    let dir = support::tempdir();
    save_profile(dir.path(), &server);
    let mut credentials = EncryptedCredentials(dir.path().join("credentials"));
    credentials
        .write(server.profile.id, "test-only-secret")
        .unwrap();
    let output = cli(
        dir.path(),
        &["exec", "--profile", "CLI loopback", "--", "id"],
        None,
    )
    .await;
    credentials.delete(server.profile.id).unwrap();
    assert_eq!(
        output.status.code(),
        Some(7),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(output.stdout, "hello 你好\n".as_bytes());
}

#[tokio::test]
async fn process_directory_sync_dry_run_default_keep_and_explicit_delete() {
    let server = server::start().await;
    let dir = support::tempdir();
    save_profile(dir.path(), &server);
    let local = dir.path().join("同步 source");
    std::fs::create_dir_all(local.join("nested/empty")).unwrap();
    std::fs::write(local.join("nested/file"), b"payload").unwrap();
    {
        let mut files = server.state.files.lock().unwrap();
        files.insert("/sync/".into(), vec![]);
        files.insert("/sync/extra".into(), b"keep".to_vec());
    }
    let base = [
        "sftp",
        "sync",
        "upload",
        "--profile",
        "CLI loopback",
        "--password-stdin",
        "--json",
    ];
    let mut args = base.to_vec();
    args.extend([
        "--dry-run",
        "--delete",
        "--",
        local.to_str().unwrap(),
        "/sync",
    ]);
    let output = cli(dir.path(), &args, Some(b"test-only-secret\n")).await;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let plan: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(plan["dry_run"], true);
    assert!(
        plan["operations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|op| op["kind"] == "delete_file" && op["path"] == "extra")
    );
    assert!(
        !server
            .state
            .files
            .lock()
            .unwrap()
            .contains_key("/sync/nested/file")
    );
    for delete in [false, true] {
        let mut args = base.to_vec();
        if delete {
            args.push("--delete");
        }
        args.extend(["--", local.to_str().unwrap(), "/sync"]);
        let output = cli(dir.path(), &args, Some(b"test-only-secret\n")).await;
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let files = server.state.files.lock().unwrap();
        assert_eq!(files["/sync/nested/file"], b"payload");
        assert!(files.contains_key("/sync/nested/empty/"));
        assert_eq!(files.contains_key("/sync/extra"), !delete);
    }
    let download = dir.path().join("download");
    let output = cli(
        dir.path(),
        &[
            "sftp",
            "sync",
            "download",
            "--profile",
            "CLI loopback",
            "--password-stdin",
            "--",
            "/sync",
            download.to_str().unwrap(),
        ],
        Some(b"test-only-secret\n"),
    )
    .await;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(
        std::fs::read(download.join("nested/file")).unwrap(),
        b"payload"
    );
}

#[tokio::test]
async fn cli_exec_records_command_history_with_exit_code_and_redaction() {
    use rshell_core::cmd_history::{CommandSource, HistoryJournal};

    let dir = support::tempdir();
    let server = server::start().await;
    save_profile(dir.path(), &server);

    let output = cli(
        dir.path(),
        &[
            "exec",
            "--profile",
            "CLI loopback",
            "--password-stdin",
            "--",
            "curl -u admin:TopSecret99 http://127.0.0.1:8080; exit 7",
        ],
        Some(b"test-only-secret\n"),
    )
    .await;
    assert_eq!(output.status.code(), Some(7));

    let records = HistoryJournal(dir.path().to_path_buf()).load().unwrap();
    assert_eq!(records.len(), 1);
    let rec = &records[0];
    assert_eq!(rec.source, CommandSource::Cli);
    assert_eq!(rec.exit_code, Some(7));
    assert!(rec.has_error_hint);
    assert_eq!(rec.host_label, "CLI loopback");
    assert!(!rec.command.contains("TopSecret99"));
    assert!(rec.command.contains("[已遮盖]"));
    assert!(rec.output_excerpt.contains("hello 你好"));
    assert!(rec.output_excerpt.contains("remote error"));
}

#[tokio::test]
async fn jumpserver_login_mfa_pipe_and_missing_user_input() {
    jumpserver_login_scenarios(false).await;
}

#[cfg(windows)]
#[tokio::test]
#[ignore = "requires current-user JumpServer credential store"]
async fn jumpserver_login_remembers_protected_state() {
    jumpserver_login_scenarios(true).await;
}

async fn cli_delayed_mfa(dir: &Path, args: &[&str]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_rshell-cli"))
        .args(args)
        .env("RSHELL_CONFIG_DIR", dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    input.write_all(b"synthetic-password\n").await.unwrap();
    let mut errors = BufReader::new(child.stderr.take().unwrap());
    let mut prefix = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let mut line = String::new();
            assert_ne!(errors.read_line(&mut line).await.unwrap(), 0);
            prefix.extend_from_slice(line.as_bytes());
            if line.contains("\"field\":\"mfa_code\"") {
                break;
            }
        }
    })
    .await
    .unwrap();
    // Supply the user's code only after observing the input-required event.
    input.write_all(b"654321\n").await.unwrap();
    drop(input);
    tokio::time::timeout(Duration::from_secs(5), errors.read_to_end(&mut prefix))
        .await
        .unwrap()
        .unwrap();
    let mut output = child.wait_with_output().await.unwrap();
    output.stderr = prefix;
    output
}

async fn jumpserver_login_scenarios(remember: bool) {
    use rshell_core::jumpserver::{Saved, Settings};
    use serde_json::json;
    for (kind, enabled, supplied, bad_code) in [
        ("otp", true, true, false),
        ("sms", true, true, false),
        ("email", true, true, false),
        ("otp", false, false, false),
        ("otp", true, false, false),
        ("otp", true, true, true),
    ] {
        if remember && !(enabled && supplied && !bad_code) {
            continue;
        }
        let api = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let dir = support::tempdir();
        let path = dir.path().join("config.json");
        Config {
            cli_enabled: true,
            jumpserver: Some(Saved {
                settings: Settings {
                    url: format!("http://{}", api.local_addr().unwrap()),
                    allow_http: true,
                    ssh_host: "127.0.0.1".into(),
                    username: "alice".into(),
                    ..Default::default()
                },
                snapshot: None,
            }),
            ..Default::default()
        }
        .save(&path)
        .unwrap();
        let original = std::fs::read(&path).unwrap();
        #[cfg(windows)]
        struct Cleanup(uuid::Uuid);
        #[cfg(windows)]
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = rshell_core::jumpserver::credentials::delete(self.0);
            }
        }
        #[cfg(windows)]
        let _cleanup =
            remember.then(|| Cleanup(Config::load(&path).unwrap().jumpserver.unwrap().settings.id));
        let mock = tokio::spawn(async move {
            let mut steps = vec![(
                "/api/v1/authentication/auth/",
                json!({"username":"alice","password":"synthetic-password"}),
                json!({"error":"mfa_required","data":{"choices":[kind]}}),
                200,
            )];
            if enabled && matches!(kind, "sms" | "email") {
                steps.push((
                    "/api/v1/authentication/mfa/send-code/",
                    json!({"type":kind}),
                    json!({}),
                    200,
                ));
            }
            if enabled && supplied {
                steps.push((
                    "/api/v1/authentication/mfa/challenge/",
                    json!({"type":kind,"code":"654321"}),
                    json!({}),
                    if bad_code { 401 } else { 200 },
                ));
                if !bad_code {
                    steps.push(("/api/v1/authentication/auth/", json!({}), json!({"token":"synthetic-token","date_expired":"2099/01/01 08:00:00 +0800"}), 200));
                    steps.push(("/api/v1/users/profile/permissions/", serde_json::Value::Null, json!({"id":"alice-id","username":"alice","workbench_orgs":[{"id":"00000000-0000-0000-0000-000000000020","name":"Test"}]}), 200));
                }
            }
            for (index, (path, expected, response, status)) in steps.into_iter().enumerate() {
                let (socket, _) = tokio::time::timeout(Duration::from_secs(5), api.accept())
                    .await
                    .unwrap()
                    .unwrap();
                let mut socket = BufReader::new(socket);
                let mut line = String::new();
                socket.read_line(&mut line).await.unwrap();
                assert_eq!(
                    line.trim_end(),
                    format!(
                        "{} {path} HTTP/1.1",
                        if expected.is_null() { "GET" } else { "POST" }
                    )
                );
                let mut headers = String::new();
                loop {
                    line.clear();
                    socket.read_line(&mut line).await.unwrap();
                    if line == "\r\n" {
                        break;
                    }
                    headers.push_str(&line.to_lowercase());
                }
                if index > 0 {
                    assert!(headers.contains("cookie: sessionid=synthetic-session"));
                }
                let length = headers
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length: "))
                    .map_or(0, |n| n.parse().unwrap());
                let mut body = vec![0; length];
                socket.read_exact(&mut body).await.unwrap();
                if !expected.is_null() {
                    assert_eq!(
                        serde_json::from_slice::<serde_json::Value>(&body).unwrap(),
                        expected
                    );
                }
                let response = response.to_string();
                socket.write_all(format!("HTTP/1.1 {status} OK\r\nContent-Type: application/json\r\nSet-Cookie: sessionid=synthetic-session; Path=/\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}", response.len()).as_bytes()).await.unwrap();
            }
        });
        let mut args = vec!["jumpserver", "login", "--password-stdin", "--json"];
        if remember {
            args.push("--remember-login");
        }
        if enabled {
            args.extend(["--mfa-stdin", "--mfa-type", kind]);
        }
        let input: &[u8] = if supplied {
            b"synthetic-password\r\n654321\r\n"
        } else {
            b"synthetic-password\n"
        };
        let output = if kind == "otp" && enabled && supplied && !bad_code && !remember {
            cli_delayed_mfa(dir.path(), &args).await
        } else {
            cli(dir.path(), &args, Some(input)).await
        };
        mock.await.unwrap();
        let error = String::from_utf8_lossy(&output.stderr);
        assert!(
            !error.contains("synthetic-password")
                && !error.contains("654321")
                && !error.contains("synthetic-token")
        );
        if enabled && supplied && !bad_code {
            assert!(output.status.success(), "{error}");
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()["status"],
                "logged_in"
            );
        } else {
            assert_eq!(output.status.code(), Some(255));
            assert!(
                error.contains(if !enabled {
                    "需要用户提供 JumpServer 二次验证码"
                } else if !supplied {
                    "缺少二次验证码"
                } else {
                    "验证码错误"
                }),
                "{error}"
            );
        }
        if remember {
            let saved = Config::load(&path).unwrap().jumpserver.unwrap();
            assert!(saved.settings.remember && !saved.settings.remember_password);
            assert!(!saved.settings.org_id.is_empty());
            #[cfg(windows)]
            assert!(
                rshell_core::jumpserver::credentials::read(saved.settings.id)
                    .unwrap()
                    .is_some()
            );
            let text = std::fs::read_to_string(&path).unwrap();
            assert!(
                !text.contains("synthetic-password")
                    && !text.contains("654321")
                    && !text.contains("synthetic-token")
            );
        } else {
            assert_eq!(std::fs::read(&path).unwrap(), original);
        }
    }
}

#[tokio::test]
async fn jumpserver_login_requests_missing_settings_without_network() {
    let dir = support::tempdir();
    Config {
        cli_enabled: true,
        ..Default::default()
    }
    .save(&dir.path().join("config.json"))
    .unwrap();
    let output = cli(
        dir.path(),
        &["jumpserver", "login", "--password-stdin"],
        None,
    )
    .await;
    let error = String::from_utf8_lossy(&output.stderr);
    assert_eq!(output.status.code(), Some(255));
    for required in [
        "需要用户提供",
        "--jumpserver-url",
        "--jumpserver-ssh-host",
        "--jumpserver-user",
        "二次验证码",
    ] {
        assert!(error.contains(required), "{error}");
    }
}
