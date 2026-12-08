use super::{Action, Options};
use anyhow::{Context, Result, bail, ensure};
use rshell_core::{
    config::Profile,
    jumpserver::{Access, Account, Asset, AuthStep, Client, Settings, preferred_account},
};
use std::{
    io::{IsTerminal, Write},
    net::IpAddr,
};
use uuid::Uuid;
use zeroize::Zeroizing;

pub(super) async fn search_assets(
    settings: Settings,
    query: Option<&str>,
    options: &Options,
) -> Result<Vec<Asset>> {
    let mut client = Client::new(settings)?;
    login(&mut client, options)
        .await
        .context("JumpServer API 登录失败")?;
    let assets = client.authorized_assets().await?;
    let needle = query.map(|value| value.trim().to_lowercase());
    Ok(assets
        .into_iter()
        .filter(|asset| {
            asset.is_active
                && needle.as_ref().is_none_or(|q| {
                    asset.name.to_lowercase().contains(q)
                        || asset.address.to_lowercase().contains(q)
                })
        })
        .collect())
}

pub(super) async fn resolve(
    settings: Settings,
    selector: &str,
    options: &Options,
) -> Result<(Profile, Zeroizing<String>)> {
    let access = match &options.action {
        Action::Exec(_) => Access::Ssh,
        Action::List(_) => Access::SftpList,
        Action::Upload { .. } => Access::SftpUpload,
        Action::Download { .. } => Access::SftpDownload,
        Action::Sync { upload, .. } => Access::SftpSync {
            upload: *upload,
            dry_run: options.dry_run,
            delete: options.delete,
        },
        _ => unreachable!("unsupported JumpServer action passed argument validation"),
    };
    let mut client = Client::new(settings)?;
    login(&mut client, options)
        .await
        .context("JumpServer API 登录失败")?;
    let assets = client.authorized_assets().await?;
    let asset = resolve_asset(
        assets,
        selector,
        options.jumpserver_ip,
        !options.password_stdin && std::io::stdin().is_terminal(),
    )
    .await?;
    let accounts = client.accounts_for(asset.id, access).await?;
    let account = select_account(
        &accounts,
        options.jumpserver_account.as_deref(),
        &client.settings,
    )?;
    ensure!(
        account.has_username && account.has_secret,
        "该资产账号需要本次输入目标凭据，请在 RShell 图形界面连接"
    );
    let resolved = client
        .resolve_for(asset, account.clone(), access, "", "")
        .await
        .context("JumpServer 授权检查或连接凭据申请失败")?;
    let profile = Profile {
        name: "JumpServer CLI".into(),
        host: client.settings.ssh_host,
        port: client.settings.ssh_port,
        username: resolved.username,
        ..Default::default()
    };
    profile.validate()?;
    Ok((profile, resolved.secret))
}

fn address_matches_ip(address: &str, ip: IpAddr) -> bool {
    address
        .trim()
        .parse::<IpAddr>()
        .is_ok_and(|parsed| parsed == ip)
}

fn format_candidates(assets: &[Asset]) -> String {
    assets
        .iter()
        .take(20)
        .map(|asset| format!("  {}  {}  ({})", asset.name, asset.address, asset.id))
        .collect::<Vec<_>>()
        .join("\n")
}

enum AssetSelection {
    Found(Asset),
    NeedsIpConfirmation(Vec<Asset>),
}

fn select_asset(
    assets: Vec<Asset>,
    selector: &str,
    confirm_ip: Option<IpAddr>,
) -> Result<AssetSelection> {
    if let Ok(id) = Uuid::parse_str(selector) {
        let mut matches = assets.into_iter().filter(|asset| asset.id == id);
        let asset = matches.next().context("当前组织未授权该 JumpServer 资产")?;
        ensure!(matches.next().is_none(), "JumpServer 资产列表包含重复 ID");
        ensure!(asset.is_active, "该 JumpServer 资产已停用");
        if let Some(ip) = confirm_ip {
            ensure!(
                address_matches_ip(&asset.address, ip),
                "资产 “{}” 的地址为 {}，与确认 IP {} 不一致",
                asset.name,
                asset.address,
                ip
            );
        }
        return Ok(AssetSelection::Found(asset));
    }

    if let Ok(ip) = selector.parse::<IpAddr>() {
        if let Some(expected) = confirm_ip {
            ensure!(
                expected == ip,
                "指定的 IP ({ip}) 与 --jumpserver-ip ({expected}) 不一致"
            );
        }
        let matches: Vec<Asset> = assets
            .into_iter()
            .filter(|asset| asset.is_active && address_matches_ip(&asset.address, ip))
            .collect();
        return match matches.len() {
            0 => bail!("当前组织未找到 IP 为 {ip} 的已授权 JumpServer 资产"),
            1 => Ok(AssetSelection::Found(matches.into_iter().next().unwrap())),
            _ => bail!(
                "IP {ip} 匹配到多个 JumpServer 资产，请改用 --profile <UUID>：\n{}",
                format_candidates(&matches)
            ),
        };
    }

    let query = selector.trim().to_lowercase();
    let matches: Vec<Asset> = assets
        .into_iter()
        .filter(|asset| asset.is_active && asset.name.to_lowercase().contains(&query))
        .collect();
    if matches.is_empty() {
        bail!("找不到名称包含 “{selector}” 的已授权 JumpServer 资产");
    }
    if let Some(ip) = confirm_ip {
        return confirm_asset_by_ip(matches, ip);
    }
    Ok(AssetSelection::NeedsIpConfirmation(matches))
}

fn confirm_asset_by_ip(matches: Vec<Asset>, ip: IpAddr) -> Result<AssetSelection> {
    let confirmed: Vec<Asset> = matches
        .iter()
        .filter(|asset| address_matches_ip(&asset.address, ip))
        .cloned()
        .collect();
    match confirmed.len() {
        0 => bail!(
            "确认 IP {ip} 不在匹配会话列表中：\n{}",
            format_candidates(&matches)
        ),
        1 => Ok(AssetSelection::Found(confirmed.into_iter().next().unwrap())),
        _ => bail!(
            "确认 IP {ip} 仍匹配到多个 JumpServer 资产，请改用 --profile <UUID>：\n{}",
            format_candidates(&confirmed)
        ),
    }
}

async fn resolve_asset(
    assets: Vec<Asset>,
    selector: &str,
    confirm_ip: Option<IpAddr>,
    interactive: bool,
) -> Result<Asset> {
    match select_asset(assets, selector, confirm_ip)? {
        AssetSelection::Found(asset) => Ok(asset),
        AssetSelection::NeedsIpConfirmation(matches) => {
            if !interactive {
                bail!(
                    "按名称搜索 JumpServer 资产需要用 IP 确认，请添加 --jumpserver-ip <IP>，或直接使用 --profile <IP>：\n{}",
                    format_candidates(&matches)
                );
            }
            let summary = format_candidates(&matches);
            let typed = tokio::task::spawn_blocking(move || -> Result<String> {
                let mut stderr = std::io::stderr().lock();
                writeln!(stderr, "匹配到以下 JumpServer 会话：\n{summary}")?;
                write!(stderr, "请输入目标 IP 以确认连接：")?;
                stderr.flush()?;
                let mut line = String::new();
                std::io::stdin().read_line(&mut line)?;
                Ok(line.trim().to_owned())
            })
            .await??;
            ensure!(!typed.is_empty(), "已取消连接：未输入确认 IP");
            let ip: IpAddr = typed.parse().context("输入的确认 IP 格式无效")?;
            match confirm_asset_by_ip(matches, ip)? {
                AssetSelection::Found(asset) => Ok(asset),
                AssetSelection::NeedsIpConfirmation(_) => unreachable!(),
            }
        }
    }
}

fn select_account<'a>(
    accounts: &'a [Account],
    selector: Option<&str>,
    settings: &Settings,
) -> Result<&'a Account> {
    if let Some(selector) = selector {
        let mut matches = accounts
            .iter()
            .filter(|account| account.alias == selector || account.username == selector);
        let account = matches.next().context("找不到匹配的 JumpServer 授权账号")?;
        ensure!(
            matches.next().is_none(),
            "JumpServer 账号存在歧义，请指定唯一别名"
        );
        return Ok(account);
    }
    preferred_account(accounts, &settings.default_accounts)
        .map(|index| &accounts[index])
        .context("无法唯一选择 JumpServer 授权账号，请提供 --jumpserver-account")
}

pub(super) async fn login_command(
    config: &rshell_core::config::Config,
    path: std::path::PathBuf,
    options: &Options,
) -> Result<()> {
    let mut settings = config
        .jumpserver
        .as_ref()
        .map(|saved| saved.settings.clone())
        .unwrap_or_default();
    if let Some(value) = &options.jumpserver_url {
        settings.url = value.clone();
    }
    if let Some(value) = &options.jumpserver_ssh_host {
        settings.ssh_host = value.clone();
    }
    if let Some(value) = options.jumpserver_ssh_port {
        settings.ssh_port = value;
    }
    if let Some(value) = &options.jumpserver_user {
        settings.username = value.clone();
    }
    if let Some(value) = &options.jumpserver_org {
        settings.org_id = value.clone();
    }
    let mut missing = Vec::new();
    if settings.url.trim().is_empty() {
        missing.push("--jumpserver-url <HTTPS根地址>");
    }
    if settings.ssh_host.trim().is_empty() {
        missing.push("--jumpserver-ssh-host <KoKo主机>");
    }
    if settings.username.trim().is_empty() {
        missing.push("--jumpserver-user <登录用户名>");
    }
    ensure!(
        missing.is_empty(),
        "需要用户提供 JumpServer 登录信息：{}；还需登录密码，可能需要二次验证码；多组织时需 --jumpserver-org <UUID>。密码和验证码通过 stdin 提供，不能放在命令参数中",
        missing.join("、")
    );
    // Credentials from the previous identity must never follow an override.
    if config
        .jumpserver
        .as_ref()
        .is_some_and(|saved| !settings.same_identity(&saved.settings))
    {
        settings.id = Uuid::new_v4();
        settings.remember = false;
        settings.remember_password = false;
    }
    let mut client = Client::new(settings)?;
    login(&mut client, options).await?;
    ensure!(
        !client.settings.org_id.is_empty(),
        "登录成功但有多个组织，请用户提供 --jumpserver-org <组织UUID> 后重试；未保存登录状态"
    );
    ensure!(
        client
            .organizations
            .iter()
            .any(|org| org.id == client.settings.org_id),
        "用户无权访问指定组织；未保存登录状态"
    );
    if options.remember_login {
        #[cfg(any(windows, target_os = "macos"))]
        {
            use rshell_core::{
                config::Config,
                jumpserver::{Saved, credentials},
            };
            let token = client.saved_token().context("登录状态不可保存")?;
            let mut settings = client.settings.clone();
            settings.remember = true;
            let original = config
                .jumpserver
                .as_ref()
                .map(|saved| saved.settings.clone());
            tokio::task::spawn_blocking(move || -> Result<()> {
                let mut latest = Config::load(&path)?;
                ensure!(latest.cli_enabled, "CLI 已关闭，未保存登录状态");
                ensure!(
                    latest.jumpserver.as_ref().map(|saved| &saved.settings) == original.as_ref(),
                    "JumpServer 配置已变化，请重试登录"
                );
                credentials::write(settings.id, &token)?;
                latest.jumpserver = Some(Saved {
                    settings,
                    snapshot: None,
                });
                latest.save(&path)
            })
            .await??;
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        bail!("此平台不支持保存 JumpServer 登录状态");
    }
    if options.json {
        println!(
            "{}",
            serde_json::json!({"status":"logged_in", "remembered":options.remember_login})
        );
    } else {
        println!(
            "JumpServer 登录成功{}",
            if options.remember_login {
                "，已保存登录状态"
            } else {
                "（仅本次验证，未保存）"
            }
        );
    }
    Ok(())
}

async fn input_secret(
    input: &mut (impl tokio::io::AsyncBufRead + Unpin),
    label: &str,
    limit: usize,
) -> Result<Zeroizing<String>> {
    use tokio::io::{AsyncBufReadExt, AsyncReadExt};
    eprintln!(
        "JumpServer 需要用户提供{label}（stdin 下一行；不回显、不保存）；AI 调用方应请求用户输入后继续当前进程"
    );
    let mut bytes = Zeroizing::new(Vec::new());
    let count = input
        .take((limit + 3) as u64)
        .read_until(b'\n', &mut bytes)
        .await?;
    ensure!(count > 0, "缺少{label}，请用户提供后重试登录");
    if bytes.last() == Some(&b'\n') {
        bytes.pop();
        if bytes.last() == Some(&b'\r') {
            bytes.pop();
        }
    }
    ensure!(
        !bytes.is_empty() && bytes.len() <= limit && !bytes.contains(&0),
        "{label}为空、过长或包含 NUL"
    );
    Ok(Zeroizing::new(
        std::str::from_utf8(&bytes)
            .context("认证输入必须为 UTF-8")?
            .to_owned(),
    ))
}

fn mfa_kind<'a>(choices: &'a [String], requested: Option<&str>) -> Result<&'a str> {
    if let Some(kind) = requested {
        return choices
            .iter()
            .find(|choice| choice.as_str() == kind)
            .map(String::as_str)
            .context("服务端不支持指定的 MFA 类型，请用户选择服务端提供的验证方式");
    }
    ensure!(
        choices.len() == 1,
        "需要用户选择 MFA 方式，使用 --mfa-type 指定：{}",
        choices.join("、")
    );
    Ok(&choices[0])
}

async fn login(client: &mut Client, options: &Options) -> Result<()> {
    if options.password_stdin || options.mfa_stdin {
        ensure!(
            !std::io::stdin().is_terminal(),
            "请通过受保护的管道输入密码和验证码，不允许在可回显终端输入"
        );
    }
    // Keep one reader across rounds so a code buffered with the password is not lost.
    let mut input = tokio::io::BufReader::new(tokio::io::stdin());
    let password = if options.password_stdin {
        if options.json {
            eprintln!(
                "{}",
                serde_json::json!({"status":"input_required","field":"password","channel":"stdin"})
            );
        }
        input_secret(&mut input, "登录密码", 16384).await?
    } else {
        #[cfg(any(windows, target_os = "macos"))]
        {
            use rshell_core::jumpserver::credentials;
            let id = client.settings.id;
            if client.settings.remember
                && let Some(token) =
                    tokio::task::spawn_blocking(move || credentials::read(id)).await??
            {
                if client.restore(token).await.is_ok() {
                    return Ok(());
                }
                *client = Client::new(client.settings.clone())?;
            }
            let password = if client.settings.remember_password {
                tokio::task::spawn_blocking(move || credentials::read_password(id)).await??
            } else {
                None
            };
            password.context("需要用户提供 JumpServer 登录密码：使用 --password-stdin；二次验证加 --mfa-stdin，密码和验证码不能放在命令参数中")?
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        bail!("需要用户通过 --password-stdin 提供 JumpServer 登录密码");
    };
    let mut step = client.login(&password).await?;
    drop(password);
    for _ in 0..16 {
        step = match step {
            AuthStep::LoggedIn => return Ok(()),
            AuthStep::Mfa(choices) => {
                let kind = mfa_kind(&choices, options.mfa_type.as_deref())?;
                ensure!(
                    options.mfa_stdin,
                    "需要用户提供 JumpServer 二次验证码；添加 --mfa-stdin，验证方式：{}。验证码仅通过 stdin 提交，不能猜测或绕过",
                    choices.join("、")
                );
                if matches!(kind, "sms" | "email") {
                    client.send_mfa(kind).await?;
                }
                eprintln!("JumpServer MFA 类型：{kind}");
                if options.json {
                    eprintln!(
                        "{}",
                        serde_json::json!({"status":"input_required","field":"mfa_code","mfa_type":kind,"channel":"stdin"})
                    );
                }
                let code = input_secret(&mut input, "二次验证码", 256).await?;
                client.verify_mfa(kind, &code).await?
            }
            AuthStep::Approval => {
                eprintln!(
                    "JumpServer 等待登录审批：请用户联系审批人；CLI 在操作超时内等待，Ctrl+C 取消"
                );
                loop {
                    tokio::time::sleep(std::time::Duration::from_secs(2)).await;
                    let next = client.continue_login().await?;
                    if !matches!(next, AuthStep::Approval) {
                        break next;
                    }
                }
            }
        };
    }
    bail!("JumpServer 认证轮次超过上限，请重新登录")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_asset(name: &str, address: &str) -> Asset {
        Asset {
            id: Uuid::new_v4(),
            name: name.into(),
            address: address.into(),
            nodes: Vec::new(),
            is_active: true,
        }
    }

    #[tokio::test]
    async fn authentication_lines_are_bounded_and_preserve_buffered_mfa() {
        let mut input = tokio::io::BufReader::new(&b" password \r\n654321\r\n"[..]);
        assert_eq!(
            input_secret(&mut input, "密码", 16384)
                .await
                .unwrap()
                .as_str(),
            " password "
        );
        assert_eq!(
            input_secret(&mut input, "验证码", 256)
                .await
                .unwrap()
                .as_str(),
            "654321"
        );
        assert!(input_secret(&mut input, "验证码", 256).await.is_err());
        for invalid in [
            b"\n".as_slice(),
            b"a\0b\n".as_slice(),
            b"12345\n".as_slice(),
            b"\xff\n".as_slice(),
        ] {
            assert!(
                input_secret(&mut tokio::io::BufReader::new(invalid), "验证码", 4)
                    .await
                    .is_err()
            );
        }
    }

    #[test]
    fn mfa_requires_unambiguous_server_offered_method() {
        let choices = vec!["otp".into(), "sms".into()];
        assert!(mfa_kind(&choices, None).is_err());
        assert!(mfa_kind(&choices, Some("email")).is_err());
        assert_eq!(mfa_kind(&choices, Some("sms")).unwrap(), "sms");
        assert_eq!(mfa_kind(&choices[..1], None).unwrap(), "otp");
        assert!(mfa_kind(&[], None).is_err());
    }

    #[test]
    fn select_asset_supports_uuid_ip_and_name_with_ip_confirmation() {
        let a1 = sample_asset("prod-web-01", "10.0.1.10");
        let a2 = sample_asset("prod-web-02", "10.0.1.11");
        let assets = vec![a1.clone(), a2.clone()];

        // UUID match
        let found = select_asset(assets.clone(), &a1.id.to_string(), None).unwrap();
        assert!(matches!(found, AssetSelection::Found(asset) if asset.id == a1.id));

        // Direct IP match
        let found = select_asset(assets.clone(), "10.0.1.11", None).unwrap();
        assert!(matches!(found, AssetSelection::Found(asset) if asset.id == a2.id));

        // Name search without IP requires IP confirmation
        let pending = select_asset(assets.clone(), "prod-web", None).unwrap();
        assert!(matches!(pending, AssetSelection::NeedsIpConfirmation(list) if list.len() == 2));

        // Name search with IP confirms target
        let confirmed = select_asset(
            assets.clone(),
            "prod-web",
            Some("10.0.1.10".parse().unwrap()),
        )
        .unwrap();
        assert!(matches!(confirmed, AssetSelection::Found(asset) if asset.id == a1.id));

        // Name search with mismatched IP fails
        assert!(select_asset(assets, "prod-web", Some("10.0.1.99".parse().unwrap())).is_err());
    }
}
