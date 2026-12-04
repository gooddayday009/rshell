use super::{Action, Options, stdin_secret};
use anyhow::{Context, Result, bail, ensure};
use rshell_core::{
    config::Profile,
    jumpserver::{Access, Account, AuthStep, Client, Settings, preferred_account},
};
use uuid::Uuid;
use zeroize::Zeroizing;

pub(super) async fn resolve(
    settings: Settings,
    asset_id: Uuid,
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
    let asset = client.authorized_asset(asset_id).await?;
    let accounts = client.accounts_for(asset_id, access).await?;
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
