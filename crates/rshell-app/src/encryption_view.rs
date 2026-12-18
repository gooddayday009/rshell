use super::*;
use crate::composer_icons::{self, Icon};
use rshell_core::{
    vault::{ProtectionMode, UsbPollOutcome, Vault, VaultStatus, valid_password},
    windows_usb_key::{PartitionStyleSummary, UsbDiskCandidate, UsbProvisionPlan},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PasswordModalKind {
    EnableMasterPassword,
    ChangeMasterPassword,
    SwitchBackToDpapi,
}

pub(super) struct MasterPasswordModal {
    pub kind: PasswordModalKind,
    pub current_password: Zeroizing<String>,
    pub new_password: Zeroizing<String>,
    pub confirm_password: Zeroizing<String>,
    pub error: String,
    pub needs_focus: bool,
}

impl MasterPasswordModal {
    pub fn new(kind: PasswordModalKind) -> Self {
        Self {
            kind,
            current_password: Zeroizing::new(String::new()),
            new_password: Zeroizing::new(String::new()),
            confirm_password: Zeroizing::new(String::new()),
            error: String::new(),
            needs_focus: true,
        }
    }
}

pub(super) struct ExportRkmModal {
    pub require_master_password: bool,
    pub master_password: Zeroizing<String>,
    pub transfer_password: Zeroizing<String>,
    pub confirm_password: Zeroizing<String>,
    pub picker: Option<std::sync::mpsc::Receiver<Option<PathBuf>>>,
    pub error: String,
    pub needs_focus: bool,
}

impl ExportRkmModal {
    pub fn new(require_master_password: bool) -> Self {
        Self {
            require_master_password,
            master_password: Zeroizing::new(String::new()),
            transfer_password: Zeroizing::new(String::new()),
            confirm_password: Zeroizing::new(String::new()),
            picker: None,
            error: String::new(),
            needs_focus: true,
        }
    }
}

pub(super) struct ImportRkmModal {
    pub path: String,
    pub transfer_password: Zeroizing<String>,
    pub confirmed_overwrite: bool,
    pub picker: Option<std::sync::mpsc::Receiver<Option<PathBuf>>>,
    pub error: String,
    pub needs_focus: bool,
}

impl Default for ImportRkmModal {
    fn default() -> Self {
        Self {
            path: String::new(),
            transfer_password: Zeroizing::new(String::new()),
            confirmed_overwrite: false,
            picker: None,
            error: String::new(),
            needs_focus: true,
        }
    }
}

pub(super) struct UsbProvisionModal {
    pub require_master_password: bool,
    pub master_password: Zeroizing<String>,
    pub disks: Vec<UsbDiskCandidate>,
    pub selected_disk: Option<u32>,
    pub scanning: bool,
    pub confirm_full_reinit: bool,
    pub error: String,
}

impl UsbProvisionModal {
    pub fn new(require_master_password: bool) -> Self {
        Self {
            require_master_password,
            master_password: Zeroizing::new(String::new()),
            disks: Vec::new(),
            selected_disk: None,
            scanning: true,
            confirm_full_reinit: false,
            error: String::new(),
        }
    }
}

pub(super) struct EncryptionUiState {
    pub vault: Arc<Vault>,
    pub status: VaultStatus,
    pub status_loaded: bool,
    pub notice: String,
    pub error: String,
    pub lock_password: Zeroizing<String>,
    pub lock_error: String,
    pub lock_needs_focus: bool,
    pub password_modal: Option<MasterPasswordModal>,
    pub export_modal: Option<ExportRkmModal>,
    pub import_modal: Option<ImportRkmModal>,
    pub usb_modal: Option<UsbProvisionModal>,
    pub last_usb_poll: Instant,
}

impl EncryptionUiState {
    pub fn new(vault: Arc<Vault>, initial: VaultStatus, status_loaded: bool) -> Self {
        Self {
            vault,
            status: initial,
            status_loaded,
            notice: String::new(),
            error: String::new(),
            lock_password: Zeroizing::new(String::new()),
            lock_error: String::new(),
            lock_needs_focus: true,
            password_modal: None,
            export_modal: None,
            import_modal: None,
            usb_modal: None,
            last_usb_poll: Instant::now(),
        }
    }

    pub fn is_locked(&self) -> bool {
        self.status_loaded && self.status.initialized && !self.status.unlocked
    }

    pub fn modal_open(&self) -> bool {
        self.password_modal.is_some()
            || self.export_modal.is_some()
            || self.import_modal.is_some()
            || self.usb_modal.is_some()
    }

    pub fn wipe_drafts(&mut self) {
        self.lock_password.zeroize();
        self.password_modal = None;
        self.export_modal = None;
        self.import_modal = None;
        self.usb_modal = None;
    }
}

fn format_capacity(bytes: u64) -> String {
    const GIB: f64 = (1024 * 1024 * 1024) as f64;
    const MIB: f64 = (1024 * 1024) as f64;
    if bytes >= 1024 * 1024 * 1024 {
        format!("{:.1} GB", bytes as f64 / GIB)
    } else {
        format!("{:.0} MB", (bytes as f64 / MIB).max(1.0))
    }
}

fn partition_style_label(style: PartitionStyleSummary) -> &'static str {
    match style {
        PartitionStyleSummary::Gpt => "GPT",
        PartitionStyleSummary::Mbr => "MBR",
        PartitionStyleSummary::Raw => "RAW",
    }
}

fn icon_outline_button(
    ui: &mut egui::Ui,
    config: &Config,
    icon: Icon,
    label: &str,
) -> egui::Response {
    let dark = ui.visuals().dark_mode;
    let surface = crate::ui_appearance::modern_surface(config, dark);
    let tint = if ui.is_enabled() {
        ui.visuals().text_color()
    } else {
        ui.visuals().weak_text_color().gamma_multiply(0.5)
    };
    let compact_v = ui.ctx().content_rect().height() < 620.0;
    let btn = egui::Button::image_and_text(
        composer_icons::image_sized(icon, 14.0, tint),
        RichText::new(label).size(config.ui_font_size).color(tint),
    )
    .wrap_mode(egui::TextWrapMode::Extend)
    .fill(surface.card_bg)
    .stroke(surface.border)
    .corner_radius(surface.corners.control)
    .min_size(egui::vec2(0.0, if compact_v { 26.0 } else { 30.0 }));
    ui.add(btn)
}

fn icon_primary_button(
    ui: &mut egui::Ui,
    config: &Config,
    icon: Icon,
    label: &str,
) -> egui::Response {
    let dark = ui.visuals().dark_mode;
    let surface = crate::ui_appearance::modern_surface(config, dark);
    let primary_rgb = crate::ui_appearance::colors(config, dark).primary;
    let fg = if ui.is_enabled() {
        crate::ui_appearance::text_on(primary_rgb)
    } else {
        ui.visuals().weak_text_color()
    };
    let btn = egui::Button::image_and_text(
        composer_icons::image_sized(icon, 14.0, fg),
        RichText::new(label)
            .size(config.ui_font_size)
            .strong()
            .color(fg),
    )
    .wrap_mode(egui::TextWrapMode::Extend)
    .fill(surface.accent)
    .stroke(egui::Stroke::new(1.0, surface.accent))
    .corner_radius(surface.corners.control)
    .min_size(egui::vec2(0.0, 30.0));
    ui.add(btn)
}

fn paint_active_badge_at(ui: &mut egui::Ui, config: &Config, right_x: f32, center_y: f32) -> f32 {
    let dark = ui.visuals().dark_mode;
    let surface = crate::ui_appearance::modern_surface(config, dark);
    let font_sz = (config.ui_font_size - 1.5).max(10.5);
    let galley = ui.fonts_mut(|f| {
        f.layout_no_wrap(
            tr("当前启用").to_owned(),
            egui::FontId::proportional(font_sz),
            surface.accent,
        )
    });
    let h = 22.0_f32;
    let w = (10.0 + 12.0 + 4.0 + galley.size().x + 10.0).ceil();
    let rect =
        egui::Rect::from_center_size(egui::pos2(right_x - w * 0.5, center_y), egui::vec2(w, h));
    ui.painter().rect(
        rect,
        egui::CornerRadius::same(surface.corners.badge.max(5)),
        surface.pill_active_bg,
        egui::Stroke::new(1.0, surface.accent.gamma_multiply(0.75)),
        egui::StrokeKind::Inside,
    );
    let icon_rect = egui::Rect::from_center_size(
        egui::pos2(rect.left() + 15.0, rect.center().y),
        egui::vec2(12.0, 12.0),
    );
    composer_icons::image_sized(Icon::Check, 12.0, surface.accent).paint_at(ui, icon_rect);
    ui.painter().galley(
        egui::pos2(
            icon_rect.right() + 4.0,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        surface.accent,
    );
    w
}

fn draw_key_fingerprint_pill(ui: &mut egui::Ui, config: &Config, label: &str) {
    let dark = ui.visuals().dark_mode;
    let surface = crate::ui_appearance::modern_surface(config, dark);
    let font_sz = (config.ui_font_size - 1.5).max(10.5);
    let text_color = ui.visuals().weak_text_color();
    let galley = ui.fonts_mut(|f| {
        f.layout_no_wrap(
            label.to_owned(),
            egui::FontId::monospace(font_sz),
            text_color,
        )
    });
    let compact_v = ui.ctx().content_rect().height() < 620.0;
    let h = if compact_v { 26.0_f32 } else { 30.0_f32 };
    let w = (10.0 + 13.0 + 6.0 + galley.size().x + 10.0).ceil();
    let (rect, _) = ui.allocate_exact_size(egui::vec2(w, h), egui::Sense::hover());
    ui.painter().rect(
        rect,
        egui::CornerRadius::same(surface.corners.control),
        surface.pill_bg,
        surface.subtle_stroke,
        egui::StrokeKind::Inside,
    );
    let icon_rect = egui::Rect::from_center_size(
        egui::pos2(rect.left() + 16.5, rect.center().y),
        egui::vec2(13.0, 13.0),
    );
    composer_icons::image_sized(Icon::ShieldCheck, 13.0, surface.accent).paint_at(ui, icon_rect);
    ui.painter().galley(
        egui::pos2(
            icon_rect.right() + 6.0,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        text_color,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_mode_card(
    ui: &mut egui::Ui,
    config: &Config,
    compact_v: bool,
    active: bool,
    icon: Icon,
    title: &str,
    description: &str,
    meta_text: Option<&str>,
    has_actions: bool,
    add_actions: impl FnOnce(&mut egui::Ui),
) {
    let dark = ui.visuals().dark_mode;
    let surface = crate::ui_appearance::modern_surface(config, dark);
    let compact_w = ui.available_width() < 420.0;
    let margin = if compact_v {
        egui::Margin::symmetric(12, 8)
    } else if compact_w {
        egui::Margin::same(10)
    } else {
        egui::Margin::same(surface.density.card_padding)
    };
    let stroke = if active {
        egui::Stroke::new(1.6, surface.accent)
    } else {
        surface.border
    };
    egui::Frame::NONE
        .fill(surface.card_bg)
        .stroke(stroke)
        .corner_radius(surface.corners.card)
        .inner_margin(margin)
        .show(ui, |ui| {
            let card_inner_w = ui.available_width();
            ui.set_width(card_inner_w);
            ui.set_max_width(card_inner_w);
            ui.spacing_mut().item_spacing.y = if compact_v { 4.0 } else { 6.0 };

            // Header row: vertically centered 14px Lucide icon badge + title + active pill badge
            let box_sz = if compact_v { 22.0 } else { 26.0 };
            let reserve_right = if active { 90.0 } else { 0.0 };
            let title_max_w = (card_inner_w - box_sz - 8.0 - reserve_right).max(100.0);
            let title_color = ui.visuals().strong_text_color();
            let title_font =
                egui::FontId::proportional(config.ui_font_size + if compact_v { 0.0 } else { 0.5 });
            let mut title_job = egui::text::LayoutJob::simple(
                title.to_owned(),
                title_font,
                title_color,
                title_max_w,
            );
            title_job.wrap.max_width = title_max_w;
            let title_galley = ui.fonts_mut(|f| f.layout_job(title_job));
            let hdr_h = box_sz.max(title_galley.size().y).max(22.0);
            let (hdr_rect, _) =
                ui.allocate_exact_size(egui::vec2(card_inner_w, hdr_h), egui::Sense::hover());

            let badge_bg = if active {
                surface.pill_active_bg
            } else {
                surface.pill_bg
            };
            let icon_tint = if active {
                surface.accent
            } else {
                ui.visuals().text_color()
            };
            let badge_rect = egui::Rect::from_center_size(
                egui::pos2(hdr_rect.left() + box_sz * 0.5, hdr_rect.center().y),
                egui::vec2(box_sz, box_sz),
            );
            ui.painter().rect(
                badge_rect,
                egui::CornerRadius::same(surface.corners.control),
                badge_bg,
                if active {
                    egui::Stroke::new(1.0, surface.accent.gamma_multiply(0.45))
                } else {
                    surface.subtle_stroke
                },
                egui::StrokeKind::Inside,
            );
            composer_icons::image_sized(icon, 14.0, icon_tint).paint_at(
                ui,
                egui::Rect::from_center_size(badge_rect.center(), egui::vec2(14.0, 14.0)),
            );
            ui.painter().galley(
                egui::pos2(
                    badge_rect.right() + 8.0,
                    hdr_rect.center().y - title_galley.size().y * 0.5,
                ),
                title_galley,
                title_color,
            );
            if active {
                let _ = paint_active_badge_at(ui, config, hdr_rect.right(), hdr_rect.center().y);
            }

            ui.add(
                egui::Label::new(
                    RichText::new(description)
                        .size((config.ui_font_size - if compact_v { 1.0 } else { 0.5 }).max(10.5))
                        .color(ui.visuals().weak_text_color()),
                )
                .wrap(),
            );

            let has_meta = meta_text.is_some_and(|m| !m.is_empty());
            if has_actions || (has_meta && !compact_v) {
                if !compact_v {
                    ui.add_space(2.0);
                }
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = egui::vec2(8.0, 4.0);
                    if has_meta && let Some(meta) = meta_text {
                        egui::Frame::NONE
                            .fill(surface.pill_bg)
                            .stroke(surface.subtle_stroke)
                            .corner_radius(surface.corners.badge.max(4))
                            .inner_margin(egui::Margin::symmetric(8, 3))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(meta)
                                        .monospace()
                                        .size((config.ui_font_size - 2.0).max(10.5))
                                        .color(ui.visuals().weak_text_color()),
                                );
                            });
                    }
                    if has_actions {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            add_actions(ui);
                        });
                    }
                });
            }
        });
}

impl App {
    pub(super) fn vault_action_busy(&self) -> bool {
        self.pending.values().any(|p| {
            matches!(
                p,
                Pending::VaultUnlockGate
                    | Pending::VaultPasswordModal
                    | Pending::VaultSwitchDpapi
                    | Pending::VaultUsbProvision
                    | Pending::VaultExportRkm
                    | Pending::VaultImportRkm
                    | Pending::VaultLock
            )
        })
    }

    pub(super) fn wipe_cached_secrets_on_lock(&mut self) {
        self.encryption.vault.lock_now();
        self.encryption.wipe_drafts();
        self.encryption.lock_needs_focus = true;
        self.editor = None;
        self.session_file_password = None;
        if let Some(mut ai_ed) = self.ai_editor.take() {
            ai_ed.wipe();
        }
        self.keys.wipe_secrets();
        self.jumpserver.wipe_secrets();
        self.cmd_history.records.clear();
        self.ai_messages.clear();
        self.ai_history = Default::default();
        self.ai_history_loaded = false;
    }

    pub(super) fn sync_live_vault_lock_transition(&mut self, ctx: &egui::Context) {
        let live_status = self.encryption.vault.status();
        if !live_status.initialized {
            return;
        }
        if self.encryption.status_loaded && self.encryption.status.unlocked && !live_status.unlocked
        {
            self.wipe_cached_secrets_on_lock();
            self.encryption.status = live_status;
            self.encryption.status_loaded = true;
            ctx.request_repaint();
        } else if !self.encryption.status_loaded {
            self.encryption.status = live_status;
            self.encryption.status_loaded = true;
        }
    }

    pub(super) fn on_vault_unlocked(&mut self, ctx: &egui::Context, status: VaultStatus) {
        let was_locked = !self.encryption.status.unlocked;
        self.encryption.status = status;
        self.encryption.status_loaded = true;
        self.encryption.lock_error.clear();
        self.encryption.lock_password.zeroize();
        if was_locked {
            self.cmd_history.trigger_load();
            let _ = self.submit(Action::ReadAiHistory, Pending::AiHistoryLoad);
            if self.keys.open {
                self.refresh_user_keys(ctx.clone());
            }
        }
    }

    pub(super) fn trigger_vault_lock_now(
        &mut self,
        ctx: &egui::Context,
        clear_session_token: bool,
    ) {
        self.wipe_cached_secrets_on_lock();
        self.encryption.status.unlocked = false;
        let _ = self.submit(
            Action::LockVault {
                clear_session_token,
            },
            Pending::VaultLock,
        );
        ctx.request_repaint();
    }

    pub(super) fn tick_vault_hotplug(&mut self, _ctx: &egui::Context) {
        if !self.encryption.status_loaded
            || self.encryption.status.mode != ProtectionMode::UsbHiddenVolume
        {
            return;
        }
        if self.encryption.last_usb_poll.elapsed() < Duration::from_secs(1) {
            return;
        }
        let poll_inflight = self
            .pending
            .values()
            .any(|p| matches!(p, Pending::VaultHotplugPoll));
        if poll_inflight || self.vault_action_busy() {
            return;
        }
        self.encryption.last_usb_poll = Instant::now();
        let _ = self.submit(Action::PollVaultUsb, Pending::VaultHotplugPoll);
    }

    pub(super) fn handle_vault_usb_polled(&mut self, ctx: &egui::Context, outcome: UsbPollOutcome) {
        match outcome {
            UsbPollOutcome::NoChange => {}
            UsbPollOutcome::LockedOnUnplug(status) => {
                self.wipe_cached_secrets_on_lock();
                self.encryption.status = status;
                self.encryption.status_loaded = true;
                ctx.request_repaint();
            }
            UsbPollOutcome::UnlockedOnInsert(status) => {
                self.on_vault_unlocked(ctx, status);
                ctx.request_repaint();
            }
        }
    }

    pub(super) fn draw_encryption_settings(&mut self, ui: &mut egui::Ui) {
        let avail_w = ui.available_width();
        ui.set_max_width(avail_w);
        let compact_v = ui.ctx().content_rect().height() < 620.0;
        if compact_v {
            ui.spacing_mut().item_spacing.y = 5.0;
        }
        let _ = settings_view::settings_page_header(
            ui,
            &self.config,
            Icon::ShieldCheck,
            tr("设置 · 数据加密与解锁方式"),
            tr(
                "底层均采用 ML-KEM-1024 + AES-256-GCM，切换保护方式仅重封装 pqc_master.key，无需重加密数据库",
            ),
            None,
        );

        let config_snapshot = self.config.clone();
        let dark = ui.visuals().dark_mode;
        let surface = crate::ui_appearance::modern_surface(&config_snapshot, dark);
        let busy = self.vault_action_busy();
        let current_mode = self.encryption.status.mode;

        // Top action bar: Portable .rkm Export / Import buttons + Master key fingerprint pill
        let mut open_export = false;
        let mut open_import = false;
        ui.add_enabled_ui(!busy, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.set_max_width(avail_w);
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 5.0);
                if icon_outline_button(
                    ui,
                    &config_snapshot,
                    Icon::HardDriveUpload,
                    tr("导出密钥到其他电脑..."),
                )
                .clicked()
                {
                    open_export = true;
                }
                if icon_outline_button(
                    ui,
                    &config_snapshot,
                    Icon::HardDriveDownload,
                    tr("从备份导入密钥..."),
                )
                .clicked()
                {
                    open_import = true;
                }
                let fp = if !self.encryption.status.key_fingerprint.is_empty() {
                    Some(self.encryption.status.key_fingerprint.clone())
                } else {
                    self.encryption
                        .status
                        .key_id
                        .map(|id| id.simple().to_string().chars().take(16).collect())
                };
                if let Some(short_fp) = fp {
                    let display_fp: String = if avail_w < 620.0 {
                        short_fp.chars().take(8).collect()
                    } else {
                        short_fp
                    };
                    let label = if crate::i18n::is_en() || avail_w < 620.0 {
                        format!("pqc_master.key · {display_fp}")
                    } else {
                        format!("pqc_master.key · 指纹 {display_fp}")
                    };
                    draw_key_fingerprint_pill(ui, &config_snapshot, &label);
                }
                if busy {
                    ui.spinner();
                }
            });
        });

        if open_export {
            self.encryption.notice.clear();
            self.encryption.error.clear();
            self.encryption.export_modal = Some(ExportRkmModal::new(
                current_mode == ProtectionMode::MasterPassword,
            ));
        }
        if open_import {
            self.encryption.notice.clear();
            self.encryption.error.clear();
            self.encryption.import_modal = Some(ImportRkmModal::default());
        }

        if !self.encryption.error.is_empty() {
            egui::Frame::NONE
                .fill(ui.visuals().error_fg_color.gamma_multiply(0.12))
                .stroke(egui::Stroke::new(
                    1.0,
                    ui.visuals().error_fg_color.gamma_multiply(0.55),
                ))
                .corner_radius(surface.corners.control)
                .inner_margin(egui::Margin::symmetric(10, 7))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(
                        egui::Label::new(
                            RichText::new(&self.encryption.error)
                                .color(ui.visuals().error_fg_color),
                        )
                        .wrap(),
                    );
                });
        } else if !self.encryption.notice.is_empty() {
            egui::Frame::NONE
                .fill(surface.pill_active_bg)
                .stroke(egui::Stroke::new(1.0, surface.accent.gamma_multiply(0.45)))
                .corner_radius(surface.corners.control)
                .inner_margin(egui::Margin::symmetric(10, 7))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(
                        egui::Label::new(
                            RichText::new(&self.encryption.notice)
                                .color(ui.visuals().strong_text_color()),
                        )
                        .wrap(),
                    );
                });
        }

        // Card 1: Windows DPAPI
        let mut click_switch_dpapi = false;
        let dpapi_active = current_mode == ProtectionMode::WindowsDpapi;
        let dpapi_meta = dpapi_active.then(|| {
            if crate::i18n::is_en() {
                "DPAPI + System Disk Serial + ML-KEM-1024"
            } else {
                "DPAPI + 系统盘硬件序列号 + ML-KEM-1024"
            }
        });
        draw_mode_card(
            ui,
            &config_snapshot,
            compact_v,
            dpapi_active,
            Icon::ShieldCheck,
            tr("① 系统默认保护（Windows DPAPI）"),
            tr(
                "主密钥绑定当前 Windows 用户凭据与系统盘序列号，登录系统后无感使用，无需输入主密码或插入 U 盘。",
            ),
            dpapi_meta,
            !dpapi_active,
            |ui| {
                if !dpapi_active {
                    ui.add_enabled_ui(!busy, |ui| {
                        if icon_outline_button(
                            ui,
                            &config_snapshot,
                            Icon::ShieldCheck,
                            tr("切回系统默认保护..."),
                        )
                        .clicked()
                        {
                            click_switch_dpapi = true;
                        }
                    });
                }
            },
        );

        // Card 2: Master Password + Volatile Logon LUID
        let mut click_master_pwd = false;
        let mut click_lock_now = false;
        let pwd_active = current_mode == ProtectionMode::MasterPassword;
        let pwd_meta = pwd_active.then(|| {
            if crate::i18n::is_en() {
                "Argon2id (64 MiB) + Logon LUID (CRED_PERSIST_SESSION)"
            } else {
                "Argon2id (64 MiB) + Logon LUID 内核易失会话"
            }
        });
        draw_mode_card(
            ui,
            &config_snapshot,
            compact_v,
            pwd_active,
            Icon::KeyRound,
            tr("② 主密码加密（锁屏 / 注销 / 重启后需验证主密码）"),
            tr(
                "采用 Argon2id + DPAPI 加密主密钥；会话令牌仅驻留内核易失内存（绑定 Logon LUID），按下 Win+L 锁屏、注销或重启电脑时自动清除令牌并锁定。",
            ),
            pwd_meta,
            true,
            |ui| {
                ui.add_enabled_ui(!busy, |ui| {
                    if pwd_active {
                        if icon_outline_button(
                            ui,
                            &config_snapshot,
                            Icon::KeyRound,
                            tr("修改主密码..."),
                        )
                        .clicked()
                        {
                            click_master_pwd = true;
                        }
                        if icon_outline_button(ui, &config_snapshot, Icon::Lock, tr("立即锁定会话"))
                            .clicked()
                        {
                            click_lock_now = true;
                        }
                    } else if icon_outline_button(
                        ui,
                        &config_snapshot,
                        Icon::KeyRound,
                        tr("启用主密码加密..."),
                    )
                    .clicked()
                    {
                        click_master_pwd = true;
                    }
                });
            },
        );

        // Card 3: USB 16MB Driveless Hidden Volume Key
        let mut click_usb_wizard = false;
        let usb_active = current_mode == ProtectionMode::UsbHiddenVolume;
        let usb_meta_owned = usb_active.then(|| {
            let slot_short = self
                .encryption
                .status
                .usb_slot_id
                .map(|id| id.simple().to_string().chars().take(12).collect::<String>())
                .unwrap_or_else(|| "bound".into());
            if crate::i18n::is_en() {
                format!("USB Slot {slot_short} · 1s Hotplug Auto-Lock Active")
            } else {
                format!("钥匙槽位 {slot_short} · 1s 热插拔监控中")
            }
        });
        draw_mode_card(
            ui,
            &config_snapshot,
            compact_v,
            usb_active,
            Icon::Usb,
            tr("③ U 盘隐藏分区加密（插入 U 盘才能读 · 拔出即锁）"),
            tr(
                "类 1Password 双因子：将 256-bit 随机密钥写入 U 盘 16MB 无盘符隐藏卷（此电脑不可见，免 UAC 读取），与本机 DPAPI 联合解封。",
            ),
            usb_meta_owned.as_deref(),
            true,
            |ui| {
                ui.add_enabled_ui(!busy, |ui| {
                    let btn_label = if usb_active {
                        tr("更换 U 盘钥匙...")
                    } else {
                        tr("写入并启用 U 盘钥匙...")
                    };
                    if icon_outline_button(ui, &config_snapshot, Icon::Usb, btn_label).clicked() {
                        click_usb_wizard = true;
                    }
                });
            },
        );

        if click_switch_dpapi {
            self.encryption.notice.clear();
            self.encryption.error.clear();
            if current_mode == ProtectionMode::MasterPassword {
                self.encryption.password_modal = Some(MasterPasswordModal::new(
                    PasswordModalKind::SwitchBackToDpapi,
                ));
            } else {
                let _ = self.submit(
                    Action::SwitchVaultToDpapi {
                        current_password: None,
                    },
                    Pending::VaultSwitchDpapi,
                );
            }
        }
        if click_master_pwd {
            self.encryption.notice.clear();
            self.encryption.error.clear();
            self.encryption.password_modal = Some(MasterPasswordModal::new(if pwd_active {
                PasswordModalKind::ChangeMasterPassword
            } else {
                PasswordModalKind::EnableMasterPassword
            }));
        }
        if click_lock_now {
            self.trigger_vault_lock_now(ui.ctx(), true);
        }
        if click_usb_wizard {
            self.encryption.notice.clear();
            self.encryption.error.clear();
            self.encryption.usb_modal = Some(UsbProvisionModal::new(
                current_mode == ProtectionMode::MasterPassword,
            ));
            let _ = self.submit(Action::ListUsbKeyDisks, Pending::VaultUsbDisks);
        }
    }

    pub(super) fn draw_encryption_modals(&mut self, ctx: &egui::Context) {
        self.draw_master_password_modal(ctx);
        self.draw_export_rkm_modal(ctx);
        self.draw_import_rkm_modal(ctx);
        self.draw_usb_provision_modal(ctx);
    }

    fn draw_master_password_modal(&mut self, ctx: &egui::Context) {
        if self.encryption.password_modal.is_none() {
            return;
        }
        let busy = self.vault_action_busy();
        let emit_screenshot = std::env::var_os("RSHELL_SCREENSHOT").is_some();
        let config_snapshot = self.config.clone();
        let mut submit_action = false;
        let mut close_modal = false;

        let modal_resp = egui::Modal::new(egui::Id::unique("vault_master_password_modal"))
            .frame(settings_view::modern_window_frame(ctx, &config_snapshot))
            .show(ctx, |ui| {
                settings_view::dialog_style(ui, config_snapshot.ui_font_size);
                ui.set_width((ctx.content_rect().width() - 48.0).clamp(260.0, 430.0));

                let modal = self.encryption.password_modal.as_mut().unwrap();
                let (heading, desc, primary_label) = match modal.kind {
                    PasswordModalKind::EnableMasterPassword => (
                        tr("启用主密码加密...").trim_end_matches("..."),
                        if crate::i18n::is_en() {
                            "Sets an Argon2id master password (>= 8 characters). Only pqc_master.key is rewrapped; existing credentials and history stay intact. Export a .rkm backup key afterward."
                        } else {
                            "设置至少 8 位主密码（Argon2id + DPAPI）。仅重封装 pqc_master.key，无需重加密数据库；主密码遗忘无法重置，建议启用后导出 .rkm 离线备份。"
                        },
                        tr("启用"),
                    ),
                    PasswordModalKind::ChangeMasterPassword => (
                        tr("修改主密码...").trim_end_matches("..."),
                        if crate::i18n::is_en() {
                            "Verify your current master password and set a new master password (at least 8 characters)."
                        } else {
                            "验证当前主密码后重新封装 pqc_master.key，并同步更新当前登录会话的 LUID 易失令牌。"
                        },
                        tr("保存"),
                    ),
                    PasswordModalKind::SwitchBackToDpapi => (
                        tr("切回系统默认保护...").trim_end_matches("..."),
                        if crate::i18n::is_en() {
                            "Verify your current master password to switch pqc_master.key back to Windows DPAPI seamless unlock."
                        } else {
                            "请输入当前主密码以确认切回 Windows DPAPI 系统默认无感保护，并清除当前会话的主密码令牌。"
                        },
                        tr("确定"),
                    ),
                };

                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.add(composer_icons::image_sized(
                        Icon::KeyRound,
                        16.0,
                        ui.visuals().strong_text_color(),
                    ));
                    ui.heading(heading);
                });
                ui.add(
                    egui::Label::new(
                        RichText::new(desc)
                            .size((config_snapshot.ui_font_size - 1.0).max(11.0))
                            .color(ui.visuals().weak_text_color()),
                    )
                    .wrap(),
                );
                if !modal.error.is_empty() {
                    ui.colored_label(ui.visuals().error_fg_color, &modal.error);
                }

                let mut enter_pressed = false;
                settings_view::settings_card(ui, &config_snapshot, |ui| {
                    ui.add_enabled_ui(!busy, |ui| {
                        let needs_current = matches!(
                            modal.kind,
                            PasswordModalKind::ChangeMasterPassword
                                | PasswordModalKind::SwitchBackToDpapi
                        );
                        if needs_current {
                            ui.strong(tr("当前主密码"));
                            let mut cur = egui::TextEdit::singleline(&mut *modal.current_password)
                                .password(true)
                                .hint_text(tr("当前主密码"))
                                .char_limit(1024)
                                .desired_width(f32::INFINITY)
                                .show(ui);
                            cur.state.clear_undoer();
                            if std::mem::take(&mut modal.needs_focus) && !emit_screenshot {
                                cur.response.request_focus();
                            }
                            if cur.response.lost_focus()
                                && ui.input(|i| i.key_pressed(egui::Key::Enter))
                            {
                                enter_pressed = true;
                            }
                            settings_view::password_length(ui, &modal.current_password);
                        }

                        if modal.kind != PasswordModalKind::SwitchBackToDpapi {
                            if needs_current {
                                ui.add_space(4.0);
                            }
                            ui.strong(tr("设置新主密码"));
                            ui.weak(tr("至少 8 个字符，最多 1024 字节。"));
                            let mut new_in = egui::TextEdit::singleline(&mut *modal.new_password)
                                .password(true)
                                .hint_text(tr("主密码"))
                                .char_limit(1024)
                                .desired_width(f32::INFINITY)
                                .show(ui);
                            new_in.state.clear_undoer();
                            if !needs_current
                                && std::mem::take(&mut modal.needs_focus)
                                && !emit_screenshot
                            {
                                new_in.response.request_focus();
                            }
                            settings_view::password_length(ui, &modal.new_password);

                            ui.add_space(4.0);
                            ui.strong(tr("确认新主密码"));
                            let mut conf_in =
                                egui::TextEdit::singleline(&mut *modal.confirm_password)
                                    .password(true)
                                    .hint_text(tr("再次输入主密码"))
                                    .char_limit(1024)
                                    .desired_width(f32::INFINITY)
                                    .show(ui);
                            conf_in.state.clear_undoer();
                            if conf_in.response.lost_focus()
                                && ui.input(|i| i.key_pressed(egui::Key::Enter))
                            {
                                enter_pressed = true;
                            }
                            settings_view::password_length(ui, &modal.confirm_password);

                            if !modal.confirm_password.is_empty()
                                && modal.new_password != modal.confirm_password
                            {
                                ui.colored_label(
                                    ui.visuals().error_fg_color,
                                    tr("两次输入的主密码不同"),
                                );
                            }
                        }
                    });
                });

                let ready = !busy
                    && match modal.kind {
                        PasswordModalKind::EnableMasterPassword => {
                            valid_password(&modal.new_password)
                                && modal.new_password == modal.confirm_password
                        }
                        PasswordModalKind::ChangeMasterPassword => {
                            !modal.current_password.is_empty()
                                && valid_password(&modal.new_password)
                                && modal.new_password == modal.confirm_password
                        }
                        PasswordModalKind::SwitchBackToDpapi => {
                            !modal.current_password.is_empty()
                        }
                    };

                ui.separator();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled_ui(ready, |ui| {
                            icon_primary_button(
                                ui,
                                &config_snapshot,
                                Icon::KeyRound,
                                primary_label,
                            )
                        })
                        .inner
                        .clicked()
                        || (ready && enter_pressed)
                    {
                        submit_action = true;
                    }
                    if ui.add_enabled(!busy, egui::Button::new(tr("取消"))).clicked() {
                        close_modal = true;
                    }
                    if busy {
                        ui.spinner();
                    }
                });
            });

        if !busy && (close_modal || modal_resp.should_close()) {
            self.encryption.password_modal = None;
        } else if submit_action && let Some(modal) = self.encryption.password_modal.as_mut() {
            modal.error.clear();
            match modal.kind {
                PasswordModalKind::EnableMasterPassword => {
                    let new_password = modal.new_password.clone();
                    let _ = self.submit(
                        Action::SwitchVaultToMasterPassword {
                            new_password,
                            current_password: None,
                        },
                        Pending::VaultPasswordModal,
                    );
                }
                PasswordModalKind::ChangeMasterPassword => {
                    let current_password = Some(modal.current_password.clone());
                    let new_password = modal.new_password.clone();
                    let _ = self.submit(
                        Action::SwitchVaultToMasterPassword {
                            new_password,
                            current_password,
                        },
                        Pending::VaultPasswordModal,
                    );
                }
                PasswordModalKind::SwitchBackToDpapi => {
                    let current_password = Some(modal.current_password.clone());
                    let _ = self.submit(
                        Action::SwitchVaultToDpapi { current_password },
                        Pending::VaultSwitchDpapi,
                    );
                }
            }
        }
    }

    fn draw_export_rkm_modal(&mut self, ctx: &egui::Context) {
        let mut chosen_save_path: Option<PathBuf> = None;
        if let Some(modal) = &mut self.encryption.export_modal
            && let Some(rx) = &modal.picker
        {
            match rx.try_recv() {
                Ok(picked) => {
                    modal.picker = None;
                    chosen_save_path = picked;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => modal.picker = None,
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        if let Some(path) = chosen_save_path
            && let Some(modal) = self.encryption.export_modal.as_mut()
        {
            modal.error.clear();
            let current_master_password = modal
                .require_master_password
                .then(|| modal.master_password.clone());
            let transfer_password = modal.transfer_password.clone();
            let _ = self.submit(
                Action::ExportVaultKey {
                    path,
                    transfer_password,
                    current_master_password,
                },
                Pending::VaultExportRkm,
            );
        }

        if self.encryption.export_modal.is_none() {
            return;
        }
        let busy = self.vault_action_busy();
        let emit_screenshot = std::env::var_os("RSHELL_SCREENSHOT").is_some();
        let config_snapshot = self.config.clone();
        let mut close_modal = false;

        let modal_resp = egui::Modal::new(egui::Id::unique("vault_export_rkm_modal"))
            .frame(settings_view::modern_window_frame(ctx, &config_snapshot))
            .show(ctx, |ui| {
                settings_view::dialog_style(ui, config_snapshot.ui_font_size);
                ui.set_width((ctx.content_rect().width() - 48.0).clamp(260.0, 440.0));

                let modal = self.encryption.export_modal.as_mut().unwrap();
                let picking = modal.picker.is_some();
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.add(composer_icons::image_sized(
                        Icon::HardDriveUpload,
                        16.0,
                        ui.visuals().strong_text_color(),
                    ));
                    ui.heading(tr("导出跨设备主密钥备份 (.rkm)"));
                });
                let desc = if crate::i18n::is_en() {
                    "Encrypts pqc_master.key with an independent Argon2id + AES-256-GCM transfer passphrase (without local DPAPI) so you can restore or migrate encrypted credentials and history on another PC."
                } else {
                    "使用独立传输口令（Argon2id + AES-256-GCM，不含本机 DPAPI）加密导出主密钥种子与 ID，用于离线灾备或迁移到新电脑。"
                };
                ui.add(
                    egui::Label::new(
                        RichText::new(desc)
                            .size((config_snapshot.ui_font_size - 1.0).max(11.0))
                            .color(ui.visuals().weak_text_color()),
                    )
                    .wrap(),
                );
                if !modal.error.is_empty() {
                    ui.colored_label(ui.visuals().error_fg_color, &modal.error);
                }

                settings_view::settings_card(ui, &config_snapshot, |ui| {
                    ui.add_enabled_ui(!busy && !picking, |ui| {
                        if modal.require_master_password {
                            ui.strong(tr("当前主密码"));
                            let mut cur = egui::TextEdit::singleline(&mut *modal.master_password)
                                .password(true)
                                .hint_text(tr("当前主密码"))
                                .char_limit(1024)
                                .desired_width(f32::INFINITY)
                                .show(ui);
                            cur.state.clear_undoer();
                            if std::mem::take(&mut modal.needs_focus) && !emit_screenshot {
                                cur.response.request_focus();
                            }
                            settings_view::password_length(ui, &modal.master_password);
                            ui.add_space(4.0);
                        }

                        ui.strong(tr("设置传输保护口令"));
                        ui.weak(tr("至少 8 个字符，最多 1024 字节。"));
                        let mut tp = egui::TextEdit::singleline(&mut *modal.transfer_password)
                            .password(true)
                            .hint_text(tr("设置传输保护口令"))
                            .char_limit(1024)
                            .desired_width(f32::INFINITY)
                            .show(ui);
                        tp.state.clear_undoer();
                        if !modal.require_master_password
                            && std::mem::take(&mut modal.needs_focus)
                            && !emit_screenshot
                        {
                            tp.response.request_focus();
                        }
                        settings_view::password_length(ui, &modal.transfer_password);

                        ui.add_space(4.0);
                        ui.strong(tr("确认传输保护口令"));
                        let mut cp = egui::TextEdit::singleline(&mut *modal.confirm_password)
                            .password(true)
                            .hint_text(tr("确认传输保护口令"))
                            .char_limit(1024)
                            .desired_width(f32::INFINITY)
                            .show(ui);
                        cp.state.clear_undoer();
                        settings_view::password_length(ui, &modal.confirm_password);

                        if !modal.confirm_password.is_empty()
                            && modal.transfer_password != modal.confirm_password
                        {
                            ui.colored_label(
                                ui.visuals().error_fg_color,
                                tr("两次输入的传输口令不一致"),
                            );
                        }
                    });
                });

                let ready = !busy
                    && !picking
                    && (!modal.require_master_password || !modal.master_password.is_empty())
                    && valid_password(&modal.transfer_password)
                    && modal.transfer_password == modal.confirm_password;

                ui.separator();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled_ui(ready, |ui| {
                            icon_primary_button(
                                ui,
                                &config_snapshot,
                                Icon::HardDriveUpload,
                                tr("选择位置并导出..."),
                            )
                        })
                        .inner
                        .clicked()
                    {
                        let (tx, rx) = std::sync::mpsc::sync_channel(1);
                        let notify = ctx.clone();
                        std::thread::spawn(move || {
                            let path = rfd::FileDialog::new()
                                .set_title("导出 RShell 主密钥备份 (.rkm)")
                                .add_filter("RShell Master Key", &["rkm"])
                                .set_file_name("rshell-master-key.rkm")
                                .save_file();
                            let _ = tx.send(path);
                            notify.request_repaint();
                        });
                        modal.picker = Some(rx);
                    }
                    if ui
                        .add_enabled(!busy && !picking, egui::Button::new(tr("取消")))
                        .clicked()
                    {
                        close_modal = true;
                    }
                    if busy || picking {
                        ui.spinner();
                    }
                });
            });

        let picking = self
            .encryption
            .export_modal
            .as_ref()
            .is_some_and(|m| m.picker.is_some());
        if !busy && !picking && (close_modal || modal_resp.should_close()) {
            self.encryption.export_modal = None;
        }
    }

    fn draw_import_rkm_modal(&mut self, ctx: &egui::Context) {
        if let Some(modal) = &mut self.encryption.import_modal
            && let Some(rx) = &modal.picker
        {
            match rx.try_recv() {
                Ok(picked) => {
                    modal.picker = None;
                    if let Some(path) = picked {
                        modal.path = path.to_string_lossy().into_owned();
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => modal.picker = None,
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }

        if self.encryption.import_modal.is_none() {
            return;
        }
        let busy = self.vault_action_busy();
        let emit_screenshot = std::env::var_os("RSHELL_SCREENSHOT").is_some();
        let config_snapshot = self.config.clone();
        let mut submit_import = false;
        let mut close_modal = false;

        let modal_resp = egui::Modal::new(egui::Id::unique("vault_import_rkm_modal"))
            .frame(settings_view::modern_window_frame(ctx, &config_snapshot))
            .show(ctx, |ui| {
                settings_view::dialog_style(ui, config_snapshot.ui_font_size);
                ui.set_width((ctx.content_rect().width() - 48.0).clamp(260.0, 450.0));

                let modal = self.encryption.import_modal.as_mut().unwrap();
                let picking = modal.picker.is_some();

                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.add(composer_icons::image_sized(
                        Icon::HardDriveDownload,
                        16.0,
                        ui.visuals().strong_text_color(),
                    ));
                    ui.heading(tr("从备份导入主密钥 (.rkm)"));
                });
                let desc = if crate::i18n::is_en() {
                    "Restores a .rkm backup key and binds it to this PC's Windows DPAPI and system disk serial (Mode 1). You can switch to Master Password or USB Key afterward."
                } else {
                    "解密 .rkm 备份文件并将主密钥重新绑定到本机 Windows DPAPI 与系统盘硬件序列号（默认恢复为模式 ①，恢复后可随时切换为主密码或 U 盘保护）。"
                };
                ui.add(
                    egui::Label::new(
                        RichText::new(desc)
                            .size((config_snapshot.ui_font_size - 1.0).max(11.0))
                            .color(ui.visuals().weak_text_color()),
                    )
                    .wrap(),
                );
                if !modal.error.is_empty() {
                    ui.colored_label(ui.visuals().error_fg_color, &modal.error);
                }

                settings_view::settings_card(ui, &config_snapshot, |ui| {
                    ui.add_enabled_ui(!busy && !picking, |ui| {
                        ui.strong(tr("文件"));
                        ui.horizontal(|ui| {
                            let avail = (ui.available_width() - 78.0).max(140.0);
                            let path_resp = ui.add(
                                egui::TextEdit::singleline(&mut modal.path)
                                    .desired_width(avail)
                                    .hint_text("rshell-master-key.rkm"),
                            );
                            if std::mem::take(&mut modal.needs_focus) && !emit_screenshot {
                                path_resp.request_focus();
                            }
                            if ui.button(tr("浏览…")).clicked() {
                                let (tx, rx) = std::sync::mpsc::sync_channel(1);
                                let notify = ctx.clone();
                                std::thread::spawn(move || {
                                    let path = rfd::FileDialog::new()
                                        .set_title("选择 RShell 主密钥备份 (.rkm)")
                                        .add_filter("RShell Master Key", &["rkm"])
                                        .pick_file();
                                    let _ = tx.send(path);
                                    notify.request_repaint();
                                });
                                modal.picker = Some(rx);
                            }
                        });

                        ui.add_space(4.0);
                        ui.strong(tr("输入传输保护口令"));
                        let mut tp = egui::TextEdit::singleline(&mut *modal.transfer_password)
                            .password(true)
                            .hint_text(tr("输入传输保护口令"))
                            .char_limit(1024)
                            .desired_width(f32::INFINITY)
                            .show(ui);
                        tp.state.clear_undoer();
                        settings_view::password_length(ui, &modal.transfer_password);

                        ui.add_space(4.0);
                        ui.checkbox(
                            &mut modal.confirmed_overwrite,
                            tr("我已知晓导入将覆盖本机当前的 pqc_master.key"),
                        );
                    });
                });

                let ready = !busy
                    && !picking
                    && !modal.path.trim().is_empty()
                    && valid_password(&modal.transfer_password)
                    && modal.confirmed_overwrite;

                ui.separator();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled_ui(ready, |ui| {
                            icon_primary_button(
                                ui,
                                &config_snapshot,
                                Icon::HardDriveDownload,
                                tr("导入并重绑本机密钥"),
                            )
                        })
                        .inner
                        .clicked()
                    {
                        submit_import = true;
                    }
                    if ui
                        .add_enabled(!busy && !picking, egui::Button::new(tr("取消")))
                        .clicked()
                    {
                        close_modal = true;
                    }
                    if busy || picking {
                        ui.spinner();
                    }
                });
            });

        let picking = self
            .encryption
            .import_modal
            .as_ref()
            .is_some_and(|m| m.picker.is_some());
        if !busy && !picking && (close_modal || modal_resp.should_close()) {
            self.encryption.import_modal = None;
        } else if submit_import && let Some(modal) = self.encryption.import_modal.as_mut() {
            modal.error.clear();
            let path = PathBuf::from(modal.path.trim());
            let transfer_password = modal.transfer_password.clone();
            let _ = self.submit(
                Action::ImportVaultKey {
                    path,
                    transfer_password,
                },
                Pending::VaultImportRkm,
            );
        }
    }

    fn draw_usb_provision_modal(&mut self, ctx: &egui::Context) {
        if self.encryption.usb_modal.is_none() {
            return;
        }
        let busy = self.vault_action_busy();
        let config_snapshot = self.config.clone();
        let dark = !config_snapshot.light_theme;
        let surface = crate::ui_appearance::modern_surface(&config_snapshot, dark);
        let mut refresh_scan = false;
        let mut submit_provision = false;
        let mut close_modal = false;

        let modal_resp = egui::Modal::new(egui::Id::unique("vault_usb_provision_modal"))
            .frame(settings_view::modern_window_frame(ctx, &config_snapshot))
            .show(ctx, |ui| {
                settings_view::dialog_style(ui, config_snapshot.ui_font_size);
                ui.set_width((ctx.content_rect().width() - 48.0).clamp(300.0, 520.0));

                let modal = self.encryption.usb_modal.as_mut().unwrap();
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.add(composer_icons::image_sized(
                        Icon::Usb,
                        16.0,
                        surface.accent,
                    ));
                    ui.heading(tr("配置 U 盘隐藏分区钥匙"));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_enabled_ui(!busy && !modal.scanning, |ui| {
                                icon_outline_button(
                                    ui,
                                    &config_snapshot,
                                    Icon::Reconnect,
                                    tr("刷新 U 盘列表"),
                                )
                            })
                            .inner
                            .clicked()
                        {
                            refresh_scan = true;
                        }
                    });
                });

                let tip = if crate::i18n::is_en() {
                    "Writes a 256-bit random key slot into a 16 MB driveless FAT hidden volume on the selected USB drive. Remember to export a .rkm backup key in case the USB drive is lost."
                } else {
                    "在所选 U 盘写入 16MB 无盘符隐藏卷与 256-bit 随机密钥（此电脑不可见，后续读取免 UAC）。U 盘丢失会导致凭据无法解封，启用后请导出 .rkm 备份文件。"
                };
                ui.add(
                    egui::Label::new(
                        RichText::new(tip)
                            .size((config_snapshot.ui_font_size - 1.0).max(11.0))
                            .color(ui.visuals().weak_text_color()),
                    )
                    .wrap(),
                );
                if !modal.error.is_empty() {
                    ui.colored_label(ui.visuals().error_fg_color, &modal.error);
                }

                settings_view::settings_card(ui, &config_snapshot, |ui| {
                    if modal.scanning {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(tr("正在扫描可移动 U 盘…"));
                        });
                    } else if modal.disks.is_empty() {
                        ui.add(
                            egui::Label::new(
                                RichText::new(tr(
                                    "未检测到可移动 U 盘（已自动排除系统盘与固定硬盘）。请插入 U 盘后点击刷新。",
                                ))
                                .color(ui.visuals().weak_text_color()),
                            )
                            .wrap(),
                        );
                    } else {
                        egui::ScrollArea::vertical()
                            .id_salt("usb_candidate_list")
                            .max_height(190.0)
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = 6.0;
                                for disk in &modal.disks {
                                    let is_sel = modal.selected_disk == Some(disk.disk_number);
                                    let row_stroke = if is_sel {
                                        egui::Stroke::new(1.5, surface.accent)
                                    } else {
                                        surface.subtle_stroke
                                    };
                                    let row_fill = if is_sel {
                                        surface.pill_active_bg
                                    } else {
                                        surface.pill_bg
                                    };
                                    let resp = egui::Frame::NONE
                                        .fill(row_fill)
                                        .stroke(row_stroke)
                                        .corner_radius(surface.corners.control)
                                        .inner_margin(egui::Margin::symmetric(10, 8))
                                        .show(ui, |ui| {
                                            ui.set_width(ui.available_width());
                                            ui.horizontal_wrapped(|ui| {
                                                let mut radio = is_sel;
                                                if ui.radio_value(&mut radio, true, "").clicked() {
                                                    modal.selected_disk = Some(disk.disk_number);
                                                    modal.confirm_full_reinit = false;
                                                }
                                                let letters = if disk.mounted_letters.is_empty() {
                                                    String::new()
                                                } else {
                                                    format!(" ({})", disk.mounted_letters.join(", "))
                                                };
                                                let title = format!(
                                                    "Disk {} · {}{} · {} · {}",
                                                    disk.disk_number,
                                                    if disk.vendor_model.trim().is_empty() {
                                                        "USB Drive"
                                                    } else {
                                                        disk.vendor_model.trim()
                                                    },
                                                    letters,
                                                    format_capacity(disk.total_bytes),
                                                    partition_style_label(disk.partition_style),
                                                );
                                                ui.strong(title);
                                            });
                                            let (plan_text, warn) = match disk.provisioning_plan {
                                                UsbProvisionPlan::ReuseExistingHiddenVolume => (
                                                    if crate::i18n::is_en() {
                                                        "Plan: Reuse existing RShell 16 MB hidden volume (UAC-free, non-destructive)".to_owned()
                                                    } else {
                                                        "方案：复用已有 RShell 16MB 隐藏卷（免 UAC 弹窗，无损现有数据）".to_owned()
                                                    },
                                                    false,
                                                ),
                                                UsbProvisionPlan::CreateFromTailFreeSpace => (
                                                    if crate::i18n::is_en() {
                                                        format!(
                                                            "Plan: Create 16 MB hidden volume from {} tail unallocated space (non-destructive, one-time UAC)",
                                                            format_capacity(disk.tail_free_bytes)
                                                        )
                                                    } else {
                                                        format!(
                                                            "方案：利用尾部 {} 未分配空间创建 16MB 隐藏卷（无损现有分区，仅首次需管理员授权）",
                                                            format_capacity(disk.tail_free_bytes)
                                                        )
                                                    },
                                                    false,
                                                ),
                                                UsbProvisionPlan::ShrinkNtfsAndCreate => {
                                                    let letter = disk
                                                        .shrinkable_ntfs_volume
                                                        .as_deref()
                                                        .unwrap_or("NTFS");
                                                    (
                                                        if crate::i18n::is_en() {
                                                            format!(
                                                                "Plan: Shrink NTFS volume {letter} by 16 MB and create hidden volume (non-destructive, one-time UAC)"
                                                            )
                                                        } else {
                                                            format!(
                                                                "方案：从末尾 NTFS 分区（{letter}）无损压缩 16MB 创建隐藏卷（保留原有文件，仅首次需管理员授权）"
                                                            )
                                                        },
                                                        false,
                                                    )
                                                }
                                                UsbProvisionPlan::RequiresFullReinitWarning => (
                                                    if crate::i18n::is_en() {
                                                        "Warning: No tail space or shrinkable NTFS volume; provisioning requires reinitializing this USB disk and ERASING all data on it!".to_owned()
                                                    } else {
                                                        "警告：无尾部空闲空间且末尾非可压缩 NTFS 分区，建卷需重新初始化该 U 盘并清空其全部现有文件！".to_owned()
                                                    },
                                                    true,
                                                ),
                                            };
                                            ui.add(
                                                egui::Label::new(
                                                    RichText::new(plan_text)
                                                        .size((config_snapshot.ui_font_size - 1.5).max(10.5))
                                                        .color(if warn {
                                                            ui.visuals().warn_fg_color
                                                        } else {
                                                            ui.visuals().weak_text_color()
                                                        }),
                                                )
                                                .wrap(),
                                            );
                                        })
                                        .response
                                        .interact(egui::Sense::click());
                                    if resp.clicked() && modal.selected_disk != Some(disk.disk_number) {
                                        modal.selected_disk = Some(disk.disk_number);
                                        modal.confirm_full_reinit = false;
                                    }
                                }
                            });
                    }

                    let selected = modal
                        .selected_disk
                        .and_then(|num| modal.disks.iter().find(|d| d.disk_number == num))
                        .cloned();

                    if let Some(sel) = &selected
                        && sel.provisioning_plan == UsbProvisionPlan::RequiresFullReinitWarning
                    {
                        ui.add_space(4.0);
                        let confirm_label = if crate::i18n::is_en() {
                            "I have backed up this USB drive and confirm erasing it to create the key partition"
                        } else {
                            "我已备份该 U 盘内的数据，确认清空并重新初始化分区"
                        };
                        ui.checkbox(&mut modal.confirm_full_reinit, confirm_label);
                    }

                    if modal.require_master_password {
                        ui.add_space(4.0);
                        ui.strong(tr("当前主密码"));
                        let mut cur = egui::TextEdit::singleline(&mut *modal.master_password)
                            .password(true)
                            .hint_text(tr("当前主密码"))
                            .char_limit(1024)
                            .desired_width(f32::INFINITY)
                            .show(ui);
                        cur.state.clear_undoer();
                        settings_view::password_length(ui, &modal.master_password);
                    }
                });

                let selected = modal
                    .selected_disk
                    .and_then(|num| modal.disks.iter().find(|d| d.disk_number == num));
                let reinit_ok = selected.is_some_and(|d| {
                    d.provisioning_plan != UsbProvisionPlan::RequiresFullReinitWarning
                        || modal.confirm_full_reinit
                });
                let pwd_ok = !modal.require_master_password || !modal.master_password.is_empty();
                let ready = !busy && !modal.scanning && selected.is_some() && reinit_ok && pwd_ok;

                ui.separator();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled_ui(ready, |ui| {
                            icon_primary_button(
                                ui,
                                &config_snapshot,
                                Icon::Usb,
                                tr("写入钥匙并启用"),
                            )
                        })
                        .inner
                        .clicked()
                    {
                        submit_provision = true;
                    }
                    if ui.add_enabled(!busy, egui::Button::new(tr("取消"))).clicked() {
                        close_modal = true;
                    }
                    if busy {
                        ui.spinner();
                    }
                });
            });

        if refresh_scan && let Some(modal) = self.encryption.usb_modal.as_mut() {
            modal.scanning = true;
            modal.error.clear();
            let _ = self.submit(Action::ListUsbKeyDisks, Pending::VaultUsbDisks);
        } else if !busy && (close_modal || modal_resp.should_close()) {
            self.encryption.usb_modal = None;
        } else if submit_provision
            && let Some(modal) = self.encryption.usb_modal.as_mut()
            && let Some(disk) = modal
                .selected_disk
                .and_then(|num| modal.disks.iter().find(|d| d.disk_number == num))
                .cloned()
        {
            modal.error.clear();
            let current_password = modal
                .require_master_password
                .then(|| modal.master_password.clone());
            let allow_destructive_reinit = disk.provisioning_plan
                == UsbProvisionPlan::RequiresFullReinitWarning
                && modal.confirm_full_reinit;
            let _ = self.submit(
                Action::ProvisionAndSwitchVaultToUsbKey {
                    disk_number: disk.disk_number,
                    allow_destructive_reinit,
                    current_password,
                },
                Pending::VaultUsbProvision,
            );
        }
    }

    /// Renders the full-workspace Vault Locked Overlay when Mode 2 (LUID session missing)
    /// or Mode 3 (USB key unplugged / absent) is locked, keeping live SSH connections open.
    pub(super) fn draw_vault_lock_overlay(&mut self, ctx: &egui::Context) {
        if !self.encryption.is_locked() || self.encryption.import_modal.is_some() {
            return;
        }
        let config_snapshot = self.config.clone();
        let dark = !config_snapshot.light_theme;
        let surface = crate::ui_appearance::modern_surface(&config_snapshot, dark);
        let busy = self.vault_action_busy();
        let emit_screenshot = std::env::var_os("RSHELL_SCREENSHOT").is_some();

        let full = ctx.content_rect();
        let top_reserved = if self.config.chrome.has_top_row() {
            34.0_f32.min(full.height() * 0.15)
        } else {
            0.0
        };
        let cover_rect =
            egui::Rect::from_min_max(egui::pos2(full.left(), full.top() + top_reserved), full.max);

        let live_remote_count = self.tabs.iter().filter(|t| !t.local && t.connected).count();

        let mut submit_pwd_unlock = false;
        let mut manual_usb_check = false;
        let mut open_rkm_recovery = false;

        // 1. Scrim layer blocking workspace pointer events below the top window drag/controls bar.
        egui::Area::new(egui::Id::unique("vault_locked_workspace_scrim"))
            .order(egui::Order::Middle)
            .fixed_pos(cover_rect.min)
            .show(ctx, |ui| {
                let (bg_rect, _) =
                    ui.allocate_exact_size(cover_rect.size(), egui::Sense::click_and_drag());
                let scrim = if dark {
                    Color32::from_rgba_unmultiplied(11, 15, 23, 244)
                } else {
                    Color32::from_rgba_unmultiplied(243, 245, 249, 244)
                };
                ui.painter().rect_filled(bg_rect, 0.0, scrim);
            });

        // 2. Centered unlock card in Foreground layer.
        let card_w = (full.width() - 40.0).clamp(280.0, 440.0);
        egui::Area::new(egui::Id::unique("vault_locked_workspace_gate"))
            .order(egui::Order::Foreground)
            .anchor(
                egui::Align2::CENTER_CENTER,
                egui::vec2(0.0, top_reserved * 0.4),
            )
            .show(ctx, |ui| {
                egui::Frame::NONE
                    .fill(surface.card_bg)
                    .stroke(egui::Stroke::new(1.5, surface.accent.gamma_multiply(0.65)))
                    .corner_radius(surface.corners.window)
                    .inner_margin(egui::Margin::same(18))
                    .show(ui, |ui| {
                        settings_view::dialog_style(ui, config_snapshot.ui_font_size);
                        ui.set_width(card_w - 36.0);
                        ui.spacing_mut().item_spacing.y = 10.0;

                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 10.0;
                            let (icon_box, _) =
                                ui.allocate_exact_size(egui::vec2(34.0, 34.0), egui::Sense::hover());
                            ui.painter().rect_filled(
                                icon_box,
                                egui::CornerRadius::same(surface.corners.control),
                                surface.pill_active_bg,
                            );
                            let header_icon = match self.encryption.status.mode {
                                ProtectionMode::UsbHiddenVolume => Icon::Usb,
                                _ => Icon::Lock,
                            };
                            composer_icons::image_sized(header_icon, 16.0, surface.accent)
                                .paint_at(
                                    ui,
                                    egui::Rect::from_center_size(
                                        icon_box.center(),
                                        egui::vec2(16.0, 16.0),
                                    ),
                                );
                            ui.vertical(|ui| {
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.label(
                                    RichText::new(tr("数据保险库已锁定"))
                                        .size(config_snapshot.ui_font_size + 3.5)
                                        .strong()
                                        .color(ui.visuals().strong_text_color()),
                                );
                                ui.label(
                                    RichText::new(
                                        "ML-KEM-1024 + AES-256-GCM · Zeroizing RAM Protection",
                                    )
                                    .monospace()
                                    .size((config_snapshot.ui_font_size - 2.0).max(10.0))
                                    .color(ui.visuals().weak_text_color()),
                                );
                            });
                        });

                        if live_remote_count > 0 {
                            let keepalive_msg = if crate::i18n::is_en() {
                                format!(
                                    "{live_remote_count} established SSH connection(s) remain alive in background"
                                )
                            } else {
                                format!(
                                    "后台已保持 {live_remote_count} 个活动远程连接不断线，解锁后立即恢复"
                                )
                            };
                            egui::Frame::NONE
                                .fill(surface.pill_bg)
                                .stroke(surface.subtle_stroke)
                                .corner_radius(surface.corners.control)
                                .inner_margin(egui::Margin::symmetric(10, 6))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.label(
                                        RichText::new(keepalive_msg)
                                            .size((config_snapshot.ui_font_size - 1.5).max(10.5))
                                            .color(surface.accent),
                                    );
                                });
                        }

                        match self.encryption.status.mode {
                            ProtectionMode::UsbHiddenVolume => {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(tr(
                                            "未检测到绑定的 U 盘隐藏钥匙，保险库已自动锁定并擦除内存主密钥。插入原 U 盘后将自动恢复解锁。",
                                        ))
                                        .color(ui.visuals().text_color()),
                                    )
                                    .wrap(),
                                );
                                if !self.encryption.lock_error.is_empty() {
                                    ui.colored_label(
                                        ui.visuals().error_fg_color,
                                        &self.encryption.lock_error,
                                    );
                                }
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing.x = 8.0;
                                    if ui
                                        .add_enabled_ui(!busy, |ui| {
                                            icon_primary_button(
                                                ui,
                                                &config_snapshot,
                                                Icon::Usb,
                                                tr("立即检测 U 盘"),
                                            )
                                        })
                                        .inner
                                        .clicked()
                                    {
                                        manual_usb_check = true;
                                    }
                                    if ui
                                        .add_enabled_ui(!busy, |ui| {
                                            icon_outline_button(
                                                ui,
                                                &config_snapshot,
                                                Icon::HardDriveDownload,
                                                tr("从备份导入密钥..."),
                                            )
                                        })
                                        .inner
                                        .clicked()
                                    {
                                        open_rkm_recovery = true;
                                    }
                                    if busy {
                                        ui.spinner();
                                    }
                                });
                            }
                            _ => {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(tr(
                                            "当前启用主密码保护（绑定 Windows 登录会话 LUID）。请输入主密码解封本机后量子主密钥。",
                                        ))
                                        .color(ui.visuals().text_color()),
                                    )
                                    .wrap(),
                                );
                                if !self.encryption.lock_error.is_empty() {
                                    ui.colored_label(
                                        ui.visuals().error_fg_color,
                                        &self.encryption.lock_error,
                                    );
                                }
                                let mut enter = false;
                                ui.add_enabled_ui(!busy, |ui| {
                                    let mut pwd_in = egui::TextEdit::singleline(
                                        &mut *self.encryption.lock_password,
                                    )
                                    .id_salt("vault_gate_master_pwd")
                                    .password(true)
                                    .hint_text(tr("主密码"))
                                    .char_limit(1024)
                                    .desired_width(f32::INFINITY)
                                    .min_size(egui::vec2(120.0, 32.0))
                                    .show(ui);
                                    pwd_in.state.clear_undoer();
                                    if std::mem::take(&mut self.encryption.lock_needs_focus)
                                        && !emit_screenshot
                                    {
                                        pwd_in.response.request_focus();
                                    }
                                    if pwd_in.response.lost_focus()
                                        && ui.input(|i| i.key_pressed(egui::Key::Enter))
                                        && !self.encryption.lock_password.is_empty()
                                    {
                                        enter = true;
                                    }
                                    settings_view::password_length(
                                        ui,
                                        &self.encryption.lock_password,
                                    );
                                });

                                let can_unlock =
                                    !busy && !self.encryption.lock_password.is_empty();
                                ui.horizontal_wrapped(|ui| {
                                    ui.spacing_mut().item_spacing.x = 8.0;
                                    if ui
                                        .add_enabled_ui(can_unlock, |ui| {
                                            icon_primary_button(
                                                ui,
                                                &config_snapshot,
                                                Icon::KeyRound,
                                                tr("解锁保险库"),
                                            )
                                        })
                                        .inner
                                        .clicked()
                                        || (can_unlock && enter)
                                    {
                                        submit_pwd_unlock = true;
                                    }
                                    if ui
                                        .add_enabled_ui(!busy, |ui| {
                                            icon_outline_button(
                                                ui,
                                                &config_snapshot,
                                                Icon::HardDriveDownload,
                                                tr("从备份导入密钥..."),
                                            )
                                        })
                                        .inner
                                        .clicked()
                                    {
                                        open_rkm_recovery = true;
                                    }
                                    if busy {
                                        ui.spinner();
                                        ui.weak(tr("正在验证并解封主密钥…"));
                                    }
                                });
                            }
                        }
                    });
            });

        if submit_pwd_unlock {
            self.encryption.lock_error.clear();
            let password = self.encryption.lock_password.clone();
            self.encryption.lock_password.zeroize();
            let _ = self.submit(
                Action::UnlockVaultWithPassword { password },
                Pending::VaultUnlockGate,
            );
        } else if manual_usb_check {
            self.encryption.lock_error.clear();
            let _ = self.submit(Action::UnlockVaultWithUsb, Pending::VaultUnlockGate);
        } else if open_rkm_recovery {
            self.encryption.import_modal = Some(ImportRkmModal::default());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collect_texts(output: &egui::FullOutput) -> Vec<String> {
        fn walk(shape: &egui::Shape, acc: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(t) => acc.push(t.galley.job.text.clone()),
                egui::Shape::Vec(list) => {
                    for s in list {
                        walk(s, acc);
                    }
                }
                _ => {}
            }
        }
        let mut out = Vec::new();
        for clipped in &output.shapes {
            walk(&clipped.shape, &mut out);
        }
        out
    }

    #[test]
    fn encryption_settings_renders_all_three_cards_in_dark_light_and_narrow_viewport() {
        use eframe::App as _;
        let root =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/encryption-ui-tests");
        std::fs::create_dir_all(&root).unwrap();
        let temp = tempfile::tempdir_in(root).unwrap();
        let ctx = egui::Context::default();
        crate::install_fonts(&ctx, rshell_core::config::UiFont::System);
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
        app.settings = true;
        app.settings_page = settings_view::SettingsPage::Encryption;

        for (light, size) in [(false, [1180.0, 780.0]), (true, [800.0, 520.0])] {
            app.config.light_theme = light;
            ctx.set_theme(if light {
                egui::ThemePreference::Light
            } else {
                egui::ThemePreference::Dark
            });
            let mut frame = eframe::Frame::_new_kittest();
            let render = |app: &mut App, frame: &mut eframe::Frame| {
                let mut out = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(size[0], size[1]),
                        )),
                        focused: true,
                        ..Default::default()
                    },
                    |ui| app.ui(ui, frame),
                );
                out.textures_delta.clear();
                out
            };
            render(&mut app, &mut frame);
            let out = render(&mut app, &mut frame);
            let texts = collect_texts(&out);
            for expected in [
                "设置 · 数据加密与解锁方式",
                "导出密钥到其他电脑...",
                "从备份导入密钥...",
                "当前启用",
                "① 系统默认保护（Windows DPAPI）",
                "② 主密码加密（锁屏 / 注销 / 重启后需验证主密码）",
                "③ U 盘隐藏分区加密（插入 U 盘才能读 · 拔出即锁）",
            ] {
                assert!(
                    texts.iter().any(|t| t.contains(expected)),
                    "missing '{expected}' in light={light}, size={size:?}; texts={texts:?}"
                );
            }
            // Verify zero horizontal overflow past the viewport width (even at 800x520).
            for clipped in &out.shapes {
                if let Some(ts) =
                    crate::composer_icons::find_text(&clipped.shape, "导出密钥到其他电脑...")
                        .or_else(|| {
                            crate::composer_icons::find_text(&clipped.shape, "从备份导入密钥...")
                        })
                        .or_else(|| crate::composer_icons::find_text(&clipped.shape, "当前启用"))
                {
                    let bounds = ts.visual_bounding_rect();
                    assert!(
                        bounds.right() <= size[0] - 8.0,
                        "text '{}' overflowed viewport width {}: {:?}",
                        ts.galley.job.text,
                        size[0],
                        bounds
                    );
                }
            }
        }
    }

    #[test]
    fn usb_unplug_lock_wipes_secret_drafts_and_keeps_live_ssh_tabs_open() {
        use eframe::App as _;
        let root =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/encryption-ui-tests");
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

        // Simulate a connected remote SSH tab and an open credential draft in memory.
        let mut ssh_tab = App::make_tab(Profile {
            name: "prod-ssh".into(),
            host: "10.0.0.12".into(),
            ..Default::default()
        });
        ssh_tab.connected = true;
        ssh_tab.local = false;
        app.tabs.push(ssh_tab);
        app.active = app.tabs.len() - 1;

        let mut editor = Editor::new(Profile::default());
        editor.secret = "sensitive-draft-password".into();
        app.editor = Some(editor);

        let locked_status = VaultStatus {
            initialized: true,
            unlocked: false,
            mode: ProtectionMode::UsbHiddenVolume,
            key_id: Some(Uuid::new_v4()),
            key_fingerprint: "a1b2c3d4e5f60718".into(),
            usb_slot_id: Some(Uuid::new_v4()),
            usb_key_present: false,
            master_key_path: temp.path().join("pqc_master.key"),
        };
        app.handle_vault_usb_polled(&ctx, UsbPollOutcome::LockedOnUnplug(locked_status.clone()));

        assert!(app.encryption.is_locked());
        assert!(
            app.editor.is_none(),
            "cached secret editor must be wiped on lock"
        );
        assert!(
            app.tabs[app.active].connected,
            "established SSH tab must remain connected while locked"
        );

        let mut frame = eframe::Frame::_new_kittest();
        let mut run_pass = |events| {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(960.0, 640.0),
                    )),
                    events,
                    focused: true,
                    ..Default::default()
                },
                |ui| app.ui(ui, &mut frame),
            );
            out.textures_delta.clear();
            out
        };
        run_pass(vec![]);
        let out = run_pass(vec![egui::Event::Text("blocked-while-locked".into())]);
        let texts = collect_texts(&out);
        assert!(texts.iter().any(|t| t.contains("数据保险库已锁定")));
        assert!(
            !app.tabs[app.active]
                .test_sent
                .iter()
                .any(|cmd| matches!(cmd, ssh::Command::Input(_))),
            "terminal keyboard input must be blocked while vault lock overlay is active"
        );

        // Simulate plugging the matching USB key back in -> auto-unlocks and restores view!
        let mut unlocked_status = locked_status;
        unlocked_status.unlocked = true;
        unlocked_status.usb_key_present = true;
        app.handle_vault_usb_polled(&ctx, UsbPollOutcome::UnlockedOnInsert(unlocked_status));
        assert!(!app.encryption.is_locked());
    }

    #[test]
    fn master_password_modal_masks_secrets_and_validates_mismatch_and_length() {
        use eframe::App as _;
        let root =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/encryption-ui-tests");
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
        let mut modal = MasterPasswordModal::new(PasswordModalKind::EnableMasterPassword);
        modal.new_password = Zeroizing::new("TopSecret#123".into());
        modal.confirm_password = Zeroizing::new("Different#4567".into());
        app.encryption.password_modal = Some(modal);

        let mut frame = eframe::Frame::_new_kittest();
        let mut render = || {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 520.0),
                    )),
                    focused: true,
                    ..Default::default()
                },
                |ui| app.ui(ui, &mut frame),
            );
            out.textures_delta.clear();
            out
        };
        render();
        let out = render();
        let texts = collect_texts(&out);
        assert!(texts.iter().any(|t| t.contains("两次输入的主密码不同")));
        assert!(texts.iter().any(|t| t.contains("已输入 13 位")));
        assert!(texts.iter().any(|t| t.contains("已输入 14 位")));
        assert!(
            texts
                .iter()
                .all(|t| !t.contains("TopSecret") && !t.contains("Different")),
            "plaintext password must never appear in rendered shapes"
        );
    }

    #[cfg(windows)]
    #[test]
    fn win_l_session_lock_wipes_mode2_vault_and_ui_drafts_while_keeping_ssh_alive() {
        use eframe::App as _;
        let root =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/encryption-ui-tests");
        std::fs::create_dir_all(&root).unwrap();
        let temp = tempfile::tempdir_in(root).unwrap();
        let vault = Vault::for_dir(temp.path());
        vault.ensure_initialized().unwrap();
        vault
            .switch_to_master_password("WinLockMaster#2026", None)
            .unwrap();
        assert!(vault.is_unlocked());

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
        app.encryption.status = vault.status();
        app.encryption.status_loaded = true;
        assert!(!app.encryption.is_locked());

        let mut ssh_tab = App::make_tab(Profile {
            name: "prod-ssh-winl".into(),
            host: "10.0.0.99".into(),
            ..Default::default()
        });
        ssh_tab.connected = true;
        ssh_tab.local = false;
        app.tabs.push(ssh_tab);
        app.active = app.tabs.len() - 1;

        let mut editor = Editor::new(Profile::default());
        editor.secret = "cached-secret-before-win-l".into();
        app.editor = Some(editor);

        // Simulate Windows WM_WTSSESSION_CHANGE (WTS_SESSION_LOCK) fired on Win + L.
        Vault::handle_windows_session_lock_event();
        assert!(!vault.is_unlocked());

        let mut frame = eframe::Frame::_new_kittest();
        let mut run_pass = |events| {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(960.0, 640.0),
                    )),
                    events,
                    focused: true,
                    ..Default::default()
                },
                |ui| app.ui(ui, &mut frame),
            );
            out.textures_delta.clear();
            out
        };
        run_pass(vec![]);
        let out = run_pass(vec![egui::Event::Text("blocked-after-win-l".into())]);

        assert!(app.encryption.is_locked());
        assert!(
            app.editor.is_none(),
            "open secret draft must be wiped immediately on Win+L session lock"
        );
        assert!(
            app.tabs[app.active].connected,
            "established SSH connection must remain alive across Win+L lock"
        );
        let texts = collect_texts(&out);
        assert!(texts.iter().any(|t| t.contains("数据保险库已锁定")));
        assert!(texts.iter().any(|t| t.contains("解锁保险库")));
        assert!(
            !app.tabs[app.active]
                .test_sent
                .iter()
                .any(|cmd| matches!(cmd, ssh::Command::Input(_))),
            "terminal keyboard input must be blocked while Win+L lock overlay is active"
        );
    }
}
