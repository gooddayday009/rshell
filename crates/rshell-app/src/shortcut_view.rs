use super::{Action, App, Pending, Profile, Protocol, egui, settings_view};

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
        if let Some(id) = self.shortcut_info {
            let Some(profile) = self.config.profiles.iter().find(|profile| profile.id == id) else {
                self.shortcut_info = None;
                return;
            };
            let response = egui::Modal::new(egui::Id::unique("shortcut_info")).show(ctx, |ui| {
                settings_view::dialog_style(ui, self.config.ui_font_size);
                ui.set_width((viewport.width() - 36.0).clamp(180.0, 420.0));
                ui.heading("会话信息");
                ui.separator();
                egui::ScrollArea::vertical()
                    .max_height((viewport.height() - 120.0).max(60.0))
                    .show(ui, |ui| {
                        let protocol = match profile.protocol {
                            Protocol::Ssh => "SSH",
                            Protocol::Telnet => "Telnet",
                            Protocol::Serial => "串口",
                        };
                        for (label, value) in [
                            ("名称", profile.name.clone()),
                            ("协议", protocol.into()),
                            ("连接地址", profile.endpoint()),
                            ("所在文件夹", self.config.folder_path(profile.folder_id)),
                        ] {
                            ui.weak(label);
                            ui.add(egui::Label::new(value).wrap());
                        }
                    });
                ui.separator();
                ui.button("关闭").clicked()
            });
            if response.inner || response.should_close() {
                self.shortcut_info = None;
            }
            return;
        }
        if !self.shortcut_manager {
            return;
        }
        let response = egui::Modal::new(egui::Id::unique("shortcut_manager")).show(ctx, |ui| {
            settings_view::dialog_style(ui, self.config.ui_font_size);
            ui.set_width((viewport.width() - 36.0).clamp(224.0, 560.0));
            ui.horizontal_wrapped(|ui| {
                ui.heading("管理快捷栏");
                let available = self.has_unpinned_sessions();
                ui.add_enabled_ui(available, |ui| {
                    ui.menu_button("添加会话", |ui| self.shortcut_picker(ui))
                })
                .inner
                .response
                .on_disabled_hover_text("没有可添加的已保存会话");
            });
            ui.separator();
            let shortcuts: Vec<_> = self.pinned_sessions().collect();
            let mut selection = self.shortcut_selection;
            egui::ScrollArea::vertical()
                .max_height((viewport.height() - 190.0).clamp(52.0, 320.0))
                .show(ui, |ui| {
                    if shortcuts.is_empty() {
                        ui.weak("快捷栏为空");
                    }
                    for profile in &shortcuts {
                        let endpoint = profile.endpoint();
                        let label = format!("{}  ·  {endpoint}", profile.name);
                        if ui
                            .add_sized(
                                [ui.available_width(), 26.0],
                                egui::Button::selectable(selection == Some(profile.id), &label)
                                    .truncate(),
                            )
                            .on_hover_text(format!(
                                "{}\n{}\n{}",
                                profile.name,
                                endpoint,
                                self.config.folder_path(profile.folder_id),
                            ))
                            .clicked()
                        {
                            selection = Some(profile.id);
                        }
                    }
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

            ui.separator();
            ui.horizontal_wrapped(|ui| {
                let selected = self.shortcut_selection;
                for (label, target, before) in [("上移", previous, true), ("下移", next, false)]
                {
                    if ui
                        .add_enabled(target.is_some(), egui::Button::new(label))
                        .clicked()
                        && let (Some(id), Some(target)) = (selected, target)
                    {
                        self.submit(Action::MoveShortcut { id, target, before }, Pending::Update);
                    }
                }
                if ui
                    .add_enabled(selected.is_some(), egui::Button::new("查看信息"))
                    .clicked()
                {
                    self.shortcut_info = selected;
                }
                if ui
                    .add_enabled(selected.is_some(), egui::Button::new("移除"))
                    .on_hover_text("从快捷栏移除")
                    .clicked()
                    && let Some(id) = selected
                {
                    self.submit(Action::SetShortcut { id, enabled: false }, Pending::Update);
                }
                ui.button("完成").clicked()
            })
            .inner
        });
        if response.inner || response.should_close() {
            self.shortcut_manager = false;
            self.shortcut_selection = None;
        }
    }
}
