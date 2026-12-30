use super::*;
use rshell_core::jumpserver::{
    self as jms, Account, Asset, AuthStep, Client, Saved, Settings, Snapshot,
};

#[derive(Clone)]
pub(super) struct SessionRef {
    pub reconnect_tab: Option<Uuid>,
    pub settings: Settings,
    pub user_id: String,
    pub asset: Asset,
    pub account: String,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum ConfigTab {
    #[default]
    Connection,
    Sync,
    DefaultAccounts,
}

struct AssetInfoModal {
    asset: Asset,
    detail: Option<jms::AssetDetail>,
    error: String,
    job: Option<tokio::sync::oneshot::Receiver<Result<jms::AssetDetail, String>>>,
    abort: Option<tokio::task::AbortHandle>,
}

impl Drop for AssetInfoModal {
    fn drop(&mut self) {
        if let Some(abort) = self.abort.take() {
            abort.abort();
        }
    }
}

pub(super) struct State {
    pub open: bool,
    tab: ConfigTab,
    pub draft: Settings,
    settings: Settings,
    client: Option<Client>,
    snapshot: Option<Snapshot>,
    password: Zeroizing<String>,
    code: Zeroizing<String>,
    mfa: Vec<String>,
    mfa_kind: String,
    mfa_focus: bool,
    mfa_reveal: bool,
    logout_confirmation: bool,
    approval: bool,
    status: String,
    error: String,
    pub generation: Uuid,
    job: Option<tokio::sync::oneshot::Receiver<Reply>>,
    abort: Option<tokio::task::AbortHandle>,
    next_sync: Instant,
    restore: bool,
    pending_reconnect: Option<SessionRef>,
    reconnect_account: Option<String>,
    reconnect_inflight: Option<SessionRef>,
    reconnect_queue: std::collections::VecDeque<SessionRef>,
    auto_auth_blocked: bool,
    choice: Option<(Asset, Vec<Account>, Option<usize>)>,
    asset_info: Option<AssetInfoModal>,
    preference_accounts: Vec<String>,
    preference_progress: Option<
        std::sync::Arc<(
            std::sync::atomic::AtomicUsize,
            std::sync::atomic::AtomicUsize,
        )>,
    >,
    input_username: String,
    input_secret: Zeroizing<String>,
    pub recent: Vec<Asset>,
}

enum Work {
    Login(Zeroizing<String>),
    Restore(Zeroizing<String>),
    SavedPassword,
    Mfa(String, Zeroizing<String>),
    SendMfa(String),
    Continue,
    Sync,
    Accounts(Asset),
    PreferenceAccounts,
    Connect(Asset, Account, String, Zeroizing<String>),
}
enum Payload {
    Auth(AuthStep),
    Sent,
    Snapshot(Snapshot),
    Accounts(Asset, Vec<Account>),
    PreferenceAccounts(Vec<String>),
    Connected(jms::Resolved),
}
struct Reply {
    client: Client,
    restoring: bool,
    result: Result<Payload, String>,
}

impl State {
    pub fn new(saved: Option<&Saved>) -> Self {
        let settings = saved.map(|s| s.settings.clone()).unwrap_or_default();
        let next_sync = Instant::now() + settings.sync_interval();
        let smoke_mfa = std::env::args().any(|a| a == "--smoke-test")
            && std::env::args().any(|a| a == "--smoke-jumpserver-mfa");
        Self {
            open: std::env::args()
                .any(|a| a == "--smoke-jumpserver" || a == "--jumpserver-settings"),
            tab: ConfigTab::Connection,
            draft: settings.clone(),
            restore: saved.is_some_and(|s| s.settings.remember || s.settings.remember_password),
            pending_reconnect: None,
            reconnect_account: None,
            reconnect_inflight: None,
            reconnect_queue: Default::default(),
            auto_auth_blocked: false,
            settings,
            client: None,
            snapshot: saved.and_then(|s| s.snapshot.clone()),
            password: Zeroizing::new(String::new()),
            code: Zeroizing::new(String::new()),
            mfa: if smoke_mfa {
                vec!["otp".into()]
            } else {
                vec![]
            },
            mfa_kind: if smoke_mfa {
                "otp".into()
            } else {
                String::new()
            },
            mfa_focus: smoke_mfa,
            mfa_reveal: false,
            logout_confirmation: false,
            approval: false,
            status: if smoke_mfa {
                "等待二次验证"
            } else {
                "未登录 · 缓存仅供查看"
            }
            .into(),
            error: String::new(),
            generation: Uuid::new_v4(),
            job: None,
            abort: None,
            next_sync,
            choice: None,
            asset_info: None,
            preference_accounts: vec![],
            preference_progress: None,
            input_username: String::new(),
            input_secret: Zeroizing::new(String::new()),
            recent: vec![],
        }
    }
    pub fn modal_open(&self) -> bool {
        self.open
            || self.logout_confirmation
            || self.choice.is_some()
            || self.asset_info.is_some()
            || !self.mfa.is_empty()
    }
    pub fn wipe_secrets(&mut self) {
        self.password.zeroize();
        self.code.zeroize();
        self.input_secret.zeroize();
    }
    fn authenticated(&self) -> bool {
        self.client.as_ref().is_some_and(Client::logged_in)
    }
    fn busy(&self) -> bool {
        self.job.is_some()
    }
    fn cancel(&mut self) {
        if let Some(abort) = self.abort.take() {
            abort.abort();
        }
        self.job = None;
        self.generation = Uuid::new_v4();
        self.choice = None;
        self.pending_reconnect = None;
        self.reconnect_account = None;
        self.reconnect_inflight = None;
        self.reconnect_queue.clear();
        self.preference_accounts.clear();
        self.preference_progress = None;
        self.input_secret.zeroize();
        self.code.zeroize();
        self.mfa.clear();
        self.mfa_focus = false;
        self.mfa_reveal = false;
    }
    fn logout(&mut self) {
        self.cancel();
        self.asset_info = None;
        self.client = None;
        self.mfa.clear();
        self.approval = false;
        self.snapshot = None;
        self.recent.clear();
        self.password.zeroize();
        self.restore = false;
        self.auto_auth_blocked = true;
        self.status = "已退出登录；已有终端可单独断开".into();
    }
    fn open_asset_info(
        &mut self,
        runtime: &tokio::runtime::Handle,
        ctx: &egui::Context,
        asset: Asset,
    ) {
        self.asset_info = Some(AssetInfoModal {
            asset,
            detail: None,
            error: String::new(),
            job: None,
            abort: None,
        });
        self.refresh_asset_info(runtime, ctx);
    }
    fn refresh_asset_info(&mut self, runtime: &tokio::runtime::Handle, ctx: &egui::Context) {
        let Some(client) = self.client.clone().filter(Client::logged_in) else {
            return;
        };
        let Some(modal) = &mut self.asset_info else {
            return;
        };
        if let Some(abort) = modal.abort.take() {
            abort.abort();
        }
        modal.error.clear();
        let asset_id = modal.asset.id;
        let (tx, rx) = tokio::sync::oneshot::channel();
        let ctx = ctx.clone();
        let task = runtime.spawn(async move {
            let result =
                tokio::time::timeout(Duration::from_secs(30), client.asset_detail(asset_id))
                    .await
                    .unwrap_or_else(|_| Err(anyhow::anyhow!("获取资产详情超时，请稍后重试")))
                    .map_err(|e| format!("{e:#}"));
            let _ = tx.send(result);
            ctx.request_repaint();
        });
        modal.abort = Some(task.abort_handle());
        modal.job = Some(rx);
    }
    fn saved(&self) -> Saved {
        Saved {
            settings: self.settings.clone(),
            snapshot: self.snapshot.clone(),
        }
    }
    fn start(&mut self, runtime: &tokio::runtime::Handle, ctx: &egui::Context, work: Work) {
        if self.busy() {
            return;
        }
        let mut client = if matches!(
            work,
            Work::Login(_) | Work::Restore(_) | Work::SavedPassword
        ) {
            match Client::new(self.settings.clone()) {
                Ok(c) => c,
                Err(e) => {
                    self.error = e.to_string();
                    return;
                }
            }
        } else if let Some(client) = self.client.clone() {
            client
        } else {
            self.error = "请先登录 JumpServer".into();
            self.open = true;
            return;
        };
        if matches!(
            work,
            Work::Sync | Work::Accounts(_) | Work::PreferenceAccounts | Work::Connect(..)
        ) && !client.logged_in()
        {
            self.error = "请先登录并完成 MFA".into();
            self.open = true;
            return;
        }
        self.error.clear();
        if matches!(work, Work::Sync) {
            // Account lookups and connections must not postpone asset refresh indefinitely.
            self.next_sync = Instant::now() + self.settings.sync_interval();
        }
        self.status = match work {
            Work::Sync => "正在同步授权资产…",
            Work::Accounts(_) | Work::PreferenceAccounts => "正在查询授权账号…",
            Work::Connect(..) => "正在申请中转连接…",
            _ => "正在认证…",
        }
        .into();
        let progress = if matches!(work, Work::PreferenceAccounts) {
            let p = std::sync::Arc::new((
                std::sync::atomic::AtomicUsize::new(0),
                std::sync::atomic::AtomicUsize::new(0),
            ));
            self.preference_progress = Some(std::sync::Arc::clone(&p));
            Some(p)
        } else {
            self.preference_progress = None;
            None
        };
        let (tx, rx) = tokio::sync::oneshot::channel();
        let ctx = ctx.clone();
        let task = runtime.spawn(async move {
            let restoring = matches!(work, Work::Restore(_));
            let result = tokio::time::timeout(Duration::from_secs(180), async {
                Ok::<Payload, anyhow::Error>(match work {
                    Work::Login(password) => Payload::Auth(client.login(&password).await?),
                    Work::SavedPassword => {
                        let id = client.settings.id;
                        let password = tokio::task::spawn_blocking(move || {
                            jms::credentials::read_password(id)
                        })
                        .await??
                        .ok_or_else(|| anyhow::anyhow!("未保存密码，请输入密码并登录"))?;
                        Payload::Auth(client.login(&password).await?)
                    }
                    Work::Restore(token) => {
                        client.restore(token).await?;
                        Payload::Auth(AuthStep::LoggedIn)
                    }
                    Work::Mfa(kind, code) => Payload::Auth(client.verify_mfa(&kind, &code).await?),
                    Work::SendMfa(kind) => {
                        client.send_mfa(&kind).await?;
                        Payload::Sent
                    }
                    Work::Continue => Payload::Auth(client.continue_login().await?),
                    Work::Sync => Payload::Snapshot(client.sync().await?),
                    Work::PreferenceAccounts => {
                        let ctx_progress = ctx.clone();
                        let accounts = client
                            .default_account_candidates_with_progress(|done, total| {
                                if let Some(p) = &progress {
                                    p.0.store(done, std::sync::atomic::Ordering::Relaxed);
                                    p.1.store(total, std::sync::atomic::Ordering::Relaxed);
                                    ctx_progress.request_repaint();
                                }
                            })
                            .await?;
                        Payload::PreferenceAccounts(accounts)
                    }
                    Work::Accounts(asset) => {
                        let accounts = client.accounts(asset.id).await?;
                        Payload::Accounts(asset, accounts)
                    }
                    Work::Connect(asset, account, username, secret) => Payload::Connected(
                        client.resolve(asset, account, &username, &secret).await?,
                    ),
                })
            })
            .await
            .unwrap_or_else(|_| {
                Err(anyhow::anyhow!(
                    "JumpServer 操作超过 180 秒，已停止；缓存未替换"
                ))
            });
            let _ = tx.send(Reply {
                client,
                restoring,
                result: result.map_err(|e| format!("{e:#}")),
            });
            ctx.request_repaint();
        });
        self.abort = Some(task.abort_handle());
        self.job = Some(rx);
    }
}
impl Drop for State {
    fn drop(&mut self) {
        self.cancel();
    }
}

impl App {
    fn save_jumpserver(&mut self) {
        self.submit(
            Action::SaveJumpServer(self.jumpserver.saved()),
            Pending::Update,
        );
    }

    pub(super) fn restore_jumpserver(
        &mut self,
        ctx: &egui::Context,
        token: Option<Zeroizing<String>>,
    ) {
        if let Some(token) = token {
            self.jumpserver
                .start(self.runtime.handle(), ctx, Work::Restore(token));
        } else {
            self.jumpserver.status = "未保存登录状态，请登录".into();
            self.auto_auth_jumpserver(ctx);
        }
    }

    fn auto_auth_jumpserver(&mut self, ctx: &egui::Context) {
        if self.jumpserver.settings.remember_password
            && !self.jumpserver.auto_auth_blocked
            && !self.jumpserver.busy()
        {
            self.jumpserver.auto_auth_blocked = true;
            self.jumpserver.client = None;
            self.jumpserver
                .start(self.runtime.handle(), ctx, Work::SavedPassword);
        }
    }

    pub(super) fn poll_jumpserver(&mut self, ctx: &egui::Context) {
        if self.jumpserver.client.as_ref().is_some_and(Client::expired) {
            let pending = self
                .jumpserver
                .pending_reconnect
                .take()
                .or_else(|| self.jumpserver.reconnect_inflight.take());
            let queue = std::mem::take(&mut self.jumpserver.reconnect_queue);
            self.jumpserver.cancel();
            self.jumpserver.pending_reconnect = pending;
            self.jumpserver.reconnect_queue = queue;
            self.jumpserver.client = None;
            self.jumpserver.status = "登录保持时间已到，请重新登录并完成 MFA".into();
            self.submit(
                Action::JumpServerToken {
                    id: self.jumpserver.settings.id,
                    token: None,
                },
                Pending::Update,
            );
            self.auto_auth_jumpserver(ctx);
        }
        if self.jumpserver.restore {
            self.jumpserver.restore = false;
            self.submit(
                Action::ReadJumpServerToken(self.jumpserver.settings.id),
                Pending::JumpToken(self.jumpserver.generation),
            );
        }
        let reply = self
            .jumpserver
            .job
            .as_mut()
            .and_then(|r| match r.try_recv() {
                Ok(r) => Some(Ok(r)),
                Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                    Some(Err("后台请求已停止"))
                }
                Err(_) => None,
            });
        if let Some(reply) = reply {
            self.jumpserver.job = None;
            self.jumpserver.abort = None;
            self.jumpserver.preference_progress = None;
            match reply {
                Err(e) => self.jumpserver.error = e.into(),
                Ok(reply) => {
                    self.jumpserver.client = Some(reply.client);
                    match reply.result {
                        Err(error) => {
                            if (self
                                .jumpserver
                                .client
                                .as_ref()
                                .is_some_and(Client::logged_in)
                                && error.contains("HTTP 401"))
                                || (reply.restoring
                                    && (error.contains("过期")
                                        || error.contains("HTTP 401")
                                        || error.contains("不一致")
                                        || error.contains("格式无效")))
                            {
                                self.jumpserver.client = None;
                                self.submit(
                                    Action::JumpServerToken {
                                        id: self.jumpserver.settings.id,
                                        token: None,
                                    },
                                    Pending::Update,
                                );
                            }
                            self.jumpserver.error = error;
                            self.jumpserver.status = "请求失败；保留上次成功列表".into();
                            if self.jumpserver.client.is_none() {
                                if self.jumpserver.pending_reconnect.is_none() {
                                    self.jumpserver.pending_reconnect =
                                        self.jumpserver.reconnect_inflight.take();
                                }
                                self.auto_auth_jumpserver(ctx);
                            }
                            if !self.jumpserver.busy() {
                                if self.jumpserver.mfa.is_empty() && !self.jumpserver.approval {
                                    self.jumpserver.pending_reconnect = None;
                                    self.jumpserver.reconnect_account = None;
                                    self.jumpserver.reconnect_inflight = None;
                                    self.jumpserver.reconnect_queue.clear();
                                }
                                self.jumpserver.open = true;
                            }
                        }
                        Ok(Payload::Auth(AuthStep::Mfa(choices))) => {
                            self.jumpserver.mfa_kind = choices
                                .iter()
                                .find(|s| s.as_str() == "otp")
                                .unwrap_or(&choices[0])
                                .clone();
                            self.jumpserver.mfa = choices;
                            self.jumpserver.code.zeroize();
                            self.jumpserver.mfa_focus = true;
                            self.jumpserver.open = true;
                            self.jumpserver.status = "请输入 MFA 验证码".into();
                        }
                        Ok(Payload::Auth(AuthStep::Approval)) => {
                            self.jumpserver.mfa.clear();
                            self.jumpserver.approval = true;
                            self.jumpserver.open = true;
                            self.jumpserver.status = "等待登录审批，审批后点击检查审批".into();
                        }
                        Ok(Payload::Auth(AuthStep::LoggedIn)) => {
                            self.jumpserver.mfa.clear();
                            self.jumpserver.approval = false;
                            let client = self.jumpserver.client.as_ref().unwrap();
                            if self.jumpserver.snapshot.as_ref().is_some_and(|s| {
                                s.user_id != client.user_id || s.org_id != client.settings.org_id
                            }) {
                                self.jumpserver.snapshot = None;
                            }
                            self.jumpserver.settings.org_id = client.settings.org_id.clone();
                            self.jumpserver.draft.org_id = client.settings.org_id.clone();
                            let token = if self.jumpserver.settings.remember {
                                client.saved_token()
                            } else {
                                None
                            };
                            self.submit(
                                Action::JumpServerToken {
                                    id: self.jumpserver.settings.id,
                                    token,
                                },
                                Pending::Update,
                            );
                            self.save_jumpserver();
                            self.jumpserver.status = "已登录".into();
                            if let Some(reference) = self.jumpserver.pending_reconnect.take() {
                                if !reply.restoring {
                                    self.jumpserver.open = false;
                                }
                                self.reconnect_jumpserver(ctx, reference);
                            } else if !self.jumpserver.settings.org_id.is_empty() {
                                if !reply.restoring {
                                    self.jumpserver.open = false;
                                }
                                self.jumpserver
                                    .start(self.runtime.handle(), ctx, Work::Sync);
                            } else {
                                self.jumpserver.open = true;
                                self.jumpserver.status = "请选择组织后同步".into();
                            }
                        }
                        Ok(Payload::Sent) => self.jumpserver.status = "验证码已发送".into(),
                        Ok(Payload::PreferenceAccounts(accounts)) => {
                            self.jumpserver.preference_accounts = accounts;
                            self.jumpserver.status =
                                "已加载授权账号，请选择优先级并保存配置".into();
                        }
                        Ok(Payload::Snapshot(snapshot)) => {
                            self.jumpserver.auto_auth_blocked = false;
                            self.jumpserver.preference_accounts.clear();
                            self.jumpserver.status =
                                format!("已同步 {} 个资产", snapshot.assets.len());
                            self.jumpserver.snapshot = Some(snapshot);
                            self.save_jumpserver();
                        }
                        Ok(Payload::Accounts(asset, accounts)) => {
                            self.jumpserver.status = "请选择授权账号".into();
                            self.jumpserver.input_username.clear();
                            self.jumpserver.input_secret.zeroize();
                            let preferred =
                                if let Some(wanted) = self.jumpserver.reconnect_account.take() {
                                    let matches: Vec<_> = accounts
                                        .iter()
                                        .enumerate()
                                        .filter(|(_, a)| a.username == wanted)
                                        .map(|(i, _)| i)
                                        .collect();
                                    if matches.len() != 1 {
                                        self.jumpserver.error =
                                            "原会话账号已不可用或存在歧义，已停止自动重连".into();
                                        self.jumpserver.reconnect_queue.clear();
                                        self.jumpserver.reconnect_inflight = None;
                                        self.jumpserver.open = true;
                                        return;
                                    }
                                    Some(matches[0])
                                } else {
                                    jms::preferred_account(
                                        &accounts,
                                        &self.jumpserver.settings.default_accounts,
                                    )
                                };
                            if let Some(index) = preferred
                                && accounts[index].has_secret
                                && accounts[index].has_username
                            {
                                self.jumpserver.start(
                                    self.runtime.handle(),
                                    ctx,
                                    Work::Connect(
                                        asset,
                                        accounts[index].clone(),
                                        String::new(),
                                        Zeroizing::new(String::new()),
                                    ),
                                );
                            } else {
                                self.jumpserver.choice = Some((asset, accounts, preferred));
                            }
                        }
                        Ok(Payload::Connected(resolved)) => {
                            let reconnect_tab = self
                                .jumpserver
                                .reconnect_inflight
                                .take()
                                .and_then(|reference| reference.reconnect_tab);
                            self.jumpserver.auto_auth_blocked = false;
                            let reference = SessionRef {
                                reconnect_tab: None,
                                settings: self.jumpserver.settings.clone(),
                                user_id: self.jumpserver.client.as_ref().unwrap().user_id.clone(),
                                asset: resolved.asset.clone(),
                                account: resolved.account.clone(),
                            };
                            let profile = Profile {
                                id: Uuid::new_v4(),
                                name: resolved.asset.name.clone(),
                                host: reference.settings.ssh_host.clone(),
                                port: reference.settings.ssh_port,
                                username: resolved.username,
                                remember_secret: false,
                                ..Default::default()
                            };
                            let Some(tab) = self.start_connection(
                                ctx,
                                profile,
                                resolved.secret.to_string(),
                                reconnect_tab,
                            ) else {
                                return;
                            };
                            // Keep the one-time username out of the GUI's profile and all export paths.
                            tab.profile.username = resolved.account;
                            tab.jumpserver = Some(reference);
                            self.jumpserver.recent.retain(|a| a.id != resolved.asset.id);
                            self.jumpserver.recent.insert(0, resolved.asset);
                            self.jumpserver.recent.truncate(20);
                            self.jumpserver.status = "已发起 KoKo SSH 中转连接".into();
                        }
                    }
                }
            }
        }
        if let Some(modal) = &mut self.jumpserver.asset_info
            && let Some(job) = &mut modal.job
        {
            match job.try_recv() {
                Ok(Ok(detail)) => {
                    modal.job = None;
                    modal.abort = None;
                    modal.error.clear();
                    modal.detail = Some(detail);
                }
                Ok(Err(error)) => {
                    modal.job = None;
                    modal.abort = None;
                    modal.error = error;
                }
                Err(tokio::sync::oneshot::error::TryRecvError::Empty) => {}
                Err(tokio::sync::oneshot::error::TryRecvError::Closed) => {
                    modal.job = None;
                    modal.abort = None;
                }
            }
        }
        if !self.jumpserver.busy()
            && self.jumpserver.mfa.is_empty()
            && !self.jumpserver.approval
            && self.jumpserver.choice.is_none()
            && self.jumpserver.pending_reconnect.is_none()
            && let Some(reference) = self.jumpserver.reconnect_queue.pop_front()
        {
            self.reconnect_jumpserver(ctx, reference);
        }
        if self.jumpserver.settings.auto_sync
            && self.jumpserver.authenticated()
            && !self.jumpserver.busy()
            && !self.jumpserver.settings.org_id.is_empty()
            && Instant::now() >= self.jumpserver.next_sync
        {
            self.jumpserver
                .start(self.runtime.handle(), ctx, Work::Sync);
        }
        if self.jumpserver.authenticated() {
            ctx.request_repaint_after(Duration::from_secs(1));
        }
    }

    pub(super) fn open_jump_asset(&mut self, ctx: &egui::Context, asset: Asset) {
        if self.jumpserver.choice.is_some() {
            return;
        }
        self.jumpserver
            .start(self.runtime.handle(), ctx, Work::Accounts(asset));
    }

    pub(super) fn queue_jumpserver_reconnect(&mut self, reference: SessionRef) {
        if self.jumpserver.settings.remember_password
            && (!self.jumpserver.auto_auth_blocked
                || self.jumpserver.busy()
                || !self.jumpserver.mfa.is_empty())
            && self.jumpserver.settings.same_identity(&reference.settings)
            && self.jumpserver.reconnect_queue.len() < 20
        {
            self.jumpserver.reconnect_queue.push_back(reference);
        }
    }

    pub(super) fn reconnect_jumpserver(&mut self, ctx: &egui::Context, reference: SessionRef) {
        if !self.jumpserver.settings.same_identity(&reference.settings) {
            self.message = "请登录此会话原来的 JumpServer 实例、用户和组织后再重连".into();
            self.jumpserver.open = true;
            return;
        }
        if !self.jumpserver.authenticated() {
            self.jumpserver.pending_reconnect = Some(reference);
            if !self.jumpserver.busy()
                && self.jumpserver.mfa.is_empty()
                && !self.jumpserver.approval
            {
                self.jumpserver.auto_auth_blocked = false;
                self.auto_auth_jumpserver(ctx);
            }
            if !self.jumpserver.busy() {
                self.jumpserver.open = true;
            }
            return;
        }
        if !self
            .jumpserver
            .client
            .as_ref()
            .is_some_and(|c| c.user_id == reference.user_id)
        {
            self.message = "登录用户与原会话不一致，已取消重连".into();
            return;
        }
        if self.jumpserver.busy() || self.jumpserver.choice.is_some() {
            if self.jumpserver.reconnect_queue.len() < 20 {
                self.jumpserver.reconnect_queue.push_back(reference);
            }
            return;
        }
        self.jumpserver.reconnect_inflight = Some(reference.clone());
        self.jumpserver.reconnect_account = Some(reference.account);
        self.open_jump_asset(ctx, reference.asset);
    }

    pub(super) fn jumpserver_tree(&mut self, ui: &mut egui::Ui) {
        if self.config.jumpserver.is_none() && self.jumpserver.snapshot.is_none() {
            return;
        }
        let mut row_action = None;
        let mut refresh = false;
        egui::CollapsingHeader::new("JumpServer")
            .open(if self.filter.is_empty() {
                None
            } else {
                Some(true)
            })
            .id_salt("jumpserver_root")
            .default_open(true)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.strong(&self.jumpserver.settings.name);
                    if ui.small_button(tr("配置")).clicked() {
                        self.jumpserver.open = true;
                    }
                    if ui
                        .add_enabled(
                            self.jumpserver.authenticated() && !self.jumpserver.busy(),
                            egui::Button::new(tr("刷新")).small(),
                        )
                        .clicked()
                    {
                        refresh = true;
                    }
                });
                ui.small(tr(&self.jumpserver.status));
                if !self.jumpserver.error.is_empty() {
                    ui.colored_label(Color32::LIGHT_RED, tr(&self.jumpserver.error));
                }
                if let Some(snapshot) = &self.jumpserver.snapshot {
                    let filter = self.filter.to_lowercase();
                    let org = self
                        .jumpserver
                        .client
                        .as_ref()
                        .and_then(|c| c.organizations.iter().find(|o| o.id == snapshot.org_id))
                        .map(|o| o.name.as_str())
                        .unwrap_or(&snapshot.org_id);
                    egui::CollapsingHeader::new(org)
                        .open(if filter.is_empty() { None } else { Some(true) })
                        .default_open(true)
                        .show(ui, |ui| {
                            if !filter.is_empty() {
                                for asset in &snapshot.assets {
                                    if format!("{} {}", asset.name, asset.address)
                                        .to_lowercase()
                                        .contains(&filter)
                                    {
                                        asset_row(
                                            ui,
                                            asset,
                                            self.jumpserver.authenticated(),
                                            &mut row_action,
                                            &mut self.session_search,
                                        );
                                    }
                                }
                            } else {
                                render_nodes(
                                    ui,
                                    snapshot,
                                    None,
                                    self.jumpserver.authenticated(),
                                    &mut row_action,
                                    &mut self.session_search,
                                    0,
                                );
                                let nodes: std::collections::HashSet<_> =
                                    snapshot.nodes.iter().map(|n| n.id).collect();
                                let ungrouped: Vec<_> = snapshot
                                    .assets
                                    .iter()
                                    .filter(|a| !a.nodes.iter().any(|n| nodes.contains(n)))
                                    .collect();
                                if !ungrouped.is_empty() {
                                    egui::CollapsingHeader::new(tr("未分组资产")).show(ui, |ui| {
                                        for asset in ungrouped {
                                            asset_row(
                                                ui,
                                                asset,
                                                self.jumpserver.authenticated(),
                                                &mut row_action,
                                                &mut self.session_search,
                                            );
                                        }
                                    });
                                }
                            }
                        });
                }
            });
        if refresh {
            self.jumpserver
                .start(self.runtime.handle(), ui.ctx(), Work::Sync);
        }
        match row_action {
            Some(AssetRowAction::Inspect(asset)) => {
                self.jumpserver
                    .open_asset_info(self.runtime.handle(), ui.ctx(), asset);
            }
            Some(AssetRowAction::Connect(asset)) => {
                self.open_jump_asset(ui.ctx(), asset);
            }
            None => {}
        }
    }

    pub(super) fn jumpserver_dialog(&mut self, ctx: &egui::Context) {
        let mut action = 0;
        let config_snapshot = self.config.clone();
        let dark = !config_snapshot.light_theme;
        let surface = crate::ui_appearance::modern_surface(&config_snapshot, dark);
        if self.jumpserver.open {
            let mut open = true;
            let window = egui::Window::new(tr("JumpServer 堡垒机配置"))
                .id(egui::Id::unique("jumpserver_settings"))
                .open(&mut open)
                .frame(settings_view::modern_window_frame(ctx, &config_snapshot))
                .default_width(640.0)
                .min_width(500.0)
                .max_width((ctx.content_rect().width() - 40.0).clamp(500.0, 760.0))
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .collapsible(false)
                .resizable(true)
                .show(ctx, |ui| {
                    settings_view::dialog_style(ui, config_snapshot.ui_font_size);
                    let state = &mut self.jumpserver;
                    let busy = state.busy();
                    ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                    ui.spacing_mut().interact_size.y = 28.0;
                    ui.spacing_mut().button_padding = egui::vec2(10.0, 4.0);

                    // Top status summary card
                    let instance_title = if state.draft.name.trim().is_empty() {
                        "JumpServer".to_string()
                    } else {
                        state.draft.name.trim().to_string()
                    };
                    let org_name = state
                        .client
                        .as_ref()
                        .and_then(|c| c.organizations.iter().find(|o| o.id == state.draft.org_id))
                        .map(|o| o.name.clone());
                    let sync_summary = state.snapshot.as_ref().map(|snapshot| {
                        let elapsed = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_secs()
                            .saturating_sub(snapshot.timestamp);
                        if crate::i18n::is_en() {
                            format!("Synced {elapsed}s ago · {} assets", snapshot.assets.len())
                        } else {
                            format!("上次同步 {elapsed} 秒前 · {} 个资产", snapshot.assets.len())
                        }
                    });

                    settings_view::settings_card(ui, &config_snapshot, |ui| {
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.horizontal_wrapped(|ui| {
                                    ui.strong(instance_title);
                                    if let Some(client) = &state.client
                                        && client.logged_in()
                                    {
                                        let minutes = client.remaining_seconds().div_ceil(60);
                                        let ok_color = if ui.visuals().dark_mode {
                                            Color32::from_rgb(74, 222, 128)
                                        } else {
                                            Color32::from_rgb(22, 163, 74)
                                        };
                                        ui.colored_label(
                                            ok_color,
                                            if crate::i18n::is_en() {
                                                format!(
                                                    "Signed in · {} · {} min left",
                                                    client.username, minutes
                                                )
                                            } else {
                                                format!(
                                                    "已登录 · {} · 剩余 {} 分钟",
                                                    client.username, minutes
                                                )
                                            },
                                        );
                                    } else {
                                        ui.weak(tr(&state.status));
                                    }
                                });
                                let mut sub_parts = Vec::new();
                                if let Some(org) = &org_name {
                                    sub_parts.push(format!("{}{org}", tr("组织：")));
                                }
                                if let Some(summary) = &sync_summary {
                                    sub_parts.push(summary.clone());
                                } else {
                                    sub_parts.push(tr("尚未同步授权资产").into());
                                }
                                ui.weak(sub_parts.join(" · "));
                            });
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if busy {
                                        if ui.button(tr("取消请求")).clicked() {
                                            state.cancel();
                                            state.status = tr("请求已取消").into();
                                        }
                                        ui.spinner();
                                    } else if ui
                                        .add_enabled(
                                            state.authenticated(),
                                            egui::Button::new(tr("立即同步")),
                                        )
                                        .clicked()
                                    {
                                        action = 3;
                                    }
                                },
                            );
                        });
                    });

                    if state.approval {
                        settings_view::settings_card(ui, &config_snapshot, |ui| {
                            ui.horizontal(|ui| {
                                ui.colored_label(
                                    ui.visuals().warn_fg_color,
                                    tr("等待登录审批，审批完成后请点击检查审批。"),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui
                                            .add_enabled(!busy, egui::Button::new(tr("检查审批")))
                                            .clicked()
                                        {
                                            action = 8;
                                        }
                                    },
                                );
                            });
                        });
                    }
                    if !state.error.is_empty() {
                        egui::Frame::NONE
                            .fill(ui.visuals().error_fg_color.gamma_multiply(0.12))
                            .stroke(egui::Stroke::new(
                                1.0,
                                ui.visuals().error_fg_color.gamma_multiply(0.35),
                            ))
                            .inner_margin(egui::Margin::symmetric(12, 8))
                            .corner_radius(surface.corners.control)
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.colored_label(ui.visuals().error_fg_color, tr(&state.error));
                            });
                    }

                    // Segmented tabs
                    if let Some(next_tab) = settings_view::segmented_pills(
                        ui,
                        &config_snapshot,
                        "jumpserver_config_tabs",
                        state.tab,
                        &[
                            (ConfigTab::Connection, tr("连接与认证")),
                            (ConfigTab::Sync, tr("组织与同步")),
                            (ConfigTab::DefaultAccounts, tr("默认账号")),
                        ],
                    ) {
                        state.tab = next_tab;
                    }

                    egui::ScrollArea::vertical()
                        .id_salt("jumpserver_form")
                        .max_height((ctx.content_rect().height() - 280.0).max(220.0))
                        .show(ui, |ui| {
                            ui.add_enabled_ui(!busy, |ui| match state.tab {
                                ConfigTab::Connection => {
                                    let col_gap = 12.0;
                                    let field_h = 28.0;

                                    // Card 1: Service endpoints
                                    settings_view::settings_card(ui, &config_snapshot, |ui| {
                                        let inner_w = ui.available_width().max(320.0);
                                            let name_width =
                                                ((inner_w - col_gap) * 0.34).clamp(130.0, 180.0);
                                            let url_width =
                                                (inner_w - name_width - col_gap).max(160.0);
                                            let port_label = tr("KoKo SSH 端口");
                                            let port_label_w = ui.fonts_mut(|fonts| {
                                                fonts
                                                    .layout_no_wrap(
                                                        port_label.to_owned(),
                                                        egui::TextStyle::Body.resolve(ui.style()),
                                                        ui.visuals().weak_text_color(),
                                                    )
                                                    .size()
                                                    .x
                                            });
                                            let port_width = (port_label_w + 18.0)
                                                .clamp(124.0, (inner_w * 0.36).max(124.0));
                                            let host_width =
                                                (inner_w - port_width - col_gap).max(160.0);

                                            ui.horizontal(|ui| {
                                                ui.strong(tr("服务地址"));
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(egui::Align::Center),
                                                    |ui| {
                                                        ui.checkbox(
                                                            &mut state.draft.allow_http,
                                                            tr("允许 HTTP"),
                                                        )
                                                        .on_hover_text(tr(
                                                            "允许 HTTP（密码、验证码和令牌将明文传输）",
                                                        ));
                                                    },
                                                );
                                            });
                                            ui.horizontal_top(|ui| {
                                                ui.spacing_mut().item_spacing.x = col_gap;
                                                ui.allocate_ui_with_layout(
                                                    egui::vec2(name_width, 0.0),
                                                    egui::Layout::top_down(egui::Align::LEFT),
                                                    |ui| {
                                                        ui.set_width(name_width);
                                                        ui.add(
                                                            egui::Label::new(
                                                                RichText::new(tr("实例名称"))
                                                                    .weak(),
                                                            )
                                                            .wrap_mode(egui::TextWrapMode::Extend),
                                                        );
                                                        ui.add_sized(
                                                            [name_width, field_h],
                                                            egui::TextEdit::singleline(
                                                                &mut state.draft.name,
                                                            ),
                                                        );
                                                    },
                                                );
                                                ui.allocate_ui_with_layout(
                                                    egui::vec2(url_width, 0.0),
                                                    egui::Layout::top_down(egui::Align::LEFT),
                                                    |ui| {
                                                        ui.set_width(url_width);
                                                        ui.add(
                                                            egui::Label::new(
                                                                RichText::new(tr("Web / API 地址"))
                                                                    .weak(),
                                                            )
                                                            .wrap_mode(egui::TextWrapMode::Extend),
                                                        );
                                                        ui.add_sized(
                                                            [url_width, field_h],
                                                            egui::TextEdit::singleline(
                                                                &mut state.draft.url,
                                                            ),
                                                        );
                                                    },
                                                );
                                            });
                                            ui.horizontal_top(|ui| {
                                                ui.spacing_mut().item_spacing.x = col_gap;
                                                ui.allocate_ui_with_layout(
                                                    egui::vec2(host_width, 0.0),
                                                    egui::Layout::top_down(egui::Align::LEFT),
                                                    |ui| {
                                                        ui.set_width(host_width);
                                                        ui.add(
                                                            egui::Label::new(
                                                                RichText::new(tr("KoKo SSH 主机"))
                                                                    .weak(),
                                                            )
                                                            .wrap_mode(egui::TextWrapMode::Extend),
                                                        );
                                                        ui.add_sized(
                                                            [host_width, field_h],
                                                            egui::TextEdit::singleline(
                                                                &mut state.draft.ssh_host,
                                                            ),
                                                        );
                                                    },
                                                );
                                                ui.allocate_ui_with_layout(
                                                    egui::vec2(port_width, 0.0),
                                                    egui::Layout::top_down(egui::Align::LEFT),
                                                    |ui| {
                                                        ui.set_width(port_width);
                                                        ui.add(
                                                            egui::Label::new(
                                                                RichText::new(port_label).weak(),
                                                            )
                                                            .wrap_mode(egui::TextWrapMode::Extend),
                                                        );
                                                        ui.add_sized(
                                                            [port_width, field_h],
                                                            egui::DragValue::new(
                                                                &mut state.draft.ssh_port,
                                                            )
                                                            .range(1..=65535),
                                                        ).on_hover_cursor(egui::CursorIcon::Text);
                                                    },
                                                );
                                            });
                                            if state.draft.allow_http {
                                                ui.colored_label(
                                                    ui.visuals().warn_fg_color,
                                                    tr("注意：允许 HTTP 时，密码、验证码和令牌将明文传输。"),
                                                );
                                            }
                                        });

                                    // Card 2: Account & session retention
                                    settings_view::settings_card(ui, &config_snapshot, |ui| {
                                        let inner_w = ui.available_width().max(320.0);
                                            let half = ((inner_w - col_gap) / 2.0).max(140.0);
                                            ui.horizontal(|ui| {
                                                ui.strong(tr("账号与会话保持"));
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(egui::Align::Center),
                                                    |ui| {
                                                        ui.weak(tr("凭据仅存系统凭据存储"));
                                                    },
                                                );
                                            });
                                            ui.horizontal_top(|ui| {
                                                ui.spacing_mut().item_spacing.x = col_gap;
                                                ui.allocate_ui_with_layout(
                                                    egui::vec2(half, 0.0),
                                                    egui::Layout::top_down(egui::Align::LEFT),
                                                    |ui| {
                                                        ui.set_width(half);
                                                        ui.add(
                                                            egui::Label::new(
                                                                RichText::new(tr("用户名")).weak(),
                                                            )
                                                            .wrap_mode(egui::TextWrapMode::Extend),
                                                        );
                                                        ui.add_sized(
                                                            [half, field_h],
                                                            egui::TextEdit::singleline(
                                                                &mut state.draft.username,
                                                            ),
                                                        );
                                                    },
                                                );
                                                ui.allocate_ui_with_layout(
                                                    egui::vec2(half, 0.0),
                                                    egui::Layout::top_down(egui::Align::LEFT),
                                                    |ui| {
                                                        ui.set_width(half);
                                                        ui.add(
                                                            egui::Label::new(
                                                                RichText::new(tr("密码")).weak(),
                                                            )
                                                            .wrap_mode(egui::TextWrapMode::Extend),
                                                        );
                                                        let hint = if state.draft.remember_password
                                                        {
                                                            tr("已保存密码，留空沿用")
                                                        } else {
                                                            tr("输入登录密码")
                                                        };
                                                        ui.add_sized(
                                                            [half, field_h],
                                                            egui::TextEdit::singleline(
                                                                &mut *state.password,
                                                            )
                                                            .password(true)
                                                            .hint_text(hint),
                                                        );
                                                        settings_view::password_length(ui, &state.password);
                                                    },
                                                );
                                            });
                                            ui.horizontal(|ui| {
                                                ui.checkbox(
                                                    &mut state.draft.remember,
                                                    tr("记住登录状态"),
                                                )
                                                .on_hover_text(tr(
                                                    "使用后量子加密（ML-KEM-1024）并绑定当前用户与系统盘硬件标识后保存到系统凭据存储，不保存密码",
                                                ));
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(egui::Align::Center),
                                                    |ui| {
                                                        ui.add(
                                                            egui::DragValue::new(
                                                                &mut state.draft.keep_minutes,
                                                            )
                                                            .range(1..=43200)
                                                            .suffix(tr(" 分钟")),
                                                        )
                                                        .on_hover_text(tr(
                                                            "有效期以本地与服务端较短值为准。延长保持时间需重新登录。",
                                                        ));
                                                        ui.weak(tr("登录保持时间"));
                                                    },
                                                );
                                            });
                                            ui.checkbox(
                                                &mut state.draft.remember_password,
                                                tr("记住密码，到期自动登录 / 异常断线重连"),
                                            )
                                            .on_hover_text(tr(
                                                "密码经后量子加密（ML-KEM-1024）并绑定当前用户与系统盘硬件标识后保存到系统凭据存储。需要二次验证时会打开验证码弹窗。取消勾选并保存配置会删除密码。",
                                            ));
                                        });
                                }
                                ConfigTab::Sync => {
                                    // Card 1: Organization
                                    settings_view::settings_card(ui, &config_snapshot, |ui| {
                                        ui.horizontal(|ui| {
                                            ui.strong(tr("当前组织"));
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    ui.weak(tr("切换组织后立即重新同步资产"));
                                                },
                                            );
                                        });
                                        if let Some(client) = &state.client
                                            && client.logged_in()
                                        {
                                            let before = state.draft.org_id.clone();
                                            egui::ComboBox::from_id_salt("jumpserver_org")
                                                .width(ui.available_width().min(360.0))
                                                .selected_text(
                                                    client
                                                        .organizations
                                                        .iter()
                                                        .find(|o| o.id == state.draft.org_id)
                                                        .map(|o| o.name.as_str())
                                                        .unwrap_or(tr("请选择组织")),
                                                )
                                                .show_ui(ui, |ui| {
                                                    for org in &client.organizations {
                                                        ui.selectable_value(
                                                            &mut state.draft.org_id,
                                                            org.id.clone(),
                                                            &org.name,
                                                        );
                                                    }
                                                });
                                            if before != state.draft.org_id {
                                                action = 5;
                                            }
                                        } else {
                                            ui.weak(tr("请先登录后选择要同步的组织。"));
                                        }
                                    });

                                    // Card 2: Asset sync policy
                                    settings_view::settings_card(ui, &config_snapshot, |ui| {
                                        ui.horizontal(|ui| {
                                            ui.strong(tr("资产同步策略"));
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    ui.weak(tr("同步失败时保留上次成功列表"));
                                                },
                                            );
                                        });
                                        ui.horizontal(|ui| {
                                            ui.checkbox(
                                                &mut state.draft.auto_sync,
                                                tr("自动刷新授权资产"),
                                            );
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    ui.add_enabled(
                                                        state.draft.auto_sync,
                                                        egui::DragValue::new(
                                                            &mut state.draft.sync_interval_minutes,
                                                        )
                                                        .range(1..=43200)
                                                        .suffix(tr(" 分钟")),
                                                    );
                                                    ui.weak(tr("刷新间隔"));
                                                },
                                            );
                                        });
                                        if let Some(summary) = &sync_summary {
                                            ui.weak(summary);
                                        } else {
                                            ui.weak(tr("尚未同步授权资产"));
                                        }
                                    });
                                }
                                ConfigTab::DefaultAccounts => {
                                    if !state.settings.same_identity(&state.draft) {
                                        state.preference_accounts.clear();
                                    }
                                    settings_view::settings_card(ui, &config_snapshot, |ui| {
                                        ui.horizontal(|ui| {
                                            ui.vertical(|ui| {
                                                ui.strong(tr("默认连接账号（可选）"));
                                                let subtitle = if let Some(progress) =
                                                    &state.preference_progress
                                                {
                                                    let done = progress.0.load(
                                                        std::sync::atomic::Ordering::Relaxed,
                                                    );
                                                    let total = progress.1.load(
                                                        std::sync::atomic::Ordering::Relaxed,
                                                    );
                                                    if total == 0 {
                                                        tr("正在获取授权资产列表…").to_owned()
                                                    } else if crate::i18n::is_en() {
                                                        format!(
                                                            "Scanning authorized assets ({done} / {total})..."
                                                        )
                                                    } else {
                                                        format!(
                                                            "正在并发扫描授权资产（{done} / {total}）…"
                                                        )
                                                    }
                                                } else if crate::i18n::is_en() {
                                                    format!(
                                                        "{} candidates loaded; you can also type an account name directly.",
                                                        state.preference_accounts.len()
                                                    )
                                                } else {
                                                    format!(
                                                        "已加载 {} 个候选；也可直接输入账号名，连接时按目标资产最新授权匹配。",
                                                        state.preference_accounts.len()
                                                    )
                                                };
                                                ui.weak(subtitle);
                                            });
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    if ui
                                                        .add_enabled(
                                                            !busy
                                                                && state.authenticated()
                                                                && state
                                                                    .settings
                                                                    .same_identity(&state.draft),
                                                            egui::Button::new(tr(
                                                                "加载 / 刷新授权账号",
                                                            )),
                                                        )
                                                        .clicked()
                                                    {
                                                        action = 10;
                                                    }
                                                },
                                            );
                                        });
                                        ui.add_space(4.0);
                                        egui::Grid::new("jumpserver_default_accounts")
                                            .num_columns(2)
                                            .spacing([16.0, 8.0])
                                            .show(ui, |ui| {
                                                for (i, account) in state
                                                    .draft
                                                    .default_accounts
                                                    .iter_mut()
                                                    .enumerate()
                                                {
                                                    ui.label(tr(
                                                        [
                                                            "一级默认账号",
                                                            "二级默认账号",
                                                            "三级默认账号",
                                                        ][i],
                                                    ));
                                                    ui.horizontal(|ui| {
                                                        ui.add(
                                                            egui::TextEdit::singleline(account)
                                                                .desired_width(180.0)
                                                                .hint_text(tr("不指定")),
                                                        );
                                                        egui::ComboBox::from_id_salt((
                                                            "jumpserver_preference",
                                                            i,
                                                        ))
                                                        .width(120.0)
                                                        .selected_text(tr("选择候选"))
                                                        .show_ui(ui, |ui| {
                                                            ui.selectable_value(
                                                                account,
                                                                String::new(),
                                                                tr("不指定"),
                                                            );
                                                            for candidate in
                                                                &state.preference_accounts
                                                            {
                                                                ui.selectable_value(
                                                                    account,
                                                                    candidate.clone(),
                                                                    candidate,
                                                                );
                                                            }
                                                        });
                                                    });
                                                    ui.end_row();
                                                }
                                            });
                                        ui.add_space(2.0);
                                        ui.weak(tr(
                                            "按一级 → 二级 → 三级匹配授权账号；无匹配或有歧义时手动选择。修改后请点击保存配置。",
                                        ));
                                    });
                                }
                            });
                        });

                    ui.separator();
                    ui.horizontal(|ui| {
                        let logout_btn = egui::Button::new(
                            RichText::new(tr("退出并清除登录…")).color(ui.visuals().error_fg_color),
                        );
                        if ui.add(logout_btn).clicked() {
                            state.logout_confirmation = true;
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let logged_in = state.authenticated();
                            let can_login = !busy && !logged_in;
                            let login_btn = if can_login {
                                settings_view::primary_button(
                                    &config_snapshot,
                                    ui.visuals().dark_mode,
                                    tr("登录并同步"),
                                )
                            } else {
                                egui::Button::new(tr("登录并同步"))
                            };
                            let mut login_resp = ui.add_enabled(can_login, login_btn);
                            if logged_in {
                                login_resp = login_resp.on_disabled_hover_text(tr(
                                    "当前已登录，如需重新登录请先退出登录",
                                ));
                            }
                            if login_resp.clicked() {
                                action = 2;
                            }
                            if ui
                                .add_enabled(!busy, egui::Button::new(tr("保存配置")))
                                .clicked()
                            {
                                action = 1;
                            }
                            if ui.button(tr("关闭")).clicked() {
                                state.open = false;
                            }
                        });
                    });
                });
            let state = &mut self.jumpserver;
            if !state.busy()
                && state.draft == state.settings
                && state.password.is_empty()
                && state.code.is_empty()
                && state.mfa.is_empty()
                && !state.logout_confirmation
                && state.choice.is_none()
                && !state.approval
                && super::settings_view::outside_press(&window)
            {
                open = false;
            }
            state.open &= open;
        }
        if !self.jumpserver.mfa.is_empty() {
            self.jumpserver.logout_confirmation = false;
        }
        if self.jumpserver.logout_confirmation {
            let response = egui::Modal::new(egui::Id::unique("jumpserver_logout"))
                .frame(settings_view::modern_window_frame(ctx, &config_snapshot))
                .show(ctx, |ui| {
                    settings_view::dialog_style(ui, config_snapshot.ui_font_size);
                    ui.set_width(400.0);
                    ui.heading(tr("退出 JumpServer 登录？"));
                    ui.label(tr(
                        "此操作会清除本机保存的登录状态和密码。已连接的终端可继续使用。",
                    ));
                    ui.separator();
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let danger = egui::Button::new(
                            RichText::new(tr("退出并清除"))
                                .strong()
                                .color(ui.visuals().error_fg_color),
                        );
                        if ui.add(danger).clicked() {
                            action = 4;
                        }
                        ui.button(tr("取消")).clicked()
                    })
                    .inner
                });
            if response.inner || response.should_close() || action == 4 {
                self.jumpserver.logout_confirmation = false;
            }
        }
        if !self.jumpserver.mfa.is_empty() {
            let response = egui::Modal::new(egui::Id::unique("jumpserver_mfa"))
                .frame(settings_view::modern_window_frame(ctx, &config_snapshot))
                .show(ctx, |ui| {
                    settings_view::dialog_style(ui, config_snapshot.ui_font_size);
                    ui.spacing_mut().item_spacing = egui::vec2(8.0, 10.0);
                    let state = &mut self.jumpserver;
                    ui.set_width(420.0);

                    // Header with identity context
                    ui.heading(tr("JumpServer 二次验证"));
                    ui.horizontal_wrapped(|ui| {
                        let instance_name = if state.settings.name.trim().is_empty() {
                            "JumpServer"
                        } else {
                            state.settings.name.trim()
                        };
                        egui::Frame::NONE
                            .fill(surface.pill_bg)
                            .stroke(surface.subtle_stroke)
                            .inner_margin(egui::Margin::symmetric(8, 2))
                            .corner_radius(surface.corners.badge)
                            .show(ui, |ui| {
                                ui.small(instance_name);
                            });
                        if !state.settings.username.is_empty() {
                            ui.weak(format!("{} {}", tr("账号"), state.settings.username));
                        }
                    });
                    ui.separator();

                    let busy = state.busy();
                    let mut enter = false;
                    ui.add_enabled_ui(!busy, |ui| {
                        let previous = state.mfa_kind.clone();
                        if state.mfa.len() > 1 {
                            ui.horizontal(|ui| {
                                ui.weak(tr("认证方式"));
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.weak(tr("支持切换多种 MFA"));
                                    },
                                );
                            });
                            let current_idx = state
                                .mfa
                                .iter()
                                .position(|k| k == &state.mfa_kind)
                                .unwrap_or(0);
                            let options: Vec<(usize, &str)> = state
                                .mfa
                                .iter()
                                .enumerate()
                                .map(|(idx, kind)| (idx, mfa_label(kind)))
                                .collect();
                            if let Some(next_idx) = settings_view::segmented_pills(
                                ui,
                                &config_snapshot,
                                "jumpserver_mfa_kinds",
                                current_idx,
                                &options,
                            ) && let Some(next_kind) = state.mfa.get(next_idx)
                            {
                                state.mfa_kind = next_kind.clone();
                            }
                        } else {
                            settings_view::settings_card(ui, &config_snapshot, |ui| {
                                ui.horizontal(|ui| {
                                    ui.strong(mfa_label(&state.mfa_kind));
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            ui.weak(mfa_hint(&state.mfa_kind));
                                        },
                                    );
                                });
                            });
                        }
                        if previous != state.mfa_kind {
                            state.code.zeroize();
                            state.mfa_focus = true;
                            state.mfa_reveal = false;
                        }

                        ui.horizontal(|ui| {
                            ui.weak(tr("验证码"));
                            if state.mfa.len() > 1 {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.weak(mfa_hint(&state.mfa_kind));
                                    },
                                );
                            }
                        });
                        ui.horizontal(|ui| {
                            let send_code = matches!(state.mfa_kind.as_str(), "sms" | "email");
                            let reserved = if send_code { 164.0 } else { 64.0 };
                            let width = (ui.available_width() - reserved).max(140.0);
                            let input = ui.add_sized(
                                [width, 32.0],
                                egui::TextEdit::singleline(&mut *state.code)
                                    .id(egui::Id::unique("jumpserver_mfa_code"))
                                    .password(!state.mfa_reveal)
                                    .font(egui::TextStyle::Monospace)
                                    .hint_text(tr("输入二次验证码")),
                            );
                            if state.mfa_focus {
                                input.request_focus();
                                state.mfa_focus = false;
                            }
                            enter =
                                input.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                            let reveal_label = if state.mfa_reveal {
                                tr("隐藏")
                            } else {
                                tr("显示")
                            };
                            if ui
                                .add_sized([52.0, 32.0], egui::Button::new(reveal_label))
                                .clicked()
                            {
                                state.mfa_reveal = !state.mfa_reveal;
                            }
                            if send_code
                                && ui
                                    .add_sized([92.0, 32.0], egui::Button::new(tr("发送验证码")))
                                    .clicked()
                            {
                                action = 7;
                            }
                        });
                        settings_view::password_length(ui, &state.code);
                    });

                    if busy || state.status == "验证码已发送" {
                        settings_view::settings_card(ui, &config_snapshot, |ui| {
                            ui.horizontal_wrapped(|ui| {
                                if busy {
                                    ui.spinner();
                                }
                                ui.weak(tr(&state.status));
                            });
                        });
                    }
                    if !state.error.is_empty() {
                        egui::Frame::NONE
                            .fill(ui.visuals().error_fg_color.gamma_multiply(0.12))
                            .stroke(egui::Stroke::new(
                                1.0,
                                ui.visuals().error_fg_color.gamma_multiply(0.35),
                            ))
                            .inner_margin(egui::Margin::symmetric(10, 7))
                            .corner_radius(surface.corners.control)
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.colored_label(ui.visuals().error_fg_color, tr(&state.error));
                            });
                    }

                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.weak(tr("Enter 提交 · Esc 取消"));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let can_submit = !busy && !state.code.trim().is_empty();
                            let primary = settings_view::primary_button(
                                &config_snapshot,
                                ui.visuals().dark_mode,
                                tr("验证并继续"),
                            );
                            if ui.add_enabled(can_submit, primary).clicked()
                                || (enter && can_submit)
                            {
                                action = 6;
                            }
                            if ui.button(tr("取消验证")).clicked() {
                                action = 9;
                            }
                        });
                    });
                });
            if response.is_top_modal
                && !response.any_popup_open
                && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
            {
                action = 9;
            }
        }
        match action {
            2 if self.jumpserver.authenticated() => {}
            1 | 2 => match self.jumpserver.draft.validate() {
                Err(e) => self.jumpserver.error = e.to_string(),
                Ok(_)
                    if action == 2
                        && self.jumpserver.password.is_empty()
                        && !self.jumpserver.draft.remember_password =>
                {
                    self.jumpserver.error = "请输入登录密码".into();
                }
                Ok(_) => {
                    let password = std::mem::replace(
                        &mut self.jumpserver.password,
                        Zeroizing::new(String::new()),
                    );
                    let old_id = self.jumpserver.settings.id;
                    if !self
                        .jumpserver
                        .settings
                        .same_identity(&self.jumpserver.draft)
                    {
                        self.jumpserver.logout();
                        self.jumpserver.draft.id = Uuid::new_v4();
                        self.submit(
                            Action::JumpServerToken {
                                id: old_id,
                                token: None,
                            },
                            Pending::Update,
                        );
                    }
                    if old_id != self.jumpserver.draft.id {
                        self.submit(
                            Action::JumpServerPassword {
                                id: old_id,
                                password: None,
                            },
                            Pending::Update,
                        );
                    }
                    self.jumpserver.settings = self.jumpserver.draft.clone();
                    if !self.jumpserver.settings.remember_password || !password.is_empty() {
                        let saved_password = self
                            .jumpserver
                            .settings
                            .remember_password
                            .then(|| password.clone());
                        self.submit(
                            Action::JumpServerPassword {
                                id: self.jumpserver.settings.id,
                                password: saved_password,
                            },
                            Pending::Update,
                        );
                    }
                    self.jumpserver.next_sync =
                        Instant::now() + self.jumpserver.settings.sync_interval();
                    if let Some(c) = &mut self.jumpserver.client {
                        c.settings = self.jumpserver.settings.clone();
                        c.shorten_session();
                    }
                    self.save_jumpserver();
                    let token = if action == 1 && self.jumpserver.settings.remember {
                        self.jumpserver
                            .client
                            .as_ref()
                            .and_then(Client::saved_token)
                    } else {
                        None
                    };
                    self.submit(
                        Action::JumpServerToken {
                            id: self.jumpserver.settings.id,
                            token,
                        },
                        Pending::Update,
                    );
                    if action == 2 {
                        let pending = self.jumpserver.pending_reconnect.take();
                        self.jumpserver.cancel();
                        self.jumpserver.pending_reconnect = pending;
                        self.jumpserver.auto_auth_blocked = true;
                        self.jumpserver.client = None;
                        self.jumpserver.mfa.clear();
                        self.jumpserver.approval = false;
                        self.jumpserver.start(
                            self.runtime.handle(),
                            ctx,
                            if password.is_empty() && self.jumpserver.settings.remember_password {
                                Work::SavedPassword
                            } else {
                                Work::Login(password)
                            },
                        );
                    } else {
                        self.jumpserver.status = "配置保存已提交".into();
                    }
                }
            },
            3 => {
                if self.jumpserver.draft != self.jumpserver.settings {
                    self.jumpserver.error = "配置有未保存修改，请先保存配置".into();
                } else {
                    self.jumpserver
                        .start(self.runtime.handle(), ctx, Work::Sync);
                }
            }
            4 => {
                self.jumpserver.logout();
                self.jumpserver.settings.remember_password = false;
                self.jumpserver.draft.remember_password = false;
                self.submit(
                    Action::JumpServerPassword {
                        id: self.jumpserver.settings.id,
                        password: None,
                    },
                    Pending::Update,
                );
                if self.config.jumpserver.is_some() {
                    self.save_jumpserver();
                }
                self.submit(
                    Action::JumpServerToken {
                        id: self.jumpserver.settings.id,
                        token: None,
                    },
                    Pending::Update,
                );
            }
            5 => {
                self.jumpserver.cancel();
                self.jumpserver.snapshot = None;
                self.jumpserver.recent.clear();
                self.jumpserver.settings.org_id = self.jumpserver.draft.org_id.clone();
                if let Some(c) = &mut self.jumpserver.client {
                    c.settings.org_id = self.jumpserver.settings.org_id.clone();
                }
                self.save_jumpserver();
                self.jumpserver
                    .start(self.runtime.handle(), ctx, Work::Sync);
            }
            6 => {
                let code =
                    std::mem::replace(&mut self.jumpserver.code, Zeroizing::new(String::new()));
                self.jumpserver.start(
                    self.runtime.handle(),
                    ctx,
                    Work::Mfa(self.jumpserver.mfa_kind.clone(), code),
                );
            }
            7 => self.jumpserver.start(
                self.runtime.handle(),
                ctx,
                Work::SendMfa(self.jumpserver.mfa_kind.clone()),
            ),
            8 => self
                .jumpserver
                .start(self.runtime.handle(), ctx, Work::Continue),
            9 => {
                self.jumpserver.cancel();
                self.jumpserver.client = None;
                self.jumpserver.approval = false;
                self.jumpserver.auto_auth_blocked = true;
                self.jumpserver.status = "已取消 MFA 验证，请重新登录".into();
            }
            10 => {
                self.jumpserver.preference_accounts.clear();
                self.jumpserver
                    .start(self.runtime.handle(), ctx, Work::PreferenceAccounts);
            }
            _ => {}
        }
        let mut connect = false;
        let mut cancel = false;
        if let Some((asset, accounts, selected)) = &mut self.jumpserver.choice {
            egui::Window::new(tr("选择 JumpServer 授权账号"))
                .frame(settings_view::modern_window_frame(ctx, &config_snapshot))
                .collapsible(false)
                .default_width(420.0)
                .vscroll(true)
                .max_height((ctx.content_rect().height() - 80.0).max(240.0))
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .show(ctx, |ui| {
                    settings_view::dialog_style(ui, config_snapshot.ui_font_size);
                    ui.strong(format!("{} · {}", asset.name, asset.address));
                    settings_view::settings_card(ui, &config_snapshot, |ui| {
                        for (i, account) in accounts.iter().enumerate() {
                            if ui
                                .radio_value(
                                    selected,
                                    Some(i),
                                    format!("{} ({})", account.name, account.username),
                                )
                                .changed()
                            {
                                self.jumpserver.input_secret.zeroize();
                                self.jumpserver.input_username.clear();
                            }
                        }
                        if let Some(index) = *selected {
                            let account = &accounts[index];
                            if !account.has_username {
                                ui.add_space(4.0);
                                ui.label(tr("本次连接用户名"));
                                ui.text_edit_singleline(&mut self.jumpserver.input_username);
                            }
                            if !account.has_secret {
                                ui.add_space(4.0);
                                ui.label(tr("本次连接密码（不保存）"));
                                ui.add(
                                    egui::TextEdit::singleline(&mut *self.jumpserver.input_secret)
                                        .password(true),
                                );
                                settings_view::password_length(ui, &self.jumpserver.input_secret);
                            }
                        }
                    });
                    ui.separator();
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let primary = settings_view::primary_button(
                            &config_snapshot,
                            ui.visuals().dark_mode,
                            tr("通过 JumpServer 连接"),
                        );
                        connect = ui.add_enabled(selected.is_some(), primary).clicked();
                        cancel = ui.button(tr("取消")).clicked();
                    });
                });
        }
        if connect && let Some((asset, accounts, Some(selected))) = self.jumpserver.choice.take() {
            let secret = std::mem::replace(
                &mut self.jumpserver.input_secret,
                Zeroizing::new(String::new()),
            );
            self.jumpserver.start(
                self.runtime.handle(),
                ctx,
                Work::Connect(
                    asset,
                    accounts[selected].clone(),
                    self.jumpserver.input_username.clone(),
                    secret,
                ),
            );
        }
        if cancel {
            self.jumpserver.reconnect_inflight = None;
            self.jumpserver.choice = None;
            self.jumpserver.input_secret.zeroize();
        }
        if self.jumpserver.asset_info.is_some() {
            let mut open = true;
            let mut refresh_info = false;
            let mut connect_asset: Option<Asset> = None;
            let authenticated = self.jumpserver.authenticated();
            let busy = self.jumpserver.busy();
            let cached_org = self.jumpserver.snapshot.as_ref().map(|snapshot| {
                self.jumpserver
                    .client
                    .as_ref()
                    .and_then(|c| c.organizations.iter().find(|o| o.id == snapshot.org_id))
                    .map(|o| o.name.clone())
                    .unwrap_or_else(|| snapshot.org_id.clone())
            });
            let instance_label = {
                let name = self.jumpserver.settings.name.trim();
                let name = if name.is_empty() { "JumpServer" } else { name };
                if self.jumpserver.settings.ssh_host.trim().is_empty() {
                    name.to_owned()
                } else {
                    format!(
                        "{name} ({}:{})",
                        self.jumpserver.settings.ssh_host.trim(),
                        self.jumpserver.settings.ssh_port
                    )
                }
            };
            let cached_nodes = self
                .jumpserver
                .asset_info
                .as_ref()
                .map(|modal| {
                    self.jumpserver
                        .snapshot
                        .as_ref()
                        .map(|snapshot| resolve_asset_nodes(&modal.asset, snapshot))
                        .unwrap_or_default()
                })
                .unwrap_or_default();

            let mut escape_pressed = false;
            let mut close_clicked = false;
            if let Some(modal) = &self.jumpserver.asset_info {
                let detail = modal.detail.as_ref();
                let loading = modal.job.is_some();
                let display_name = detail
                    .map(|d| d.name.as_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(modal.asset.name.as_str());
                let display_address = detail
                    .map(|d| d.address.as_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(modal.asset.address.as_str());
                let is_active = detail.map_or(modal.asset.is_active, |d| d.is_active);
                let org_display = detail
                    .and_then(|d| d.org_name.as_deref())
                    .or(cached_org.as_deref())
                    .unwrap_or("-");
                let node_list: Vec<String> = detail
                    .filter(|d| !d.nodes.is_empty())
                    .map(|d| d.nodes.clone())
                    .unwrap_or(cached_nodes);
                let nodes_display = if node_list.is_empty() {
                    tr("未分组").to_owned()
                } else {
                    node_list.join(" / ")
                };
                let asset_id_str = modal.asset.id.to_string();

                egui::Window::new(tr("JumpServer 资产信息"))
                    .id(egui::Id::unique("jumpserver_asset_info"))
                    .open(&mut open)
                    .frame(settings_view::modern_window_frame(ctx, &config_snapshot))
                    .collapsible(false)
                    .resizable(true)
                    .default_width(500.0)
                    .min_width(380.0)
                    .max_width((ctx.content_rect().width() - 40.0).clamp(380.0, 680.0))
                    .max_height((ctx.content_rect().height() - 80.0).max(260.0))
                    .vscroll(true)
                    .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                    .show(ctx, |ui| {
                        settings_view::dialog_style(ui, config_snapshot.ui_font_size);
                        ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                        escape_pressed = ui.input(|i| i.key_pressed(egui::Key::Escape));

                        // Basic information card
                        settings_view::settings_card(ui, &config_snapshot, |ui| {
                            ui.strong(tr("基本信息"));
                            ui.add_space(2.0);
                            egui::Grid::new("jumpserver_asset_info_basic")
                                .num_columns(2)
                                .spacing([12.0, 6.0])
                                .show(ui, |ui| {
                                    asset_info_row(ui, tr("资产名称"), display_name, false, true);
                                    asset_info_row(ui, tr("主机地址"), display_address, true, true);

                                    ui.weak(tr("状态"));
                                    let status_color = if is_active {
                                        if ui.visuals().dark_mode {
                                            Color32::from_rgb(74, 222, 128)
                                        } else {
                                            Color32::from_rgb(22, 163, 74)
                                        }
                                    } else {
                                        ui.visuals().weak_text_color()
                                    };
                                    ui.colored_label(
                                        status_color,
                                        if is_active {
                                            tr("已启用")
                                        } else {
                                            tr("已停用")
                                        },
                                    );
                                    ui.end_row();

                                    asset_info_row(ui, tr("所属组织"), org_display, false, false);
                                    asset_info_row(
                                        ui,
                                        tr("所属节点"),
                                        &nodes_display,
                                        false,
                                        false,
                                    );

                                    if let Some(d) = detail {
                                        if let Some(platform) = &d.platform {
                                            asset_info_row(ui, tr("平台"), platform, false, false);
                                        }
                                        let kind = match (&d.category, &d.asset_type) {
                                            (Some(c), Some(t)) if c != t => {
                                                Some(format!("{c} / {t}"))
                                            }
                                            (Some(c), _) => Some(c.clone()),
                                            (None, Some(t)) => Some(t.clone()),
                                            (None, None) => None,
                                        };
                                        if let Some(kind) = kind {
                                            asset_info_row(ui, tr("资产类型"), &kind, false, false);
                                        }
                                        if let Some(conn) = &d.connectivity {
                                            asset_info_row(ui, tr("连通性"), conn, false, false);
                                        }
                                    }

                                    asset_info_row(ui, tr("资产 ID"), &asset_id_str, true, true);
                                    asset_info_row(
                                        ui,
                                        tr("堡垒机实例"),
                                        &instance_label,
                                        false,
                                        false,
                                    );
                                });
                        });

                        // Labels & comment card (if any)
                        if let Some(d) = detail
                            && (!d.labels.is_empty() || !d.comment.is_empty())
                        {
                            ui.add_space(4.0);
                            settings_view::settings_card(ui, &config_snapshot, |ui| {
                                if !d.labels.is_empty() {
                                    ui.strong(tr("标签"));
                                    ui.horizontal_wrapped(|ui| {
                                        for label in &d.labels {
                                            ui.label(egui::RichText::new(label).small());
                                        }
                                    });
                                }
                                if !d.comment.is_empty() {
                                    if !d.labels.is_empty() {
                                        ui.add_space(4.0);
                                    }
                                    ui.strong(tr("备注"));
                                    ui.add(egui::Label::new(&d.comment).wrap());
                                }
                            });
                        }

                        // Protocols & authorized accounts card
                        ui.add_space(4.0);
                        settings_view::settings_card(ui, &config_snapshot, |ui| {
                            ui.strong(tr("授权协议与账号"));
                            if loading {
                                ui.weak(tr("正在从 JumpServer 获取实时详情…"));
                            } else if !authenticated {
                                ui.weak(tr("未登录，仅显示本地缓存信息"));
                            } else if !modal.error.is_empty() {
                                ui.colored_label(Color32::LIGHT_RED, &modal.error);
                            } else if let Some(d) = detail {
                                ui.horizontal_wrapped(|ui| {
                                    ui.weak(tr("授权协议："));
                                    if d.protocols.is_empty() {
                                        ui.weak(tr("无"));
                                    } else {
                                        let formatted: Vec<String> = d
                                            .protocols
                                            .iter()
                                            .map(|p| match p.port {
                                                Some(port) => format!("{}:{port}", p.name),
                                                None => p.name.clone(),
                                            })
                                            .collect();
                                        ui.label(
                                            egui::RichText::new(formatted.join(" · ")).monospace(),
                                        );
                                    }
                                });
                                ui.add_space(2.0);
                                ui.weak(tr("授权账号："));
                                if d.accounts.is_empty() {
                                    ui.weak(tr("无"));
                                } else {
                                    for account in &d.accounts {
                                        let mut parts = Vec::new();
                                        let title = if account.username.is_empty()
                                            || account.username == account.name
                                        {
                                            account.name.clone()
                                        } else {
                                            format!("{} ({})", account.name, account.username)
                                        };
                                        parts.push(title);
                                        if !account.has_secret {
                                            parts.push(tr("手动输入密码").to_owned());
                                        }
                                        let actions = account.action_labels();
                                        if !actions.is_empty() {
                                            parts.push(actions.join(", "));
                                        }
                                        ui.horizontal_wrapped(|ui| {
                                            ui.label(parts.join(" · "));
                                        });
                                    }
                                }
                            } else {
                                ui.weak(tr("点击刷新以加载实时详情"));
                            }
                        });

                        ui.separator();
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(
                                    authenticated && !loading,
                                    egui::Button::new(tr("刷新")),
                                )
                                .clicked()
                            {
                                refresh_info = true;
                            }
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let primary = settings_view::primary_button(
                                        &config_snapshot,
                                        ui.visuals().dark_mode,
                                        tr("通过 JumpServer 连接"),
                                    );
                                    if ui
                                        .add_enabled(authenticated && is_active && !busy, primary)
                                        .clicked()
                                    {
                                        connect_asset = Some(modal.asset.clone());
                                    }
                                    if ui.button(tr("关闭")).clicked() {
                                        close_clicked = true;
                                    }
                                },
                            );
                        });
                    });
            }
            if refresh_info {
                self.jumpserver
                    .refresh_asset_info(self.runtime.handle(), ctx);
            }
            if let Some(asset) = connect_asset {
                self.jumpserver.asset_info = None;
                self.open_jump_asset(ctx, asset);
            } else if !open || close_clicked || escape_pressed {
                self.jumpserver.asset_info = None;
            }
        }
        if !self.jumpserver.open {
            self.jumpserver.password.zeroize();
            if self.jumpserver.mfa.is_empty() {
                self.jumpserver.code.zeroize();
                self.jumpserver.mfa_reveal = false;
            }
        }
    }
}

fn resolve_asset_nodes(asset: &Asset, snapshot: &Snapshot) -> Vec<String> {
    asset
        .nodes
        .iter()
        .filter_map(|node_id| {
            snapshot.nodes.iter().find(|n| n.id == *node_id).map(|n| {
                if !n.full_value.trim().is_empty() {
                    n.full_value.trim().to_owned()
                } else {
                    n.name.trim().to_owned()
                }
            })
        })
        .filter(|s| !s.is_empty())
        .collect()
}

fn asset_info_row(ui: &mut egui::Ui, label: &str, value: &str, monospace: bool, copyable: bool) {
    ui.weak(label);
    let shown = if value.is_empty() { "-" } else { value };
    ui.horizontal(|ui| {
        let mut rich = egui::RichText::new(shown);
        if monospace {
            rich = rich.monospace();
        }
        ui.add(egui::Label::new(rich).wrap());
        if copyable
            && !value.is_empty()
            && crate::composer_icons::icon_button(ui, crate::composer_icons::Icon::Copy, 0.85)
                .on_hover_text(tr("复制"))
                .clicked()
        {
            ui.ctx().copy_text(value.to_owned());
        }
    });
    ui.end_row();
}

enum AssetRowAction {
    Connect(Asset),
    Inspect(Asset),
}

fn mfa_label(kind: &str) -> &str {
    tr(match kind {
        "otp" => "身份验证器",
        "sms" => "短信验证码",
        "email" => "邮件验证码",
        _ => kind,
    })
}

fn mfa_hint(kind: &str) -> &str {
    tr(match kind {
        "otp" => "查看验证器动态口令",
        "sms" => "向绑定手机号发送一次性验证码",
        "email" => "向绑定邮箱发送一次性验证码",
        _ => "输入二次验证码",
    })
}

fn asset_row(
    ui: &mut egui::Ui,
    asset: &Asset,
    authenticated: bool,
    action: &mut Option<AssetRowAction>,
    search: &mut session_tree::Search,
) {
    let can_connect = authenticated && asset.is_active;
    let target = session_tree::SearchTarget::Asset(asset.clone());
    let mut text = egui::RichText::new(&asset.name);
    if !can_connect {
        text = text.color(ui.visuals().weak_text_color());
    }
    let response = ui
        .add(
            egui::Button::new(text)
                .frame(false)
                .selected(can_connect && search.is_selected(&target)),
        )
        .on_hover_text(format!(
            "{}\n{}{}\n{}",
            asset.address,
            tr("资产 ID："),
            asset.id,
            tr("通过 JumpServer 连接；连接时检查 SSH 授权")
        ));
    if can_connect {
        search.row(target, &response);
        if response.double_clicked() {
            *action = Some(AssetRowAction::Connect(asset.clone()));
        }
    }
    response.context_menu(|ui| {
        if ui
            .add_enabled(can_connect, egui::Button::new(tr("通过 JumpServer 连接")))
            .clicked()
        {
            *action = Some(AssetRowAction::Connect(asset.clone()));
            ui.close();
        }
        if ui.button(tr("资产信息")).clicked() {
            *action = Some(AssetRowAction::Inspect(asset.clone()));
            ui.close();
        }
        if !asset.address.is_empty() && ui.button(tr("复制地址")).clicked() {
            ui.ctx().copy_text(asset.address.clone());
            ui.close();
        }
    });
}

fn render_nodes(
    ui: &mut egui::Ui,
    snapshot: &Snapshot,
    parent: Option<&str>,
    authenticated: bool,
    action: &mut Option<AssetRowAction>,
    search: &mut session_tree::Search,
    depth: usize,
) {
    if depth >= 64 {
        return;
    }
    for node in &snapshot.nodes {
        let parent_key = node.key.rsplit_once(':').map(|(p, _)| p);
        let visible_parent = parent_key.filter(|p| snapshot.nodes.iter().any(|n| n.key == *p));
        if visible_parent != parent {
            continue;
        }
        egui::CollapsingHeader::new(&node.name)
            .id_salt(("jump_node", node.id))
            .show(ui, |ui| {
                render_nodes(
                    ui,
                    snapshot,
                    Some(&node.key),
                    authenticated,
                    action,
                    search,
                    depth + 1,
                );
                for asset in snapshot
                    .assets
                    .iter()
                    .filter(|a| a.nodes.contains(&node.id))
                {
                    asset_row(ui, asset, authenticated, action, search);
                }
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> (tempfile::TempDir, egui::Context, App) {
        let root =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/jumpserver-app-tests");
        std::fs::create_dir_all(&root).unwrap();
        let temp = tempfile::tempdir_in(root).unwrap();
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let app = App::new(
            &cc,
            Config::default(),
            temp.path().join("config.json"),
            runtime,
            true,
            false,
        )
        .unwrap();
        (temp, ctx, app)
    }

    fn frame(app: &mut App, ctx: &egui::Context) -> egui::FullOutput {
        frame_events(app, ctx, vec![])
    }

    fn frame_events(
        app: &mut App,
        ctx: &egui::Context,
        events: Vec<egui::Event>,
    ) -> egui::FullOutput {
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1100.0, 900.0),
                )),
                events,
                focused: true,
                ..Default::default()
            },
            |ui| {
                app.jumpserver_dialog(ctx);
                egui::CentralPanel::default().show(ui, |_| {});
            },
        );
        output.textures_delta.clear();
        output
    }

    fn test_settings() -> Settings {
        Settings {
            url: "http://127.0.0.1:9".into(),
            ssh_host: "127.0.0.1".into(),
            username: "synthetic-user".into(),
            allow_http: true,
            ..Default::default()
        }
    }

    fn reference(settings: &Settings) -> SessionRef {
        SessionRef { reconnect_tab: None, settings: settings.clone(), user_id: "synthetic-id".into(),
            asset: serde_json::from_value(serde_json::json!({"id":Uuid::new_v4(), "name":"test", "address":"127.0.0.1", "protocols":[]})).unwrap(),
            account: "original-account".into() }
    }

    #[test]
    fn reconnect_without_password_waits_and_logout_cancels_it() {
        let (_temp, ctx, mut app) = app();
        app.jumpserver.settings = test_settings();
        let reference = reference(&app.jumpserver.settings);
        app.reconnect_jumpserver(&ctx, reference);
        assert!(app.jumpserver.pending_reconnect.is_some());
        assert!(!app.jumpserver.busy());
        app.jumpserver.logout();
        assert!(app.jumpserver.pending_reconnect.is_none());
        assert!(app.jumpserver.auto_auth_blocked);
        app.auto_auth_jumpserver(&ctx);
        assert!(!app.jumpserver.busy());
    }

    #[test]
    fn reconnect_never_falls_back_to_another_single_account() {
        let (_temp, ctx, mut app) = app();
        app.jumpserver.settings = test_settings();
        app.jumpserver.reconnect_account = Some("original-account".into());
        let (tx, rx) = tokio::sync::oneshot::channel();
        app.jumpserver.job = Some(rx);
        let account: Account = serde_json::from_value(serde_json::json!({
            "alias":"other", "name":"other", "username":"other", "has_secret":true,
            "has_username":true, "actions":["connect"]
        }))
        .unwrap();
        assert!(
            tx.send(Reply {
                client: Client::new(app.jumpserver.settings.clone()).unwrap(),
                restoring: false,
                result: Ok(Payload::Accounts(
                    reference(&app.jumpserver.settings).asset,
                    vec![account]
                ))
            })
            .is_ok()
        );
        app.poll_jumpserver(&ctx);
        assert!(app.jumpserver.error.contains("原会话账号"));
        assert!(!app.jumpserver.busy());
        assert!(app.tabs.iter().all(|t| t.jumpserver.is_none()));
    }

    #[test]
    #[ignore = "explicit Windows Credential Manager and loopback authentication validation"]
    fn saved_password_auto_auth_mfa_and_failure_stop() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut stream = loop {
                match listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(Instant::now() < deadline);
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(e) => panic!("loopback accept: {e}"),
                }
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut request = Vec::new();
            loop {
                let mut buf = [0; 1024];
                let n = stream.read(&mut buf).unwrap();
                assert!(n > 0 && request.len() < 16384);
                request.extend_from_slice(&buf[..n]);
                if let Some(end) = request.windows(4).position(|s| s == b"\r\n\r\n") {
                    let headers = std::str::from_utf8(&request[..end]).unwrap();
                    let length: usize = headers
                        .lines()
                        .find_map(|line| {
                            let (key, value) = line.split_once(':')?;
                            key.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<usize>().unwrap())
                        })
                        .unwrap();
                    if request.len() >= end + 4 + length {
                        let body: serde_json::Value =
                            serde_json::from_slice(&request[end + 4..end + 4 + length]).unwrap();
                        assert!(body["password"] == "synthetic-password");
                        break;
                    }
                }
            }
            let body = r#"{"error":"mfa_required","data":{"choices":["otp"]}}"#;
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body).unwrap();
        });
        let (_temp, ctx, mut app) = app();
        let settings = Settings {
            url: format!("http://{address}"),
            remember_password: true,
            ..test_settings()
        };
        struct Cleanup(Uuid);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = jms::credentials::delete_password(self.0);
            }
        }
        let _cleanup = Cleanup(settings.id);
        jms::credentials::write_password(settings.id, "synthetic-password").unwrap();
        app.jumpserver.settings = settings.clone();
        app.jumpserver.draft = settings.clone();
        app.reconnect_jumpserver(&ctx, reference(&settings));
        let deadline = Instant::now() + Duration::from_secs(10);
        while app.jumpserver.busy() {
            assert!(Instant::now() < deadline);
            app.poll_jumpserver(&ctx);
            std::thread::sleep(Duration::from_millis(10));
        }
        server.join().unwrap();
        assert_eq!(app.jumpserver.mfa, vec!["otp"]);
        assert!(app.jumpserver.pending_reconnect.is_some());
        assert!(app.jumpserver.password.is_empty());
        // Wrong MFA preserves the requested reconnect so another code can finish it.
        let (tx, rx) = tokio::sync::oneshot::channel();
        app.jumpserver.job = Some(rx);
        assert!(
            tx.send(Reply {
                client: app.jumpserver.client.clone().unwrap(),
                restoring: false,
                result: Err("HTTP 401 验证码错误".into())
            })
            .is_ok()
        );
        app.poll_jumpserver(&ctx);
        assert!(app.jumpserver.pending_reconnect.is_some());
        app.jumpserver.cancel();
        app.jumpserver.client = None;
        app.auto_auth_jumpserver(&ctx);
        assert!(!app.jumpserver.busy());
        assert!(app.jumpserver.pending_reconnect.is_none());
    }

    fn collect_text(output: &egui::FullOutput) -> String {
        output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                egui::Shape::Text(t) => Some(t.galley.job.text.as_str()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn click_text(app: &mut App, ctx: &egui::Context, text: &str) {
        frame(app, ctx);
        let output = frame(app, ctx);
        let pos = output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.job.text == text => {
                    Some(t.pos + t.galley.size() / 2.0)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing clickable text: {text}"));
        for pressed in [true, false] {
            frame_events(
                app,
                ctx,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    },
                ],
            );
        }
    }

    #[test]
    fn options_action_opens_configuration_with_retention_and_three_priorities() {
        let (_temp, ctx, mut app) = app();
        app.chrome_action(15, &ctx);
        assert!(app.jumpserver.modal_open());
        for _ in 0..4 {
            frame(&mut app, &ctx);
        }
        let text = collect_text(&frame(&mut app, &ctx));
        for label in [
            "JumpServer 堡垒机配置",
            "连接与认证",
            "组织与同步",
            "默认账号",
            "服务地址",
            "账号与会话保持",
            "登录保持时间",
            "记住密码，到期自动登录 / 异常断线重连",
            "登录并同步",
            "退出并清除登录…",
        ] {
            assert!(
                text.contains(label),
                "missing visible configuration field: {label}"
            );
        }
        // Switch to Sync tab
        click_text(&mut app, &ctx, "组织与同步");
        let sync_text = collect_text(&frame(&mut app, &ctx));
        for label in ["当前组织", "资产同步策略", "自动刷新授权资产"] {
            assert!(sync_text.contains(label), "missing sync tab field: {label}");
        }
        // Switch to Default Accounts tab
        click_text(&mut app, &ctx, "默认账号");
        let accounts_text = collect_text(&frame(&mut app, &ctx));
        assert!(
            accounts_text.contains("默认连接账号（可选）"),
            "missing default accounts tab header"
        );
    }

    #[test]
    fn default_account_panel_shows_three_global_selectors_without_asset_picker() {
        let (_temp, ctx, mut app) = app();
        app.jumpserver.open = true;
        app.jumpserver.draft.default_accounts = ["deploy".into(), "ops".into(), "legacy".into()];
        for _ in 0..4 {
            frame(&mut app, &ctx);
        }
        click_text(&mut app, &ctx, "默认账号");
        ctx.style_mut_of(egui::Theme::Dark, |s| s.animation_time = 0.0);
        ctx.style_mut_of(egui::Theme::Light, |s| s.animation_time = 0.0);
        frame(&mut app, &ctx);
        let text = collect_text(&frame(&mut app, &ctx));
        for label in [
            "加载 / 刷新授权账号",
            "一级默认账号",
            "二级默认账号",
            "三级默认账号",
            "legacy",
        ] {
            assert!(text.contains(label), "missing {label}: {text}");
        }
        assert!(!text.contains("选择账号来源资产"));
        app.jumpserver.preference_accounts = vec!["deploy".into()];
        app.jumpserver.cancel();
        assert!(app.jumpserver.preference_accounts.is_empty());
        assert_eq!(app.jumpserver.draft.default_accounts[2], "legacy");
    }

    #[test]
    fn mfa_challenge_opens_focused_modal_and_cancel_clears_code() {
        let (_temp, ctx, mut app) = app();
        let settings = Settings {
            url: "https://example.invalid".into(),
            ssh_host: "example.invalid".into(),
            username: "alice".into(),
            ..Default::default()
        };
        let (tx, rx) = tokio::sync::oneshot::channel();
        app.jumpserver.job = Some(rx);
        assert!(
            tx.send(Reply {
                client: Client::new(settings).unwrap(),
                restoring: false,
                result: Ok(Payload::Auth(AuthStep::Mfa(vec![
                    "otp".into(),
                    "sms".into()
                ]))),
            })
            .is_ok()
        );
        app.poll_jumpserver(&ctx);
        app.jumpserver.open = false;
        assert!(app.jumpserver.modal_open());
        frame(&mut app, &ctx);
        let output = frame(&mut app, &ctx);
        let text = collect_text(&output);
        assert!(text.contains("JumpServer 二次验证"));
        assert!(text.contains("身份验证器") && text.contains("短信验证码"));
        assert!(ctx.memory(|m| m.has_focus(egui::Id::unique("jumpserver_mfa_code"))));
        app.jumpserver.code.push_str("123456");
        click_text(&mut app, &ctx, "显示");
        assert!(app.jumpserver.mfa_reveal);
        // Switching MFA method clears code and resets reveal state.
        click_text(&mut app, &ctx, "短信验证码");
        assert_eq!(app.jumpserver.mfa_kind, "sms");
        assert!(app.jumpserver.code.is_empty());
        assert!(!app.jumpserver.mfa_reveal);
        assert!(collect_text(&frame(&mut app, &ctx)).contains("发送验证码"));
        app.jumpserver.code.push_str("654321");
        frame(&mut app, &ctx);
        assert_eq!(app.jumpserver.code.as_str(), "654321");
        frame_events(
            &mut app,
            &ctx,
            vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert!(app.jumpserver.code.is_empty());
        assert!(!app.jumpserver.mfa_reveal);
        assert!(!app.jumpserver.modal_open());
        assert!(app.jumpserver.auto_auth_blocked);
    }

    #[test]
    fn unrelated_reply_does_not_postpone_asset_refresh() {
        let (_temp, ctx, mut app) = app();
        let settings = Settings {
            url: "https://example.invalid".into(),
            ssh_host: "example.invalid".into(),
            username: "alice".into(),
            ..Default::default()
        };
        let deadline = Instant::now() - Duration::from_secs(1);
        app.jumpserver.next_sync = deadline;
        let (tx, rx) = tokio::sync::oneshot::channel();
        app.jumpserver.job = Some(rx);
        assert!(
            tx.send(Reply {
                client: Client::new(settings).unwrap(),
                restoring: false,
                result: Ok(Payload::Sent),
            })
            .is_ok()
        );
        app.poll_jumpserver(&ctx);
        assert_eq!(app.jumpserver.next_sync, deadline);
        assert!(!app.jumpserver.busy());
    }

    #[test]
    fn logout_invalidates_late_results_and_clears_identity_cache() {
        let mut state = State::new(None);
        let generation = state.generation;
        let (tx, rx) = tokio::sync::oneshot::channel();
        state.job = Some(rx);
        state.snapshot = Some(Snapshot::default());
        state.password = Zeroizing::new("synthetic-password".into());
        state.code = Zeroizing::new("123456".into());
        state.logout();
        assert_ne!(state.generation, generation);
        assert!(tx.is_closed());
        assert!(state.snapshot.is_none() && state.client.is_none() && state.job.is_none());
        assert!(state.password.is_empty() && state.code.is_empty());
    }

    #[test]
    fn jumpserver_reconnect_without_original_login_never_opens_direct_editor() {
        let (_temp, ctx, mut app) = app();
        let reference = SessionRef {
            reconnect_tab: None,
            settings: Settings::default(),
            user_id: Uuid::new_v4().to_string(),
            account: "deploy".into(),
            asset: Asset {
                id: Uuid::new_v4(),
                name: "test-asset".into(),
                address: "192.0.2.10".into(),
                nodes: vec![],
                is_active: true,
            },
        };
        let mut tab = App::make_tab(Profile {
            host: "koko.invalid".into(),
            username: "deploy".into(),
            ..Default::default()
        });
        tab.jumpserver = Some(reference);
        app.tabs = vec![tab];
        app.active = 0;
        app.chrome_action(2, &ctx);
        assert!(app.editor.is_none() && app.jumpserver.open && app.tabs.len() == 1);
        app.tab_action(0, TabAction::Duplicate, &ctx);
        app.tab_action(0, TabAction::Channel, &ctx);
        assert!(app.editor.is_none() && app.tabs.len() == 1);
        assert!(app.tabs[0].endpoint_label().contains("192.0.2.10"));
    }

    #[test]
    fn connection_form_keeps_koko_port_label_single_line_and_aligned() {
        let (_temp, ctx, mut app) = app();
        app.jumpserver.open = true;
        app.jumpserver.draft.name = "JumpServer".into();
        app.jumpserver.draft.url = "http://yw-jumpserver.wanshifu.com".into();
        app.jumpserver.draft.ssh_host = "yw-jumpserver.wanshifu.com".into();
        app.jumpserver.draft.ssh_port = 2222;
        app.jumpserver.draft.allow_http = true;
        for _ in 0..4 {
            frame(&mut app, &ctx);
        }
        let output = frame(&mut app, &ctx);
        let find = |needle: &str| {
            output
                .shapes
                .iter()
                .find_map(|s| crate::composer_icons::find_text(&s.shape, needle))
                .unwrap_or_else(|| panic!("missing text shape: {needle}"))
        };
        let name_label = find("实例名称");
        let url_label = find("Web / API 地址");
        assert!(
            (name_label.pos.y - url_label.pos.y).abs() <= 1.5,
            "name label y={} and url label y={} misaligned",
            name_label.pos.y,
            url_label.pos.y
        );
        let host_label = find("KoKo SSH 主机");
        let port_label = find("KoKo SSH 端口");
        assert_eq!(
            port_label.galley.rows.len(),
            1,
            "KoKo SSH 端口 label wrapped into {} lines",
            port_label.galley.rows.len()
        );
        assert!(
            (host_label.pos.y - port_label.pos.y).abs() <= 1.5,
            "host label y={} and port label y={} misaligned",
            host_label.pos.y,
            port_label.pos.y
        );
        let user_label = find("用户名");
        let pass_label = find("密码");
        assert!(
            (user_label.pos.y - pass_label.pos.y).abs() <= 1.5,
            "user label y={} and pass label y={} misaligned",
            user_label.pos.y,
            pass_label.pos.y
        );
        let host_value = find("yw-jumpserver.wanshifu.com");
        let port_value = find("2222");
        assert!(
            (host_value.pos.y - port_value.pos.y).abs() <= 4.0,
            "host input y={} and port input y={} misaligned",
            host_value.pos.y,
            port_value.pos.y
        );
        assert!(
            port_label.pos.x > host_label.pos.x + 120.0,
            "port column should sit to the right of host column"
        );
    }

    #[test]
    fn login_and_sync_button_is_disabled_while_authenticated_until_logout() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let body = r#"{"id":"u1","username":"alice","workbench_orgs":[{"id":"00000000-0000-0000-0000-000000000002","name":"DEFAULT"}]}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });

        let (_temp, ctx, mut app) = app();
        let url = format!("http://{addr}");
        let settings = Settings {
            name: "JumpServer".into(),
            url: url.clone(),
            ssh_host: "127.0.0.1".into(),
            ssh_port: 2222,
            allow_http: true,
            username: "alice".into(),
            ..Default::default()
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let saved_token = serde_json::json!({
            "token": "test-bearer-token",
            "expires_at": now + 3600,
            "authenticated_at": now,
            "url": url,
            "username": "alice",
            "ssh_host": "127.0.0.1",
            "ssh_port": 2222
        })
        .to_string();

        let mut client = Client::new(settings.clone()).unwrap();
        app.runtime
            .block_on(client.restore(Zeroizing::new(saved_token)))
            .unwrap();
        let _ = server.join();
        assert!(client.logged_in());

        app.jumpserver.settings = settings.clone();
        app.jumpserver.draft = settings;
        app.jumpserver.client = Some(client);
        app.jumpserver.open = true;

        for _ in 0..4 {
            frame(&mut app, &ctx);
        }
        assert!(app.jumpserver.authenticated());

        // Clicking "登录并同步" while authenticated must be ignored and keep session intact.
        click_text(&mut app, &ctx, "登录并同步");
        frame(&mut app, &ctx);
        assert!(app.jumpserver.authenticated());
        assert!(app.jumpserver.client.is_some());
        assert!(!app.jumpserver.busy());
        assert!(app.jumpserver.error.is_empty());

        // After signing out, "登录并同步" becomes enabled again.
        click_text(&mut app, &ctx, "退出并清除登录…");
        frame(&mut app, &ctx);
        click_text(&mut app, &ctx, "退出并清除");
        frame(&mut app, &ctx);
        assert!(!app.jumpserver.authenticated());

        click_text(&mut app, &ctx, "登录并同步");
        frame(&mut app, &ctx);
        assert_eq!(app.jumpserver.error, "请输入登录密码");
    }

    #[test]
    fn login_success_closes_config_dialog_when_org_is_selected() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let body = r#"{"id":"u1","username":"alice","workbench_orgs":[{"id":"00000000-0000-0000-0000-000000000002","name":"DEFAULT"}]}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });

        let (_temp, ctx, mut app) = app();
        let url = format!("http://{addr}");
        let settings = Settings {
            url: url.clone(),
            ssh_host: "127.0.0.1".into(),
            ssh_port: 2222,
            allow_http: true,
            username: "alice".into(),
            org_id: "00000000-0000-0000-0000-000000000002".into(),
            ..Default::default()
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let saved_token = serde_json::json!({
            "token": "test-bearer-token",
            "expires_at": now + 3600,
            "authenticated_at": now,
            "url": url,
            "username": "alice",
            "ssh_host": "127.0.0.1",
            "ssh_port": 2222
        })
        .to_string();
        let mut authed_client = Client::new(settings.clone()).unwrap();
        app.runtime
            .block_on(authed_client.restore(Zeroizing::new(saved_token)))
            .unwrap();
        let _ = server.join();
        assert!(authed_client.logged_in());

        app.jumpserver.settings = settings.clone();
        app.jumpserver.draft = settings;
        app.jumpserver.open = true;

        // Interactive login with an org selected should close the config dialog.
        let (tx, rx) = tokio::sync::oneshot::channel();
        app.jumpserver.job = Some(rx);
        assert!(
            tx.send(Reply {
                client: authed_client.clone(),
                restoring: false,
                result: Ok(Payload::Auth(AuthStep::LoggedIn)),
            })
            .is_ok()
        );
        app.poll_jumpserver(&ctx);
        assert!(!app.jumpserver.open);
        assert!(app.jumpserver.busy());

        // Background token restore should not close an already-open config dialog.
        app.jumpserver.cancel();
        app.jumpserver.open = true;
        let (tx, rx) = tokio::sync::oneshot::channel();
        app.jumpserver.job = Some(rx);
        assert!(
            tx.send(Reply {
                client: authed_client.clone(),
                restoring: true,
                result: Ok(Payload::Auth(AuthStep::LoggedIn)),
            })
            .is_ok()
        );
        app.poll_jumpserver(&ctx);
        assert!(app.jumpserver.open);

        // Login without an org keeps the dialog open so the user can choose one.
        app.jumpserver.cancel();
        let mut no_org_client = authed_client;
        no_org_client.settings.org_id.clear();
        app.jumpserver.settings = no_org_client.settings.clone();
        app.jumpserver.draft = no_org_client.settings.clone();
        app.jumpserver.open = true;
        let (tx, rx) = tokio::sync::oneshot::channel();
        app.jumpserver.job = Some(rx);
        assert!(
            tx.send(Reply {
                client: no_org_client,
                restoring: false,
                result: Ok(Payload::Auth(AuthStep::LoggedIn)),
            })
            .is_ok()
        );
        app.poll_jumpserver(&ctx);
        assert!(app.jumpserver.open);
        assert_eq!(app.jumpserver.status, "请选择组织后同步");
    }

    #[test]
    fn asset_info_modal_shows_cached_info_and_closes_on_escape() {
        let (_temp, ctx, mut app) = app();
        let node_id = Uuid::new_v4();
        let asset_id = Uuid::new_v4();
        let asset = Asset {
            id: asset_id,
            name: "general_c2m4_online_kafka02".into(),
            address: "10.20.30.40".into(),
            nodes: vec![node_id],
            is_active: true,
        };
        let snapshot = Snapshot {
            user_id: "user-1".into(),
            org_id: "DEFAULT".into(),
            timestamp: 1,
            nodes: vec![jms::Node {
                id: node_id,
                name: "online".into(),
                key: "1:1".into(),
                full_value: "/DEFAULT/online".into(),
            }],
            assets: vec![asset.clone()],
        };
        assert_eq!(
            resolve_asset_nodes(&asset, &snapshot),
            vec!["/DEFAULT/online".to_string()]
        );
        app.jumpserver.snapshot = Some(snapshot);

        // Opening asset info while unauthenticated still works using cached info.
        app.jumpserver
            .open_asset_info(app.runtime.handle(), &ctx, asset);
        assert!(app.jumpserver.asset_info.is_some());
        assert!(app.jumpserver.modal_open());

        // Renders cleanly without panicking.
        let _ = frame(&mut app, &ctx);
        assert!(app.jumpserver.asset_info.is_some());

        // Pressing Escape closes the asset info modal.
        let _ = frame_events(
            &mut app,
            &ctx,
            vec![egui::Event::Key {
                key: egui::Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert!(app.jumpserver.asset_info.is_none());
        assert!(!app.jumpserver.modal_open());
    }
}
