#[path = "agent_view.rs"]
mod agent_view;
#[path = "ai_settings.rs"]
mod ai_settings;
#[path = "encryption_view.rs"]
mod encryption_view;
#[path = "history_view.rs"]
mod history_view;
#[path = "jumpserver_view.rs"]
mod jumpserver_view;
#[path = "key_manager.rs"]
mod key_manager;
#[cfg(windows)]
#[path = "mcp_view.rs"]
mod mcp_view;
#[path = "session_tree.rs"]
mod session_tree;
#[path = "settings_view.rs"]
mod settings_view;
#[path = "shortcut_view.rs"]
mod shortcut_view;
#[path = "transfer_view.rs"]
mod transfer_view;
#[path = "update_view.rs"]
mod update_view;
use crate::i18n::tr;
use eframe::egui::{self, Color32, RichText};
use rshell_core::session_tree::Item as SessionDrag;
use rshell_core::{
    config::{
        AuthMethod, Config, Folder, KnownHost, Profile, Protocol, SerialFlowControl, SerialParity,
        ShellIdleTimeout,
    },
    ssh,
    store::{Action, Outcome, Store},
};
use rshell_terminal::Terminal;
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::oneshot;
use uuid::Uuid;
use zeroize::{Zeroize, Zeroizing};

pub(crate) fn shortcut_matches(
    binding: &rshell_core::config::KeyBinding,
    key: egui::Key,
    modifiers: egui::Modifiers,
) -> bool {
    binding.key == format!("{key:?}")
        && binding.ctrl == modifiers.ctrl
        && binding.alt == modifiers.alt
        && binding.shift == modifiers.shift
}

fn consume_menu_visibility_shortcut(ctx: &egui::Context) -> bool {
    ctx.input_mut(|input| {
        input.consume_key(egui::Modifiers::CTRL | egui::Modifiers::SHIFT, egui::Key::M)
    })
}

fn consume_shortcut(ctx: &egui::Context, binding: &rshell_core::config::KeyBinding) -> bool {
    let key = ctx.input(|input| {
        input.events.iter().find_map(|event| match event {
            egui::Event::Key {
                key,
                pressed: true,
                modifiers,
                ..
            } if shortcut_matches(binding, *key, *modifiers) => Some((*key, false)),
            egui::Event::Copy if shortcut_matches(binding, egui::Key::C, input.modifiers) => {
                Some((egui::Key::C, true))
            }
            egui::Event::Cut if shortcut_matches(binding, egui::Key::X, input.modifiers) => {
                Some((egui::Key::X, true))
            }
            egui::Event::Paste(_) if shortcut_matches(binding, egui::Key::V, input.modifiers) => {
                Some((egui::Key::V, true))
            }
            _ => None,
        })
    });
    key.is_some_and(|(key, clipboard_event)| {
        if clipboard_event {
            return true;
        }
        let mut modifiers = egui::Modifiers::NONE;
        if binding.ctrl {
            modifiers |= egui::Modifiers::CTRL;
        }
        if binding.alt {
            modifiers |= egui::Modifiers::ALT;
        }
        if binding.shift {
            modifiers |= egui::Modifiers::SHIFT;
        }
        ctx.input_mut(|input| input.consume_key(modifiers, key))
    })
}

fn folder_picker(
    ui: &mut egui::Ui,
    config: &Config,
    selected: &mut Option<Uuid>,
    salt: impl std::hash::Hash + std::fmt::Debug,
) {
    egui::ComboBox::from_id_salt(salt)
        .selected_text(tr(&config.folder_path(*selected)))
        .show_ui(ui, |ui| {
            ui.selectable_value(selected, None, tr("所有会话"));
            let mut folders: Vec<_> = config
                .folders
                .iter()
                .map(|f| (f.id, config.folder_path(Some(f.id))))
                .collect();
            folders.sort_by(|a, b| a.1.cmp(&b.1));
            for (id, path) in folders {
                ui.selectable_value(selected, Some(id), path);
            }
        });
}

fn profile_matches(config: &Config, profile: &Profile, filter: &str) -> bool {
    format!(
        "{} {} {}",
        profile.name,
        profile.endpoint(),
        config.folder_path(profile.folder_id)
    )
    .to_lowercase()
    .contains(filter)
}

fn folder_matches(config: &Config, id: Uuid, filter: &str) -> bool {
    filter.is_empty()
        || config.folder_path(Some(id)).to_lowercase().contains(filter)
        || config
            .profiles
            .iter()
            .any(|p| p.folder_id == Some(id) && profile_matches(config, p, filter))
        || config
            .folders
            .iter()
            .any(|f| f.parent_id == Some(id) && folder_matches(config, f.id, filter))
}

fn trailing_ipv4(text: &str) -> Option<(&str, &str)> {
    let trimmed = text.trim_end();
    let mut dot_count = 0usize;
    let mut start = trimmed.len();
    for (idx, ch) in trimmed.char_indices().rev() {
        if ch.is_ascii_digit() {
            start = idx;
        } else if ch == '.' {
            dot_count += 1;
            start = idx;
        } else {
            break;
        }
    }
    if dot_count != 3 || start >= trimmed.len() {
        return None;
    }
    let ip_candidate = &trimmed[start..];
    let octets: Vec<&str> = ip_candidate.split('.').collect();
    if octets.len() == 4
        && octets
            .iter()
            .all(|part| !part.is_empty() && part.len() <= 3 && part.parse::<u8>().is_ok())
    {
        Some((&trimmed[..start], ip_candidate))
    } else {
        None
    }
}

fn ipv4_short_tail(ip: &str) -> Option<String> {
    let (_, clean_ip) = trailing_ipv4(ip.trim())?;
    if clean_ip.len() != ip.trim().len() {
        return None;
    }
    let parts: Vec<&str> = clean_ip.split('.').collect();
    if parts.len() == 4 {
        Some(format!(".{}.{}", parts[2], parts[3]))
    } else {
        None
    }
}

fn split_name_and_tail_ip(name: &str, host: &str) -> (String, Option<String>) {
    if let Some((prefix, embedded_ip)) = trailing_ipv4(name) {
        let cleaned = prefix
            .trim_end_matches(|c: char| c.is_whitespace() || c == '-' || c == '_')
            .trim();
        if !cleaned.is_empty() {
            return (cleaned.to_owned(), ipv4_short_tail(embedded_ip));
        }
        return (name.to_owned(), None);
    }
    (name.to_owned(), ipv4_short_tail(host))
}

fn env_dot_color(name: &str, host: &str, dark: bool) -> Color32 {
    let lower = name.to_lowercase();
    if lower.contains("test")
        || lower.contains("测试")
        || lower.contains("uat")
        || lower.contains("dev")
    {
        if dark {
            Color32::from_rgb(245, 158, 11)
        } else {
            Color32::from_rgb(217, 119, 6)
        }
    } else if lower.contains("gray")
        || lower.contains("灰度")
        || lower.contains("pre")
        || lower.contains("预发")
    {
        if dark {
            Color32::from_rgb(168, 85, 247)
        } else {
            Color32::from_rgb(147, 51, 234)
        }
    } else if lower.contains("pro")
        || lower.contains("线上")
        || lower.contains("生产")
        || lower.contains("master")
        || lower.contains("核心")
    {
        if dark {
            Color32::from_rgb(244, 63, 94)
        } else {
            Color32::from_rgb(225, 29, 72)
        }
    } else if host.starts_with("127.") || host.eq_ignore_ascii_case("localhost") {
        if dark {
            Color32::from_rgb(52, 211, 153)
        } else {
            Color32::from_rgb(16, 185, 129)
        }
    } else if dark {
        Color32::from_rgb(56, 189, 248)
    } else {
        Color32::from_rgb(14, 165, 233)
    }
}

fn draw_quick_session_capsule(
    ui: &mut egui::Ui,
    profile: &Profile,
    is_live: bool,
    surface: &crate::ui_appearance::ModernSurface,
    dark: bool,
) -> egui::Response {
    let (title, tail_ip) = split_name_and_tail_ip(&profile.name, &profile.host);
    let text_color = ui.visuals().text_color();
    let mut name_job = egui::text::LayoutJob::simple_singleline(
        title,
        egui::TextStyle::Button.resolve(ui.style()),
        text_color,
    );
    name_job.wrap.max_width = 128.0;
    name_job.wrap.max_rows = 1;
    let name_galley = ui.fonts_mut(|f| f.layout_job(name_job));

    let tail_galley = tail_ip.map(|tail| {
        ui.fonts_mut(|f| {
            f.layout_no_wrap(
                tail,
                egui::FontId::monospace(egui::TextStyle::Small.resolve(ui.style()).size),
                ui.visuals().weak_text_color().gamma_multiply(0.82),
            )
        })
    });

    let tail_w = tail_galley.as_ref().map_or(0.0, |g| g.size().x + 5.0);
    let total_w = (18.0 + name_galley.size().x + tail_w + 8.0).ceil();
    let (rect, response) = ui.allocate_exact_size(egui::vec2(total_w, 22.0), egui::Sense::click());
    let fill = if response.hovered() {
        ui.visuals().widgets.hovered.weak_bg_fill
    } else if is_live {
        surface.pill_active_bg
    } else {
        surface.pill_bg
    };
    let stroke = if is_live {
        egui::Stroke::new(1.0, surface.accent.gamma_multiply(0.55))
    } else {
        surface.subtle_stroke
    };
    let painter = ui.painter_at(rect);
    painter.rect(
        rect,
        egui::CornerRadius::same(6),
        fill,
        stroke,
        egui::StrokeKind::Inside,
    );
    let dot_center = egui::pos2(rect.left() + 9.0, rect.center().y);
    let dot_color = if is_live {
        Color32::from_rgb(34, 197, 94)
    } else {
        env_dot_color(&profile.name, &profile.host, dark)
    };
    if is_live {
        painter.circle_filled(dot_center, 4.8, dot_color.gamma_multiply(0.22));
    }
    painter.circle_filled(dot_center, 2.7, dot_color);

    let name_x = rect.left() + 16.5;
    let name_y = rect.center().y - name_galley.size().y * 0.5;
    let name_right = name_x + name_galley.size().x;
    painter.galley(egui::pos2(name_x, name_y), name_galley, text_color);

    if let Some(tg) = tail_galley {
        painter.galley(
            egui::pos2(name_right + 4.5, rect.center().y - tg.size().y * 0.5),
            tg,
            ui.visuals().weak_text_color(),
        );
    }
    response
}

fn profile_semantic_icon(profile: &Profile) -> crate::composer_icons::Icon {
    use crate::composer_icons::Icon;
    let lower = profile.name.to_lowercase();
    if profile.tunnel_only
        || profile.protocol == Protocol::Serial
        || lower.contains("交换")
        || lower.contains("路由")
        || lower.contains("无线")
        || lower.contains("switch")
    {
        Icon::Network
    } else if profile.host.starts_with("127.") || profile.host.eq_ignore_ascii_case("localhost") {
        Icon::Terminal
    } else {
        Icon::Server
    }
}

fn session_row(
    ui: &mut egui::Ui,
    profile: &Profile,
    selected: bool,
    is_live: bool,
    zoom: f32,
    config: &Config,
) -> egui::Response {
    use crate::composer_icons::{Icon, image_sized, paint_color_badge};

    let dark = ui.visuals().dark_mode;
    let surface = crate::ui_appearance::modern_surface(config, dark);
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(
            ui.available_width(),
            surface.density.session_row_height * zoom,
        ),
        egui::Sense::click_and_drag(),
    );
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), &profile.name)
    });
    let painter = ui.painter_at(rect);
    let bg_rect = rect.shrink2(egui::vec2(1.0, 0.5));
    if selected || response.hovered() {
        painter.rect_filled(
            bg_rect,
            egui::CornerRadius::same(surface.corners.control),
            if selected {
                ui.visuals().selection.bg_fill
            } else {
                ui.visuals().widgets.hovered.weak_bg_fill
            },
        );
    }
    if selected {
        let bar = egui::Rect::from_center_size(
            egui::pos2(bg_rect.left() + 2.0, bg_rect.center().y),
            egui::vec2(2.5, (14.0 * zoom).min(bg_rect.height() - 4.0)),
        );
        painter.rect_filled(bar, 1.5, ui.visuals().widgets.active.bg_stroke.color);
    }

    if config.sidebar_icon_style == rshell_core::config::SidebarIconStyle::ColorBadge {
        let badge_size = 15.0 * zoom;
        paint_color_badge(
            ui,
            egui::Rect::from_center_size(
                egui::pos2(rect.left() + 14.0 * zoom, rect.center().y),
                egui::vec2(badge_size, badge_size),
            ),
            &profile.name,
            surface.corners.badge,
            'S',
        );
    } else {
        let icon = profile_semantic_icon(profile);
        let icon_color = if selected {
            ui.visuals().strong_text_color()
        } else if is_live {
            Color32::from_rgb(52, 211, 153)
        } else {
            ui.visuals().weak_text_color()
        };
        let icon_size = 13.5 * zoom;
        image_sized(icon, icon_size, icon_color).paint_at(
            ui,
            egui::Rect::from_center_size(
                egui::pos2(rect.left() + 14.0 * zoom, rect.center().y),
                egui::vec2(icon_size, icon_size),
            ),
        );
    }

    let show_host_sub = rect.width() >= 198.0 * zoom
        && !profile.host.is_empty()
        && !profile.name.contains(&profile.host);
    let host_galley = show_host_sub.then(|| {
        let mut h_job = egui::text::LayoutJob::simple_singleline(
            profile.host.clone(),
            egui::FontId::monospace(egui::TextStyle::Small.resolve(ui.style()).size),
            ui.visuals().weak_text_color().gamma_multiply(0.68),
        );
        h_job.wrap.max_width = (rect.width() * 0.36).clamp(42.0 * zoom, 92.0 * zoom);
        h_job.wrap.max_rows = 1;
        ui.fonts_mut(|f| f.layout_job(h_job))
    });

    let right_pad = if response.hovered() || response.dragged() {
        18.0 * zoom
    } else {
        6.0 * zoom
    };
    let host_reserve = host_galley
        .as_ref()
        .map_or(0.0, |g| g.size().x + 8.0 * zoom);
    let live_reserve = if is_live { 10.0 * zoom } else { 0.0 };

    let text_start = rect.left() + 27.0 * zoom;
    let ink = if selected {
        ui.visuals().strong_text_color()
    } else {
        ui.visuals().text_color()
    };
    let mut job = egui::text::LayoutJob::simple_singleline(
        profile.name.clone(),
        egui::TextStyle::Body.resolve(ui.style()),
        ink,
    );
    job.wrap.max_width =
        (rect.right() - right_pad - host_reserve - live_reserve - text_start).max(24.0);
    job.wrap.max_rows = 1;
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    let name_end_x = text_start + galley.size().x;
    painter.galley(
        egui::pos2(text_start, rect.center().y - galley.size().y * 0.5),
        galley,
        ink,
    );

    if is_live {
        painter.circle_filled(
            egui::pos2(name_end_x + 6.0 * zoom, rect.center().y),
            2.6 * zoom,
            Color32::from_rgb(34, 197, 94),
        );
    }

    if let Some(hg) = host_galley {
        painter.galley(
            egui::pos2(
                rect.right() - right_pad - hg.size().x,
                rect.center().y - hg.size().y * 0.5,
            ),
            hg,
            ui.visuals().weak_text_color(),
        );
    }

    if response.hovered() || response.dragged() {
        image_sized(
            Icon::GripVertical,
            11.5 * zoom,
            ui.visuals().weak_text_color(),
        )
        .paint_at(
            ui,
            egui::Rect::from_center_size(
                egui::pos2(rect.right() - 9.0 * zoom, rect.center().y),
                egui::vec2(11.5, 11.5) * zoom,
            ),
        );
    }
    response
}

pub struct HostPrompt {
    fingerprint: String,
    public_key: String,
    reply: oneshot::Sender<bool>,
}

struct SshAuthPrompt {
    retry: bool,
    name: String,
    instructions: String,
    prompts: Vec<(String, bool)>,
    answers: Vec<Zeroizing<String>>,
    revealed: Vec<bool>,
    selected_option: usize,
    reply: oneshot::Sender<Vec<Zeroizing<String>>>,
    needs_focus: bool,
}

struct PendingSshMfaCode {
    method: String,
    code: Zeroizing<String>,
}

impl SshAuthPrompt {
    fn new(
        name: String,
        instructions: String,
        prompts: Vec<(String, bool)>,
        reply: oneshot::Sender<Vec<Zeroizing<String>>>,
    ) -> Self {
        let count = prompts.len();
        let mut prompt = Self {
            retry: false,
            name,
            instructions,
            prompts,
            answers: vec![Zeroizing::new(String::new()); count],
            revealed: vec![false; count],
            selected_option: 0,
            reply,
            needs_focus: true,
        };
        if let SshAuthKind::KokoOption(options) = classify_ssh_auth(&prompt)
            && let Some(otp_index) = options
                .iter()
                .position(|option| is_koko_otp_method(&option.label))
        {
            prompt.selected_option = otp_index;
        }
        prompt
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct SshAuthOption {
    value: String,
    label: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum SshAuthKind {
    KokoOption(Vec<SshAuthOption>),
    KokoCode(String),
    Generic,
}

fn is_koko_otp_method(raw: &str) -> bool {
    matches!(raw.trim().to_ascii_lowercase().as_str(), "otp" | "totp")
}

fn is_koko_email_method(raw: &str) -> bool {
    raw.trim().eq_ignore_ascii_case("email")
}

fn is_koko_sms_method(raw: &str) -> bool {
    raw.trim().eq_ignore_ascii_case("sms")
}

fn parse_koko_mfa_options(label: &str) -> Vec<SshAuthOption> {
    let mut options = Vec::new();
    for raw_line in label.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line == "Option>" {
            continue;
        }
        let Some((number, rest)) = line.split_once('.') else {
            return Vec::new();
        };
        let value = number.trim();
        let name = rest.trim();
        if value.is_empty()
            || value.len() > 4
            || !value.bytes().all(|b| b.is_ascii_digit())
            || name.is_empty()
        {
            return Vec::new();
        }
        options.push(SshAuthOption {
            value: value.to_owned(),
            label: name.to_owned(),
        });
        if options.len() > 16 {
            return Vec::new();
        }
    }
    options
}

fn classify_ssh_auth(prompt: &SshAuthPrompt) -> SshAuthKind {
    match prompt.prompts.as_slice() {
        [(label, _)] => {
            let instructions = prompt.instructions.trim();
            let trimmed_label = label.trim();
            if instructions == "Please Select MFA Option" && trimmed_label.ends_with("Option>") {
                SshAuthKind::KokoOption(parse_koko_mfa_options(label))
            } else if instructions == "Please Enter MFA Code."
                && trimmed_label.starts_with('[')
                && trimmed_label.ends_with(" Code]:")
            {
                let method = trimmed_label
                    .strip_prefix('[')
                    .and_then(|s| s.strip_suffix(" Code]:"))
                    .unwrap_or("")
                    .trim()
                    .to_owned();
                SshAuthKind::KokoCode(method)
            } else {
                SshAuthKind::Generic
            }
        }
        _ => SshAuthKind::Generic,
    }
}

fn ssh_mfa_option_title(raw: &str) -> String {
    let trimmed = raw.trim();
    match trimmed.to_ascii_lowercase().as_str() {
        "otp" | "totp" => format!("{} ({trimmed})", tr("身份验证器")),
        "email" => format!("{} ({trimmed})", tr("邮件验证码")),
        "sms" => format!("{} ({trimmed})", tr("短信验证码")),
        _ => trimmed.to_owned(),
    }
}

fn ssh_mfa_select_notice(raw: &str) -> &'static str {
    if is_koko_otp_method(raw) {
        tr("默认使用身份验证器（OTP），输入 6 位数字后自动验证。")
    } else if is_koko_email_method(raw) {
        tr("选择邮件验证后将向绑定邮箱发送验证码，点击「发送邮件验证码」后请前往邮箱查收邮件。")
    } else if is_koko_sms_method(raw) {
        tr("选择短信验证后将向绑定手机发送验证码，点击「发送短信验证码」后请注意查收短信。")
    } else {
        tr("选择该验证方式后，请按服务端下一步提示完成二次验证。")
    }
}

fn ssh_mfa_code_notice(raw: &str) -> &'static str {
    if is_koko_otp_method(raw) {
        tr("请输入验证器 App 中的动态验证码，输满 6 位数字后自动验证。")
    } else if is_koko_email_method(raw) {
        tr("验证码已发送，请前往绑定邮箱查收邮件，并在下方输入邮件验证码。")
    } else if is_koko_sms_method(raw) {
        tr("验证码已发送，请查收手机短信，并在下方输入短信验证码。")
    } else {
        tr("请输入对应的二次验证码。")
    }
}

fn ssh_mfa_code_placeholder(raw: &str) -> &'static str {
    if is_koko_otp_method(raw) {
        tr("输入动态验证码")
    } else if is_koko_email_method(raw) {
        tr("输入邮件验证码")
    } else if is_koko_sms_method(raw) {
        tr("输入短信验证码")
    } else {
        tr("输入二次验证码")
    }
}

fn ssh_auth_text(text: &str) -> String {
    let mut chars = text.chars().filter(|c| {
        (*c == '\n' || !c.is_control())
            && !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
    });
    let mut display: String = chars.by_ref().take(2048).collect();
    if chars.next().is_some() {
        display.push('…');
    }
    display
}

pub struct Tab {
    jumpserver: Option<jumpserver_view::SessionRef>,
    pub local: bool,
    local_shell: rshell_core::local::Shell,
    remote_target: Option<(Profile, Option<jumpserver_view::SessionRef>)>,
    enter_requested: bool,
    retry_on_enter: bool,
    pub font_size_override: Option<f32>,
    pub id: Uuid,
    pub profile: Profile,
    title: String,
    pub terminal: Arc<Mutex<Terminal>>,
    pub render_snapshot: Option<Arc<rshell_terminal::Snapshot>>,
    pub connection: Option<ssh::Connection>,
    pub status: String,
    pub tunnel_statuses: Vec<String>,
    pub owns_tunnels: bool,
    pub connected: bool,
    pub finished: bool,
    pub size: (u16, u16),
    pub preedit: String,
    pub search: String,
    pub show_search: bool,
    pub search_position: Option<(i32, usize)>,
    pub pending_paste: Option<String>,
    pub focus: bool,
    pub pointer_in_terminal: bool,
    pub pending_bottom: bool,
    pub scroll_remainder: f32,
    host_prompt: Option<HostPrompt>,
    ssh_auth_prompt: Option<SshAuthPrompt>,
    ssh_auth_waiting: bool,
    ssh_auth_pending_code: Option<PendingSshMfaCode>,
    transfer: transfer_view::Browser,
    pub(crate) capture: history_view::TabCaptureTracker,
    #[cfg(test)]
    pub test_sent: Vec<ssh::Command>,
}

fn receive_ssh_auth_challenge(
    status: &mut String,
    ssh_auth_prompt: &mut Option<SshAuthPrompt>,
    ssh_auth_waiting: &mut bool,
    ssh_auth_pending_code: &mut Option<PendingSshMfaCode>,
    has_connection: bool,
    prompt: SshAuthPrompt,
) {
    if let Some(pending) = ssh_auth_pending_code.take()
        && !prompt.retry
        && let SshAuthKind::KokoCode(method) = classify_ssh_auth(&prompt)
        && method.eq_ignore_ascii_case(&pending.method)
    {
        *status = "等待服务器确认 SSH 认证".into();
        let _ = prompt.reply.send(vec![pending.code]);
        *ssh_auth_waiting = has_connection;
    } else {
        *ssh_auth_waiting = false;
        *status = "等待 SSH 交互式认证".into();
        *ssh_auth_prompt = Some(prompt);
    }
}

impl Tab {
    fn can_disconnect(&self) -> bool {
        !self.local && !self.finished && self.connection.is_some()
    }

    fn disconnect_label(&self) -> &'static str {
        if self.can_disconnect() && !self.connected {
            tr("取消连接")
        } else {
            tr("断开连接")
        }
    }

    fn connection_icon(&self, dark: bool) -> egui::Image<'static> {
        use crate::composer_icons::{Icon, image};
        let (icon, light_color, dark_color) = if self.connected {
            (
                Icon::Connected,
                Color32::from_rgb(0, 125, 64),
                Color32::from_rgb(74, 222, 128),
            )
        } else if self.finished {
            (
                Icon::Disconnected,
                Color32::from_rgb(196, 35, 48),
                Color32::from_rgb(255, 110, 115),
            )
        } else {
            (
                Icon::Connecting,
                Color32::from_gray(105),
                Color32::from_gray(170),
            )
        };
        image(icon, if dark { dark_color } else { light_color })
    }

    #[cfg(test)]
    fn receive_ssh_auth_challenge(
        &mut self,
        name: String,
        instructions: String,
        prompts: Vec<(String, bool)>,
        reply: oneshot::Sender<Vec<Zeroizing<String>>>,
    ) {
        receive_ssh_auth_challenge(
            &mut self.status,
            &mut self.ssh_auth_prompt,
            &mut self.ssh_auth_waiting,
            &mut self.ssh_auth_pending_code,
            self.connection.is_some(),
            SshAuthPrompt::new(name, instructions, prompts, reply),
        );
    }

    fn show_ssh_auth(&mut self, ctx: &egui::Context, font_size: f32) {
        if self.ssh_auth_prompt.is_none() && !self.ssh_auth_waiting {
            return;
        }
        let target = self.profile.endpoint();
        let username = self.profile.username.clone();
        let emit_screenshot = std::env::var_os("RSHELL_SCREENSHOT").is_some();
        let width = (ctx.content_rect().width() - 40.0).clamp(240.0, 440.0);
        let height = (ctx.content_rect().height() - 220.0).clamp(90.0, 340.0);

        if self.ssh_auth_prompt.is_none() {
            let status = if self.status.trim().is_empty() {
                tr("正在等待服务器响应…")
            } else {
                tr(&self.status)
            };
            let modal = egui::Modal::new(egui::Id::unique(("ssh_auth", self.id))).show(ctx, |ui| {
                settings_view::dialog_style(ui, font_size);
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 10.0);
                ui.set_width(width);
                ui.heading(tr("SSH 交互式认证"));
                egui::Frame::new()
                    .fill(ui.visuals().widgets.inactive.bg_fill)
                    .inner_margin(egui::Margin::symmetric(8, 3))
                    .corner_radius(10.0)
                    .show(ui, |ui| {
                        ui.small(&target);
                    });
                ui.separator();
                egui::Frame::group(ui.style())
                    .inner_margin(egui::Margin::symmetric(10, 10))
                    .corner_radius(6.0)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal_wrapped(|ui| {
                            ui.spinner();
                            ui.weak(status);
                        });
                    });
                ui.separator();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.button(tr("取消连接")).clicked()
                })
                .inner
            });
            if modal.inner
                || (modal.is_top_modal
                    && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)))
            {
                if let Some(connection) = &self.connection {
                    connection.disconnect();
                }
                self.ssh_auth_waiting = false;
                self.ssh_auth_pending_code = None;
            }
            return;
        }

        let Some(prompt) = &mut self.ssh_auth_prompt else {
            return;
        };
        // KoKo matches these responses literally and marks even the code as echoable.
        let kind = classify_ssh_auth(prompt);
        let koko_options = match &kind {
            SshAuthKind::KokoOption(options) if !options.is_empty() => Some(options.as_slice()),
            _ => None,
        };
        let koko_code_method = match &kind {
            SshAuthKind::KokoCode(method) => Some(method.as_str()),
            _ => None,
        };
        let normalize_answer =
            matches!(kind, SshAuthKind::KokoOption(_) | SshAuthKind::KokoCode(_));
        if let Some(options) = koko_options {
            prompt.selected_option = prompt.selected_option.min(options.len() - 1);
            if !is_koko_otp_method(&options[prompt.selected_option].label)
                && std::mem::take(&mut prompt.needs_focus)
            {
                ctx.memory_mut(|m| {
                    if let Some(focused) = m.focused() {
                        m.surrender_focus(focused);
                    }
                });
            }
        }

        let modal = egui::Modal::new(egui::Id::unique(("ssh_auth", self.id))).show(ctx, |ui| {
            settings_view::dialog_style(ui, font_size);
            ui.spacing_mut().item_spacing = egui::vec2(8.0, 10.0);
            ui.set_width(width);
            ui.heading(tr("SSH 交互式认证"));
            ui.horizontal_wrapped(|ui| {
                egui::Frame::new()
                    .fill(ui.visuals().widgets.inactive.bg_fill)
                    .inner_margin(egui::Margin::symmetric(8, 3))
                    .corner_radius(10.0)
                    .show(ui, |ui| {
                        ui.small(&target);
                    });
                let prompt_name = prompt.name.trim();
                if !prompt_name.is_empty() && prompt_name != username {
                    ui.weak(prompt_name);
                }
            });
            ui.separator();

            if prompt.retry {
                ui.colored_label(ui.visuals().warn_fg_color, tr("认证未通过，请重新验证。"));
            }
            let mut enter = false;
            let mut otp_inline_mode = false;
            let mut otp_changed = false;
            let mut combo_open = false;
            let mut submit_label = tr("继续");

            if let Some(options) = koko_options {
                ui.weak(tr("认证方式"));
                let previous = prompt.selected_option;
                let selected_label = ssh_mfa_option_title(&options[prompt.selected_option].label);
                let combo = egui::ComboBox::from_id_salt(("ssh_auth_mfa_method", self.id))
                    .width(ui.available_width())
                    .selected_text(selected_label)
                    .show_ui(ui, |ui| {
                        for (index, option) in options.iter().enumerate() {
                            let item = format!(
                                "{}. {}",
                                option.value,
                                ssh_mfa_option_title(&option.label)
                            );
                            ui.selectable_value(&mut prompt.selected_option, index, item);
                        }
                    });
                combo_open = combo.inner.is_some();
                if prompt.selected_option != previous {
                    if let Some(answer) = prompt.answers.first_mut() {
                        answer.zeroize();
                    }
                    if let Some(revealed) = prompt.revealed.first_mut() {
                        *revealed = false;
                    }
                    prompt.needs_focus = true;
                }

                let selected = &options[prompt.selected_option];
                otp_inline_mode = is_koko_otp_method(&selected.label);
                egui::Frame::group(ui.style())
                    .inner_margin(egui::Margin::symmetric(10, 8))
                    .corner_radius(6.0)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new(ssh_mfa_select_notice(&selected.label))
                                .small()
                                .color(ui.visuals().weak_text_color()),
                        );
                    });

                if otp_inline_mode {
                    submit_label = tr("验证并继续");
                    ui.weak(tr("验证码"));
                    if let (Some(answer), Some(revealed)) =
                        (prompt.answers.first_mut(), prompt.revealed.first_mut())
                    {
                        ui.horizontal(|ui| {
                            let reveal_width = 56.0;
                            let input_width =
                                (ui.available_width() - reveal_width - ui.spacing().item_spacing.x)
                                    .max(120.0);
                            let masked = !*revealed || emit_screenshot;
                            let mut input = egui::TextEdit::singleline(&mut **answer)
                                .id_salt(("koko_otp_inline", 0usize))
                                .password(masked)
                                .font(egui::TextStyle::Monospace)
                                .hint_text(ssh_mfa_code_placeholder(&selected.label))
                                .char_limit(1024)
                                .desired_width(input_width)
                                .min_size(egui::vec2(input_width, 32.0))
                                .align(egui::Align2::LEFT_CENTER)
                                .show(ui);
                            // egui records plaintext undo snapshots even for password inputs.
                            input.state.clear_undoer();
                            otp_changed = input.response.changed();
                            if std::mem::take(&mut prompt.needs_focus) {
                                input.response.request_focus();
                            }
                            if input.response.lost_focus()
                                && ui.input(|i| i.key_pressed(egui::Key::Enter))
                            {
                                if answer.trim().is_empty() {
                                    input.response.request_focus();
                                } else {
                                    enter = true;
                                }
                            }
                            let reveal_label = if *revealed && !emit_screenshot {
                                tr("隐藏")
                            } else {
                                tr("显示")
                            };
                            if ui
                                .add_enabled(
                                    !emit_screenshot,
                                    egui::Button::new(reveal_label)
                                        .min_size(egui::vec2(reveal_width, 32.0)),
                                )
                                .clicked()
                            {
                                *revealed = !*revealed;
                                input.response.request_focus();
                            }
                        });
                        settings_view::password_length(ui, answer);
                    }
                } else {
                    submit_label = if is_koko_email_method(&selected.label) {
                        tr("发送邮件验证码")
                    } else if is_koko_sms_method(&selected.label) {
                        tr("发送短信验证码")
                    } else {
                        tr("下一步")
                    };
                    if !combo_open && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                        enter = true;
                    }
                }
            } else if let Some(method) = koko_code_method {
                submit_label = tr("验证并继续");
                egui::Frame::group(ui.style())
                    .inner_margin(egui::Margin::symmetric(10, 8))
                    .corner_radius(6.0)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 4.0;
                            ui.strong(ssh_mfa_option_title(method));
                            ui.label(
                                RichText::new(ssh_mfa_code_notice(method))
                                    .small()
                                    .color(ui.visuals().weak_text_color()),
                            );
                        });
                    });
                ui.weak(tr("验证码"));
                if let (Some(answer), Some(revealed)) =
                    (prompt.answers.first_mut(), prompt.revealed.first_mut())
                {
                    ui.horizontal(|ui| {
                        let reveal_width = 56.0;
                        let input_width =
                            (ui.available_width() - reveal_width - ui.spacing().item_spacing.x)
                                .max(120.0);
                        let masked = !*revealed || emit_screenshot;
                        let mut input = egui::TextEdit::singleline(&mut **answer)
                            .id_salt(0usize)
                            .password(masked)
                            .font(egui::TextStyle::Monospace)
                            .hint_text(ssh_mfa_code_placeholder(method))
                            .char_limit(1024)
                            .desired_width(input_width)
                            .min_size(egui::vec2(input_width, 32.0))
                            .align(egui::Align2::LEFT_CENTER)
                            .show(ui);
                        // egui records plaintext undo snapshots even for password inputs.
                        input.state.clear_undoer();
                        otp_changed = is_koko_otp_method(method) && input.response.changed();
                        if std::mem::take(&mut prompt.needs_focus) {
                            input.response.request_focus();
                        }
                        if input.response.lost_focus()
                            && ui.input(|i| i.key_pressed(egui::Key::Enter))
                        {
                            if answer.trim().is_empty() {
                                input.response.request_focus();
                            } else {
                                enter = true;
                            }
                        }
                        let reveal_label = if *revealed && !emit_screenshot {
                            tr("隐藏")
                        } else {
                            tr("显示")
                        };
                        if ui
                            .add_enabled(
                                !emit_screenshot,
                                egui::Button::new(reveal_label)
                                    .min_size(egui::vec2(reveal_width, 32.0)),
                            )
                            .clicked()
                        {
                            *revealed = !*revealed;
                            input.response.request_focus();
                        }
                    });
                    settings_view::password_length(ui, answer);
                }
            } else {
                egui::ScrollArea::vertical()
                    .max_height(height)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 8.0;
                        if !prompt.instructions.is_empty() {
                            ui.add(egui::Label::new(&prompt.instructions).wrap());
                        }
                        for (index, (((label, echo), answer), revealed)) in prompt
                            .prompts
                            .iter()
                            .zip(&mut prompt.answers)
                            .zip(&mut prompt.revealed)
                            .enumerate()
                        {
                            ui.add(egui::Label::new(label).wrap());
                            let secret = !*echo;
                            ui.horizontal(|ui| {
                                let reveal_width = 56.0;
                                let input_width = if secret {
                                    (ui.available_width()
                                        - reveal_width
                                        - ui.spacing().item_spacing.x)
                                        .max(120.0)
                                } else {
                                    ui.available_width()
                                };
                                let masked = (secret && !*revealed) || emit_screenshot;
                                let mut edit = egui::TextEdit::singleline(&mut **answer)
                                    .id_salt(index)
                                    .password(masked)
                                    .char_limit(1024)
                                    .desired_width(input_width)
                                    .min_size(egui::vec2(input_width, 32.0))
                                    .align(egui::Align2::LEFT_CENTER);
                                if secret {
                                    edit = edit.font(egui::TextStyle::Monospace);
                                }
                                let mut input = edit.show(ui);
                                // egui records plaintext undo snapshots even for password inputs.
                                input.state.clear_undoer();
                                if index == 0 && std::mem::take(&mut prompt.needs_focus) {
                                    input.response.request_focus();
                                }
                                if input.response.lost_focus()
                                    && ui.input(|i| i.key_pressed(egui::Key::Enter))
                                {
                                    if normalize_answer && answer.trim().is_empty() {
                                        input.response.request_focus();
                                    } else {
                                        enter = true;
                                    }
                                }
                                if secret {
                                    let reveal_label = if *revealed && !emit_screenshot {
                                        tr("隐藏")
                                    } else {
                                        tr("显示")
                                    };
                                    if ui
                                        .add_enabled(
                                            !emit_screenshot,
                                            egui::Button::new(reveal_label)
                                                .min_size(egui::vec2(reveal_width, 32.0)),
                                        )
                                        .clicked()
                                    {
                                        *revealed = !*revealed;
                                        input.response.request_focus();
                                    }
                                }
                            });
                            if secret {
                                settings_view::password_length(ui, answer);
                            }
                        }
                    });
            }

            let auto_submit = otp_changed
                && prompt.answers.first().is_some_and(|answer| {
                    let code = answer.trim();
                    code.len() == 6 && code.bytes().all(|b| b.is_ascii_digit())
                });
            let can_submit = if koko_options.is_some() && !otp_inline_mode {
                true
            } else {
                !normalize_answer
                    || prompt
                        .answers
                        .first()
                        .is_some_and(|answer| !answer.trim().is_empty())
            };
            ui.separator();
            ui.horizontal(|ui| {
                if width >= 340.0 {
                    ui.weak(tr("Enter 提交 · Esc 取消"));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let accent = ui.visuals().widgets.active.bg_stroke.color;
                    let fg = crate::ui_appearance::text_on([accent.r(), accent.g(), accent.b()]);
                    let primary = egui::Button::new(RichText::new(submit_label).strong().color(fg))
                        .fill(accent)
                        .stroke(egui::Stroke::new(1.0, accent));
                    let submit = ui.add_enabled(can_submit, primary).clicked()
                        || (can_submit && (enter || auto_submit));
                    let cancel = ui.button(tr("取消连接")).clicked();
                    (submit, cancel, otp_inline_mode, combo_open)
                })
                .inner
            })
            .inner
        });

        let (submit, cancel, otp_inline_mode, combo_open) = modal.inner;
        if cancel
            || (!combo_open
                && modal.is_top_modal
                && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)))
        {
            if let Some(connection) = &self.connection {
                connection.disconnect();
            }
            self.ssh_auth_prompt = None;
            self.ssh_auth_waiting = false;
            self.ssh_auth_pending_code = None;
        } else if submit && let Some(mut prompt) = self.ssh_auth_prompt.take() {
            if let Some(options) = koko_options {
                if let Some(option) = options.get(prompt.selected_option) {
                    if otp_inline_mode {
                        let code = prompt
                            .answers
                            .first()
                            .map(|answer| answer.trim().to_owned())
                            .unwrap_or_default();
                        self.ssh_auth_pending_code = Some(PendingSshMfaCode {
                            method: option.label.clone(),
                            code: Zeroizing::new(code),
                        });
                    } else {
                        self.ssh_auth_pending_code = None;
                    }
                    if let Some(answer) = prompt.answers.first_mut() {
                        *answer = Zeroizing::new(option.value.clone());
                    }
                }
            } else {
                self.ssh_auth_pending_code = None;
                if normalize_answer && let Some(answer) = prompt.answers.first_mut() {
                    *answer = Zeroizing::new(answer.trim().to_owned());
                }
            }
            let _ = prompt.reply.send(prompt.answers);
            if self.connection.is_some() {
                self.ssh_auth_waiting = true;
            }
        }
    }

    fn command_ready(&self) -> bool {
        self.connected
            && !self.profile.tunnel_only
            && (self.local || self.profile.protocol == Protocol::Ssh)
    }
    fn shell_guidance(&self) -> &'static str {
        if !self.local {
            "远端系统与 Shell 尚未确认，先确认环境或标注命令适用前提。"
        } else if self.local_shell == rshell_core::local::Shell::Builtin {
            "本地使用 rubash 引擎的 Bash 兼容语法和 bash 代码块；不等同于 Linux 内核，外部命令是否安装需确认。ssh 命令通过 RShell 自身认证界面连接。"
        } else if self.local_shell == rshell_core::local::Shell::Bash {
            "本地使用 Bash 语法和 bash 代码块；Windows 上由 Git Bash 执行，不是 Linux 内核环境，不假定 systemd 或 Linux 软件包管理器可用。"
        } else if cfg!(windows) {
            "本地使用 PowerShell 语法和 powershell 代码块，不使用 CMD/bat 语法。"
        } else {
            "本地使用 zsh 语法和 zsh 代码块。"
        }
    }

    fn execution_identity(&self) -> String {
        if self.local {
            format!(
                "本地 {} · {} · 会话 {}（启动 Shell；手动切换后需重新确认）",
                self.local_shell.label(),
                self.title,
                self.id
            )
        } else {
            format!(
                "远端 SSH · {} · 会话 {}（Shell/权限未确认）",
                self.endpoint_label(),
                self.id
            )
        }
    }

    fn endpoint_label(&self) -> String {
        if let Some(reference) = &self.jumpserver {
            format!(
                "{}@{} ({}) · 经 JumpServer {}:{}",
                reference.account,
                reference.asset.name,
                reference.asset.address,
                reference.settings.ssh_host,
                reference.settings.ssh_port
            )
        } else {
            self.profile.endpoint()
        }
    }
    pub fn send(&mut self, cmd: ssh::Command) {
        if !self.connected || self.profile.tunnel_only {
            return;
        }
        #[cfg(test)]
        if self.connection.is_none() {
            self.test_sent.push(cmd);
            return;
        }
        if let Some(connection) = &self.connection
            && let Err(error) = connection.commands.try_send(cmd)
        {
            self.status = format!("发送失败，连接已停止：{error}");
            connection.disconnect();
            self.connected = false;
        }
    }
    pub fn input(&mut self, bytes: Vec<u8>) {
        if self.finished && !self.connected {
            if bytes == b"\r" {
                self.enter_requested = true;
            }
            return;
        }

        // Output parsing owns this lock too. Never delay keyboard delivery for it.
        self.pending_bottom = true;
        if let Ok(mut terminal) = self.terminal.try_lock() {
            terminal.bottom();
            self.pending_bottom = false;
        }
        self.observe_input_before_send(&bytes);
        self.send(ssh::Command::Input(bytes));
    }
}

fn connection_diagnostic(terminal: &mut Terminal, message: &str) {
    let text: String = rshell_core::cmd_history::redact_output(message)
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if terminal.cursor_line_snapshot().cursor_col != 0 {
        terminal.feed(b"\r\n");
    }
    terminal.feed(format!("[RShell] {text}\r\n").as_bytes());
}

struct TerminalAdapter {
    terminal: Arc<Mutex<Terminal>>,
    ctx: egui::Context,
}
impl ssh::Terminal for TerminalAdapter {
    fn diagnostic(&mut self, message: &str) {
        connection_diagnostic(&mut self.terminal.lock().unwrap(), message);
        self.ctx.request_repaint();
    }

    fn output(&mut self, data: &[u8]) -> Vec<u8> {
        let mut replies = Vec::new();
        for chunk in data.chunks(8192) {
            replies.extend(self.terminal.lock().unwrap().feed(chunk));
        }
        self.ctx.request_repaint_after(Duration::from_millis(16));
        replies
    }
    fn resize(&mut self, cols: u16, rows: u16) {
        self.terminal.lock().unwrap().resize(cols, rows);
        self.ctx.request_repaint();
    }
}

#[derive(Clone)]
struct FolderDraft {
    original: Folder,
    value: Folder,
}

impl FolderDraft {
    fn new(value: Folder) -> Self {
        Self {
            original: value.clone(),
            value,
        }
    }
}

struct Editor {
    original: Profile,
    secret_edited: bool,
    tunnel_settings: bool,
    show_secret: bool,
    focus_secret: bool,
    picker: Option<std::sync::mpsc::Receiver<Option<PathBuf>>>,
    serial_ports: Vec<String>,
    port_scan: Option<std::sync::mpsc::Receiver<Result<Vec<String>, String>>>,
    port_error: String,
    generation: Uuid,
    loading: bool,
    connect_after_load: bool,
    reconnect_tab: Option<Uuid>,
    profile: Profile,
    secret: String,
    loaded_identity: Option<(String, u16, String, AuthMethod, String)>,
}
impl Editor {
    fn new(profile: Profile) -> Self {
        Self {
            original: profile.clone(),
            secret_edited: false,
            tunnel_settings: false,
            serial_ports: vec![],
            port_scan: None,
            port_error: String::new(),
            show_secret: false,
            focus_secret: !profile.host.is_empty(),
            picker: None,
            generation: Uuid::new_v4(),
            loading: false,
            connect_after_load: false,
            reconnect_tab: None,
            profile,
            secret: String::new(),
            loaded_identity: None,
        }
    }
    fn accept_secret(&mut self, secret: Option<Zeroizing<String>>) -> bool {
        self.loading = false;
        if let Some(secret) = secret {
            self.secret = secret.to_string();
            self.loaded_identity = Some(self.identity());
            self.connect_after_load && self.profile.validate().is_ok()
        } else {
            false
        }
    }
    fn enter_action(&self) -> i32 {
        if self.profile.remember_secret { 2 } else { 3 }
    }
    fn identity(&self) -> (String, u16, String, AuthMethod, String) {
        (
            self.profile.host.clone(),
            self.profile.port,
            self.profile.username.clone(),
            self.profile.auth.clone(),
            self.profile.key_path.clone(),
        )
    }
}
impl Drop for Editor {
    fn drop(&mut self) {
        self.secret.zeroize();
    }
}

#[derive(Clone, Copy)]
enum CloseTabs {
    Current,
    Local,
    Disconnected,
    Others,
    All,
}

fn close_tabs(tabs: &mut Vec<Tab>, active: &mut usize, target: usize, mode: CloseTabs) {
    if target >= tabs.len() {
        return;
    }
    let selected = tabs.get(*active).map(|tab| tab.id);
    let mut index = 0;
    tabs.retain(|tab| {
        let remove = match mode {
            CloseTabs::Current => index == target,
            CloseTabs::Local => tab.local,
            CloseTabs::Disconnected => !tab.local && tab.finished && !tab.connected,
            CloseTabs::Others => index != target,
            CloseTabs::All => true,
        };
        index += 1;
        !remove
    });
    *active = tabs
        .iter()
        .position(|tab| Some(tab.id) == selected)
        .unwrap_or(target.min(tabs.len().saturating_sub(1)));
    if let Some(tab) = tabs.get_mut(*active) {
        tab.focus = true;
    }
}

fn close_startup_local_tab(tabs: &mut Vec<Tab>, active: &mut usize, id: Uuid) {
    if let Some(index) = tabs.iter().position(|tab| tab.id == id) {
        close_tabs(tabs, active, index, CloseTabs::Current);
    }
}

fn adjacent_tab(active: usize, count: usize, direction: isize) -> usize {
    if count == 0 {
        0
    } else {
        (active as isize + direction).rem_euclid(count as isize) as usize
    }
}

enum TabAction {
    New,
    Duplicate,
    Channel,
    ClearScreen,
    Close(CloseTabs),
    Rename,
}

fn sidebar_zoom_steps(events: &[egui::Event]) -> f32 {
    events
        .iter()
        .filter_map(|event| {
            if let egui::Event::MouseWheel {
                unit,
                delta,
                modifiers,
                ..
            } = event
                && modifiers.ctrl
            {
                Some(
                    delta.y
                        * match unit {
                            egui::MouseWheelUnit::Point => 1.0 / 50.0,
                            egui::MouseWheelUnit::Line => 1.0,
                            egui::MouseWheelUnit::Page => 3.0,
                        },
                )
            } else {
                None
            }
        })
        .sum()
}

fn restore_terminal_focus_after_dialog(
    was_blocked: &mut bool,
    blocked: bool,
    tab: Option<&mut Tab>,
) {
    if *was_blocked
        && !blocked
        && let Some(tab) = tab
    {
        tab.focus = true;
    }
    *was_blocked = blocked;
}

fn clear_selection_on_primary_click(ctx: &egui::Context, tab: Option<&mut Tab>) {
    if ctx.input(|input| input.pointer.button_pressed(egui::PointerButton::Primary))
        && let Some(tab) = tab
    {
        tab.terminal.lock().unwrap().clear_selection();
    }
}

// Fixed-height navigation rows use one compact step below the body text.
fn navigation_size(config: &Config) -> f32 {
    (config.ui_font_size - 1.0).clamp(10.0, 16.0)
}

fn apply_ui_appearance(ctx: &egui::Context, config: &Config) {
    ctx.set_zoom_factor(config.ui_zoom);
    ctx.all_styles_mut(|style| {
        style.text_styles.insert(
            egui::TextStyle::Body,
            egui::FontId::proportional(config.ui_font_size),
        );
        style.text_styles.insert(
            egui::TextStyle::Button,
            egui::FontId::proportional(config.ui_font_size),
        );
        style.text_styles.insert(
            egui::TextStyle::Monospace,
            egui::FontId::monospace((config.ui_font_size - 0.5).max(10.0)),
        );
        style.text_styles.insert(
            egui::TextStyle::Heading,
            egui::FontId::proportional(config.ui_font_size + 5.0),
        );
        style.text_styles.insert(
            egui::TextStyle::Small,
            egui::FontId::proportional((config.ui_font_size - 1.5).max(10.0)),
        );
    });
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ComponentViewMode {
    Default,
    Quick,
    Focus,
}

impl ComponentViewMode {
    pub const ALL: [Self; 3] = [Self::Default, Self::Quick, Self::Focus];

    pub fn label(self) -> &'static str {
        match self {
            Self::Default => tr("默认"),
            Self::Quick => tr("快捷"),
            Self::Focus => tr("专注"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum TerminalLayout {
    #[default]
    Single,
    Columns,
    Rows,
    Grid,
}

pub struct App {
    #[cfg(windows)]
    mcp: mcp_view::State,
    cmd_history: history_view::State,
    jumpserver: jumpserver_view::State,
    session_file_picker: Option<std::sync::mpsc::Receiver<Option<SessionFilePick>>>,
    session_file_password: Option<SessionFilePassword>,
    import_open: bool,
    import_path: String,
    import_result: String,
    import_picker: Option<std::sync::mpsc::Receiver<Option<PathBuf>>>,
    rename: Option<(Uuid, String)>,
    host_editor: Option<HostEditor>,
    keys: key_manager::KeyManager,
    config: Config,
    #[cfg(windows)]
    native_chrome: Option<(bool, crate::ui_appearance::Colors)>,
    path: PathBuf,
    runtime: tokio::runtime::Runtime,
    tabs: Vec<Tab>,
    terminal_layout: TerminalLayout,
    dock: crate::dock_layout::DockWorkspace,
    dock_collapse_candidate: Option<(crate::dock_layout::DockItem, crate::dock_layout::EdgeSide)>,
    dock_tab_scroll: std::collections::HashMap<Uuid, f32>,
    dock_tab_overflow: std::collections::HashMap<Uuid, bool>,
    dock_last_active: std::collections::HashMap<Uuid, crate::dock_layout::DockItem>,
    startup_local_tab: Option<Uuid>,
    active: usize,
    shortcut_offset: f32,
    shortcut_manager: bool,
    shortcut_selection: Option<Uuid>,
    filter: String,
    session_search: session_tree::Search,
    sessions_zoom: f32,
    show_sessions: bool,
    folder_editor: Option<FolderDraft>,
    editor: Option<Editor>,
    message: String,
    delete: Option<Uuid>,
    settings: bool,
    settings_page: settings_view::SettingsPage,
    shortcut_capture: Option<usize>,
    scrollback_draft: Option<usize>,
    keep_alive_draft: Option<(Option<Uuid>, bool, rshell_core::config::KeepAlive)>,
    show_ai_chat: bool,
    ai_draft: String,
    ai_messages: Vec<rshell_core::ai::ChatMessage>,
    ai_history: rshell_core::ai::ChatHistory,
    ai_history_loaded: bool,
    ai_thread_id: Option<Uuid>,
    ai_show_history: bool,
    ai_selected_connection: Option<Uuid>,
    ai_command_mode: bool,
    agent_mode: bool,
    agent_execute: bool,
    agent_context: bool,
    agent_context_preview: bool,
    agent: Option<agent_view::Run>,
    claude_draft: Option<rshell_core::claude_agent::Settings>,
    ai_maximized: bool,
    ai_export: Option<std::sync::mpsc::Receiver<Result<Option<std::path::PathBuf>, String>>>,
    ai_notice: String,
    ai_settings_filter: String,
    ai_blocklist_draft: Option<String>,
    ai_request: Option<std::sync::mpsc::Receiver<Result<String, String>>>,
    ai_request_abort: Option<tokio::task::AbortHandle>,
    ai_error: String,
    ai_generation: Uuid,
    ai_command: Option<ai_settings::AiCommand>,
    ai_editor: Option<ai_settings::AiEditor>,
    ai_delete: Option<Uuid>,
    smoke: bool,
    started: Instant,
    screenshot_requested: bool,
    store: Store,
    pending: HashMap<Uuid, Pending>,
    close_when_idle: bool,
    exit_approved: bool,
    confirm_exit_open: bool,
    pending_close: Option<(Uuid, CloseTabs)>,
    pending_disconnect: Option<Uuid>,
    terminal_focus_blocked: bool,
    updates: update_view::UpdateState,
    cli_skill: settings_view::CliSkillState,
    encryption: encryption_view::EncryptionUiState,
}

struct HostEditor {
    original: KnownHost,
    public_key: String,
    fingerprint: String,
    verified: bool,
    error: String,
}

enum Pending {
    JumpToken(Uuid),
    Import,
    SessionFile,
    ImportEncryptedSessionFile(PathBuf),
    SaveProfile {
        editor: Box<Editor>,
        connect: bool,
    },
    ReadSecret {
        generation: Uuid,
    },
    AiSave(Box<ai_settings::AiEditor>),
    AiUpdate,
    SettingsUpdate,
    AgentKey {
        generation: Uuid,
        request: Box<agent_view::Request>,
    },
    AiKey {
        profile: rshell_core::ai::AiProfile,
        generation: Uuid,
        prompt: rshell_core::ai::ChatMessage,
    },
    AiHistoryLoad,
    AiHistorySave,
    Host,
    Delete,
    Update,
    HostEdit(Box<HostEditor>),
    Folder(FolderDraft),
    VaultStatusQuery,
    VaultUnlockGate,
    VaultPasswordModal,
    VaultSwitchDpapi,
    VaultUsbDisks,
    VaultUsbProvision,
    VaultExportRkm,
    VaultImportRkm,
    VaultHotplugPoll,
    VaultLock,
}

enum SessionFilePick {
    Import(PathBuf),
    InvalidImport(String),
    ExportRsh(PathBuf),
    ExportXts(PathBuf),
}

struct SessionFilePassword {
    path: PathBuf,
    export: bool,
    password: Zeroizing<String>,
    confirmation: Zeroizing<String>,
    error: Option<String>,
    needs_focus: bool,
}

impl SessionFilePassword {
    fn new(path: PathBuf, export: bool, error: Option<String>) -> Self {
        Self {
            path,
            export,
            password: Zeroizing::new(String::new()),
            confirmation: Zeroizing::new(String::new()),
            error,
            needs_focus: true,
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        // Cancel blocking ConPTY workers before the Tokio runtime waits for them.
        self.tabs.clear();
    }
}

impl App {
    fn session_file_busy(&self) -> bool {
        self.pending.values().any(|pending| {
            matches!(
                pending,
                Pending::SessionFile | Pending::ImportEncryptedSessionFile(_)
            )
        })
    }

    fn choose_session_file(&mut self, ctx: &egui::Context, export: Option<bool>) {
        if self.session_file_picker.is_some()
            || self.session_file_password.is_some()
            || self.session_file_busy()
        {
            return;
        }
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        let notify = ctx.clone();
        std::thread::spawn(move || {
            let selected = match export {
                Some(true) => rfd::FileDialog::new()
                    .set_title("导出全部 SSH/Telnet 会话")
                    .add_filter("Xshell 导出", &["xts"])
                    .set_file_name("sessions.xts")
                    .save_file()
                    .map(SessionFilePick::ExportXts),
                Some(false) => rfd::FileDialog::new()
                    .set_title("导出全部 RShell 会话")
                    .add_filter("RShell 会话", &["rsh"])
                    .set_file_name("sessions.rsh")
                    .save_file()
                    .map(SessionFilePick::ExportRsh),
                None => rfd::FileDialog::new()
                    .set_title("导入 RShell 会话")
                    .add_filter("RShell 会话", &["rsh"])
                    .pick_file()
                    .map(|path| match rshell_core::rsh::check_encrypted_file(&path) {
                        Ok(()) => SessionFilePick::Import(path),
                        Err(error) => SessionFilePick::InvalidImport(error.to_string()),
                    }),
            };
            let _ = tx.send(selected);
            notify.request_repaint();
        });
        self.session_file_picker = Some(rx);
    }

    fn poll_session_file_picker(&mut self) {
        let Some(receiver) = &self.session_file_picker else {
            return;
        };
        match receiver.try_recv() {
            Ok(pick) => {
                self.session_file_picker = None;
                if let Some(pick) = pick {
                    match pick {
                        SessionFilePick::InvalidImport(error) => self.message = error,
                        SessionFilePick::Import(path) => {
                            self.session_file_password =
                                Some(SessionFilePassword::new(path, false, None));
                        }
                        SessionFilePick::ExportRsh(path) => {
                            self.session_file_password =
                                Some(SessionFilePassword::new(path, true, None));
                        }
                        SessionFilePick::ExportXts(path) => {
                            self.submit(Action::ExportXts { path }, Pending::SessionFile);
                        }
                    }
                }
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => self.session_file_picker = None,
            Err(std::sync::mpsc::TryRecvError::Empty) => {}
        }
    }

    fn session_file_password_dialog(&mut self, ctx: &egui::Context) {
        let Some(dialog) = &mut self.session_file_password else {
            return;
        };
        let config_snapshot = self.config.clone();
        let dark = !config_snapshot.light_theme;
        let modal = egui::Modal::new(egui::Id::unique("session_file_master_password"))
            .frame(settings_view::modern_window_frame(ctx, &config_snapshot))
            .show(ctx, |ui| {
                settings_view::dialog_style(ui, config_snapshot.ui_font_size);
                ui.set_width((ctx.content_rect().width() - 40.0).clamp(160.0, 380.0));
                if dialog.export {
                    ui.heading(tr("设置导出主密码"));
                    ui.label(tr(
                        "导出文件包含目录、会话配置和已保存的 SSH 密码。导入时需要此主密码。",
                    ));
                    ui.weak(tr("至少 8 个字符，最多 1024 字节。"));
                } else {
                    ui.heading(tr("输入导出时设置的主密码"));
                }
                if let Some(error) = &dialog.error {
                    ui.colored_label(ui.visuals().error_fg_color, tr(error));
                }
                settings_view::settings_card(ui, &config_snapshot, |ui| {
                    let mut input = egui::TextEdit::singleline(&mut *dialog.password)
                        .password(true)
                        .hint_text(tr("主密码"))
                        .char_limit(1024)
                        .desired_width(f32::INFINITY)
                        .show(ui);
                    input.state.clear_undoer();
                    settings_view::password_length(ui, &dialog.password);
                    if std::mem::take(&mut dialog.needs_focus) {
                        input.response.request_focus();
                    }
                    if dialog.export {
                        let mut confirmation =
                            egui::TextEdit::singleline(&mut *dialog.confirmation)
                                .password(true)
                                .hint_text(tr("再次输入主密码"))
                                .char_limit(1024)
                                .desired_width(f32::INFINITY)
                                .show(ui);
                        confirmation.state.clear_undoer();
                        settings_view::password_length(ui, &dialog.confirmation);
                        if !dialog.confirmation.is_empty() && dialog.password != dialog.confirmation
                        {
                            ui.colored_label(
                                ui.visuals().error_fg_color,
                                tr("两次输入的主密码不同"),
                            );
                        }
                    }
                });
                let ready = rshell_core::rsh::valid_master_password(&dialog.password)
                    && (!dialog.export || dialog.password == dialog.confirmation);
                ui.separator();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let label = if dialog.export {
                        tr("导出")
                    } else {
                        tr("导入")
                    };
                    let primary = settings_view::primary_button(&config_snapshot, dark, label);
                    let submit = ui.add_enabled(ready, primary).clicked();
                    let cancel = ui.button(tr("取消")).clicked();
                    (submit, cancel)
                })
                .inner
            });
        let (submit, cancel) = modal.inner;
        if cancel || modal.should_close() {
            self.session_file_password = None;
        } else if submit {
            let SessionFilePassword {
                path,
                export,
                password,
                ..
            } = self.session_file_password.take().unwrap();
            if export {
                self.submit(Action::ExportRsh { path, password }, Pending::SessionFile);
            } else {
                self.submit(
                    Action::ImportRsh {
                        path: path.clone(),
                        password,
                    },
                    Pending::ImportEncryptedSessionFile(path),
                );
            }
        }
    }
    fn new_profile(&self) -> Profile {
        Profile {
            remember_secret: self.config.session_options.remember_secret_by_default,
            ..Default::default()
        }
    }

    fn request_close_tabs(&mut self, target: usize, mode: CloseTabs) {
        if target >= self.tabs.len() {
            return;
        }
        let needs_confirmation = self.tabs.iter().enumerate().any(|(index, tab)| {
            let selected = match mode {
                CloseTabs::Current => index == target,
                CloseTabs::Local => tab.local,
                CloseTabs::Disconnected => !tab.local && tab.finished && !tab.connected,
                CloseTabs::Others => index != target,
                CloseTabs::All => true,
            };
            selected && tab.connected && !tab.local
        });
        if needs_confirmation && self.config.session_options.confirm_disconnect {
            self.pending_close = Some((self.tabs[target].id, mode));
        } else {
            close_tabs(&mut self.tabs, &mut self.active, target, mode);
        }
    }

    fn session_confirmations(&mut self, ctx: &egui::Context) {
        let dark = !self.config.light_theme;
        if self.confirm_exit_open {
            egui::Modal::new(egui::Id::unique("confirm_exit"))
                .frame(settings_view::modern_window_frame(ctx, &self.config))
                .show(ctx, |ui| {
                    settings_view::dialog_style(ui, self.config.ui_font_size);
                    ui.set_width(340.0);
                    ui.label(
                        RichText::new(tr("退出 RShell？"))
                            .size(self.config.ui_font_size + 4.0)
                            .strong(),
                    );
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(tr("正在运行的会话将断开连接。"))
                            .size(self.config.ui_font_size)
                            .weak(),
                    );
                    ui.add_space(16.0);
                    ui.separator();
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        let primary =
                            settings_view::primary_button(&self.config, dark, tr("断开并退出"));
                        if ui.add_sized([116.0, 34.0], primary).clicked() {
                            self.confirm_exit_open = false;
                            self.exit_approved = true;
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        if ui
                            .add_sized([80.0, 34.0], egui::Button::new(tr("取消")))
                            .clicked()
                        {
                            self.confirm_exit_open = false;
                        }
                    });
                });
        }
        if let Some((target_id, mode)) = self.pending_close {
            egui::Modal::new(egui::Id::unique("confirm_close_tabs"))
                .frame(settings_view::modern_window_frame(ctx, &self.config))
                .show(ctx, |ui| {
                    settings_view::dialog_style(ui, self.config.ui_font_size);
                    ui.set_width(340.0);
                    ui.heading(tr("终止会话？"));
                    ui.weak(tr("选中的连接将断开。"));
                    ui.separator();
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let primary =
                            settings_view::primary_button(&self.config, dark, tr("断开并关闭"));
                        if ui.add(primary).clicked() {
                            self.pending_close = None;
                            if let Some(target) =
                                self.tabs.iter().position(|tab| tab.id == target_id)
                            {
                                close_tabs(&mut self.tabs, &mut self.active, target, mode);
                            } else if !self.tabs.is_empty()
                                && matches!(
                                    mode,
                                    CloseTabs::All | CloseTabs::Local | CloseTabs::Disconnected
                                )
                            {
                                close_tabs(&mut self.tabs, &mut self.active, 0, mode);
                            }
                        }
                        if ui.button(tr("取消")).clicked() {
                            self.pending_close = None;
                        }
                    });
                });
        }
        if let Some(id) = self.pending_disconnect {
            egui::Modal::new(egui::Id::unique("confirm_disconnect"))
                .frame(settings_view::modern_window_frame(ctx, &self.config))
                .show(ctx, |ui| {
                    settings_view::dialog_style(ui, self.config.ui_font_size);
                    ui.set_width(320.0);
                    ui.heading(tr("断开连接？"));
                    ui.separator();
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let primary = settings_view::primary_button(&self.config, dark, tr("断开"));
                        if ui.add(primary).clicked() {
                            self.pending_disconnect = None;
                            if let Some(tab) = self.tabs.iter().find(|tab| tab.id == id)
                                && let Some(connection) = &tab.connection
                            {
                                connection.disconnect();
                            }
                        }
                        if ui.button(tr("取消")).clicked() {
                            self.pending_disconnect = None;
                        }
                    });
                });
        }
    }

    fn import_dialog(&mut self, ctx: &egui::Context) {
        if let Some(receiver) = &self.import_picker {
            match receiver.try_recv() {
                Ok(path) => {
                    if let Some(path) = path {
                        self.import_path = path.to_string_lossy().into_owned();
                    }
                    self.import_picker = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.import_picker = None,
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        if !self.import_open {
            return;
        }
        let busy = self.pending.values().any(|p| matches!(p, Pending::Import));
        let mut open = true;
        let mut import = false;
        let mut repair = false;
        let config_snapshot = self.config.clone();
        let dark = !config_snapshot.light_theme;
        let window = egui::Window::new(tr("导入 Xshell 会话"))
            .frame(settings_view::modern_window_frame(ctx, &config_snapshot))
            .open(&mut open)
            .collapsible(false)
            .default_width(580.0)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                settings_view::dialog_style(ui, config_snapshot.ui_font_size);
                settings_view::settings_card(ui, &config_snapshot, |ui| {
                    ui.label(tr(
                        "导入 SSH / Telnet 配置与文件夹；新建独立导入目录，不覆盖现有会话。",
                    ));
                    ui.weak(tr(
                        "不导入密码、私钥、脚本、代理、转发或主机信任。SSH 缺少用户名时需补填。Telnet 使用明文传输，登录信息在终端输入。",
                    ));
                    ui.weak(tr(
                        "串口枚举参数尚不兼容，将跳过并计数。仅支持 UTF-8 / UTF-16 会话。",
                    ));
                    ui.weak(tr(
                        "文件名支持 UTF-8 / GBK。已有中文乱码：选择原 XTS 后点「修复已导入名称」，无需重复导入。",
                    ));
                });
                settings_view::settings_card(ui, &config_snapshot, |ui| {
                    ui.add_enabled_ui(!busy && self.import_picker.is_none(), |ui| {
                        ui.horizontal(|ui| {
                            let avail = (ui.available_width() - 86.0).max(200.0);
                            ui.add(
                                egui::TextEdit::singleline(&mut self.import_path)
                                    .desired_width(avail)
                                    .hint_text(tr("Xshell 导出的 .xts 文件路径")),
                            );
                            if ui.button(tr("浏览…")).clicked() {
                                let (tx, rx) = std::sync::mpsc::sync_channel(1);
                                let notify = ctx.clone();
                                std::thread::spawn(move || {
                                    let path = rfd::FileDialog::new()
                                        .set_title(tr("选择 Xshell 导出文件"))
                                        .add_filter(tr("Xshell 导出"), &["xts"])
                                        .pick_file();
                                    let _ = tx.send(path);
                                    notify.request_repaint();
                                });
                                self.import_picker = Some(rx);
                            }
                        });
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            let primary = settings_view::primary_button(
                                &config_snapshot,
                                dark,
                                tr("导入配置和文件夹"),
                            );
                            import = ui
                                .add_enabled(!self.import_path.trim().is_empty(), primary)
                                .clicked();
                            repair = ui
                                .add_enabled(
                                    !self.import_path.trim().is_empty(),
                                    egui::Button::new(tr("修复已导入名称（不新增会话）")),
                                )
                                .clicked();
                        });
                    });
                    if busy {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(tr("正在后台导入并保存…"));
                        });
                    }
                    if !self.import_result.is_empty() {
                        ui.separator();
                        ui.label(&self.import_result);
                    }
                });
            });
        self.import_open = open
            && (busy
                || self.import_picker.is_some()
                || !self.import_path.is_empty()
                || !settings_view::outside_press(&window));
        if import || repair {
            self.import_result.clear();
            self.submit(
                if repair {
                    Action::RepairXtsNames(PathBuf::from(self.import_path.trim()))
                } else {
                    Action::ImportXts(PathBuf::from(self.import_path.trim()))
                },
                Pending::Import,
            );
        }
    }

    pub fn new(
        cc: &eframe::CreationContext<'_>,
        mut config: Config,
        path: PathBuf,
        runtime: tokio::runtime::Runtime,
        demo: bool,
        smoke: bool,
    ) -> anyhow::Result<Self> {
        egui_extras::install_image_loaders(&cc.egui_ctx);
        #[cfg(windows)]
        crate::terminal_renderer::install(cc);
        let smoke_shortcut_manager =
            smoke && std::env::args().any(|a| a == "--smoke-shortcut-manager");
        if smoke_shortcut_manager
            || (smoke && std::env::args().any(|a| a == "--smoke-session-tree"))
        {
            session_tree::smoke_fixture(&mut config);
        }
        if smoke_shortcut_manager {
            config.shortcut_profiles = config.profiles.iter().take(2).map(|p| p.id).collect();
        }
        if smoke && std::env::args().any(|a| a == "--smoke-host-keys") {
            config.known_hosts = [
                (
                    "app01.example.invalid",
                    22,
                    "ssh-ed25519",
                    "SHA256:demo-app01",
                ),
                ("db02.example.invalid", 2222, "ssh-rsa", "SHA256:demo-db02"),
                (
                    "bastion.example.invalid",
                    22,
                    "ssh-ed25519",
                    "SHA256:demo-bastion",
                ),
            ]
            .into_iter()
            .map(|(host, port, algorithm, fingerprint)| KnownHost {
                host: host.into(),
                port,
                algorithm: algorithm.into(),
                fingerprint: fingerprint.into(),
                public_key: String::new(),
                confirmed_at: None,
            })
            .collect();
        }
        let shortcut_selection = smoke_shortcut_manager
            .then(|| config.shortcut_profiles.first().copied())
            .flatten();
        if smoke && std::env::args().any(|a| a == "--smoke-light") {
            config.light_theme = true;
            if config.ui_palette == rshell_core::config::UiPalette::Midnight {
                config.ui_palette = rshell_core::config::UiPalette::Minimal;
            }
        }
        if smoke
            && std::env::args().any(|a| a == "--smoke-jumpserver")
            && config.jumpserver.is_none()
        {
            let settings = rshell_core::jumpserver::Settings {
                name: "JumpServer".into(),
                url: "https://bastion.example.internal:8443".into(),
                ssh_host: "bastion.example.internal".into(),
                ssh_port: 2222,
                username: "ops-admin".into(),
                remember: true,
                remember_password: true,
                ..Default::default()
            };
            config.jumpserver = Some(rshell_core::jumpserver::Saved {
                settings,
                snapshot: None,
            });
        }
        let smoke_cmd_history = smoke
            && std::env::args()
                .any(|a| a == "--smoke-cmd-history" || a == "--smoke-cmd-history-window");
        if smoke_cmd_history {
            use rshell_core::cmd_history::{
                CommandRecord, CommandSource, HistoryJournal, now_timestamp_ms,
            };
            let journal = HistoryJournal(path.parent().unwrap().to_path_buf());
            let now = now_timestamp_ms();
            for rec in [
                CommandRecord {
                    id: Uuid::new_v4(),
                    timestamp_ms: now - 180_000,
                    duration_ms: Some(142),
                    host_key: "ssh://ops@10.20.1.15:22".into(),
                    host_label: "prod-k8s-master · 10.20.1.15".into(),
                    profile_id: None,
                    cwd_hint: Some("/srv/deploy".into()),
                    command: "kubectl get pods -n production -o wide".into(),
                    source: CommandSource::Manual,
                    is_tui: false,
                    exit_code: Some(0),
                    has_error_hint: false,
                    output_excerpt: "NAME                       READY   STATUS    RESTARTS   AGE\napi-gateway-6d8f9b-x4k2p   1/1     Running   0          4d\nworker-7c9d4f-m9p1q        1/1     Running   0          4d".into(),
                },
                CommandRecord {
                    id: Uuid::new_v4(),
                    timestamp_ms: now - 65_000,
                    duration_ms: Some(380),
                    host_key: "ssh://ops@10.20.1.28:22".into(),
                    host_label: "prod-redis-01 · 10.20.1.28".into(),
                    profile_id: None,
                    cwd_hint: Some("/etc/redis".into()),
                    command: "systemctl restart redis-replica && systemctl is-active redis-replica".into(),
                    source: CommandSource::Ai,
                    is_tui: false,
                    exit_code: Some(1),
                    has_error_hint: true,
                    output_excerpt: "Job for redis-replica.service failed because the control process exited with error code.\ninactive".into(),
                },
                CommandRecord {
                    id: Uuid::new_v4(),
                    timestamp_ms: now - 12_000,
                    duration_ms: Some(58),
                    host_key: "local://powershell".into(),
                    host_label: "本地终端 · PowerShell".into(),
                    profile_id: None,
                    cwd_hint: Some("D:\\work\\rshell".into()),
                    command: "cargo test --locked -p rshell-core".into(),
                    source: CommandSource::Cli,
                    is_tui: false,
                    exit_code: Some(0),
                    has_error_hint: false,
                    output_excerpt: "test result: ok. 42 passed; 0 failed; 0 ignored".into(),
                },
            ] {
                let _ = journal.append_with_stamp_check(&rec, None);
            }
        }
        if smoke && std::env::args().any(|a| a == "--smoke-ai-font-large") {
            config.ai.chat_font_size = 24.0;
        }
        if smoke && std::env::args().any(|a| a == "--smoke-hidden-chrome") {
            config.chrome = rshell_core::config::ChromeVisibility {
                menu: false,
                toolbar: false,
                address: false,
                shortcuts: false,
                window_controls: false,
            };
        }
        cc.egui_ctx.set_theme(if config.light_theme {
            egui::ThemePreference::Light
        } else {
            egui::ThemePreference::Dark
        });
        let notify = cc.egui_ctx.clone();
        let store = Store::start(
            path.clone(),
            config.clone(),
            rshell_core::credentials::EncryptedCredentials(
                path.parent().unwrap().join("credentials"),
            ),
            move || notify.request_repaint(),
        )?;
        let config_dir_for_vault = path.parent().unwrap().to_path_buf();
        let smoke_encryption = smoke
            && std::env::args()
                .any(|a| a == "--smoke-encryption-settings" || a == "--smoke-encryption-narrow");
        let initial_vault = rshell_core::vault::Vault::for_dir(&config_dir_for_vault);
        let initial_vault_status = if smoke_encryption {
            initial_vault
                .ensure_initialized()
                .unwrap_or_else(|_| initial_vault.status())
        } else {
            initial_vault.status()
        };
        let initial_vault_loaded = initial_vault_status.initialized;
        let sessions_zoom = config.sidebar_zoom;
        let jumpserver = jumpserver_view::State::new(config.jumpserver.as_ref());
        let dock = config
            .workspace_layout
            .as_ref()
            .map(|layout| crate::dock_layout::DockWorkspace::from_config(layout, &[], None))
            .unwrap_or_default();
        let mut app = Self {
            #[cfg(windows)]
            mcp: mcp_view::State::new(
                runtime.handle(),
                path.parent().unwrap().to_path_buf(),
                &cc.egui_ctx,
            )?,
            cmd_history: history_view::State::new(
                path.parent().unwrap().to_path_buf(),
                &cc.egui_ctx,
            )?,
            jumpserver,
            session_file_picker: None,
            session_file_password: None,
            import_open: smoke && std::env::args().any(|a| a == "--smoke-import"),
            import_path: String::new(),
            import_result: String::new(),
            import_picker: None,
            rename: None,
            host_editor: None,
            keys: key_manager::KeyManager::default(),
            config,
            #[cfg(windows)]
            native_chrome: None,
            path,
            runtime,
            tabs: vec![],
            terminal_layout: TerminalLayout::Single,
            dock,
            dock_collapse_candidate: None,
            dock_tab_scroll: std::collections::HashMap::new(),
            dock_tab_overflow: std::collections::HashMap::new(),
            dock_last_active: std::collections::HashMap::new(),
            startup_local_tab: None,
            active: 0,
            shortcut_offset: 0.0,
            shortcut_manager: smoke_shortcut_manager,
            shortcut_selection,
            filter: String::new(),
            session_search: Default::default(),
            sessions_zoom,
            show_sessions: true,
            folder_editor: None,
            editor: None,
            message: String::new(),
            delete: None,
            settings: std::env::args().any(|a| a == "--ai-settings")
                || (cfg!(windows)
                    && smoke
                    && std::env::args().any(|a| a == "--smoke-mcp-settings"))
                || smoke_encryption
                || (smoke && std::env::args().any(|a| a == "--smoke-history-settings"))
                || (smoke && std::env::args().any(|a| a == "--smoke-appearance"))
                || (smoke && std::env::args().any(|a| a == "--smoke-shortcuts"))
                || (smoke && std::env::args().any(|a| a == "--smoke-session-options")),
            settings_page: if cfg!(windows)
                && smoke
                && std::env::args().any(|a| a == "--smoke-mcp-settings")
            {
                settings_view::SettingsPage::Mcp
            } else if smoke_encryption {
                settings_view::SettingsPage::Encryption
            } else if std::env::args().any(|a| a == "--ai-settings") {
                settings_view::SettingsPage::Ai
            } else if smoke && std::env::args().any(|a| a == "--smoke-shortcuts") {
                settings_view::SettingsPage::Shortcuts
            } else if smoke && std::env::args().any(|a| a == "--smoke-session-options") {
                settings_view::SettingsPage::Session
            } else if smoke && std::env::args().any(|a| a == "--smoke-history-settings") {
                settings_view::SettingsPage::Terminal
            } else {
                settings_view::SettingsPage::Appearance
            },
            shortcut_capture: None,
            scrollback_draft: None,
            keep_alive_draft: None,
            show_ai_chat: smoke && std::env::args().any(|a| a == "--smoke-ai-chat"),
            ai_draft: if smoke && std::env::args().any(|a| a == "--smoke-ai-long-draft") {
                "模拟选中的终端输出：deployment.yaml scripts/ 日志内容\n".repeat(100)
            } else {
                String::new()
            },
            ai_messages: Vec::new(),
            ai_history: rshell_core::ai::ChatHistory::default(),
            ai_history_loaded: false,
            ai_thread_id: None,
            ai_show_history: false,
            ai_selected_connection: None,
            ai_command_mode: false,
            agent_mode: true,
            agent_execute: cfg!(windows)
                && smoke
                && std::env::args().any(|a| a == "--smoke-agent-execute"),
            agent_context: true,
            agent_context_preview: false,
            agent: None,
            claude_draft: None,
            ai_maximized: smoke && std::env::args().any(|a| a == "--smoke-ai-maximized"),
            ai_export: None,
            ai_notice: String::new(),
            ai_settings_filter: String::new(),
            ai_blocklist_draft: None,
            ai_request: None,
            ai_request_abort: None,
            ai_error: String::new(),
            ai_generation: Uuid::new_v4(),
            ai_command: None,
            ai_editor: None,
            ai_delete: None,
            smoke,
            started: Instant::now(),
            screenshot_requested: false,
            store,
            pending: HashMap::new(),
            close_when_idle: false,
            exit_approved: false,
            confirm_exit_open: false,
            pending_close: None,
            pending_disconnect: None,
            terminal_focus_blocked: false,
            updates: update_view::UpdateState::default(),
            cli_skill: settings_view::CliSkillState::default(),
            encryption: encryption_view::EncryptionUiState::new(
                initial_vault,
                initial_vault_status,
                initial_vault_loaded,
            ),
        };
        if demo {
            let tab = app.configured_tab(Profile {
                name: tr("终端演示 · 无远程连接").into(),
                ..Default::default()
            });
            let demo_banner = if crate::i18n::is_en() {
                concat!(
                    "\x1b[1;36mRShell\x1b[0m  ·  Native Rust terminal\r\n\r\n",
                    "\x1b[32m+\x1b[0m Native desktop window / SSH / UTF-8 / ANSI\r\n",
                    "\x1b[33mDemo mode: local sample output, no remote server connected.\x1b[0m\r\n\r\n",
                    "\x1b[34muser@server\x1b[0m:~$ ls\r\n",
                    "\x1b[36mdeploy/    logs/    scripts/\x1b[0m    README.md\r\n\r\n",
                    "Post-quantum credential storage, docking panels & AI assistant.\r\n",
                    "Create a session on the left to connect to your real servers.\r\n"
                )
            } else {
                concat!(
                    "\x1b[1;36mRShell\x1b[0m  ·  Native Rust terminal\r\n\r\n",
                    "\x1b[32m+\x1b[0m 原生桌面窗口 / SSH / UTF-8 / ANSI\r\n",
                    "\x1b[33m演示模式：这些内容来自本地测试数据，没有连接服务器。\x1b[0m\r\n\r\n",
                    "\x1b[34muser@server\x1b[0m:~$ ls\r\n",
                    "\x1b[36mdeploy/    logs/    scripts/\x1b[0m    README.md\r\n\r\n",
                    "中文输入、彩色输出、标签会话。\r\n",
                    "左侧新建会话，即可输入真实服务器连接信息。\r\n"
                )
            };
            tab.terminal.lock().unwrap().feed(demo_banner.as_bytes());
            app.tabs.push(tab);
        }
        if smoke && std::env::args().any(|a| a == "--smoke-terminal-search") {
            if let Some(tab) = app.tabs.get_mut(app.active) {
                tab.show_search = true;
                tab.search = "Rust".into();
            }
            cc.egui_ctx
                .send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(800.0, 520.0)));
        }
        if smoke && std::env::args().any(|a| a == "--smoke-tree-narrow") {
            cc.egui_ctx
                .send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(800.0, 520.0)));
        }
        if smoke && std::env::args().any(|a| a == "--smoke-confirm-exit") {
            app.confirm_exit_open = true;
            cc.egui_ctx
                .send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(800.0, 520.0)));
        }
        let tab_smoke = smoke
            && std::env::args()
                .any(|arg| arg == "--smoke-tabs-fit" || arg == "--smoke-tabs-overflow");
        if tab_smoke {
            if app.tabs.is_empty() {
                let tab = app.configured_tab(Profile::default());
                app.tabs.push(tab);
            }
            app.tabs[0].title = "online-NEW-K8S-PRO-20210224 172.18.234.153".into();
            let count = if std::env::args().any(|arg| arg == "--smoke-tabs-fit") {
                4
            } else {
                9
            };
            for index in 2..=count {
                let mut tab = app.configured_tab(Profile::default());
                tab.title = format!("online-new-k8s-{index:08} · 172.18.22.{index}");
                app.tabs.push(tab);
            }
            app.active = if count == 9 { count - 1 } else { 0 };
        }
        if smoke && std::env::args().any(|a| a == "--smoke-split") {
            app.terminal_layout = TerminalLayout::Grid;
            while app.tabs.len() < 8 {
                let tab = app.configured_tab(Profile {
                    name: format!("分屏演示 {}", app.tabs.len() + 1),
                    ..Default::default()
                });
                tab.terminal
                    .lock()
                    .unwrap()
                    .feed(b"Independent terminal pane\r\n$ ");
                app.tabs.push(tab);
            }
        }
        if smoke && std::env::args().any(|a| a == "--smoke-ai-chat") {
            app.dock
                .ensure_tool_visible(crate::dock_layout::DockItem::AiChat);
        }
        if smoke && std::env::args().any(|a| a == "--smoke-cmd-history") {
            app.dock
                .ensure_tool_visible(crate::dock_layout::DockItem::CommandHistory);
        }
        if smoke && std::env::args().any(|a| a == "--smoke-cmd-history-window") {
            app.cmd_history.window_open = true;
        }
        if smoke
            && std::env::args().any(|a| a == "--smoke-sftp")
            && let Some(tab) = app.tabs.first_mut()
        {
            tab.transfer.smoke_fixture();
            app.dock
                .ensure_tool_visible(crate::dock_layout::DockItem::Sftp);
        }
        app.show_sessions = app.dock.is_visible(crate::dock_layout::DockItem::Sessions);
        app.show_ai_chat = app.dock.is_visible(crate::dock_layout::DockItem::AiChat);
        app.dock.dirty = false;
        if smoke && std::env::args().any(|a| a == "--smoke-serial") {
            app.editor = Some(Editor::new(Profile {
                protocol: Protocol::Serial,
                ..Default::default()
            }));
        }
        if smoke && std::env::args().any(|a| a == "--smoke-session") {
            app.editor = Some(Editor::new(app.new_profile()));
        }
        if smoke && std::env::args().any(|a| a == "--smoke-tunnels") {
            let mut editor = Editor::new(app.new_profile());
            editor.tunnel_settings = true;
            editor.profile.tunnel_only = true;
            editor.profile.tunnels = vec![
                rshell_core::tunnel::Rule::default(),
                rshell_core::tunnel::Rule {
                    kind: rshell_core::tunnel::Kind::Dynamic,
                    bind_port: 1080,
                    ..Default::default()
                },
            ];
            app.editor = Some(editor);
        }
        if smoke && std::env::args().any(|a| a == "--smoke-tunnel-status") {
            if app.tabs.is_empty() {
                let tab = app.configured_tab(Profile::default());
                app.tabs.push(tab);
            }
            let tab = &mut app.tabs[0];
            tab.profile.tunnel_only = true;
            tab.profile.tunnels = vec![rshell_core::tunnel::Rule::default()];
            tab.tunnel_statuses = vec!["演示状态：监听中（未建立真实隧道）".into()];
            cc.egui_ctx
                .send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(800.0, 520.0)));
        }
        if smoke && std::env::args().any(|a| a == "--smoke-telnet") {
            app.editor = Some(Editor::new(Profile {
                protocol: Protocol::Telnet,
                port: 23,
                ..Default::default()
            }));
        }
        if !demo {
            app.start_shell(&cc.egui_ctx, None);
            app.startup_local_tab = app.tabs.last().map(|tab| tab.id);
        }
        cc.egui_ctx.all_styles_mut(|style| {
            style.spacing.item_spacing = egui::vec2(4.0, 3.0);
            style.spacing.button_padding = egui::vec2(6.0, 3.0);
            style.spacing.interact_size.y = 26.0;
            style.visuals.widgets.inactive.corner_radius = egui::CornerRadius::same(4);
            style.visuals.widgets.hovered.corner_radius = egui::CornerRadius::same(4);
            style.visuals.widgets.active.corner_radius = egui::CornerRadius::same(4);
            style
                .text_styles
                .insert(egui::TextStyle::Body, egui::FontId::proportional(13.0));
            style
                .text_styles
                .insert(egui::TextStyle::Button, egui::FontId::proportional(13.0));
            style.visuals.selection.bg_fill = Color32::from_rgb(55, 164, 232);
            style.visuals.widgets.active.bg_fill = Color32::from_rgb(55, 164, 232);
        });
        apply_ui_appearance(&cc.egui_ctx, &app.config);
        cc.egui_ctx.style_mut_of(egui::Theme::Dark, |style| {
            style.visuals.panel_fill = Color32::from_rgb(23, 29, 40);
            style.visuals.window_fill = Color32::from_rgb(29, 37, 50);
            style.visuals.extreme_bg_color = Color32::from_rgb(16, 22, 32);
            style.visuals.widgets.inactive.weak_bg_fill = Color32::from_rgb(35, 45, 60);
            style.visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(43, 61, 79);
            style.visuals.window_stroke = egui::Stroke::new(1.0, Color32::from_rgb(54, 70, 90));
        });
        cc.egui_ctx.style_mut_of(egui::Theme::Light, |style| {
            let border = egui::Stroke::new(1.0, Color32::from_rgb(193, 210, 229));
            let ink = Color32::from_rgb(43, 60, 79);
            style.visuals.panel_fill = Color32::from_rgb(225, 235, 247);
            style.visuals.window_fill = Color32::from_rgb(237, 243, 250);
            style.visuals.extreme_bg_color = Color32::from_rgb(247, 250, 255);
            style.visuals.faint_bg_color = Color32::from_rgb(232, 240, 250);
            style.visuals.override_text_color = Some(ink);
            style.visuals.window_stroke = border;
            style.visuals.window_corner_radius = egui::CornerRadius::same(6);
            style.visuals.widgets.noninteractive.bg_stroke = border;
            style.visuals.widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0, ink);
            style.visuals.widgets.inactive.bg_fill = Color32::from_rgb(237, 244, 252);
            style.visuals.widgets.inactive.weak_bg_fill = Color32::TRANSPARENT;
            style.visuals.widgets.inactive.bg_stroke = border;
            style.visuals.widgets.inactive.fg_stroke = egui::Stroke::new(1.0, ink);
            style.visuals.widgets.hovered.bg_fill = Color32::from_rgb(214, 229, 247);
            style.visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(214, 229, 247);
            style.visuals.widgets.hovered.bg_stroke = border;
            style.visuals.widgets.hovered.fg_stroke = egui::Stroke::new(1.0, ink);
            style.visuals.widgets.active.bg_fill = Color32::from_rgb(198, 218, 242);
            style.visuals.widgets.active.weak_bg_fill = Color32::from_rgb(198, 218, 242);
            style.visuals.widgets.active.bg_stroke = border;
            style.visuals.widgets.active.fg_stroke = egui::Stroke::new(1.0, ink);
            style.visuals.selection.bg_fill = Color32::from_rgb(202, 222, 245);
            style.visuals.selection.stroke = egui::Stroke::new(1.0, ink);
        });
        crate::ui_appearance::apply_palette(&cc.egui_ctx, &app.config);
        #[cfg(windows)]
        if smoke && std::env::args().any(|arg| arg == "--smoke-mcp-permissions") {
            app.mcp.open_permissions();
        }
        let _ = app.submit(Action::QueryVaultStatus, Pending::VaultStatusQuery);
        app.submit(Action::DetectShellPaths { replace: false }, Pending::Update);
        if !app.submit(Action::ReadAiHistory, Pending::AiHistoryLoad) {
            app.ai_history_loaded = true;
            app.ai_error = std::mem::take(&mut app.message);
        }
        Ok(app)
    }

    fn chrome_action(&mut self, action: u8, ctx: &egui::Context) {
        match action {
            16 => {
                let mut profile = self.new_profile();
                profile.name = "SSH 隧道".into();
                profile.tunnel_only = true;
                profile.tunnels.push(rshell_core::tunnel::Rule::default());
                self.open_profile_editor(profile, false, None);
            }
            15 => self.jumpserver.open = true,
            14 => self.choose_session_file(ctx, None),
            13 => self.import_open = true,
            0 => self.open_profile(self.new_profile()),
            1 => self.start_shell(ctx, None),
            2 => {
                if let Some(tab) = self.tabs.get(self.active) {
                    if let Some((profile, reference)) = tab.remote_target.clone() {
                        if let Some(mut reference) = reference {
                            reference.reconnect_tab = Some(tab.id);
                            self.reconnect_jumpserver(ctx, reference);
                        } else {
                            self.open_profile_editor(profile, true, Some(tab.id));
                        }
                    } else if tab.local {
                        self.start_shell(ctx, Some(tab.id));
                    } else if let Some(mut reference) = tab.jumpserver.clone() {
                        reference.reconnect_tab = Some(tab.id);
                        self.reconnect_jumpserver(ctx, reference);
                    } else {
                        self.open_profile_editor(tab.profile.clone(), true, Some(tab.id));
                    }
                }
            }
            3..=6 => {
                if let Some(tab) = self.tabs.get_mut(self.active) {
                    match action {
                        3 => {
                            if tab.connected
                                && !tab.local
                                && self.config.session_options.confirm_disconnect
                            {
                                self.pending_disconnect = Some(tab.id);
                            } else if let Some(connection) = &tab.connection {
                                connection.disconnect();
                            }
                        }
                        4 => {
                            ctx.copy_text(tab.terminal.lock().unwrap().selection_text());
                            tab.focus = true;
                        }
                        5 => tab.show_search = !tab.show_search,
                        6 => {
                            tab.terminal.lock().unwrap().bottom();
                            tab.focus = true;
                        }
                        _ => unreachable!(),
                    }
                }
            }
            7 => {
                self.dock
                    .toggle_tool(crate::dock_layout::DockItem::Sessions);
                self.show_sessions = self.dock.is_visible(crate::dock_layout::DockItem::Sessions);
            }
            8 => {
                if let Some(leaf_id) = self.dock.focused_leaf
                    && matches!(
                        self.dock.find_node(leaf_id),
                        Some(crate::dock_layout::DockNode::Leaf {
                            active: crate::dock_layout::DockItem::EmptyTerminal,
                            ..
                        })
                    )
                    && self.dock.close_empty_terminal(leaf_id)
                {
                    if self.dock.terminal_leaf_count() <= 1 {
                        self.terminal_layout = TerminalLayout::Single;
                    }
                } else if !self.tabs.is_empty() {
                    let target = self.active;
                    self.request_close_tabs(target, CloseTabs::Current);
                }
            }
            9 => self.settings = true,
            11 => {
                self.dock.toggle_tool(crate::dock_layout::DockItem::AiChat);
                self.show_ai_chat = self.dock.is_visible(crate::dock_layout::DockItem::AiChat);
                if !self.show_ai_chat {
                    self.ai_maximized = false;
                }
            }
            12 => {
                self.dock.remove_item(crate::dock_layout::DockItem::Sftp);
                let active_is_js = self
                    .tabs
                    .get(self.active)
                    .is_some_and(|t| t.jumpserver.is_some());
                let target_index = self
                    .tabs
                    .get(self.active)
                    .is_some_and(|t| {
                        t.jumpserver.is_none()
                            && !t.local
                            && t.profile.protocol == Protocol::Ssh
                            && (t.connected || t.transfer.open)
                    })
                    .then_some(self.active)
                    .or_else(|| {
                        self.tabs.iter().position(|t| {
                            t.jumpserver.is_none()
                                && !t.local
                                && t.profile.protocol == Protocol::Ssh
                                && (t.connected || t.transfer.open)
                        })
                    });
                if let Some(index) = target_index {
                    let tab = &mut self.tabs[index];
                    tab.transfer.open = !tab.transfer.open;
                } else if active_is_js {
                    self.message =
                        tr("JumpServer 会话的 SFTP 尚未验收，请使用 JumpServer 文件管理。").into();
                } else {
                    self.message = tr("请先连接 SSH 会话，再在此处浏览与传输远程文件。").into();
                }
            }
            17 => {
                self.dock.toggle_tool(crate::dock_layout::DockItem::Sftp);
            }
            18 => {
                self.toggle_command_history_window();
            }
            19 => {
                self.cmd_history.window_open = false;
                self.dock
                    .toggle_tool(crate::dock_layout::DockItem::CommandHistory);
            }
            _ => {}
        }
    }

    fn tab_action(&mut self, target: usize, action: TabAction, ctx: &egui::Context) {
        let Some(tab) = self.tabs.get(target) else {
            return;
        };
        match action {
            TabAction::New => self.start_shell(ctx, None),
            TabAction::Duplicate => {
                if tab.local {
                    self.start_shell(ctx, None);
                } else if let Some(reference) = tab.jumpserver.clone() {
                    self.reconnect_jumpserver(ctx, reference);
                } else {
                    self.open_profile(tab.profile.clone());
                }
            }
            TabAction::Channel => {
                if let Some(reference) = tab.jumpserver.clone() {
                    self.reconnect_jumpserver(ctx, reference);
                    return;
                }
                if tab.local
                    || tab.profile.protocol != Protocol::Ssh
                    || !tab.connected
                    || tab.profile.tunnel_only
                {
                    return;
                }
                let Some(source) = &tab.connection else {
                    return;
                };
                let mut new = self.configured_tab(tab.profile.clone());
                // A duplicate shell channel does not own or start the original tab's listeners.
                new.owns_tunnels = false;
                let adapter = TerminalAdapter {
                    terminal: new.terminal.clone(),
                    ctx: ctx.clone(),
                };
                match ssh::duplicate_channel(self.runtime.handle(), source, adapter) {
                    Ok(connection) => {
                        new.connection = Some(connection);
                        new.status = "正在打开 SSH 渠道".into();
                        self.tabs.push(new);
                        self.active = self.tabs.len() - 1;
                    }
                    Err(error) => self.message = error.to_string(),
                }
            }
            TabAction::Close(mode) => self.request_close_tabs(target, mode),
            TabAction::ClearScreen => self.tabs[target].terminal.lock().unwrap().clear_screen(),
            TabAction::Rename => self.rename = Some((tab.id, tab.title.clone())),
        }
    }

    fn rename_dialog(&mut self, ctx: &egui::Context) {
        let Some((id, name)) = &mut self.rename else {
            return;
        };
        let mut accept = false;
        let mut cancel = false;
        let config_snapshot = self.config.clone();
        let dark = !config_snapshot.light_theme;
        egui::Modal::new(egui::Id::unique("rename_tab"))
            .frame(settings_view::modern_window_frame(ctx, &config_snapshot))
            .show(ctx, |ui| {
                settings_view::dialog_style(ui, config_snapshot.ui_font_size);
                ui.set_width(360.0);
                ui.heading(tr("重命名标签"));
                ui.weak(tr("仅修改当前标签标题，保存的会话名称不变。"));
                let response = ui.add(
                    egui::TextEdit::singleline(name)
                        .desired_width(f32::INFINITY)
                        .char_limit(128),
                );
                if !response.has_focus() {
                    response.request_focus();
                }
                ui.separator();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let primary = settings_view::primary_button(&config_snapshot, dark, tr("确定"));
                    accept = ui.add_enabled(!name.trim().is_empty(), primary).clicked()
                        || (!name.trim().is_empty()
                            && ui.input(|i| i.key_pressed(egui::Key::Enter)));
                    cancel = ui.button(tr("取消")).clicked()
                        || ui.input(|i| i.key_pressed(egui::Key::Escape));
                });
            });
        if accept && let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == *id) {
            tab.title = name.trim().to_owned();
            tab.focus = true;
        }
        if accept || cancel {
            self.rename = None;
        }
    }

    fn current_component_view_mode(&self) -> Option<ComponentViewMode> {
        use crate::dock_layout::{DockItem, LayoutPreset};
        let only_terminal = self.dock.active_preset() == Some(LayoutPreset::Focus)
            && !self.cmd_history.window_open
            && !self.tabs.iter().any(|t| t.transfer.open);
        if !self.config.chrome.has_top_header() && only_terminal {
            Some(ComponentViewMode::Focus)
        } else if !self.config.chrome.has_top_row() && self.config.chrome.shortcuts && only_terminal
        {
            Some(ComponentViewMode::Quick)
        } else if self.config.chrome == rshell_core::config::ChromeVisibility::default()
            && self.dock.is_visible(DockItem::Sessions)
        {
            Some(ComponentViewMode::Default)
        } else {
            None
        }
    }

    fn apply_component_view_mode(&mut self, mode: ComponentViewMode) {
        use crate::dock_layout::{DockItem, LayoutPreset};
        let tab_ids: Vec<Uuid> = self.tabs.iter().map(|t| t.id).collect();
        let active_id = self.tabs.get(self.active).map(|t| t.id);
        let (chrome, workspace_layout) = match mode {
            ComponentViewMode::Default => {
                self.dock.reset_default(&tab_ids, active_id);
                (rshell_core::config::ChromeVisibility::default(), None)
            }
            ComponentViewMode::Quick => {
                self.dock
                    .apply_preset(LayoutPreset::Focus, &tab_ids, active_id);
                self.dock.dirty = false;
                for tab in &mut self.tabs {
                    tab.transfer.open = false;
                }
                self.cmd_history.window_open = false;
                let chrome = rshell_core::config::ChromeVisibility {
                    menu: false,
                    toolbar: false,
                    address: false,
                    shortcuts: true,
                    window_controls: false,
                };
                (chrome, Some(self.dock.to_config()))
            }
            ComponentViewMode::Focus => {
                self.dock
                    .apply_preset(LayoutPreset::Focus, &tab_ids, active_id);
                self.dock.dirty = false;
                for tab in &mut self.tabs {
                    tab.transfer.open = false;
                }
                self.cmd_history.window_open = false;
                let chrome = rshell_core::config::ChromeVisibility {
                    menu: false,
                    toolbar: false,
                    address: false,
                    shortcuts: false,
                    window_controls: false,
                };
                (chrome, Some(self.dock.to_config()))
            }
        };
        self.terminal_layout = TerminalLayout::Single;
        self.show_sessions = self.dock.is_visible(DockItem::Sessions);
        self.show_ai_chat = self.dock.is_visible(DockItem::AiChat);
        self.ai_maximized = false;
        self.config.chrome = chrome;
        if !self.submit(
            Action::ViewMode {
                chrome,
                workspace_layout,
            },
            Pending::Update,
        ) {
            self.dock.dirty = true;
        }
    }

    fn draw_chrome_options(&mut self, ui: &mut egui::Ui) {
        let current_mode = self.current_component_view_mode();
        ui.weak(tr("组件查看模式"));
        ui.horizontal(|ui| {
            for mode in ComponentViewMode::ALL {
                if ui
                    .selectable_label(current_mode == Some(mode), mode.label())
                    .clicked()
                {
                    self.apply_component_view_mode(mode);
                    ui.close();
                }
            }
        });
        ui.separator();
        let mut chrome = self.config.chrome;
        let mut changed = false;
        for (label, visible) in [
            (tr("菜单栏"), &mut chrome.menu),
            (tr("工具栏"), &mut chrome.toolbar),
            (tr("快捷栏"), &mut chrome.shortcuts),
            (tr("窗口控制"), &mut chrome.window_controls),
        ] {
            changed |= ui.checkbox(visible, label).changed();
        }
        if ui.button(tr("显示全部栏")).clicked() {
            chrome = Default::default();
            changed = true;
        }
        ui.weak(tr("隐藏后可右键底部状态栏恢复；Ctrl+Shift+M 切换菜单栏。"));
        if changed {
            self.submit(Action::ChromeVisibility(chrome), Pending::Update);
        }
    }

    fn configured_tab(&self, profile: Profile) -> Tab {
        let tab = Self::make_tab(profile);
        tab.terminal
            .lock()
            .unwrap()
            .set_history_limit(self.config.scrollback_lines);
        tab
    }

    fn make_tab(profile: Profile) -> Tab {
        Tab {
            jumpserver: None,
            local: false,
            local_shell: rshell_core::local::Shell::System,
            remote_target: None,
            enter_requested: false,
            retry_on_enter: false,
            font_size_override: None,
            id: Uuid::new_v4(),
            title: profile.name.clone(),
            profile,
            terminal: Arc::new(Mutex::new(Terminal::new(80, 24))),
            render_snapshot: None,
            connection: None,
            status: "未连接".into(),
            tunnel_statuses: Vec::new(),
            owns_tunnels: true,
            connected: false,
            finished: false,
            size: (80, 24),
            preedit: String::new(),
            search: String::new(),
            show_search: false,
            search_position: None,
            pending_paste: None,
            focus: true,
            pointer_in_terminal: false,
            pending_bottom: false,
            scroll_remainder: 0.0,
            host_prompt: None,
            ssh_auth_prompt: None,
            ssh_auth_waiting: false,
            ssh_auth_pending_code: None,
            transfer: transfer_view::Browser::default(),
            capture: history_view::TabCaptureTracker::default(),
            #[cfg(test)]
            test_sent: Vec::new(),
        }
    }

    fn submit(&mut self, action: Action, pending: Pending) -> bool {
        match self.store.submit(action) {
            Ok(id) => {
                self.pending.insert(id, pending);
                true
            }
            Err(error) => {
                self.message = error.to_string();
                false
            }
        }
    }

    fn profile_saving(&self) -> bool {
        self.pending
            .values()
            .any(|operation| matches!(operation, Pending::SaveProfile { .. }))
    }

    fn poll_store(&mut self, ctx: &egui::Context) {
        loop {
            let completion = match self.store.try_recv() {
                Ok(completion) => completion,
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    if !self.pending.is_empty() {
                        self.message = "后台配置服务已停止，未确认操作请重新检查".into();
                        self.pending.clear();
                    }
                    break;
                }
            };
            let Some(pending) = self.pending.remove(&completion.id) else {
                continue;
            };
            if matches!(&pending, Pending::AiKey { generation, .. } | Pending::AgentKey { generation, .. } if *generation != self.ai_generation)
            {
                continue;
            }
            match completion.result {
                Ok(Outcome::ImportedRsh(config, count)) => {
                    if self.config.command_history.ignore_patterns
                        != config.command_history.ignore_patterns
                    {
                        self.cmd_history.patterns_draft = None;
                    }
                    self.config = config;
                    self.sessions_zoom = self.config.sidebar_zoom;
                    self.dock
                        .ensure_tool_visible(crate::dock_layout::DockItem::Sessions);
                    self.show_sessions = true;
                    self.filter.clear();
                    self.message = format!(
                        "已导入 {count} 个会话及文件中的 SSH 密码。首次连接时需核对主机密钥。"
                    );
                }
                Ok(Outcome::ExportedRsh(path) | Outcome::ExportedXts(path)) => {
                    self.message = format!("会话已导出：{}", path.display());
                }
                Ok(Outcome::RepairedNames(config, report)) => {
                    if self.config.command_history.ignore_patterns
                        != config.command_history.ignore_patterns
                    {
                        self.cmd_history.patterns_draft = None;
                    }
                    self.config = config;
                    self.sessions_zoom = self.config.sidebar_zoom;
                    self.import_result = report.summary();
                    self.message = self.import_result.clone();
                    self.import_open = true;
                }
                Ok(Outcome::Imported(config, report)) => {
                    if self.config.command_history.ignore_patterns
                        != config.command_history.ignore_patterns
                    {
                        self.cmd_history.patterns_draft = None;
                    }
                    self.config = config;
                    self.sessions_zoom = self.config.sidebar_zoom;
                    self.import_result = report.summary();
                    self.message = self.import_result.clone();
                    self.import_open = true;
                    self.dock
                        .ensure_tool_visible(crate::dock_layout::DockItem::Sessions);
                    self.show_sessions = true;
                    self.filter.clear();
                }
                Ok(Outcome::Committed(config)) => {
                    let font_changed = self.config.ui_font != config.ui_font;
                    if self.config.scrollback_lines != config.scrollback_lines {
                        for tab in &mut self.tabs {
                            tab.terminal
                                .lock()
                                .unwrap()
                                .set_history_limit(config.scrollback_lines);
                        }
                    }
                    if self.config.command_history.ignore_patterns
                        != config.command_history.ignore_patterns
                    {
                        self.cmd_history.patterns_draft = None;
                    }
                    self.config = config;
                    self.sessions_zoom = self.config.sidebar_zoom;
                    if font_changed {
                        crate::install_fonts(ctx, self.config.ui_font);
                    }
                    apply_ui_appearance(ctx, &self.config);
                    crate::ui_appearance::apply_palette(ctx, &self.config);
                    ctx.set_theme(if self.config.light_theme {
                        egui::ThemePreference::Light
                    } else {
                        egui::ThemePreference::Dark
                    });
                    if let Pending::SaveProfile {
                        mut editor,
                        connect,
                    } = pending
                        && connect
                        && !self.close_when_idle
                    {
                        self.start_connection(
                            ctx,
                            editor.profile.clone(),
                            std::mem::take(&mut editor.secret),
                            editor.reconnect_tab,
                        );
                    }
                }
                Ok(Outcome::Secret(secret)) => {
                    if let Pending::AgentKey { request, .. } = pending {
                        if let Some(key) = secret {
                            self.start_agent_request(*request, key);
                        } else {
                            self.ai_error =
                                "此配置没有已保存的 API Key，请在 AI 设置中保存密钥".into();
                            self.restore_ai_question();
                            self.save_ai_history();
                        }
                        continue;
                    }
                    if let Pending::JumpToken(generation) = pending {
                        if generation == self.jumpserver.generation {
                            self.restore_jumpserver(ctx, secret);
                        }
                        continue;
                    }
                    if let Pending::AiKey {
                        ref profile,
                        generation,
                        ref prompt,
                    } = pending
                    {
                        if generation == self.ai_generation {
                            if let Some(key) = secret {
                                self.start_ai_request(ctx, profile.clone(), key, prompt.clone());
                            } else {
                                self.ai_error =
                                    "此配置没有已保存的 API Key，请在 AI 设置中保存密钥".into();
                                self.restore_ai_question();
                                self.save_ai_history();
                            }
                        }
                        continue;
                    }
                    let mut connect = false;
                    if let Pending::ReadSecret { generation } = pending
                        && let Some(editor) = self
                            .editor
                            .as_mut()
                            .filter(|editor| editor.generation == generation)
                    {
                        let missing = secret.is_none();
                        connect = editor.accept_secret(secret);
                        if missing {
                            self.message = "未找到保存的 RShell 加密凭据，请重新输入".into();
                        }
                    }
                    if connect && !self.close_when_idle {
                        let mut editor = self.editor.take().unwrap();
                        self.start_connection(
                            ctx,
                            editor.profile.clone(),
                            std::mem::take(&mut editor.secret),
                            editor.reconnect_tab,
                        );
                    }
                }
                Ok(Outcome::AiHistory(history)) => {
                    if matches!(pending, Pending::AiHistoryLoad) {
                        let history = if self.smoke
                            && std::env::args().any(|a| a == "--smoke-ai-long-draft")
                        {
                            let id = Uuid::new_v4();
                            rshell_core::ai::ChatHistory {
                                active_id: Some(id),
                                threads: vec![rshell_core::ai::ChatThread {
                                    id,
                                    title: "帮我分析选中的终端输出并生成查看当前目录文件的命令".into(),
                                    messages: vec![
                                        rshell_core::ai::ChatMessage { role: "user".into(), content: "帮我解释目录列表，并生成查看文件大小的命令。".into() },
                                        rshell_core::ai::ChatMessage { role: "assistant".into(), content: "可以使用下面的命令查看当前目录，包括隐藏文件，并以便于阅读的单位显示大小。\n\n```bash\nls -lah\n```\n\n请先检查执行目标，再确认是否运行。".into() },
                                    ],
                                }],
                            }
                        } else {
                            history
                        };
                        self.ai_thread_id = history.active_id;
                        self.ai_messages = history
                            .active_id
                            .and_then(|id| {
                                history
                                    .threads
                                    .iter()
                                    .find(|t| t.id == id)
                                    .map(|t| t.messages.clone())
                            })
                            .unwrap_or_default();
                        self.ai_history = history;
                        self.ai_history_loaded = true;
                    }
                }
                Ok(Outcome::AiHistorySaved | Outcome::JumpServerTokenSaved) => {}
                Ok(Outcome::VaultStatus(status)) => {
                    if !status.unlocked
                        && self.encryption.status.unlocked
                        && self.encryption.status_loaded
                    {
                        self.wipe_cached_secrets_on_lock();
                    }
                    self.encryption.status = status;
                    self.encryption.status_loaded = true;
                }
                Ok(Outcome::VaultUnlocked(status)) => {
                    self.on_vault_unlocked(ctx, status);
                }
                Ok(Outcome::VaultUsbPolled(outcome)) => {
                    self.handle_vault_usb_polled(ctx, outcome);
                }
                Ok(Outcome::VaultModeChanged(status)) => {
                    self.encryption.password_modal = None;
                    self.encryption.usb_modal = None;
                    self.encryption.error.clear();
                    self.encryption.notice = match status.mode {
                        rshell_core::vault::ProtectionMode::WindowsDpapi => {
                            if crate::i18n::is_en() {
                                "Switched to System Default Protection (Windows DPAPI). pqc_master.key rewrapped.".into()
                            } else {
                                "已切回系统默认保护（Windows DPAPI），pqc_master.key 已重封装。"
                                    .into()
                            }
                        }
                        rshell_core::vault::ProtectionMode::MasterPassword => {
                            if crate::i18n::is_en() {
                                "Master password protection enabled and bound to current Logon LUID session.".into()
                            } else {
                                "主密码保护已生效（pqc_master.key 已重封装并写入当前登录会话 LUID 令牌）。".into()
                            }
                        }
                        rshell_core::vault::ProtectionMode::UsbHiddenVolume => {
                            if crate::i18n::is_en() {
                                "USB hidden volume key provisioned and enabled (1s hotplug auto-lock active).".into()
                            } else {
                                "U 盘隐藏分区钥匙已写入并启用（拔出即自动锁定工作区）。".into()
                            }
                        }
                    };
                    self.on_vault_unlocked(ctx, status);
                }
                Ok(Outcome::UsbKeyDisks(disks)) => {
                    if let Some(modal) = self.encryption.usb_modal.as_mut() {
                        modal.scanning = false;
                        if modal
                            .selected_disk
                            .is_none_or(|sel| !disks.iter().any(|d| d.disk_number == sel))
                        {
                            modal.selected_disk = disks.first().map(|d| d.disk_number);
                            modal.confirm_full_reinit = false;
                        }
                        modal.disks = disks;
                    }
                }
                Ok(Outcome::VaultKeyExported(path)) => {
                    self.encryption.export_modal = None;
                    self.encryption.error.clear();
                    self.encryption.notice = if crate::i18n::is_en() {
                        format!("Master key backup exported: {}", path.display())
                    } else {
                        format!("主密钥备份已导出：{}", path.display())
                    };
                }
                Ok(Outcome::VaultKeyImported(status)) => {
                    self.encryption.import_modal = None;
                    self.encryption.error.clear();
                    self.encryption.notice = if crate::i18n::is_en() {
                        "Master key imported from backup and bound to this PC.".into()
                    } else {
                        "已从备份导入主密钥并重新绑定到本机 Windows DPAPI 与系统盘硬件标识。".into()
                    };
                    self.on_vault_unlocked(ctx, status);
                    self.cmd_history.trigger_load();
                    let _ = self.submit(Action::ReadAiHistory, Pending::AiHistoryLoad);
                    if self.keys.open {
                        self.refresh_user_keys(ctx.clone());
                    }
                }
                Err(error) => {
                    match pending {
                        Pending::VaultHotplugPoll | Pending::VaultStatusQuery => {
                            continue;
                        }
                        Pending::VaultUnlockGate => {
                            self.encryption.lock_error = error;
                            self.encryption.lock_needs_focus = true;
                            continue;
                        }
                        Pending::VaultPasswordModal | Pending::VaultSwitchDpapi => {
                            if let Some(modal) = self.encryption.password_modal.as_mut() {
                                modal.error = error;
                            } else {
                                self.encryption.error = error;
                            }
                            continue;
                        }
                        Pending::VaultUsbDisks | Pending::VaultUsbProvision => {
                            if let Some(modal) = self.encryption.usb_modal.as_mut() {
                                modal.scanning = false;
                                modal.error = error;
                            } else {
                                self.encryption.error = error;
                            }
                            continue;
                        }
                        Pending::VaultExportRkm => {
                            if let Some(modal) = self.encryption.export_modal.as_mut() {
                                modal.error = error;
                            } else {
                                self.encryption.error = error;
                            }
                            continue;
                        }
                        Pending::VaultImportRkm => {
                            if let Some(modal) = self.encryption.import_modal.as_mut() {
                                modal.error = error;
                            } else {
                                self.encryption.error = error;
                            }
                            continue;
                        }
                        Pending::VaultLock => {
                            self.encryption.error = error;
                            continue;
                        }
                        _ => {}
                    }
                    self.close_when_idle = false;
                    ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                    self.message = format!("后台保存或读取失败：{error}");
                    if matches!(pending, Pending::Import) {
                        self.import_result = self.message.clone();
                        self.import_open = true;
                    }
                    match pending {
                        Pending::ImportEncryptedSessionFile(path) => {
                            self.message.clear();
                            self.session_file_password =
                                Some(SessionFilePassword::new(path, false, Some(error)));
                        }
                        Pending::SaveProfile { editor, .. } => {
                            self.editor = Some(*editor);
                        }
                        Pending::ReadSecret { generation } => {
                            if let Some(editor) = self
                                .editor
                                .as_mut()
                                .filter(|editor| editor.generation == generation)
                            {
                                editor.loading = false;
                            }
                        }
                        Pending::AiSave(editor) => self.ai_editor = Some(*editor),
                        Pending::AiKey { generation, .. }
                        | Pending::AgentKey { generation, .. }
                            if generation == self.ai_generation =>
                        {
                            self.ai_error = std::mem::take(&mut self.message);
                            self.restore_ai_question();
                            self.save_ai_history();
                        }
                        Pending::AiHistoryLoad => {
                            self.ai_history_loaded = true;
                            self.ai_error = std::mem::take(&mut self.message);
                        }
                        Pending::AiHistorySave => {
                            self.ai_error = std::mem::take(&mut self.message);
                        }
                        Pending::Folder(folder) => self.folder_editor = Some(folder),
                        Pending::HostEdit(mut editor) => {
                            editor.error = std::mem::take(&mut self.message);
                            self.host_editor = Some(*editor);
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    fn prepare_connection_tab(
        &mut self,
        profile: Profile,
        reconnect_tab: Option<Uuid>,
    ) -> Option<usize> {
        let mut tab = self.configured_tab(profile);
        if let Some(id) = reconnect_tab {
            let index = self.tabs.iter().position(|tab| tab.id == id)?;
            if self.startup_local_tab == Some(id) {
                self.startup_local_tab = None;
            }
            tab.id = id;
            if !self.tabs[index].local || self.tabs[index].remote_target.is_some() {
                tab.title = self.tabs[index].title.clone();
            }
            tab.font_size_override = self.tabs[index].font_size_override;
            tab.focus = self.active == index;
            // Move the parser into a new Arc: a cancelled worker can only write to the old one.
            let mut previous = self.tabs[index].terminal.lock().unwrap();
            let mut retained = std::mem::replace(&mut *previous, Terminal::with_history(80, 24, 0));
            retained.archive_screen();
            tab.terminal = Arc::new(Mutex::new(retained));
            drop(previous);
            self.ai_command = None;
            self.tabs[index] = tab;
            Some(index)
        } else {
            self.tabs.push(tab);
            self.active = self.tabs.len() - 1;
            Some(self.active)
        }
    }

    fn start_shell(&mut self, ctx: &egui::Context, reconnect_tab: Option<Uuid>) {
        let shell = match self.config.session_options.selected_shell() {
            rshell_core::config::DefaultShell::Builtin => rshell_core::local::Shell::Builtin,
            rshell_core::config::DefaultShell::GitBash => rshell_core::local::Shell::Bash,
            rshell_core::config::DefaultShell::PowerShell => rshell_core::local::Shell::System,
        };
        let executable = match shell {
            rshell_core::local::Shell::Bash => &self.config.session_options.git_bash_path,
            rshell_core::local::Shell::System => &self.config.session_options.powershell_path,
            rshell_core::local::Shell::Builtin => "",
        };
        let executable = (!executable.is_empty()).then(|| PathBuf::from(executable));
        let remote_target = reconnect_tab
            .and_then(|id| self.tabs.iter().find(|tab| tab.id == id))
            .and_then(|tab| {
                if tab.local {
                    tab.remote_target.clone()
                } else {
                    Some((tab.profile.clone(), tab.jumpserver.clone()))
                }
            });
        let Some(index) = self.prepare_connection_tab(
            Profile {
                name: shell.label().into(),
                ..Default::default()
            },
            reconnect_tab,
        ) else {
            return;
        };
        let tab = &mut self.tabs[index];
        tab.local = true;
        tab.local_shell = shell;
        tab.remote_target = remote_target;
        tab.status = format!("正在启动 {}…", shell.label());
        tab.connection = Some(rshell_core::local::connect_shell_path(
            self.runtime.handle(),
            TerminalAdapter {
                terminal: tab.terminal.clone(),
                ctx: ctx.clone(),
            },
            shell,
            executable,
        ));
        ctx.request_repaint();
    }

    fn poll_shell_actions(&mut self, ctx: &egui::Context) {
        let actions: Vec<_> = self
            .tabs
            .iter_mut()
            .filter_map(|tab| std::mem::take(&mut tab.enter_requested).then_some(tab.id))
            .collect();
        for id in actions {
            if let Some(index) = self
                .tabs
                .iter()
                .position(|tab| tab.id == id && tab.retry_on_enter)
            {
                self.active = index;
                self.chrome_action(2, ctx);
            } else {
                self.start_shell(ctx, Some(id));
            }
        }
    }

    fn switch_tab(&mut self, direction: isize, ctx: &egui::Context) {
        let tab_ids: Vec<Uuid> = self.tabs.iter().map(|t| t.id).collect();
        let active_id = self.tabs.get(self.active).map(|t| t.id);
        self.dock.sync_terminals(&tab_ids, active_id);
        if self.dock.terminal_leaf_count() > 1 {
            if let Some(next_id) = self.dock.switch_terminal_tab(direction)
                && let Some(idx) = self.tabs.iter().position(|t| t.id == next_id)
            {
                self.active = idx;
                self.tabs[idx].focus = true;
                self.ai_command = None;
                ctx.request_repaint();
            }
        } else if self.tabs.len() > 1 {
            self.active = adjacent_tab(self.active, self.tabs.len(), direction);
            self.tabs[self.active].focus = true;
            self.ai_command = None;
            ctx.request_repaint();
        }
    }

    fn apply_terminal_layout(&mut self, layout: TerminalLayout) {
        self.terminal_layout = layout;
        let tab_ids: Vec<Uuid> = self.tabs.iter().map(|t| t.id).collect();
        let active_id = self.tabs.get(self.active).map(|t| t.id);
        self.dock.sync_terminals(&tab_ids, active_id);
        match layout {
            TerminalLayout::Single => {
                self.dock.merge_all_terminals(&tab_ids, active_id);
            }
            TerminalLayout::Columns => {
                self.dock.merge_all_terminals(&tab_ids, active_id);
                let second = self
                    .tabs
                    .iter()
                    .find(|t| Some(t.id) != active_id)
                    .map(|t| t.id);
                self.dock
                    .split_focused_terminal(crate::dock_layout::SplitAxis::Horizontal, second);
            }
            TerminalLayout::Rows => {
                self.dock.merge_all_terminals(&tab_ids, active_id);
                let second = self
                    .tabs
                    .iter()
                    .find(|t| Some(t.id) != active_id)
                    .map(|t| t.id);
                self.dock
                    .split_focused_terminal(crate::dock_layout::SplitAxis::Vertical, second);
            }
            TerminalLayout::Grid => {
                self.dock.merge_all_terminals(&tab_ids, active_id);
                let others: Vec<Uuid> = self
                    .tabs
                    .iter()
                    .filter(|t| Some(t.id) != active_id)
                    .map(|t| t.id)
                    .collect();
                self.dock.split_focused_terminal(
                    crate::dock_layout::SplitAxis::Horizontal,
                    others.first().copied(),
                );
                self.dock.split_focused_terminal(
                    crate::dock_layout::SplitAxis::Vertical,
                    others.get(1).copied(),
                );
            }
        }
        self.ai_command = None;
        if let Some(tab) = self.tabs.get_mut(self.active) {
            tab.focus = true;
        }
    }

    fn start_connection(
        &mut self,
        ctx: &egui::Context,
        mut profile: Profile,
        secret: String,
        reconnect_tab: Option<Uuid>,
    ) -> Option<&mut Tab> {
        if let Some(saved) = self.config.profiles.iter().find(|p| p.id == profile.id) {
            profile.keep_alive = saved.keep_alive.clone();
        }
        let index = self.prepare_connection_tab(profile.clone(), reconnect_tab)?;
        let tab = &mut self.tabs[index];
        let adapter = TerminalAdapter {
            terminal: tab.terminal.clone(),
            ctx: ctx.clone(),
        };
        tab.connection = Some(if profile.protocol == Protocol::Serial {
            rshell_core::serial::connect(self.runtime.handle(), profile.serial.clone(), adapter)
        } else if profile.protocol == Protocol::Telnet {
            rshell_core::telnet::connect(self.runtime.handle(), profile, adapter)
        } else {
            ssh::connect(
                self.runtime.handle(),
                profile,
                secret,
                self.config.clone(),
                adapter,
            )
        });
        tab.status = "连接中".into();
        if reconnect_tab.is_none()
            && let Some(id) = self.startup_local_tab.take()
        {
            close_startup_local_tab(&mut self.tabs, &mut self.active, id);
            return self.tabs.get_mut(self.active);
        }
        self.tabs.get_mut(index)
    }

    fn poll(&mut self) {
        let mut recent = Vec::new();
        let mut jump_reconnects = Vec::new();
        let mut shell_ssh_requests = Vec::new();
        for tab in &mut self.tabs {
            let mut remote_finished = false;
            let mut connection_error = None;
            if let Some(connection) = &mut tab.connection {
                while let Ok(event) = connection.events.try_recv() {
                    match event {
                        ssh::Event::OpenSsh(target) => {
                            if tab.local && tab.local_shell == rshell_core::local::Shell::Builtin {
                                shell_ssh_requests.push((tab.id, target));
                            }
                        }
                        ssh::Event::TransferPrompt { upload, reply } => {
                            if tab.jumpserver.is_some() {
                                let _ = reply.send(None);
                                tab.status = "JumpServer 会话暂未启用 ZMODEM 传输".into();
                                continue;
                            }
                            tab.status = "等待选择 ZMODEM 文件 / 目录".into();
                            self.runtime.spawn(async move {
                                let dialog = rfd::AsyncFileDialog::new();
                                let selected = if upload {
                                    dialog.set_title("rz：选择要上传的文件").pick_file().await
                                } else {
                                    dialog
                                        .set_title("sz：选择接收目录（不覆盖同名文件）")
                                        .pick_folder()
                                        .await
                                };
                                let _ = reply.send(selected.map(|f| f.path().to_owned()));
                            });
                        }
                        ssh::Event::Status(status) => tab.status = status,
                        ssh::Event::Tunnels(statuses) => tab.tunnel_statuses = statuses,
                        ssh::Event::Connected => {
                            tab.connected = true;
                            tab.ssh_auth_waiting = false;
                            tab.ssh_auth_pending_code = None;
                            tab.status = if let Some(reference) = &tab.jumpserver {
                                format!(
                                    "已连接 · {}@{} · 经 {}:{} 中转",
                                    reference.account,
                                    reference.asset.name,
                                    reference.settings.ssh_host,
                                    reference.settings.ssh_port
                                )
                            } else if tab.local {
                                format!(
                                    "本地 {} · {}",
                                    tab.local_shell.label(),
                                    if cfg!(windows) {
                                        "初始提示符已就绪"
                                    } else {
                                        "进程已启动"
                                    }
                                )
                            } else if tab.profile.protocol == Protocol::Telnet {
                                "已连接 · Telnet 明文".into()
                            } else if tab.profile.tunnel_only {
                                "已连接 · 仅隧道".into()
                            } else {
                                "已连接".into()
                            };
                            tab.focus = true;
                            tab.size = (0, 0);
                            if !tab.local && tab.jumpserver.is_none() {
                                recent.push(tab.profile.id);
                            }
                        }
                        ssh::Event::HostKey {
                            fingerprint,
                            public_key,
                            reply,
                            ..
                        } => {
                            tab.ssh_auth_waiting = false;
                            tab.ssh_auth_pending_code = None;
                            tab.status = "正在保存主机密钥…".into();
                            tab.host_prompt = Some(HostPrompt {
                                fingerprint,
                                public_key,
                                reply,
                            });
                        }
                        ssh::Event::AuthChallenge {
                            retry,
                            name,
                            instructions,
                            prompts,
                            reply,
                        } => {
                            let mut prompt = SshAuthPrompt::new(
                                ssh_auth_text(&name),
                                ssh_auth_text(&instructions),
                                prompts
                                    .into_iter()
                                    .map(|p| (ssh_auth_text(&p.prompt), p.echo))
                                    .collect(),
                                reply,
                            );
                            prompt.retry = retry;
                            receive_ssh_auth_challenge(
                                &mut tab.status,
                                &mut tab.ssh_auth_prompt,
                                &mut tab.ssh_auth_waiting,
                                &mut tab.ssh_auth_pending_code,
                                true,
                                prompt,
                            );
                        }
                        ssh::Event::Finished(result) => {
                            remote_finished = !tab.local && tab.connected;
                            if tab.connected
                                && result.is_err()
                                && let Some(mut reference) = tab.jumpserver.clone()
                            {
                                reference.reconnect_tab = Some(tab.id);
                                jump_reconnects.push(reference);
                            }
                            tab.connected = false;
                            tab.retry_on_enter = !tab.local && !remote_finished;
                            tab.finished = true;
                            tab.host_prompt = None;
                            tab.ssh_auth_prompt = None;
                            tab.ssh_auth_waiting = false;
                            tab.ssh_auth_pending_code = None;
                            tab.status = match result {
                                Ok(()) if tab.retry_on_enter => {
                                    "连接已取消 · 按回车重新连接".into()
                                }
                                Ok(()) => "已断开 · 按回车进入默认 Shell".into(),
                                Err(error) => {
                                    if !tab.local && tab.profile.protocol != Protocol::Serial {
                                        let stage = if remote_finished {
                                            "连接中断"
                                        } else {
                                            "连接失败"
                                        };
                                        connection_error = Some(format!("{stage}：{error}"));
                                    }
                                    if tab.retry_on_enter {
                                        format!("{error} · {}", tr("按回车重新连接"))
                                    } else {
                                        format!("{error} · 按回车进入默认 Shell")
                                    }
                                }
                            };
                            self.ai_command = None;
                        }
                    }
                }
            }
            if remote_finished && self.config.session_options.clear_scrollback_on_close {
                *tab.terminal.lock().unwrap() =
                    Terminal::with_history(tab.size.0, tab.size.1, self.config.scrollback_lines);
                tab.search_position = None;
            }
            if let Some(error) = connection_error {
                connection_diagnostic(&mut tab.terminal.lock().unwrap(), &error);
            }
            if tab
                .host_prompt
                .as_ref()
                .is_some_and(|p| p.reply.is_closed())
            {
                tab.host_prompt = None;
            }
            if tab
                .ssh_auth_prompt
                .as_ref()
                .is_some_and(|p| p.reply.is_closed())
            {
                tab.ssh_auth_prompt = None;
            }
            if tab.finished || tab.connection.is_none() {
                tab.ssh_auth_waiting = false;
                tab.ssh_auth_pending_code = None;
            }
        }
        if let Some((id, target)) = shell_ssh_requests.into_iter().next()
            && let Some(index) = self.tabs.iter().position(|tab| tab.id == id)
        {
            self.active = index;
            let mut profile = self.new_profile();
            profile.name = if target.username.is_empty() {
                target.host.clone()
            } else {
                format!("{}@{}", target.username, target.host)
            };
            profile.host = target.host;
            profile.username = target.username;
            profile.port = target.port;
            self.open_profile_editor(profile, false, Some(id));
        }
        for reference in jump_reconnects {
            self.queue_jumpserver_reconnect(reference);
        }
        if !recent.is_empty() {
            self.submit(Action::Recent(recent), Pending::Update);
        }
    }

    fn folder_tree(&mut self, ui: &mut egui::Ui, parent: Option<Uuid>) {
        let filter = self.filter.to_lowercase();
        for item in self.config.session_children(parent) {
            ui.push_id(item, |ui| match item {
                SessionDrag::Folder(id) => {
                    if folder_matches(&self.config, id, &filter) {
                        let folder = self
                            .config
                            .folders
                            .iter()
                            .find(|f| f.id == id)
                            .unwrap()
                            .clone();
                        self.folder_branch(ui, folder);
                    }
                }
                SessionDrag::Profile(id) => {
                    let profile = self
                        .config
                        .profiles
                        .iter()
                        .find(|p| p.id == id)
                        .unwrap()
                        .clone();
                    if profile_matches(&self.config, &profile, &filter) {
                        self.profile_branch(ui, profile);
                    }
                }
            });
        }
    }

    fn folder_branch(&mut self, ui: &mut egui::Ui, folder: Folder) {
        let mut state = egui::collapsing_header::CollapsingState::load_with_default_open(
            ui.ctx(),
            ui.make_persistent_id((folder.id, !self.filter.is_empty())),
            true,
        );
        if !self.filter.is_empty() {
            state.set_open(true);
        }
        let response = session_tree::folder_row(
            ui,
            &folder.name,
            state.is_open(),
            self.sessions_zoom,
            &self.config,
        );
        response.dnd_set_drag_payload(SessionDrag::Folder(folder.id));
        if response.clicked() {
            state.toggle(ui);
        }
        if let Some(action) = session_tree::drop_target(
            ui,
            &response,
            &self.config,
            Some(SessionDrag::Folder(folder.id)),
        ) {
            self.submit(action, Pending::Update);
        }
        response.context_menu(|ui| {
            if ui.button(tr("新建会话")).clicked() {
                self.open_profile_editor(
                    Profile {
                        folder_id: Some(folder.id),
                        ..self.new_profile()
                    },
                    false,
                    None,
                );
                ui.close();
            }
            if ui.button(tr("新建子文件夹")).clicked() {
                self.folder_editor = Some(FolderDraft::new(Folder {
                    id: Uuid::new_v4(),
                    name: String::new(),
                    parent_id: Some(folder.id),
                }));
                ui.close();
            }
            if ui.button(tr("重命名 / 移动文件夹")).clicked() {
                self.folder_editor = Some(FolderDraft::new(folder.clone()));
                ui.close();
            }
            let empty = !self
                .config
                .folders
                .iter()
                .any(|f| f.parent_id == Some(folder.id))
                && !self
                    .config
                    .profiles
                    .iter()
                    .any(|p| p.folder_id == Some(folder.id));
            if ui
                .add_enabled(empty, egui::Button::new(tr("删除空文件夹")))
                .on_disabled_hover_text(tr("请先移动会话和子文件夹"))
                .clicked()
            {
                self.submit(Action::DeleteFolder(folder.id), Pending::Update);
                ui.close();
            }
        });
        let body =
            state.show_body_indented(&response, ui, |ui| self.folder_tree(ui, Some(folder.id)));
        if let Some(inner) = body {
            let guide_x = response.rect.left() + 9.0 * self.sessions_zoom;
            let top = inner.response.rect.top() + 2.0;
            let bottom = inner.response.rect.bottom() - 2.0;
            if bottom > top {
                let guide_color = ui
                    .visuals()
                    .weak_text_color()
                    .gamma_multiply(if ui.visuals().dark_mode { 0.22 } else { 0.26 });
                ui.painter().line_segment(
                    [egui::pos2(guide_x, top), egui::pos2(guide_x, bottom)],
                    egui::Stroke::new(1.0, guide_color),
                );
            }
        }
    }

    fn profile_branch(&mut self, ui: &mut egui::Ui, profile: Profile) {
        let target = session_tree::SearchTarget::Profile(profile.id);
        let selected = if ui.memory(|m| m.has_focus(egui::Id::unique("session_search"))) {
            self.session_search.is_selected(&target)
        } else {
            self.tabs
                .get(self.active)
                .is_some_and(|tab| !tab.local && tab.profile.id == profile.id)
        };
        let is_live = self
            .tabs
            .iter()
            .any(|t| !t.local && t.connected && t.profile.id == profile.id);
        let response = session_row(
            ui,
            &profile,
            selected,
            is_live,
            self.sessions_zoom,
            &self.config,
        )
        .on_hover_text(format!(
            "{} · {}",
            profile.endpoint(),
            self.config.folder_path(profile.folder_id)
        ));
        self.session_search.row(target, &response);
        response.dnd_set_drag_payload(SessionDrag::Profile(profile.id));
        if let Some(action) = session_tree::drop_target(
            ui,
            &response,
            &self.config,
            Some(SessionDrag::Profile(profile.id)),
        ) {
            self.submit(action, Pending::Update);
        }
        if response.clicked() {
            self.open_profile(profile.clone());
        }
        response.context_menu(|ui| {
            let pinned = self.config.shortcut_profiles.contains(&profile.id);
            if ui
                .button(if pinned {
                    tr("从快捷栏移除")
                } else {
                    tr("添加到快捷栏")
                })
                .clicked()
            {
                self.submit(
                    Action::SetShortcut {
                        id: profile.id,
                        enabled: !pinned,
                    },
                    Pending::Update,
                );
                ui.close();
            }
            if ui.button(tr("编辑会话")).clicked() {
                self.open_profile_editor(profile.clone(), false, None);
                ui.close();
            }
            if ui.button(tr("复制会话")).clicked() {
                let mut copy = profile.clone();
                copy.id = Uuid::new_v4();
                copy.name.push_str(" 副本");
                copy.remember_secret = false;
                copy.login_command_enabled = false;
                self.open_profile_editor(copy, false, None);
                ui.close();
            }
            if ui.button(tr("导出全部会话 (.rsh)…")).clicked() {
                self.choose_session_file(ui.ctx(), Some(false));
                ui.close();
            }
            if ui
                .add_enabled(
                    self.config
                        .profiles
                        .iter()
                        .any(|p| p.protocol != Protocol::Serial),
                    egui::Button::new(tr("导出全部给 Xshell (.xts)…")),
                )
                .clicked()
            {
                self.choose_session_file(ui.ctx(), Some(true));
                ui.close();
            }
            ui.menu_button(tr("移动到文件夹"), |ui| {
                let mut destination = profile.folder_id;
                folder_picker(
                    ui,
                    &self.config,
                    &mut destination,
                    ("move_profile", profile.id),
                );
                if destination != profile.folder_id {
                    self.submit(
                        Action::MoveProfile {
                            id: profile.id,
                            folder_id: destination,
                        },
                        Pending::Update,
                    );
                    ui.close();
                }
            });
            if ui.button(tr("删除会话配置")).clicked() {
                self.delete = Some(profile.id);
                ui.close();
            }
        });
    }

    fn folder_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut draft) = self.folder_editor.take() else {
            return;
        };
        let mut open = true;
        let mut save = false;
        let mut cancel = false;
        let dark = !self.config.light_theme;
        let folder = &mut draft.value;
        let window = egui::Window::new(tr("文件夹设置"))
            .id(egui::Id::unique("folder_editor"))
            .frame(settings_view::modern_window_frame(ctx, &self.config))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(360.0)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                settings_view::dialog_style(ui, self.config.ui_font_size);
                settings_view::settings_card(ui, &self.config, |ui| {
                    ui.weak(tr("文件夹名称"));
                    ui.add(
                        egui::TextEdit::singleline(&mut folder.name)
                            .desired_width(ui.available_width()),
                    );
                    ui.add_space(4.0);
                    ui.weak(tr("父文件夹"));
                    folder_picker(ui, &self.config, &mut folder.parent_id, "parent_folder");
                });
                ui.separator();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let primary = settings_view::primary_button(&self.config, dark, tr("保存"));
                    save = ui.add(primary).clicked();
                    cancel = ui.button(tr("取消")).clicked();
                });
            });
        if save {
            if !self.submit(
                Action::SaveFolder(folder.clone()),
                Pending::Folder(draft.clone()),
            ) {
                self.folder_editor = Some(draft);
            }
        } else if open
            && !cancel
            && (draft.value != draft.original || !settings_view::outside_press(&window))
        {
            self.folder_editor = Some(draft);
        }
    }

    fn open_profile(&mut self, profile: Profile) {
        self.open_profile_editor(profile, true, None);
    }

    fn open_profile_editor(
        &mut self,
        profile: Profile,
        connect_after_load: bool,
        reconnect_tab: Option<Uuid>,
    ) {
        if self.profile_saving() {
            self.message = "正在保存会话，请等待完成".into();
            return;
        }
        let mut editor = Editor::new(profile);
        if reconnect_tab.is_some()
            && let Some(saved) = self
                .config
                .profiles
                .iter()
                .find(|p| p.id == editor.profile.id)
        {
            editor.profile.login_command_enabled = saved.login_command_enabled
                && saved.protocol == editor.profile.protocol
                && saved.endpoint() == editor.profile.endpoint();
            editor
                .profile
                .login_command
                .clone_from(&saved.login_command);
        }
        editor.original = editor.profile.clone();
        editor.connect_after_load = connect_after_load;
        editor.reconnect_tab = reconnect_tab;
        if editor.profile.protocol == Protocol::Ssh
            && editor.profile.remember_secret
            && self
                .config
                .profiles
                .iter()
                .any(|p| p.id == editor.profile.id)
        {
            editor.loading = self.submit(
                Action::ReadSecret(editor.profile.id),
                Pending::ReadSecret {
                    generation: editor.generation,
                },
            );
        }
        self.editor = Some(editor);
    }

    fn editor(&mut self, ctx: &egui::Context) {
        if self.editor.is_some() && (!self.keys.loaded || self.keys.refresh_requested) {
            self.refresh_user_keys(ctx.clone());
        }
        let Some(editor) = &mut self.editor else {
            return;
        };
        if let Some(picker) = &editor.picker {
            match picker.try_recv() {
                Ok(path) => {
                    if let Some(path) = path {
                        editor.profile.key_path = path.to_string_lossy().into_owned();
                    }
                    editor.picker = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => editor.picker = None,
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        if let Some(scan) = &editor.port_scan {
            match scan.try_recv() {
                Ok(result) => {
                    match result {
                        Ok(ports) => {
                            editor.serial_ports = ports;
                            editor.port_error.clear();
                        }
                        Err(e) => editor.port_error = e,
                    }
                    editor.port_scan = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    editor.port_scan = None;
                    editor.port_error = "串口枚举任务已结束".into();
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        let mut action = 0;
        let mut open = true;
        let config_snapshot = self.config.clone();
        let dark = !config_snapshot.light_theme;
        let surface = crate::ui_appearance::modern_surface(&config_snapshot, dark);
        let palette = crate::ui_appearance::colors(&config_snapshot, dark);
        let saved = config_snapshot
            .profiles
            .iter()
            .any(|profile| profile.id == editor.profile.id);
        let window = egui::Window::new(if saved { tr("编辑会话") } else { tr("新建会话") })
            .id(egui::Id::unique("session_editor"))
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .frame(settings_view::modern_window_frame(ctx, &config_snapshot))
            .default_width(860.0)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                settings_view::dialog_style(ui, config_snapshot.ui_font_size);
                if editor.loading {
                    settings_view::settings_card(ui, &config_snapshot, |ui| {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(tr("正在后台读取 RShell 加密凭据…"));
                        });
                        if ui.button(tr("取消")).clicked() {
                            action = 4;
                        }
                    });
                    return;
                }
                ui.horizontal_top(|ui| {
                    let nav_width = 162.0_f32;
                    egui::Frame::NONE
                        .fill(crate::ui_appearance::color(palette.sidebar))
                        .stroke(surface.subtle_stroke)
                        .corner_radius(surface.corners.card)
                        .inner_margin(egui::Margin::same(8))
                        .show(ui, |ui| {
                            ui.vertical(|ui| {
                                ui.set_width(nav_width);
                                ui.set_min_height((ctx.content_rect().height() - 170.0).clamp(250.0, 490.0));
                                ui.spacing_mut().item_spacing.y = 3.0;
                                ui.horizontal(|ui| {
                                    ui.add_space(6.0);
                                    ui.label(
                                        RichText::new(tr("连接方式"))
                                            .size((config_snapshot.ui_font_size - 2.0).max(10.0))
                                            .color(ui.visuals().weak_text_color()),
                                    );
                                });
                                ui.add_space(4.0);
                                use crate::composer_icons::Icon;
                                let is_ssh = editor.profile.protocol == Protocol::Ssh;
                                if settings_view::draw_nav_item(
                                    ui,
                                    &config_snapshot,
                                    Icon::Server,
                                    "SSH",
                                    is_ssh && !editor.tunnel_settings,
                                    nav_width,
                                ) {
                                    editor.profile.protocol = Protocol::Ssh;
                                    editor.tunnel_settings = false;
                                    if !is_ssh && editor.profile.port == 23 {
                                        editor.profile.port = 22;
                                    }
                                }
                                if is_ssh && settings_view::draw_nav_item(
                                    ui,
                                    &config_snapshot,
                                    Icon::Transfer,
                                    tr("SSH 隧道"),
                                    editor.tunnel_settings,
                                    nav_width,
                                ) {
                                    editor.tunnel_settings = true;
                                }
                                ui.add_space(4.0);
                                if settings_view::draw_nav_item(
                                    ui,
                                    &config_snapshot,
                                    Icon::Network,
                                    tr("Telnet（明文）"),
                                    editor.profile.protocol == Protocol::Telnet,
                                    nav_width,
                                ) {
                                    editor.profile.protocol = Protocol::Telnet;
                                    editor.tunnel_settings = false;
                                    if editor.profile.port == 22 {
                                        editor.profile.port = 23;
                                    }
                                }
                                if settings_view::draw_nav_item(
                                    ui,
                                    &config_snapshot,
                                    Icon::Terminal,
                                    tr("串口 (Serial)"),
                                    editor.profile.protocol == Protocol::Serial,
                                    nav_width,
                                ) {
                                    editor.profile.protocol = Protocol::Serial;
                                    editor.tunnel_settings = false;
                                }
                                ui.add_space(6.0);
                                ui.separator();
                                ui.add_space(4.0);
                                if settings_view::draw_nav_item(
                                    ui,
                                    &config_snapshot,
                                    Icon::ShieldCheck,
                                    "JumpServer",
                                    false,
                                    nav_width,
                                ) {
                                    action = 5;
                                }
                            });
                        });
                    ui.add_space(8.0);
                    ui.vertical(|ui| {
                        let max_scroll_h = (ctx.content_rect().height() - 150.0).clamp(270.0, 600.0);
                        egui::ScrollArea::vertical()
                            .id_salt("session_fields")
                            .max_height(max_scroll_h)
                            .show(ui, |ui| {
                                if editor.tunnel_settings
                                    && editor.profile.protocol == Protocol::Ssh
                                {
                                    crate::tunnel_view::settings(
                                        ui,
                                        &config_snapshot,
                                        &mut editor.profile,
                                    );
                                    return;
                                }
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 8.0;
                                    ui.add(crate::composer_icons::image_sized(
                                        crate::composer_icons::Icon::Server,
                                        18.0,
                                        surface.accent,
                                    ));
                                    ui.label(
                                        RichText::new(tr("连接设置"))
                                            .size(config_snapshot.ui_font_size + 4.5)
                                            .strong()
                                            .color(ui.visuals().strong_text_color()),
                                    );
                                });
                                ui.label(
                                    RichText::new(tr(
                                        "选择 SSH、Telnet 或串口，连接后将在新标签打开。",
                                    ))
                                    .size((config_snapshot.ui_font_size - 1.0).max(11.0))
                                    .weak(),
                                );
                                ui.add_space(6.0);
                                settings_view::settings_card(ui, &config_snapshot, |ui| {
                                    egui::Grid::new("profile_fields")
                                        .num_columns(2)
                                        .spacing([20.0, 9.0])
                                        .show(ui, |ui| {
                                            ui.label(tr("名称"));
                                            ui.text_edit_singleline(&mut editor.profile.name);
                                            ui.end_row();
                                            ui.label(tr("文件夹"));
                                            folder_picker(
                                                ui,
                                                &config_snapshot,
                                                &mut editor.profile.folder_id,
                                                "profile_folder",
                                            );
                                            ui.end_row();
                                            if editor.profile.protocol == Protocol::Serial {
                                                editor.secret.zeroize();
                                                editor.profile.remember_secret = false;
                                                editor.loaded_identity = None;
                                                serial_fields(ui, editor, ctx);
                                                return;
                                            }
                                            ui.label(tr("主机 / IP"));
                                            ui.text_edit_singleline(&mut editor.profile.host);
                                            ui.end_row();
                                            ui.label(tr("端口"));
                                            ui.add_sized(
                                                [160.0, ui.spacing().interact_size.y],
                                                egui::DragValue::new(&mut editor.profile.port)
                                                    .range(1..=65535),
                                            ).on_hover_cursor(egui::CursorIcon::Text);
                                            ui.end_row();
                                            ui.label(tr("用户名"));
                                            ui.text_edit_singleline(&mut editor.profile.username);
                                            ui.end_row();
                                            if editor.profile.protocol == Protocol::Telnet {
                                                editor.secret.zeroize();
                                                editor.profile.remember_secret = false;
                                                editor.loaded_identity = None;
                                                ui.label(tr("登录说明"));
                                                ui.label(tr("Telnet 不加密；用户名仅作备注，账号和密码请在终端手动输入。"));
                                                ui.end_row();
                                                return;
                                            }
                                            ui.label(tr("认证"));
                                            let is_password =
                                                editor.profile.auth == AuthMethod::Password;
                                            if let Some(next_pw) = settings_view::segmented_pills(
                                                ui,
                                                &config_snapshot,
                                                "session_auth_method",
                                                is_password,
                                                &[(true, tr("密码")), (false, tr("私钥"))],
                                            ) {
                                                editor.profile.auth = if next_pw {
                                                    AuthMethod::Password
                                                } else {
                                                    AuthMethod::PrivateKey
                                                };
                                            }
                                            ui.end_row();
                                            let selected_managed_key = if editor.profile.auth
                                                == AuthMethod::PrivateKey
                                            {
                                                self.keys.items.iter().find(|item| {
                                                    item.path.to_string_lossy()
                                                        == editor.profile.key_path
                                                })
                                            } else {
                                                None
                                            };
                                            let selected_key_encrypted = selected_managed_key
                                                .is_some_and(|item| item.encrypted);
                                            if editor.profile.auth == AuthMethod::PrivateKey {
                                                ui.label(tr("用户密钥"));
                                                ui.horizontal(|ui| {
                                                    egui::ComboBox::from_id_salt("session_user_key")
                                                        .width(280.0)
                                                        .selected_text(
                                                            selected_managed_key
                                                                .map(|item| item.name.as_str())
                                                                .unwrap_or(tr("选择已生成 / 导入的密钥")),
                                                        )
                                                        .show_ui(ui, |ui| {
                                                            for item in &self.keys.items {
                                                                let path = item.path.to_string_lossy().into_owned();
                                                                let label = if item.encrypted {
                                                                    if crate::i18n::is_en() {
                                                                        format!("{} · {} (passphrase)", item.name, item.algorithm)
                                                                    } else {
                                                                        format!("{} · {}（有密码）", item.name, item.algorithm)
                                                                    }
                                                                } else {
                                                                    format!("{} · {}", item.name, item.algorithm)
                                                                };
                                                                if ui.selectable_label(editor.profile.key_path == path, label)
                                                                    .on_hover_text(&item.fingerprint).clicked() {
                                                                    editor.profile.key_path = path;
                                                                    editor.secret.zeroize();
                                                                    editor.loaded_identity = None;
                                                                    editor.profile.remember_secret = false;
                                                                    editor.focus_secret = item.encrypted;
                                                                }
                                                            }
                                                            if self.keys.items.is_empty() { ui.weak(tr("暂无密钥，请先在用户密钥管理器生成或导入")); }
                                                        });
                                                    if ui.button(tr("刷新")).clicked() { self.keys.refresh_requested = true; }
                                                });
                                                ui.end_row();
                                                ui.label("");
                                                ui.vertical(|ui| {
                                                    ui.weak(if selected_key_encrypted {
                                                        tr("该托管密钥已设置密码，连接时需填写私钥口令（可勾选下方记住）")
                                                    } else if selected_managed_key.is_some() {
                                                        tr("该托管密钥未设置密码，私钥口令可留空")
                                                    } else {
                                                        tr("托管密钥与外部私钥均支持口令保护；未加密的私钥口令可留空")
                                                    });
                                                    if self.keys.task.is_some() { ui.label(tr("正在加载用户密钥…")); }
                                                    else if self.keys.notice != "操作完成" && !self.keys.notice.is_empty() { ui.label(tr(&self.keys.notice)); }
                                                });
                                                ui.end_row();
                                                ui.label(tr("私钥路径"));
                                                ui.horizontal(|ui| {
                                                    ui.add(
                                                        egui::TextEdit::singleline(
                                                            &mut editor.profile.key_path,
                                                        )
                                                        .desired_width(280.0)
                                                        .hint_text(tr("选择私钥文件")),
                                                    );
                                                    if ui
                                                        .add_enabled(
                                                            editor.picker.is_none(),
                                                            egui::Button::new(tr("浏览…")),
                                                        )
                                                        .clicked()
                                                    {
                                                        let (tx, rx) = std::sync::mpsc::channel();
                                                        let notify = ctx.clone();
                                                        std::thread::spawn(move || {
                                                            let path = rfd::FileDialog::new()
                                                                .set_title(tr("选择 SSH 私钥"))
                                                                .pick_file();
                                                            let _ = tx.send(path);
                                                            notify.request_repaint();
                                                        });
                                                        editor.picker = Some(rx);
                                                    }
                                                });
                                                ui.end_row();
                                            }
                                            ui.label(if editor.profile.auth == AuthMethod::Password {
                                                tr("密码")
                                            } else {
                                                tr("私钥口令")
                                            });
                                            ui.horizontal(|ui| {
                                                let response = ui.add(
                                                    egui::TextEdit::singleline(&mut editor.secret)
                                                        .desired_width(280.0)
                                                        .password(!editor.show_secret)
                                                        .hint_text(
                                                            if editor.profile.auth
                                                                == AuthMethod::Password
                                                            {
                                                                tr("输入登录密码")
                                                            } else if selected_key_encrypted {
                                                                tr("请输入私钥口令")
                                                            } else {
                                                                tr("未加密的私钥可留空")
                                                            },
                                                        ),
                                                );
                                                editor.secret_edited |= response.changed();
                                                if editor.focus_secret
                                                    && !editor.profile.host.is_empty()
                                                {
                                                    response.request_focus();
                                                    editor.focus_secret = false;
                                                }
                                                if response.lost_focus()
                                                    && ui.input(|i| i.key_pressed(egui::Key::Enter))
                                                {
                                                    action = editor.enter_action();
                                                }
                                                ui.toggle_value(&mut editor.show_secret, tr("显示"));
                                                if ui
                                                    .add_enabled(
                                                        !editor.secret.is_empty(),
                                                        egui::Button::new(tr("复制")),
                                                    )
                                                    .on_hover_text(tr("复制密码或私钥口令到剪贴板"))
                                                    .clicked()
                                                {
                                                    ctx.copy_text(editor.secret.clone());
                                                }
                                            });
                                            ui.end_row();
                                            settings_view::password_length_row(ui, &editor.secret);
                                        });
                                    if editor.profile.protocol == Protocol::Ssh {
                                        settings_view::settings_card_divider(ui, &config_snapshot);
                                        login_command_fields(ui, &mut editor.profile, config_snapshot.default_shell_idle_timeout);
                                        ui.add_space(6.0);
                                        ui.checkbox(
                                            &mut editor.profile.remember_secret,
                                            tr("记住密码 / 口令，下次连接自动登录"),
                                        );
                                        let auto_save = config_snapshot
                                            .session_options
                                            .auto_save_session
                                            && config_snapshot
                                                .profiles
                                                .iter()
                                                .any(|profile| profile.id == editor.profile.id);
                                        ui.label(
                                            RichText::new(tr(if auto_save {
                                                "勾选后按 Enter 或「保存并连接」保存到 RShell 加密文件。"
                                            } else {
                                                "勾选后按 Enter 或「保存并连接」保存到 RShell 加密文件；「仅连接」不保存。"
                                            }))
                                            .small()
                                            .weak(),
                                        );
                                    }
                                });
                            });
                    });
                });
                ui.add_space(6.0);
                ui.separator();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let primary = settings_view::primary_button(
                        &config_snapshot,
                        dark,
                        tr("保存并连接"),
                    );
                    if ui.add(primary).clicked() {
                        action = 2;
                    }
                    let auto_save = config_snapshot.session_options.auto_save_session && saved;
                    if !auto_save && ui.button(tr("仅连接")).clicked() {
                        action = 3;
                    }
                    if ui.button(tr("保存会话")).clicked() {
                        action = 1;
                    }
                    let cancel = RichText::new(tr("取消")).color(ui.visuals().error_fg_color);
                    if ui.button(cancel).clicked() {
                        action = 4;
                    }
                });
            });
        if editor
            .loaded_identity
            .as_ref()
            .is_some_and(|identity| *identity != editor.identity())
        {
            editor.secret.zeroize();
            editor.loaded_identity = None;
        }
        if action == 0
            && !editor.loading
            && editor.picker.is_none()
            && !editor.secret_edited
            && editor.profile == editor.original
            && settings_view::outside_press(&window)
        {
            open = false;
        }
        if action == 5 {
            self.editor = None;
            self.jumpserver.open = true;
            return;
        }
        if !open || action == 4 {
            self.editor = None;
            return;
        }
        if action == 0 {
            return;
        }
        let editor = self.editor.as_ref().unwrap();
        if editor.loading {
            return;
        }
        if let Err(error) = editor.profile.validate() {
            self.message = error.to_string();
            return;
        }
        if (action == 2 || action == 3)
            && editor.profile.protocol == Protocol::Ssh
            && editor.profile.auth == AuthMethod::PrivateKey
            && editor.secret.is_empty()
            && self.keys.items.iter().any(|item| {
                item.encrypted && item.path.to_string_lossy() == editor.profile.key_path
            })
        {
            self.message = "该密钥已设置密码，请先输入私钥口令".into();
            if let Some(editor) = self.editor.as_mut() {
                editor.focus_secret = true;
            }
            return;
        }
        let mut editor = self.editor.take().unwrap();
        let auto_save = action == 3
            && self.config.session_options.auto_save_session
            && self
                .config
                .profiles
                .iter()
                .any(|profile| profile.id == editor.profile.id);
        if action <= 2 || auto_save {
            let action_to_save = if auto_save {
                Action::SaveProfileMetadata(editor.profile.clone())
            } else {
                Action::SaveProfile {
                    profile: editor.profile.clone(),
                    secret: Zeroizing::new(editor.secret.clone()),
                }
            };
            match self.store.submit(action_to_save) {
                Ok(id) => {
                    self.pending.insert(
                        id,
                        Pending::SaveProfile {
                            editor: Box::new(editor),
                            connect: action == 2 || auto_save,
                        },
                    );
                }
                Err(error) => {
                    self.message = error.to_string();
                    self.editor = Some(editor);
                }
            }
        } else {
            self.start_connection(
                ctx,
                editor.profile.clone(),
                std::mem::take(&mut editor.secret),
                editor.reconnect_tab,
            );
        }
    }

    fn host_editor(&mut self, ctx: &egui::Context) {
        let Some(editor) = &mut self.host_editor else {
            return;
        };
        let mut action = 0;
        let config_snapshot = self.config.clone();
        let dark = !config_snapshot.light_theme;
        let response = egui::Modal::new(egui::Id::unique("host_key_editor"))
            .frame(settings_view::modern_window_frame(ctx, &config_snapshot))
            .show(ctx, |ui| {
                settings_view::dialog_style(ui, config_snapshot.ui_font_size);
                ui.set_width(560.0);
                ui.heading(tr("独立核验主机密钥"));
                settings_view::settings_card(ui, &config_snapshot, |ui| {
                    ui.strong(format!("{}:{}", editor.original.host, editor.original.port));
                    ui.weak(tr("当前信任的指纹"));
                    ui.add(
                        egui::Label::new(RichText::new(&editor.original.fingerprint).monospace())
                            .wrap(),
                    );
                });
                settings_view::settings_card(ui, &config_snapshot, |ui| {
                    ui.label(tr(
                        "从服务器管理员或可信管理渠道取得主机公钥与 SHA-256 指纹后再更新。密钥变化的原连接仍然保持阻断，更新后需重新连接。",
                    ));
                    ui.weak(tr("主机公钥（OpenSSH 格式）"));
                    ui.add(
                        egui::TextEdit::multiline(&mut editor.public_key)
                            .desired_width(f32::INFINITY)
                            .desired_rows(3),
                    );
                    ui.weak(tr("通过可信渠道核验的指纹"));
                    ui.add(
                        egui::TextEdit::singleline(&mut editor.fingerprint)
                            .desired_width(f32::INFINITY)
                            .hint_text("SHA256:…"),
                    );
                    ui.checkbox(&mut editor.verified, tr("我已核验此次信任变更"));
                    if !editor.error.is_empty() {
                        ui.colored_label(ui.visuals().error_fg_color, &editor.error);
                    }
                    ui.weak(tr(
                        "移除信任记录后，下次连接会记录新密钥。当前连接可以继续使用。",
                    ));
                });
                ui.separator();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let primary = settings_view::primary_button(
                        &config_snapshot,
                        dark,
                        tr("核验并更新"),
                    );
                    if ui.add_enabled(editor.verified, primary).clicked() {
                        action = 1;
                    }
                    if ui
                        .add_enabled(editor.verified, egui::Button::new(tr("移除信任记录")))
                        .clicked()
                    {
                        action = 2;
                    }
                    if ui.button(tr("取消")).clicked() {
                        action = 3;
                    }
                });
            });
        if action == 3 || response.should_close() {
            self.host_editor = None;
            return;
        }
        let request = match action {
            1 => match KnownHost::verified(
                editor.original.host.clone(),
                editor.original.port,
                &editor.public_key,
                &editor.fingerprint,
            ) {
                Ok(replacement) => Action::ReplaceHost {
                    expected: editor.original.clone(),
                    replacement,
                },
                Err(error) => {
                    editor.error = error.to_string();
                    return;
                }
            },
            2 => Action::RemoveHost(editor.original.clone()),
            _ => return,
        };
        match self.store.submit(request) {
            Ok(id) => {
                self.pending.insert(
                    id,
                    Pending::HostEdit(Box::new(self.host_editor.take().unwrap())),
                );
            }
            Err(error) => self.host_editor.as_mut().unwrap().error = error.to_string(),
        }
    }

    fn trust_new_hosts(&mut self) {
        for index in 0..self.tabs.len() {
            let Some(prompt) = self.tabs[index].host_prompt.take() else {
                continue;
            };
            let profile = &self.tabs[index].profile;
            let host = match KnownHost::verified(
                profile.host.clone(),
                profile.port,
                &prompt.public_key,
                &prompt.fingerprint,
            ) {
                Ok(host) => host,
                Err(error) => {
                    self.message = error.to_string();
                    let _ = prompt.reply.send(false);
                    continue;
                }
            };
            self.submit(
                Action::TrustHost {
                    host,
                    reply: prompt.reply,
                },
                Pending::Host,
            );
        }
    }
}

// Native clipboard interception is disabled so terminal Ctrl+V reaches Vim,
// including when the clipboard is empty. Restore standard shortcuts in text fields.
fn text_edit_clipboard_shortcuts(ctx: &egui::Context, input: &mut egui::RawInput) {
    let text_focus = ctx
        .memory(|memory| memory.focused())
        .is_some_and(|id| egui::text_edit::TextEditState::load(ctx, id).is_some());
    if !text_focus {
        return;
    }
    input.events.retain_mut(|event| {
        if let egui::Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } = event
        {
            let ctrl_only = modifiers.ctrl && !modifiers.alt && !modifiers.shift;
            let shift_only = modifiers.shift && !modifiers.alt && !modifiers.ctrl;
            if *key == egui::Key::Copy
                || (ctrl_only && matches!(key, egui::Key::C | egui::Key::Insert))
            {
                *event = egui::Event::Copy;
            } else if *key == egui::Key::Cut
                || (ctrl_only && *key == egui::Key::X)
                || (shift_only && *key == egui::Key::Delete)
            {
                *event = egui::Event::Cut;
            } else if *key == egui::Key::Paste
                || (ctrl_only && *key == egui::Key::V)
                || (shift_only && *key == egui::Key::Insert)
            {
                ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
                return false;
            }
        }
        true
    });
}

pub(crate) fn read_system_clipboard_text() -> Option<String> {
    let text = arboard::Clipboard::new().ok()?.get_text().ok()?;
    let normalized = text.replace("\r\n", "\n");
    (!normalized.is_empty()).then_some(normalized)
}

fn rewrite_immediate_viewport_clipboard_events(
    events: &mut Vec<egui::Event>,
    mut read_clipboard: impl FnMut() -> Option<String>,
) {
    events.retain_mut(|event| {
        if let egui::Event::Key {
            key,
            pressed: true,
            modifiers,
            ..
        } = event
        {
            let ctrl_only = modifiers.ctrl && !modifiers.alt && !modifiers.shift;
            let shift_only = modifiers.shift && !modifiers.alt && !modifiers.ctrl;
            if *key == egui::Key::Copy
                || (ctrl_only && matches!(key, egui::Key::C | egui::Key::Insert))
            {
                *event = egui::Event::Copy;
            } else if *key == egui::Key::Cut
                || (ctrl_only && *key == egui::Key::X)
                || (shift_only && *key == egui::Key::Delete)
            {
                *event = egui::Event::Cut;
            } else if *key == egui::Key::Paste
                || (ctrl_only && *key == egui::Key::V)
                || (shift_only && *key == egui::Key::Insert)
            {
                if let Some(text) = read_clipboard() {
                    let normalized = text.replace("\r\n", "\n");
                    if !normalized.is_empty() {
                        *event = egui::Event::Paste(normalized);
                        return true;
                    }
                }
                return false;
            }
        }
        true
    });
}

// `eframe` does not invoke `App::raw_input_hook` or drain `ActionRequested::Paste`
// for immediate secondary viewports (`show_viewport_immediate`). Restore standard
// clipboard shortcuts directly in the viewport's UI pass when a TextEdit has focus.
pub(crate) fn apply_immediate_viewport_clipboard_shortcuts(ui: &mut egui::Ui) {
    let text_focus = ui
        .memory(|memory| memory.focused())
        .is_some_and(|id| egui::text_edit::TextEditState::load(ui.ctx(), id).is_some());
    if !text_focus {
        return;
    }
    ui.input_mut(|input| {
        rewrite_immediate_viewport_clipboard_events(
            &mut input.events,
            read_system_clipboard_text,
        );
    });
}

impl App {
    fn draw_sessions_body(
        &mut self,
        ui: &mut egui::Ui,
        focus_session_search: bool,
        allow_terminal_input: bool,
    ) -> (bool, bool, bool, bool) {
        let mut search_keys = (false, false, false, false);
        if !self.settings
            && self.editor.is_none()
            && self.folder_editor.is_none()
            && ui.rect_contains_pointer(ui.max_rect())
        {
            let steps = ui.input(|input| sidebar_zoom_steps(&input.events));
            if steps != 0.0 {
                let zoom = (self.sessions_zoom + steps * 0.1).clamp(0.75, 1.75);
                if zoom != self.sessions_zoom
                    && self.submit(Action::SidebarZoom(zoom), Pending::Update)
                {
                    self.sessions_zoom = zoom;
                }
                ui.input_mut(|input| input.smooth_scroll_delta = egui::Vec2::ZERO);
            }
        }
        let zoom = self.sessions_zoom;
        let mut style = (**ui.style()).clone();
        let size = navigation_size(&self.config);
        for key in [egui::TextStyle::Body, egui::TextStyle::Button] {
            style
                .text_styles
                .insert(key, egui::FontId::proportional(size));
        }
        for font in style.text_styles.values_mut() {
            font.size *= zoom;
        }
        style.spacing.interact_size *= zoom;
        style.spacing.button_padding *= zoom;
        style.spacing.item_spacing *= zoom;
        ui.set_style(style);

        let is_floating_sessions = self
            .dock
            .floating
            .iter()
            .any(|f| f.item == crate::dock_layout::DockItem::Sessions);
        if is_floating_sessions {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 3.0 * zoom;
                if crate::composer_icons::icon_button(
                    ui,
                    crate::composer_icons::Icon::Plus,
                    zoom * 0.92,
                )
                .on_hover_text(tr("新建会话"))
                .clicked()
                {
                    self.open_profile_editor(self.new_profile(), false, None);
                }
                if crate::composer_icons::icon_button(
                    ui,
                    crate::composer_icons::Icon::FolderPlus,
                    zoom * 0.92,
                )
                .on_hover_text(tr("新建文件夹"))
                .clicked()
                {
                    self.folder_editor = Some(FolderDraft::new(Folder {
                        id: Uuid::new_v4(),
                        name: String::new(),
                        parent_id: None,
                    }));
                }
                if crate::composer_icons::icon_button(
                    ui,
                    crate::composer_icons::Icon::Settings,
                    zoom * 0.92,
                )
                .on_hover_text(tr("设置"))
                .clicked()
                {
                    self.settings = true;
                }
            });
            ui.add_space(3.0 * zoom);
        }

        let search_id = egui::Id::unique("session_search");
        if focus_session_search {
            ui.memory_mut(|m| m.request_focus(search_id));
        }
        let search_focused = ui.memory(|m| m.has_focus(search_id));
        if allow_terminal_input && search_focused {
            search_keys = ui.input_mut(|i| {
                (
                    i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown),
                    i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp),
                    i.consume_key(egui::Modifiers::NONE, egui::Key::Enter),
                    i.consume_key(egui::Modifiers::NONE, egui::Key::Escape),
                )
            });
        }

        let dark = ui.visuals().dark_mode;
        let surface = crate::ui_appearance::modern_surface(&self.config, dark);
        let search_stroke = if search_focused {
            egui::Stroke::new(1.0, surface.accent)
        } else {
            surface.subtle_stroke
        };
        egui::Frame::NONE
            .fill(ui.visuals().extreme_bg_color)
            .stroke(search_stroke)
            .corner_radius(surface.corners.control)
            .inner_margin(egui::Margin::symmetric(8, 3))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 5.0 * zoom;
                    ui.add(crate::composer_icons::image_sized(
                        crate::composer_icons::Icon::Search,
                        13.0 * zoom,
                        if search_focused {
                            surface.accent
                        } else {
                            ui.visuals().weak_text_color()
                        },
                    ));
                    let has_filter = !self.filter.is_empty();
                    let kbd_hint =
                        settings_view::shortcut_label(&self.config.shortcuts.search_sessions);
                    let hint_font = egui::TextStyle::Small.resolve(ui.style());
                    let hint_width = ui
                        .painter()
                        .layout_no_wrap(
                            kbd_hint.clone(),
                            hint_font.clone(),
                            ui.visuals().weak_text_color(),
                        )
                        .size()
                        .x
                        + 10.0 * zoom;
                    let show_kbd_badge =
                        !has_filter && ui.available_width() > hint_width + 9.0 * size * zoom;
                    let trail_reserve = if has_filter {
                        20.0 * zoom
                    } else if show_kbd_badge {
                        hint_width
                    } else {
                        0.0
                    };
                    let edit_w = (ui.available_width() - trail_reserve).max(36.0);
                    let search_response = ui.add_sized(
                        [edit_w, 20.0 * zoom],
                        egui::TextEdit::singleline(&mut self.filter)
                            .id(search_id)
                            .frame(egui::Frame::NONE)
                            .hint_text(tr("搜索主机、IP…")),
                    );
                    if search_response.changed() {
                        self.session_search.selected = None;
                    }
                    if has_filter {
                        let (x_rect, x_resp) = ui.allocate_exact_size(
                            egui::vec2(16.0 * zoom, 16.0 * zoom),
                            egui::Sense::click(),
                        );
                        if x_resp.hovered() {
                            ui.painter().rect_filled(x_rect, 4.0, surface.pill_bg);
                        }
                        crate::composer_icons::image_sized(
                            crate::composer_icons::Icon::X,
                            11.0 * zoom,
                            ui.visuals().weak_text_color(),
                        )
                        .paint_at(
                            ui,
                            egui::Rect::from_center_size(
                                x_rect.center(),
                                egui::vec2(11.0 * zoom, 11.0 * zoom),
                            ),
                        );
                        if x_resp.on_hover_text(tr("清除搜索")).clicked() {
                            self.filter.clear();
                            self.session_search.selected = None;
                        }
                    } else if show_kbd_badge {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.label(
                                RichText::new(kbd_hint)
                                    .font(hint_font)
                                    .color(ui.visuals().weak_text_color()),
                            );
                        });
                    }
                });
            });
        ui.add_space(5.0 * zoom);
        ui.spacing_mut().item_spacing.y = (1.0 * surface.density.scale) * zoom;
        ui.spacing_mut().interact_size.y = surface.density.session_row_height * zoom;
        ui.spacing_mut().indent = 16.0 * zoom;
        ui.visuals_mut().collapsing_header_frame = false;
        ui.visuals_mut().widgets.inactive.bg_stroke = egui::Stroke::NONE;
        ui.visuals_mut().widgets.hovered.bg_stroke = egui::Stroke::NONE;
        ui.visuals_mut().widgets.active.bg_stroke = egui::Stroke::NONE;
        egui::ScrollArea::vertical()
            .id_salt("dock_sessions_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                session_tree::auto_scroll(ui);
                let total_count = self.config.profiles.len();
                let root_label = format!("{} ({total_count})", tr("所有会话"));
                let root = egui::CollapsingHeader::new(
                    RichText::new(root_label).color(ui.visuals().text_color()),
                )
                .id_salt(("all_sessions", !self.filter.is_empty()))
                .default_open(true)
                .open(if self.filter.is_empty() {
                    None
                } else {
                    Some(true)
                })
                .show(ui, |ui| self.folder_tree(ui, None));
                self.jumpserver_tree(ui);
                if let Some(action) =
                    session_tree::drop_target(ui, &root.header_response, &self.config, None)
                {
                    self.submit(action, Pending::Update);
                }
                if self.config.profiles.is_empty() {
                    ui.add_space(16.0);
                    ui.label(RichText::new(tr("保存常用服务器")).strong());
                    ui.label(
                        RichText::new(tr(
                            "新建会话可配置 SSH 或串口。\n内置 Shell 支持 Bash 兼容语法：",
                        ))
                        .weak(),
                    );
                    ui.code("ssh user@host");
                }
            });
        search_keys
    }

    fn draw_sftp_body(&mut self, ui: &mut egui::Ui) {
        let target_index = self
            .tabs
            .get(self.active)
            .is_some_and(|t| {
                t.jumpserver.is_none()
                    && !t.local
                    && t.profile.protocol == Protocol::Ssh
                    && (t.connected || t.transfer.open)
            })
            .then_some(self.active)
            .or_else(|| {
                self.tabs.iter().position(|t| {
                    t.jumpserver.is_none()
                        && !t.local
                        && t.profile.protocol == Protocol::Ssh
                        && (t.connected || t.transfer.open)
                })
            });
        if let Some(index) = target_index {
            let runtime = self.runtime.handle().clone();
            let tab = &mut self.tabs[index];
            let title = tab.title.clone();
            tab.transfer
                .show_embedded(ui, &runtime, tab.connection.as_ref(), &title);
            return;
        }
        ui.vertical_centered(|ui| {
            ui.add_space(28.0);
            ui.label(RichText::new(tr("SFTP 文件传输")).strong());
            ui.add_space(6.0);
            if self
                .tabs
                .get(self.active)
                .is_some_and(|t| t.jumpserver.is_some())
            {
                ui.weak(tr(
                    "JumpServer 会话的 SFTP 尚未验收，请使用 JumpServer 文件管理。",
                ));
            } else {
                ui.weak(tr("请先连接 SSH 会话，再在此处浏览与传输远程文件。"));
                ui.add_space(10.0);
                if ui.button(tr("新建 SSH 会话…")).clicked() {
                    self.open_profile_editor(self.new_profile(), false, None);
                }
            }
        });
    }

    #[allow(clippy::type_complexity)]
    fn draw_dock_workspace(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        allow_terminal_input: bool,
        focus_session_search: bool,
    ) -> ((bool, bool, bool, bool), bool, Option<(Uuid, String)>) {
        use crate::composer_icons::{Icon, image};
        use crate::dock_layout::{
            DockDragPayload, DockItem, DockNode, DockWorkspace, DropSide, DropTarget,
            EDGE_STRIP_WIDTH, EdgeSide, SplitAxis, draw_collapse_hint, draw_drop_overlay,
            draw_edge_strip, draw_popout_hint,
        };

        let mut search_keys = (false, false, false, false);
        let mut local_reopen = false;
        let mut selection_for_ai = None;

        let tab_ids: Vec<Uuid> = self.tabs.iter().map(|t| t.id).collect();
        let active_id = self.tabs.get(self.active).map(|t| t.id);
        self.dock.sync_terminals(&tab_ids, active_id);

        let dark = ui.visuals().dark_mode;
        let surface = crate::ui_appearance::modern_surface(&self.config, dark);

        if self.show_ai_chat && self.ai_maximized {
            egui::Frame::NONE
                .fill(surface.card_bg)
                .inner_margin(8.0)
                .show(ui, |ui| {
                    self.draw_ai_chat_body(ui);
                });
            if !self.show_ai_chat {
                self.ai_maximized = false;
                self.dock.remove_item(DockItem::AiChat);
            }
            return (search_keys, local_reopen, selection_for_ai);
        }

        let full_rect = ui.available_rect_before_wrap();
        ui.painter().rect_filled(full_rect, 0.0, surface.canvas_bg);
        let gap = surface.density.dock_gap;
        let mut padded = full_rect.shrink(gap);
        padded.min.y = full_rect.top();

        let left_items: Vec<DockItem> = self
            .dock
            .collapsed
            .iter()
            .filter_map(|(item, side)| (*side == EdgeSide::Left).then_some(*item))
            .collect();
        let right_items: Vec<DockItem> = self
            .dock
            .collapsed
            .iter()
            .filter_map(|(item, side)| (*side == EdgeSide::Right).then_some(*item))
            .collect();

        let mut tree_rect = padded;
        if !left_items.is_empty() {
            let strip = egui::Rect::from_min_max(
                tree_rect.min,
                egui::pos2(tree_rect.left() + EDGE_STRIP_WIDTH, tree_rect.bottom()),
            );
            if let Some(item) = draw_edge_strip(
                ui,
                strip,
                EdgeSide::Left,
                &left_items,
                surface.card_bg,
                surface.border,
                surface.accent,
            ) {
                self.dock.restore_from_edge(item);
            }
            tree_rect.min.x += EDGE_STRIP_WIDTH + 6.0;
        }
        if !right_items.is_empty() {
            let strip = egui::Rect::from_min_max(
                egui::pos2(tree_rect.right() - EDGE_STRIP_WIDTH, tree_rect.top()),
                tree_rect.max,
            );
            if let Some(item) = draw_edge_strip(
                ui,
                strip,
                EdgeSide::Right,
                &right_items,
                surface.card_bg,
                surface.border,
                surface.accent,
            ) {
                self.dock.restore_from_edge(item);
            }
            tree_rect.max.x -= EDGE_STRIP_WIDTH + 6.0;
        }

        let (leaf_rects, split_handles) = self.dock.compute_rects_with_gap(tree_rect, gap);
        let mut resizing = false;

        for handle in &split_handles {
            let hit = handle.rect.expand(1.5);
            let resp = ui.interact(
                hit,
                egui::Id::unique(("dock_split", handle.split_id)),
                egui::Sense::drag(),
            );
            if resp.hovered() || resp.dragged() {
                ui.ctx().set_cursor_icon(match handle.axis {
                    SplitAxis::Horizontal => egui::CursorIcon::ResizeHorizontal,
                    SplitAxis::Vertical => egui::CursorIcon::ResizeVertical,
                });
                let bar = match handle.axis {
                    SplitAxis::Horizontal => egui::Rect::from_center_size(
                        handle.rect.center(),
                        egui::vec2(2.0, (handle.rect.height() - 16.0).max(16.0)),
                    ),
                    SplitAxis::Vertical => egui::Rect::from_center_size(
                        handle.rect.center(),
                        egui::vec2((handle.rect.width() - 16.0).max(16.0), 2.0),
                    ),
                };
                ui.painter().rect_filled(bar, 1.0, surface.accent);
            }
            if resp.dragged() {
                resizing = true;
                if let Some(pos) = resp.interact_pointer_pos() {
                    let raw_ratio = match handle.axis {
                        SplitAxis::Horizontal => {
                            (pos.x - handle.parent_rect.left())
                                / handle.parent_rect.width().max(1.0)
                        }
                        SplitAxis::Vertical => {
                            (pos.y - handle.parent_rect.top())
                                / handle.parent_rect.height().max(1.0)
                        }
                    };
                    if let Some((item, side)) =
                        DockWorkspace::detect_edge_collapse(handle, raw_ratio)
                    {
                        self.dock_collapse_candidate = Some((item, side));
                        draw_collapse_hint(ui, tree_rect, item, side, surface.accent);
                    } else {
                        self.dock_collapse_candidate = None;
                        self.dock.set_split_ratio(handle.split_id, raw_ratio);
                    }
                }
            }
            if resp.drag_stopped()
                && let Some((item, side)) = self.dock_collapse_candidate.take()
            {
                self.dock.collapse_to_edge(item, side);
            }
        }

        let drag_payload = egui::DragAndDrop::payload::<DockDragPayload>(ctx).map(|p| *p);
        let dock_allow_input = allow_terminal_input && !resizing && drag_payload.is_none();

        let mut pending_tab_action: Option<(usize, TabAction)> = None;
        let mut pending_reconnect: Option<usize> = None;
        let mut pending_edit_tab: Option<usize> = None;
        let mut pending_disconnect: Option<usize> = None;
        let mut pending_split: Option<(Uuid, DropSide)> = None;
        let mut pending_close_empty: Option<Uuid> = None;
        let mut pending_open_empty: Option<Uuid> = None;
        let mut pending_remove: Option<DockItem> = None;
        let mut pending_collapse: Option<(DockItem, EdgeSide)> = None;
        let mut pending_float: Option<(DockItem, egui::Rect)> = None;
        let mut pending_popout_history: Option<Option<egui::Pos2>> = None;
        let mut pending_activate: Option<(Uuid, DockItem)> = None;
        let mut pending_new_session = false;
        let mut pending_new_folder = false;
        let mut pending_open_settings = false;
        type HeaderDropZone = (Uuid, egui::Rect, Vec<(DockItem, egui::Rect)>);
        let mut header_drop_zones: Vec<HeaderDropZone> = Vec::new();

        let tab_count = self.tabs.len();
        let has_local = self.tabs.iter().any(|tab| tab.local);
        let has_disconnected = self
            .tabs
            .iter()
            .any(|tab| !tab.local && tab.finished && !tab.connected);

        let top_right_leaf = if !self.config.chrome.window_controls && !self.config.chrome.shortcuts
        {
            let min_top = leaf_rects
                .iter()
                .map(|(_, r)| r.top())
                .fold(f32::INFINITY, f32::min);
            leaf_rects
                .iter()
                .filter(|(_, r)| r.top() <= min_top + 4.0)
                .max_by(|(_, a), (_, b)| a.right().total_cmp(&b.right()))
                .map(|(id, _)| *id)
        } else {
            None
        };

        for (leaf_id, rect) in &leaf_rects {
            let Some(DockNode::Leaf { items, active, .. }) = self.dock.find_node(*leaf_id).cloned()
            else {
                continue;
            };
            let is_focused = self.dock.focused_leaf == Some(*leaf_id);
            let subtle_border = egui::Stroke::new(
                surface.border.width,
                surface.border.color.gamma_multiply(0.20),
            );
            let card_stroke = if is_focused {
                egui::Stroke::new(1.0, surface.accent.gamma_multiply(0.25))
            } else {
                subtle_border
            };
            ui.painter().rect(
                *rect,
                egui::CornerRadius::same(surface.corners.card.min(14)),
                surface.card_bg,
                card_stroke,
                egui::StrokeKind::Inside,
            );

            // Track click focus on card
            if dock_allow_input
                && ui.input(|i| i.pointer.any_pressed())
                && ui
                    .input(|i| i.pointer.interact_pos())
                    .is_some_and(|p| rect.contains(p))
            {
                self.dock.focused_leaf = Some(*leaf_id);
                if let DockItem::Terminal(tid) = active
                    && let Some(idx) = self.tabs.iter().position(|t| t.id == tid)
                {
                    if self.active != idx {
                        self.ai_command = None;
                    }
                    self.active = idx;
                    self.tabs[idx].focus = true;
                }
            }

            let header_h = 34.0_f32.min(rect.height());
            let header_rect =
                egui::Rect::from_min_max(rect.min, egui::pos2(rect.right(), rect.top() + header_h));
            ui.painter().rect_filled(
                header_rect.shrink(1.0),
                egui::CornerRadius {
                    nw: 7,
                    ne: 7,
                    sw: 0,
                    se: 0,
                },
                surface.card_header_bg,
            );
            ui.painter().line_segment(
                [
                    egui::pos2(rect.left() + 1.0, header_rect.bottom()),
                    egui::pos2(rect.right() - 1.0, header_rect.bottom()),
                ],
                subtle_border,
            );

            // Header bar UI
            const TAB_LABEL_MAX_WIDTH: f32 = 180.0;
            let nav_size = navigation_size(&self.config);
            let has_terminal_item = items.iter().any(|i| i.is_terminal());
            let can_close_empty = self.dock.can_close_empty_terminal(*leaf_id);
            let has_win_controls = top_right_leaf == Some(*leaf_id);
            let win_controls_w = if has_win_controls { 96.0 } else { 0.0 };
            let tool_controls_w = if active == DockItem::Sessions {
                132.0
            } else if active.is_tool() {
                64.0
            } else if active.is_terminal() {
                48.0
            } else {
                8.0
            };
            let controls_w = tool_controls_w + win_controls_w;
            let strip_rect = egui::Rect::from_min_max(
                egui::pos2(header_rect.left() + 6.0, header_rect.top() + 2.0),
                egui::pos2(
                    (header_rect.right() - controls_w).max(header_rect.left() + 24.0),
                    header_rect.bottom() - 2.0,
                ),
            );

            let was_overflow = self
                .dock_tab_overflow
                .get(leaf_id)
                .copied()
                .unwrap_or(false);
            let mut tab_offset = self.dock_tab_scroll.get(leaf_id).copied().unwrap_or(0.0);
            let tab_labels: Vec<_> = items
                .iter()
                .map(|&item| {
                    let (label, icon) = match item {
                        DockItem::Terminal(tid) => self
                            .tabs
                            .iter()
                            .find(|t| t.id == tid)
                            .map(|t| (tr(&t.title).to_owned(), Some(t.connection_icon(dark))))
                            .unwrap_or_else(|| (tr("终端").into(), None)),
                        other => (other.title().into(), None),
                    };
                    (item, label, icon)
                })
                .collect();

            let mut leaf_tab_rects: Vec<(DockItem, egui::Rect)> = Vec::new();
            let strip_used_right = ui
                .scope_builder(
                    egui::UiBuilder::new()
                        .id_salt(("dock_header", leaf_id))
                        .max_rect(strip_rect)
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                    |ui| {
                        ui.set_clip_rect(strip_rect);
                        ui.spacing_mut().item_spacing.x = 4.0;
                        let plus_reserve = if has_terminal_item { 26.0 } else { 0.0 };
                        let overflow_reserve = if was_overflow { 70.0 } else { 0.0 };
                        let scroll_max_w =
                            (strip_rect.width() - plus_reserve - overflow_reserve).max(40.0);
                        let scroll = egui::ScrollArea::horizontal()
                            .id_salt(("dock_tabs", leaf_id))
                            .max_width(scroll_max_w)
                            .auto_shrink([!was_overflow, true])
                            .scroll_source(egui::scroll_area::ScrollSource::MOUSE_WHEEL)
                            .scroll_bar_visibility(
                                egui::scroll_area::ScrollBarVisibility::AlwaysHidden,
                            )
                            .horizontal_scroll_offset(tab_offset)
                            .show(ui, |ui| {
                                ui.horizontal_centered(|ui| {
                                    ui.spacing_mut().item_spacing.x = 4.0;
                                    ui.set_height(28.0);
                                    for (item, label, icon) in &tab_labels {
                                        let item = *item;
                                        let selected = item == active;
                                        let fill = if selected {
                                            surface.pill_active_bg
                                        } else {
                                            surface.pill_bg
                                        };
                                        let text_color = if selected {
                                            ui.visuals().strong_text_color()
                                        } else {
                                            ui.visuals().text_color()
                                        };
                                        let font_id = egui::FontId::proportional(nav_size);
                                        let natural_w = ui.fonts_mut(|f| {
                                            f.layout_no_wrap(label.clone(), font_id, text_color)
                                                .size()
                                                .x
                                        });
                                        let icon_w = if icon.is_some() { 14.0 + 5.0 } else { 0.0 };
                                        let label_w = (natural_w + 2.0 + icon_w)
                                            .clamp(16.0, TAB_LABEL_MAX_WIDTH);
                                        let pill_frame = egui::Frame::NONE
                                            .fill(fill)
                                            .corner_radius(6)
                                            .inner_margin(egui::Margin::symmetric(8, 0));
                                        let pill_resp = pill_frame
                                            .show(ui, |ui| {
                                                ui.set_height(26.0);
                                                ui.horizontal_centered(|ui| {
                                                    ui.spacing_mut().item_spacing.x = 5.0;
                                                    let resp = ui
                                                        .add_sized(
                                                            [label_w, 24.0],
                                                            egui::Button::opt_image_and_text(
                                                                icon.clone(),
                                                                Some(
                                                                    RichText::new(label)
                                                                        .size(nav_size)
                                                                        .color(text_color)
                                                                        .into(),
                                                                ),
                                                            )
                                                            .frame(false)
                                                            .truncate()
                                                            .sense(egui::Sense::click_and_drag()),
                                                        )
                                                        .on_hover_text(format!(
                                                            "{label}\n{}",
                                                            tr("拖动可调整标签顺序、合并或分屏")
                                                        ));
                                                    if resp.drag_started() {
                                                        egui::DragAndDrop::set_payload(
                                                            ui.ctx(),
                                                            DockDragPayload {
                                                                item,
                                                                source_leaf: Some(*leaf_id),
                                                            },
                                                        );
                                                    }
                                                    if resp.clicked() {
                                                        pending_activate = Some((*leaf_id, item));
                                                    }
                                                    if let DockItem::Terminal(tid) = item
                                                        && let Some(tab_idx) = self
                                                            .tabs
                                                            .iter()
                                                            .position(|t| t.id == tid)
                                                    {
                                                        let tab = &self.tabs[tab_idx];
                                                        resp.context_menu(|ui| {
                                                            if ui
                                                                .add_enabled(
                                                                    !tab.local,
                                                                    egui::Button::new(tr(
                                                                        "重新连接",
                                                                    )),
                                                                )
                                                                .clicked()
                                                            {
                                                                pending_reconnect = Some(tab_idx);
                                                                ui.close();
                                                            }
                                                            if ui
                                                                .add_enabled(
                                                                    tab.can_disconnect(),
                                                                    egui::Button::new(
                                                                        tab.disconnect_label(),
                                                                    ),
                                                                )
                                                                .clicked()
                                                            {
                                                                pending_disconnect = Some(tab_idx);
                                                                ui.close();
                                                            }
                                                            if ui
                                                                .add_enabled(
                                                                    !tab.local
                                                                        && tab.jumpserver.is_none(),
                                                                    egui::Button::new(tr(
                                                                        "修改会话",
                                                                    )),
                                                                )
                                                                .clicked()
                                                            {
                                                                pending_edit_tab = Some(tab_idx);
                                                                ui.close();
                                                            }
                                                            ui.separator();
                                                            if ui.button(tr("向右分屏")).clicked()
                                                            {
                                                                pending_split = Some((
                                                                    *leaf_id,
                                                                    DropSide::Right,
                                                                ));
                                                                ui.close();
                                                            }
                                                            if ui.button(tr("向下分屏")).clicked()
                                                            {
                                                                pending_split = Some((
                                                                    *leaf_id,
                                                                    DropSide::Bottom,
                                                                ));
                                                                ui.close();
                                                            }
                                                            ui.separator();
                                                            for (menu_label, act, enabled) in [
                                                                (
                                                                    tr("新选项卡"),
                                                                    TabAction::New,
                                                                    true,
                                                                ),
                                                                (
                                                                    tr("复制会话"),
                                                                    TabAction::Duplicate,
                                                                    true,
                                                                ),
                                                                (
                                                                    tr("复制 SSH 渠道"),
                                                                    TabAction::Channel,
                                                                    !tab.local
                                                                        && tab.profile.protocol
                                                                            == Protocol::Ssh
                                                                        && tab.connected
                                                                        && !tab.profile.tunnel_only,
                                                                ),
                                                                (
                                                                    tr("清屏"),
                                                                    TabAction::ClearScreen,
                                                                    true,
                                                                ),
                                                                (
                                                                    tr("重命名…"),
                                                                    TabAction::Rename,
                                                                    true,
                                                                ),
                                                                (
                                                                    tr("关闭当前标签"),
                                                                    TabAction::Close(
                                                                        CloseTabs::Current,
                                                                    ),
                                                                    true,
                                                                ),
                                                                (
                                                                    tr("关闭其他标签"),
                                                                    TabAction::Close(
                                                                        CloseTabs::Others,
                                                                    ),
                                                                    tab_count > 1,
                                                                ),
                                                                (
                                                                    tr("关闭所有本地标签"),
                                                                    TabAction::Close(
                                                                        CloseTabs::Local,
                                                                    ),
                                                                    has_local,
                                                                ),
                                                                (
                                                                    tr("关闭断开的连接"),
                                                                    TabAction::Close(
                                                                        CloseTabs::Disconnected,
                                                                    ),
                                                                    has_disconnected,
                                                                ),
                                                                (
                                                                    tr("关闭所有标签"),
                                                                    TabAction::Close(
                                                                        CloseTabs::All,
                                                                    ),
                                                                    true,
                                                                ),
                                                            ] {
                                                                if ui
                                                                    .add_enabled(
                                                                        enabled,
                                                                        egui::Button::new(
                                                                            menu_label,
                                                                        ),
                                                                    )
                                                                    .clicked()
                                                                {
                                                                    pending_tab_action =
                                                                        Some((tab_idx, act));
                                                                    ui.close();
                                                                }
                                                            }
                                                        });
                                                        let (x_rect, x_resp) = ui
                                                            .allocate_exact_size(
                                                                egui::vec2(16.0, 16.0),
                                                                egui::Sense::click(),
                                                            );
                                                        if x_resp.hovered() {
                                                            ui.painter().rect_filled(
                                                                x_rect,
                                                                4.0,
                                                                surface.pill_bg,
                                                            );
                                                        }
                                                        image(
                                                            Icon::X,
                                                            if x_resp.hovered() {
                                                                ui.visuals().strong_text_color()
                                                            } else {
                                                                ui.visuals().weak_text_color()
                                                            },
                                                        )
                                                        .paint_at(ui, x_rect.shrink(3.0));
                                                        if x_resp
                                                            .on_hover_text(tr("关闭标签"))
                                                            .clicked()
                                                        {
                                                            pending_tab_action = Some((
                                                                tab_idx,
                                                                TabAction::Close(
                                                                    CloseTabs::Current,
                                                                ),
                                                            ));
                                                        }
                                                    } else if item == DockItem::EmptyTerminal {
                                                        resp.context_menu(|ui| {
                                                            if ui.button(tr("新选项卡")).clicked()
                                                            {
                                                                pending_open_empty = Some(*leaf_id);
                                                                ui.close();
                                                            }
                                                            if ui.button(tr("向右分屏")).clicked()
                                                            {
                                                                pending_split = Some((
                                                                    *leaf_id,
                                                                    DropSide::Right,
                                                                ));
                                                                ui.close();
                                                            }
                                                            if ui.button(tr("向下分屏")).clicked()
                                                            {
                                                                pending_split = Some((
                                                                    *leaf_id,
                                                                    DropSide::Bottom,
                                                                ));
                                                                ui.close();
                                                            }
                                                            ui.separator();
                                                            if ui
                                                                .add_enabled(
                                                                    can_close_empty,
                                                                    egui::Button::new(tr(
                                                                        "关闭空终端",
                                                                    )),
                                                                )
                                                                .clicked()
                                                            {
                                                                pending_close_empty =
                                                                    Some(*leaf_id);
                                                                ui.close();
                                                            }
                                                        });
                                                        if can_close_empty {
                                                            let (x_rect, x_resp) = ui
                                                                .allocate_exact_size(
                                                                    egui::vec2(16.0, 16.0),
                                                                    egui::Sense::click(),
                                                                );
                                                            if x_resp.hovered() {
                                                                ui.painter().rect_filled(
                                                                    x_rect,
                                                                    4.0,
                                                                    surface.pill_bg,
                                                                );
                                                            }
                                                            image(
                                                                Icon::X,
                                                                if x_resp.hovered() {
                                                                    ui.visuals().strong_text_color()
                                                                } else {
                                                                    ui.visuals().weak_text_color()
                                                                },
                                                            )
                                                            .paint_at(ui, x_rect.shrink(3.0));
                                                            if x_resp
                                                                .on_hover_text(tr("关闭空终端"))
                                                                .clicked()
                                                            {
                                                                pending_close_empty =
                                                                    Some(*leaf_id);
                                                            }
                                                        }
                                                    } else if item.is_tool() && items.len() > 1 {
                                                        let (x_rect, x_resp) = ui
                                                            .allocate_exact_size(
                                                                egui::vec2(16.0, 16.0),
                                                                egui::Sense::click(),
                                                            );
                                                        if x_resp.hovered() {
                                                            ui.painter().rect_filled(
                                                                x_rect,
                                                                4.0,
                                                                surface.pill_bg,
                                                            );
                                                        }
                                                        image(
                                                            Icon::X,
                                                            ui.visuals().weak_text_color(),
                                                        )
                                                        .paint_at(ui, x_rect.shrink(3.0));
                                                        if x_resp
                                                            .on_hover_text(tr("隐藏组件"))
                                                            .clicked()
                                                        {
                                                            pending_remove = Some(item);
                                                        }
                                                    }
                                                });
                                            })
                                            .response;
                                        leaf_tab_rects.push((item, pill_resp.rect));
                                    }
                                });
                            });
                        let max_offset =
                            (scroll.content_size.x - scroll.inner_rect.width()).max(0.0);
                        let is_overflow = max_offset > 1.0;
                        if is_overflow != was_overflow {
                            self.dock_tab_overflow.insert(*leaf_id, is_overflow);
                            ctx.request_repaint();
                        }
                        tab_offset = scroll.state.clamped_offset().x.clamp(0.0, max_offset);
                        if is_overflow
                            && ui.rect_contains_pointer(scroll.inner_rect)
                            && !egui::Popup::is_any_open(ctx)
                        {
                            let wheel = ui.input(|i| i.smooth_scroll_delta);
                            if wheel.x.abs() < 0.1 && wheel.y.abs() > 0.1 {
                                tab_offset = (tab_offset - wheel.y).clamp(0.0, max_offset);
                                ctx.request_repaint();
                            }
                        }
                        if self.dock_last_active.get(leaf_id) != Some(&active) {
                            self.dock_last_active.insert(*leaf_id, active);
                            if let Some((_, active_rect)) =
                                leaf_tab_rects.iter().find(|(it, _)| *it == active)
                            {
                                let view = scroll.inner_rect;
                                if active_rect.left() < view.left() {
                                    tab_offset = (tab_offset
                                        - (view.left() - active_rect.left() + 4.0))
                                        .clamp(0.0, max_offset);
                                    ctx.request_repaint();
                                } else if active_rect.right() > view.right() {
                                    tab_offset = (tab_offset
                                        + (active_rect.right() - view.right() + 4.0))
                                        .clamp(0.0, max_offset);
                                    ctx.request_repaint();
                                }
                            }
                        }
                        let mut end_x = scroll.inner_rect.right();
                        if was_overflow {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            let step = (scroll_max_w * 0.7).max(80.0);

                            let can_left = tab_offset > 1.0;
                            let (left_rect, left_resp) = ui.allocate_exact_size(
                                egui::vec2(20.0, 22.0),
                                if can_left {
                                    egui::Sense::click()
                                } else {
                                    egui::Sense::hover()
                                },
                            );
                            if can_left && left_resp.hovered() {
                                ui.painter().rect_filled(left_rect, 5.0, surface.pill_bg);
                            }
                            image(
                                Icon::ChevronRight,
                                if !can_left {
                                    ui.visuals().weak_text_color().gamma_multiply(0.45)
                                } else if left_resp.hovered() {
                                    ui.visuals().strong_text_color()
                                } else {
                                    ui.visuals().text_color()
                                },
                            )
                            .rotate(std::f32::consts::PI, egui::vec2(0.5, 0.5))
                            .paint_at(ui, left_rect.shrink2(egui::vec2(4.0, 5.0)));
                            if left_resp.on_hover_text(tr("向左滚动标签")).clicked() && can_left
                            {
                                tab_offset = (tab_offset - step).max(0.0);
                                ctx.request_repaint();
                            }

                            let can_right = tab_offset < max_offset - 1.0;
                            let (right_rect, right_resp) = ui.allocate_exact_size(
                                egui::vec2(20.0, 22.0),
                                if can_right {
                                    egui::Sense::click()
                                } else {
                                    egui::Sense::hover()
                                },
                            );
                            if can_right && right_resp.hovered() {
                                ui.painter().rect_filled(right_rect, 5.0, surface.pill_bg);
                            }
                            image(
                                Icon::ChevronRight,
                                if !can_right {
                                    ui.visuals().weak_text_color().gamma_multiply(0.45)
                                } else if right_resp.hovered() {
                                    ui.visuals().strong_text_color()
                                } else {
                                    ui.visuals().text_color()
                                },
                            )
                            .paint_at(ui, right_rect.shrink2(egui::vec2(4.0, 5.0)));
                            if right_resp.on_hover_text(tr("向右滚动标签")).clicked() && can_right
                            {
                                tab_offset = (tab_offset + step).min(max_offset);
                                ctx.request_repaint();
                            }

                            let (list_rect, list_resp) = ui
                                .allocate_exact_size(egui::vec2(20.0, 22.0), egui::Sense::click());
                            if list_resp.hovered() {
                                ui.painter().rect_filled(list_rect, 5.0, surface.pill_bg);
                            }
                            image(
                                Icon::ChevronDown,
                                if list_resp.hovered() {
                                    ui.visuals().strong_text_color()
                                } else {
                                    ui.visuals().text_color()
                                },
                            )
                            .paint_at(ui, list_rect.shrink2(egui::vec2(4.0, 5.0)));
                            let list_resp = list_resp.on_hover_text(tr("全部标签"));
                            egui::Popup::menu(&list_resp).show(|ui| {
                                ui.set_min_width(200.0);
                                ui.set_max_width(320.0);
                                egui::ScrollArea::vertical()
                                    .max_height(320.0)
                                    .show(ui, |ui| {
                                        for (item, label, icon) in &tab_labels {
                                            let selected = *item == active;
                                            let color = if selected {
                                                ui.visuals().strong_text_color()
                                            } else {
                                                ui.visuals().text_color()
                                            };
                                            let btn = egui::Button::opt_image_and_text(
                                                icon.clone(),
                                                Some(
                                                    RichText::new(label)
                                                        .size(nav_size)
                                                        .color(color)
                                                        .into(),
                                                ),
                                            )
                                            .fill(if selected {
                                                surface.pill_active_bg
                                            } else {
                                                egui::Color32::TRANSPARENT
                                            })
                                            .min_size(egui::vec2(ui.available_width(), 26.0))
                                            .truncate();
                                            if ui.add(btn).clicked() {
                                                pending_activate = Some((*leaf_id, *item));
                                                ui.close();
                                            }
                                        }
                                    });
                            });
                            end_x = list_rect.right();
                            ui.spacing_mut().item_spacing.x = 4.0;
                        }
                        self.dock_tab_scroll.insert(*leaf_id, tab_offset);
                        if has_terminal_item {
                            let (plus_rect, plus_resp) = ui
                                .allocate_exact_size(egui::vec2(24.0, 24.0), egui::Sense::click());
                            if plus_resp.hovered() {
                                ui.painter().rect_filled(plus_rect, 5.0, surface.pill_bg);
                            }
                            image(
                                Icon::Plus,
                                if plus_resp.hovered() {
                                    ui.visuals().strong_text_color()
                                } else {
                                    ui.visuals().text_color()
                                },
                            )
                            .paint_at(ui, plus_rect.shrink(5.0));
                            end_x = plus_rect.right();
                            if plus_resp
                                .on_hover_text(tr("在此分屏新建默认 Shell"))
                                .clicked()
                            {
                                self.dock.focused_leaf = Some(*leaf_id);
                                local_reopen = true;
                            }
                        }
                        end_x
                    },
                )
                .inner;
            header_drop_zones.push((*leaf_id, header_rect, leaf_tab_rects));

            // Drag ONLY the empty header space to the right of tabs/+ so it never steals clicks
            let blank_left = (strip_used_right + 4.0).min(header_rect.right() - controls_w);
            let blank_right = header_rect.right() - controls_w;
            if blank_right - blank_left > 8.0 {
                let blank_rect = egui::Rect::from_min_max(
                    egui::pos2(blank_left, header_rect.top()),
                    egui::pos2(blank_right, header_rect.bottom()),
                );
                let act_as_window_titlebar = !self.config.chrome.has_top_header()
                    && header_rect.top() <= full_rect.top() + 8.0;
                if act_as_window_titlebar {
                    let drag_blank = ui.interact(
                        blank_rect,
                        egui::Id::unique(("dock_header_window_drag", leaf_id)),
                        egui::Sense::click_and_drag(),
                    );
                    if drag_blank.double_clicked() {
                        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
                    } else if drag_blank.drag_started() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                    }
                } else {
                    let drag_blank = ui.interact(
                        blank_rect,
                        egui::Id::unique(("dock_header_drag", leaf_id)),
                        egui::Sense::drag(),
                    );
                    if drag_blank.drag_started() {
                        egui::DragAndDrop::set_payload(
                            ui.ctx(),
                            DockDragPayload {
                                item: active,
                                source_leaf: Some(*leaf_id),
                            },
                        );
                    }
                }
            }

            // Right-side header controls for tool & terminal panels
            if active.is_tool() {
                let ctrl_rect = egui::Rect::from_min_max(
                    egui::pos2(header_rect.right() - controls_w, header_rect.top() + 3.0),
                    egui::pos2(
                        header_rect.right() - win_controls_w - 4.0,
                        header_rect.bottom() - 3.0,
                    ),
                );
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .id_salt(("dock_ctrl", leaf_id))
                        .max_rect(ctrl_rect)
                        .layout(egui::Layout::right_to_left(egui::Align::Center)),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        if ui
                            .add_sized(
                                [18.0, 20.0],
                                egui::Button::image(
                                    image(Icon::X, ui.visuals().weak_text_color())
                                        .fit_to_exact_size(egui::vec2(12.0, 12.0)),
                                )
                                .frame(false),
                            )
                            .on_hover_text(tr("关闭组件"))
                            .clicked()
                        {
                            pending_remove = Some(active);
                        }
                        let popout_tip = if active == DockItem::CommandHistory {
                            tr("弹出为独立窗口（也可按住直接拖出）")
                        } else {
                            tr("弹出为浮窗（也可按住直接拖出）")
                        };
                        let popout_resp = ui
                            .add_sized(
                                [18.0, 20.0],
                                egui::Button::image(
                                    image(Icon::GripVertical, ui.visuals().weak_text_color())
                                        .fit_to_exact_size(egui::vec2(12.0, 12.0)),
                                )
                                .frame(false)
                                .sense(egui::Sense::click_and_drag()),
                            )
                            .on_hover_text(popout_tip);
                        if popout_resp.drag_started() {
                            egui::DragAndDrop::set_payload(
                                ui.ctx(),
                                DockDragPayload {
                                    item: active,
                                    source_leaf: Some(*leaf_id),
                                },
                            );
                        } else if popout_resp.clicked() {
                            if active == DockItem::CommandHistory {
                                pending_popout_history = Some(None);
                            } else {
                                let float_rect = egui::Rect::from_center_size(
                                    tree_rect.center(),
                                    egui::vec2(
                                        rect.width().clamp(360.0, 760.0),
                                        rect.height().clamp(340.0, 560.0),
                                    ),
                                );
                                pending_float = Some((active, float_rect));
                            }
                        }
                        let edge_side = if rect.center().x <= tree_rect.center().x {
                            EdgeSide::Left
                        } else {
                            EdgeSide::Right
                        };
                        let chevron = if edge_side == EdgeSide::Left {
                            image(Icon::ChevronRight, ui.visuals().weak_text_color())
                                .rotate(std::f32::consts::PI, egui::vec2(0.5, 0.5))
                                .fit_to_exact_size(egui::vec2(12.0, 12.0))
                        } else {
                            image(Icon::ChevronRight, ui.visuals().weak_text_color())
                                .fit_to_exact_size(egui::vec2(12.0, 12.0))
                        };
                        if ui
                            .add_sized([18.0, 20.0], egui::Button::image(chevron).frame(false))
                            .on_hover_text(tr("折叠到侧边栏"))
                            .clicked()
                        {
                            pending_collapse = Some((active, edge_side));
                        }
                        if active == DockItem::Sessions {
                            let (sep_rect, _) =
                                ui.allocate_exact_size(egui::vec2(4.0, 12.0), egui::Sense::hover());
                            ui.painter().line_segment(
                                [
                                    egui::pos2(sep_rect.center().x, sep_rect.top()),
                                    egui::pos2(sep_rect.center().x, sep_rect.bottom()),
                                ],
                                surface.subtle_stroke,
                            );
                            if crate::composer_icons::icon_button(ui, Icon::Settings, 0.8)
                                .on_hover_text(tr("设置"))
                                .clicked()
                            {
                                pending_open_settings = true;
                            }
                            if crate::composer_icons::icon_button(ui, Icon::FolderPlus, 0.8)
                                .on_hover_text(tr("新建文件夹"))
                                .clicked()
                            {
                                pending_new_folder = true;
                            }
                            if crate::composer_icons::icon_button(ui, Icon::Plus, 0.8)
                                .on_hover_text(tr("新建会话"))
                                .clicked()
                            {
                                pending_new_session = true;
                            }
                        }
                    },
                );
            } else if active.is_terminal() {
                let ctrl_rect = egui::Rect::from_min_max(
                    egui::pos2(header_rect.right() - controls_w, header_rect.top() + 3.0),
                    egui::pos2(
                        header_rect.right() - win_controls_w - 4.0,
                        header_rect.bottom() - 3.0,
                    ),
                );
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .id_salt(("dock_term_split_ctrl", leaf_id))
                        .max_rect(ctrl_rect)
                        .layout(egui::Layout::right_to_left(egui::Align::Center)),
                    |ui| {
                        ui.spacing_mut().item_spacing.x = 2.0;
                        if crate::composer_icons::icon_button(ui, Icon::SplitRows, 0.8)
                            .on_hover_text(tr("向下分屏"))
                            .clicked()
                        {
                            pending_split = Some((*leaf_id, DropSide::Bottom));
                        }
                        if crate::composer_icons::icon_button(ui, Icon::SplitColumns, 0.8)
                            .on_hover_text(tr("向右分屏"))
                            .clicked()
                        {
                            pending_split = Some((*leaf_id, DropSide::Right));
                        }
                    },
                );
            }
            if has_win_controls {
                let win_rect = egui::Rect::from_min_max(
                    egui::pos2(
                        header_rect.right() - win_controls_w,
                        header_rect.top() + 2.0,
                    ),
                    egui::pos2(header_rect.right() - 2.0, header_rect.bottom() - 2.0),
                );
                Self::draw_window_controls(
                    ui,
                    ctx,
                    win_rect,
                    ("dock_window_controls", leaf_id),
                    surface.card_header_bg,
                    surface.pill_bg,
                );
            }

            // Leaf body
            let body_margin = if active.is_terminal() {
                if dark { 4.0 } else { 5.0 }
            } else {
                6.0
            };
            let body_rect = egui::Rect::from_min_max(
                egui::pos2(
                    rect.left() + body_margin,
                    header_rect.bottom() + body_margin,
                ),
                egui::pos2(rect.right() - body_margin, rect.bottom() - body_margin),
            );
            if matches!(active, DockItem::Terminal(_))
                && body_rect.width() > 8.0
                && body_rect.height() > 8.0
            {
                let term_bg = crate::terminal_appearance::colors(self.config.terminal_theme).0;
                ui.painter().rect(
                    body_rect.expand(if dark { 1.0 } else { 1.5 }),
                    egui::CornerRadius::same(6),
                    Color32::from_rgb(term_bg[0], term_bg[1], term_bg[2]),
                    if dark {
                        egui::Stroke::NONE
                    } else {
                        surface.subtle_stroke
                    },
                    egui::StrokeKind::Outside,
                );
            }
            if body_rect.width() > 8.0 && body_rect.height() > 8.0 {
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .id_salt(("dock_body", leaf_id))
                        .max_rect(body_rect)
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                    |ui| {
                        ui.set_clip_rect(body_rect.intersect(ui.clip_rect()));
                        match active {
                            DockItem::Sessions => {
                                search_keys = self.draw_sessions_body(
                                    ui,
                                    focus_session_search,
                                    allow_terminal_input,
                                );
                            }
                            DockItem::Sftp => {
                                self.draw_sftp_body(ui);
                            }
                            DockItem::CommandHistory => {
                                if self.draw_command_history_body(ui)
                                    == history_view::HistoryPanelAction::PopOutWindow
                                {
                                    pending_popout_history = Some(None);
                                }
                            }
                            DockItem::AiChat => {
                                self.show_ai_chat = true;
                                self.draw_ai_chat_body(ui);
                                if !self.show_ai_chat {
                                    pending_remove = Some(DockItem::AiChat);
                                }
                            }
                            DockItem::EmptyTerminal => {
                                ui.vertical_centered(|ui| {
                                    ui.add_space((body_rect.height() * 0.25).min(90.0));
                                    ui.heading(tr("打开一个终端"));
                                    ui.add_space(10.0);
                                    ui.weak(tr("原生 Rust 桌面终端 · SSH 2 · 自由停靠分屏"));
                                    ui.add_space(18.0);
                                    if ui.button(tr("+ 打开默认 Shell")).clicked() {
                                        self.dock.focused_leaf = Some(*leaf_id);
                                        local_reopen = true;
                                    }
                                });
                            }
                            DockItem::Terminal(tid) => {
                                if let Some(idx) = self.tabs.iter().position(|t| t.id == tid) {
                                    let is_active_tab = idx == self.active;
                                    let tab = &mut self.tabs[idx];
                                    if !tab.connected {
                                        egui::Frame::NONE
                                            .inner_margin(egui::Margin {
                                                left: 8,
                                                right: 8,
                                                top: 5,
                                                bottom: 0,
                                            })
                                            .show(ui, |ui| {
                                                ui.horizontal_wrapped(|ui| {
                                                    ui.colored_label(
                                                        if tab.finished {
                                                            Color32::from_rgb(248, 113, 113)
                                                        } else {
                                                            Color32::from_rgb(148, 163, 184)
                                                        },
                                                        tr(&tab.status),
                                                    );
                                                    if !tab.local
                                                        && ui
                                                            .small_button(tr("重新连接"))
                                                            .on_hover_text(tr("重新连接当前会话"))
                                                            .clicked()
                                                    {
                                                        pending_reconnect = Some(idx);
                                                    }
                                                    if !tab.local
                                                        && tab.jumpserver.is_none()
                                                        && ui
                                                            .small_button(tr("修改会话"))
                                                            .on_hover_text(tr("修改当前会话设置"))
                                                            .clicked()
                                                    {
                                                        pending_edit_tab = Some(idx);
                                                    }
                                                });
                                            });
                                    }
                                    let can_type = dock_allow_input
                                        && is_active_tab
                                        && self.ai_command.is_none()
                                        && !self
                                            .agent
                                            .as_ref()
                                            .is_some_and(agent_view::Run::blocks_input)
                                        && !self.keys.open
                                        && !self.keys.hosts_open
                                        && !self.settings
                                        && self.rename.is_none()
                                        && self.editor.is_none()
                                        && self.folder_editor.is_none();
                                    if let Some(text) =
                                        crate::terminal_view::show(ui, tab, &self.config, can_type)
                                    {
                                        selection_for_ai = Some((tab.id, text));
                                    }
                                }
                            }
                        }
                    },
                );
            }
        }

        // Apply deferred leaf actions
        if let Some((leaf_id, item)) = pending_activate {
            self.dock.activate_in_leaf(leaf_id, item);
            if let DockItem::Terminal(tid) = item
                && let Some(idx) = self.tabs.iter().position(|t| t.id == tid)
            {
                if self.active != idx {
                    self.ai_command = None;
                }
                self.active = idx;
                self.tabs[idx].focus = true;
            }
        }
        if let Some((idx, act)) = pending_tab_action {
            self.tab_action(idx, act, ctx);
        }
        if let Some(idx) = pending_reconnect {
            self.active = idx;
            self.chrome_action(2, ctx);
        }
        if let Some(idx) = pending_disconnect {
            self.active = idx;
            self.chrome_action(3, ctx);
        }
        if let Some(idx) = pending_edit_tab
            && let Some(tab) = self.tabs.get(idx)
            && !tab.local
            && tab.jumpserver.is_none()
        {
            let tab_id = tab.id;
            let profile = self
                .config
                .profiles
                .iter()
                .find(|p| p.id == tab.profile.id)
                .cloned()
                .unwrap_or_else(|| tab.profile.clone());
            self.open_profile_editor(profile, false, Some(tab_id));
        }
        if let Some((leaf_id, side)) = pending_split {
            self.dock.split_leaf_with_empty_terminal(leaf_id, side);
        }
        if let Some(leaf_id) = pending_close_empty
            && self.dock.close_empty_terminal(leaf_id)
            && self.dock.terminal_leaf_count() <= 1
        {
            self.terminal_layout = TerminalLayout::Single;
        }
        if let Some(leaf_id) = pending_open_empty {
            self.dock.focused_leaf = Some(leaf_id);
            local_reopen = true;
        }
        if let Some(item) = pending_remove {
            self.dock.remove_item(item);
        }
        if let Some((item, side)) = pending_collapse {
            self.dock.collapse_to_edge(item, side);
        }
        if let Some((item, rect)) = pending_float {
            self.dock.float_item(item, rect);
        }
        if let Some(drop_pos) = pending_popout_history {
            self.pop_out_command_history_window(ctx, drop_pos);
        }
        if pending_new_session {
            self.open_profile_editor(self.new_profile(), false, None);
        }
        if pending_new_folder {
            self.folder_editor = Some(FolderDraft::new(Folder {
                id: Uuid::new_v4(),
                name: String::new(),
                parent_id: None,
            }));
        }
        if pending_open_settings {
            self.settings = true;
        }

        // Render floating panels
        let floating_snapshot = self.dock.floating.clone();
        let viewport_rect = ctx.content_rect();
        let max_float_w = (viewport_rect.width() - 32.0).max(320.0);
        let max_float_h = (viewport_rect.height() - 64.0).max(260.0);
        let mut float_redock = None;
        let mut float_close = None;
        let mut float_popout_history = false;
        for panel in floating_snapshot {
            let item = panel.item;
            let target_size = egui::vec2(
                panel.rect.width().clamp(320.0, max_float_w),
                panel.rect.height().clamp(260.0, max_float_h),
            );
            let default_pos = egui::pos2(
                panel.rect.min.x.clamp(
                    viewport_rect.left() + 8.0,
                    (viewport_rect.right() - target_size.x - 8.0).max(viewport_rect.left() + 8.0),
                ),
                panel.rect.min.y.clamp(
                    viewport_rect.top() + 8.0,
                    (viewport_rect.bottom() - target_size.y - 8.0).max(viewport_rect.top() + 8.0),
                ),
            );
            let mut move_delta = egui::Vec2::ZERO;
            let mut resize_delta = egui::Vec2::ZERO;
            let area_resp = egui::Area::new(egui::Id::unique(("dock_float", item)))
                .order(egui::Order::Middle)
                .movable(false)
                .constrain_to(viewport_rect)
                .current_pos(default_pos)
                .show(ctx, |ui| {
                    egui::Frame::NONE
                        .fill(surface.card_bg)
                        .stroke(egui::Stroke::new(1.0, surface.accent.gamma_multiply(0.7)))
                        .corner_radius(8)
                        .shadow(egui::epaint::Shadow {
                            offset: [0, 6],
                            blur: 18,
                            spread: 0,
                            color: Color32::from_black_alpha(90),
                        })
                        .show(ui, |ui| {
                            let inner_resp = ui.allocate_ui_with_layout(
                                target_size,
                                egui::Layout::top_down(egui::Align::Min),
                                |ui| {
                                    ui.set_min_size(target_size);
                                    ui.set_max_size(target_size);
                                    ui.set_clip_rect(ui.max_rect().intersect(ui.clip_rect()));
                                    let hdr_resp = egui::Frame::NONE
                                        .fill(surface.card_header_bg)
                                        .inner_margin(egui::Margin::symmetric(8, 5))
                                        .show(ui, |ui| {
                                            ui.set_width((target_size.x - 16.0).max(120.0));
                                            ui.horizontal(|ui| {
                                                let drag_handle = ui
                                                    .add(
                                                        egui::Button::new(
                                                            RichText::new(item.title())
                                                                .strong()
                                                                .size(navigation_size(&self.config)),
                                                        )
                                                        .frame(false)
                                                        .sense(egui::Sense::click_and_drag()),
                                                    )
                                                    .on_hover_text(tr("拖放回工作区以重新停靠"));
                                                if drag_handle.drag_started() {
                                                    egui::DragAndDrop::set_payload(
                                                        ui.ctx(),
                                                        DockDragPayload {
                                                            item,
                                                            source_leaf: None,
                                                        },
                                                    );
                                                }
                                                let title_right = drag_handle.rect.right();
                                                let mut right_ctrl_left = ui.max_rect().right();
                                                ui.with_layout(
                                                    egui::Layout::right_to_left(
                                                        egui::Align::Center,
                                                    ),
                                                    |ui| {
                                                        let close_r =
                                                            crate::composer_icons::icon_button(
                                                                ui,
                                                                Icon::X,
                                                                0.82,
                                                            )
                                                            .on_hover_text(tr("关闭浮窗"));
                                                        right_ctrl_left =
                                                            right_ctrl_left.min(close_r.rect.left());
                                                        if close_r.clicked() {
                                                            float_close = Some(item);
                                                        }
                                                        let dock_r = ui
                                                            .small_button(tr("停靠"))
                                                            .on_hover_text(tr("停靠回主工作区"));
                                                        right_ctrl_left =
                                                            right_ctrl_left.min(dock_r.rect.left());
                                                        if dock_r.clicked() {
                                                            float_redock = Some(item);
                                                        }
                                                        if item == DockItem::CommandHistory {
                                                            let pop_r = ui
                                                                .small_button(tr("独立窗口"))
                                                                .on_hover_text(tr(
                                                                    "弹出为独立窗口，可自由拖出主窗口并调节大小",
                                                                ));
                                                            right_ctrl_left = right_ctrl_left
                                                                .min(pop_r.rect.left());
                                                            if pop_r.clicked() {
                                                                float_popout_history = true;
                                                            }
                                                        }
                                                    },
                                                );
                                                (title_right, right_ctrl_left)
                                            })
                                            .inner
                                        });
                                    let (title_right, right_ctrl_left) = hdr_resp.inner;
                                    let move_left = title_right + 6.0;
                                    let move_right = right_ctrl_left - 6.0;
                                    if move_right - move_left > 8.0 {
                                        let move_rect = egui::Rect::from_min_max(
                                            egui::pos2(move_left, hdr_resp.response.rect.top()),
                                            egui::pos2(move_right, hdr_resp.response.rect.bottom()),
                                        );
                                        let move_resp = ui.interact(
                                            move_rect,
                                            egui::Id::unique(("dock_float_move", item)),
                                            egui::Sense::drag(),
                                        );
                                        if move_resp.hovered() || move_resp.dragged() {
                                            ctx.set_cursor_icon(egui::CursorIcon::Grab);
                                        }
                                        if move_resp.dragged() {
                                            move_delta += move_resp.drag_delta();
                                        }
                                    }
                                    ui.separator();
                                    let mut body_rect = ui.available_rect_before_wrap().shrink(6.0);
                                    body_rect.max.x = (body_rect.max.x - 2.0).max(body_rect.min.x);
                                    body_rect.max.y = (body_rect.max.y - 4.0).max(body_rect.min.y);
                                    if body_rect.width() > 20.0 && body_rect.height() > 20.0 {
                                        ui.scope_builder(
                                            egui::UiBuilder::new()
                                                .id_salt(("dock_float_body", item))
                                                .max_rect(body_rect)
                                                .layout(egui::Layout::top_down(egui::Align::Min)),
                                            |ui| {
                                                ui.set_clip_rect(
                                                    body_rect.intersect(ui.clip_rect()),
                                                );
                                                match item {
                                                    DockItem::Sessions => {
                                                        search_keys = self.draw_sessions_body(
                                                            ui,
                                                            focus_session_search,
                                                            allow_terminal_input,
                                                        );
                                                    }
                                                    DockItem::Sftp => self.draw_sftp_body(ui),
                                                    DockItem::CommandHistory => {
                                                        if self.draw_command_history_body(ui)
                                                            == history_view::HistoryPanelAction::PopOutWindow
                                                        {
                                                            float_popout_history = true;
                                                        }
                                                    }
                                                    DockItem::AiChat => {
                                                        self.show_ai_chat = true;
                                                        self.draw_ai_chat_body(ui);
                                                        if !self.show_ai_chat {
                                                            float_close = Some(DockItem::AiChat);
                                                        }
                                                    }
                                                    _ => {}
                                                }
                                            },
                                        );
                                    }
                                },
                            );

                            // Interactive resize handles (right edge, bottom edge, bottom-right corner)
                            let card_rect = inner_resp.response.rect;
                            let grip = 14.0;
                            let edge_thick = 7.0;
                            let corner_rect = egui::Rect::from_min_max(
                                egui::pos2(card_rect.right() - grip, card_rect.bottom() - grip),
                                card_rect.max,
                            );
                            let right_edge = egui::Rect::from_min_max(
                                egui::pos2(card_rect.right() - edge_thick, card_rect.top() + 34.0),
                                egui::pos2(card_rect.right(), card_rect.bottom() - grip),
                            );
                            let bottom_edge = egui::Rect::from_min_max(
                                egui::pos2(card_rect.left() + 8.0, card_rect.bottom() - edge_thick),
                                egui::pos2(card_rect.right() - grip, card_rect.bottom()),
                            );
                            let corner_resp = ui.interact(
                                corner_rect,
                                egui::Id::unique(("dock_float_resize_se", item)),
                                egui::Sense::drag(),
                            );
                            if corner_resp.hovered() || corner_resp.dragged() {
                                ctx.set_cursor_icon(egui::CursorIcon::ResizeNwSe);
                            }
                            if corner_resp.dragged() {
                                resize_delta += corner_resp.drag_delta();
                            }
                            let right_resp = ui.interact(
                                right_edge,
                                egui::Id::unique(("dock_float_resize_e", item)),
                                egui::Sense::drag(),
                            );
                            if right_resp.hovered() || right_resp.dragged() {
                                ctx.set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                            }
                            if right_resp.dragged() {
                                resize_delta.x += right_resp.drag_delta().x;
                            }
                            let bottom_resp = ui.interact(
                                bottom_edge,
                                egui::Id::unique(("dock_float_resize_s", item)),
                                egui::Sense::drag(),
                            );
                            if bottom_resp.hovered() || bottom_resp.dragged() {
                                ctx.set_cursor_icon(egui::CursorIcon::ResizeVertical);
                            }
                            if bottom_resp.dragged() {
                                resize_delta.y += bottom_resp.drag_delta().y;
                            }
                            let grip_col = if corner_resp.hovered() || corner_resp.dragged() {
                                surface.accent
                            } else {
                                ui.visuals().weak_text_color().gamma_multiply(0.55)
                            };
                            let br = card_rect.max - egui::vec2(3.0, 3.0);
                            ui.painter().line_segment(
                                [br - egui::vec2(8.0, 0.0), br - egui::vec2(0.0, 8.0)],
                                egui::Stroke::new(1.2, grip_col),
                            );
                            ui.painter().line_segment(
                                [br - egui::vec2(4.0, 0.0), br - egui::vec2(0.0, 4.0)],
                                egui::Stroke::new(1.2, grip_col),
                            );
                        });
                });
            if let Some(fp) = self.dock.floating.iter_mut().find(|p| p.item == item) {
                let next_size = egui::vec2(
                    (target_size.x + resize_delta.x).clamp(320.0, max_float_w),
                    (target_size.y + resize_delta.y).clamp(260.0, max_float_h),
                );
                let next_pos = egui::pos2(
                    (default_pos.x + move_delta.x).clamp(
                        viewport_rect.left() + 8.0,
                        (viewport_rect.right() - next_size.x - 8.0).max(viewport_rect.left() + 8.0),
                    ),
                    (default_pos.y + move_delta.y).clamp(
                        viewport_rect.top() + 8.0,
                        (viewport_rect.bottom() - next_size.y - 8.0).max(viewport_rect.top() + 8.0),
                    ),
                );
                let _ = area_resp;
                fp.rect = egui::Rect::from_min_size(next_pos, next_size);
            }
        }
        if float_popout_history {
            self.pop_out_command_history_window(ctx, None);
        }
        if let Some(item) = float_redock {
            let side = match item {
                DockItem::Sessions => DropSide::Left,
                DockItem::Sftp | DockItem::CommandHistory => DropSide::Bottom,
                _ => DropSide::Right,
            };
            self.dock.dock_item(item, DropTarget::RootEdge(side));
        }
        if let Some(item) = float_close {
            self.dock.remove_item(item);
        }

        // Drag & drop hit-testing and release
        if let Some(payload) = drag_payload {
            let released = ctx.input(|i| i.pointer.any_released());
            if let Some(pointer) = ctx.pointer_latest_pos() {
                // Priority 1: Dropping onto ANY leaf's header bar -> reorder within same leaf or merge into target leaf at exact position
                if let Some((target_leaf, hdr_rect, tab_rects)) = header_drop_zones
                    .iter()
                    .find(|(_, hdr, _)| hdr.contains(pointer))
                {
                    let insert_index = tab_rects
                        .iter()
                        .take_while(|(_, r)| r.center().x < pointer.x)
                        .count();
                    let bar_x = if let Some((_, r)) = tab_rects.get(insert_index) {
                        r.left() - 2.0
                    } else if let Some((_, r)) = tab_rects.last() {
                        r.right() + 2.0
                    } else {
                        hdr_rect.left() + 8.0
                    }
                    .clamp(
                        hdr_rect.left() + 6.0,
                        (hdr_rect.right() - 6.0).max(hdr_rect.left() + 6.0),
                    );
                    let painter = ctx.layer_painter(egui::LayerId::new(
                        egui::Order::Foreground,
                        egui::Id::unique("dock_tab_insert_indicator"),
                    ));
                    painter.rect_stroke(
                        hdr_rect.shrink(1.0),
                        6.0,
                        egui::Stroke::new(1.5, surface.accent.gamma_multiply(0.8)),
                        egui::StrokeKind::Inside,
                    );
                    painter.line_segment(
                        [
                            egui::pos2(bar_x, hdr_rect.top() + 4.0),
                            egui::pos2(bar_x, hdr_rect.bottom() - 4.0),
                        ],
                        egui::Stroke::new(2.5, surface.accent),
                    );
                    if released {
                        self.dock.reorder_or_insert_in_leaf_from(
                            payload.item,
                            payload.source_leaf,
                            *target_leaf,
                            insert_index,
                        );
                        egui::DragAndDrop::clear_payload(ctx);
                    }
                } else if let Some((target, preview_rect)) =
                    DockWorkspace::hit_test_drop(tree_rect, &leaf_rects, pointer)
                {
                    draw_drop_overlay(ui, target, preview_rect, surface.accent);
                    if released {
                        self.dock
                            .dock_item_from(payload.item, payload.source_leaf, target);
                        egui::DragAndDrop::clear_payload(ctx);
                    }
                } else if payload.item.is_tool() {
                    // Dragged outside the workspace tree (e.g., over top chrome or outside main window):
                    // pop out CommandHistory as a true standalone OS window, or float other tool panels.
                    draw_popout_hint(ui, viewport_rect, pointer, payload.item, surface.accent);
                    if released {
                        if payload.item == DockItem::CommandHistory {
                            self.pop_out_command_history_window(ctx, Some(pointer));
                        } else {
                            let float_size =
                                egui::vec2(460.0_f32.min(max_float_w), 420.0_f32.min(max_float_h));
                            let float_pos = egui::pos2(
                                (pointer.x - float_size.x * 0.5).clamp(
                                    viewport_rect.left() + 8.0,
                                    (viewport_rect.right() - float_size.x - 8.0)
                                        .max(viewport_rect.left() + 8.0),
                                ),
                                pointer.y.clamp(
                                    viewport_rect.top() + 8.0,
                                    (viewport_rect.bottom() - float_size.y - 8.0)
                                        .max(viewport_rect.top() + 8.0),
                                ),
                            );
                            self.dock.float_item(
                                payload.item,
                                egui::Rect::from_min_size(float_pos, float_size),
                            );
                        }
                        egui::DragAndDrop::clear_payload(ctx);
                    }
                } else if released {
                    egui::DragAndDrop::clear_payload(ctx);
                }
            } else if released {
                if payload.item == DockItem::CommandHistory {
                    self.pop_out_command_history_window(ctx, None);
                }
                egui::DragAndDrop::clear_payload(ctx);
            }
        }

        self.dock_tab_scroll
            .retain(|id, _| leaf_rects.iter().any(|(lid, _)| lid == id));
        self.dock_tab_overflow
            .retain(|id, _| leaf_rects.iter().any(|(lid, _)| lid == id));
        self.dock_last_active
            .retain(|id, _| leaf_rects.iter().any(|(lid, _)| lid == id));

        self.show_sessions = self.dock.is_visible(DockItem::Sessions);
        self.show_ai_chat = self.dock.is_visible(DockItem::AiChat);
        if self.dock.dirty && !ctx.input(|i| i.pointer.any_down()) {
            let cfg = self.dock.to_config();
            if self.submit(Action::WorkspaceLayout(Some(cfg)), Pending::Update) {
                self.dock.dirty = false;
            }
        }

        (search_keys, local_reopen, selection_for_ai)
    }

    /// 无边框窗口的边缘缩放：鼠标靠近窗口边缘 6px 时显示缩放光标，按下即开始系统缩放。
    fn handle_window_resize(ctx: &egui::Context) {
        use egui::viewport::ResizeDirection as D;
        if ctx.input(|i| {
            i.viewport().maximized.unwrap_or(false) || i.viewport().fullscreen.unwrap_or(false)
        }) {
            return;
        }
        let screen = ctx.content_rect();
        let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) else {
            return;
        };
        if !screen.contains(pos) {
            return;
        }
        let m = 6.0;
        let left = pos.x - screen.left() < m;
        let right = screen.right() - pos.x < m;
        // Match the 3 px top header margin so menu items and window controls are not hijacked.
        let top = pos.y - screen.top() < 3.0;
        let bottom = screen.bottom() - pos.y < m;
        let direction = match (left, right, top, bottom) {
            (true, _, true, _) => Some(D::NorthWest),
            (_, true, true, _) => Some(D::NorthEast),
            (true, _, _, true) => Some(D::SouthWest),
            (_, true, _, true) => Some(D::SouthEast),
            (true, ..) => Some(D::West),
            (_, true, ..) => Some(D::East),
            (_, _, true, _) => Some(D::North),
            (_, _, _, true) => Some(D::South),
            _ => None,
        };
        if let Some(direction) = direction {
            ctx.set_cursor_icon(match direction {
                D::North | D::South => egui::CursorIcon::ResizeVertical,
                D::East | D::West => egui::CursorIcon::ResizeHorizontal,
                D::NorthWest | D::SouthEast => egui::CursorIcon::ResizeNwSe,
                D::NorthEast | D::SouthWest => egui::CursorIcon::ResizeNeSw,
            });
            if ctx.input(|i| i.pointer.primary_pressed()) {
                ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(direction));
            }
        }
    }

    fn draw_window_controls(
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        controls_rect: egui::Rect,
        id_salt: impl std::hash::Hash + std::fmt::Debug,
        bg_fill: Color32,
        pill_bg: Color32,
    ) {
        let btn_w = controls_rect.width() / 3.0;
        let btn_h = controls_rect.height().min(26.0);
        ui.scope_builder(
            egui::UiBuilder::new()
                .id_salt(id_salt)
                .max_rect(controls_rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
            |ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                for kind in 0..3 {
                    let (rect, resp) =
                        ui.allocate_exact_size(egui::vec2(btn_w, btn_h), egui::Sense::click());
                    let hovered = resp.hovered();
                    if hovered {
                        let fill = if kind == 2 {
                            Color32::from_rgb(220, 53, 69)
                        } else {
                            pill_bg
                        };
                        ui.painter()
                            .rect_filled(rect.shrink2(egui::vec2(2.0, 1.0)), 6.0, fill);
                    }
                    let ink = if hovered && kind == 2 {
                        Color32::WHITE
                    } else {
                        ui.visuals().text_color()
                    };
                    let stroke = egui::Stroke::new(1.2, ink);
                    let c = rect.center();
                    let p = ui.painter();
                    match kind {
                        0 => {
                            p.line_segment(
                                [c + egui::vec2(-5.0, 0.0), c + egui::vec2(5.0, 0.0)],
                                stroke,
                            );
                        }
                        1 => {
                            let r = egui::Rect::from_center_size(c, egui::vec2(10.0, 10.0));
                            if maximized {
                                let back = r.translate(egui::vec2(2.0, -2.0)).shrink(1.0);
                                p.rect_stroke(back, 1.0, stroke, egui::StrokeKind::Inside);
                                p.rect_filled(
                                    r.shrink(1.0).translate(egui::vec2(-1.0, 1.0)),
                                    1.0,
                                    bg_fill,
                                );
                                p.rect_stroke(
                                    r.shrink(1.0).translate(egui::vec2(-1.0, 1.0)),
                                    1.0,
                                    stroke,
                                    egui::StrokeKind::Inside,
                                );
                            } else {
                                p.rect_stroke(r, 1.5, stroke, egui::StrokeKind::Inside);
                            }
                        }
                        _ => {
                            p.line_segment(
                                [c + egui::vec2(-5.0, -5.0), c + egui::vec2(5.0, 5.0)],
                                stroke,
                            );
                            p.line_segment(
                                [c + egui::vec2(-5.0, 5.0), c + egui::vec2(5.0, -5.0)],
                                stroke,
                            );
                        }
                    }
                    let resp = resp.on_hover_text(match kind {
                        0 => tr("最小化"),
                        1 => {
                            if maximized {
                                tr("还原")
                            } else {
                                tr("最大化")
                            }
                        }
                        _ => tr("关闭"),
                    });
                    if resp.clicked() {
                        ctx.send_viewport_cmd(match kind {
                            0 => egui::ViewportCommand::Minimized(true),
                            1 => egui::ViewportCommand::Maximized(!maximized),
                            _ => egui::ViewportCommand::Close,
                        });
                    }
                }
            },
        );
    }

    fn draw_modern_header(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        use crate::composer_icons::{Icon, icon_button, image, image_sized};
        use crate::dock_layout::DockItem;

        // 无边框窗口：边缘缩放始终生效；顶部各栏全部隐藏时不渲染 header，让下方面板自动贴边。
        Self::handle_window_resize(ctx);
        if !self.config.chrome.has_top_header() {
            return;
        }
        let show_row1 = self.config.chrome.has_top_row();
        let dark = ui.visuals().dark_mode;
        let surface = crate::ui_appearance::modern_surface(&self.config, dark);

        egui::Panel::top("header")
            .show_separator_line(false)
            .frame(
                egui::Frame::NONE
                    .fill(surface.card_header_bg)
                    .inner_margin(egui::Margin {
                        left: 10,
                        right: 10,
                        top: 3,
                        bottom: 3,
                    })
                    .stroke(surface.subtle_stroke),
            )
            .show(ui, |ui| {
                let mut action = None;
                let mut recent_profile = None;
                let mut export_profile = None;
                for text_style in [egui::TextStyle::Button, egui::TextStyle::Body] {
                    ui.style_mut().text_styles.insert(
                        text_style,
                        egui::FontId::proportional(navigation_size(&self.config)),
                    );
                }

                // Row 1: Unified top bar (Brand + Menus | Quick Search Slot | Segmented Dock Bar + Window controls)
                if show_row1 {
                    let (row1_rect, _) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 30.0),
                        egui::Sense::hover(),
                    );
                    // 空白处拖动窗口、双击最大化/还原（先注册，后绘制的控件优先响应）
                    let drag = ui.interact(
                        row1_rect,
                        ui.scope_id().with("titlebar_drag"),
                        egui::Sense::click_and_drag(),
                    );
                    if drag.double_clicked() {
                        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
                    } else if drag.drag_started() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                    }
                    let controls_w = if self.config.chrome.window_controls {
                        122.0_f32
                    } else {
                        0.0
                    };
                    let toolbar_w = if self.config.chrome.toolbar {
                        276.0_f32.min(row1_rect.width() * 0.48)
                    } else {
                        0.0
                    };
                    let right_w = toolbar_w + controls_w;

                    // Left: Brand + 7 Menus
                    if self.config.chrome.menu {
                        let left_rect = egui::Rect::from_min_max(
                            row1_rect.min,
                            egui::pos2(
                                (row1_rect.right() - right_w - 8.0).max(row1_rect.left() + 40.0),
                                row1_rect.bottom(),
                            ),
                        );
                        ui.scope_builder(
                            egui::UiBuilder::new()
                                .id_salt("modern_header_left")
                                .max_rect(left_rect)
                                .layout(egui::Layout::left_to_right(egui::Align::Center)),
                            |ui| {
                                ui.set_clip_rect(left_rect);
                                ui.spacing_mut().item_spacing.x = 4.0;
                                ui.add(crate::brand::logo_image(ui.ctx()));
                                ui.label(
                                    RichText::new("RShell")
                                        .strong()
                                        .size(14.5)
                                        .color(ui.visuals().strong_text_color()),
                                );
                                ui.add_space(4.0);
                                let menu_style = |style: &mut egui::Style| {
                                    egui::containers::menu::menu_style(style);
                                    style.spacing.item_spacing.x = 2.0;
                                    style.spacing.button_padding = egui::vec2(6.0, 3.0);
                                };
                                menu_style(ui.style_mut());
                                for (title, entries) in [
                                    (
                                        tr("文件(F)"),
                                        vec![
                                            (tr("新建 SSH / Telnet / 串口会话…"), 0),
                                            (tr("新建 SSH 隧道连接…"), 16),
                                            (tr("默认 Shell"), 1),
                                            (tr("关闭当前标签"), 8),
                                        ],
                                    ),
                                    (tr("编辑(E)"), vec![(tr("复制选区"), 4), (tr("查找…"), 5)]),
                                    (
                                        tr("查看(V)"),
                                        vec![
                                            (tr("显示 / 隐藏会话"), 7),
                                            (tr("显示 / 隐藏 AI 对话"), 11),
                                            (tr("显示 / 隐藏 SFTP 文件"), 17),
                                            (tr("本地命令历史（独立窗口）"), 18),
                                            (tr("停靠 / 隐藏本地命令历史面板"), 19),
                                            (tr("回到底部"), 6),
                                        ],
                                    ),
                                    (
                                        tr("工具(T)"),
                                        vec![
                                            (tr("重新连接"), 2),
                                            (
                                                self.tabs
                                                    .get(self.active)
                                                    .map_or(tr("断开连接"), Tab::disconnect_label),
                                                3,
                                            ),
                                            (tr("SFTP 文件传输…"), 12),
                                            (tr("JumpServer 堡垒机配置…"), 15),
                                        ],
                                    ),
                                    (tr("选项(O)"), vec![(tr("设置…"), 9)]),
                                ] {
                                    ui.menu_button(title, |ui| {
                                        if title == tr("查看(V)") {
                                            ui.menu_button(tr("组件查看模式"), |ui| {
                                                let current_mode =
                                                    self.current_component_view_mode();
                                                for mode in ComponentViewMode::ALL {
                                                    if ui
                                                        .selectable_label(
                                                            current_mode == Some(mode),
                                                            mode.label(),
                                                        )
                                                        .clicked()
                                                    {
                                                        self.apply_component_view_mode(mode);
                                                        ui.close();
                                                    }
                                                }
                                            });
                                            ui.menu_button(tr("界面栏显示"), |ui| {
                                                self.draw_chrome_options(ui)
                                            });
                                            ui.separator();
                                        }
                                        if title == tr("工具(T)") {
                                            if ui.button(tr("主机密钥管理器(H)…")).clicked()
                                            {
                                                self.keys.hosts_open = true;
                                                ui.close();
                                            }
                                            if ui.button(tr("用户密钥管理器(U)…")).clicked()
                                            {
                                                self.keys.open = true;
                                                self.refresh_user_keys(ctx.clone());
                                                ui.close();
                                            }
                                            ui.separator();
                                        }
                                        for (label, id) in entries {
                                            if ui.button(label).clicked() {
                                                action = Some(id);
                                                ui.close();
                                            }
                                            if title == tr("文件(F)") && id == 0 {
                                                ui.menu_button(tr("导入/导出"), |ui| {
                                                    for (label, action_id) in [
                                                        (tr("导入 Xshell 会话 (.xts)…"), 13),
                                                        (tr("导入 RShell 会话 (.rsh)…"), 14),
                                                    ] {
                                                        if ui.button(label).clicked() {
                                                            action = Some(action_id);
                                                            ui.close();
                                                        }
                                                    }
                                                    ui.separator();
                                                    for (label, xshell) in [
                                                        (tr("导出全部 RShell 会话 (.rsh)…"), false),
                                                        (tr("导出全部给 Xshell (.xts)…"), true),
                                                    ] {
                                                        let available =
                                                            self.config.profiles.iter().any(
                                                                |profile| {
                                                                    !xshell
                                                                        || profile.protocol
                                                                            != Protocol::Serial
                                                                },
                                                            );
                                                        if ui
                                                            .add_enabled(
                                                                available,
                                                                egui::Button::new(label),
                                                            )
                                                            .clicked()
                                                        {
                                                            export_profile = Some(xshell);
                                                            ui.close();
                                                        }
                                                    }
                                                });
                                            }
                                        }
                                        if title == tr("工具(T)") {
                                            if ui.button(tr("数据加密与解锁…")).clicked() {
                                                self.settings = true;
                                                self.settings_page =
                                                    settings_view::SettingsPage::Encryption;
                                                ui.close();
                                            }
                                            #[cfg(windows)]
                                            if ui.button(tr("MCP 设置…")).clicked() {
                                                self.settings = true;
                                                self.settings_page =
                                                    settings_view::SettingsPage::Mcp;
                                                ui.close();
                                            }
                                        }
                                        if title == tr("文件(F)") {
                                            ui.menu_button(tr("最近连接"), |ui| {
                                                let recent: Vec<_> = self
                                                    .config
                                                    .recent
                                                    .iter()
                                                    .filter_map(|id| {
                                                        self.config
                                                            .profiles
                                                            .iter()
                                                            .find(|p| p.id == *id)
                                                    })
                                                    .collect();
                                                if recent.is_empty()
                                                    && self.jumpserver.recent.is_empty()
                                                {
                                                    ui.add_enabled(
                                                        false,
                                                        egui::Button::new(tr("暂无最近连接")),
                                                    );
                                                }
                                                for profile in recent {
                                                    if ui.button(&profile.name).clicked() {
                                                        recent_profile = Some(profile.clone());
                                                        ui.close();
                                                    }
                                                }
                                                if !self.jumpserver.recent.is_empty() {
                                                    ui.separator();
                                                    let mut selected = None;
                                                    for asset in &self.jumpserver.recent {
                                                        if ui
                                                            .button(format!(
                                                                "JumpServer · {}",
                                                                asset.name
                                                            ))
                                                            .clicked()
                                                        {
                                                            selected = Some(asset.clone());
                                                            ui.close();
                                                        }
                                                    }
                                                    if let Some(asset) = selected {
                                                        self.open_jump_asset(ctx, asset);
                                                    }
                                                }
                                            });
                                        }
                                    });
                                }
                                ui.menu_button(tr("窗口(W)"), |ui| {
                                    for (layout, label) in [
                                        (TerminalLayout::Single, tr("单终端（合并分屏）")),
                                        (TerminalLayout::Columns, tr("左右分屏")),
                                        (TerminalLayout::Rows, tr("上下分屏")),
                                        (TerminalLayout::Grid, tr("网格分屏")),
                                    ] {
                                        if ui
                                            .selectable_label(self.terminal_layout == layout, label)
                                            .clicked()
                                        {
                                            self.apply_terminal_layout(layout);
                                            ui.close();
                                        }
                                    }
                                    ui.separator();
                                    let mut selected_tab = None;
                                    for (index, tab) in self.tabs.iter().enumerate() {
                                        if ui
                                            .selectable_label(index == self.active, &tab.title)
                                            .clicked()
                                        {
                                            selected_tab = Some(index);
                                            ui.close();
                                        }
                                    }
                                    if let Some(index) = selected_tab {
                                        self.active = index;
                                        self.tabs[index].focus = true;
                                    }
                                });
                                ui.menu_button(tr("帮助(H)"), |ui| {
                                    if ui.button(tr("关于与更新…")).clicked() {
                                        self.updates.open = true;
                                        ui.close();
                                    }
                                });
                            },
                        );
                    }

                    // Right: Reconnect/Disconnect + Unified Segmented Dock Toggles
                    if self.config.chrome.toolbar {
                        let right_rect = egui::Rect::from_min_max(
                            egui::pos2(row1_rect.right() - right_w, row1_rect.top()),
                            egui::pos2(row1_rect.right() - controls_w - 4.0, row1_rect.bottom()),
                        );
                        let can_reconnect = self.tabs.get(self.active).is_some_and(|t| !t.local);
                        let active_tab = self.tabs.get(self.active);
                        let can_disconnect = active_tab.is_some_and(Tab::can_disconnect);
                        let disconnect_label =
                            active_tab.map_or(tr("断开连接"), Tab::disconnect_label);
                        ui.scope_builder(
                            egui::UiBuilder::new()
                                .id_salt("modern_header_right")
                                .max_rect(right_rect)
                                .layout(egui::Layout::right_to_left(egui::Align::Center)),
                            |ui| {
                                ui.set_clip_rect(right_rect);
                                ui.spacing_mut().item_spacing.x = 4.0;
                                egui::Frame::NONE
                                    .fill(surface.pill_bg)
                                    .stroke(surface.subtle_stroke)
                                    .corner_radius(7)
                                    .inner_margin(egui::Margin::same(2))
                                    .show(ui, |ui| {
                                        ui.spacing_mut().item_spacing.x = 2.0;
                                        for (item, icon, label, id) in [
                                            (DockItem::AiChat, Icon::Agent, "AI", 11),
                                            (DockItem::Sftp, Icon::Transfer, "SFTP", 12),
                                            (
                                                DockItem::CommandHistory,
                                                Icon::History,
                                                tr("历史"),
                                                18,
                                            ),
                                        ] {
                                            let active = if item == DockItem::Sftp {
                                                self.tabs.iter().any(|t| t.transfer.open)
                                                    || self.dock.is_visible(item)
                                            } else if item == DockItem::CommandHistory {
                                                self.cmd_history.window_open
                                                    || self.dock.is_visible(item)
                                            } else {
                                                self.dock.is_visible(item)
                                            };
                                            let fg = if active {
                                                surface.accent
                                            } else {
                                                ui.visuals().text_color()
                                            };
                                            let btn = egui::Button::image_and_text(
                                                image_sized(icon, 12.0, fg),
                                                RichText::new(label).color(fg),
                                            )
                                            .min_size(egui::vec2(0.0, 22.0))
                                            .fill(if active {
                                                surface.pill_active_bg
                                            } else {
                                                Color32::TRANSPARENT
                                            })
                                            .corner_radius(5);
                                            let tooltip = if item == DockItem::Sftp {
                                                tr("SFTP 文件传输…").to_string()
                                            } else {
                                                format!("{}{}", tr("显示 / 隐藏"), item.title())
                                            };
                                            if ui.add(btn).on_hover_text(tooltip).clicked() {
                                                action = Some(id);
                                            }
                                        }
                                    });
                                ui.add_space(2.0);
                                if ui
                                    .add_enabled_ui(can_disconnect, |ui| {
                                        icon_button(ui, Icon::Disconnect, 0.92)
                                            .on_hover_text(disconnect_label)
                                    })
                                    .inner
                                    .clicked()
                                {
                                    action = Some(3);
                                }
                                if ui
                                    .add_enabled_ui(can_reconnect, |ui| {
                                        icon_button(ui, Icon::Reconnect, 0.92)
                                            .on_hover_text(tr("重新连接"))
                                    })
                                    .inner
                                    .clicked()
                                {
                                    action = Some(2);
                                }
                                if !self.pending.is_empty() {
                                    ui.spinner();
                                }
                            },
                        );
                    }

                    // Window controls (minimize / maximize-restore / close)
                    if self.config.chrome.window_controls {
                        let controls_rect = egui::Rect::from_min_max(
                            egui::pos2(row1_rect.right() - controls_w, row1_rect.top()),
                            row1_rect.max,
                        );
                        Self::draw_window_controls(
                            ui,
                            ctx,
                            controls_rect,
                            "modern_window_controls",
                            surface.card_bg,
                            surface.pill_bg,
                        );
                    }
                }

                // Row 2: Full-width left-aligned Quick Session Capsules
                if self.config.chrome.shortcuts {
                    if show_row1 {
                        ui.add_space(2.0);
                    }
                    let (row2_rect, _) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 26.0),
                        egui::Sense::hover(),
                    );
                    if !show_row1 {
                        // Row 1 隐藏后，快捷栏空白处承接窗口拖动与双击最大化/还原
                        let drag = ui.interact(
                            row2_rect,
                            ui.scope_id().with("shortcut_titlebar_drag"),
                            egui::Sense::click_and_drag(),
                        );
                        if drag.double_clicked() {
                            let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
                            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
                        } else if drag.drag_started() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                        }
                    }
                    let row2_controls_w = if !self.config.chrome.window_controls {
                        96.0_f32
                    } else {
                        0.0
                    };
                    let row2_left_rect = egui::Rect::from_min_max(
                        row2_rect.min,
                        egui::pos2(
                            (row2_rect.right()
                                - row2_controls_w
                                - if row2_controls_w > 0.0 { 4.0 } else { 0.0 })
                            .max(row2_rect.left() + 80.0),
                            row2_rect.bottom(),
                        ),
                    );
                    ui.scope_builder(
                        egui::UiBuilder::new()
                            .id_salt("modern_shortcuts_left")
                            .max_rect(row2_left_rect)
                            .layout(egui::Layout::left_to_right(egui::Align::Center)),
                        |ui| {
                            ui.set_clip_rect(row2_left_rect);
                            ui.spacing_mut().item_spacing.x = 5.0;
                            let mgr_btn = egui::Button::image_and_text(
                                image_sized(Icon::QuickList, 12.0, ui.visuals().weak_text_color()),
                                RichText::new(tr("快捷管理")).color(ui.visuals().text_color()),
                            )
                            .min_size(egui::vec2(0.0, 22.0))
                            .fill(Color32::TRANSPARENT)
                            .stroke(surface.subtle_stroke)
                            .corner_radius(6);
                            if ui
                                .add(mgr_btn)
                                .on_hover_text(tr("管理快捷栏分组与排序"))
                                .clicked()
                            {
                                self.shortcut_manager = true;
                            }
                            let (sep_rect, _) =
                                ui.allocate_exact_size(egui::vec2(3.0, 14.0), egui::Sense::hover());
                            ui.painter().line_segment(
                                [
                                    egui::pos2(sep_rect.center().x, sep_rect.top()),
                                    egui::pos2(sep_rect.center().x, sep_rect.bottom()),
                                ],
                                surface.subtle_stroke,
                            );

                            let strip_width = (ui.available_width() - 36.0).max(40.0);
                            let shortcuts = egui::ScrollArea::horizontal()
                                .id_salt("session_shortcuts")
                                .max_width(strip_width)
                                .auto_shrink([false, true])
                                .scroll_bar_visibility(
                                    egui::scroll_area::ScrollBarVisibility::AlwaysHidden,
                                )
                                .horizontal_scroll_offset(self.shortcut_offset)
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.spacing_mut().item_spacing.x = 5.0;
                                        let shortcuts: Vec<_> =
                                            self.pinned_sessions().cloned().collect();
                                        if shortcuts.is_empty() {
                                            ui.weak(tr("拖入会话或点「快捷管理」固定到快捷栏"));
                                        }
                                        for profile in shortcuts {
                                            let is_live = self.tabs.iter().any(|t| {
                                                !t.local
                                                    && t.connected
                                                    && t.profile.id == profile.id
                                            });
                                            let response = ui
                                                .push_id(profile.id, |ui| {
                                                    draw_quick_session_capsule(
                                                        ui, &profile, is_live, &surface, dark,
                                                    )
                                                })
                                                .inner
                                                .on_hover_text(format!(
                                                    "{}\n{}",
                                                    profile.name,
                                                    profile.endpoint()
                                                ));
                                            response.context_menu(|ui| {
                                                if ui.button(tr("编辑会话")).clicked() {
                                                    self.open_profile_editor(
                                                        profile.clone(),
                                                        false,
                                                        None,
                                                    );
                                                    ui.close();
                                                }
                                                if ui.button(tr("管理快捷栏")).clicked() {
                                                    self.shortcut_selection = Some(profile.id);
                                                    self.shortcut_manager = true;
                                                    ui.close();
                                                }
                                                ui.separator();
                                                if ui.button(tr("从快捷栏移除")).clicked() {
                                                    self.submit(
                                                        Action::SetShortcut {
                                                            id: profile.id,
                                                            enabled: false,
                                                        },
                                                        Pending::Update,
                                                    );
                                                    ui.close();
                                                }
                                            });
                                            if response.clicked() {
                                                self.open_profile(profile);
                                            }
                                        }
                                    });
                                });
                            let max_offset =
                                (shortcuts.content_size.x - shortcuts.inner_rect.width()).max(0.0);
                            self.shortcut_offset =
                                shortcuts.state.clamped_offset().x.clamp(0.0, max_offset);
                            if max_offset > 1.0 {
                                if ui
                                    .add_enabled(
                                        self.shortcut_offset > 1.0,
                                        egui::Button::image(
                                            image(Icon::ChevronRight, ui.visuals().text_color())
                                                .rotate(std::f32::consts::PI, egui::vec2(0.5, 0.5))
                                                .fit_to_exact_size(egui::vec2(11.0, 11.0)),
                                        )
                                        .frame(false),
                                    )
                                    .on_hover_text(tr("快捷栏向左翻页"))
                                    .clicked()
                                {
                                    self.shortcut_offset =
                                        (self.shortcut_offset - strip_width).max(0.0);
                                }
                                if ui
                                    .add_enabled(
                                        self.shortcut_offset < max_offset - 1.0,
                                        egui::Button::image(
                                            image(Icon::ChevronRight, ui.visuals().text_color())
                                                .fit_to_exact_size(egui::vec2(11.0, 11.0)),
                                        )
                                        .frame(false),
                                    )
                                    .on_hover_text(tr("快捷栏向右翻页"))
                                    .clicked()
                                {
                                    self.shortcut_offset =
                                        (self.shortcut_offset + strip_width).min(max_offset);
                                }
                            }
                            let shortcut_target = ui.interact(
                                shortcuts.inner_rect,
                                ui.scope_id().with("shortcut_drop"),
                                egui::Sense::hover(),
                            );
                            if let Some(payload) =
                                shortcut_target.dnd_hover_payload::<SessionDrag>()
                                && let SessionDrag::Profile(id) = *payload
                                && self.config.profiles.iter().any(|p| p.id == id)
                            {
                                ui.painter().rect_stroke(
                                    shortcuts.inner_rect.shrink(1.0),
                                    6.0,
                                    egui::Stroke::new(2.0, surface.accent),
                                    egui::StrokeKind::Inside,
                                );
                                if shortcut_target
                                    .dnd_release_payload::<SessionDrag>()
                                    .is_some()
                                    && !self.config.shortcut_profiles.contains(&id)
                                {
                                    self.submit(
                                        Action::SetShortcut { id, enabled: true },
                                        Pending::Update,
                                    );
                                }
                            }
                        },
                    );
                    if row2_controls_w > 0.0 {
                        let controls_rect = egui::Rect::from_min_max(
                            egui::pos2(row2_rect.right() - row2_controls_w, row2_rect.top()),
                            row2_rect.max,
                        );
                        Self::draw_window_controls(
                            ui,
                            ctx,
                            controls_rect,
                            "shortcut_window_controls",
                            surface.card_bg,
                            surface.pill_bg,
                        );
                    }
                }

                if let Some(action) = action {
                    self.chrome_action(action, ctx);
                }
                if let Some(profile) = recent_profile {
                    self.open_profile(profile);
                }
                if let Some(export) = export_profile {
                    self.choose_session_file(ctx, Some(export));
                }
            });
    }

    fn draw_modern_status(&mut self, ui: &mut egui::Ui) {
        let dark = ui.visuals().dark_mode;
        let surface = crate::ui_appearance::modern_surface(&self.config, dark);
        egui::Panel::bottom("status")
            .frame(
                egui::Frame::NONE
                    .fill(surface.card_header_bg)
                    .inner_margin(egui::Margin::symmetric(12, 3))
                    .stroke(surface.subtle_stroke),
            )
            .show(ui, |ui| {
                let status_chip = |ui: &mut egui::Ui, text: &str, mono: bool| {
                    egui::Frame::NONE
                        .fill(surface.pill_bg)
                        .corner_radius(4)
                        .inner_margin(egui::Margin::symmetric(6, 1))
                        .show(ui, |ui| {
                            let rt = RichText::new(text)
                                .size(11.0)
                                .color(ui.visuals().weak_text_color());
                            ui.label(if mono { rt.monospace() } else { rt });
                        });
                };

                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if let Some(tab) = self.tabs.get(self.active) {
                        let dot_color = if tab.connected {
                            if dark {
                                Color32::from_rgb(52, 211, 153)
                            } else {
                                Color32::from_rgb(22, 163, 74)
                            }
                        } else if tab.finished {
                            Color32::from_rgb(239, 68, 68)
                        } else {
                            Color32::GRAY
                        };
                        let (dot_rect, _) =
                            ui.allocate_exact_size(egui::vec2(10.0, 14.0), egui::Sense::hover());
                        if tab.connected {
                            ui.painter().circle_filled(
                                dot_rect.center(),
                                5.0,
                                dot_color.gamma_multiply(0.20),
                            );
                        }
                        ui.painter()
                            .circle_filled(dot_rect.center(), 3.0, dot_color);
                        let status_text = tr(&tab.status);
                        ui.label(
                            RichText::new(status_text)
                                .size(11.5)
                                .color(if tab.connected {
                                    ui.visuals().text_color()
                                } else {
                                    dot_color
                                }),
                        );
                        let extra_identity = if tab.local {
                            let shell_name = tr(tab.local_shell.label());
                            if status_text.contains(shell_name) {
                                None
                            } else {
                                Some(shell_name.to_owned())
                            }
                        } else if tab.profile.host.trim().is_empty() {
                            None
                        } else {
                            let ep = tab.profile.endpoint();
                            if status_text.contains(&ep) {
                                None
                            } else {
                                Some(ep)
                            }
                        };
                        if let Some(identity) = extra_identity {
                            ui.weak("·");
                            ui.label(
                                RichText::new(identity)
                                    .monospace()
                                    .size(11.0)
                                    .color(ui.visuals().weak_text_color()),
                            );
                        }
                    } else {
                        ui.label(RichText::new(tr("就绪 · 配置保存在本机")).size(11.5).weak());
                    }
                    if self.session_file_busy() {
                        ui.spinner();
                        ui.label(RichText::new(tr("正在处理会话文件…")).size(11.5));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        let term_panes = self.dock.terminal_leaf_count();
                        let collapsed = self.dock.collapsed.len();
                        let summary = if crate::i18n::is_en() {
                            if collapsed > 0 {
                                format!("{term_panes} panes · {collapsed} collapsed")
                            } else if term_panes == 1 {
                                "1 pane".into()
                            } else {
                                format!("{term_panes} panes")
                            }
                        } else if collapsed > 0 {
                            format!("{term_panes} 终端屏 · {collapsed} 已折叠")
                        } else {
                            format!("{term_panes} 终端屏")
                        };
                        status_chip(ui, &summary, false);
                        if let Some(tab) = self.tabs.get(self.active) {
                            status_chip(ui, &format!("{} × {}", tab.size.0, tab.size.1), true);
                            status_chip(ui, "UTF-8", true);
                            let proto = if tab.local {
                                "ConPTY"
                            } else {
                                match tab.profile.protocol {
                                    Protocol::Ssh => "SSH-2",
                                    Protocol::Telnet => "Telnet",
                                    Protocol::Serial => "Serial",
                                }
                            };
                            status_chip(ui, proto, true);
                        }
                    });
                });
                ui.interact(
                    ui.max_rect(),
                    ui.scope_id().with("status_chrome_menu"),
                    egui::Sense::click(),
                )
                .on_hover_text(tr("右键可隐藏或恢复界面栏"))
                .context_menu(|ui| self.draw_chrome_options(ui));
            });
    }
}

impl eframe::App for App {
    fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
        visuals.panel_fill.to_normalized_gamma_f32()
    }

    fn raw_input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        text_edit_clipboard_shortcuts(ctx, input);
    }

    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_session_file_picker();
        self.poll_store(ctx);
        self.poll_ai_request();
        self.poll_cli_skill_install();
        self.updates.poll();
        if self.updates.exit_for_install {
            self.exit_approved = true;
            self.close_when_idle = true;
        }
        self.poll();
        self.poll_shell_actions(ctx);
        #[cfg(windows)]
        self.poll_mcp(ctx);
        self.sync_live_vault_lock_transition(ctx);
        self.tick_vault_hotplug(ctx);
        self.tick_command_history(ctx);
        if ctx.input(|input| input.viewport().close_requested()) {
            if !self.exit_approved
                && !self.smoke
                && self.config.session_options.confirm_exit
                && self.tabs.iter().any(|tab| tab.connected && !tab.local)
            {
                self.confirm_exit_open = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            } else if !self.pending.is_empty() {
                self.close_when_idle = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            }
        }
        if self.close_when_idle && self.pending.is_empty() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        ctx.request_repaint_after(Duration::from_millis(100));
        if self.smoke && self.started.elapsed() > Duration::from_secs(6) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        #[cfg(windows)]
        {
            let appearance = (
                !self.config.light_theme,
                crate::ui_appearance::colors(&self.config, !self.config.light_theme),
            );
            if self.native_chrome != Some(appearance)
                && crate::ui_appearance::apply_native_window_chrome(
                    frame,
                    appearance.1,
                    appearance.0,
                )
            {
                self.native_chrome = Some(appearance);
            }
        }
        let ctx = ui.ctx().clone();
        self.sync_live_vault_lock_transition(&ctx);
        if consume_menu_visibility_shortcut(&ctx) {
            let mut chrome = self.config.chrome;
            chrome.menu = !chrome.menu;
            self.submit(Action::ChromeVisibility(chrome), Pending::Update);
        }
        self.poll_jumpserver(&ctx);
        self.jumpserver_dialog(&ctx);
        clear_selection_on_primary_click(&ctx, self.tabs.get_mut(self.active));
        self.import_dialog(&ctx);
        let session_file_password_open = self.session_file_password.is_some();
        self.session_file_password_dialog(&ctx);
        if !self.screenshot_requested
            && self.started.elapsed() > Duration::from_secs(4)
            && !self
                .tabs
                .iter()
                .any(|tab| tab.ssh_auth_prompt.is_some() || tab.ssh_auth_waiting)
        {
            if let Some(path) = std::env::var_os("RSHELL_SCREENSHOT") {
                ctx.request_screenshot(move |image| {
                    let bytes: Vec<u8> = image.pixels.iter().flat_map(|p| p.to_array()).collect();
                    let result = image::save_buffer(
                        PathBuf::from(path),
                        &bytes,
                        image.width() as u32,
                        image.height() as u32,
                        image::ColorType::Rgba8,
                    );
                    if let Err(error) = result {
                        eprintln!("Screenshot failed: {error}");
                    }
                });
            }
            self.screenshot_requested = true;
        }
        if !self.dock.is_visible(crate::dock_layout::DockItem::Sftp) {
            for tab in &mut self.tabs {
                tab.transfer.show(
                    &ctx,
                    self.runtime.handle(),
                    tab.connection.as_ref(),
                    tab.id,
                    &tab.title,
                );
            }
        } else {
            for tab in &mut self.tabs {
                tab.transfer
                    .poll_background(&ctx, self.runtime.handle(), tab.connection.as_ref());
            }
        }
        self.draw_command_history_window(&ctx);
        if self.active >= self.tabs.len() {
            self.active = 0;
        }
        let mut allow_terminal_input = !self.updates.open
            && !self.jumpserver.modal_open()
            && !self.import_open
            && !session_file_password_open
            && !self.confirm_exit_open
            && self.pending_close.is_none()
            && self.pending_disconnect.is_none()
            && self.rename.is_none()
            && self.folder_editor.is_none()
            && self.editor.is_none()
            && self.host_editor.is_none()
            && self.ai_editor.is_none()
            && self.ai_delete.is_none()
            && !self
                .agent
                .as_ref()
                .is_some_and(agent_view::Run::blocks_input)
            && !self.keys.open
            && !self.keys.hosts_open
            && !self.settings
            && !self.shortcut_manager
            && !self.encryption.is_locked()
            && !self.encryption.modal_open()
            && self.delete.is_none()
            && self.message.is_empty()
            && !self.tabs.iter().any(|tab| {
                tab.host_prompt.is_some() || tab.ssh_auth_prompt.is_some() || tab.ssh_auth_waiting
            });
        #[cfg(windows)]
        {
            allow_terminal_input &= !self.mcp.blocks_input();
        }
        let focus_session_search =
            allow_terminal_input && consume_shortcut(&ctx, &self.config.shortcuts.search_sessions);
        if focus_session_search {
            self.dock
                .ensure_tool_visible(crate::dock_layout::DockItem::Sessions);
            self.show_sessions = true;
            self.ai_maximized = false;
            self.session_search.selected = None;
            for tab in &mut self.tabs {
                tab.focus = false;
            }
        }
        let focus_cmd_history = allow_terminal_input
            && !focus_session_search
            && consume_shortcut(&ctx, &self.config.shortcuts.command_history);
        if focus_cmd_history {
            self.open_and_focus_command_history();
        }
        if allow_terminal_input && !focus_session_search && !focus_cmd_history {
            if consume_shortcut(&ctx, &self.config.shortcuts.new_local) {
                self.start_shell(&ctx, None);
                allow_terminal_input = false;
            }
            if consume_shortcut(&ctx, &self.config.shortcuts.close_tab) {
                self.chrome_action(8, &ctx);
                allow_terminal_input = false;
            }
            if consume_shortcut(&ctx, &self.config.shortcuts.previous_tab)
                || consume_shortcut(&ctx, &self.config.shortcuts.previous_tab_alt)
                || ctx.input_mut(|i| {
                    i.consume_key(
                        egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
                        egui::Key::Tab,
                    )
                })
            {
                self.switch_tab(-1, &ctx);
                allow_terminal_input = false;
            }
            if consume_shortcut(&ctx, &self.config.shortcuts.next_tab)
                || consume_shortcut(&ctx, &self.config.shortcuts.next_tab_alt)
                || ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::Tab))
            {
                self.switch_tab(1, &ctx);
                allow_terminal_input = false;
            }
        }
        self.draw_modern_header(ui, &ctx);
        self.draw_modern_status(ui);
        self.session_search.rows.clear();
        let dialog_blocks_terminal = !allow_terminal_input || self.ai_command.is_some();
        restore_terminal_focus_after_dialog(
            &mut self.terminal_focus_blocked,
            dialog_blocks_terminal,
            self.tabs.get_mut(self.active),
        );
        if ctx.memory(|m| {
            m.has_focus(egui::Id::unique("session_search"))
                || m.has_focus(egui::Id::unique("cmd_history_search"))
        }) {
            for tab in &mut self.tabs {
                tab.focus = false;
            }
        }
        let workspace_allow_input =
            allow_terminal_input && !focus_session_search && !focus_cmd_history;
        let (search_keys, local_reopen, selection_for_ai) = egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(ui.visuals().panel_fill))
            .show(ui, |ui| {
                self.draw_dock_workspace(ui, &ctx, workspace_allow_input, focus_session_search)
            })
            .inner;
        if let Some(target) = self.session_search.navigate(search_keys) {
            ctx.memory_mut(|m| m.surrender_focus(egui::Id::unique("session_search")));
            match target {
                session_tree::SearchTarget::Profile(id) => {
                    if let Some(profile) = self.config.profiles.iter().find(|p| p.id == id).cloned()
                    {
                        self.open_profile(profile);
                    }
                }
                session_tree::SearchTarget::Asset(asset) => self.open_jump_asset(&ctx, asset),
            }
        }
        if search_keys.3 {
            ctx.memory_mut(|m| m.surrender_focus(egui::Id::unique("session_search")));
            if let Some(tab) = self.tabs.get_mut(self.active) {
                tab.focus = true;
            }
        }
        if let Some((tab_id, text)) = selection_for_ai {
            self.add_terminal_selection_to_ai(tab_id, &text);
        }
        if local_reopen {
            self.start_shell(&ctx, None);
        }
        self.rename_dialog(&ctx);
        self.draw_shortcut_dialog(&ctx);
        self.folder_dialog(&ctx);
        self.editor(&ctx);
        self.trust_new_hosts();
        if let Some(id) = self.delete {
            let config_snapshot = self.config.clone();
            egui::Modal::new(egui::Id::unique("delete"))
                .frame(settings_view::modern_window_frame(&ctx, &config_snapshot))
                .show(&ctx, |ui| {
                    settings_view::dialog_style(ui, config_snapshot.ui_font_size);
                    ui.set_width(360.0);
                    ui.heading(tr("删除保存的会话？"));
                    ui.weak(tr("正在运行的连接将保留，主机指纹不会删除。"));
                    ui.separator();
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let danger = egui::Button::new(
                            RichText::new(tr("删除"))
                                .strong()
                                .color(ui.visuals().error_fg_color),
                        );
                        if ui.add(danger).clicked()
                            && self.submit(Action::DeleteProfile(id), Pending::Delete)
                        {
                            self.delete = None;
                        }
                        if ui.button(tr("取消")).clicked() {
                            self.delete = None;
                        }
                    });
                });
        }
        self.draw_settings(&ctx);
        self.draw_key_managers(&ctx);
        self.session_confirmations(&ctx);
        self.draw_ai_editor(&ctx);
        self.draw_ai_command_confirmation(&ctx);
        #[cfg(windows)]
        self.draw_mcp_confirmation(&ctx);
        self.draw_updates(&ctx);
        self.host_editor(&ctx);
        self.draw_encryption_modals(&ctx);
        if !self.message.is_empty() {
            let dark = !self.config.light_theme;
            let window = egui::Window::new(tr("提示"))
                .frame(settings_view::modern_window_frame(&ctx, &self.config))
                .collapsible(false)
                .default_width(340.0)
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .show(&ctx, |ui| {
                    settings_view::dialog_style(ui, self.config.ui_font_size);
                    ui.label(tr(&self.message));
                    ui.separator();
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let primary = settings_view::primary_button(&self.config, dark, tr("确定"));
                        if ui.add(primary).clicked() {
                            self.message.clear();
                        }
                    });
                });
            if settings_view::outside_press(&window) {
                self.message.clear();
            }
        }
        if let Some(tab) = self
            .tabs
            .iter_mut()
            .find(|tab| tab.ssh_auth_prompt.is_some() || tab.ssh_auth_waiting)
        {
            tab.show_ssh_auth(&ctx, self.config.ui_font_size);
        }
        self.draw_vault_lock_overlay(&ctx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adjacent_tab_wraps_in_both_directions() {
        assert_eq!(adjacent_tab(0, 4, -1), 3);
        assert_eq!(adjacent_tab(3, 4, 1), 0);
        assert_eq!(adjacent_tab(1, 4, 1), 2);
        assert_eq!(adjacent_tab(0, 0, 1), 0);
    }

    #[test]
    fn remembered_login_and_edit_have_distinct_behavior() {
        let mut editor = Editor::new(Profile {
            host: "127.0.0.1".into(),
            username: "test".into(),
            remember_secret: true,
            ..Default::default()
        });
        assert_eq!(editor.enter_action(), 2);
        assert!(!editor.accept_secret(Some(Zeroizing::new("test-secret".into()))));
        editor.connect_after_load = true;
        assert!(editor.accept_secret(Some(Zeroizing::new("test-secret".into()))));
        assert!(!editor.accept_secret(None));
        editor.profile.host.clear();
        assert!(!editor.accept_secret(Some(Zeroizing::new("test-secret".into()))));
        editor.profile.remember_secret = false;
        assert_eq!(editor.enter_action(), 3);
    }

    fn frame(ctx: &egui::Context, tab: &mut Tab, events: Vec<egui::Event>, allow: bool) {
        frame_config(ctx, tab, events, allow, &Config::default());
    }

    fn frame_config(
        ctx: &egui::Context,
        tab: &mut Tab,
        events: Vec<egui::Event>,
        allow: bool,
        config: &Config,
    ) -> egui::FullOutput {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            events,
            focused: true,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |root| {
            egui::CentralPanel::default().show(root, |ui| {
                crate::terminal_view::show(ui, tab, config, allow);
            });
        });
        // Headless input tests intentionally have no GPU texture consumer.
        output.textures_delta.clear();
        output
    }

    #[test]
    fn terminal_regains_keyboard_focus_after_dialog_closes() {
        let (ctx, mut tab) = setup();
        tab.focus = false;
        let mut was_blocked = false;
        restore_terminal_focus_after_dialog(&mut was_blocked, true, Some(&mut tab));
        frame(&ctx, &mut tab, vec![], false);
        restore_terminal_focus_after_dialog(&mut was_blocked, false, Some(&mut tab));
        frame(&ctx, &mut tab, vec![], true);
        frame(&ctx, &mut tab, vec![egui::Event::Text("a".into())], true);
        assert_eq!(written(&tab), b"a");
    }

    #[test]
    fn login_command_presets_only_change_the_current_profile() {
        let ctx = egui::Context::default();
        let mut profile = Profile::default();
        let draw = |profile: &mut Profile, events| {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(590.0, 240.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ui| login_command_fields(ui, profile, ShellIdleTimeout::EightHours),
            );
            out.textures_delta.clear();
            out
        };
        let click = |profile: &mut Profile, label: &str| {
            let out = draw(profile, vec![]);
            let pos = out
                .shapes
                .iter()
                .find_map(|s| crate::composer_icons::find_text(&s.shape, label))
                .unwrap_or_else(|| panic!("missing {label}"))
                .visual_bounding_rect()
                .center();
            for pressed in [true, false] {
                draw(
                    profile,
                    vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                );
            }
        };
        let toggle = "连接成功后自动执行命令";
        click(&mut profile, toggle);
        assert_eq!(profile.login_command, "export TMOUT=28800");
        for (label, hours) in [("8 小时", 8), ("24 小时", 24), ("3 天", 72), ("7 天", 168)] {
            click(&mut profile, label);
            assert_eq!(
                profile.login_command,
                format!("export TMOUT={}", hours * 3600)
            );
        }
        profile.login_command = "unset TMOUT".into();
        click(&mut profile, toggle);
        click(&mut profile, toggle);
        assert_eq!(profile.login_command, "unset TMOUT");
        let mut other = Profile::default();
        click(&mut other, toggle);
        assert_eq!(other.login_command, "export TMOUT=28800");
    }

    #[test]
    fn login_command_fits_narrow_dark_panel() {
        let ctx = egui::Context::default();
        ctx.set_visuals(egui::Visuals::dark());
        let mut profile = Profile {
            login_command_enabled: true,
            login_command: "unset TMOUT".into(),
            ..Default::default()
        };
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(280.0, 300.0),
            )),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            login_command_fields(ui, &mut profile, ShellIdleTimeout::default());
            assert!(ui.min_rect().width() <= 280.0);
        });
        output.textures_delta.clear();
        assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,
            egui::Shape::Text(text) if text.galley.job.text == "unset TMOUT")));
    }

    #[test]
    fn session_export_dialog_masks_passwords_in_a_narrow_dark_window() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/credential-tests");
        std::fs::create_dir_all(&root).unwrap();
        let temp = tempfile::tempdir_in(root).unwrap();
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let mut app = App::new(
            &cc,
            Config::default(),
            temp.path().join("config.json"),
            runtime,
            true,
            false,
        )
        .unwrap();
        ctx.set_visuals(egui::Visuals::dark());
        let mut dialog = SessionFilePassword::new(temp.path().join("test.rsh"), true, None);
        dialog.password = Zeroizing::new("synthetic master password密".into());
        dialog.confirmation = Zeroizing::new("different synthetic confirmation".into());
        app.session_file_password = Some(dialog);
        let draw = |app: &mut App, events| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(280.0, 400.0),
                )),
                events,
                focused: true,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |root| app.session_file_password_dialog(root.ctx()));
            output.textures_delta.clear();
            output
        };
        draw(&mut app, vec![]);
        let output = draw(&mut app, vec![]);
        let labels: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|shape| match &shape.shape {
                egui::Shape::Text(text) => Some(text.galley.job.text.as_str()),
                _ => None,
            })
            .collect();
        assert!(labels.contains(&"设置导出主密码"));
        assert!(labels.contains(&"至少 8 个字符，最多 1024 字节。"));
        assert!(labels.contains(&"已输入 26 位"));
        assert!(labels.contains(&"已输入 32 位"));
        assert!(labels.contains(&"两次输入的主密码不同"));
        assert!(labels.contains(&"导出") && labels.contains(&"取消"));
        assert!(labels.iter().all(|text| !text.contains("synthetic")));
        draw(&mut app, vec![key(egui::Key::Escape)]);
        assert!(app.session_file_password.is_none());
        assert!(!temp.path().join("test.rsh").exists());
        app.session_file_password = Some(SessionFilePassword::new(
            temp.path().join("test.rsh"),
            false,
            None,
        ));
        draw(&mut app, vec![]);
        let output = draw(&mut app, vec![egui::Event::Text("密a".into())]);
        assert!(output.shapes.iter().any(|shape| matches!(
            &shape.shape, egui::Shape::Text(text) if text.galley.job.text == "已输入 2 位"
        )));
    }

    #[test]
    fn ssh_auth_dialog_preserves_koko_mfa_answers_and_masks_code() {
        let (ctx, mut tab) = setup();
        ctx.set_visuals(egui::Visuals::dark());
        tab.profile.username = "tester".into();
        tab.profile.host = "127.0.0.1".into();
        let draw = |tab: &mut Tab, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(320.0, 420.0),
                    )),
                    events,
                    focused: true,
                    ..Default::default()
                },
                |root| tab.show_ssh_auth(root.ctx(), 13.0),
            );
            output.textures_delta.clear();
            output
        };
        let collect_labels = |output: &egui::FullOutput| -> Vec<String> {
            output
                .shapes
                .iter()
                .filter_map(|shape| {
                    if let egui::Shape::Text(text) = &shape.shape {
                        Some(text.galley.job.text.clone())
                    } else {
                        None
                    }
                })
                .collect()
        };

        // Round 1 defaults to OTP (even if listed second), accepts code inline, masks it,
        // sends option number on Round 1, and auto-submits the queued code on Round 2.
        let (reply1, mut answers1) = oneshot::channel();
        tab.receive_ssh_auth_challenge(
            "tester".into(),
            "Please Select MFA Option".into(),
            vec![("\n1. EMAIL\n2. OTP\n3. RADIUS\nOption> ".into(), true)],
            reply1,
        );
        draw(&mut tab, vec![]);
        let initial = draw(&mut tab, vec![]);
        let initial_labels = collect_labels(&initial);
        assert!(initial_labels.iter().any(|text| text == "SSH 交互式认证"));
        assert!(initial_labels.iter().any(|text| text == "取消连接"));
        assert!(initial_labels.iter().any(|text| text.contains("OTP")));
        assert!(
            initial_labels
                .iter()
                .any(|text| text.contains("默认使用身份验证器（OTP）"))
        );
        // Empty Enter does not submit while OTP code is blank.
        draw(&mut tab, vec![key(egui::Key::Enter)]);
        assert!(matches!(
            answers1.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        let typed = draw(&mut tab, vec![egui::Event::Paste(" 012345\r\n".into())]);
        assert!(
            collect_labels(&typed)
                .iter()
                .all(|text| !text.contains("012345"))
        );
        assert_eq!(answers1.try_recv().unwrap()[0].as_str(), "2");
        assert!(tab.ssh_auth_prompt.is_none());

        // Round 2 for OTP consumes the pending code automatically and only once.
        let (reply2, mut answers2) = oneshot::channel();
        tab.receive_ssh_auth_challenge(
            "tester".into(),
            "Please Enter MFA Code.".into(),
            vec![("[OTP Code]: ".into(), true)],
            reply2,
        );
        assert_eq!(answers2.try_recv().unwrap()[0].as_str(), "012345");
        assert!(tab.ssh_auth_prompt.is_none());

        // If the server re-prompts after an invalid code, pending code is already consumed.
        let (reply_retry, mut answers_retry) = oneshot::channel();
        tab.receive_ssh_auth_challenge(
            "tester".into(),
            "Please Enter MFA Code.".into(),
            vec![("[OTP Code]: ".into(), true)],
            reply_retry,
        );
        assert!(tab.ssh_auth_prompt.is_some());
        assert!(matches!(
            answers_retry.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        draw(&mut tab, vec![]);
        tab.ssh_auth_prompt.as_mut().unwrap().retry = true;
        let retry = draw(&mut tab, vec![egui::Event::Text("01234".into())]);
        assert!(
            collect_labels(&retry)
                .iter()
                .any(|text| text == "认证未通过，请重新验证。")
        );
        assert!(matches!(
            answers_retry.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        draw(&mut tab, vec![egui::Event::Text("5".into())]);
        assert_eq!(answers_retry.try_recv().unwrap()[0].as_str(), "012345");
        assert!(tab.ssh_auth_prompt.is_none());

        // Round 2 for EMAIL/custom types & generic SSH prompts preserve expected behavior.
        for (instructions, label, echo, pasted, expected, masked, expected_hint) in [
            (
                "Please Enter MFA Code.",
                "[EMAIL Code]: ",
                true,
                " 123456\r\n",
                "123456",
                true,
                Some("请前往绑定邮箱查收邮件"),
            ),
            (
                "Please Enter MFA Code.",
                "[RADIUS Code]: ",
                true,
                " 654321\r\n",
                "654321",
                true,
                Some("请输入对应的二次验证码"),
            ),
            (
                "SSH password verification",
                "Password:",
                false,
                " pass ",
                " pass ",
                true,
                None,
            ),
        ] {
            let (reply, mut answers) = oneshot::channel();
            tab.ssh_auth_prompt = Some(SshAuthPrompt::new(
                "tester".into(),
                instructions.into(),
                vec![(label.into(), echo)],
                reply,
            ));
            draw(&mut tab, vec![]);
            let first = draw(&mut tab, vec![]);
            if let Some(hint) = expected_hint {
                assert!(
                    collect_labels(&first)
                        .iter()
                        .any(|text| text.contains(hint)),
                    "missing hint: {hint}"
                );
            }
            if instructions.starts_with("Please ") {
                draw(&mut tab, vec![key(egui::Key::Enter)]);
                assert!(matches!(
                    answers.try_recv(),
                    Err(oneshot::error::TryRecvError::Empty)
                ));
            }
            let output = draw(&mut tab, vec![egui::Event::Paste(pasted.into())]);
            let labels = collect_labels(&output);
            if masked {
                assert!(labels.iter().all(|text| !text.contains(expected)));
            }
            assert!(labels.iter().any(|text| text == "SSH 交互式认证"));
            assert!(labels.iter().any(|text| text == "取消连接"));
            assert!(tab.ssh_auth_prompt.is_some());
            draw(&mut tab, vec![key(egui::Key::Enter)]);
            assert_eq!(answers.try_recv().unwrap()[0].as_str(), expected);
            assert!(tab.ssh_auth_prompt.is_none());
        }
    }

    #[test]
    fn ssh_auth_koko_option_parser_handles_valid_and_fallback_prompts() {
        assert_eq!(
            parse_koko_mfa_options("\n1. OTP\n2. EMAIL\n3. SMS\nOption> "),
            vec![
                SshAuthOption {
                    value: "1".into(),
                    label: "OTP".into(),
                },
                SshAuthOption {
                    value: "2".into(),
                    label: "EMAIL".into(),
                },
                SshAuthOption {
                    value: "3".into(),
                    label: "SMS".into(),
                },
            ]
        );
        // Unexpected extra lines fall back cleanly to raw input instead of hiding server text.
        assert!(parse_koko_mfa_options("Warning: custom notice\n1. OTP\nOption> ").is_empty());

        let (ctx, mut tab) = setup();
        ctx.set_visuals(egui::Visuals::light());
        let (reply, mut answers) = oneshot::channel();
        tab.ssh_auth_prompt = Some(SshAuthPrompt::new(
            "tester".into(),
            "Please Select MFA Option".into(),
            vec![("Custom notice\nOption> ".into(), true)],
            reply,
        ));
        let draw = |tab: &mut Tab, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(480.0, 400.0),
                    )),
                    events,
                    focused: true,
                    ..Default::default()
                },
                |root| tab.show_ssh_auth(root.ctx(), 13.0),
            );
            output.textures_delta.clear();
            output
        };
        draw(&mut tab, vec![]);
        draw(&mut tab, vec![key(egui::Key::Enter)]);
        assert!(matches!(
            answers.try_recv(),
            Err(oneshot::error::TryRecvError::Empty)
        ));
        draw(&mut tab, vec![egui::Event::Paste(" 1 \r\n".into())]);
        draw(&mut tab, vec![key(egui::Key::Enter)]);
        assert_eq!(answers.try_recv().unwrap()[0].as_str(), "1");
    }

    #[test]
    fn ssh_auth_dialog_email_other_methods_and_waiting_cancel() {
        let (ctx, mut tab) = setup();
        ctx.set_visuals(egui::Visuals::dark());
        tab.profile.username = "tester".into();
        tab.profile.host = "127.0.0.1".into();
        let draw = |tab: &mut Tab, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(520.0, 440.0),
                    )),
                    events,
                    focused: true,
                    ..Default::default()
                },
                |root| tab.show_ssh_auth(root.ctx(), 13.0),
            );
            output.textures_delta.clear();
            output
        };
        let collect_labels = |output: &egui::FullOutput| -> Vec<String> {
            output
                .shapes
                .iter()
                .filter_map(|shape| {
                    if let egui::Shape::Text(text) = &shape.shape {
                        Some(text.galley.job.text.clone())
                    } else {
                        None
                    }
                })
                .collect()
        };

        // Selecting EMAIL shows inbox instruction and sends option "2" without queuing a code.
        let (reply_email, mut answers_email) = oneshot::channel();
        let mut prompt = SshAuthPrompt::new(
            "tester".into(),
            "Please Select MFA Option".into(),
            vec![("\n1. OTP\n2. EMAIL\n3. CustomPush\nOption> ".into(), true)],
            reply_email,
        );
        assert_eq!(prompt.selected_option, 0);
        prompt.selected_option = 1;
        tab.ssh_auth_prompt = Some(prompt);
        draw(&mut tab, vec![]);
        let email_frame = draw(&mut tab, vec![]);
        let email_labels = collect_labels(&email_frame);
        assert!(
            email_labels
                .iter()
                .any(|t| t.contains("请前往邮箱查收邮件"))
        );
        assert!(email_labels.iter().any(|t| t == "发送邮件验证码"));
        draw(&mut tab, vec![key(egui::Key::Enter)]);
        assert_eq!(answers_email.try_recv().unwrap()[0].as_str(), "2");
        assert!(tab.ssh_auth_pending_code.is_none());

        // Selecting an unknown custom MFA method falls back cleanly with generic next step.
        let (reply_custom, mut answers_custom) = oneshot::channel();
        let mut custom_prompt = SshAuthPrompt::new(
            "tester".into(),
            "Please Select MFA Option".into(),
            vec![("\n1. OTP\n2. EMAIL\n3. CustomPush\nOption> ".into(), true)],
            reply_custom,
        );
        custom_prompt.selected_option = 2;
        tab.ssh_auth_prompt = Some(custom_prompt);
        draw(&mut tab, vec![]);
        let custom_frame = draw(&mut tab, vec![]);
        let custom_labels = collect_labels(&custom_frame);
        assert!(custom_labels.iter().any(|t| t == "CustomPush"));
        assert!(custom_labels.iter().any(|t| t == "下一步"));
        draw(&mut tab, vec![key(egui::Key::Enter)]);
        assert_eq!(answers_custom.try_recv().unwrap()[0].as_str(), "3");
        assert!(tab.ssh_auth_pending_code.is_none());

        // Waiting state renders status and clears cleanly on Escape.
        tab.status = "等待服务器确认 SSH 认证".into();
        tab.ssh_auth_waiting = true;
        draw(&mut tab, vec![]);
        let waiting = draw(&mut tab, vec![]);
        assert!(
            collect_labels(&waiting)
                .iter()
                .any(|t| t.contains("等待服务器确认 SSH 认证"))
        );
        draw(&mut tab, vec![key(egui::Key::Escape)]);
        assert!(!tab.ssh_auth_waiting);
    }

    #[test]
    fn left_click_clears_terminal_selection_but_right_click_keeps_it() {
        let (ctx, mut tab) = setup();
        {
            let mut terminal = tab.terminal.lock().unwrap();
            terminal.feed(b"selected text");
            terminal.start_selection(0, 0, rshell_terminal::Side::Left);
            terminal.extend_selection(0, 7, rshell_terminal::Side::Right);
            assert!(!terminal.selection_text().is_empty());
        }
        for button in [egui::PointerButton::Secondary, egui::PointerButton::Primary] {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 600.0),
                )),
                events: vec![egui::Event::PointerButton {
                    pos: egui::pos2(20.0, 20.0),
                    button,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                }],
                focused: true,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |root| {
                clear_selection_on_primary_click(root.ctx(), Some(&mut tab));
            });
            output.textures_delta.clear();
            assert_eq!(
                tab.terminal.lock().unwrap().selection_text().is_empty(),
                button == egui::PointerButton::Primary
            );
        }
    }

    fn zoom_events(ctrl: bool, delta: f32) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(egui::pos2(400.0, 300.0)),
            egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                delta: egui::vec2(0.0, delta),
                modifiers: if ctrl {
                    egui::Modifiers::CTRL
                } else {
                    egui::Modifiers::NONE
                },
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
            },
        ]
    }

    #[test]
    fn sidebar_zoom_requires_ctrl() {
        assert_eq!(sidebar_zoom_steps(&zoom_events(true, 2.0)), 2.0);
        assert_eq!(sidebar_zoom_steps(&zoom_events(false, 2.0)), 0.0);
    }

    #[test]
    fn ctrl_wheel_scales_only_current_ssh_terminal_and_resizes_pty() {
        let (ctx, mut tab) = setup();
        let original_size = tab.size;
        frame(&ctx, &mut tab, zoom_events(true, 2.0), true);
        assert_eq!(tab.font_size_override, Some(18.0));
        assert_eq!(ctx.zoom_factor(), 1.0);
        assert!(tab.size.0 < original_size.0 && tab.size.1 < original_size.1);
        assert!(
            tab.test_sent
                .iter()
                .any(|c| matches!(c, ssh::Command::Resize { .. }))
        );
        assert!(
            !tab.test_sent
                .iter()
                .any(|c| matches!(c, ssh::Command::Input(_)))
        );
        let other = App::make_tab(Profile::default());
        assert_eq!(other.font_size_override, None);
        frame(&ctx, &mut tab, zoom_events(true, 100.0), true);
        assert_eq!(tab.font_size_override, Some(32.0));
        frame(&ctx, &mut tab, zoom_events(true, -100.0), true);
        assert_eq!(tab.font_size_override, Some(10.0));
    }

    #[test]
    fn ssh_cursor_scales_and_stays_aligned_with_terminal_grid() {
        fn cursor_rect(output: &egui::FullOutput) -> egui::Rect {
            fn find(shape: &egui::Shape) -> Option<egui::Rect> {
                match shape {
                    egui::Shape::Rect(rect) if rect.fill == egui::Color32::from_rgb(0, 255, 0) => {
                        Some(rect.rect)
                    }
                    egui::Shape::Vec(shapes) => shapes.iter().find_map(find),
                    _ => None,
                }
            }
            output
                .shapes
                .iter()
                .find_map(|clipped| find(&clipped.shape))
                .unwrap()
        }

        let (ctx, mut tab) = setup();
        tab.terminal.lock().unwrap().feed(b"abc");
        let config = Config::default();
        let normal = cursor_rect(&frame_config(&ctx, &mut tab, vec![], true, &config));
        let enlarged = cursor_rect(&frame_config(
            &ctx,
            &mut tab,
            zoom_events(true, 8.0),
            true,
            &config,
        ));
        assert!(enlarged.width() > normal.width() && enlarged.height() > normal.height());
        let reduced = cursor_rect(&frame_config(
            &ctx,
            &mut tab,
            zoom_events(true, -14.0),
            true,
            &config,
        ));
        assert!(reduced.width() < normal.width() && reduced.height() < normal.height());
        for rect in [normal, enlarged, reduced] {
            // CentralPanel margin (8) + terminal padding (8); cursor follows column 3.
            assert!((rect.left() - (16.0 + 3.0 * rect.width())).abs() < 0.01);
            assert!((rect.top() - 16.0).abs() < 0.01);
        }
    }

    #[test]
    fn ctrl_wheel_scales_local_powershell_and_resizes_conpty() {
        let (ctx, mut tab) = setup();
        tab.local = true;
        let original_size = tab.size;
        frame(&ctx, &mut tab, zoom_events(true, 2.0), true);
        assert_eq!(tab.font_size_override, Some(18.0));
        assert!(tab.size.0 < original_size.0 && tab.size.1 < original_size.1);
        assert!(
            tab.test_sent
                .iter()
                .any(|command| matches!(command, ssh::Command::Resize { .. }))
        );
        assert!(
            !tab.test_sent
                .iter()
                .any(|command| matches!(command, ssh::Command::Input(_)))
        );
        assert_eq!(ctx.zoom_factor(), 1.0);
    }

    #[test]
    fn wheel_zoom_ignores_normal_scroll_dialogs_and_serial_tabs() {
        let (ctx, mut tab) = setup();
        frame(&ctx, &mut tab, zoom_events(false, 1.0), true);
        frame(&ctx, &mut tab, zoom_events(true, 1.0), false);
        assert_eq!(tab.font_size_override, None);
        tab.profile.protocol = Protocol::Serial;
        frame(&ctx, &mut tab, zoom_events(true, 1.0), true);
        assert_eq!(tab.font_size_override, None);
    }

    #[test]
    fn hidden_bars_restore_from_status_and_history_applies_to_existing_and_new_tabs() {
        use eframe::App as _;
        let root =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/settings-gui-tests");
        std::fs::create_dir_all(&root).unwrap();
        let temp = tempfile::tempdir_in(root).unwrap();
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let config = Config {
            scrollback_lines: 3,
            chrome: rshell_core::config::ChromeVisibility {
                menu: false,
                toolbar: false,
                address: false,
                shortcuts: false,
                window_controls: false,
            },
            ..Default::default()
        };
        let mut app = App::new(
            &cc,
            config,
            temp.path().join("config.json"),
            runtime,
            true,
            false,
        )
        .unwrap();
        let render = |app: &mut App, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1000.0, 700.0),
                    )),
                    events,
                    focused: true,
                    ..Default::default()
                },
                |ui| app.ui(ui, &mut eframe::Frame::_new_kittest()),
            );
            output.textures_delta.clear();
            output
        };
        let output = render(&mut app, vec![]);
        assert!(!output.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text == "文件(F)")));
        let pos = egui::pos2(50.0, 690.0);
        for pressed in [true, false] {
            render(
                &mut app,
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        pressed,
                        button: egui::PointerButton::Secondary,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
        let output = render(&mut app, vec![]);
        let restore = output
            .shapes
            .iter()
            .find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text == "显示全部栏" => {
                    Some(text.pos + text.galley.size() * 0.5)
                }
                _ => None,
            })
            .expect("status bar must provide a recovery menu when all top bars are hidden");
        for pressed in [true, false] {
            render(
                &mut app,
                vec![
                    egui::Event::PointerMoved(restore),
                    egui::Event::PointerButton {
                        pos: restore,
                        pressed,
                        button: egui::PointerButton::Primary,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
        for _ in 0..200 {
            app.poll_store(&ctx);
            if app.pending.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            app.config.chrome,
            rshell_core::config::ChromeVisibility::default()
        );
        let output = render(&mut app, vec![]);
        assert!(output.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text == "文件(F)")));
        for _ in 0..50 {
            app.tabs[0].terminal.lock().unwrap().feed(b"line\r\n");
        }
        assert_eq!(
            app.tabs[0].terminal.lock().unwrap().snapshot().history_size,
            3
        );
        assert!(app.submit(Action::ScrollbackLines(12), Pending::Update));
        for _ in 0..200 {
            app.poll_store(&ctx);
            if app.pending.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(app.config.scrollback_lines, 12);
        let new = app.configured_tab(Profile::default());
        for terminal in [&app.tabs[0].terminal, &new.terminal] {
            for _ in 0..50 {
                terminal.lock().unwrap().feed(b"line\r\n");
            }
            assert_eq!(terminal.lock().unwrap().snapshot().history_size, 12);
        }
        assert_eq!(Config::load(&app.path).unwrap().scrollback_lines, 12);
    }

    #[test]
    fn navigation_text_fits_narrow_dark_sidebar() {
        use eframe::App as _;
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        std::fs::create_dir_all(&root).unwrap();
        let temp = tempfile::tempdir_in(root).unwrap();
        let ctx = egui::Context::default();
        let config = Config {
            light_theme: false,
            ui_font: rshell_core::config::UiFont::System,
            ..Default::default()
        };
        crate::install_fonts(&ctx, config.ui_font);
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let mut app = App::new(
            &cc,
            config,
            temp.path().join("config.json"),
            runtime,
            true,
            false,
        )
        .unwrap();
        let render = || egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 540.0),
            )),
            ..Default::default()
        };
        let mut frame = eframe::Frame::_new_kittest();
        let mut draw = || {
            let mut out = ctx.run_ui(render(), |ui| app.ui(ui, &mut frame));
            out.textures_delta.clear();
            out
        };
        draw();
        let out = draw();
        assert_eq!(ctx.theme(), egui::Theme::Dark);
        for label in ["会话", "快捷管理", "文件(F)", "所有会话 ("] {
            let (shape, text) = out
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(t)
                        if t.galley.job.text == label
                            || (label == "所有会话 (" && t.galley.job.text.starts_with(label)) =>
                    {
                        Some((shape, t))
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing {label}"));
            assert_eq!(
                text.galley.job.sections[0].format.font_id.size, 12.0,
                "{label}"
            );
            assert!(!text.galley.elided, "{label}");
            let rect = egui::Rect::from_min_size(text.pos, text.galley.size());
            assert!(
                shape.clip_rect.expand(1.0).contains_rect(rect),
                "{label}: {rect:?} {:?}",
                shape.clip_rect
            );
        }
    }

    #[test]
    fn chrome_top_bars_collapse_and_snap_to_top_edge() {
        use eframe::App as _;
        let temp = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let mut app = App::new(
            &cc,
            Config::default(),
            temp.path().join("config.json"),
            runtime,
            true,
            false,
        )
        .unwrap();
        let render = |app: &mut App, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1000.0, 700.0),
                    )),
                    events,
                    focused: true,
                    ..Default::default()
                },
                |ui| app.ui(ui, &mut eframe::Frame::_new_kittest()),
            );
            output.textures_delta.clear();
            output
        };
        let find_text_y = |output: &egui::FullOutput, needle: &str| {
            output.shapes.iter().find_map(|shape| match &shape.shape {
                egui::Shape::Text(text) if text.galley.job.text == needle => Some(text.pos.y),
                _ => None,
            })
        };

        // 1. 默认状态：Row 1 + 快捷栏均显示
        let full_out = render(&mut app, vec![]);
        let full_shortcut_y = find_text_y(&full_out, "快捷管理")
            .expect("shortcut bar should be visible in default chrome");
        assert!(
            full_shortcut_y > 30.0,
            "shortcut bar should sit below row 1 when row 1 is visible (y={full_shortcut_y})"
        );

        // 2. 隐藏菜单栏、工具栏与窗口控制：快捷栏自动上移贴边，且空白处可拖动窗口
        app.config.chrome = rshell_core::config::ChromeVisibility {
            menu: false,
            toolbar: false,
            address: false,
            shortcuts: true,
            window_controls: false,
        };
        let shortcuts_out = render(&mut app, vec![]);
        let snapped_shortcut_y = find_text_y(&shortcuts_out, "快捷管理")
            .expect("shortcut bar should remain visible when only shortcuts is enabled");
        assert!(
            snapped_shortcut_y < 20.0 && full_shortcut_y - snapped_shortcut_y > 20.0,
            "shortcut bar should snap to top edge (before={full_shortcut_y}, after={snapped_shortcut_y})"
        );
        // 在快捷栏右侧空白处拖拽应触发 StartDrag
        let drag_start = egui::pos2(950.0, 14.0);
        let drag_end = egui::pos2(965.0, 14.0);
        render(
            &mut app,
            vec![
                egui::Event::PointerMoved(drag_start),
                egui::Event::PointerButton {
                    pos: drag_start,
                    pressed: true,
                    button: egui::PointerButton::Primary,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        let drag_out = render(&mut app, vec![egui::Event::PointerMoved(drag_end)]);
        assert!(
            drag_out
                .viewport_output
                .values()
                .flat_map(|v| v.commands.iter())
                .any(|c| matches!(c, egui::ViewportCommand::StartDrag)),
            "dragging blank space in top-snapped shortcut bar should start window drag"
        );
        render(
            &mut app,
            vec![egui::Event::PointerButton {
                pos: drag_end,
                pressed: false,
                button: egui::PointerButton::Primary,
                modifiers: egui::Modifiers::NONE,
            }],
        );

        // 3. 快捷栏也隐藏：整个 header 消失，Shell/Dock 标签栏贴到最顶边，且空白处可拖动窗口
        app.config.chrome.shortcuts = false;
        let tab_title = app.tabs[0].title.clone();
        let all_hidden_out = render(&mut app, vec![]);
        assert!(
            find_text_y(&all_hidden_out, "快捷管理").is_none(),
            "header should not render when all top chrome bars are hidden"
        );
        let tab_y = find_text_y(&all_hidden_out, &tab_title)
            .expect("terminal tab title should be visible when chrome is hidden");
        assert!(
            tab_y < 24.0,
            "terminal tab bar should snap to top edge when all top bars are hidden (y={tab_y})"
        );
        // 在最顶排标签栏右侧空白处拖拽应触发 StartDrag
        let dock_drag_start = egui::pos2(700.0, 14.0);
        let dock_drag_end = egui::pos2(715.0, 14.0);
        render(
            &mut app,
            vec![
                egui::Event::PointerMoved(dock_drag_start),
                egui::Event::PointerButton {
                    pos: dock_drag_start,
                    pressed: true,
                    button: egui::PointerButton::Primary,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
        );
        let dock_drag_out = render(&mut app, vec![egui::Event::PointerMoved(dock_drag_end)]);
        assert!(
            dock_drag_out
                .viewport_output
                .values()
                .flat_map(|v| v.commands.iter())
                .any(|c| matches!(c, egui::ViewportCommand::StartDrag)),
            "dragging blank space in top-snapped dock tab bar should start window drag"
        );
    }

    #[test]
    fn menu_restore_shortcut_is_consumed_before_terminal_input() {
        let ctx = egui::Context::default();
        let modifiers = egui::Modifiers::CTRL | egui::Modifiers::SHIFT;
        let mut consumed = false;
        let mut output = ctx.run_ui(
            egui::RawInput {
                events: vec![egui::Event::Key {
                    key: egui::Key::M,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers,
                }],
                ..Default::default()
            },
            |_| {
                consumed = consume_menu_visibility_shortcut(&ctx);
                assert!(!ctx.input(|input| input.key_pressed(egui::Key::M)));
            },
        );
        output.textures_delta.clear();
        assert!(consumed);
    }

    #[test]
    fn starting_terminal_does_not_wait_on_resize_lock_or_queue_input() {
        let (ctx, mut tab) = setup();
        tab.local = true;
        tab.connected = false;
        tab.size = (0, 0);
        let terminal = tab.terminal.clone();
        let guard = terminal.lock().unwrap();
        frame(
            &ctx,
            &mut tab,
            vec![egui::Event::Text("Get-Process".into())],
            true,
        );
        assert_eq!(tab.size, (0, 0));
        assert!(tab.test_sent.is_empty());
        drop(guard);
        frame(&ctx, &mut tab, vec![], true);
        assert_ne!(tab.size, (0, 0));
    }

    #[test]
    fn disconnected_enter_requests_shell_and_bash_input_keeps_full_syntax() {
        let (_, mut tab) = setup();
        tab.connected = false;
        tab.finished = true;
        tab.terminal.lock().unwrap().feed(b"old-output");
        tab.input(b"ignored".to_vec());
        tab.input(b"\rwhoami\r".to_vec());
        assert!(!tab.enter_requested);
        tab.input(b"\r".to_vec());
        assert!(tab.enter_requested);
        assert!(
            tab.terminal
                .lock()
                .unwrap()
                .find("old-output", None, false)
                .is_some()
        );
        tab.local = true;
        tab.local_shell = rshell_core::local::Shell::Bash;
        tab.connected = true;
        tab.finished = false;
        tab.test_sent.clear();
        let command = b"for i in 1 2; do echo \"$i\"; done | sort > result.txt\r";
        tab.input(command.to_vec());
        assert_eq!(written(&tab), command);
        assert!(tab.execution_identity().contains("Git Bash"));
        assert!(!tab.execution_identity().contains("PowerShell"));
    }

    #[test]
    fn ssh_terminal_diagnostics_show_handshake_failure_and_allow_cancel_on_retry() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        let temp = tempfile::tempdir_in(root).unwrap();
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let mut app = App::new(
            &cc,
            Config::default(),
            temp.path().join("config.json"),
            runtime,
            true,
            false,
        )
        .unwrap();
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let profile = Profile {
            name: "diagnostic".into(),
            host: "localhost".into(),
            port,
            ..Default::default()
        };
        app.start_connection(&ctx, profile, String::new(), None);
        listener.set_nonblocking(true).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !app.tabs[app.active].finished {
            drop(listener.accept());
            app.poll();
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        let mut terminal = app.tabs[app.active].terminal.lock().unwrap();
        for needle in [
            format!("SSH 目标 localhost:{port}"),
            "域名解析 localhost".into(),
            format!("TCP 已连接 127.0.0.1:{port}"),
            "连接失败：SSH 握手".into(),
        ] {
            assert!(
                terminal.find(&needle, None, false).is_some(),
                "missing {needle}"
            );
        }
        connection_diagnostic(&mut terminal, "\x1b[2Jpassword=hidden-value");
        assert!(terminal.find("SSH 目标", None, false).is_some());
        assert!(terminal.find("hidden-value", None, false).is_none());
        drop(terminal);
        let tab = &mut app.tabs[app.active];
        let id = tab.id;
        assert!(tab.status.contains("按回车重新连接"));
        tab.input(b"\r".to_vec());
        app.poll_shell_actions(&ctx);
        let editor = app.editor.as_ref().unwrap();
        assert_eq!(editor.reconnect_tab, Some(id));
        assert_eq!(editor.profile.port, port);
        assert!(editor.connect_after_load);
        assert!(!app.tabs[app.active].local);
        assert!(!app.tabs[app.active].can_disconnect());

        // Keep the TCP peer open without sending an SSH banner.
        let profile = app.editor.take().unwrap().profile.clone();
        app.config.session_options.confirm_disconnect = true;
        app.start_connection(&ctx, profile, String::new(), Some(id));
        let deadline = Instant::now() + Duration::from_secs(5);
        let (_peer, _) = loop {
            if let Ok(peer) = listener.accept() {
                break peer;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        };
        app.poll();
        let tab = &app.tabs[app.active];
        assert!(tab.can_disconnect() && !tab.connected);
        assert_eq!(tab.disconnect_label(), "取消连接");
        app.chrome_action(3, &ctx);
        assert!(app.pending_disconnect.is_none());
        while !app.tabs[app.active].finished {
            app.poll();
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        let tab = &app.tabs[app.active];
        assert!(!tab.can_disconnect());
        assert!(tab.retry_on_enter && tab.status.contains("连接已取消"));
    }

    #[test]
    fn remote_exit_keeps_shell_target_for_toolbar_reconnect() {
        use eframe::App as _;
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        let temp = tempfile::tempdir_in(root).unwrap();
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let mut app = App::new(
            &cc,
            Config::default(),
            temp.path().join("config.json"),
            runtime,
            true,
            false,
        )
        .unwrap();
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let profile = Profile {
            name: "loopback-shell".into(),
            protocol: Protocol::Telnet,
            host: "127.0.0.1".into(),
            port: listener.local_addr().unwrap().port(),
            ..Profile::default()
        };
        app.start_connection(&ctx, profile.clone(), String::new(), None);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !app.tabs[app.active].connected {
            app.poll();
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!app.config.session_options.clear_scrollback_on_close);
        let terminal = app.tabs[app.active].terminal.clone();
        {
            let mut terminal = terminal.lock().unwrap();
            terminal.feed(b"retained-history\r\n");
            terminal.feed("output\r\n".repeat(80).as_bytes());
            terminal.feed(b"retained-screen");
        }
        let history_size = terminal.lock().unwrap().snapshot().history_size;
        assert!(history_size > 0);
        drop(listener.accept().unwrap());
        while !app.tabs[app.active].finished {
            app.poll();
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        let tab = &app.tabs[app.active];
        assert!(!tab.local && !tab.connected);
        assert_eq!(tab.title, profile.name);
        {
            let mut terminal = terminal.lock().unwrap();
            assert_eq!(terminal.snapshot().history_size, history_size);
            assert!(terminal.find("retained-history", None, false).is_some());
            assert!(terminal.find("retained-screen", None, false).is_some());
            terminal.bottom();
        }
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            app.ui(ui, &mut eframe::Frame::_new_kittest())
        });
        assert!(output.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text.contains("已断开"))));
        output.textures_delta.clear();
        for visuals in [egui::Visuals::dark(), egui::Visuals::light()] {
            ctx.set_visuals(visuals);
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 600.0),
                    )),
                    ..Default::default()
                },
                |ui| app.ui(ui, &mut eframe::Frame::_new_kittest()),
            );
            assert!(output.shapes.iter().any(|shape| matches!(&shape.shape,
                egui::Shape::Text(text) if text.galley.job.text.contains("已断开"))));
            assert!(
                terminal
                    .lock()
                    .unwrap()
                    .find("retained-screen", None, false)
                    .is_some()
            );
            output.textures_delta.clear();
        }
        let original = app.tabs[app.active].id;
        app.startup_local_tab = Some(original);
        let count = app.tabs.len();
        app.tabs[app.active].input(b"\r".to_vec());
        app.poll_shell_actions(&ctx);
        assert!(app.tabs[app.active].local);
        assert_eq!(
            app.tabs[app.active].local_shell,
            rshell_core::local::Shell::Builtin
        );
        assert!(app.tabs[app.active].remote_target.is_some());
        let terminal = app.tabs[app.active].terminal.clone();
        assert!(
            terminal
                .lock()
                .unwrap()
                .find("retained-screen", None, false)
                .is_some()
        );
        app.chrome_action(2, &ctx);
        let target = &app.editor.as_ref().unwrap().profile;
        assert_eq!(target.id, profile.id);
        assert_eq!((&target.host, target.port), (&profile.host, profile.port));
        let editor = app.editor.take().unwrap();
        assert_eq!(editor.reconnect_tab, Some(original));
        app.start_connection(
            &ctx,
            editor.profile.clone(),
            String::new(),
            editor.reconnect_tab,
        );
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !app.tabs[app.active].connected {
            app.poll();
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(app.tabs.len(), count);
        assert_eq!(app.tabs[app.active].id, original);
        assert!(app.startup_local_tab.is_none());
        let reconnected = app.tabs[app.active].terminal.clone();
        assert!(!Arc::ptr_eq(&terminal, &reconnected));
        terminal.lock().unwrap().feed(b"stale-worker-output");
        for text in ["retained-history", "retained-screen"] {
            assert!(
                reconnected
                    .lock()
                    .unwrap()
                    .find(text, None, false)
                    .is_some()
            );
        }
        assert!(
            reconnected
                .lock()
                .unwrap()
                .find("stale-worker-output", None, false)
                .is_none()
        );
        // Explicit opt-in still clears the terminal when the connection closes.
        app.config.session_options.clear_scrollback_on_close = true;
        app.tabs[app.active]
            .terminal
            .lock()
            .unwrap()
            .feed(b"clear-on-request");
        app.tabs[app.active]
            .connection
            .as_ref()
            .unwrap()
            .disconnect();
        while !app.tabs[app.active].finished {
            app.poll();
            assert!(std::time::Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            app.tabs[app.active]
                .terminal
                .lock()
                .unwrap()
                .find("clear-on-request", None, false)
                .is_none()
        );
        let index = app.active;
        close_tabs(&mut app.tabs, &mut app.active, index, CloseTabs::Current);
        assert!(
            app.start_connection(&ctx, profile, String::new(), Some(original))
                .is_none()
        );
        assert_eq!(app.tabs.len(), count - 1);
    }

    #[test]
    fn shortcut_manager_edits_saved_profiles_and_tools_menu_shows_connection_settings() {
        use eframe::App as _;
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/shortcut-tests");
        std::fs::create_dir_all(&root).unwrap();
        let temp = tempfile::tempdir_in(root).unwrap();
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let profile = Profile {
            name: "shortcut-test".into(),
            host: "127.0.0.1".into(),
            ..Default::default()
        };
        let other = Profile {
            name: "another-shortcut".into(),
            host: "127.0.0.2".into(),
            ..Default::default()
        };
        let config = Config {
            profiles: vec![profile.clone(), other.clone()],
            light_theme: false,
            ..Default::default()
        };
        let mut app = App::new(
            &cc,
            config,
            temp.path().join("config.json"),
            runtime,
            true,
            false,
        )
        .unwrap();
        app.tabs.clear();
        app.tabs.push(app.configured_tab(profile.clone()));
        app.active = 0;
        let render = |app: &mut App, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 520.0),
                    )),
                    events,
                    focused: true,
                    ..Default::default()
                },
                |ui| app.ui(ui, &mut eframe::Frame::_new_kittest()),
            );
            output.textures_delta.clear();
            output
        };
        let position = |app: &mut App, text| {
            for _ in 0..3 {
                render(app, vec![]);
            }
            render(app, vec![])
                .shapes
                .iter()
                .find_map(|s| crate::composer_icons::find_text(&s.shape, text))
                .unwrap_or_else(|| panic!("missing widget {text}"))
                .visual_bounding_rect()
                .center()
        };
        let click = |app: &mut App, text, button| {
            let pos = position(app, text);
            for pressed in [true, false] {
                render(
                    app,
                    vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            pressed,
                            button,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                );
            }
        };
        let wait_for_store = |app: &mut App| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !app.pending.is_empty() {
                app.poll_store(&ctx);
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(app.message.is_empty(), "{}", app.message);
        };
        let left = egui::PointerButton::Primary;
        let right = egui::PointerButton::Secondary;
        click(&mut app, "shortcut-test", right);
        click(&mut app, "添加到快捷栏", left);
        wait_for_store(&mut app);
        assert_eq!(app.config.shortcut_profiles, vec![profile.id]);

        click(&mut app, "shortcut-test", right);
        click(&mut app, "编辑会话", left);
        let editor = app.editor.as_ref().unwrap();
        assert_eq!(editor.profile.id, profile.id);
        assert_eq!(editor.profile.endpoint(), "root@127.0.0.1:22");
        assert!(!editor.connect_after_load);
        assert!(editor.reconnect_tab.is_none());
        assert_eq!(app.tabs.len(), 1);
        click(&mut app, "取消", left);
        assert!(app.editor.is_none());

        click(&mut app, "shortcut-test", right);
        click(&mut app, "管理快捷栏", left);
        assert_eq!(app.shortcut_selection, Some(profile.id));
        app.dock.remove_item(crate::dock_layout::DockItem::Sessions);
        app.show_sessions = false;
        click(&mut app, "＋ 添加会话", left);
        click(&mut app, "another-shortcut", left);
        wait_for_store(&mut app);
        assert_eq!(app.config.shortcut_profiles, vec![profile.id, other.id]);

        click(&mut app, "↓ 下移", left);
        wait_for_store(&mut app);
        let path = temp.path().join("config.json");
        assert_eq!(
            Config::load(&path).unwrap().shortcut_profiles,
            vec![other.id, profile.id]
        );
        click(&mut app, "↑ 上移", left);
        wait_for_store(&mut app);
        assert_eq!(app.config.shortcut_profiles, vec![profile.id, other.id]);
        click(&mut app, "移除", left);
        wait_for_store(&mut app);
        let persisted = Config::load(&path).unwrap();
        assert_eq!(persisted.shortcut_profiles, vec![other.id]);
        assert_eq!(persisted.profiles.len(), 2);
        click(&mut app, "完成", left);
        assert!(!app.shortcut_manager);
        assert_eq!(app.config.shortcut_profiles, vec![other.id]);

        click(&mut app, "another-shortcut", right);
        click(&mut app, "管理快捷栏", left);
        click(&mut app, "编辑会话", left);
        assert!(!app.shortcut_manager);
        let editor = app.editor.as_mut().unwrap();
        assert_eq!(editor.profile.id, other.id);
        assert!(!editor.connect_after_load);
        assert!(editor.reconnect_tab.is_none());
        editor.profile.name = "edited-shortcut".into();
        click(&mut app, "保存会话", left);
        wait_for_store(&mut app);
        let persisted = Config::load(&path).unwrap();
        assert_eq!(persisted.shortcut_profiles, vec![other.id]);
        assert_eq!(persisted.profiles.len(), 2);
        assert!(
            persisted
                .profiles
                .iter()
                .any(|p| p.id == other.id && p.name == "edited-shortcut")
        );
        assert_eq!(
            app.pinned_sessions().next().unwrap().name,
            "edited-shortcut"
        );
        assert_eq!(app.tabs.len(), 1);

        click(&mut app, "工具(T)", left);
        position(&mut app, "JumpServer 堡垒机配置…");
        #[cfg(windows)]
        position(&mut app, "MCP 设置…");
    }

    #[test]
    fn local_tab_and_menu_remain_available_before_worker_starts() {
        use eframe::App as _;
        let root =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/local-startup-tests");
        std::fs::create_dir_all(&root).unwrap();
        let temp = tempfile::tempdir_in(root).unwrap();
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .max_blocking_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let mut app = App::new(
            &cc,
            Config::default(),
            temp.path().join("config.json"),
            runtime,
            true,
            false,
        )
        .unwrap();
        let (release, blocked) = std::sync::mpsc::channel::<()>();
        let (entered, started) = std::sync::mpsc::channel();
        app.runtime.spawn_blocking(move || {
            let _ = entered.send(());
            let _ = blocked.recv();
        });
        started.recv_timeout(Duration::from_secs(5)).unwrap();
        let initial_count = app.tabs.len();
        app.tab_action(app.active, TabAction::New, &ctx);
        assert_eq!(app.tabs.len(), initial_count + 1);
        assert!(app.tabs[app.active].local);
        assert_eq!(
            app.tabs[app.active].local_shell,
            rshell_core::local::Shell::Builtin
        );
        assert!(app.tabs[app.active].connection.is_some());
        let old_count = app.tabs.len();
        app.config.session_options.use_powershell = true;
        app.start_shell(&ctx, None);
        assert_eq!(app.tabs.len(), old_count + 1);
        assert_eq!(app.active, old_count);
        assert!(!app.tabs[old_count].connected);
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1000.0, 700.0),
                )),
                ..Default::default()
            },
            |ui| app.ui(ui, &mut eframe::Frame::_new_kittest()),
        );
        assert!(output.shapes.iter().any(|shape| matches!(&shape.shape, egui::Shape::Text(text) if text.galley.job.text.contains(rshell_core::local::shell_label()))));
        output.textures_delta.clear();
        let sessions = app.show_sessions;
        app.chrome_action(7, &ctx);
        assert_ne!(app.show_sessions, sessions);
        app.switch_tab(-1, &ctx);
        assert_ne!(app.active, old_count);
        app.tabs[old_count]
            .connection
            .as_ref()
            .unwrap()
            .disconnect();
        drop(release);
    }

    #[test]
    fn terminal_frame_reuses_snapshot_while_parser_holds_lock() {
        let (ctx, mut tab) = setup();
        let terminal = tab.terminal.clone();
        let guard = terminal.lock().unwrap();
        assert!(tab.render_snapshot.is_some());
        frame(&ctx, &mut tab, vec![], false);
        drop(guard);
    }

    #[test]
    fn tunnel_only_tabs_never_accept_terminal_or_ai_commands() {
        let (ctx, mut tab) = setup();
        tab.profile.tunnel_only = true;
        tab.profile
            .tunnels
            .push(rshell_core::tunnel::Rule::default());
        tab.test_sent.clear();
        assert!(!tab.command_ready());
        tab.input(b"dangerous-command\r".to_vec());
        frame(
            &ctx,
            &mut tab,
            vec![egui::Event::Text("whoami".into())],
            true,
        );
        assert!(tab.test_sent.is_empty());
        tab.profile.tunnel_only = false;
        assert!(tab.command_ready());
    }

    #[test]
    #[ignore = "manual rendering benchmark"]
    fn terminal_render_benchmark() {
        let (ctx, mut tab) = setup();
        tab.terminal.lock().unwrap().resize(tab.size.0, tab.size.1);
        let line = "abcdefghijklmnopqrstuvwxyz 0123456789 ABCDEFGHIJKLMNOPQRSTUVWXYZ\r\n";
        tab.terminal
            .lock()
            .unwrap()
            .feed(line.repeat(100).as_bytes());
        for _ in 0..10 {
            frame(&ctx, &mut tab, vec![], false);
        }
        let start = std::time::Instant::now();
        let mut shapes = 0;
        for _ in 0..200 {
            shapes = frame_config(&ctx, &mut tab, vec![], false, &Config::default())
                .shapes
                .len();
        }
        eprintln!(
            "terminal_render: {:.3} ms/frame, {shapes} shapes",
            start.elapsed().as_secs_f64() * 1000.0 / 200.0
        );
    }

    fn setup() -> (egui::Context, Tab) {
        let ctx = egui::Context::default();
        let mut tab = App::make_tab(Profile::default());
        tab.connected = true;
        frame(&ctx, &mut tab, vec![], true);
        tab.test_sent.clear();
        (ctx, tab)
    }

    fn key(key: egui::Key) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }
    fn written(tab: &Tab) -> Vec<u8> {
        tab.test_sent
            .iter()
            .filter_map(|cmd| {
                if let ssh::Command::Input(bytes) = cmd {
                    Some(bytes.as_slice())
                } else {
                    None
                }
            })
            .flatten()
            .copied()
            .collect()
    }

    #[test]
    fn gui_arrows_tab_escape_and_text_are_sent_once() {
        let (ctx, mut tab) = setup();
        frame(
            &ctx,
            &mut tab,
            vec![
                key(egui::Key::A),
                egui::Event::Text("a".into()),
                key(egui::Key::ArrowUp),
                key(egui::Key::Tab),
                key(egui::Key::Escape),
            ],
            true,
        );
        assert_eq!(written(&tab), b"a\x1b[A\t\x1b");
    }

    #[test]
    fn ime_preedit_is_local_and_commit_is_sent_once() {
        let (ctx, mut tab) = setup();
        frame(
            &ctx,
            &mut tab,
            vec![egui::Event::Ime(egui::ImeEvent::Preedit {
                text: "nihao".into(),
                active_range_chars: None,
            })],
            true,
        );
        assert!(written(&tab).is_empty());
        frame(
            &ctx,
            &mut tab,
            vec![egui::Event::Ime(egui::ImeEvent::Commit("你好".into()))],
            true,
        );
        assert_eq!(written(&tab), "你好".as_bytes());
    }

    #[test]
    fn modal_blocks_terminal_input_and_multiline_paste_needs_confirmation() {
        let (ctx, mut tab) = setup();
        frame(
            &ctx,
            &mut tab,
            vec![egui::Event::Text("secret-in-dialog".into())],
            false,
        );
        assert!(written(&tab).is_empty());
        frame(
            &ctx,
            &mut tab,
            vec![egui::Event::Paste("echo a\necho b".into())],
            true,
        );
        assert!(written(&tab).is_empty());
        assert!(tab.pending_paste.is_some());
    }

    #[test]
    fn ctrl_v_reaches_terminal_and_explicit_paste_stays_available() {
        let (ctx, mut tab) = setup();
        for alternate in [false, true] {
            if alternate {
                tab.terminal.lock().unwrap().feed(b"\x1b[?1049h");
            }
            tab.test_sent.clear();
            let mut input = egui::RawInput {
                events: vec![egui::Event::Key {
                    key: egui::Key::V,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::CTRL,
                }],
                ..Default::default()
            };
            text_edit_clipboard_shortcuts(&ctx, &mut input);
            frame(&ctx, &mut tab, input.events, true);
            assert_eq!(written(&tab), [22]);
            assert!(tab.pending_paste.is_none());
        }
        for (key, modifiers) in [
            (egui::Key::V, egui::Modifiers::CTRL | egui::Modifiers::SHIFT),
            (egui::Key::Insert, egui::Modifiers::SHIFT),
        ] {
            tab.test_sent.clear();
            let output = frame_config(
                &ctx,
                &mut tab,
                vec![egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers,
                }],
                true,
                &Config::default(),
            );
            assert!(written(&tab).is_empty());
            assert!(output.viewport_output.values().any(|viewport| {
                viewport
                    .commands
                    .iter()
                    .any(|cmd| matches!(cmd, egui::ViewportCommand::RequestPaste))
            }));
        }
    }

    #[test]
    fn text_fields_keep_native_clipboard_shortcuts() {
        let ctx = egui::Context::default();
        let mut text = String::from("editable");
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.add(egui::TextEdit::singleline(&mut text))
                .request_focus();
        });
        output.textures_delta.clear();
        let mut input = egui::RawInput {
            events: [egui::Key::C, egui::Key::X, egui::Key::V]
                .into_iter()
                .map(|key| egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::CTRL,
                })
                .collect(),
            ..Default::default()
        };
        text_edit_clipboard_shortcuts(&ctx, &mut input);
        assert!(matches!(
            input.events.as_slice(),
            [egui::Event::Copy, egui::Event::Cut]
        ));
        let mut output = ctx.run_ui(egui::RawInput::default(), |_| {});
        assert!(output.viewport_output.values().any(|viewport| {
            viewport
                .commands
                .iter()
                .any(|cmd| matches!(cmd, egui::ViewportCommand::RequestPaste))
        }));
        output.textures_delta.clear();
    }

    #[test]
    fn immediate_viewport_text_fields_support_clipboard_paste_directly() {
        let ctx = egui::Context::default();
        let mut text = String::new();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.add(egui::TextEdit::singleline(&mut text))
                .request_focus();
        });
        output.textures_delta.clear();

        let paste_input = egui::RawInput {
            events: vec![egui::Event::Key {
                key: egui::Key::V,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::CTRL,
            }],
            ..Default::default()
        };
        let mut output = ctx.run_ui(paste_input, |ui| {
            let text_focus = ui
                .memory(|memory| memory.focused())
                .is_some_and(|id| egui::text_edit::TextEditState::load(ui.ctx(), id).is_some());
            assert!(text_focus);
            ui.input_mut(|input| {
                rewrite_immediate_viewport_clipboard_events(&mut input.events, || {
                    Some("172.18.12.1\r\n".to_owned())
                });
            });
            ui.add(egui::TextEdit::singleline(&mut text));
        });
        output.textures_delta.clear();
        assert_eq!(text, "172.18.12.1 ");
    }

    #[test]
    fn terminal_right_click_opens_menu_without_pasting() {
        let (ctx, mut tab) = setup();
        let pos = egui::pos2(400.0, 300.0);
        let click = |pressed| egui::Event::PointerButton {
            pos,
            pressed,
            button: egui::PointerButton::Secondary,
            modifiers: egui::Modifiers::NONE,
        };
        frame(
            &ctx,
            &mut tab,
            vec![egui::Event::PointerMoved(pos), click(true)],
            true,
        );
        let output = frame_config(&ctx, &mut tab, vec![click(false)], true, &Config::default());
        assert!(egui::Popup::is_any_open(&ctx));
        assert!(!output.viewport_output.values().any(|viewport| {
            viewport
                .commands
                .iter()
                .any(|command| matches!(command, egui::ViewportCommand::RequestPaste))
        }));
    }

    #[test]
    fn terminal_scrollbar_reaches_history_without_selecting_text() {
        let (ctx, mut tab) = setup();
        tab.terminal.lock().unwrap().feed(&b"line\r\n".repeat(100));
        frame(&ctx, &mut tab, vec![], true);
        let pos = egui::pos2(780.0, 60.0);
        let click = |pressed| egui::Event::PointerButton {
            pos,
            pressed,
            button: egui::PointerButton::Primary,
            modifiers: egui::Modifiers::NONE,
        };
        frame(
            &ctx,
            &mut tab,
            vec![egui::Event::PointerMoved(pos), click(true)],
            true,
        );
        frame(&ctx, &mut tab, vec![click(false)], true);
        let terminal = tab.terminal.lock().unwrap();
        assert!(terminal.snapshot().scroll_offset > 0);
        assert!(terminal.selection_text().is_empty());
    }

    #[test]
    fn paste_trims_only_tail_and_can_be_disabled() {
        let (ctx, mut tab) = setup();
        frame(
            &ctx,
            &mut tab,
            vec![egui::Event::Paste("  echo hello \t\r\n".into())],
            true,
        );
        assert_eq!(written(&tab), b"  echo hello");
        assert!(tab.pending_paste.is_none());
        tab.test_sent.clear();
        frame(
            &ctx,
            &mut tab,
            vec![egui::Event::Paste(" \t\r\n".into())],
            true,
        );
        assert!(written(&tab).is_empty());
        let config = Config {
            trim_paste: false,
            ..Default::default()
        };
        frame_config(
            &ctx,
            &mut tab,
            vec![egui::Event::Paste("echo hello \t".into())],
            true,
            &config,
        );
        assert_eq!(written(&tab), b"echo hello \t");
        frame_config(
            &ctx,
            &mut tab,
            vec![egui::Event::Paste("echo hello\n".into())],
            true,
            &config,
        );
        assert_eq!(tab.pending_paste.as_deref(), Some("echo hello\n"));
    }

    #[test]
    fn scaled_terminal_drag_copies_the_highlighted_cells() {
        let (ctx, mut tab) = setup();
        ctx.set_visuals(egui::Visuals::dark());
        ctx.set_zoom_factor(0.96);
        tab.connected = false;
        tab.finished = true;
        let config = Config {
            font_size: 15.0,
            copy_on_select: true,
            ..Default::default()
        };
        frame_config(&ctx, &mut tab, vec![], true, &config);
        let ppp = ctx.pixels_per_point();
        assert!((ppp - 0.96).abs() < 0.001);
        let font = egui::FontId::monospace((config.font_size * ppp).round() / ppp);
        let w = (ctx.fonts_mut(|f| f.glyph_width(&font, 'M')) * ppp).round();
        let h = (ctx.fonts_mut(|f| f.row_height(&font)) * ppp).ceil();
        tab.terminal.lock().unwrap().feed(b"\x1b[23;51H[Running]");
        // Physical pixel positions, including the panel margin and terminal padding.
        let origin = (16.0 * ppp).round();
        let at = |col: f32| egui::pos2((origin + col * w) / ppp, (origin + 22.5 * h) / ppp);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            pressed,
            button: egui::PointerButton::Primary,
            modifiers: egui::Modifiers::NONE,
        };
        for events in [
            vec![egui::Event::PointerMoved(at(51.1)), button(at(51.1), true)],
            vec![egui::Event::PointerMoved(at(58.1))],
        ] {
            frame_config(&ctx, &mut tab, events, true, &config);
        }
        let out = frame_config(&ctx, &mut tab, vec![button(at(58.1), false)], true, &config);
        let snapshot = tab.terminal.lock().unwrap().cached_snapshot();
        let selected: Vec<_> = snapshot
            .cells
            .iter()
            .filter(|c| c.selected)
            .map(|c| (c.row, c.col))
            .collect();
        assert_eq!(selected, (51..58).map(|col| (22, col)).collect::<Vec<_>>());
        assert!(
            out.platform_output
                .commands
                .iter()
                .any(|cmd| matches!(cmd, egui::OutputCommand::CopyText(text) if text == "Running"))
        );
    }

    #[test]
    fn drag_selection_copies_on_release_and_respects_setting() {
        for enabled in [true, false] {
            for reverse in [true, false] {
                let (ctx, mut tab) = setup();
                tab.terminal.lock().unwrap().feed(b"abcdefghij");
                let config = Config {
                    copy_on_select: enabled,
                    ..Default::default()
                };
                // CentralPanel margin (8) + terminal padding (8).
                let width = ctx.fonts_mut(|f| f.glyph_width(&egui::FontId::monospace(16.0), 'M'));
                let a = egui::pos2(16.0 + width * 1.1, 20.0);
                let b = egui::pos2(16.0 + width * 5.1, 20.0);
                let (start, end) = if reverse { (b, a) } else { (a, b) };
                let button = |pos, pressed| egui::Event::PointerButton {
                    pos,
                    pressed,
                    button: egui::PointerButton::Primary,
                    modifiers: egui::Modifiers::NONE,
                };
                frame_config(
                    &ctx,
                    &mut tab,
                    vec![egui::Event::PointerMoved(start), button(start, true)],
                    true,
                    &config,
                );
                frame_config(
                    &ctx,
                    &mut tab,
                    vec![egui::Event::PointerMoved(end)],
                    true,
                    &config,
                );
                let output = frame_config(&ctx, &mut tab, vec![button(end, false)], true, &config);
                assert_eq!(tab.terminal.lock().unwrap().selection_text(), "bcde");
                let copied: Vec<_> = output
                    .platform_output
                    .commands
                    .iter()
                    .filter_map(|command| match command {
                        egui::OutputCommand::CopyText(text) => Some(text.as_str()),
                        _ => None,
                    })
                    .collect();
                assert_eq!(copied, if enabled { vec!["bcde"] } else { vec![] });
            }
        }
    }

    #[test]
    fn close_search_button_hides_bar_and_restores_terminal_input() {
        let (ctx, mut tab) = setup();
        tab.show_search = true;
        tab.search = "keep query".into();
        let output = frame_config(&ctx, &mut tab, vec![], true, &Config::default());
        let close = output
            .shapes
            .iter()
            .find_map(|shape| crate::composer_icons::find_text(&shape.shape, "关闭查找"))
            .expect("search must have a visible close button")
            .visual_bounding_rect()
            .center();
        for pressed in [true, false] {
            frame(
                &ctx,
                &mut tab,
                vec![
                    egui::Event::PointerMoved(close),
                    egui::Event::PointerButton {
                        pos: close,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                true,
            );
        }
        assert!(!tab.show_search);
        assert_eq!(tab.search, "keep query");
        tab.test_sent.clear();
        frame(&ctx, &mut tab, vec![egui::Event::Text("x".into())], true);
        assert_eq!(written(&tab), b"x");
    }

    #[test]
    fn star_input_does_not_wait_for_output_parser() {
        let (ctx, mut tab) = setup();
        let terminal = tab.terminal.clone();
        let guard = terminal.lock().unwrap();
        tab.test_sent.clear();
        frame(
            &ctx,
            &mut tab,
            vec![
                egui::Event::Key {
                    key: egui::Key::Num8,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::SHIFT,
                },
                egui::Event::Text("*".into()),
            ],
            true,
        );
        assert_eq!(written(&tab), b"*");
        assert!(tab.pending_bottom);
        drop(guard);
        frame(&ctx, &mut tab, vec![], true);
        assert!(!tab.pending_bottom);
    }

    #[test]
    fn pointer_return_restores_terminal_focus_but_respects_input_block() {
        let (ctx, mut tab) = setup();
        for allow in [false, true] {
            frame(
                &ctx,
                &mut tab,
                vec![egui::Event::PointerMoved(egui::pos2(0.0, 0.0))],
                true,
            );
            let focused = ctx.memory(|memory| memory.focused()).unwrap();
            ctx.memory_mut(|memory| memory.surrender_focus(focused));
            tab.focus = false;
            tab.test_sent.clear();
            frame(
                &ctx,
                &mut tab,
                vec![
                    egui::Event::PointerMoved(egui::pos2(400.0, 300.0)),
                    egui::Event::Text("*".into()),
                ],
                allow,
            );
            assert_eq!(written(&tab), if allow { b"*".as_slice() } else { b"" });
            tab.focus = true;
            frame(&ctx, &mut tab, vec![], true);
        }
    }

    #[test]
    fn shell_editing_sequences_and_search_are_distinct() {
        let (ctx, mut tab) = setup();
        let modified = |key, modifiers| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers,
        };
        for (key, expected) in [
            (egui::Key::A, 1),
            (egui::Key::B, 2),
            (egui::Key::D, 4),
            (egui::Key::E, 5),
            (egui::Key::F, 6),
            (egui::Key::G, 7),
            (egui::Key::H, 8),
            (egui::Key::K, 11),
            (egui::Key::L, 12),
            (egui::Key::N, 14),
            (egui::Key::O, 15),
            (egui::Key::P, 16),
            (egui::Key::Q, 17),
            (egui::Key::R, 18),
            (egui::Key::S, 19),
            (egui::Key::T, 20),
            (egui::Key::U, 21),
            (egui::Key::W, 23),
            (egui::Key::Y, 25),
            (egui::Key::Z, 26),
        ] {
            tab.test_sent.clear();
            frame(
                &ctx,
                &mut tab,
                vec![modified(key, egui::Modifiers::CTRL)],
                true,
            );
            assert_eq!(written(&tab), vec![expected], "{key:?}");
            assert!(!tab.show_search);
        }
        tab.test_sent.clear();
        frame(
            &ctx,
            &mut tab,
            vec![
                egui::Event::Cut,
                egui::Event::Cut,
                modified(
                    egui::Key::Minus,
                    egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
                ),
                modified(egui::Key::ArrowLeft, egui::Modifiers::CTRL),
                modified(egui::Key::ArrowRight, egui::Modifiers::CTRL),
                key(egui::Key::Escape),
                egui::Event::Text("3b".into()),
            ],
            true,
        );
        assert_eq!(written(&tab), b"\x18\x18\x1f\x1b[1;5D\x1b[1;5C\x1b3b");
        tab.test_sent.clear();
        frame(
            &ctx,
            &mut tab,
            vec![modified(
                egui::Key::F,
                egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
            )],
            true,
        );
        assert!(tab.show_search);
        assert!(written(&tab).is_empty());
    }

    #[test]
    fn alt_editing_works_with_or_without_text_events_without_duplicates() {
        for (key, text, expected) in [
            (egui::Key::B, "b", b"\x1bb".as_slice()),
            (egui::Key::F, "f", b"\x1bf"),
            (egui::Key::D, "d", b"\x1bd"),
            (egui::Key::T, "t", b"\x1bt"),
            (egui::Key::R, "r", b"\x1br"),
            (egui::Key::Period, ".", b"\x1b."),
            (egui::Key::Num3, "3", b"\x1b3"),
            (egui::Key::Backspace, "", b"\x1b\x7f"),
        ] {
            for with_text in [false, true] {
                let (ctx, mut tab) = setup();
                let mut events = vec![egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::ALT,
                }];
                if with_text && !text.is_empty() {
                    events.push(egui::Event::Text(text.into()));
                }
                frame(&ctx, &mut tab, events, true);
                assert_eq!(written(&tab), expected, "{key:?}, text={with_text}");
            }
        }
    }

    #[test]
    fn focus_change_clears_stale_ime_and_restores_ssh_control_keys() {
        let (ctx, mut tab) = setup();
        tab.preedit = "unfinished".into();
        frame(&ctx, &mut tab, vec![], false);
        for (key, byte) in [
            (egui::Key::A, 1),
            (egui::Key::E, 5),
            (egui::Key::U, 21),
            (egui::Key::K, 11),
            (egui::Key::W, 23),
            (egui::Key::R, 18),
            (egui::Key::L, 12),
            (egui::Key::D, 4),
            (egui::Key::Z, 26),
        ] {
            tab.test_sent.clear();
            frame(
                &ctx,
                &mut tab,
                vec![egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::CTRL,
                }],
                true,
            );
            assert_eq!(written(&tab), vec![byte], "{key:?}");
        }
    }

    #[test]
    fn history_shortcuts_do_not_send_commands() {
        let (ctx, mut tab) = setup();
        tab.terminal.lock().unwrap().feed(&b"line\r\n".repeat(100));
        for (key, at_top) in [(egui::Key::Home, true), (egui::Key::End, false)] {
            frame(
                &ctx,
                &mut tab,
                vec![egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::SHIFT,
                }],
                true,
            );
            let snapshot = tab.terminal.lock().unwrap().snapshot();
            assert_eq!(
                snapshot.scroll_offset,
                if at_top { snapshot.history_size } else { 0 }
            );
            assert!(written(&tab).is_empty());
        }
    }

    #[test]
    fn ctrl_c_sends_interrupt_instead_of_swallowing_it() {
        let (ctx, mut tab) = setup();
        frame(&ctx, &mut tab, vec![egui::Event::Copy], true);
        assert_eq!(written(&tab), vec![3]);
    }
}

#[cfg(test)]
mod tab_tests {
    use super::*;
    fn tabs() -> Vec<Tab> {
        (0..4)
            .map(|index| {
                let mut tab = App::make_tab(Profile::default());
                tab.local = index % 2 == 0;
                tab
            })
            .collect()
    }
    #[test]
    fn closing_background_tabs_keeps_active_identity() {
        let mut tabs = tabs();
        let selected = tabs[2].id;
        let mut active = 2;
        close_tabs(&mut tabs, &mut active, 0, CloseTabs::Current);
        assert_eq!(active, 1);
        assert_eq!(tabs[active].id, selected);
        assert_eq!(tabs.len(), 3);
    }
    #[test]
    fn connecting_closes_only_startup_local_tab() {
        let mut tabs = tabs();
        let startup = tabs[0].id;
        let manual_local = tabs[2].id;
        let selected = tabs[3].id;
        let mut active = 3;
        close_startup_local_tab(&mut tabs, &mut active, startup);
        assert_eq!(tabs.len(), 3);
        assert_eq!(tabs[active].id, selected);
        assert!(tabs.iter().any(|tab| tab.id == manual_local));
    }
    #[test]
    fn bulk_close_targets_local_others_and_all() {
        let mut tabs = tabs();
        let target = tabs[1].id;
        let mut active = 3;
        close_tabs(&mut tabs, &mut active, 1, CloseTabs::Local);
        assert_eq!(tabs.len(), 2);
        assert!(tabs.iter().all(|tab| !tab.local));
        assert_eq!(active, 1);
        close_tabs(&mut tabs, &mut active, 0, CloseTabs::Others);
        assert_eq!(tabs.len(), 1);
        assert_eq!(tabs[active].id, target);
        close_tabs(&mut tabs, &mut active, 0, CloseTabs::All);
        assert!(tabs.is_empty());
        assert_eq!(active, 0);
    }

    #[test]
    fn close_disconnected_keeps_live_and_local_tabs() {
        let mut tabs = tabs();
        tabs[0].finished = true;
        tabs[1].finished = true;
        tabs[3].connected = true;
        tabs[3].finished = true;
        let selected = tabs[2].id;
        let mut active = 2;
        close_tabs(&mut tabs, &mut active, 0, CloseTabs::Disconnected);
        assert_eq!(tabs.len(), 3);
        assert_eq!(tabs[active].id, selected);
        assert!(tabs.iter().any(|tab| tab.id == selected));
        assert!(tabs.iter().any(|tab| tab.connected));
        assert!(tabs.iter().any(|tab| tab.local));
    }

    #[test]
    fn dock_tab_connection_icon_tracks_state_in_both_themes() {
        for dark in [false, true] {
            let mut tab = App::make_tab(Profile::default());
            let pending = tab.connection_icon(dark);
            assert!(pending.uri().unwrap().ends_with("/connecting.svg"));
            let gray = pending.image_options().tint;
            assert_eq!(gray.r(), gray.g());

            tab.connected = true;
            let live = tab.connection_icon(dark);
            assert!(live.uri().unwrap().ends_with("/connected.svg"));
            let green = live.image_options().tint;
            assert!(green.g() > green.r() && green.g() > green.b());

            tab.connected = false;
            tab.finished = true;
            let closed = tab.connection_icon(dark);
            assert!(closed.uri().unwrap().ends_with("/disconnected.svg"));
            let red = closed.image_options().tint;
            assert!(red.r() > red.g() && red.r() > red.b());
        }
    }

    #[test]
    fn dock_tab_bar_overflow_scrolls_and_keeps_active_tab_visible() {
        use eframe::App as _;
        let root =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/tab-overflow-tests");
        std::fs::create_dir_all(&root).unwrap();
        let temp = tempfile::tempdir_in(root).unwrap();
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let mut app = App::new(
            &cc,
            Config::default(),
            temp.path().join("config.json"),
            runtime,
            true,
            false,
        )
        .unwrap();

        // Add many tabs with long names matching real-world host titles
        app.tabs.clear();
        for i in 0..8 {
            let profile = Profile {
                name: format!("online-new-k8s-20220920 ----172.18.122.22{i}"),
                ..Profile::default()
            };
            let mut tab = App::make_tab(profile);
            tab.title = format!("online-new-k8s-20220920 ----172.18.122.22{i}");
            app.tabs.push(tab);
        }
        app.active = 0;

        let render = |app: &mut App| {
            let mut frame = eframe::Frame::_new_kittest();
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(800.0, 500.0),
                )),
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ctx| app.ui(ctx, &mut frame));
            output.textures_delta.clear();
            output
        };

        // Render initial frames so layout & overflow state settle
        for _ in 0..3 {
            render(&mut app);
        }
        let leaf_id = *app
            .dock_tab_overflow
            .keys()
            .next()
            .expect("terminal leaf should track overflow state");
        assert!(
            app.dock_tab_overflow
                .get(&leaf_id)
                .copied()
                .unwrap_or(false),
            "8 long tabs in an 800px window must trigger tab bar overflow"
        );
        assert!(
            app.dock_tab_scroll.get(&leaf_id).copied().unwrap_or(0.0) <= 1.0,
            "initial active tab 0 should keep scroll offset at 0"
        );

        // Activate the last tab and verify the tab strip auto-scrolls to reveal it
        app.active = 7;
        for _ in 0..3 {
            render(&mut app);
        }
        let scrolled_offset = app.dock_tab_scroll.get(&leaf_id).copied().unwrap_or(0.0);
        assert!(
            scrolled_offset > 100.0,
            "activating the 8th tab must scroll the tab strip right (got offset {scrolled_offset})"
        );

        // Switch back to the first tab and verify it scrolls back to the start
        app.active = 0;
        for _ in 0..3 {
            render(&mut app);
        }
        let back_offset = app.dock_tab_scroll.get(&leaf_id).copied().unwrap_or(999.0);
        assert!(
            back_offset <= 1.0,
            "switching back to tab 0 must scroll back to the left (got offset {back_offset})"
        );
    }

    #[test]
    fn quick_capsule_splits_sticky_ip_and_keeps_plain_titles() {
        assert_eq!(
            split_name_and_tail_ip(
                "online-NEW-K8S-PRO-20210224 172.18.234.153",
                "172.18.234.153"
            ),
            (
                "online-NEW-K8S-PRO-20210224".to_owned(),
                Some(".234.153".to_owned())
            )
        );
        assert_eq!(
            split_name_and_tail_ip("灰度172.18.165.40", "172.18.165.40"),
            ("灰度".to_owned(), Some(".165.40".to_owned()))
        );
        assert_eq!(
            split_name_and_tail_ip("20 ----172.18.122.221", "172.18.122.221"),
            ("20".to_owned(), Some(".122.221".to_owned()))
        );
        assert_eq!(
            split_name_and_tail_ip("192.168.1.175", "192.168.1.175"),
            ("192.168.1.175".to_owned(), None)
        );
        assert_eq!(
            split_name_and_tail_ip("shortcut-test", "127.0.0.1"),
            ("shortcut-test".to_owned(), Some(".0.1".to_owned()))
        );
    }

    #[test]
    fn header_omits_center_search_and_component_view_modes_switch_cleanly() {
        use eframe::App as _;
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        let temp = tempfile::tempdir_in(root).unwrap();
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let mut app = App::new(
            &cc,
            Config::default(),
            temp.path().join("config.json"),
            runtime,
            true,
            false,
        )
        .unwrap();
        let render = |app: &mut App| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 800.0),
                    )),
                    focused: true,
                    ..Default::default()
                },
                |ui| app.ui(ui, &mut eframe::Frame::_new_kittest()),
            );
            output.textures_delta.clear();
            output
        };
        let has_text = |output: &egui::FullOutput, needle: &str| {
            output
                .shapes
                .iter()
                .any(|s| crate::composer_icons::find_text(&s.shape, needle).is_some())
        };
        let wait = |app: &mut App| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !app.pending.is_empty() {
                app.poll_store(&ctx);
                assert!(Instant::now() < deadline, "{}", app.message);
                std::thread::sleep(Duration::from_millis(5));
            }
        };

        // 默认视图：顶栏不再绘制居中“搜索主机或 IP…”，菜单栏、快捷栏和会话均存在
        let out_default = render(&mut app);
        assert!(!has_text(&out_default, "搜索主机或 IP…"));
        assert!(has_text(&out_default, "查看(V)"));
        assert!(has_text(&out_default, "快捷管理"));
        assert_eq!(
            app.current_component_view_mode(),
            Some(ComponentViewMode::Default)
        );

        // 专注模式：只保留终端（隐藏所有顶栏与工具面板）
        app.apply_component_view_mode(ComponentViewMode::Focus);
        wait(&mut app);
        let out_focus = render(&mut app);
        assert!(!has_text(&out_focus, "查看(V)"));
        assert!(!has_text(&out_focus, "快捷管理"));
        assert!(!app.dock.is_visible(crate::dock_layout::DockItem::Sessions));
        assert_eq!(
            app.current_component_view_mode(),
            Some(ComponentViewMode::Focus)
        );

        // 快捷模式：保留快捷栏和终端
        app.apply_component_view_mode(ComponentViewMode::Quick);
        wait(&mut app);
        let out_quick = render(&mut app);
        assert!(!has_text(&out_quick, "查看(V)"));
        assert!(has_text(&out_quick, "快捷管理"));
        assert!(!app.dock.is_visible(crate::dock_layout::DockItem::Sessions));
        assert_eq!(
            app.current_component_view_mode(),
            Some(ComponentViewMode::Quick)
        );

        // 默认模式：恢复顶栏与会话
        app.apply_component_view_mode(ComponentViewMode::Default);
        wait(&mut app);
        let out_restored = render(&mut app);
        assert!(has_text(&out_restored, "查看(V)"));
        assert!(has_text(&out_restored, "快捷管理"));
        assert!(app.dock.is_visible(crate::dock_layout::DockItem::Sessions));
        assert_eq!(
            app.current_component_view_mode(),
            Some(ComponentViewMode::Default)
        );
    }

    #[test]
    fn session_editor_hides_duplicate_auto_save_connect_button() {
        use eframe::App as _;
        let temp = tempfile::tempdir().unwrap();
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let mut app = App::new(
            &cc,
            Config::default(),
            temp.path().join("config.json"),
            runtime,
            true,
            false,
        )
        .unwrap();
        let pointer = std::cell::Cell::new(None);
        let render = |app: &mut App| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1280.0, 800.0),
                    )),
                    events: pointer
                        .get()
                        .map(egui::Event::PointerMoved)
                        .into_iter()
                        .collect(),
                    focused: true,
                    ..Default::default()
                },
                |ui| app.ui(ui, &mut eframe::Frame::_new_kittest()),
            );
            output.textures_delta.clear();
            output
        };
        let has_text = |out: &egui::FullOutput, needle: &str| {
            out.shapes
                .iter()
                .any(|s| crate::composer_icons::find_text(&s.shape, needle).is_some())
        };

        // 1. Existing saved profile with auto_save_session enabled (default):
        //    only "保存会话" and "保存并连接", no duplicate "连接（自动保存）".
        let saved = Profile {
            name: "prod".into(),
            host: "10.0.0.1".into(),
            username: "root".into(),
            ..Default::default()
        };
        app.config.profiles.push(saved.clone());
        app.config.session_options.auto_save_session = true;
        app.open_profile(saved);
        let _ = render(&mut app);
        // Let the centered window settle after the grid measures its columns.
        let _ = render(&mut app);
        let out_saved = render(&mut app);
        assert!(has_text(&out_saved, "已输入 0 位"));
        assert!(has_text(&out_saved, "编辑会话"));
        assert!(has_text(&out_saved, "保存并连接"));
        assert!(has_text(&out_saved, "保存会话"));
        assert!(!has_text(&out_saved, "连接（自动保存）"));
        assert!(!has_text(&out_saved, "仅连接"));

        // 2. New unsaved profile: "仅连接" is available alongside "保存并连接".
        let unsaved = Profile {
            name: "temp".into(),
            host: "10.0.0.2".into(),
            username: "root".into(),
            ..Default::default()
        };
        app.open_profile(unsaved);
        let _ = render(&mut app);
        let _ = render(&mut app);
        let out_unsaved = render(&mut app);
        let button_pos = |label: &str| {
            out_unsaved
                .shapes
                .iter()
                .find_map(|s| crate::composer_icons::find_text(&s.shape, label))
                .unwrap()
                .pos
        };
        let cancel = button_pos("取消");
        let save = button_pos("保存会话");
        assert!(cancel.x < save.x && save.x - cancel.x < 120.0);
        assert!((cancel.y - save.y).abs() < 2.0);
        let port = out_unsaved
            .shapes
            .iter()
            .find_map(|s| crate::composer_icons::find_text(&s.shape, "22"))
            .unwrap();
        pointer.set(Some(port.pos + port.galley.size() * 0.5));
        let hovered = render(&mut app);
        assert_eq!(hovered.platform_output.cursor_icon, egui::CursorIcon::Text);
        assert!(has_text(&out_unsaved, "新建会话"));
        assert!(has_text(&out_unsaved, "SSH"));
        assert!(!has_text(&out_unsaved, "登录设置"));
        assert!(has_text(&out_unsaved, "连接成功后自动执行命令"));
        assert!(has_text(&out_unsaved, "保存并连接"));
        assert!(has_text(&out_unsaved, "仅连接"));
        assert!(!has_text(&out_unsaved, "连接（自动保存）"));
    }
}

const IDLE_PRESETS: [(&str, ShellIdleTimeout); 4] = [
    ("8 小时", ShellIdleTimeout::EightHours),
    ("24 小时", ShellIdleTimeout::TwentyFourHours),
    ("3 天", ShellIdleTimeout::ThreeDays),
    ("7 天", ShellIdleTimeout::SevenDays),
];

fn login_command_fields(ui: &mut egui::Ui, profile: &mut Profile, default: ShellIdleTimeout) {
    ui.add_enabled_ui(!profile.tunnel_only, |ui| {
        ui.horizontal_wrapped(|ui| {
            if ui
                .checkbox(
                    &mut profile.login_command_enabled,
                    tr("连接成功后自动执行命令"),
                )
                .changed()
                && profile.login_command_enabled
                && profile.login_command.is_empty()
            {
                profile.login_command = default.command().into();
            }
            // Derive the selection from the saved command so manual edits always win.
            for (label, preset) in IDLE_PRESETS {
                let command = preset.command();
                let selected = profile.login_command == command
                    || (!profile.login_command_enabled
                        && profile.login_command.is_empty()
                        && preset == default);
                if ui
                    .add_enabled(
                        profile.login_command_enabled,
                        egui::Button::selectable(selected, tr(label)),
                    )
                    .on_hover_text(format!("{} · {command}", tr("Shell 空闲超时")))
                    .clicked()
                {
                    profile.login_command = command.into();
                }
            }
        });
        ui.add_enabled(
            profile.login_command_enabled,
            egui::TextEdit::singleline(&mut profile.login_command)
                .desired_width(f32::INFINITY)
                .hint_text(default.command()),
        );
        ui.weak(tr(
            "每次打开 SSH Shell 时发送一次。命令以明文保存，请勿填写密码或令牌。",
        ));
    });
}

fn serial_fields(ui: &mut egui::Ui, editor: &mut Editor, ctx: &egui::Context) {
    ui.label(tr("端口号"));
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut editor.profile.serial.port_name).desired_width(90.0),
        );
        egui::ComboBox::from_id_salt("serial_ports")
            .selected_text(tr("可用端口"))
            .show_ui(ui, |ui| {
                for name in &editor.serial_ports {
                    ui.selectable_value(&mut editor.profile.serial.port_name, name.clone(), name);
                }
                if editor.serial_ports.is_empty() {
                    ui.label(tr("未发现端口，可手动填写或刷新"));
                }
            });
        if ui
            .add_enabled(editor.port_scan.is_none(), egui::Button::new(tr("刷新")))
            .clicked()
        {
            let (tx, rx) = std::sync::mpsc::channel();
            let notify = ctx.clone();
            std::thread::spawn(move || {
                let _ =
                    tx.send(rshell_core::serial::available_ports().map_err(|e| format!("{e:#}")));
                notify.request_repaint();
            });
            editor.port_scan = Some(rx);
        }
    });
    ui.end_row();
    if !editor.port_error.is_empty() {
        ui.label(tr("端口检测"));
        ui.label(tr(&editor.port_error));
        ui.end_row();
    }
    let settings = &mut editor.profile.serial;
    ui.label(tr("波特率"));
    ui.horizontal(|ui| {
        ui.add(egui::DragValue::new(&mut settings.baud_rate).range(1..=u32::MAX));
        egui::ComboBox::from_id_salt("baud_rate")
            .selected_text(tr("常用值"))
            .show_ui(ui, |ui| {
                for rate in [
                    110, 300, 600, 1200, 2400, 4800, 9600, 14400, 19200, 38400, 56000, 57600,
                    115200, 128000, 230400, 256000, 460800, 921600,
                ] {
                    ui.selectable_value(&mut settings.baud_rate, rate, rate.to_string());
                }
            });
    });
    ui.end_row();
    ui.label(tr("数据位"));
    egui::ComboBox::from_id_salt("data_bits")
        .selected_text(settings.data_bits.to_string())
        .show_ui(ui, |ui| {
            for bits in 5..=8 {
                ui.selectable_value(&mut settings.data_bits, bits, bits.to_string());
            }
        });
    ui.end_row();
    ui.label(tr("停止位"));
    egui::ComboBox::from_id_salt("stop_bits")
        .selected_text(settings.stop_bits.to_string())
        .show_ui(ui, |ui| {
            for bits in [1, 2] {
                ui.selectable_value(&mut settings.stop_bits, bits, bits.to_string());
            }
        });
    ui.end_row();
    ui.label(tr("奇偶校验"));
    let parity_name = |p| match p {
        SerialParity::None => tr("无 (None)"),
        SerialParity::Odd => tr("奇 (Odd)"),
        SerialParity::Even => tr("偶 (Even)"),
    };
    egui::ComboBox::from_id_salt("parity")
        .selected_text(parity_name(settings.parity))
        .show_ui(ui, |ui| {
            for parity in [SerialParity::None, SerialParity::Odd, SerialParity::Even] {
                ui.selectable_value(&mut settings.parity, parity, parity_name(parity));
            }
        });
    ui.end_row();
    ui.label(tr("流控制"));
    let flow_name = |f| match f {
        SerialFlowControl::None => tr("无 (None)"),
        SerialFlowControl::Software => "XON/XOFF",
        SerialFlowControl::Hardware => "RTS/CTS",
    };
    egui::ComboBox::from_id_salt("flow_control")
        .selected_text(flow_name(settings.flow_control))
        .show_ui(ui, |ui| {
            for flow in [
                SerialFlowControl::None,
                SerialFlowControl::Software,
                SerialFlowControl::Hardware,
            ] {
                ui.selectable_value(&mut settings.flow_control, flow, flow_name(flow));
            }
        });
    ui.end_row();
}
