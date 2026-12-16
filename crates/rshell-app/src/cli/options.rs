use anyhow::{Context, Result, bail};
use std::{collections::HashSet, ffi::OsString, path::PathBuf};

pub const HELP: &str = "RShell CLI — 无界面 SSH / SFTP

默认关闭：请先在 RShell 设置 → 会话 中启用“启用命令行（CLI）”。
CLI 只主动连接目标服务器，不监听端口。此开关不能隔离同一系统用户下的恶意程序。

用法：
  rshell-cli exec [连接参数] -- \"完整远端命令\"
  rshell-cli sftp ls [连接参数] [--json] -- <远端目录>
  rshell-cli sftp upload [连接参数] -- <本地文件> <远端文件>
  rshell-cli sftp download [连接参数] -- <远端文件> <本地文件>
  rshell-cli sftp sync upload [连接参数] [--dry-run] [--delete] [--json] -- <本地目录> <远端目录>
  rshell-cli sftp sync download [连接参数] [--dry-run] [--delete] [--json] -- <远端目录> <本地目录>
  rshell-cli jumpserver login [登录参数] [--password-stdin] [--mfa-stdin] [--remember-login]
  rshell-cli search [--json] [-- <会话名或IP关键词>]

连接方式：
  --profile <名称|UUID|IP>       使用已保存 SSH 会话，未匹配本地会话时自动按 JumpServer 资产解析（按名称搜索时需用 IP 确认）
  普通 IP/账号/密码直接连接会被拒绝；请使用系统 ssh -p <端口> <账号>@<IP>。
  --jumpserver-ip <IP>           按名称搜索 JumpServer 资产时用于确认目标 IP
  --jumpserver-account <账号>    JumpServer 授权账号别名或用户名，需唯一匹配
  --password-stdin               从标准输入第一行读取 SSH 密码、私钥口令或 JumpServer 登录密码
  --mfa-stdin                    JumpServer 要求 MFA 时，从 stdin 下一行读取验证码
  --mfa-type <类型>              otp、sms、email、otp_radius、mfa_custom；多种方式时须指定
登录参数（仅 jumpserver login，未提供时沿用已保存配置）：
  --jumpserver-url <HTTPS地址>   Web/API 根地址
  --jumpserver-ssh-host <主机>    KoKo SSH 入口
  --jumpserver-ssh-port <端口>    默认 2222
  --jumpserver-user <用户名>     JumpServer 登录用户名
  --jumpserver-org <组织UUID>    多组织时由用户指定
  --remember-login               成功后保存实例配置及受保护登录状态，供后续 CLI 使用
通用参数：
  --config-dir <目录>            优先于 RSHELL_CONFIG_DIR 和默认用户配置
  --timeout <秒>                 整个操作的超时，默认 300，范围 1-86400
  --dry-run                      仅预览目录同步差异，不写入同步目录
  --delete                       目录同步时显式删除目标端多余条目，默认保留
  -h, --help                     显示帮助
  -V, --version                  显示版本

exec 不分配 PTY，不转发 stdin，不自动拼接或转义命令；-- 后必须是一个完整参数。
SFTP upload/download 传输单文件且不覆盖；sync 递归按内容比较并更新同名文件。
sync 同步源目录的内容到目标根目录；远端根必须为绝对路径。失败可能保留 .part。
首次主机密钥自动保存，密钥变化自动替换。已保存会话的隧道和空闲发送不启用。
JumpServer SFTP 路径以 KoKo 暴露的 / 为根；目录同步按服务端权限及扩展能力执行。
密码不接受命令行参数值；不指定 --password-stdin 时尝试会话已有加密凭据。
退出码：远端命令原码；SFTP 成功 0；用法错误 2；超时 124；取消 130；其他错误 255。";

#[derive(Debug)]
pub enum Action {
    Help,
    Version,
    JumpServerLogin,
    Exec(String),
    List(String),
    Upload {
        local: PathBuf,
        remote: String,
    },
    Download {
        remote: String,
        local: PathBuf,
    },
    Sync {
        local: PathBuf,
        remote: String,
        upload: bool,
    },
    Search(Option<String>),
}
#[derive(Debug)]
pub struct Options {
    pub action: Action,
    pub profile: Option<String>,
    pub jumpserver_asset: Option<String>,
    pub jumpserver_ip: Option<std::net::IpAddr>,
    pub jumpserver_account: Option<String>,
    pub host: Option<String>,
    pub user: Option<String>,
    pub port: Option<u16>,
    pub identity: Option<String>,
    pub password_stdin: bool,
    pub mfa_stdin: bool,
    pub mfa_type: Option<String>,
    pub jumpserver_url: Option<String>,
    pub jumpserver_ssh_host: Option<String>,
    pub jumpserver_ssh_port: Option<u16>,
    pub jumpserver_user: Option<String>,
    pub jumpserver_org: Option<String>,
    pub remember_login: bool,
    pub config_dir: Option<PathBuf>,
    pub timeout: u64,
    pub json: bool,
    pub dry_run: bool,
    pub delete: bool,
}
fn text(value: OsString) -> Result<String> {
    value
        .into_string()
        .map_err(|_| anyhow::anyhow!("参数必须是有效 Unicode"))
}
impl Options {
    pub fn parse(args: Vec<OsString>) -> Result<Self> {
        let mut options = Self {
            action: Action::Help,
            profile: None,
            jumpserver_asset: None,
            jumpserver_ip: None,
            jumpserver_account: None,
            host: None,
            user: None,
            port: None,
            identity: None,
            password_stdin: false,
            mfa_stdin: false,
            mfa_type: None,
            jumpserver_url: None,
            jumpserver_ssh_host: None,
            jumpserver_ssh_port: None,
            jumpserver_user: None,
            jumpserver_org: None,
            remember_login: false,
            config_dir: None,
            timeout: 300,
            json: false,
            dry_run: false,
            delete: false,
        };
        if args.is_empty() || (args.len() == 1 && matches!(args[0].to_str(), Some("--help" | "-h")))
        {
            return Ok(options);
        }
        if args.len() == 1 && matches!(args[0].to_str(), Some("--version" | "-V")) {
            options.action = Action::Version;
            return Ok(options);
        }
        let mut args = args.into_iter();
        let command = text(args.next().unwrap())?;
        let operation = if command == "sftp" {
            text(
                args.next()
                    .context("sftp 需要 ls、upload、download 或 sync")?,
            )?
        } else if matches!(command.as_str(), "search" | "ls") {
            "search".into()
        } else if command == "jumpserver" {
            let sub = text(args.next().context("jumpserver 需要 login、search 或 ls")?)?;
            match sub.as_str() {
                "search" | "ls" => "search".into(),
                "login" => "login".into(),
                "--help" | "-h" => return Ok(options),
                _ => bail!("未知 jumpserver 操作，支持 login、search 或 ls"),
            }
        } else if command == "exec" {
            command
        } else {
            bail!("未知命令，支持 exec、sftp 或 search");
        };
        if !matches!(
            operation.as_str(),
            "exec" | "ls" | "upload" | "download" | "sync" | "search" | "login"
        ) {
            bail!("未知 SFTP 操作");
        }
        let sync_upload = if operation == "sync" {
            match args.next().as_deref().and_then(|v| v.to_str()) {
                Some("upload") => true,
                Some("download") => false,
                Some("--help" | "-h") => return Ok(options),
                _ => bail!("sftp sync 需要 upload 或 download 方向"),
            }
        } else {
            false
        };
        let mut seen = HashSet::new();
        let mut positional = Vec::new();
        while let Some(arg) = args.next() {
            let flag = text(arg)?;
            if flag == "--" {
                positional.extend(args);
                break;
            }
            if flag == "--help" || flag == "-h" {
                return Ok(options);
            }
            if !seen.insert(flag.clone()) {
                bail!("参数不能重复");
            }
            if flag == "--password-stdin" {
                options.password_stdin = true;
                continue;
            }
            if flag == "--mfa-stdin" {
                options.mfa_stdin = true;
                continue;
            }
            if flag == "--remember-login" {
                options.remember_login = true;
                continue;
            }
            if flag == "--json" {
                options.json = true;
                continue;
            }
            if flag == "--dry-run" {
                options.dry_run = true;
                continue;
            }
            if flag == "--delete" {
                options.delete = true;
                continue;
            }
            if operation == "search" && !flag.starts_with('-') {
                positional.push(flag.into());
                continue;
            }
            if !matches!(
                flag.as_str(),
                "--profile"
                    | "--mfa-type"
                    | "--jumpserver-url"
                    | "--jumpserver-ssh-host"
                    | "--jumpserver-ssh-port"
                    | "--jumpserver-user"
                    | "--jumpserver-org"
                    | "--jumpserver-asset"
                    | "--jumpserver-ip"
                    | "--jumpserver-account"
                    | "--host"
                    | "--user"
                    | "--port"
                    | "--identity"
                    | "--config-dir"
                    | "--timeout"
            ) {
                // Do not echo unknown arguments: a misplaced password could be one.
                bail!("未知参数；命令和文件路径必须位于 -- 后");
            }
            let value = args.next().context("参数缺少值")?;
            if value.to_str().is_some_and(|s| s.starts_with("--")) {
                bail!("参数缺少值");
            }
            if flag == "--config-dir" {
                if value.is_empty() {
                    bail!("配置目录不能为空");
                }
                options.config_dir = Some(value.into());
                continue;
            }
            let value = text(value)?;
            if value.is_empty() {
                bail!("参数值不能为空");
            }
            match flag.as_str() {
                "--mfa-type" => {
                    if !matches!(
                        value.as_str(),
                        "otp" | "sms" | "email" | "otp_radius" | "mfa_custom"
                    ) {
                        bail!("不支持的验证码类型");
                    }
                    options.mfa_type = Some(value);
                }
                "--jumpserver-url" => options.jumpserver_url = Some(value),
                "--jumpserver-ssh-host" => options.jumpserver_ssh_host = Some(value),
                "--jumpserver-ssh-port" => {
                    let port = value.parse::<u16>().context("KoKo 端口必须为 1-65535")?;
                    if port == 0 {
                        bail!("KoKo 端口必须为 1-65535");
                    }
                    options.jumpserver_ssh_port = Some(port);
                }
                "--jumpserver-user" => options.jumpserver_user = Some(value),
                "--jumpserver-org" => options.jumpserver_org = Some(value),
                "--profile" => options.profile = Some(value),
                "--jumpserver-asset" => {
                    if value.chars().any(char::is_control) {
                        bail!("JumpServer 资产标识不能包含控制字符");
                    }
                    options.jumpserver_asset = Some(value);
                }
                "--jumpserver-ip" => {
                    options.jumpserver_ip = Some(
                        value
                            .parse::<std::net::IpAddr>()
                            .context("JumpServer 确认 IP 格式无效")?,
                    );
                }
                "--jumpserver-account" => options.jumpserver_account = Some(value),
                "--host" => options.host = Some(value),
                "--user" => options.user = Some(value),
                "--identity" => options.identity = Some(value),
                "--port" => {
                    options.port = Some(value.parse().context("端口必须为 1-65535")?);
                    if options.port == Some(0) {
                        bail!("端口必须为 1-65535");
                    }
                }
                "--timeout" => {
                    options.timeout = value.parse().context("超时必须为 1-86400 秒")?;
                    if !(1..=86400).contains(&options.timeout) {
                        bail!("超时必须为 1-86400 秒");
                    }
                }
                _ => unreachable!(),
            }
        }
        let has_session_selector = options.profile.is_some() || options.jumpserver_asset.is_some();
        if options.jumpserver_account.is_some() && !has_session_selector {
            bail!("--jumpserver-account 需要同时指定 --profile（或 --jumpserver-asset）");
        }
        if options.jumpserver_ip.is_some() && !has_session_selector {
            bail!("--jumpserver-ip 需要同时指定 --profile（或 --jumpserver-asset）");
        }
        let direct = options.host.is_some()
            || options.user.is_some()
            || options.port.is_some()
            || options.identity.is_some();
        let login_settings = options.jumpserver_url.is_some()
            || options.jumpserver_ssh_host.is_some()
            || options.jumpserver_ssh_port.is_some()
            || options.jumpserver_user.is_some()
            || options.jumpserver_org.is_some()
            || options.remember_login;
        if operation == "login" {
            if has_session_selector
                || direct
                || options.jumpserver_account.is_some()
                || options.dry_run
                || options.delete
                || !positional.is_empty()
            {
                bail!("jumpserver login 仅接受登录参数，不接受资产或远端命令");
            }
            options.action = Action::JumpServerLogin;
            return Ok(options);
        }
        if login_settings {
            bail!("JumpServer 实例参数和 --remember-login 仅用于 jumpserver login");
        }
        if operation == "search" {
            if options.profile.is_some()
                || options.jumpserver_asset.is_some()
                || options.jumpserver_ip.is_some()
                || options.jumpserver_account.is_some()
                || direct
                || options.dry_run
                || options.delete
            {
                bail!("search 仅支持 --json、--password-stdin、--config-dir、--timeout");
            }
            if positional.len() > 1 {
                bail!("search 最多接受一个搜索关键词");
            }
            let query = positional
                .into_iter()
                .next()
                .map(text)
                .transpose()?
                .filter(|value| !value.trim().is_empty());
            options.action = Action::Search(query);
            return Ok(options);
        }
        if options.jumpserver_asset.is_some() {
            if options.profile.is_some() || direct {
                bail!("JumpServer 资产不能与 --profile 或直接连接参数混用");
            }
        } else if options.profile.is_some() {
            if direct {
                bail!("--profile 不能与直接连接参数混用");
            }
        } else if options.host.is_none() || options.user.is_none() {
            bail!("需要 --profile、--jumpserver-asset，或同时提供 --host 与 --user");
        }
        if options.json && !matches!(operation.as_str(), "ls" | "sync") {
            bail!("--json 仅用于 sftp ls 或 sync");
        }
        if (options.dry_run || options.delete) && operation != "sync" {
            bail!("--dry-run 和 --delete 仅用于 sftp sync");
        }
        let expected = if matches!(operation.as_str(), "exec" | "ls") {
            1
        } else {
            2
        };
        if positional.len() != expected {
            bail!("-- 后的参数数量不正确；exec 接收一个完整命令，传输接收源和目标路径");
        }
        if positional
            .iter()
            .any(|p| p.is_empty() || p.to_string_lossy().contains('\0'))
        {
            bail!("命令或路径不能为空或包含 NUL");
        }
        let mut positional = positional.into_iter();
        let first = positional.next().unwrap();
        options.action = match operation.as_str() {
            "exec" => {
                let command = text(first)?;
                if command.trim().is_empty() || command.len() > 65536 {
                    bail!("命令不能为空，且最多 65536 UTF-8 字节");
                }
                Action::Exec(command)
            }
            "ls" => Action::List(text(first)?),
            "upload" => Action::Upload {
                local: first.into(),
                remote: text(positional.next().unwrap())?,
            },
            "download" => Action::Download {
                remote: text(first)?,
                local: positional.next().unwrap().into(),
            },
            "sync" if sync_upload => Action::Sync {
                local: first.into(),
                remote: text(positional.next().unwrap())?,
                upload: true,
            },
            "sync" => Action::Sync {
                remote: text(first)?,
                local: positional.next().unwrap().into(),
                upload: false,
            },
            _ => unreachable!(),
        };
        if options.jumpserver_asset.is_some() {
            options.validate_jumpserver_sftp_path()?;
        }
        Ok(options)
    }

    pub fn validate_jumpserver_sftp_path(&self) -> Result<()> {
        let remote = match &self.action {
            Action::List(remote)
            | Action::Upload { remote, .. }
            | Action::Download { remote, .. }
            | Action::Sync { remote, .. } => Some(remote),
            _ => None,
        };
        if let Some(remote) = remote
            && (!remote.starts_with('/')
                || remote.contains('\\')
                || remote.split('/').any(|part| matches!(part, "." | ".."))
                || remote.chars().any(char::is_control))
        {
            bail!(
                "JumpServer SFTP 路径必须从 KoKo 根目录 / 开始，不能包含 .、..、反斜杠或控制字符"
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn parse(args: &[&str]) -> Result<Options> {
        Options::parse(args.iter().map(OsString::from).collect())
    }
    #[test]
    fn command_and_paths_are_not_requoted_or_parsed_as_options() {
        let options = parse(&[
            "exec",
            "--profile",
            "测试",
            "--",
            "printf '%s' \"a b\"; exit 7",
        ])
        .unwrap();
        assert!(matches!(options.action, Action::Exec(s) if s == "printf '%s' \"a b\"; exit 7"));
        let options = parse(&[
            "sftp",
            "upload",
            "--host",
            "::1",
            "--user",
            "u",
            "--",
            "C:\\a b.txt",
            "--remote",
        ])
        .unwrap();
        assert!(matches!(options.action, Action::Upload { remote, .. } if remote == "--remote"));
    }
    #[test]
    fn reject_ambiguous_or_unsafe_invocations() {
        let asset = "00000000-0000-0000-0000-000000000030";
        for args in [
            vec!["exec", "--profile", "p", "--host", "h", "--", "id"],
            vec!["exec", "--host", "h", "--", "id"],
            vec!["exec", "--profile", "p", "--port", "0", "--", "id"],
            vec!["exec", "--profile", "p", "--timeout", "0", "--", "id"],
            vec!["exec", "--profile", "p", "--", "echo", "lost quoting"],
            vec!["exec", "--profile", "p", "--password", "secret", "--", "id"],
            vec!["exec", "--profile", "p", "--profile", "q", "--", "id"],
            vec!["exec", "--profile", "p", "--json", "--", "id"],
            vec!["sftp", "upload", "--profile", "p", "--", "only-one"],
            vec![
                "sftp",
                "download",
                "--profile",
                "p",
                "--delete",
                "--",
                "/a",
                "a",
            ],
            vec!["sftp", "ls", "--profile", "p", "--dry-run", "--", "/"],
            vec!["sftp", "sync", "--profile", "p", "--", "a", "/a"],
            vec![
                "exec",
                "--jumpserver-asset",
                "web-01",
                "--jumpserver-ip",
                "not-an-ip",
                "--",
                "id",
            ],
            vec![
                "exec",
                "--host",
                "h",
                "--user",
                "u",
                "--jumpserver-ip",
                "10.0.0.1",
                "--",
                "id",
            ],
            vec![
                "exec",
                "--jumpserver-asset",
                asset,
                "--profile",
                "p",
                "--",
                "id",
            ],
            vec![
                "exec",
                "--jumpserver-asset",
                asset,
                "--host",
                "h",
                "--user",
                "u",
                "--",
                "id",
            ],
            vec![
                "exec",
                "--host",
                "h",
                "--user",
                "u",
                "--jumpserver-account",
                "a",
                "--",
                "id",
            ],
            vec!["sftp", "ls", "--jumpserver-asset", asset, "--", "relative"],
            vec!["sftp", "ls", "--jumpserver-asset", asset, "--", "/../x"],
            vec![
                "sftp",
                "sync",
                "upload",
                "--jumpserver-asset",
                asset,
                "--",
                "local",
                "/../target",
            ],
        ] {
            assert!(parse(&args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn jumpserver_login_arguments_and_secret_boundaries() {
        let options = parse(&[
            "jumpserver",
            "login",
            "--jumpserver-url",
            "https://jump.example.com",
            "--jumpserver-ssh-host",
            "koko.example.com",
            "--jumpserver-user",
            "alice",
            "--jumpserver-ssh-port",
            "2222",
            "--password-stdin",
            "--mfa-stdin",
            "--mfa-type",
            "otp",
            "--remember-login",
            "--json",
        ])
        .unwrap();
        assert!(matches!(options.action, Action::JumpServerLogin));
        assert!(options.password_stdin && options.mfa_stdin && options.remember_login);
        assert_eq!(options.jumpserver_ssh_port, Some(2222));
        for args in [
            vec!["jumpserver", "login", "--password", "secret"],
            vec!["jumpserver", "login", "--mfa-code", "123456"],
            vec!["jumpserver", "login", "--jumpserver-ssh-port", "0"],
            vec!["jumpserver", "login", "--mfa-type", "unknown"],
            vec!["jumpserver", "login", "--profile", "p"],
            vec!["jumpserver", "login", "--", "id"],
            vec!["search", "--remember-login"],
            vec![
                "exec",
                "--profile",
                "p",
                "--jumpserver-user",
                "alice",
                "--",
                "id",
            ],
        ] {
            assert!(parse(&args).is_err(), "{args:?}");
        }
    }

    #[test]
    fn directory_sync_direction_and_delete_are_explicit() {
        let options = parse(&[
            "sftp",
            "sync",
            "upload",
            "--profile",
            "p",
            "--",
            "D:\\source",
            "/target",
        ])
        .unwrap();
        assert!(!options.delete && !options.dry_run);
        assert!(matches!(options.action, Action::Sync { upload: true, .. }));
        let options = parse(&[
            "sftp",
            "sync",
            "download",
            "--profile",
            "p",
            "--dry-run",
            "--delete",
            "--json",
            "--",
            "/source",
            "D:\\target",
        ])
        .unwrap();
        assert!(options.delete && options.dry_run && options.json);
        assert!(
            matches!(options.action, Action::Sync { local, remote, upload: false } if remote == "/source" && local == std::path::Path::new("D:\\target"))
        );
    }
}
