use super::*;
use rshell_core::user_keys::{self, KeyInfo};

type KeyResult = Result<Vec<KeyInfo>, String>;

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum CreateKeyMode {
    #[default]
    Generate,
    Import,
}

#[derive(Default)]
pub(super) struct KeyManager {
    pub open: bool,
    pub hosts_open: bool,
    selected_host: Option<(String, u16)>,
    pub(super) items: Vec<KeyInfo>,
    pub(super) loaded: bool,
    pub(super) refresh_requested: bool,
    selected: Option<PathBuf>,
    pub(super) task: Option<std::sync::mpsc::Receiver<KeyResult>>,
    name: String,
    rsa: bool,
    bits: usize,
    password: Zeroizing<String>,
    password_confirm: Zeroizing<String>,
    keep_import_password: bool,
    export_current_password: Zeroizing<String>,
    export_password: Zeroizing<String>,
    current_password: Zeroizing<String>,
    new_password: Zeroizing<String>,
    new_password_confirm: Zeroizing<String>,
    pub(super) notice: String,
    create_open: bool,
    create_mode: CreateKeyMode,
    export_private: bool,
    change_password: bool,
    delete: bool,
    properties: bool,
}

impl KeyManager {
    pub(super) fn wipe_secrets(&mut self) {
        self.password.zeroize();
        self.password_confirm.zeroize();
        self.export_current_password.zeroize();
        self.export_password.zeroize();
        self.current_password.zeroize();
        self.new_password.zeroize();
        self.new_password_confirm.zeroize();
        self.create_open = false;
        self.export_private = false;
        self.change_password = false;
        self.items.clear();
        self.loaded = false;
    }
}

impl App {
    fn key_task(
        &mut self,
        ctx: egui::Context,
        action: impl FnOnce(PathBuf) -> anyhow::Result<()> + Send + 'static,
    ) {
        if self.keys.task.is_some() {
            return;
        }
        let directory = self.path.parent().unwrap().join("user-keys");
        let (tx, rx) = std::sync::mpsc::channel();
        self.keys.task = Some(rx);
        self.keys.loaded = true;
        self.keys.refresh_requested = false;
        self.keys.notice = "正在处理…".into();
        std::thread::spawn(move || {
            let result = action(directory.clone())
                .and_then(|()| user_keys::list(&directory))
                .map_err(|e| format!("{e:#}"));
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }

    pub(super) fn refresh_user_keys(&mut self, ctx: egui::Context) {
        self.key_task(ctx, |_| Ok(()));
    }

    pub(super) fn draw_key_managers(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.keys.task {
            match rx.try_recv() {
                Ok(result) => {
                    self.keys.task = None;
                    match result {
                        Ok(items) => {
                            if !items
                                .iter()
                                .any(|item| Some(&item.path) == self.keys.selected.as_ref())
                            {
                                self.keys.selected = None;
                                self.keys.properties = false;
                                self.keys.export_private = false;
                                self.keys.export_current_password.zeroize();
                                self.keys.export_password.zeroize();
                                self.keys.change_password = false;
                                self.keys.current_password.zeroize();
                                self.keys.new_password.zeroize();
                                self.keys.new_password_confirm.zeroize();
                                self.keys.delete = false;
                            }
                            self.keys.items = items;
                            self.keys.notice = "操作完成".into();
                        }
                        Err(error) => self.keys.notice = error,
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.keys.task = None;
                    self.keys.notice = "后台密钥操作中断，请刷新检查结果".into();
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        if self.smoke && std::env::args().any(|a| a == "--smoke-user-keys") {
            self.keys.open = true;
            if !self.keys.loaded {
                self.keys.items = [
                    (
                        "work-ed25519",
                        "ssh-ed25519",
                        256,
                        "SHA256:demo-work-key",
                        true,
                    ),
                    (
                        "backup-rsa",
                        "ssh-rsa",
                        3072,
                        "SHA256:demo-backup-key",
                        false,
                    ),
                ]
                .into_iter()
                .map(|(name, algorithm, bits, fingerprint, encrypted)| KeyInfo {
                    path: PathBuf::from(format!("demo/{name}.rkey")),
                    name: name.into(),
                    algorithm: algorithm.into(),
                    bits,
                    fingerprint: fingerprint.into(),
                    public_key: String::new(),
                    encrypted,
                })
                .collect();
                self.keys.loaded = true;
            }
        }
        if self.smoke && std::env::args().any(|a| a == "--smoke-host-keys") {
            self.keys.hosts_open = true;
        }
        let config_snapshot = self.config.clone();
        let dark = !config_snapshot.light_theme;
        if self.keys.hosts_open {
            let mut open = true;
            let window = egui::Window::new(tr("主机密钥管理器"))
                .frame(settings_view::modern_window_frame(ctx, &config_snapshot))
                .open(&mut open)
                .collapsible(false)
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .default_width(760.0)
                .min_width(500.0)
                .max_width((ctx.content_rect().width() - 40.0).max(300.0))
                .show(ctx, |ui| {
                    settings_view::dialog_style(ui, config_snapshot.ui_font_size);
                    self.draw_host_keys(ui);
                });
            self.keys.hosts_open =
                open && (self.host_editor.is_some() || !settings_view::outside_press(&window));
        }
        if !self.keys.open {
            return;
        }
        let mut open = true;
        let window = egui::Window::new(tr("用户密钥管理器"))
            .open(&mut open)
            .collapsible(false)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .frame(settings_view::modern_window_frame(ctx, &config_snapshot))
            .default_size([740.0, 440.0])
            .min_width(500.0)
            .max_width((ctx.content_rect().width() - 40.0).max(500.0))
            .max_height((ctx.content_rect().height() - 40.0).max(360.0))
            .vscroll(true)
            .show(ctx, |ui| {
                settings_view::dialog_style(ui, config_snapshot.ui_font_size);
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                let idle = self.keys.task.is_none();
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.strong(tr("已保存的用户密钥"));
                            ui.weak(if crate::i18n::is_en() {
                                format!("{} entries", self.keys.items.len())
                            } else {
                                format!("{} 条记录", self.keys.items.len())
                            });
                        });
                        ui.weak(tr("私钥由当前系统用户加密保护，名称同时用作公钥注释"));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.add_enabled_ui(idle, |ui| {
                            let primary = settings_view::primary_button(
                                &config_snapshot,
                                dark,
                                tr("新建密钥"),
                            );
                            if ui.add(primary).clicked() {
                                self.keys.create_open = true;
                                self.keys.create_mode = CreateKeyMode::Generate;
                                self.keys.password.zeroize();
                                self.keys.password_confirm.zeroize();
                                self.keys.keep_import_password = true;
                            }
                            if ui.button(tr("刷新")).clicked() {
                                self.refresh_user_keys(ctx.clone());
                            }
                        });
                    });
                });
                settings_view::settings_card(ui, &config_snapshot, |ui| {
                    let width = ui.available_width();
                    egui_extras::TableBuilder::new(ui)
                        .id_salt("user_key_list")
                        .striped(true)
                        .sense(egui::Sense::click())
                        .column(
                            egui_extras::Column::initial((width * 0.24).clamp(112.0, 196.0))
                                .clip(true),
                        )
                        .column(egui_extras::Column::initial(104.0).clip(true))
                        .column(egui_extras::Column::exact(74.0))
                        .column(egui_extras::Column::exact(68.0))
                        .column(egui_extras::Column::remainder().at_least(80.0).clip(true))
                        .min_scrolled_height(0.0)
                        .max_scroll_height(260.0)
                        .header(28.0, |mut row| {
                            row.col(|ui| {
                                ui.strong(tr("名称 / 注释"));
                            });
                            row.col(|ui| {
                                ui.strong(tr("类型"));
                            });
                            row.col(|ui| {
                                ui.strong(tr("长度（位）"));
                            });
                            row.col(|ui| {
                                ui.strong(tr("口令"));
                            });
                            row.col(|ui| {
                                ui.strong(tr("SHA-256 指纹"));
                            });
                        })
                        .body(|mut body| {
                            for item in &self.keys.items {
                                body.row(30.0, |mut row| {
                                    row.set_selected(
                                        self.keys.selected.as_ref() == Some(&item.path),
                                    );
                                    row.col(|ui| {
                                        ui.add(
                                            egui::Label::new(&item.name)
                                                .truncate()
                                                .selectable(false),
                                        );
                                    });
                                    row.col(|ui| {
                                        ui.add(egui::Label::new(&item.algorithm).selectable(false));
                                    });
                                    row.col(|ui| {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(if item.bits == 0 {
                                                    "—".into()
                                                } else {
                                                    item.bits.to_string()
                                                })
                                                .monospace(),
                                            )
                                            .selectable(false),
                                        );
                                    });
                                    row.col(|ui| {
                                        ui.add(
                                            egui::Label::new(if item.encrypted {
                                                tr("已加密")
                                            } else {
                                                tr("无")
                                            })
                                            .selectable(false),
                                        );
                                    });
                                    row.col(|ui| {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(&item.fingerprint).monospace(),
                                            )
                                            .truncate()
                                            .selectable(false),
                                        )
                                        .on_hover_text(&item.fingerprint);
                                    });
                                    if row.response().on_hover_text(&item.fingerprint).clicked() {
                                        self.keys.selected = Some(item.path.clone());
                                        self.keys.delete = false;
                                        self.keys.export_private = false;
                                        self.keys.export_current_password.zeroize();
                                        self.keys.export_password.zeroize();
                                        self.keys.change_password = false;
                                        self.keys.current_password.zeroize();
                                        self.keys.new_password.zeroize();
                                        self.keys.new_password_confirm.zeroize();
                                        self.keys.properties = false;
                                    }
                                });
                            }
                        });
                    if self.keys.items.is_empty() {
                        ui.weak(tr("暂无用户密钥。点击右上角“新建密钥”生成或导入"));
                    }
                });
                let selected = self
                    .keys
                    .items
                    .iter()
                    .find(|k| Some(&k.path) == self.keys.selected.as_ref())
                    .cloned();
                ui.add_enabled_ui(idle, |ui| {
                    ui.separator();
                    ui.horizontal_wrapped(|ui| {
                        let has_selection = selected.is_some();
                        if ui
                            .add_enabled(has_selection, egui::Button::new(tr("属性")))
                            .clicked()
                        {
                            self.keys.properties = !self.keys.properties;
                        }
                        if ui
                            .add_enabled(has_selection, egui::Button::new(tr("复制公钥")))
                            .clicked()
                            && let Some(item) = &selected
                        {
                            ui.ctx().copy_text(item.public_key.clone());
                            self.keys.notice = tr("已复制公钥到剪贴板").into();
                        }
                        if ui
                            .add_enabled(has_selection, egui::Button::new(tr("导出公钥…")))
                            .clicked()
                            && let Some(item) = &selected
                        {
                            let public = item.public_key.clone();
                            self.key_task(ctx.clone(), move |_| {
                                if let Some(path) = rfd::FileDialog::new()
                                    .set_file_name("id_rshell.pub")
                                    .save_file()
                                {
                                    use std::io::Write;
                                    let mut file = std::fs::OpenOptions::new()
                                        .write(true)
                                        .create_new(true)
                                        .open(path)?;
                                    writeln!(file, "{public}")?;
                                }
                                Ok(())
                            });
                        }
                        if ui
                            .add_enabled(has_selection, egui::Button::new(tr("导出私钥…")))
                            .clicked()
                        {
                            self.keys.export_private = true;
                            self.keys.export_current_password.zeroize();
                            self.keys.export_password.zeroize();
                        }
                        let pass_label = if selected.as_ref().is_some_and(|item| item.encrypted) {
                            tr("修改密码…")
                        } else {
                            tr("设置密码…")
                        };
                        if ui
                            .add_enabled(has_selection, egui::Button::new(pass_label))
                            .clicked()
                        {
                            self.keys.change_password = true;
                            self.keys.current_password.zeroize();
                            self.keys.new_password.zeroize();
                            self.keys.new_password_confirm.zeroize();
                        }
                        ui.add_enabled_ui(has_selection, |ui| {
                            ui.menu_button(tr("用于 SSH 会话…"), |ui| {
                                if let Some(item) = &selected {
                                    for profile in self
                                        .config
                                        .profiles
                                        .clone()
                                        .into_iter()
                                        .filter(|p| p.protocol == Protocol::Ssh)
                                    {
                                        if ui.button(&profile.name).clicked() {
                                            let mut editor = Editor::new(profile);
                                            editor.profile.auth = AuthMethod::PrivateKey;
                                            editor.profile.key_path =
                                                item.path.to_string_lossy().into_owned();
                                            editor.profile.remember_secret = false;
                                            editor.focus_secret = item.encrypted;
                                            self.editor = Some(editor);
                                            self.keys.open = false;
                                            ui.close();
                                        }
                                    }
                                    ui.weak(tr("选择后在会话属性中检查并保存；如密钥已设密码，请填写私钥口令。"));
                                }
                            });
                        });
                        let delete_text = if has_selection {
                            RichText::new(tr("删除…")).color(ui.visuals().error_fg_color)
                        } else {
                            RichText::new(tr("删除…"))
                        };
                        if ui
                            .add_enabled(has_selection, egui::Button::new(delete_text))
                            .clicked()
                        {
                            self.keys.delete = true;
                        }
                    });
                    if let Some(item) = &selected
                        && self.keys.properties
                    {
                        settings_view::settings_card(ui, &config_snapshot, |ui| {
                            ui.label(format!("{}{}", tr("名称 / 注释："), item.name));
                            ui.label(format!(
                                "{}{}",
                                tr("口令保护："),
                                if item.encrypted {
                                    tr("已设置密码（使用时需输入口令）")
                                } else {
                                    tr("未设置")
                                }
                            ));
                            ui.monospace(&item.fingerprint);
                            ui.label(item.path.display().to_string());
                            ui.add(egui::Label::new(&item.public_key).wrap());
                        });
                    }
                });
                if !self.keys.notice.is_empty() {
                    ui.weak(tr(&self.keys.notice));
                }
            });
        if self.keys.task.is_none()
            && !self.keys.create_open
            && !self.keys.export_private
            && !self.keys.change_password
            && !self.keys.delete
            && settings_view::outside_press(&window)
        {
            open = false;
        }
        if self.keys.create_open {
            self.draw_create_key_modal(ctx);
        }
        if self.keys.export_private {
            self.draw_export_private_modal(ctx);
        }
        if self.keys.change_password {
            self.draw_change_password_modal(ctx);
        }
        if self.keys.delete {
            let selected = self
                .keys
                .items
                .iter()
                .find(|item| Some(&item.path) == self.keys.selected.as_ref())
                .cloned();
            if let Some(item) = selected {
                let mut delete = false;
                let response = egui::Modal::new(egui::Id::unique("delete_user_key"))
                    .frame(settings_view::modern_window_frame(ctx, &config_snapshot))
                    .show(ctx, |ui| {
                        settings_view::dialog_style(ui, config_snapshot.ui_font_size);
                        ui.set_width(400.0);
                        ui.heading(tr("删除用户密钥？"));
                        ui.strong(&item.name);
                        ui.label(tr(
                            "删除后无法恢复。引用此密钥的会话在下次认证时将无法使用。",
                        ));
                        ui.separator();
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let danger = egui::Button::new(
                                RichText::new(tr("删除密钥"))
                                    .strong()
                                    .color(ui.visuals().error_fg_color),
                            );
                            if ui.add(danger).clicked() {
                                delete = true;
                            }
                            ui.button(tr("取消")).clicked()
                        })
                        .inner
                    });
                if delete {
                    let path = item.path;
                    self.key_task(ctx.clone(), move |_| {
                        std::fs::remove_file(path)?;
                        Ok(())
                    });
                }
                if delete || response.inner || response.should_close() {
                    self.keys.delete = false;
                }
            } else {
                self.keys.delete = false;
            }
        }
        self.keys.open &= open;
        if !self.keys.open {
            self.keys.create_open = false;
            self.keys.export_private = false;
            self.keys.change_password = false;
            self.keys.delete = false;
            self.keys.password.zeroize();
            self.keys.password_confirm.zeroize();
            self.keys.export_current_password.zeroize();
            self.keys.export_password.zeroize();
            self.keys.current_password.zeroize();
            self.keys.new_password.zeroize();
            self.keys.new_password_confirm.zeroize();
        }
    }

    fn draw_create_key_modal(&mut self, ctx: &egui::Context) {
        let idle = self.keys.task.is_none();
        let mut close = false;
        let mut submit_generate = false;
        let mut submit_import = false;
        let config_snapshot = self.config.clone();
        let dark = !config_snapshot.light_theme;
        let response = egui::Modal::new(egui::Id::unique("create_user_key"))
            .frame(settings_view::modern_window_frame(ctx, &config_snapshot))
            .show(ctx, |ui| {
                settings_view::dialog_style(ui, config_snapshot.ui_font_size);
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                ui.set_width(460.0);
                ui.heading(tr("新建用户密钥"));
                if let Some(next_mode) = settings_view::segmented_pills(
                    ui,
                    &config_snapshot,
                    "create_user_key_mode",
                    self.keys.create_mode,
                    &[
                        (CreateKeyMode::Generate, tr("生成新密钥")),
                        (CreateKeyMode::Import, tr("导入私钥")),
                    ],
                ) {
                    self.keys.create_mode = next_mode;
                }
                let name_ready = !self.keys.name.trim().is_empty();
                match self.keys.create_mode {
                    CreateKeyMode::Generate => {
                        settings_view::settings_card(ui, &config_snapshot, |ui| {
                            egui::Grid::new("create_key_generate_fields")
                                .num_columns(2)
                                .spacing([14.0, 8.0])
                                .show(ui, |ui| {
                                    ui.label(tr("名称 / 注释"));
                                    ui.add(
                                        egui::TextEdit::singleline(&mut self.keys.name)
                                            .hint_text(tr("例如：work-ed25519"))
                                            .desired_width(290.0),
                                    );
                                    ui.end_row();
                                    ui.label(tr("密钥类型"));
                                    ui.horizontal(|ui| {
                                        if let Some(next_rsa) = settings_view::segmented_pills(
                                            ui,
                                            &config_snapshot,
                                            "create_key_algorithm",
                                            self.keys.rsa,
                                            &[(false, "Ed25519"), (true, "RSA")],
                                        ) {
                                            self.keys.rsa = next_rsa;
                                        }
                                        if self.keys.rsa {
                                            if self.keys.bits == 0 {
                                                self.keys.bits = 3072;
                                            }
                                            egui::ComboBox::from_id_salt("rsa_bits")
                                                .selected_text(format!(
                                                    "{} {}",
                                                    self.keys.bits,
                                                    tr("位")
                                                ))
                                                .show_ui(ui, |ui| {
                                                    for bits in [2048, 3072, 4096] {
                                                        ui.selectable_value(
                                                            &mut self.keys.bits,
                                                            bits,
                                                            format!("{bits} {}", tr("位")),
                                                        );
                                                    }
                                                });
                                        }
                                    });
                                    ui.end_row();
                                    ui.label(tr("密钥密码"));
                                    ui.add(
                                        egui::TextEdit::singleline(&mut *self.keys.password)
                                            .password(true)
                                            .hint_text(tr("可选：留空表示不设置密码"))
                                            .desired_width(290.0),
                                    );
                                    ui.end_row();
                                    settings_view::password_length_row(ui, &self.keys.password);
                                    ui.label(tr("确认密码"));
                                    ui.add(
                                        egui::TextEdit::singleline(
                                            &mut *self.keys.password_confirm,
                                        )
                                        .password(true)
                                        .hint_text(tr("再次输入密钥密码"))
                                        .desired_width(290.0),
                                    );
                                    ui.end_row();
                                    settings_view::password_length_row(ui, &self.keys.password_confirm);
                                });
                            let password_mismatch =
                                *self.keys.password != *self.keys.password_confirm;
                            if password_mismatch {
                                ui.colored_label(
                                    ui.visuals().error_fg_color,
                                    tr("两次输入的密码不一致"),
                                );
                            } else {
                                ui.weak(tr(
                                    "生成后私钥将由当前系统用户加密保存；如设置了密钥密码，使用时还需输入该口令。",
                                ));
                            }
                        });
                        let password_mismatch =
                            *self.keys.password != *self.keys.password_confirm;
                        ui.separator();
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let primary = settings_view::primary_button(
                                &config_snapshot,
                                dark,
                                tr("生成"),
                            );
                            if ui
                                .add_enabled(idle && name_ready && !password_mismatch, primary)
                                .clicked()
                            {
                                submit_generate = true;
                            }
                            if ui.button(tr("取消")).clicked() {
                                close = true;
                            }
                        });
                    }
                    CreateKeyMode::Import => {
                        settings_view::settings_card(ui, &config_snapshot, |ui| {
                            egui::Grid::new("create_key_import_fields")
                                .num_columns(2)
                                .spacing([14.0, 8.0])
                                .show(ui, |ui| {
                                    ui.label(tr("名称 / 注释"));
                                    ui.add(
                                        egui::TextEdit::singleline(&mut self.keys.name)
                                            .hint_text(tr("例如：prod-bastion"))
                                            .desired_width(290.0),
                                    );
                                    ui.end_row();
                                    ui.label(tr("私钥口令"));
                                    ui.add(
                                        egui::TextEdit::singleline(&mut *self.keys.password)
                                            .password(true)
                                            .hint_text(tr("无口令可留空"))
                                            .desired_width(290.0),
                                    );
                                    ui.end_row();
                                    settings_view::password_length_row(ui, &self.keys.password);
                                });
                            if !self.keys.password.is_empty() {
                                ui.checkbox(
                                    &mut self.keys.keep_import_password,
                                    tr("导入后保留该口令（使用该密钥时需输入口令）"),
                                );
                            }
                            ui.weak(tr(
                                "支持 OpenSSH / PEM 格式私钥，导入后将由当前系统用户加密保存。",
                            ));
                        });
                        ui.separator();
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let primary = settings_view::primary_button(
                                &config_snapshot,
                                dark,
                                tr("选择文件并导入…"),
                            );
                            if ui.add_enabled(idle && name_ready, primary).clicked() {
                                submit_import = true;
                            }
                            if ui.button(tr("取消")).clicked() {
                                close = true;
                            }
                        });
                    }
                }
            });
        if submit_generate {
            let name = std::mem::take(&mut self.keys.name);
            let bits = self.keys.rsa.then_some(self.keys.bits);
            let password = std::mem::take(&mut self.keys.password);
            self.keys.password_confirm.zeroize();
            self.keys.create_open = false;
            self.key_task(ctx.clone(), move |dir| {
                let save_pass = (!password.is_empty()).then_some(password.as_str());
                user_keys::save_with_password(
                    &dir,
                    &user_keys::generate(&name, bits)?,
                    &name,
                    save_pass,
                )?;
                Ok(())
            });
        } else if submit_import {
            let name = std::mem::take(&mut self.keys.name);
            let password = std::mem::take(&mut self.keys.password);
            let keep_password = self.keys.keep_import_password;
            self.keys.password_confirm.zeroize();
            self.keys.create_open = false;
            self.key_task(ctx.clone(), move |dir| {
                if let Some(path) = rfd::FileDialog::new()
                    .set_title("导入 SSH 私钥")
                    .pick_file()
                {
                    let pass = (!password.is_empty()).then_some(password.as_str());
                    let key = user_keys::load(path, pass)?;
                    let save_pass = if keep_password { pass } else { None };
                    user_keys::save_with_password(&dir, &key, &name, save_pass)?;
                }
                Ok(())
            });
        } else if close || response.should_close() {
            self.keys.create_open = false;
            self.keys.password.zeroize();
            self.keys.password_confirm.zeroize();
        }
    }

    fn draw_change_password_modal(&mut self, ctx: &egui::Context) {
        let selected = self
            .keys
            .items
            .iter()
            .find(|item| Some(&item.path) == self.keys.selected.as_ref())
            .cloned();
        let Some(item) = selected else {
            self.keys.change_password = false;
            self.keys.current_password.zeroize();
            self.keys.new_password.zeroize();
            self.keys.new_password_confirm.zeroize();
            return;
        };
        let idle = self.keys.task.is_none();
        let mut close = false;
        let mut submit = false;
        let config_snapshot = self.config.clone();
        let dark = !config_snapshot.light_theme;
        let response = egui::Modal::new(egui::Id::unique("change_key_password"))
            .frame(settings_view::modern_window_frame(ctx, &config_snapshot))
            .show(ctx, |ui| {
                settings_view::dialog_style(ui, config_snapshot.ui_font_size);
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                ui.set_width(440.0);
                ui.heading(if item.encrypted {
                    tr("修改密钥密码")
                } else {
                    tr("设置密钥密码")
                });
                ui.weak(if crate::i18n::is_en() {
                    format!("Key: {} ({})", item.name, item.algorithm)
                } else {
                    format!("密钥：{}（{}）", item.name, item.algorithm)
                });
                settings_view::settings_card(ui, &config_snapshot, |ui| {
                    egui::Grid::new("change_key_password_fields")
                        .num_columns(2)
                        .spacing([14.0, 8.0])
                        .show(ui, |ui| {
                            if item.encrypted {
                                ui.label(tr("当前密码"));
                                ui.add(
                                    egui::TextEdit::singleline(&mut *self.keys.current_password)
                                        .password(true)
                                        .hint_text(tr("必填：输入当前密钥密码"))
                                        .desired_width(270.0),
                                );
                                ui.end_row();
                                settings_view::password_length_row(ui, &self.keys.current_password);
                            }
                            ui.label(tr("新密码"));
                            ui.add(
                                egui::TextEdit::singleline(&mut *self.keys.new_password)
                                    .password(true)
                                    .hint_text(if item.encrypted {
                                        tr("留空可移除密钥密码")
                                    } else {
                                        tr("输入新的密钥密码")
                                    })
                                    .desired_width(270.0),
                            );
                            ui.end_row();
                            settings_view::password_length_row(ui, &self.keys.new_password);
                            ui.label(tr("确认新密码"));
                            ui.add(
                                egui::TextEdit::singleline(&mut *self.keys.new_password_confirm)
                                    .password(true)
                                    .hint_text(tr("再次输入新密码"))
                                    .desired_width(270.0),
                            );
                            ui.end_row();
                            settings_view::password_length_row(ui, &self.keys.new_password_confirm);
                        });
                });
                let mismatch = *self.keys.new_password != *self.keys.new_password_confirm;
                let ready = (!item.encrypted || !self.keys.current_password.is_empty())
                    && (item.encrypted || !self.keys.new_password.is_empty())
                    && !mismatch;
                if mismatch {
                    ui.colored_label(ui.visuals().error_fg_color, tr("两次输入的新密码不一致"));
                } else if item.encrypted {
                    ui.weak(tr("留空新密码将移除密钥口令，保留当前系统用户加密保护。"));
                } else {
                    ui.weak(tr(
                        "设置后，使用该密钥连接 SSH 或导出私钥时都需要输入该密码。",
                    ));
                }
                ui.separator();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let primary = settings_view::primary_button(&config_snapshot, dark, tr("保存"));
                    if ui.add_enabled(idle && ready, primary).clicked() {
                        submit = true;
                    }
                    if ui.button(tr("取消")).clicked() {
                        close = true;
                    }
                });
            });
        if submit {
            let path = item.path;
            let current = std::mem::take(&mut self.keys.current_password);
            let new_pass = std::mem::take(&mut self.keys.new_password);
            self.keys.new_password_confirm.zeroize();
            self.keys.change_password = false;
            self.key_task(ctx.clone(), move |_| {
                user_keys::change_password(
                    &path,
                    (!current.is_empty()).then_some(current.as_str()),
                    (!new_pass.is_empty()).then_some(new_pass.as_str()),
                )
            });
        } else if close || response.should_close() {
            self.keys.change_password = false;
            self.keys.current_password.zeroize();
            self.keys.new_password.zeroize();
            self.keys.new_password_confirm.zeroize();
        }
    }

    fn draw_export_private_modal(&mut self, ctx: &egui::Context) {
        let selected = self
            .keys
            .items
            .iter()
            .find(|item| Some(&item.path) == self.keys.selected.as_ref())
            .cloned();
        let Some(item) = selected else {
            self.keys.export_private = false;
            self.keys.export_current_password.zeroize();
            self.keys.export_password.zeroize();
            return;
        };
        let idle = self.keys.task.is_none();
        let mut close = false;
        let mut submit_export = false;
        let config_snapshot = self.config.clone();
        let dark = !config_snapshot.light_theme;
        let response = egui::Modal::new(egui::Id::unique("export_private_key"))
            .frame(settings_view::modern_window_frame(ctx, &config_snapshot))
            .show(ctx, |ui| {
                settings_view::dialog_style(ui, config_snapshot.ui_font_size);
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                ui.set_width(440.0);
                ui.heading(tr("导出私钥"));
                ui.weak(if crate::i18n::is_en() {
                    format!("Key: {} ({})", item.name, item.algorithm)
                } else {
                    format!("密钥：{}（{}）", item.name, item.algorithm)
                });
                settings_view::settings_card(ui, &config_snapshot, |ui| {
                    egui::Grid::new("export_private_key_fields")
                        .num_columns(2)
                        .spacing([14.0, 8.0])
                        .show(ui, |ui| {
                            if item.encrypted {
                                ui.label(tr("当前密钥密码"));
                                ui.add(
                                    egui::TextEdit::singleline(
                                        &mut *self.keys.export_current_password,
                                    )
                                    .password(true)
                                    .hint_text(tr("必填：用于解密当前托管密钥"))
                                    .desired_width(270.0),
                                );
                                ui.end_row();
                                settings_view::password_length_row(
                                    ui,
                                    &self.keys.export_current_password,
                                );
                            }
                            ui.label(tr("导出保护口令"));
                            ui.add(
                                egui::TextEdit::singleline(&mut *self.keys.export_password)
                                    .password(true)
                                    .hint_text(tr("必填：用于加密导出的私钥"))
                                    .desired_width(270.0),
                            );
                            ui.end_row();
                            settings_view::password_length_row(ui, &self.keys.export_password);
                        });
                });
                ui.weak(tr(
                    "导出为有口令保护的 OpenSSH 私钥，目标须为不存在的新文件。",
                ));
                ui.separator();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let primary = settings_view::primary_button(
                        &config_snapshot,
                        dark,
                        tr("选择位置并导出…"),
                    );
                    let ready = !self.keys.export_password.is_empty()
                        && (!item.encrypted || !self.keys.export_current_password.is_empty());
                    if ui.add_enabled(idle && ready, primary).clicked() {
                        submit_export = true;
                    }
                    if ui.button(tr("取消")).clicked() {
                        close = true;
                    }
                });
            });
        if submit_export {
            let source = item.path;
            let current = std::mem::take(&mut self.keys.export_current_password);
            let password = std::mem::take(&mut self.keys.export_password);
            self.keys.export_private = false;
            self.key_task(ctx.clone(), move |_| {
                if let Some(path) = rfd::FileDialog::new()
                    .set_file_name("id_rshell")
                    .save_file()
                {
                    user_keys::export_private(
                        &source,
                        &path,
                        (!current.is_empty()).then_some(current.as_str()),
                        password.as_str(),
                    )?;
                }
                Ok(())
            });
        } else if close || response.should_close() {
            self.keys.export_private = false;
            self.keys.export_current_password.zeroize();
            self.keys.export_password.zeroize();
        }
    }

    fn draw_host_keys(&mut self, ui: &mut egui::Ui) {
        use egui_extras::{Column, TableBuilder};

        ui.horizontal_wrapped(|ui| {
            ui.strong(tr("已信任的 SSH 主机"));
            ui.weak(if crate::i18n::is_en() {
                format!("{} entries", self.config.known_hosts.len())
            } else {
                format!("{} 条记录", self.config.known_hosts.len())
            });
        });
        ui.weak(tr(
            "此处管理 RShell 内置 SSH 的信任记录。系统 ssh 使用 OpenSSH 的记录。",
        ));

        let config_snapshot = self.config.clone();
        let mut selected = self.keys.selected_host.clone();
        let mut remove_host: Option<KnownHost> = None;
        settings_view::settings_card(ui, &config_snapshot, |ui| {
            let width = ui.available_width();
            let table_height = (ui.ctx().content_rect().height() - 220.0).clamp(100.0, 360.0);
            TableBuilder::new(ui)
                .id_salt("trusted_host_table")
                .striped(true)
                .sense(egui::Sense::click())
                .column(Column::initial((width * 0.24).clamp(100.0, 196.0)).clip(true))
                .column(Column::exact(54.0))
                .column(Column::initial(92.0).clip(true))
                .column(Column::remainder().at_least(72.0).clip(true))
                .column(Column::initial(80.0).clip(true))
                .column(Column::exact(56.0))
                .min_scrolled_height(0.0)
                .max_scroll_height(table_height)
                .header(28.0, |mut row| {
                    for title in [
                        tr("主机"),
                        tr("端口"),
                        tr("算法"),
                        tr("SHA-256 指纹"),
                        tr("记录时间"),
                        tr("操作"),
                    ] {
                        row.col(|ui| {
                            ui.strong(title);
                        });
                    }
                })
                .body(|body| {
                    body.rows(30.0, self.config.known_hosts.len(), |mut row| {
                        let host = &self.config.known_hosts[row.index()];
                        let key = (host.host.clone(), host.port);
                        row.set_selected(selected.as_ref() == Some(&key));
                        for (i, value) in [
                            host.host.clone(),
                            host.port.to_string(),
                            if host.algorithm.is_empty() {
                                tr("未知").into()
                            } else {
                                host.algorithm.clone()
                            },
                            host.fingerprint.clone(),
                            host.confirmed_at.map_or_else(
                                || tr("未知").into(),
                                |time| {
                                    let now = std::time::SystemTime::now()
                                        .duration_since(std::time::UNIX_EPOCH)
                                        .unwrap_or_default()
                                        .as_secs();
                                    let elapsed = now.saturating_sub(time);
                                    if elapsed >= 86_400 {
                                        if crate::i18n::is_en() {
                                            format!("{}d ago", elapsed / 86_400)
                                        } else {
                                            format!("{} 天前", elapsed / 86_400)
                                        }
                                    } else if elapsed >= 3_600 {
                                        if crate::i18n::is_en() {
                                            format!("{}h ago", elapsed / 3_600)
                                        } else {
                                            format!("{} 小时前", elapsed / 3_600)
                                        }
                                    } else if elapsed >= 60 {
                                        if crate::i18n::is_en() {
                                            format!("{}m ago", elapsed / 60)
                                        } else {
                                            format!("{} 分钟前", elapsed / 60)
                                        }
                                    } else {
                                        tr("刚刚").into()
                                    }
                                },
                            ),
                        ]
                        .into_iter()
                        .enumerate()
                        {
                            row.col(|ui| {
                                let text = RichText::new(&value);
                                ui.add(
                                    egui::Label::new(if matches!(i, 1 | 3 | 4) {
                                        text.monospace()
                                    } else {
                                        text
                                    })
                                    .truncate()
                                    .selectable(false),
                                )
                                .on_hover_text(
                                    if i == 4
                                        && let Some(timestamp) = host.confirmed_at
                                    {
                                        if crate::i18n::is_en() {
                                            format!("{value} · {timestamp} (Unix sec / UTC)")
                                        } else {
                                            format!("{value} · {timestamp}（Unix 秒 / UTC）")
                                        }
                                    } else {
                                        value
                                    },
                                );
                            });
                        }
                        row.col(|ui| {
                            ui.centered_and_justified(|ui| {
                                let btn = egui::Button::new(
                                    RichText::new(tr("删除"))
                                        .small()
                                        .color(ui.visuals().error_fg_color),
                                );
                                if ui.add(btn).clicked() {
                                    remove_host = Some(host.clone());
                                }
                            });
                        });
                        if row.response().clicked() {
                            selected = Some(key);
                        }
                    });
                });
            if self.config.known_hosts.is_empty() {
                ui.weak(tr("尚无已信任的主机"));
            }
        });

        if let Some(target) = remove_host {
            let target_key = (target.host.clone(), target.port);
            if selected.as_ref() == Some(&target_key) {
                selected = None;
            }
            if self
                .host_editor
                .as_ref()
                .is_some_and(|e| e.original.host == target.host && e.original.port == target.port)
            {
                self.host_editor = None;
            }
            self.submit(Action::RemoveHost(target), Pending::Update);
        }

        let host = selected.as_ref().and_then(|(name, port)| {
            self.config
                .known_hosts
                .iter()
                .find(|host| host.host == *name && host.port == *port)
        });
        self.keys.selected_host = selected.filter(|_| host.is_some());
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(host.is_some(), egui::Button::new(tr("复制指纹")))
                .clicked()
                && let Some(host) = host
            {
                ui.ctx().copy_text(host.fingerprint.clone());
            }
            if ui
                .add_enabled(host.is_some(), egui::Button::new(tr("核验 / 更新 / 移除…")))
                .clicked()
                && let Some(host) = host
            {
                self.host_editor = Some(HostEditor {
                    original: host.clone(),
                    public_key: host.public_key.clone(),
                    fingerprint: String::new(),
                    verified: false,
                    error: String::new(),
                });
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(app: &mut App, ctx: &egui::Context, events: Vec<egui::Event>) -> egui::FullOutput {
        let mut output = ctx.run_ui(
            egui::RawInput {
                time: Some(ctx.input(|i| i.time) + 0.3),
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    if app.keys.open {
                        egui::vec2(600.0, 760.0)
                    } else if app.keys.hosts_open {
                        egui::vec2(800.0, 520.0)
                    } else {
                        egui::vec2(1200.0, 900.0)
                    },
                )),
                events,
                ..Default::default()
            },
            |_| {
                app.draw_key_managers(ctx);
                app.editor(ctx);
                app.host_editor(ctx);
            },
        );
        output.textures_delta.clear();
        output
    }

    fn click(app: &mut App, ctx: &egui::Context, text: &str) {
        render(app, ctx, vec![]);
        let output = render(app, ctx, vec![]);
        let pos = output
            .shapes
            .iter()
            .find_map(|shape| {
                crate::composer_icons::find_text(&shape.shape, text)
                    .map(|s| s.pos + s.galley.size() / 2.0)
            })
            .unwrap_or_else(|| panic!("missing {text}"));
        for pressed in [true, false] {
            render(
                app,
                ctx,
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
    }

    fn app(config: Config) -> (tempfile::TempDir, egui::Context, App) {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/key-manager-tests");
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
            config,
            temp.path().join("config.json"),
            runtime,
            true,
            false,
        )
        .unwrap();
        (temp, ctx, app)
    }

    #[test]
    fn host_table_opens_verification_for_selected_port() {
        let host = |port, fingerprint: &str| KnownHost {
            host: "host.example.invalid".into(),
            port,
            fingerprint: fingerprint.into(),
            algorithm: "ssh-ed25519".into(),
            public_key: String::new(),
            confirmed_at: None,
        };
        let config = Config {
            known_hosts: vec![host(22, "SHA256:first"), host(2222, "SHA256:second")],
            ..Default::default()
        };
        let (_temp, ctx, mut app) = app(config);
        app.keys.hosts_open = true;
        click(&mut app, &ctx, "2222");
        click(&mut app, &ctx, "核验 / 更新 / 移除…");
        let editor = app.host_editor.as_ref().unwrap();
        assert_eq!(editor.original.port, 2222);
        assert_eq!(editor.original.fingerprint, "SHA256:second");
        assert!(!editor.verified);
        assert_eq!(app.config.known_hosts.len(), 2);
    }

    #[test]
    fn host_table_row_delete_button_removes_trusted_host() {
        let host = |port, fingerprint: &str| KnownHost {
            host: "host.example.invalid".into(),
            port,
            fingerprint: fingerprint.into(),
            algorithm: "ssh-ed25519".into(),
            public_key: String::new(),
            confirmed_at: None,
        };
        let config = Config {
            known_hosts: vec![host(22, "SHA256:first")],
            ..Default::default()
        };
        let (_temp, ctx, mut app) = app(config);
        app.keys.hosts_open = true;
        click(&mut app, &ctx, "删除");
        let deadline = Instant::now() + Duration::from_secs(5);
        while !app.pending.is_empty() {
            app.poll_store(&ctx);
            assert!(Instant::now() < deadline, "{}", app.message);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(app.config.known_hosts.is_empty());
    }

    #[test]
    fn key_row_and_session_picker_select_identity_without_old_secret() {
        let (temp, ctx, mut app) = app(Config::default());
        let path = temp.path().join("user-keys/test.rkey");
        app.keys.items = vec![KeyInfo {
            path: path.clone(),
            name: "test-key".into(),
            algorithm: "ssh-ed25519".into(),
            bits: 256,
            fingerprint: "SHA256:test".into(),
            public_key: String::new(),
            encrypted: false,
        }];
        app.keys.loaded = true;
        app.keys.open = true;
        // Clicking the algorithm cell must select the entire key, not only its name.
        click(&mut app, &ctx, "ssh-ed25519");
        assert_eq!(app.keys.selected, Some(path.clone()));
        click(&mut app, &ctx, "删除…");
        assert!(app.keys.delete);
        click(&mut app, &ctx, "取消");
        assert!(!app.keys.delete);
        assert_eq!(app.keys.items.len(), 1);
        app.keys.open = false;
        let mut editor = Editor::new(Profile {
            auth: AuthMethod::PrivateKey,
            remember_secret: true,
            ..Default::default()
        });
        editor.secret = "old-password".into();
        editor.loaded_identity = Some(editor.identity());
        app.editor = Some(editor);
        click(&mut app, &ctx, "选择已生成 / 导入的密钥");
        click(&mut app, &ctx, "test-key · ssh-ed25519");
        let editor = app.editor.as_ref().unwrap();
        assert_eq!(editor.profile.key_path, path.to_string_lossy());
        assert!(editor.secret.is_empty());
        assert!(editor.loaded_identity.is_none());
        assert!(!editor.profile.remember_secret);
    }

    #[test]
    fn new_key_and_export_private_open_dedicated_modals() {
        let (temp, ctx, mut app) = app(Config::default());
        let path = temp.path().join("user-keys/test.rkey");
        app.keys.items = vec![KeyInfo {
            path: path.clone(),
            name: "test-key".into(),
            algorithm: "ssh-ed25519".into(),
            bits: 256,
            fingerprint: "SHA256:test".into(),
            public_key: "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAItest test-key".into(),
            encrypted: false,
        }];
        app.keys.loaded = true;
        app.keys.open = true;

        // Main window no longer embeds the flat generate/import form.
        let output = render(&mut app, &ctx, vec![]);
        assert!(
            !output.shapes.iter().any(|shape| {
                crate::composer_icons::find_text(&shape.shape, "生成或导入密钥").is_some()
            }),
            "flat generate/import form should not appear in the main window"
        );

        // Clicking "新建密钥" opens the create modal and allows toggling Generate/Import.
        click(&mut app, &ctx, "新建密钥");
        assert!(app.keys.create_open);
        assert!(app.keys.create_mode == CreateKeyMode::Generate);
        click(&mut app, &ctx, "导入私钥");
        assert!(app.keys.create_mode == CreateKeyMode::Import);
        app.keys.password = Zeroizing::new("secret-pass".into());
        let counted = render(&mut app, &ctx, vec![]);
        assert!(
            counted
                .shapes
                .iter()
                .any(
                    |shape| crate::composer_icons::find_text(&shape.shape, "已输入 11 位")
                        .is_some()
                )
        );
        click(&mut app, &ctx, "取消");
        assert!(!app.keys.create_open);
        assert!(app.keys.password.is_empty());

        // Selecting a key and clicking "导出私钥…" opens the dedicated export modal.
        click(&mut app, &ctx, "ssh-ed25519");
        assert_eq!(app.keys.selected, Some(path));
        click(&mut app, &ctx, "导出私钥…");
        assert!(app.keys.export_private);
        app.keys.export_password = Zeroizing::new("export-pass".into());
        click(&mut app, &ctx, "取消");
        assert!(!app.keys.export_private);
        assert!(app.keys.export_password.is_empty());

        // Clicking "设置密码…" opens the password modal and clears fields on cancel.
        click(&mut app, &ctx, "设置密码…");
        assert!(app.keys.change_password);
        app.keys.new_password = Zeroizing::new("new-pass".into());
        app.keys.new_password_confirm = Zeroizing::new("new-pass".into());
        click(&mut app, &ctx, "取消");
        assert!(!app.keys.change_password);
        assert!(app.keys.new_password.is_empty());
        assert!(app.keys.new_password_confirm.is_empty());
    }

    #[test]
    fn encrypted_managed_key_shows_modify_password_and_requires_passphrase_on_connect() {
        let (temp, ctx, mut app) = app(Config::default());
        let path = temp.path().join("user-keys/encrypted.rkey");
        app.keys.items = vec![KeyInfo {
            path: path.clone(),
            name: "enc-key".into(),
            algorithm: "ssh-ed25519".into(),
            bits: 256,
            fingerprint: "SHA256:enc".into(),
            public_key: "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIenc enc-key".into(),
            encrypted: true,
        }];
        app.keys.loaded = true;
        app.keys.open = true;

        click(&mut app, &ctx, "已加密");
        assert_eq!(app.keys.selected, Some(path.clone()));
        click(&mut app, &ctx, "修改密码…");
        assert!(app.keys.change_password);
        app.keys.current_password = Zeroizing::new("old-pass".into());
        click(&mut app, &ctx, "取消");
        assert!(!app.keys.change_password);
        assert!(app.keys.current_password.is_empty());

        app.keys.open = false;
        let editor = Editor::new(Profile {
            id: Uuid::new_v4(),
            name: "prod".into(),
            host: "127.0.0.1".into(),
            username: "root".into(),
            auth: AuthMethod::PrivateKey,
            key_path: path.to_string_lossy().into_owned(),
            ..Default::default()
        });
        app.editor = Some(editor);
        render(&mut app, &ctx, vec![]);
        render(
            &mut app,
            &ctx,
            vec![egui::Event::Key {
                key: egui::Key::Enter,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
        );
        assert!(app.editor.is_some());
        assert_eq!(app.message, "该密钥已设置密码，请先输入私钥口令");
    }
}
