//! JumpServer Community v4.10.2 API adapter. No target-host credentials are retrieved.
use anyhow::{Context, Result, bail, ensure};
use reqwest::{Method, Url};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{collections::HashSet, time::Duration};
use uuid::Uuid;
use zeroize::Zeroizing;

#[cfg(test)]
#[path = "jumpserver_tests.rs"]
mod tests;

#[cfg(windows)]
#[path = "jumpserver_credentials.rs"]
pub mod credentials;

#[cfg(target_os = "macos")]
#[path = "jumpserver_credentials_macos.rs"]
pub mod credentials;

const MAX_RESPONSE: usize = 4 * 1024 * 1024;
const MAX_ITEMS: usize = 20_000;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Saved {
    pub settings: Settings,
    pub snapshot: Option<Snapshot>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Settings {
    pub id: Uuid,
    pub name: String,
    pub url: String,
    pub ssh_host: String,
    pub ssh_port: u16,
    pub username: String,
    pub org_id: String,
    pub remember: bool,
    pub remember_password: bool,
    pub keep_minutes: u32,
    pub default_accounts: [String; 3],
    pub auto_sync: bool,
    pub sync_interval_minutes: u32,
    pub allow_http: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            id: Uuid::new_v4(),
            name: "JumpServer".into(),
            url: String::new(),
            ssh_host: String::new(),
            ssh_port: 2222,
            username: String::new(),
            org_id: String::new(),
            remember: false,
            remember_password: false,
            auto_sync: true,
            sync_interval_minutes: 60,
            allow_http: false,
            keep_minutes: 480,
            default_accounts: Default::default(),
        }
    }
}

impl Settings {
    pub fn sync_interval(&self) -> Duration {
        Duration::from_secs(u64::from(self.sync_interval_minutes.clamp(1, 43200)) * 60)
    }

    pub fn validate(&self) -> Result<Url> {
        ensure!(
            (1..=43200).contains(&self.sync_interval_minutes),
            "资产刷新间隔必须在 1 分钟至 30 天之间"
        );
        let mut url =
            Url::parse(self.url.trim()).context("请输入完整的 JumpServer Web / API 地址")?;
        ensure!(
            url.host_str().is_some()
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none(),
            "Web 地址不得包含凭据、查询参数或片段"
        );
        ensure!(
            url.scheme() == "https" || (url.scheme() == "http" && self.allow_http),
            "请使用 HTTPS；仅 HTTP 部署需明确勾选允许明文 HTTP"
        );
        ensure!(
            url.path() == "/" || url.path().is_empty(),
            "请输入站点根地址，不包含 /ui 或 API 路径"
        );
        url.set_path("/");
        ensure!(
            !self.name.trim().is_empty() && self.name.len() <= 128,
            "实例名称不能为空或超过 128 字节"
        );
        ensure!(
            !self.ssh_host.trim().is_empty()
                && self.ssh_host.len() <= 253
                && !self
                    .ssh_host
                    .chars()
                    .any(|c| c.is_whitespace() || "/@?#\\".contains(c))
                && self.ssh_port > 0,
            "请输入有效的 KoKo SSH 主机与端口"
        );
        ensure!(
            !self.username.trim().is_empty() && self.username.len() <= 256,
            "请输入登录用户名"
        );
        ensure!(
            self.org_id.is_empty() || Uuid::parse_str(&self.org_id).is_ok(),
            "组织 ID 无效"
        );
        ensure!(
            (1..=43200).contains(&self.keep_minutes),
            "登录保持时间必须在 1 分钟至 30 天之间"
        );
        ensure!(
            self.default_accounts
                .iter()
                .all(|a| a.len() <= 128 && !a.chars().any(char::is_control)),
            "默认账号不能超过 128 字节或包含控制字符"
        );
        Ok(url)
    }

    /// Any change of authority invalidates authentication and cached permissions.
    pub fn same_identity(&self, other: &Self) -> bool {
        self.id == other.id
            && self.url == other.url
            && self.username == other.username
            && self.org_id == other.org_id
            && self.ssh_host == other.ssh_host
            && self.ssh_port == other.ssh_port
            && self.allow_http == other.allow_http
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Organization {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Node {
    pub id: Uuid,
    pub name: String,
    pub key: String,
    #[serde(default)]
    pub full_value: String,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Asset {
    pub id: Uuid,
    pub name: String,
    pub address: String,
    #[serde(default, deserialize_with = "deserialize_asset_nodes")]
    pub nodes: Vec<Uuid>,
    #[serde(default = "yes")]
    pub is_active: bool,
}

fn deserialize_asset_nodes<'de, D>(deserializer: D) -> std::result::Result<Vec<Uuid>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    // v4.10.2 ObjectRelatedField emits {id, name}; existing local snapshots
    // store UUID strings. Preserve the same strict UUID identity for both.
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum NodeRef {
        Id(Uuid),
        Object { id: Uuid },
    }
    Vec::<NodeRef>::deserialize(deserializer).map(|nodes| {
        nodes
            .into_iter()
            .map(|node| match node {
                NodeRef::Id(id) | NodeRef::Object { id } => id,
            })
            .collect()
    })
}

fn yes() -> bool {
    true
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct Snapshot {
    pub user_id: String,
    pub org_id: String,
    pub timestamp: u64,
    pub nodes: Vec<Node>,
    pub assets: Vec<Asset>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssetProtocol {
    pub name: String,
    pub port: Option<u16>,
    pub public: bool,
}

#[derive(Clone, Debug)]
pub struct AssetDetail {
    pub id: Uuid,
    pub name: String,
    pub address: String,
    pub is_active: bool,
    pub platform: Option<String>,
    pub category: Option<String>,
    pub asset_type: Option<String>,
    pub connectivity: Option<String>,
    pub org_name: Option<String>,
    pub nodes: Vec<String>,
    pub labels: Vec<String>,
    pub comment: String,
    pub protocols: Vec<AssetProtocol>,
    pub accounts: Vec<Account>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Account {
    pub alias: String,
    pub name: String,
    pub username: String,
    pub has_secret: bool,
    pub has_username: bool,
    pub actions: Value,
}
impl Account {
    pub fn can_connect(&self) -> bool {
        self.allows("connect")
    }

    pub fn action_labels(&self) -> Vec<String> {
        self.actions
            .as_array()
            .into_iter()
            .flatten()
            .take(32)
            .filter_map(|v| {
                v.get("label")
                    .and_then(Value::as_str)
                    .or_else(|| v.get("value").and_then(Value::as_str))
                    .or_else(|| v.as_str())
                    .map(|s| sanitize_inline(s, 64))
                    .filter(|s| !s.is_empty())
            })
            .collect()
    }

    fn allows(&self, action: &str) -> bool {
        self.actions.as_array().is_some_and(|a| {
            a.iter().any(|v| {
                v.get("value").and_then(Value::as_str) == Some(action) || v.as_str() == Some(action)
            })
        })
    }
}

#[derive(Clone, Copy)]
pub enum Access {
    Ssh,
    SftpList,
    SftpUpload,
    SftpDownload,
    SftpSync {
        upload: bool,
        dry_run: bool,
        delete: bool,
    },
}

impl Access {
    fn protocol(self) -> &'static str {
        match self {
            Self::Ssh => "ssh",
            _ => "sftp",
        }
    }

    fn connection_method(self) -> &'static str {
        match self {
            Self::Ssh => "ssh_client",
            _ => "sftp_client",
        }
    }

    fn check_transfer(self, account: &Account) -> Result<()> {
        match self {
            Self::SftpUpload => ensure!(account.allows("upload"), "该 JumpServer 账号未授权上传"),
            Self::SftpDownload => {
                ensure!(account.allows("download"), "该 JumpServer 账号未授权下载")
            }
            Self::SftpSync {
                upload,
                dry_run,
                delete,
            } => {
                ensure!(
                    account.allows("download"),
                    "目录同步需要读取远端文件，JumpServer 账号未授权下载"
                );
                if upload && !dry_run {
                    ensure!(account.allows("upload"), "该 JumpServer 账号未授权上传");
                    if delete {
                        ensure!(account.allows("delete"), "该 JumpServer 账号未授权删除");
                    }
                }
            }
            Self::Ssh | Self::SftpList => {}
        }
        Ok(())
    }
}

/// Only exact, unambiguous matches among the current permitted accounts may auto-select.
pub fn preferred_account(accounts: &[Account], priorities: &[String; 3]) -> Option<usize> {
    if accounts.len() == 1 {
        return Some(0);
    }
    for wanted in priorities
        .iter()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        let matches: Vec<_> = accounts
            .iter()
            .enumerate()
            .filter(|(_, a)| a.username == wanted || a.alias == wanted)
            .map(|(i, _)| i)
            .collect();
        match matches.as_slice() {
            [index] => return Some(*index),
            [] => {}
            _ => return None,
        }
    }
    None
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn parse_expiry(value: &str) -> Result<u64> {
    // v4.10.2 apps/jumpserver/settings/libs.py uses strftime
    // %Y/%m/%d %H:%M:%S %z, rather than DRF's usual ISO-8601 default.
    let format = time::format_description::parse_borrowed::<2>(
        "[year]/[month]/[day] [hour]:[minute]:[second] [offset_hour sign:mandatory][offset_minute]",
    )?;
    let parsed = time::OffsetDateTime::parse(value, &format)
        .or_else(|_| {
            time::OffsetDateTime::parse(value, &time::format_description::well_known::Rfc3339)
        })
        .context("登录有效期格式不兼容")?;
    u64::try_from(parsed.unix_timestamp()).context("登录有效期早于 Unix 时间起点")
}

#[derive(Serialize, Deserialize)]
struct SavedLogin {
    token: String,
    expires_at: u64,
    authenticated_at: u64,
    url: String,
    username: String,
    ssh_host: String,
    ssh_port: u16,
}
impl Drop for SavedLogin {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.token.zeroize();
    }
}

#[derive(Clone, Debug)]
pub enum AuthStep {
    LoggedIn,
    Mfa(Vec<String>),
    Approval,
}

pub struct Resolved {
    pub asset: Asset,
    pub account: String,
    pub username: String,
    pub secret: Zeroizing<String>,
}

/// Clone shares only the HTTP cookie jar; a GUI generation owns all in-flight requests.
#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    base: Url,
    pub settings: Settings,
    token: Option<Zeroizing<String>>,
    expires_at: u64,
    authenticated_at: u64,
    pub user_id: String,
    pub username: String,
    pub organizations: Vec<Organization>,
}

impl Client {
    pub fn new(settings: Settings) -> Result<Self> {
        let base = settings.validate()?;
        let http = reqwest::Client::builder()
            .cookie_store(true)
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .user_agent("RShell/JumpServer-v4.10.2")
            .build()?;
        Ok(Self {
            http,
            base,
            settings,
            token: None,
            expires_at: 0,
            authenticated_at: 0,
            user_id: String::new(),
            username: String::new(),
            organizations: vec![],
        })
    }

    pub fn logged_in(&self) -> bool {
        self.token.is_some() && now() < self.expires_at
    }
    pub fn expired(&self) -> bool {
        self.token.is_some() && !self.logged_in()
    }
    pub fn remaining_seconds(&self) -> u64 {
        self.expires_at.saturating_sub(now())
    }
    pub fn shorten_session(&mut self) {
        self.expires_at = self.expires_at.min(
            self.authenticated_at
                .saturating_add(u64::from(self.settings.keep_minutes) * 60),
        );
    }
    pub fn saved_token(&self) -> Option<Zeroizing<String>> {
        self.token
            .as_ref()
            .filter(|_| self.logged_in())
            .map(|token| {
                Zeroizing::new(
                    serde_json::to_string(&SavedLogin {
                        token: token.to_string(),
                        expires_at: self.expires_at,
                        authenticated_at: self.authenticated_at,
                        url: self.settings.url.clone(),
                        username: self.settings.username.clone(),
                        ssh_host: self.settings.ssh_host.clone(),
                        ssh_port: self.settings.ssh_port,
                    })
                    .expect("serializable login record"),
                )
            })
    }

    async fn request_raw(
        &self,
        method: Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<(reqwest::StatusCode, Value)> {
        ensure!(!self.expired(), "登录保持时间已到，请重新登录并完成 MFA");
        ensure!(
            path.starts_with("api/v1/") && !path.contains(".."),
            "无效 API 路径"
        );
        let url = self.base.join(path)?;
        let mut request = self
            .http
            .request(method, url)
            .header("Accept", "application/json");
        if let Some(token) = &self.token {
            request = request.bearer_auth(token.as_str());
        }
        if !self.settings.org_id.is_empty() {
            request = request.header("X-JMS-ORG", &self.settings.org_id);
        }
        if let Some(body) = body {
            request = request.json(&body);
        }
        let mut response = request
            .send()
            .await
            .map_err(|_| anyhow::anyhow!("JumpServer 网络请求失败（检查地址、证书和网络）"))?;
        let status = response.status();
        ensure!(
            !status.is_redirection(),
            "JumpServer 返回重定向，请配置实际 API 根地址"
        );
        ensure!(
            response.content_length().unwrap_or(0) <= MAX_RESPONSE as u64,
            "JumpServer 响应超过容量限制"
        );
        let mut bytes = Zeroizing::new(Vec::new());
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| anyhow::anyhow!("JumpServer 响应读取失败"))?
        {
            ensure!(
                bytes.len() + chunk.len() <= MAX_RESPONSE,
                "JumpServer 响应超过容量限制"
            );
            bytes.extend_from_slice(&chunk);
        }
        let value: Value = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).map_err(|_| {
                anyhow::anyhow!("JumpServer 返回非预期 JSON（HTTP {}）", status.as_u16())
            })?
        };
        Ok((status, value))
    }

    fn api_error(status: reqwest::StatusCode, value: &Value) -> anyhow::Error {
        // Never expose arbitrary server bodies: they can echo credentials.
        let code = value
            .get("code")
            .or_else(|| value.get("error"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let hint = match code {
            "acl_review" => "需要资产连接审批，请先在 JumpServer 完成审批",
            "acl_reject" => "资产连接被服务端 ACL 拒绝",
            "acl_face_verify" | "acl_face_online_not_supported" => {
                "此资产要求网页人脸验证，请使用 JumpServer 网页流程"
            }
            "perm_expired" | "perm_account_invalid" => "资产账号权限已失效",
            "session_empty" => "认证挑战已过期，请重新登录",
            "password_failed" | "password_invalid" | "username_password_failed" => {
                "用户名或密码错误"
            }
            "block_login" | "ip_block_login" => {
                "登录失败次数过多，账号或来源 IP 已被临时锁定，请稍后再试"
            }
            "user_invalid" => "账号已禁用、过期或无效，请联系管理员",
            "mfa_unset" => "服务端要求启用 MFA，请先在 JumpServer 网页端绑定 MFA",
            "mfa_failed" | "mfa_code_invalid" | "verify_code_invalid" => "MFA 验证码错误，请重试",
            "need_update_password" | "password_expired" => {
                "账号需要修改密码，请先在 JumpServer 网页端完成改密"
            }
            "login_ip_limit" => "当前来源 IP 不在允许登录范围内",
            "only_allow_auth_from_source" => "当前账号仅允许通过指定认证源登录",
            _ if status.as_u16() == 401 => "登录已失效或验证码错误，请重新认证",
            _ if status.as_u16() == 403 => "服务端拒绝此操作，请检查当前用户权限",
            _ => "请求未通过，请检查账号、验证码或服务端配置",
        };
        anyhow::anyhow!("{hint}（HTTP {}）", status.as_u16())
    }

    async fn request(&self, method: Method, path: &str, body: Option<Value>) -> Result<Value> {
        let (status, value) = self.request_raw(method, path, body).await?;
        if !status.is_success() {
            return Err(Self::api_error(status, &value));
        }
        Ok(value)
    }

    async fn auth_request(&self, body: Value) -> Result<Value> {
        let (status, value) = self
            .request_raw(Method::POST, "api/v1/authentication/auth/", Some(body))
            .await?;
        if status.is_success() {
            return Ok(value);
        }
        // JumpServer deployments may return HTTP 400 for MFA / login-confirm challenges.
        if status.as_u16() == 400
            && matches!(
                value.get("error").and_then(Value::as_str),
                Some("mfa_required" | "login_confirm_wait")
            )
        {
            return Ok(value);
        }
        Err(Self::api_error(status, &value))
    }

    pub async fn login(&mut self, password: &str) -> Result<AuthStep> {
        ensure!(!password.is_empty(), "请输入登录密码");
        self.token = None;
        self.expires_at = 0;
        let response = self
            .auth_request(json!({
                "username": self.settings.username, "password": password
            }))
            .await?;
        self.accept_auth(response).await
    }

    pub async fn continue_login(&mut self) -> Result<AuthStep> {
        let response = self.auth_request(json!({})).await?;
        self.accept_auth(response).await
    }

    pub async fn verify_mfa(&mut self, kind: &str, code: &str) -> Result<AuthStep> {
        ensure!(!code.is_empty() && code.len() <= 256, "请输入有效验证码");
        self.request(
            Method::POST,
            "api/v1/authentication/mfa/challenge/",
            Some(json!({"type":kind,"code":code})),
        )
        .await?;
        self.continue_login().await
    }

    pub async fn send_mfa(&self, kind: &str) -> Result<()> {
        self.request(
            Method::POST,
            "api/v1/authentication/mfa/send-code/",
            Some(json!({"type":kind})),
        )
        .await?;
        Ok(())
    }

    async fn accept_auth(&mut self, response: Value) -> Result<AuthStep> {
        match response.get("error").and_then(Value::as_str) {
            Some("mfa_required") => {
                let choices = response
                    .pointer("/data/choices")
                    .and_then(Value::as_array)
                    .context("MFA 类型响应不完整")?;
                let choices: Vec<_> = choices
                    .iter()
                    .filter_map(Value::as_str)
                    .filter(|kind| {
                        matches!(*kind, "otp" | "sms" | "email" | "otp_radius" | "mfa_custom")
                    })
                    .take(16)
                    .map(str::to_owned)
                    .collect();
                ensure!(
                    !choices.is_empty(),
                    "服务端未提供验证码型 MFA；人脸或 Passkey 请使用 JumpServer 网页认证"
                );
                Ok(AuthStep::Mfa(choices))
            }
            Some("login_confirm_wait") => Ok(AuthStep::Approval),
            Some(_) => bail!("服务端未完成登录，请检查认证或审批状态"),
            None => {
                let token = response
                    .get("token")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty() && s.len() <= 4096)
                    .context("登录响应缺少有效令牌")?;
                let expiry = response
                    .get("date_expired")
                    .and_then(Value::as_str)
                    .context("登录响应缺少有效期")?;
                let server_expiry = parse_expiry(expiry)?;
                self.authenticated_at = now();
                self.expires_at = server_expiry
                    .min(now().saturating_add(u64::from(self.settings.keep_minutes) * 60));
                ensure!(self.expires_at > now(), "服务端登录令牌已经过期");
                self.token = Some(Zeroizing::new(token.to_owned()));
                if let Err(error) = self.load_identity().await {
                    self.token = None;
                    return Err(error);
                }
                Ok(AuthStep::LoggedIn)
            }
        }
    }

    pub async fn restore(&mut self, token: Zeroizing<String>) -> Result<()> {
        ensure!(
            !token.is_empty() && token.len() <= 2560,
            "保存的登录状态无效"
        );
        let mut saved: SavedLogin =
            serde_json::from_str(&token).context("保存的登录状态格式无效")?;
        ensure!(
            saved.url == self.settings.url
                && saved.username == self.settings.username
                && saved.ssh_host == self.settings.ssh_host
                && saved.ssh_port == self.settings.ssh_port,
            "保存的登录状态与当前实例不一致"
        );
        self.authenticated_at = saved.authenticated_at;
        self.expires_at = saved.expires_at;
        self.shorten_session();
        ensure!(
            self.expires_at > now() && self.authenticated_at <= now(),
            "保存的登录状态已过期，请重新登录并完成 MFA"
        );
        self.token = Some(Zeroizing::new(std::mem::take(&mut saved.token)));
        if let Err(error) = self.load_identity().await {
            self.token = None;
            return Err(error);
        }
        Ok(())
    }

    async fn load_identity(&mut self) -> Result<()> {
        let value = self
            .request(Method::GET, "api/v1/users/profile/permissions/", None)
            .await?;
        self.user_id = value
            .get("id")
            .and_then(Value::as_str)
            .context("用户 ID 缺失")?
            .to_owned();
        self.username = value
            .get("username")
            .and_then(Value::as_str)
            .context("用户名缺失")?
            .to_owned();
        ensure!(
            self.username == self.settings.username,
            "登录身份与配置用户名不一致"
        );
        self.organizations = serde_json::from_value(
            value
                .get("workbench_orgs")
                .cloned()
                .context("组织列表缺失")?,
        )
        .context("组织列表格式错误")?;
        ensure!(
            !self.organizations.is_empty() && self.organizations.len() <= 256,
            "没有可用组织或组织数量超限"
        );
        if self.settings.org_id.is_empty() && self.organizations.len() == 1 {
            self.settings.org_id = self.organizations[0].id.clone();
        }
        Ok(())
    }

    async fn list<T: serde::de::DeserializeOwned>(&self, path: &str) -> Result<Vec<T>> {
        let mut result = Vec::new();
        let mut offset = 0;
        loop {
            let value = self
                .request(
                    Method::GET,
                    &format!("{path}?limit=200&offset={offset}"),
                    None,
                )
                .await?;
            let (items, more) = if let Some(items) = value.as_array() {
                (items, false)
            } else {
                let items = value
                    .get("results")
                    .and_then(Value::as_array)
                    .context("分页响应缺少 results")?;
                (items, value.get("next").is_some_and(|n| !n.is_null()))
            };
            ensure!(
                result.len() + items.len() <= MAX_ITEMS,
                "授权列表超过 20000 项限制，未替换缓存"
            );
            for item in items {
                result.push(
                    serde_json::from_value(item.clone())
                        .context("授权列表数据格式不兼容 v4.10.2")?,
                );
            }
            if !more {
                break;
            }
            ensure!(!items.is_empty(), "分页无进展，未替换缓存");
            // Reconstruct same-origin pagination. Never follow a server-supplied URL with credentials.
            offset += items.len();
        }
        Ok(result)
    }

    pub async fn sync(&self) -> Result<Snapshot> {
        ensure!(self.logged_in(), "请先登录 JumpServer");
        ensure!(
            self.organizations
                .iter()
                .any(|o| o.id == self.settings.org_id),
            "请选择有权限的组织"
        );
        let raw_nodes: Vec<Value> = self.list("api/v1/perms/users/self/nodes/").await?;
        // v4.10.2 PermNode adds virtual categories with non-UUID IDs. They are
        // not asset-node relations: render real directories and our ungrouped
        // fallback from the full authorized asset list, not empty virtual nodes.
        let nodes: Vec<Node> = raw_nodes
            .into_iter()
            .filter(|node| {
                !matches!(
                    node.get("id").and_then(Value::as_str),
                    Some("favorite" | "ungrouped")
                )
            })
            .map(|node| serde_json::from_value(node).context("授权节点数据格式不兼容 v4.10.2"))
            .collect::<Result<_>>()?;
        let assets: Vec<Asset> = self.list("api/v1/perms/users/self/assets/").await?;
        ensure!(
            nodes.iter().map(|n| n.id).collect::<HashSet<_>>().len() == nodes.len()
                && assets.iter().map(|a| a.id).collect::<HashSet<_>>().len() == assets.len(),
            "分页存在重复条目，请重新同步"
        );
        ensure!(
            nodes
                .iter()
                .all(|n| n.key.split(':').count() <= 64 && n.name.len() <= 1024)
                && assets
                    .iter()
                    .all(|a| a.name.len() <= 1024 && a.address.len() <= 1024),
            "资产或节点字段超过容量限制"
        );
        Ok(Snapshot {
            user_id: self.user_id.clone(),
            org_id: self.settings.org_id.clone(),
            nodes,
            assets,
            timestamp: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_secs(),
        })
    }

    /// v4.10.2 exposes permitted accounts on asset details, not a global self-account route.
    /// Aggregate names only; candidates never grant authorization to another asset.
    pub async fn default_account_candidates(&self) -> Result<Vec<String>> {
        self.default_account_candidates_with_progress(|_, _| {})
            .await
    }

    /// Same as [`Self::default_account_candidates`], reporting `(completed, total)` asset detail
    /// requests as they finish.
    pub async fn default_account_candidates_with_progress<F>(
        &self,
        mut on_progress: F,
    ) -> Result<Vec<String>>
    where
        F: FnMut(usize, usize),
    {
        const CANDIDATE_CONCURRENCY: usize = 16;

        ensure!(self.logged_in(), "请先登录 JumpServer");
        ensure!(
            self.organizations
                .iter()
                .any(|o| o.id == self.settings.org_id),
            "请选择有权限的组织"
        );
        let raw_assets: Vec<Value> = self.list("api/v1/perms/users/self/assets/").await?;
        let mut asset_ids = Vec::new();
        let mut visited = HashSet::new();
        for raw in raw_assets {
            let asset: Asset =
                serde_json::from_value(raw.clone()).context("授权列表数据格式不兼容 v4.10.2")?;
            if !asset.is_active || !visited.insert(asset.id) {
                continue;
            }
            if let Some(protocols) = raw.get("protocols").and_then(Value::as_array)
                && !protocols.is_empty()
                && !protocols.iter().any(|p| {
                    p.get("name").and_then(Value::as_str) == Some("ssh")
                        || p.as_str() == Some("ssh")
                })
            {
                continue;
            }
            asset_ids.push(asset.id);
        }

        let total = asset_ids.len();
        on_progress(0, total);
        if total == 0 {
            return Ok(Vec::new());
        }

        let semaphore = std::sync::Arc::new(tokio::sync::Semaphore::new(CANDIDATE_CONCURRENCY));
        let mut join_set = tokio::task::JoinSet::new();
        for asset_id in asset_ids {
            let client = self.clone();
            let semaphore = std::sync::Arc::clone(&semaphore);
            join_set.spawn(async move {
                let _permit = semaphore
                    .acquire_owned()
                    .await
                    .context("授权账号查询已取消")?;
                let value = client
                    .request(
                        Method::GET,
                        &format!("api/v1/perms/users/self/assets/{asset_id}/"),
                        None,
                    )
                    .await?;
                let protocols = value
                    .get("permed_protocols")
                    .and_then(Value::as_array)
                    .context("授权协议列表缺失")?;
                if !protocols
                    .iter()
                    .any(|p| p.get("name").and_then(Value::as_str) == Some("ssh"))
                {
                    return Ok::<Vec<String>, anyhow::Error>(Vec::new());
                }
                let accounts: Vec<Account> = serde_json::from_value(
                    value
                        .get("permed_accounts")
                        .cloned()
                        .context("授权账号列表缺失")?,
                )?;
                ensure!(accounts.len() <= 256, "授权账号数量超过限制");
                let mut names = Vec::new();
                for account in accounts.into_iter().filter(Account::can_connect) {
                    for name in [account.username, account.alias] {
                        if name.is_empty() {
                            continue;
                        }
                        ensure!(
                            name.len() <= 128 && !name.chars().any(char::is_control),
                            "授权账号名称无效"
                        );
                        names.push(name);
                    }
                }
                Ok(names)
            });
        }

        let mut candidates = std::collections::BTreeSet::new();
        let mut completed = 0usize;
        while let Some(joined) = join_set.join_next().await {
            let names = match joined {
                Ok(Ok(names)) => names,
                Ok(Err(error)) => {
                    join_set.abort_all();
                    return Err(error);
                }
                Err(error) => {
                    join_set.abort_all();
                    return Err(anyhow::anyhow!("查询授权账号任务异常：{error}"));
                }
            };
            for name in names {
                candidates.insert(name);
                ensure!(candidates.len() <= MAX_ITEMS, "默认账号候选数量超过限制");
            }
            completed += 1;
            on_progress(completed, total);
        }
        Ok(candidates.into_iter().collect())
    }

    /// List authorized assets in the current organization's live authorization list.
    pub async fn authorized_assets(&self) -> Result<Vec<Asset>> {
        ensure!(self.logged_in(), "请先登录 JumpServer");
        ensure!(
            self.organizations
                .iter()
                .any(|org| org.id == self.settings.org_id),
            "请选择有权限的组织"
        );
        self.list("api/v1/perms/users/self/assets/").await
    }

    /// Find an active asset in the current organization's live authorization list.
    pub async fn authorized_asset(&self, id: Uuid) -> Result<Asset> {
        let assets = self.authorized_assets().await?;
        let mut matches = assets.into_iter().filter(|asset| asset.id == id);
        let asset = matches.next().context("当前组织未授权该 JumpServer 资产")?;
        ensure!(matches.next().is_none(), "JumpServer 资产列表包含重复 ID");
        ensure!(asset.is_active, "该 JumpServer 资产已停用");
        Ok(asset)
    }

    pub async fn accounts(&self, asset: Uuid) -> Result<Vec<Account>> {
        self.accounts_for(asset, Access::Ssh).await
    }

    pub async fn accounts_for(&self, asset: Uuid, access: Access) -> Result<Vec<Account>> {
        let protocol = access.protocol();
        let value = self
            .request(
                Method::GET,
                &format!("api/v1/perms/users/self/assets/{asset}/"),
                None,
            )
            .await?;
        ensure!(
            value
                .get("permed_protocols")
                .and_then(Value::as_array)
                .is_some_and(|p| p
                    .iter()
                    .any(|p| p.get("name").and_then(Value::as_str) == Some(protocol))),
            "此资产未授权 {} 协议",
            protocol.to_ascii_uppercase()
        );
        let mut accounts: Vec<Account> = serde_json::from_value(
            value
                .get("permed_accounts")
                .cloned()
                .context("授权账号列表缺失")?,
        )?;
        ensure!(accounts.len() <= 256, "授权账号数量超过限制");
        accounts.retain(Account::can_connect);
        ensure!(!accounts.is_empty(), "此资产没有可连接的授权账号");
        Ok(accounts)
    }

    pub async fn resolve(
        &self,
        asset: Asset,
        account: Account,
        input_username: &str,
        input_secret: &str,
    ) -> Result<Resolved> {
        self.resolve_for(asset, account, Access::Ssh, input_username, input_secret)
            .await
    }

    pub async fn resolve_for(
        &self,
        asset: Asset,
        account: Account,
        access: Access,
        input_username: &str,
        input_secret: &str,
    ) -> Result<Resolved> {
        // Recheck current permissions, never trust cached account metadata.
        let current = self.accounts_for(asset.id, access).await?;
        let mut matching = current.into_iter().filter(|a| a.alias == account.alias);
        let account = matching.next().context("账号授权已改变，请重新选择")?;
        ensure!(
            matching.next().is_none(),
            "账号授权存在重复别名，请重新选择"
        );
        access.check_transfer(&account)?;
        ensure!(
            account.has_username || !input_username.is_empty(),
            "此账号需要输入目标用户名"
        );
        ensure!(
            account.has_secret || !input_secret.is_empty(),
            "此账号需要输入本次连接密码"
        );
        let value = self.request(Method::POST, "api/v1/authentication/connection-token/", Some(json!({
            "asset":asset.id,"account":account.alias,"protocol":access.protocol(),"connect_method":access.connection_method(),
            "input_username":input_username,"input_secret":input_secret,"is_reusable":false
        }))).await?;
        ensure!(
            value.get("is_active").and_then(Value::as_bool) == Some(true),
            "连接尚未授权，请在 JumpServer 完成审批或二次认证"
        );
        let id = value
            .get("id")
            .and_then(Value::as_str)
            .context("连接令牌 ID 缺失")?;
        Uuid::parse_str(id).context("连接令牌 ID 无效")?;
        let secret = value
            .get("value")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty() && s.len() <= 4096)
            .context("连接令牌缺失")?;
        // v4.10.2 KoKo pkg/auth/ssh.go: JMS-{id} + token.value password.
        // Use only the explicitly configured KoKo endpoint, never asset.address.
        Ok(Resolved {
            asset,
            account: if account.has_username {
                account.username
            } else {
                input_username.to_owned()
            },
            username: format!("JMS-{id}"),
            secret: Zeroizing::new(secret.to_owned()),
        })
    }

    pub async fn asset_detail(&self, asset: Uuid) -> Result<AssetDetail> {
        ensure!(self.logged_in(), "请先登录 JumpServer");
        let value = self
            .request(
                Method::GET,
                &format!("api/v1/perms/users/self/assets/{asset}/"),
                None,
            )
            .await?;
        parse_asset_detail(asset, &value)
    }
}

fn sanitize_inline(raw: &str, max_chars: usize) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_owned()
    } else {
        let mut out: String = trimmed.chars().take(max_chars).collect();
        out.push('…');
        out
    }
}

fn sanitize_multiline(raw: &str, max_chars: usize) -> String {
    let cleaned: String = raw
        .chars()
        .filter(|&c| !c.is_control() || c == '\n' || c == '\t')
        .collect();
    let trimmed = cleaned.trim();
    if trimmed.chars().count() <= max_chars {
        trimmed.to_owned()
    } else {
        let mut out: String = trimmed.chars().take(max_chars).collect();
        out.push('…');
        out
    }
}

fn extract_display_field(value: Option<&Value>, max_chars: usize) -> Option<String> {
    let v = value?;
    let text = match v {
        Value::String(s) => s.as_str(),
        Value::Object(_) => v
            .get("label")
            .and_then(Value::as_str)
            .or_else(|| v.get("name").and_then(Value::as_str))
            .or_else(|| v.get("full_value").and_then(Value::as_str))
            .or_else(|| v.get("value").and_then(Value::as_str))?,
        _ => return None,
    };
    let clean = sanitize_inline(text, max_chars);
    (!clean.is_empty()).then_some(clean)
}

fn parse_asset_detail(expected_id: Uuid, value: &Value) -> Result<AssetDetail> {
    let id = value
        .get("id")
        .and_then(Value::as_str)
        .map(|s| Uuid::parse_str(s).context("资产 ID 无效"))
        .transpose()?
        .unwrap_or(expected_id);
    ensure!(id == expected_id, "服务端返回的资产 ID 与请求不一致");

    let name = value
        .get("name")
        .and_then(Value::as_str)
        .map(|s| sanitize_inline(s, 512))
        .unwrap_or_default();
    let address = value
        .get("address")
        .and_then(Value::as_str)
        .map(|s| sanitize_inline(s, 512))
        .unwrap_or_default();
    let is_active = value
        .get("is_active")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let platform = extract_display_field(value.get("platform"), 128);
    let category = extract_display_field(value.get("category"), 128);
    let asset_type = extract_display_field(value.get("type"), 128);
    let connectivity = extract_display_field(value.get("connectivity"), 64);
    let org_name = extract_display_field(value.get("org_name"), 128);
    let comment = value
        .get("comment")
        .and_then(Value::as_str)
        .map(|s| sanitize_multiline(s, 2048))
        .unwrap_or_default();

    let nodes = value
        .get("nodes")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .take(64)
        .filter_map(|node| {
            let text = node
                .get("full_value")
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .or_else(|| node.get("name").and_then(Value::as_str))?;
            let clean = sanitize_inline(text, 256);
            (!clean.is_empty()).then_some(clean)
        })
        .collect();

    let labels = value
        .get("labels")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .take(64)
        .filter_map(|item| match item {
            Value::String(s) => {
                let clean = sanitize_inline(s, 128);
                (!clean.is_empty()).then_some(clean)
            }
            Value::Object(_) => {
                let name = item
                    .get("name")
                    .and_then(Value::as_str)
                    .map(|s| sanitize_inline(s, 64))
                    .unwrap_or_default();
                let val = item
                    .get("value")
                    .and_then(Value::as_str)
                    .map(|s| sanitize_inline(s, 64))
                    .unwrap_or_default();
                match (name.is_empty(), val.is_empty()) {
                    (false, false) => Some(format!("{name}: {val}")),
                    (false, true) => Some(name),
                    (true, false) => Some(val),
                    (true, true) => None,
                }
            }
            _ => None,
        })
        .collect();

    let protocols = value
        .get("permed_protocols")
        .or_else(|| value.get("protocols"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .take(64)
        .filter_map(|p| {
            let name = p
                .get("name")
                .and_then(Value::as_str)
                .map(|s| sanitize_inline(s, 64))
                .filter(|s| !s.is_empty())?;
            let port = p
                .get("port")
                .and_then(Value::as_u64)
                .and_then(|port| u16::try_from(port).ok());
            let public = p.get("public").and_then(Value::as_bool).unwrap_or(false);
            Some(AssetProtocol { name, port, public })
        })
        .collect();

    let accounts: Vec<Account> = match value.get("permed_accounts") {
        Some(raw) if !raw.is_null() => {
            let parsed: Vec<Account> =
                serde_json::from_value(raw.clone()).context("授权账号列表格式无效")?;
            ensure!(parsed.len() <= 256, "授权账号数量超过限制");
            parsed
        }
        _ => Vec::new(),
    };

    Ok(AssetDetail {
        id,
        name,
        address,
        is_active,
        platform,
        category,
        asset_type,
        connectivity,
        org_name,
        nodes,
        labels,
        comment,
        protocols,
        accounts,
    })
}

