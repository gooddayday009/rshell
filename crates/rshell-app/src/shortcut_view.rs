use super::{Action, App, Pending, Profile, Protocol, egui, settings_view};
use crate::i18n::{is_en, tr};

impl App {
    pub(super) fn pinned_sessions(&self) -> impl Iterator<Item = &Profile> {
        self.config.shortcut_profiles.iter().filter_map(|id| {
            self.config
                .profiles
                .iter()
                .find(|profile| profile.id == *id)
        })
    }

    pub(super) fn has_unpinned_sessions(&self) -> bool {
        self.config
            .profiles
            .iter()
            .any(|profile| !self.config.shortcut_profiles.contains(&profile.id))
    }

    pub(super) fn shortcut_picker(&mut self, ui: &mut egui::Ui) {
        let picked = egui::ScrollArea::vertical()
            .max_height(320.0)
            .show(ui, |ui| {
                ui.set_max_width(360.0);
                self.config
                    .profiles
                    .iter()
                    .filter(|profile| !self.config.shortcut_profiles.contains(&profile.id))
                    .find_map(|profile| {
                        ui.add(egui::Button::new(&profile.name).truncate())
                            .on_hover_text(format!(
                                "{}\n{}\n{}",
                                profile.name,
                                profile.endpoint(),
                                self.config.folder_path(profile.folder_id),
                            ))
                            .clicked()
                            .then_some(profile.id)
                    })
            })
            .inner;
        if let Some(id) = picked {
            self.submit(Action::SetShortcut { id, enabled: true }, Pending::Update);
            ui.close();
        }
    }

    pub(super) fn draw_shortcut_dialog(&mut self, ctx: &egui::Context) {
        if !self.message.is_empty() {
            return;
        }
        let viewport = ctx.content_rect();
        let config_snapshot = self.config.clone();
        let dark = !config_snapshot.light_theme;
        if let Some(id) = self.shortcut_info {
            let Some(profile) = config_snapshot
                .profiles
                .iter()
                .find(|profile| profile.id == id)
            else {
                self.shortcut_info = None;
                return;
            };
            let response = egui::Modal::new(egui::Id::unique("shortcut_info"))
                .frame(settings_view::modern_window_frame(ctx, &config_snapshot))
                .show(ctx, |ui| {
                    settings_view::dialog_style(ui, config_snapshot.ui_font_size);
                    ui.set_width((viewport.width() - 36.0).clamp(180.0, 420.0));
                    ui.heading(tr("会话信息"));
                    settings_view::settings_card(ui, &config_snapshot, |ui| {
                        egui::ScrollArea::vertical()
                            .max_height((viewport.height() - 140.0).max(60.0))
                            .show(ui, |ui| {
                                let protocol = match profile.protocol {
                                    Protocol::Ssh => "SSH",
                                    Protocol::Telnet => "Telnet",
                                    Protocol::Serial => tr("串口"),
                                };
                                for (label, value) in [
                                    (tr("名称"), profile.name.clone()),
                                    (tr("协议"), protocol.into()),
                                    (tr("连接地址"), profile.endpoint()),
                                    (
                                        tr("所在文件夹"),
                                        config_snapshot.folder_path(profile.folder_id),
                                    ),
                                ] {
                                    ui.weak(label);
                                    ui.add(egui::Label::new(value).wrap());
                                }
                            });
                    });
                    ui.separator();
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let primary =
                            settings_view::primary_button(&config_snapshot, dark, tr("关闭"));
                        ui.add(primary).clicked()
                    })
                    .inner
                });
            if response.inner || response.should_close() {
                self.shortcut_info = None;
            }
            return;
        }
        if !self.shortcut_manager {
            return;
        }
        let response = egui::Modal::new(egui::Id::unique("shortcut_manager"))
            .frame(settings_view::modern_window_frame(ctx, &config_snapshot))
            .show(ctx, |ui| {
                settings_view::dialog_style(ui, config_snapshot.ui_font_size);
                ui.set_width((viewport.width() - 36.0).clamp(224.0, 560.0));
                let surface =
                    crate::ui_appearance::modern_surface(&config_snapshot, ui.visuals().dark_mode);
                let count = config_snapshot.shortcut_profiles.len();
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        ui.heading(tr("管理快捷栏"));
                        ui.weak(if count == 0 {
                            tr("点击「添加会话」把常用服务器固定到快捷栏").to_owned()
                        } else if is_en() {
                            format!("{count} pinned · select one to reorder")
                        } else {
                            format!("已固定 {count} 个会话 · 选中后可调整顺序")
                        });
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let available = self.has_unpinned_sessions();
                        ui.add_enabled_ui(available, |ui| {
                            ui.menu_button(tr("＋ 添加会话"), |ui| self.shortcut_picker(ui))
                        })
                        .inner
                        .response
                        .on_disabled_hover_text(tr("没有可添加的已保存会话"));
                    });
                });
                let shortcuts: Vec<_> = self.pinned_sessions().collect();
                let mut selection = self.shortcut_selection;
                settings_view::settings_card(ui, &config_snapshot, |ui| {
                    egui::ScrollArea::vertical()
                        .max_height((viewport.height() - 210.0).clamp(52.0, 340.0))
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 4.0;
                            if shortcuts.is_empty() {
                                ui.add_space(18.0);
                                ui.vertical_centered(|ui| ui.weak(tr("快捷栏为空")));
                                ui.add_space(18.0);
                            }
                            let row_h = (46.0 * surface.density.scale).clamp(40.0, 54.0);
                            for (position, profile) in shortcuts.iter().enumerate() {
                                let endpoint = profile.endpoint();
                                let selected = selection == Some(profile.id);
                                let (rect, response) = ui.allocate_exact_size(
                                    egui::vec2(ui.available_width(), row_h),
                                    egui::Sense::click(),
                                );
                                let fill = if selected {
                                    surface.pill_active_bg
                                } else if response.hovered() {
                                    surface.pill_bg
                                } else {
                                    egui::Color32::TRANSPARENT
                                };
                                ui.painter().rect_filled(
                                    rect,
                                    egui::CornerRadius::same(surface.corners.control),
                                    fill,
                                );
                                if selected {
                                    ui.painter().rect_filled(
                                        egui::Rect::from_min_size(
                                            rect.left_top() + egui::vec2(0.0, 8.0),
                                            egui::vec2(3.0, rect.height() - 16.0),
                                        ),
                                        egui::CornerRadius::same(2),
                                        surface.accent,
                                    );
                                }
                                ui.painter().text(
                                    egui::pos2(rect.left() + 20.0, rect.center().y),
                                    egui::Align2::CENTER_CENTER,
                                    format!("{}", position + 1),
                                    egui::FontId::proportional(
                                        (config_snapshot.ui_font_size - 1.0).max(11.0),
                                    ),
                                    ui.visuals().weak_text_color(),
                                );
                                let text_left = rect.left() + 40.0;
                                let text_width = (rect.right() - text_left - 10.0).max(20.0);
                                for (line, (text, size, color)) in [
                                    (
                                        profile.name.as_str(),
                                        config_snapshot.ui_font_size + 0.5,
                                        ui.visuals().strong_text_color(),
                                    ),
                                    (
                                        endpoint.as_str(),
                                        (config_snapshot.ui_font_size - 1.5).max(10.5),
                                        ui.visuals().weak_text_color(),
                                    ),
                                ]
                                .into_iter()
                                .enumerate()
                                {
                                    let mut job = egui::text::LayoutJob::simple_singleline(
                                        text.to_owned(),
                                        egui::FontId::proportional(size),
                                        color,
                                    );
                                    job.wrap.max_width = text_width;
                                    job.wrap.max_rows = 1;
                                    job.wrap.break_anywhere = true;
                                    job.wrap.overflow_character = Some('…');
                                    let galley = ui.painter().layout_job(job);
                                    let y = rect.top()
                                        + if line == 0 {
                                            rect.height() * 0.14
                                        } else {
                                            rect.height() * 0.56
                                        };
                                    ui.painter().galley(egui::pos2(text_left, y), galley, color);
                                }
                                if response
                                    .on_hover_text(format!(
                                        "{}\n{}\n{}",
                                        profile.name,
                                        endpoint,
                                        config_snapshot.folder_path(profile.folder_id),
                                    ))
                                    .clicked()
                                {
                                    selection = Some(profile.id);
                                }
                            }
                        });
                });
                let index = shortcuts
                    .iter()
                    .position(|profile| Some(profile.id) == selection);
                let previous = index
                    .and_then(|index| index.checked_sub(1))
                    .map(|index| shortcuts[index].id);
                let next = index
                    .and_then(|index| shortcuts.get(index + 1))
                    .map(|profile| profile.id);
                self.shortcut_selection = selection.filter(|_| index.is_some());

                ui.add_space(4.0);
                ui.separator();
                ui.add_space(2.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let selected = self.shortcut_selection;
                    for (label, target, before) in
                        [(tr("↑ 上移"), previous, true), (tr("↓ 下移"), next, false)]
                    {
                        if ui
                            .add_enabled(target.is_some(), egui::Button::new(label))
                            .clicked()
                            && let (Some(id), Some(target)) = (selected, target)
                        {
                            self.submit(
                                Action::MoveShortcut { id, target, before },
                                Pending::Update,
                            );
                        }
                    }
                    if ui
                        .add_enabled(selected.is_some(), egui::Button::new(tr("编辑会话")))
                        .clicked()
                        && let Some(profile) = config_snapshot
                            .profiles
                            .iter()
                            .find(|profile| Some(profile.id) == selected)
                    {
                        self.open_profile_editor(profile.clone(), false, None);
                        return self.editor.is_some();
                    }
                    if ui
                        .add_enabled(selected.is_some(), egui::Button::new(tr("查看信息")))
                        .clicked()
                    {
                        self.shortcut_info = selected;
                    }
                    if ui
                        .add_enabled(
                            selected.is_some(),
                            egui::Button::new(
                                egui::RichText::new(tr("移除"))
                                    .color(egui::Color32::from_rgb(220, 90, 90)),
                            ),
                        )
                        .on_hover_text(tr("从快捷栏移除"))
                        .clicked()
                        && let Some(id) = selected
                    {
                        self.submit(Action::SetShortcut { id, enabled: false }, Pending::Update);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let primary =
                            settings_view::primary_button(&config_snapshot, dark, tr("完成"))
                                .min_size(egui::vec2(72.0, 0.0));
                        ui.add(primary).clicked()
                    })
                    .inner
                })
                .inner
            });
        if response.inner || response.should_close() {
            self.shortcut_manager = false;
            self.shortcut_selection = None;
        }
    }
}
