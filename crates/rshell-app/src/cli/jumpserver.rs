use super::{Action, Options, stdin_secret};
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
    login(&mut client, options.password_stdin)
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
    login(&mut client, options.password_stdin)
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

async fn login(client: &mut Client, password_stdin: bool) -> Result<()> {
    let password = if password_stdin {
        stdin_secret().await?
    } else {
        #[cfg(any(windows, target_os = "macos"))]
        {
            use rshell_core::jumpserver::credentials;

            let id = client.settings.id;
            if client.settings.remember
                && let Some(token) =
                    tokio::task::spawn_blocking(move || credentials::read(id)).await??
            {
                return client
                    .restore(token)
                    .await
                    .context("无法恢复 JumpServer 登录，请在 RShell 中重新登录并选择记住登录");
            }
            let remember_password = client.settings.remember_password;
            let password = if remember_password {
                tokio::task::spawn_blocking(move || credentials::read_password(id)).await??
            } else {
                None
            };
            password.context(
                "请在 RShell 中记住 JumpServer 登录，或通过 --password-stdin 提供登录密码",
            )?
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        bail!("请通过 --password-stdin 提供 JumpServer 登录密码");
    };
    match client.login(&password).await? {
        AuthStep::LoggedIn => Ok(()),
        AuthStep::Mfa(_) | AuthStep::Approval => {
            bail!("JumpServer 需要 MFA 或登录审批，请在 RShell 中完成并选择记住登录")
        }
    }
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
        assert!(
            select_asset(assets, "prod-web", Some("10.0.1.99".parse().unwrap())).is_err()
        );
    }
}
