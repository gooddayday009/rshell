//! A single blocking worker owns configuration and credential transactions.
//! GUI callers only submit bounded messages and poll completed results.
use crate::config::{Config, Folder, KnownHost, Profile, Trust};
use anyhow::{Context, Result, bail};
use std::{path::PathBuf, sync::mpsc, thread};
use uuid::Uuid;
use zeroize::Zeroizing;

#[derive(Clone, Debug, Default)]
pub struct UiAppearancePatch {
    pub font: Option<crate::config::UiFont>,
    pub font_size: Option<f32>,
    pub zoom: Option<f32>,
    pub palette: Option<crate::config::UiPalette>,
    pub light_theme: Option<bool>,
    pub accent: Option<crate::config::UiAccent>,
    pub density: Option<crate::config::UiDensity>,
    pub corner: Option<crate::config::UiCornerStyle>,
    pub sidebar_icon_style: Option<crate::config::SidebarIconStyle>,
    pub custom_colors: Option<crate::config::CustomUiColors>,
}

pub enum Action {
    CliEnabled(bool),
    DefaultShell(crate::config::DefaultShell),
    DetectShellPaths {
        replace: bool,
    },
    ShellPath {
        shell: crate::config::DefaultShell,
        path: String,
    },
    ScrollbackLines(usize),
    ChromeVisibility(crate::config::ChromeVisibility),
    WorkspaceLayout(Option<crate::config::WorkspaceLayoutConfig>),
    ViewMode {
        chrome: crate::config::ChromeVisibility,
        workspace_layout: Option<crate::config::WorkspaceLayoutConfig>,
    },
    Language(crate::config::Language),
    SaveJumpServer(crate::jumpserver::Saved),
    ReadJumpServerToken(Uuid),
    JumpServerPassword {
        id: Uuid,
        password: Option<Zeroizing<String>>,
    },
    JumpServerToken {
        id: Uuid,
        token: Option<Zeroizing<String>>,
    },
    ImportRsh {
        path: PathBuf,
        password: Zeroizing<String>,
    },
    ExportRsh {
        path: PathBuf,
        password: Zeroizing<String>,
    },
    ExportXts {
        path: PathBuf,
    },
    ImportXts(PathBuf),
    RepairXtsNames(PathBuf),
    SaveAi {
        profile: crate::ai::AiProfile,
        key: Zeroizing<String>,
    },
    DeleteAi(Uuid),
    DefaultAi(Uuid),
    AiBlockedCommands(Vec<String>),
    ClaudeAgent(crate::claude_agent::Settings),
    AiTypography {
        size: f32,
        monospace: bool,
    },
    SaveProfile {
        profile: Profile,
        secret: Zeroizing<String>,
    },
    SaveProfileMetadata(Profile),
    DefaultKeepAlive(crate::config::KeepAlive),
    DefaultShellIdleTimeout(crate::config::ShellIdleTimeout),
    KeepAlive {
        id: Uuid,
        settings: Option<crate::config::KeepAlive>,
    },
    DeleteProfile(Uuid),
    SaveFolder(Folder),
    DeleteFolder(Uuid),
    MoveProfile {
        id: Uuid,
        folder_id: Option<Uuid>,
    },
    MoveSession {
        item: crate::session_tree::Item,
        placement: crate::session_tree::Placement,
    },
    ReadSecret(Uuid),
    ReadAiKey(Uuid),
    ReadAiHistory,
    SaveAiHistory(crate::ai::ChatHistory),
    SidebarZoom(f32),
    UiAppearance(UiAppearancePatch),
    ResetUiAppearance,
    Shortcuts(crate::config::Shortcuts),
    CommandHistory(crate::cmd_history::CommandHistorySettings),
    SessionOption(SessionOption, bool),
    Preferences {
        font_size: Option<f32>,
        terminal_font: Option<crate::config::TerminalFont>,
        terminal_theme: Option<crate::config::TerminalTheme>,
        terminal_antialiasing: Option<bool>,
        light_theme: Option<bool>,
        copy_on_select: Option<bool>,
        trim_paste: Option<bool>,
    },
    Recent(Vec<Uuid>),
    SetShortcut {
        id: Uuid,
        enabled: bool,
    },
    MoveShortcut {
        id: Uuid,
        target: Uuid,
        before: bool,
    },
    TrustHost {
        host: KnownHost,
        reply: tokio::sync::oneshot::Sender<bool>,
    },
    ReplaceHost {
        expected: KnownHost,
        replacement: KnownHost,
    },
    RemoveHost(KnownHost),
    QueryVaultStatus,
    UnlockVaultWithPassword {
        password: Zeroizing<String>,
    },
    UnlockVaultWithUsb,
    PollVaultUsb,
    LockVault {
        clear_session_token: bool,
    },
    SwitchVaultToDpapi {
        current_password: Option<Zeroizing<String>>,
    },
    SwitchVaultToMasterPassword {
        new_password: Zeroizing<String>,
        current_password: Option<Zeroizing<String>>,
    },
    ListUsbKeyDisks,
    ProvisionAndSwitchVaultToUsbKey {
        disk_number: u32,
        allow_destructive_reinit: bool,
        current_password: Option<Zeroizing<String>>,
    },
    ExportVaultKey {
        path: PathBuf,
        transfer_password: Zeroizing<String>,
        current_master_password: Option<Zeroizing<String>>,
    },
    ImportVaultKey {
        path: PathBuf,
        transfer_password: Zeroizing<String>,
    },
}

pub enum Outcome {
    ImportedRsh(Config, usize),
    ExportedRsh(PathBuf),
    ExportedXts(PathBuf),
    RepairedNames(Config, crate::xts::RepairReport),
    Imported(Config, crate::xts::Report),
    Committed(Config),
    Secret(Option<Zeroizing<String>>),
    AiHistory(crate::ai::ChatHistory),
    AiHistorySaved,
    JumpServerTokenSaved,
    VaultStatus(crate::vault::VaultStatus),
    VaultUnlocked(crate::vault::VaultStatus),
    VaultUsbPolled(crate::vault::UsbPollOutcome),
    VaultModeChanged(crate::vault::VaultStatus),
    UsbKeyDisks(Vec<crate::windows_usb_key::UsbDiskCandidate>),
    VaultKeyExported(PathBuf),
    VaultKeyImported(crate::vault::VaultStatus),
}

#[derive(Clone, Copy)]
pub enum SessionOption {
    UsePowershell,
    ConfirmExit,
    ConfirmDisconnect,
    ClearScrollbackOnClose,
    AutoSaveSession,
    RememberSecretByDefault,
}

pub struct Completion {
    pub id: Uuid,
    pub result: Result<Outcome, String>,
}

struct Request {
    id: Uuid,
    action: Action,
}

pub struct Store {
    sender: Option<mpsc::SyncSender<Request>>,
    receiver: Option<mpsc::Receiver<Completion>>,
    worker: Option<thread::JoinHandle<()>>,
    lock_listener_id: Option<crate::vault::LockListenerId>,
}

pub trait Credentials: Send + 'static {
    fn read(&mut self, id: Uuid) -> Result<Option<Zeroizing<String>>>;
    fn write(&mut self, id: Uuid, value: &str) -> Result<()>;
    fn delete(&mut self, id: Uuid) -> Result<()>;
}

impl Store {
    pub fn start(
        path: PathBuf,
        config: Config,
        credentials: impl Credentials,
        notify: impl Fn() + Send + 'static,
    ) -> Result<Self> {
        let config_dir = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| std::path::Path::new("."));
        let _ = crate::vault::Vault::init_global(config_dir);
        let shared_notify = std::sync::Arc::new(std::sync::Mutex::new(notify));
        let lock_notify = shared_notify.clone();
        let lock_listener_id = crate::vault::Vault::register_lock_listener(move || {
            if let Ok(cb) = lock_notify.lock() {
                cb();
            }
        });
        let (sender, requests) = mpsc::sync_channel::<Request>(32);
        let (results, receiver) = mpsc::sync_channel(64);
        let worker = thread::Builder::new()
            .name("rshell-config".into())
            .spawn(move || {
                let mut state = State {
                    path,
                    config,
                    credentials,
                };
                while let Ok(request) = requests.recv() {
                    let result = state
                        .apply(request.action)
                        .map_err(|error| format!("{error:#}"));
                    if results
                        .send(Completion {
                            id: request.id,
                            result,
                        })
                        .is_err()
                    {
                        break;
                    }
                    if let Ok(cb) = shared_notify.lock() {
                        cb();
                    }
                }
            })?;
        Ok(Self {
            sender: Some(sender),
            receiver: Some(receiver),
            worker: Some(worker),
            lock_listener_id: Some(lock_listener_id),
        })
    }

    pub fn submit(&self, action: Action) -> Result<Uuid> {
        let id = Uuid::new_v4();
        self.sender
            .as_ref()
            .context("配置服务已关闭")?
            .try_send(Request { id, action })
            .map_err(|_| anyhow::anyhow!("配置服务繁忙或已关闭，请稍后重试"))?;
        Ok(id)
    }

    pub fn try_recv(&self) -> Result<Completion, mpsc::TryRecvError> {
        self.receiver.as_ref().unwrap().try_recv()
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        if let Some(id) = self.lock_listener_id.take() {
            crate::vault::Vault::unregister_lock_listener(id);
        }
        self.sender.take();
        self.receiver.take(); // Unblock a worker whose completion queue is full.
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct State<C> {
    path: PathBuf,
    config: Config,
    credentials: C,
}
impl<C: Credentials> State<C> {
    fn config_dir(&self) -> &std::path::Path {
        self.path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| std::path::Path::new("."))
    }

    fn vault(&self) -> std::sync::Arc<crate::vault::Vault> {
        crate::vault::Vault::for_dir(self.config_dir())
    }

    fn apply(&mut self, action: Action) -> Result<Outcome> {
        let mut candidate = self.config.clone();
        match action {
            Action::SaveJumpServer(saved) => {
                saved.settings.validate()?;
                candidate.jumpserver = Some(saved);
            }
            Action::JumpServerPassword { id, password } => {
                if let Some(password) = password {
                    crate::jumpserver::credentials::write_password(id, &password)?;
                } else {
                    crate::jumpserver::credentials::delete_password(id)?;
                }
                return Ok(Outcome::JumpServerTokenSaved);
            }
            Action::ReadJumpServerToken(id) => {
                return Ok(Outcome::Secret(crate::jumpserver::credentials::read(id)?));
            }
            Action::JumpServerToken { id, token } => {
                if let Some(token) = token {
                    crate::jumpserver::credentials::write(id, &token)?;
                } else {
                    crate::jumpserver::credentials::delete(id)?;
                }
                return Ok(Outcome::JumpServerTokenSaved);
            }
            Action::ImportRsh { path, password } => {
                let (sessions, folders) =
                    crate::rsh::import_encrypted(&path, &password, &candidate.folders)?;
                candidate.folders = folders;
                let count = sessions.len();
                let mut written = Vec::new();
                let result = (|| -> Result<()> {
                    for session in sessions {
                        if let Some(secret) = session.secret {
                            self.credentials.write(session.profile.id, &secret)?;
                            written.push(session.profile.id);
                        }
                        candidate.profiles.push(session.profile);
                    }
                    candidate.save(&self.path)
                })();
                if let Err(error) = result {
                    let mut cleanup_failed = 0;
                    for id in written {
                        if self.credentials.delete(id).is_err() {
                            cleanup_failed += 1;
                        }
                    }
                    if cleanup_failed > 0 {
                        bail!("导入失败：{error:#}；有 {cleanup_failed} 条临时凭据清理失败");
                    }
                    return Err(error);
                }
                self.config = candidate;
                return Ok(Outcome::ImportedRsh(self.config.clone(), count));
            }
            Action::ExportRsh { path, password } => {
                let mut profiles = self.config.profiles.clone();
                for profile in &mut profiles {
                    if profile.protocol == crate::config::Protocol::Ssh
                        && profile.keep_alive.is_none()
                    {
                        profile.keep_alive = Some(self.config.default_keep_alive.clone());
                    }
                }
                crate::rsh::export_encrypted(
                    &path,
                    &profiles,
                    &self.config.folders,
                    &mut self.credentials,
                    &password,
                )?;
                return Ok(Outcome::ExportedRsh(path));
            }
            Action::ExportXts { path } => {
                crate::xts::export_all(&path, &self.config.profiles)?;
                return Ok(Outcome::ExportedXts(path));
            }
            Action::ImportXts(path) => {
                let (imported, report) = crate::xts::import(&path, &self.config)?;
                imported.save(&self.path)?;
                self.config = imported;
                return Ok(Outcome::Imported(self.config.clone(), report));
            }
            Action::RepairXtsNames(path) => {
                let (repaired, report) = crate::xts::repair_names(&path, &self.config)?;
                if report.folders + report.profiles > 0 {
                    repaired.save(&self.path)?;
                    self.config = repaired;
                }
                return Ok(Outcome::RepairedNames(self.config.clone(), report));
            }
            Action::SaveAi { profile, key } => {
                profile.validate()?;
                let id = profile.id;
                if candidate.profiles.iter().any(|p| p.id == id) {
                    bail!("AI 配置 ID 与 SSH 会话冲突");
                }
                let previous = candidate.ai.profiles.iter().find(|p| p.id == id);
                let retained = if profile.remember_key
                    && key.is_empty()
                    && previous.is_some_and(|p| p.remember_key)
                {
                    self.credentials.read(id)?
                } else {
                    None
                };
                let secret = if !key.is_empty() {
                    Some(key.as_str())
                } else {
                    retained.as_deref().map(String::as_str)
                };
                if profile.remember_key && secret.is_none() {
                    bail!("请输入需要保存的 API Key");
                }
                let remember = profile.remember_key;
                if let Some(existing) = candidate.ai.profiles.iter_mut().find(|p| p.id == id) {
                    *existing = profile;
                } else {
                    candidate.ai.profiles.push(profile);
                }
                if candidate.ai.default_id.is_none() {
                    candidate.ai.default_id = Some(id);
                }
                candidate.ai.validate()?;
                self.commit_credential(candidate, id, if remember { secret } else { None })?;
                return Ok(Outcome::Committed(self.config.clone()));
            }
            Action::DeleteAi(id) => {
                if !candidate.ai.profiles.iter().any(|p| p.id == id) {
                    bail!("AI 配置不存在");
                }
                candidate.ai.profiles.retain(|p| p.id != id);
                if candidate.ai.default_id == Some(id) {
                    candidate.ai.default_id = candidate.ai.profiles.first().map(|p| p.id);
                }
                self.commit_credential(candidate, id, None)?;
                return Ok(Outcome::Committed(self.config.clone()));
            }
            Action::DefaultAi(id) => {
                if !candidate.ai.profiles.iter().any(|p| p.id == id) {
                    bail!("AI 配置不存在");
                }
                candidate.ai.default_id = Some(id);
            }
            Action::AiBlockedCommands(commands) => {
                candidate.ai.blocked_commands = commands;
                candidate.ai.validate()?;
            }
            Action::ClaudeAgent(settings) => {
                settings.validate()?;
                candidate.ai.claude = settings;
            }
            Action::AiTypography { size, monospace } => {
                candidate.ai.chat_font_size = size;
                candidate.ai.chat_monospace = monospace;
                candidate.ai.validate()?;
            }
            Action::ReadSecret(id) => {
                let remembered = self
                    .config
                    .profiles
                    .iter()
                    .any(|p| p.id == id && p.remember_secret);
                return Ok(Outcome::Secret(if remembered {
                    self.credentials.read(id)?
                } else {
                    None
                }));
            }
            Action::ReadAiKey(id) => {
                let remembered = self
                    .config
                    .ai
                    .profiles
                    .iter()
                    .any(|p| p.id == id && p.remember_key);
                return Ok(Outcome::Secret(if remembered {
                    self.credentials.read(id)?
                } else {
                    None
                }));
            }
            Action::ReadAiHistory => {
                return Ok(Outcome::AiHistory(crate::ai::load_history(
                    &self.path.with_file_name("ai-history.bin"),
                )?));
            }
            Action::SaveAiHistory(history) => {
                crate::ai::save_history(&self.path.with_file_name("ai-history.bin"), &history)?;
                return Ok(Outcome::AiHistorySaved);
            }
            Action::SaveProfile {
                mut profile,
                secret,
            } => {
                profile.validate()?;
                let id = profile.id;
                let remember = profile.remember_secret;
                if let Some(existing) = candidate.profiles.iter_mut().find(|p| p.id == id) {
                    profile.keep_alive = existing.keep_alive.clone();
                    *existing = profile;
                } else {
                    candidate.profiles.push(profile);
                }
                candidate.validate_folders()?;
                self.commit_credential(
                    candidate,
                    id,
                    if remember {
                        Some(secret.as_str())
                    } else {
                        None
                    },
                )?;
                return Ok(Outcome::Committed(self.config.clone()));
            }
            Action::SaveProfileMetadata(mut profile) => {
                profile.validate()?;
                let existing = candidate
                    .profiles
                    .iter_mut()
                    .find(|p| p.id == profile.id)
                    .context("会话已不存在")?;
                if existing.remember_secret != profile.remember_secret {
                    bail!("保存凭据的设置需要使用保存并连接");
                }
                if existing.remember_secret
                    && (existing.host != profile.host
                        || existing.port != profile.port
                        || existing.username != profile.username
                        || existing.auth != profile.auth
                        || existing.key_path != profile.key_path)
                {
                    bail!("连接信息变更后，请使用保存并连接重新保存凭据");
                }
                profile.keep_alive = existing.keep_alive.clone();
                *existing = profile;
            }
            Action::SaveFolder(mut folder) => {
                folder.name = folder.name.trim().to_owned();
                if let Some(existing) = candidate.folders.iter_mut().find(|f| f.id == folder.id) {
                    *existing = folder;
                } else {
                    candidate.folders.push(folder);
                }
            }
            Action::DeleteFolder(id) => {
                if candidate.folders.iter().any(|f| f.parent_id == Some(id))
                    || candidate.profiles.iter().any(|p| p.folder_id == Some(id))
                {
                    bail!("只能删除空文件夹，请先移动会话和子文件夹");
                }
                candidate.folders.retain(|f| f.id != id);
                candidate
                    .session_order
                    .retain(|v| *v != crate::session_tree::Item::Folder(id));
            }
            Action::DefaultShellIdleTimeout(timeout) => {
                candidate.default_shell_idle_timeout = timeout;
            }
            Action::DefaultKeepAlive(settings) => {
                settings.validate()?;
                candidate.default_keep_alive = settings;
            }
            Action::KeepAlive { id, settings } => {
                if let Some(settings) = &settings {
                    settings.validate()?;
                }
                let profile = candidate
                    .profiles
                    .iter_mut()
                    .find(|p| p.id == id)
                    .context("会话已删除，请重新选择")?;
                if profile.protocol != crate::config::Protocol::Ssh {
                    bail!("仅 SSH 会话支持保活设置");
                }
                profile.keep_alive = settings;
            }
            Action::MoveSession { item, placement } => {
                if let Some(moved) = self.config.moved_session(item, placement)? {
                    candidate = moved;
                }
            }
            Action::MoveProfile { id, folder_id } => {
                candidate
                    .profiles
                    .iter_mut()
                    .find(|p| p.id == id)
                    .context("会话已不存在")?
                    .folder_id = folder_id;
            }
            Action::DeleteProfile(id) => {
                candidate.profiles.retain(|profile| profile.id != id);
                candidate
                    .session_order
                    .retain(|v| *v != crate::session_tree::Item::Profile(id));
                candidate.recent.retain(|recent| *recent != id);
                candidate
                    .shortcut_profiles
                    .retain(|shortcut| *shortcut != id);
                self.commit_credential(candidate, id, None)?;
                return Ok(Outcome::Committed(self.config.clone()));
            }
            Action::ScrollbackLines(lines) => {
                if lines > crate::config::MAX_SCROLLBACK_LINES {
                    bail!("终端回看上限必须在 0–100000 行之间");
                }
                candidate.scrollback_lines = lines;
            }
            Action::ChromeVisibility(chrome) => candidate.chrome = chrome,
            Action::Language(language) => candidate.language = language,
            Action::WorkspaceLayout(layout) => {
                candidate.workspace_layout = layout.map(|layout| layout.sanitized());
            }
            Action::ViewMode {
                chrome,
                workspace_layout,
            } => {
                candidate.chrome = chrome;
                candidate.workspace_layout = workspace_layout.map(|layout| layout.sanitized());
            }
            Action::CliEnabled(enabled) => candidate.cli_enabled = enabled,
            Action::Preferences {
                font_size,
                terminal_font,
                terminal_theme,
                terminal_antialiasing,
                light_theme,
                copy_on_select,
                trim_paste,
            } => {
                if let Some(size) = font_size {
                    if !size.is_finite() || !(10.0..=32.0).contains(&size) {
                        bail!("字号必须在 10–32 之间");
                    }
                    candidate.font_size = size;
                }
                if let Some(font) = terminal_font {
                    candidate.terminal_font = font;
                }
                if let Some(theme) = terminal_theme {
                    candidate.terminal_theme = theme;
                }
                if let Some(value) = terminal_antialiasing {
                    candidate.terminal_antialiasing = value;
                }
                if let Some(value) = copy_on_select {
                    candidate.copy_on_select = value;
                }
                if let Some(value) = trim_paste {
                    candidate.trim_paste = value;
                }
                if let Some(light) = light_theme {
                    candidate.light_theme = light;
                }
            }
            Action::SidebarZoom(zoom) => {
                if !zoom.is_finite() || !(0.75..=1.75).contains(&zoom) {
                    bail!("「会话」面板缩放比例必须在 75%–175% 之间");
                }
                candidate.sidebar_zoom = zoom;
            }
            Action::UiAppearance(patch) => {
                if let Some(font) = patch.font {
                    candidate.ui_font = font;
                }
                if let Some(font_size) = patch.font_size {
                    if !font_size.is_finite() || !(10.0..=22.0).contains(&font_size) {
                        bail!("界面字号必须在 10–22 之间");
                    }
                    candidate.ui_font_size = font_size;
                }
                if let Some(zoom) = patch.zoom {
                    if !zoom.is_finite() || !(0.75..=1.5).contains(&zoom) {
                        bail!("界面缩放比例必须在 75%–150% 之间");
                    }
                    candidate.ui_zoom = zoom;
                }
                if let Some(palette) = patch.palette {
                    candidate.ui_palette = palette;
                }
                if let Some(light) = patch.light_theme {
                    candidate.light_theme = light;
                }
                if let Some(accent) = patch.accent {
                    candidate.ui_accent = accent;
                }
                if let Some(density) = patch.density {
                    candidate.ui_density = density;
                }
                if let Some(corner) = patch.corner {
                    candidate.ui_corner = corner;
                }
                if let Some(icon_style) = patch.sidebar_icon_style {
                    candidate.sidebar_icon_style = icon_style;
                }
                if let Some(colors) = patch.custom_colors {
                    candidate.custom_ui_colors = colors;
                }
            }
            Action::ResetUiAppearance => {
                let defaults = Config::default();
                candidate.ui_font = defaults.ui_font;
                candidate.ui_font_size = defaults.ui_font_size;
                candidate.ui_zoom = defaults.ui_zoom;
                candidate.ui_palette = defaults.ui_palette;
                candidate.light_theme = defaults.light_theme;
                candidate.ui_accent = defaults.ui_accent;
                candidate.ui_density = defaults.ui_density;
                candidate.ui_corner = defaults.ui_corner;
                candidate.sidebar_icon_style = defaults.sidebar_icon_style;
                candidate.sidebar_zoom = defaults.sidebar_zoom;
            }
            Action::Shortcuts(shortcuts) => {
                if !shortcuts.valid() {
                    bail!("快捷键不能重复，且必须包含 Ctrl 或 Alt；Enter、Tab、Esc 不可用");
                }
                candidate.shortcuts = shortcuts;
            }
            Action::CommandHistory(settings) => {
                settings.validate()?;
                candidate.command_history = settings;
            }
            Action::DefaultShell(shell) => candidate.session_options.default_shell = Some(shell),
            Action::DetectShellPaths { replace } => {
                for shell in [
                    crate::config::DefaultShell::GitBash,
                    crate::config::DefaultShell::PowerShell,
                ] {
                    let destination = if shell == crate::config::DefaultShell::GitBash {
                        &mut candidate.session_options.git_bash_path
                    } else {
                        &mut candidate.session_options.powershell_path
                    };
                    if replace || destination.is_empty() {
                        *destination = crate::local::detect_path(shell)
                            .map(|p| p.to_string_lossy().into_owned())
                            .unwrap_or_default();
                    }
                }
            }
            Action::ShellPath { shell, path } => {
                if !path.is_empty()
                    && (!std::path::Path::new(&path).is_absolute()
                        || !std::path::Path::new(&path).is_file())
                {
                    bail!("Shell 路径必须指向存在的绝对文件路径");
                }
                match shell {
                    crate::config::DefaultShell::GitBash => {
                        candidate.session_options.git_bash_path = path
                    }
                    crate::config::DefaultShell::PowerShell => {
                        candidate.session_options.powershell_path = path
                    }
                    crate::config::DefaultShell::Builtin => bail!("内置 Shell 无需设置外部路径"),
                }
            }
            Action::SessionOption(option, enabled) => match option {
                SessionOption::UsePowershell => candidate.session_options.use_powershell = enabled,
                SessionOption::ConfirmExit => candidate.session_options.confirm_exit = enabled,
                SessionOption::ConfirmDisconnect => {
                    candidate.session_options.confirm_disconnect = enabled
                }
                SessionOption::ClearScrollbackOnClose => {
                    candidate.session_options.clear_scrollback_on_close = enabled
                }
                SessionOption::AutoSaveSession => {
                    candidate.session_options.auto_save_session = enabled
                }
                SessionOption::RememberSecretByDefault => {
                    candidate.session_options.remember_secret_by_default = enabled
                }
            },
            Action::Recent(ids) => {
                for id in ids {
                    if candidate.profiles.iter().any(|profile| profile.id == id) {
                        candidate.recent.retain(|recent| *recent != id);
                        candidate.recent.insert(0, id);
                    }
                }
                candidate.recent.truncate(10);
            }
            Action::SetShortcut { id, enabled } => {
                if !candidate.profiles.iter().any(|profile| profile.id == id) {
                    bail!("会话已不存在");
                }
                if enabled {
                    if !candidate.shortcut_profiles.contains(&id) {
                        candidate.shortcut_profiles.push(id);
                    }
                } else {
                    candidate
                        .shortcut_profiles
                        .retain(|shortcut| *shortcut != id);
                }
            }
            Action::MoveShortcut { id, target, before } => {
                let shortcuts = &mut candidate.shortcut_profiles;
                let from = shortcuts.iter().position(|item| *item == id);
                let to = shortcuts.iter().position(|item| *item == target);
                let (Some(from), Some(to)) = (from, to) else {
                    bail!("快捷栏会话已移除");
                };
                if from != to {
                    shortcuts.remove(from);
                    let target_index = if from < to { to - 1 } else { to };
                    shortcuts.insert(target_index + usize::from(!before), id);
                }
            }
            Action::TrustHost { host, reply } => {
                if reply.is_closed() {
                    bail!("连接已取消或确认已超时，未保存主机信任");
                }
                let host = KnownHost::verified(
                    host.host.clone(),
                    host.port,
                    &host.public_key,
                    &host.fingerprint,
                )?;
                match candidate.trust(&host.host, host.port, &host.fingerprint) {
                    Trust::Unknown => candidate.known_hosts.push(host),
                    Trust::Trusted => {}
                    Trust::Changed => {
                        let position = candidate
                            .known_hosts
                            .iter()
                            .position(|entry| {
                                entry.host.eq_ignore_ascii_case(&host.host)
                                    && entry.port == host.port
                            })
                            .unwrap_or(candidate.known_hosts.len());
                        candidate.known_hosts.retain(|entry| {
                            !(entry.host.eq_ignore_ascii_case(&host.host)
                                && entry.port == host.port)
                        });
                        candidate
                            .known_hosts
                            .insert(position.min(candidate.known_hosts.len()), host);
                    }
                }
                candidate.save(&self.path)?;
                if reply.send(true).is_err() {
                    self.config
                        .save(&self.path)
                        .context("连接已结束，撤销刚保存的主机信任失败，请在设置中检查主机记录")?;
                    bail!("连接已取消或确认已超时，主机信任已撤销");
                }
                self.config = candidate;
                return Ok(Outcome::Committed(self.config.clone()));
            }
            Action::ReplaceHost {
                expected,
                replacement,
            } => {
                if !expected.host.eq_ignore_ascii_case(&replacement.host)
                    || expected.port != replacement.port
                {
                    bail!("更新主机密钥不能改变主机和端口");
                }
                let verified = KnownHost::verified(
                    replacement.host.clone(),
                    replacement.port,
                    &replacement.public_key,
                    &replacement.fingerprint,
                )?;
                let position = candidate
                    .known_hosts
                    .iter()
                    .position(|entry| entry == &expected)
                    .context("主机记录已变化，请重新打开后核验")?;
                // Remove all historical keys for this endpoint; only the verified replacement remains trusted.
                candidate.known_hosts.retain(|entry| {
                    !(entry.host.eq_ignore_ascii_case(&expected.host)
                        && entry.port == expected.port)
                });
                candidate
                    .known_hosts
                    .insert(position.min(candidate.known_hosts.len()), verified);
            }
            Action::RemoveHost(expected) => {
                if !candidate.known_hosts.contains(&expected) {
                    bail!("主机记录已变化，请重新打开后操作");
                }
                candidate.known_hosts.retain(|entry| {
                    !(entry.host.eq_ignore_ascii_case(&expected.host)
                        && entry.port == expected.port)
                });
            }
            Action::QueryVaultStatus => {
                let vault = self.vault();
                let status = vault.ensure_initialized()?;
                return Ok(Outcome::VaultStatus(status));
            }
            Action::UnlockVaultWithPassword { password } => {
                let status = self.vault().unlock_with_password(&password)?;
                return Ok(Outcome::VaultUnlocked(status));
            }
            Action::UnlockVaultWithUsb => {
                let status = self.vault().unlock_with_usb()?;
                return Ok(Outcome::VaultUnlocked(status));
            }
            Action::PollVaultUsb => {
                let polled = self.vault().poll_usb_hotplug()?;
                return Ok(Outcome::VaultUsbPolled(polled));
            }
            Action::LockVault {
                clear_session_token,
            } => {
                let status = self.vault().lock_with_options(clear_session_token)?;
                return Ok(Outcome::VaultStatus(status));
            }
            Action::SwitchVaultToDpapi { current_password } => {
                let status = self
                    .vault()
                    .switch_to_dpapi(current_password.as_deref().map(String::as_str))?;
                return Ok(Outcome::VaultModeChanged(status));
            }
            Action::SwitchVaultToMasterPassword {
                new_password,
                current_password,
            } => {
                let status = self.vault().switch_to_master_password(
                    &new_password,
                    current_password.as_deref().map(String::as_str),
                )?;
                return Ok(Outcome::VaultModeChanged(status));
            }
            Action::ListUsbKeyDisks => {
                let disks = crate::windows_usb_key::list_usb_disks()?;
                return Ok(Outcome::UsbKeyDisks(disks));
            }
            Action::ProvisionAndSwitchVaultToUsbKey {
                disk_number,
                allow_destructive_reinit,
                current_password,
            } => {
                let status = self.vault().provision_and_switch_to_usb_key(
                    disk_number,
                    allow_destructive_reinit,
                    current_password.as_deref().map(String::as_str),
                )?;
                return Ok(Outcome::VaultModeChanged(status));
            }
            Action::ExportVaultKey {
                path,
                transfer_password,
                current_master_password,
            } => {
                self.vault().export_portable_key(
                    &path,
                    &transfer_password,
                    current_master_password.as_deref().map(String::as_str),
                )?;
                return Ok(Outcome::VaultKeyExported(path));
            }
            Action::ImportVaultKey {
                path,
                transfer_password,
            } => {
                let status = self
                    .vault()
                    .import_portable_key(&path, &transfer_password)?;
                return Ok(Outcome::VaultKeyImported(status));
            }
        }
        candidate.save(&self.path)?;
        self.config = candidate;
        Ok(Outcome::Committed(self.config.clone()))
    }

    fn commit_credential(
        &mut self,
        candidate: Config,
        id: Uuid,
        secret: Option<&str>,
    ) -> Result<()> {
        // Ignore undecryptable/corrupted previous credentials so the user can still
        // re-enter a password, disable "remember", or delete the profile.
        let previous = self.credentials.read(id).ok().flatten();
        match secret {
            Some(value) => self.credentials.write(id, value)?,
            None => self.credentials.delete(id)?,
        }
        if let Err(error) = candidate.save(&self.path) {
            let restored = match previous {
                Some(value) => self.credentials.write(id, &value),
                None => self.credentials.delete(id),
            };
            if let Err(restore_error) = restored {
                bail!("配置保存失败：{error:#}；凭据恢复失败：{restore_error:#}");
            }
            return Err(error).context("配置保存失败，凭据已恢复");
        }
        self.config = candidate;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        collections::HashMap,
        sync::{Arc, Mutex},
        time::Duration,
    };
    #[derive(Default, Clone)]
    struct FakeCredentials(Arc<Mutex<HashMap<Uuid, String>>>);
    impl Credentials for FakeCredentials {
        fn read(&mut self, id: Uuid) -> Result<Option<Zeroizing<String>>> {
            Ok(self.0.lock().unwrap().get(&id).cloned().map(Zeroizing::new))
        }
        fn write(&mut self, id: Uuid, value: &str) -> Result<()> {
            self.0.lock().unwrap().insert(id, value.into());
            Ok(())
        }
        fn delete(&mut self, id: Uuid) -> Result<()> {
            self.0.lock().unwrap().remove(&id);
            Ok(())
        }
    }
    fn valid_profile() -> Profile {
        Profile {
            host: "localhost".into(),
            remember_secret: true,
            ..Default::default()
        }
    }

    #[test]
    fn master_password_export_and_import_restore_only_saved_ssh_passwords() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/credential-tests");
        std::fs::create_dir_all(&root).unwrap();
        let temp = tempfile::tempdir_in(root).unwrap();
        let path = temp.path().join("sessions.rsh");
        let password = "test八位密码";
        let recorded = "synthetic ssh credential";
        let profile = valid_profile();
        let mut source = State {
            path: temp.path().join("source.json"),
            config: Config::default(),
            credentials: FakeCredentials::default(),
        };
        source.config.default_keep_alive.ssh_interval_secs = 85;
        let parent = Folder {
            id: Uuid::new_v4(),
            name: "生产".into(),
            parent_id: None,
        };
        let child = Folder {
            id: Uuid::new_v4(),
            name: "应用".into(),
            parent_id: Some(parent.id),
        };
        let empty = Folder {
            id: Uuid::new_v4(),
            name: "空目录".into(),
            parent_id: None,
        };
        source.config.folders = vec![child.clone(), parent.clone(), empty];
        source.config.profiles.push(profile.clone());
        source.config.profiles[0].folder_id = Some(child.id);
        source.credentials.write(profile.id, recorded).unwrap();
        let private_key = Profile {
            id: Uuid::new_v4(),
            auth: crate::config::AuthMethod::PrivateKey,
            key_path: "private.key".into(),
            username: String::new(),
            ..profile.clone()
        };
        source
            .credentials
            .write(private_key.id, "private-key passphrase")
            .unwrap();
        source.config.profiles.push(private_key);
        source
            .apply(Action::ExportRsh {
                path: path.clone(),
                password: Zeroizing::new(password.into()),
            })
            .unwrap();
        let encrypted = std::fs::read(&path).unwrap();
        assert!(
            !encrypted
                .windows(recorded.len())
                .any(|bytes| bytes == recorded.as_bytes())
        );
        assert!(
            !encrypted
                .windows(password.len())
                .any(|bytes| bytes == password.as_bytes())
        );

        let destination = temp.path().join("destination.json");
        let mut target = State {
            path: destination.clone(),
            config: Config::default(),
            credentials: FakeCredentials::default(),
        };
        let existing = Uuid::new_v4();
        target.config.folders.push(Folder {
            id: existing,
            ..parent
        });
        let import = |file: &std::path::Path, master: &str| Action::ImportRsh {
            path: file.to_owned(),
            password: Zeroizing::new(master.into()),
        };
        assert!(
            target
                .apply(import(&path, "wrong synthetic master password"))
                .is_err()
        );
        let invalid_path = temp.path().join("invalid.rsh");
        let mut damaged = encrypted;
        *damaged.last_mut().unwrap() ^= 1;
        std::fs::write(&invalid_path, damaged).unwrap();
        assert!(target.apply(import(&invalid_path, password)).is_err());
        std::fs::write(
            &invalid_path,
            br#"{"format":"RShell sessions","version":2}"#,
        )
        .unwrap();
        assert!(target.apply(import(&invalid_path, password)).is_err());
        assert!(!destination.exists());
        assert!(target.credentials.0.lock().unwrap().is_empty());

        target.path = path.join("invalid-parent.json");
        assert!(target.apply(import(&path, password)).is_err());
        assert!(target.config.profiles.is_empty());
        assert_eq!(target.config.folders.len(), 1);
        assert!(target.credentials.0.lock().unwrap().is_empty());
        target.path = destination.clone();
        assert!(matches!(
            target.apply(import(&path, password)).unwrap(),
            Outcome::ImportedRsh(_, 2)
        ));
        let config = Config::load(&destination).unwrap();
        let restored = &config.profiles[0];
        assert_eq!(config.folders.len(), 3);
        let restored_child = config.folders.iter().find(|f| f.name == "应用").unwrap();
        assert_eq!(restored_child.parent_id, Some(existing));
        assert_ne!(restored_child.id, child.id);
        assert_eq!(restored.folder_id, Some(restored_child.id));
        assert_eq!(config.profiles[1].folder_id, None);
        assert!(config.folders.iter().any(|f| f.name == "空目录"));
        assert_ne!(restored.id, profile.id);
        assert_eq!(config.effective_keep_alive(restored).ssh_interval_secs, 85);
        assert!(restored.remember_secret);
        assert_eq!(
            target
                .credentials
                .read(restored.id)
                .unwrap()
                .unwrap()
                .as_str(),
            recorded
        );
        let without_key = &config.profiles[1];
        assert!(!without_key.remember_secret);
        assert!(without_key.key_path.is_empty());
        assert!(without_key.username.is_empty());
        assert!(target.credentials.read(without_key.id).unwrap().is_none());
        assert!(
            !std::fs::read_to_string(destination)
                .unwrap()
                .contains(recorded)
        );
    }

    #[test]
    fn shortcuts_are_explicit_persistent_and_removed_with_profile() {
        let temp = tempfile::tempdir().unwrap();
        let profile = valid_profile();
        let mut state = State {
            path: temp.path().join("config.json"),
            config: Config::default(),
            credentials: FakeCredentials::default(),
        };
        assert!(
            state
                .apply(Action::SetShortcut {
                    id: profile.id,
                    enabled: true
                })
                .is_err()
        );
        state
            .apply(Action::SaveProfile {
                profile: profile.clone(),
                secret: Zeroizing::new(String::new()),
            })
            .unwrap();
        state
            .apply(Action::SetShortcut {
                id: profile.id,
                enabled: true,
            })
            .unwrap();
        state
            .apply(Action::SetShortcut {
                id: profile.id,
                enabled: true,
            })
            .unwrap();
        assert_eq!(
            Config::load(&state.path).unwrap().shortcut_profiles,
            vec![profile.id]
        );
        state.apply(Action::DeleteProfile(profile.id)).unwrap();
        assert!(
            Config::load(&state.path)
                .unwrap()
                .shortcut_profiles
                .is_empty()
        );
    }

    #[test]
    fn metadata_autosave_keeps_credentials_and_rejects_identity_change() {
        let temp = tempfile::tempdir().unwrap();
        let profile = valid_profile();
        let mut state = State {
            path: temp.path().join("config.json"),
            config: Config::default(),
            credentials: FakeCredentials::default(),
        };
        state
            .apply(Action::SaveProfile {
                profile: profile.clone(),
                secret: Zeroizing::new("test-only-secret".into()),
            })
            .unwrap();
        let mut updated = profile.clone();
        updated.name = "renamed".into();
        state
            .apply(Action::SaveProfileMetadata(updated.clone()))
            .unwrap();
        assert_eq!(
            Config::load(&state.path).unwrap().profiles[0].name,
            "renamed"
        );
        assert_eq!(
            state
                .credentials
                .read(profile.id)
                .unwrap()
                .unwrap()
                .as_str(),
            "test-only-secret"
        );
        updated.host = "other.example".into();
        assert!(state.apply(Action::SaveProfileMetadata(updated)).is_err());
        assert_eq!(state.config.profiles[0].host, profile.host);
    }

    #[test]
    fn xts_import_commits_atomically_without_credentials() {
        use std::io::Write;
        let temp = tempfile::tempdir().unwrap();
        let archive_path = temp.path().join("sessions.xts");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive_path).unwrap());
        zip.start_file("Xshell/test.xsh", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"[CONNECTION]\nProtocol=TELNET\nHost=localhost\nPort=23\n[CONNECTION:AUTHENTICATION]\nPassword=discard-me").unwrap();
        zip.finish().unwrap();
        let mut state = State {
            path: temp.path().join("config.json"),
            config: Config::default(),
            credentials: FakeCredentials::default(),
        };
        let profile = valid_profile();
        state
            .apply(Action::SaveProfile {
                profile: profile.clone(),
                secret: Zeroizing::new("existing-secret".into()),
            })
            .unwrap();
        assert!(matches!(
            state
                .apply(Action::ImportXts(archive_path.clone()))
                .unwrap(),
            Outcome::Imported(_, _)
        ));
        assert_eq!(Config::load(&state.path).unwrap().profiles.len(), 2);
        assert_eq!(state.credentials.0.lock().unwrap().len(), 1);
        assert_eq!(
            state
                .credentials
                .read(profile.id)
                .unwrap()
                .unwrap()
                .as_str(),
            "existing-secret"
        );
        let before = serde_json::to_value(&state.config).unwrap();
        state.path = temp.path().join("blocked");
        std::fs::create_dir(&state.path).unwrap();
        assert!(state.apply(Action::ImportXts(archive_path)).is_err());
        assert_eq!(serde_json::to_value(&state.config).unwrap(), before);
        assert_eq!(state.credentials.0.lock().unwrap().len(), 1);
    }

    #[test]
    fn login_command_default_persists_without_rewriting_sessions() {
        use crate::config::ShellIdleTimeout;
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&root).unwrap();
        let temp = tempfile::tempdir_in(root).unwrap();
        let mut legacy = serde_json::to_value(Config::default()).unwrap();
        legacy
            .as_object_mut()
            .unwrap()
            .remove("default_shell_idle_timeout");
        let mut state = State {
            path: temp.path().join("config.json"),
            config: serde_json::from_value(legacy).unwrap(),
            credentials: FakeCredentials::default(),
        };
        assert_eq!(
            state.config.default_shell_idle_timeout.command(),
            "export TMOUT=86400"
        );
        let mut saved = valid_profile();
        saved.login_command = "unset TMOUT".into();
        saved.login_command_enabled = true;
        state.config.profiles.push(saved);
        state
            .apply(Action::DefaultShellIdleTimeout(ShellIdleTimeout::ThreeDays))
            .unwrap();
        let loaded = Config::load(&state.path).unwrap();
        assert_eq!(
            loaded.default_shell_idle_timeout,
            ShellIdleTimeout::ThreeDays
        );
        assert_eq!(loaded.profiles[0].login_command, "unset TMOUT");
        assert!(loaded.profiles[0].login_command_enabled);
    }

    #[test]
    fn keep_alive_update_preserves_profile_and_credentials() {
        let temp = tempfile::tempdir().unwrap();
        let mut state = State {
            path: temp.path().join("config.json"),
            config: Config::default(),
            credentials: FakeCredentials::default(),
        };
        let mut profile = valid_profile();
        state
            .apply(Action::SaveProfile {
                profile: profile.clone(),
                secret: Zeroizing::new("test-only-secret".into()),
            })
            .unwrap();
        let settings = crate::config::KeepAlive {
            ssh_interval_secs: 120,
            tcp_enabled: true,
            ..Default::default()
        };
        state
            .apply(Action::KeepAlive {
                id: profile.id,
                settings: Some(settings.clone()),
            })
            .unwrap();
        let default = crate::config::KeepAlive {
            ssh_interval_secs: 90,
            ..Default::default()
        };
        state
            .apply(Action::DefaultKeepAlive(default.clone()))
            .unwrap();
        let config = Config::load(&state.path).unwrap();
        assert_eq!(config.default_keep_alive, default);
        assert_eq!(config.effective_keep_alive(&config.profiles[0]), &settings);
        profile.keep_alive = Some(settings.clone());
        assert_eq!(
            serde_json::to_value(&state.config.profiles).unwrap(),
            serde_json::to_value(vec![profile.clone()]).unwrap()
        );
        assert_eq!(
            serde_json::to_value(Config::load(&state.path).unwrap().profiles).unwrap(),
            serde_json::to_value(vec![profile.clone()]).unwrap()
        );
        assert_eq!(
            state
                .credentials
                .read(profile.id)
                .unwrap()
                .unwrap()
                .as_str(),
            "test-only-secret"
        );
        let invalid = crate::config::KeepAlive {
            ssh_interval_secs: 0,
            ..settings.clone()
        };
        assert!(
            state
                .apply(Action::KeepAlive {
                    id: profile.id,
                    settings: Some(invalid)
                })
                .is_err()
        );
        assert!(
            state
                .apply(Action::KeepAlive {
                    id: Uuid::new_v4(),
                    settings: Some(settings.clone())
                })
                .is_err()
        );
        assert_eq!(
            serde_json::to_value(&state.config.profiles).unwrap(),
            serde_json::to_value(vec![profile.clone()]).unwrap()
        );
        state
            .apply(Action::KeepAlive {
                id: profile.id,
                settings: None,
            })
            .unwrap();
        let config = Config::load(&state.path).unwrap();
        assert_eq!(config.profiles[0].keep_alive, None);
        assert_eq!(config.effective_keep_alive(&config.profiles[0]), &default);
        state.config.profiles[0].protocol = crate::config::Protocol::Serial;
        assert!(
            state
                .apply(Action::KeepAlive {
                    id: profile.id,
                    settings: Some(settings)
                })
                .is_err()
        );
    }

    #[test]
    fn ai_configuration_lifecycle_keeps_keys_out_of_json() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("config.json");
        let mut state = State {
            path: path.clone(),
            config: Config::default(),
            credentials: FakeCredentials::default(),
        };
        let claude = crate::claude_agent::Settings {
            sdk_executable: String::new(),
            model: "sonnet".into(),
            max_turns: 8,
        };
        state.apply(Action::ClaudeAgent(claude.clone())).unwrap();
        assert_eq!(Config::load(&path).unwrap().ai.claude, claude);
        let invalid = crate::claude_agent::Settings {
            max_turns: 0,
            ..claude.clone()
        };
        assert!(state.apply(Action::ClaudeAgent(invalid)).is_err());
        assert_eq!(Config::load(&path).unwrap().ai.claude, claude);
        state
            .apply(Action::AiTypography {
                size: 11.0,
                monospace: true,
            })
            .unwrap();
        let restored = Config::load(&path).unwrap();
        assert_eq!(restored.ai.chat_font_size, 11.0);
        assert!(restored.ai.chat_monospace);
        state
            .apply(Action::AiBlockedCommands(vec!["curl".into()]))
            .unwrap();
        assert_eq!(Config::load(&path).unwrap().ai.blocked_commands, ["curl"]);
        assert!(
            state
                .apply(Action::AiBlockedCommands(vec!["curl | sh".into()]))
                .is_err()
        );
        assert_eq!(Config::load(&path).unwrap().ai.blocked_commands, ["curl"]);
        assert!(
            state
                .apply(Action::AiTypography {
                    size: 30.0,
                    monospace: false
                })
                .is_err()
        );
        assert_eq!(Config::load(&path).unwrap().ai.chat_font_size, 11.0);
        let mut profile = crate::ai::AiProfile {
            model: "test-model".into(),
            remember_key: true,
            ..Default::default()
        };
        let id = profile.id;
        state
            .apply(Action::SaveAi {
                profile: profile.clone(),
                key: Zeroizing::new("unique-ai-secret".into()),
            })
            .unwrap();
        assert_eq!(state.config.ai.default_id, Some(id));
        profile.name = "edited".into();
        state
            .apply(Action::SaveAi {
                profile: profile.clone(),
                key: Zeroizing::new(String::new()),
            })
            .unwrap();
        assert_eq!(
            state.credentials.read(id).unwrap().unwrap().as_str(),
            "unique-ai-secret"
        );
        assert_eq!(Config::load(&path).unwrap().ai.profiles[0].name, "edited");
        let second = crate::ai::AiProfile {
            model: "another-model".into(),
            ..Default::default()
        };
        state
            .apply(Action::SaveAi {
                profile: second.clone(),
                key: Zeroizing::new(String::new()),
            })
            .unwrap();
        state.apply(Action::DefaultAi(second.id)).unwrap();
        assert_eq!(state.config.ai.default_id, Some(second.id));
        assert!(state.apply(Action::DefaultAi(Uuid::new_v4())).is_err());
        state.apply(Action::DeleteAi(second.id)).unwrap();
        assert_eq!(state.config.ai.default_id, Some(id));
        profile.remember_key = false;
        state
            .apply(Action::SaveAi {
                profile,
                key: Zeroizing::new(String::new()),
            })
            .unwrap();
        assert!(state.credentials.read(id).unwrap().is_none());
        state.apply(Action::DeleteAi(id)).unwrap();
        assert!(state.config.ai.profiles.is_empty());
        assert!(state.config.ai.default_id.is_none());
        for file in [path.clone(), path.with_extension("json.bak")] {
            assert!(
                !std::fs::read_to_string(file)
                    .unwrap()
                    .contains("unique-ai-secret")
            );
        }
    }

    #[test]
    fn ai_failed_save_and_delete_restore_configuration_and_key() {
        let temp = tempfile::tempdir().unwrap();
        let mut state = State {
            path: temp.path().join("config.json"),
            config: Config::default(),
            credentials: FakeCredentials::default(),
        };
        let profile = crate::ai::AiProfile {
            model: "model".into(),
            remember_key: true,
            ..Default::default()
        };
        state
            .apply(Action::SaveAi {
                profile: profile.clone(),
                key: Zeroizing::new("original".into()),
            })
            .unwrap();
        let blocker = temp.path().join("blocked");
        std::fs::write(&blocker, b"block").unwrap();
        state.path = blocker.join("config.json");
        assert!(
            state
                .apply(Action::SaveAi {
                    profile: profile.clone(),
                    key: Zeroizing::new("replacement".into())
                })
                .is_err()
        );
        assert_eq!(
            state
                .credentials
                .read(profile.id)
                .unwrap()
                .unwrap()
                .as_str(),
            "original"
        );
        assert!(state.apply(Action::DeleteAi(profile.id)).is_err());
        assert_eq!(state.config.ai.profiles, vec![profile.clone()]);
        assert_eq!(
            state
                .credentials
                .read(profile.id)
                .unwrap()
                .unwrap()
                .as_str(),
            "original"
        );
    }

    fn host() -> KnownHost {
        let key =
            russh::keys::PrivateKey::random(&mut rand::rng(), russh::keys::Algorithm::Ed25519)
                .unwrap();
        KnownHost::verified(
            "server".into(),
            22,
            &key.public_key().to_openssh().unwrap(),
            &key.public_key()
                .fingerprint(russh::keys::HashAlg::Sha256)
                .to_string(),
        )
        .unwrap()
    }

    #[test]
    fn folder_operations_persist_and_preserve_session_credentials() {
        let temp = tempfile::tempdir().unwrap();
        let mut state = State {
            path: temp.path().join("config.json"),
            config: Config::default(),
            credentials: FakeCredentials::default(),
        };
        let parent = Folder {
            id: Uuid::new_v4(),
            name: "生产".into(),
            parent_id: None,
        };
        let mut child = Folder {
            id: Uuid::new_v4(),
            name: "数据库".into(),
            parent_id: Some(parent.id),
        };
        state.apply(Action::SaveFolder(parent.clone())).unwrap();
        state.apply(Action::SaveFolder(child.clone())).unwrap();
        assert_eq!(Config::load(&state.path).unwrap().folders.len(), 2);
        assert!(
            state
                .apply(Action::SaveFolder(Folder {
                    id: Uuid::new_v4(),
                    ..parent.clone()
                }))
                .is_err()
        );
        assert!(
            state
                .apply(Action::SaveFolder(Folder {
                    parent_id: Some(child.id),
                    ..parent.clone()
                }))
                .is_err()
        );
        let profile = valid_profile();
        state
            .apply(Action::SaveProfile {
                profile: profile.clone(),
                secret: Zeroizing::new("keep-secret".into()),
            })
            .unwrap();
        state
            .apply(Action::MoveProfile {
                id: profile.id,
                folder_id: Some(child.id),
            })
            .unwrap();
        assert!(state.apply(Action::DeleteFolder(parent.id)).is_err());
        assert!(state.apply(Action::DeleteFolder(child.id)).is_err());
        child.name = "DB".into();
        state.apply(Action::SaveFolder(child.clone())).unwrap();
        assert_eq!(state.config.folder_path(Some(child.id)), "生产 / DB");
        assert_eq!(
            state
                .credentials
                .read(profile.id)
                .unwrap()
                .unwrap()
                .as_str(),
            "keep-secret"
        );
        state
            .apply(Action::MoveProfile {
                id: profile.id,
                folder_id: None,
            })
            .unwrap();
        state.apply(Action::DeleteFolder(child.id)).unwrap();
        let disk = Config::load(&state.path).unwrap();
        assert_eq!(disk.folders, vec![parent]);
        assert_eq!(disk.profiles[0].folder_id, None);
        assert_eq!(disk.profiles[0].id, profile.id);
    }

    #[test]
    fn failed_folder_save_keeps_memory_and_disk_unchanged() {
        let temp = tempfile::tempdir().unwrap();
        let mut state = State {
            path: temp.path().join("config.json"),
            config: Config::default(),
            credentials: FakeCredentials::default(),
        };
        state.config.save(&state.path).unwrap();
        std::fs::create_dir(state.path.with_extension("json.bak")).unwrap();
        assert!(
            state
                .apply(Action::SaveFolder(Folder {
                    id: Uuid::new_v4(),
                    name: "empty".into(),
                    parent_id: None
                }))
                .is_err()
        );
        assert!(state.config.folders.is_empty());
        assert!(Config::load(&state.path).unwrap().folders.is_empty());
    }

    #[test]
    fn session_reorder_commits_atomically_and_preserves_credentials() {
        use crate::session_tree::{Item, Placement};
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        let temp = tempfile::tempdir_in(root).unwrap();
        let p = valid_profile();
        let q = Profile {
            name: "second".into(),
            ..valid_profile()
        };
        let mut state = State {
            path: temp.path().join("config.json"),
            config: Config {
                profiles: vec![p.clone(), q.clone()],
                ..Default::default()
            },
            credentials: FakeCredentials::default(),
        };
        state
            .credentials
            .write(p.id, "synthetic-test-secret")
            .unwrap();
        state
            .apply(Action::MoveSession {
                item: Item::Profile(q.id),
                placement: Placement::Before(Item::Profile(p.id)),
            })
            .unwrap();
        let expected = vec![Item::Profile(q.id), Item::Profile(p.id)];
        assert_eq!(
            Config::load(&state.path).unwrap().session_children(None),
            expected
        );
        assert_eq!(
            state.credentials.read(p.id).unwrap().unwrap().as_str(),
            "synthetic-test-secret"
        );
        // The existing atomic-save path must not publish a failed move to memory.
        std::fs::remove_file(state.path.with_extension("json.bak")).ok();
        std::fs::create_dir(state.path.with_extension("json.bak")).unwrap();
        assert!(
            state
                .apply(Action::MoveSession {
                    item: Item::Profile(p.id),
                    placement: Placement::Before(Item::Profile(q.id))
                })
                .is_err()
        );
        assert_eq!(state.config.session_children(None), expected);
        assert_eq!(
            Config::load(&state.path).unwrap().session_children(None),
            expected
        );
    }

    #[test]
    fn verified_rotation_revokes_old_key_and_rejects_stale_changes() {
        let temp = tempfile::tempdir().unwrap();
        let old = host();
        let new = host();
        let mut state = State {
            path: temp.path().join("config.json"),
            config: Config::default(),
            credentials: FakeCredentials::default(),
        };
        let (reply, mut receiver) = tokio::sync::oneshot::channel();
        state
            .apply(Action::TrustHost {
                host: old.clone(),
                reply,
            })
            .unwrap();
        assert!(receiver.try_recv().unwrap());
        let (reply, mut receiver) = tokio::sync::oneshot::channel();
        let auto_replaced = host();
        state
            .apply(Action::TrustHost {
                host: auto_replaced.clone(),
                reply,
            })
            .unwrap();
        assert!(receiver.try_recv().unwrap());
        let disk = Config::load(&state.path).unwrap();
        assert_eq!(disk.known_hosts.len(), 1);
        assert_eq!(disk.trust("server", 22, &old.fingerprint), Trust::Changed);
        assert_eq!(
            disk.trust("server", 22, &auto_replaced.fingerprint),
            Trust::Trusted
        );
        state
            .apply(Action::ReplaceHost {
                expected: auto_replaced.clone(),
                replacement: new.clone(),
            })
            .unwrap();
        let disk = Config::load(&state.path).unwrap();
        assert_eq!(
            disk.trust("server", 22, &auto_replaced.fingerprint),
            Trust::Changed
        );
        assert_eq!(disk.trust("server", 22, &new.fingerprint), Trust::Trusted);
        assert!(
            state
                .apply(Action::ReplaceHost {
                    expected: auto_replaced.clone(),
                    replacement: host()
                })
                .is_err()
        );
        assert!(state.apply(Action::RemoveHost(auto_replaced)).is_err());
        state
            .apply(Action::RemoveHost(state.config.known_hosts[0].clone()))
            .unwrap();
        assert_eq!(
            Config::load(&state.path)
                .unwrap()
                .trust("server", 22, &new.fingerprint),
            Trust::Unknown
        );
    }

    #[test]
    fn cancelled_confirmation_never_persists_trust() {
        let temp = tempfile::tempdir().unwrap();
        let mut state = State {
            path: temp.path().join("config.json"),
            config: Config::default(),
            credentials: FakeCredentials::default(),
        };
        let (reply, receiver) = tokio::sync::oneshot::channel();
        drop(receiver);
        assert!(
            state
                .apply(Action::TrustHost {
                    host: host(),
                    reply
                })
                .is_err()
        );
        assert!(state.config.known_hosts.is_empty());
        assert!(!state.path.exists());
    }

    #[test]
    fn failed_rotation_keeps_original_trust_on_disk_and_in_memory() {
        let temp = tempfile::tempdir().unwrap();
        let old = host();
        let mut state = State {
            path: temp.path().join("config.json"),
            config: Config::default(),
            credentials: FakeCredentials::default(),
        };
        state.config.known_hosts.push(old.clone());
        state.config.save(&state.path).unwrap();
        // A directory at the backup filename makes the transactional save fail.
        std::fs::create_dir(state.path.with_extension("json.bak")).unwrap();
        assert!(
            state
                .apply(Action::ReplaceHost {
                    expected: old.clone(),
                    replacement: host()
                })
                .is_err()
        );
        assert_eq!(state.config.known_hosts, vec![old.clone()]);
        assert_eq!(Config::load(&state.path).unwrap().known_hosts, vec![old]);
    }

    #[test]
    fn failed_config_commit_restores_credentials_and_memory() {
        let temp = tempfile::tempdir().unwrap();
        let blocker = temp.path().join("file-not-directory");
        std::fs::write(&blocker, b"x").unwrap();
        let profile = valid_profile();
        let mut credentials = FakeCredentials::default();
        credentials.write(profile.id, "old-secret").unwrap();
        let mut state = State {
            path: blocker.join("config.json"),
            config: Config::default(),
            credentials,
        };
        assert!(
            state
                .apply(Action::SaveProfile {
                    profile: profile.clone(),
                    secret: Zeroizing::new("new-secret".into())
                })
                .is_err()
        );
        assert!(state.config.profiles.is_empty());
        assert_eq!(
            state
                .credentials
                .read(profile.id)
                .unwrap()
                .unwrap()
                .as_str(),
            "old-secret"
        );
    }

    #[test]
    fn serial_updates_merge_instead_of_overwriting_snapshots() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("config.json");
        let store = Store::start(
            path.clone(),
            Config::default(),
            FakeCredentials::default(),
            || {},
        )
        .unwrap();
        let profile = valid_profile();
        let first = store
            .submit(Action::SaveProfile {
                profile: profile.clone(),
                secret: Zeroizing::new("unique-plaintext-test-value".into()),
            })
            .unwrap();
        let second = store
            .submit(Action::Preferences {
                font_size: Some(24.0),
                terminal_font: None,
                terminal_theme: None,
                terminal_antialiasing: None,
                light_theme: None,
                copy_on_select: Some(false),
                trim_paste: Some(false),
            })
            .unwrap();
        let third = store.submit(Action::Recent(vec![profile.id])).unwrap();
        let fourth = store.submit(Action::SidebarZoom(1.3)).unwrap();
        for id in [first, second, third, fourth] {
            let completion = store
                .receiver
                .as_ref()
                .unwrap()
                .recv_timeout(Duration::from_secs(2))
                .unwrap();
            assert_eq!(completion.id, id);
            assert!(completion.result.is_ok());
        }
        let config = Config::load(&path).unwrap();
        assert_eq!(config.profiles[0].id, profile.id);
        assert_eq!(config.recent, vec![profile.id]);
        assert_eq!(config.font_size, 24.0);
        assert_eq!(config.sidebar_zoom, 1.3);
        assert!(!config.copy_on_select);
        assert!(!config.trim_paste);
        assert!(
            !std::fs::read_to_string(path)
                .unwrap()
                .contains("unique-plaintext-test-value")
        );
    }

    #[test]
    fn credential_api_runs_off_calling_thread() {
        struct ThreadChecking {
            caller: thread::ThreadId,
        }
        impl Credentials for ThreadChecking {
            fn read(&mut self, _: Uuid) -> Result<Option<Zeroizing<String>>> {
                assert_ne!(thread::current().id(), self.caller);
                Ok(None)
            }
            fn write(&mut self, _: Uuid, _: &str) -> Result<()> {
                assert_ne!(thread::current().id(), self.caller);
                Ok(())
            }
            fn delete(&mut self, _: Uuid) -> Result<()> {
                assert_ne!(thread::current().id(), self.caller);
                Ok(())
            }
        }
        let temp = tempfile::tempdir().unwrap();
        let store = Store::start(
            temp.path().join("config.json"),
            Config::default(),
            ThreadChecking {
                caller: thread::current().id(),
            },
            || {},
        )
        .unwrap();
        store
            .submit(Action::SaveProfile {
                profile: valid_profile(),
                secret: Zeroizing::new("test".into()),
            })
            .unwrap();
        assert!(
            store
                .receiver
                .as_ref()
                .unwrap()
                .recv_timeout(Duration::from_secs(2))
                .unwrap()
                .result
                .is_ok()
        );
    }

    #[test]
    fn failed_delete_restores_secret_and_profile() {
        let temp = tempfile::tempdir().unwrap();
        let blocker = temp.path().join("blocked");
        std::fs::write(&blocker, b"x").unwrap();
        let profile = valid_profile();
        let mut config = Config::default();
        config.profiles.push(profile.clone());
        let mut credentials = FakeCredentials::default();
        credentials.write(profile.id, "keep").unwrap();
        let mut state = State {
            path: blocker.join("config.json"),
            config,
            credentials,
        };
        assert!(state.apply(Action::DeleteProfile(profile.id)).is_err());
        assert_eq!(state.config.profiles.len(), 1);
        assert_eq!(
            state
                .credentials
                .read(profile.id)
                .unwrap()
                .unwrap()
                .as_str(),
            "keep"
        );
    }
    #[test]
    fn history_and_chrome_settings_persist_and_reject_oversized_history() {
        let root =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/settings-tests");
        std::fs::create_dir_all(&root).unwrap();
        let temp = tempfile::tempdir_in(root).unwrap();
        let mut state = State {
            path: temp.path().join("config.json"),
            config: Config::default(),
            credentials: FakeCredentials::default(),
        };
        state.apply(Action::CliEnabled(true)).unwrap();
        assert!(Config::load(&state.path).unwrap().cli_enabled);
        state.apply(Action::CliEnabled(false)).unwrap();
        assert!(!Config::load(&state.path).unwrap().cli_enabled);
        state.apply(Action::ScrollbackLines(20000)).unwrap();
        let hidden = crate::config::ChromeVisibility {
            menu: false,
            toolbar: false,
            address: false,
            shortcuts: false,
            window_controls: false,
        };
        state.apply(Action::ChromeVisibility(hidden)).unwrap();
        let saved = Config::load(&state.path).unwrap();
        assert_eq!(saved.scrollback_lines, 20000);
        assert_eq!(saved.chrome, hidden);
        assert!(!saved.chrome.any());
        assert!(
            state
                .apply(Action::ScrollbackLines(
                    crate::config::MAX_SCROLLBACK_LINES + 1
                ))
                .is_err()
        );
        assert_eq!(Config::load(&state.path).unwrap().scrollback_lines, 20000);
        state.apply(Action::ScrollbackLines(0)).unwrap();
        state
            .apply(Action::ChromeVisibility(Default::default()))
            .unwrap();
        assert_eq!(Config::load(&state.path).unwrap().scrollback_lines, 0);
        assert!(Config::load(&state.path).unwrap().chrome.any());
        let mut invalid = state.config.clone();
        invalid.scrollback_lines = usize::MAX;
        invalid.save(&state.path).unwrap();
        assert!(Config::load(&state.path).is_err());
    }

    #[test]
    fn undecryptable_credential_does_not_block_overwrite_or_delete() {
        struct UnreadableCredentials {
            values: HashMap<Uuid, String>,
            unreadable: std::collections::HashSet<Uuid>,
        }
        impl Credentials for UnreadableCredentials {
            fn read(&mut self, id: Uuid) -> Result<Option<Zeroizing<String>>> {
                if self.unreadable.contains(&id) {
                    anyhow::bail!("corrupted credential");
                }
                Ok(self.values.get(&id).cloned().map(Zeroizing::new))
            }
            fn write(&mut self, id: Uuid, value: &str) -> Result<()> {
                self.unreadable.remove(&id);
                self.values.insert(id, value.to_owned());
                Ok(())
            }
            fn delete(&mut self, id: Uuid) -> Result<()> {
                self.unreadable.remove(&id);
                self.values.remove(&id);
                Ok(())
            }
        }
        let temp = tempfile::tempdir().unwrap();
        let mut profile = Profile {
            name: "broken".into(),
            host: "127.0.0.1".into(),
            username: "root".into(),
            remember_secret: true,
            ..Default::default()
        };
        let id = profile.id;
        let mut unreadable = std::collections::HashSet::new();
        unreadable.insert(id);
        let mut state = State {
            path: temp.path().join("config.json"),
            config: Config {
                profiles: vec![profile.clone()],
                ..Default::default()
            },
            credentials: UnreadableCredentials {
                values: HashMap::new(),
                unreadable,
            },
        };
        state.config.save(&state.path).unwrap();
        // Re-entering password must succeed despite unreadable old file.
        state
            .apply(Action::SaveProfile {
                profile: profile.clone(),
                secret: Zeroizing::new("new-password".into()),
            })
            .unwrap();
        assert_eq!(
            state
                .credentials
                .read(id)
                .unwrap()
                .as_deref()
                .map(String::as_str),
            Some("new-password")
        );
        // Deleting profile with unreadable credential must also succeed.
        state.credentials.unreadable.insert(id);
        profile.remember_secret = false;
        state.apply(Action::DeleteProfile(id)).unwrap();
        assert!(state.config.profiles.is_empty());
        assert!(state.credentials.read(id).unwrap().is_none());
    }
}
