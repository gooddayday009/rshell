use super::*;
use rshell_core::{
    config::{Language, SidebarIconStyle, UiAccent, UiCornerStyle, UiDensity, UiFont, UiPalette},
    store::UiAppearancePatch,
};

// 只处理点击前已经显示的最上层窗口，避免同一次按下穿透到父窗口。
pub(super) fn outside_press<R>(window: &Option<egui::InnerResponse<Option<R>>>) -> bool {
    let Some(window) = window else { return false };
    let response = &window.response;
    let ctx = &response.ctx;
    ctx.input(|i| {
        i.pointer.primary_pressed()
            && i.pointer
                .interact_pos()
                .is_some_and(|pos| !response.rect.contains(pos))
    }) && !egui::Popup::is_any_open(ctx)
        && ctx.memory(|m| {
            m.top_modal_layer().is_none()
                && m.layer_ids()
                    .filter(|layer| {
                        layer.order == egui::Order::Middle && m.areas().visible_last_frame(layer)
                    })
                    .last()
                    == Some(response.layer_id)
        })
}

pub(super) fn password_length(ui: &mut egui::Ui, password: &str) {
    let count = password.chars().count();
    let label = if crate::i18n::is_en() {
        format!("Characters: {count}")
    } else {
        format!("已输入 {count} 位")
    };
    ui.label(egui::RichText::new(label).small().weak());
}

pub(super) fn password_length_row(ui: &mut egui::Ui, password: &str) {
    ui.label("");
    password_length(ui, password);
    ui.end_row();
}

pub(super) fn shortcut_label(binding: &rshell_core::config::KeyBinding) -> String {
    let mut parts = Vec::new();
    if binding.ctrl {
        parts.push("Ctrl");
    }
    if binding.alt {
        parts.push("Alt");
    }
    if binding.shift {
        parts.push("Shift");
    }
    parts.push(match binding.key.as_str() {
        "ArrowLeft" => "←",
        "ArrowRight" => "→",
        "ArrowUp" => "↑",
        "ArrowDown" => "↓",
        "PageUp" => "PageUp",
        "PageDown" => "PageDown",
        other => other,
    });
    parts.join("+")
}

fn is_modifier_key(key: egui::Key) -> bool {
    // egui reports modifier presses as regular key events; recording them would
    // end the capture on Ctrl/Shift before the actual key arrives.
    matches!(
        key,
        egui::Key::ShiftLeft
            | egui::Key::ShiftRight
            | egui::Key::ControlLeft
            | egui::Key::ControlRight
            | egui::Key::AltLeft
            | egui::Key::AltRight
            | egui::Key::SuperLeft
            | egui::Key::SuperRight
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum SettingsPage {
    Appearance,
    Terminal,
    Shortcuts,
    Encryption,
    Session,
    Connection,
    History,
    Ai,
    Mcp,
}

pub(super) struct CliSkillState {
    pub selected: [bool; rshell_core::cli_skill::SkillTarget::ALL.len()],
    pub home_override: Option<PathBuf>,
    job: Option<std::sync::mpsc::Receiver<Result<rshell_core::cli_skill::InstallReport, String>>>,
    pub status: String,
    pub status_detail: String,
    pub error: String,
}

impl Default for CliSkillState {
    fn default() -> Self {
        use rshell_core::cli_skill::SkillTarget;
        let selected =
            SkillTarget::ALL.map(|target| SkillTarget::DEFAULT_SELECTED.contains(&target));
        Self {
            selected,
            home_override: None,
            job: None,
            status: String::new(),
            status_detail: String::new(),
            error: String::new(),
        }
    }
}

impl CliSkillState {
    pub(super) fn busy(&self) -> bool {
        self.job.is_some()
    }

    pub(super) fn selected_targets(&self) -> Vec<rshell_core::cli_skill::SkillTarget> {
        rshell_core::cli_skill::SkillTarget::ALL
            .into_iter()
            .zip(self.selected)
            .filter_map(|(target, enabled)| enabled.then_some(target))
            .collect()
    }

    pub(super) fn poll(&mut self) {
        let result = match self.job.as_ref().map(|rx| rx.try_recv()) {
            Some(Ok(result)) => Some(result),
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) => {
                Some(Err(tr("后台安装任务意外中断").to_owned()))
            }
            Some(Err(std::sync::mpsc::TryRecvError::Empty)) | None => None,
        };
        let Some(result) = result else {
            return;
        };
        self.job = None;
        self.status.clear();
        self.status_detail.clear();
        self.error.clear();
        match result {
            Ok(report) => {
                if !report.installed.is_empty() {
                    let labels: Vec<&str> = report
                        .installed
                        .iter()
                        .map(|(target, _)| tr(target.label()))
                        .collect();
                    self.status = if crate::i18n::is_en() {
                        format!(
                            "Applied to {} {}: {}",
                            report.installed.len(),
                            if report.installed.len() == 1 {
                                "directory"
                            } else {
                                "directories"
                            },
                            labels.join(", ")
                        )
                    } else {
                        format!(
                            "已应用到 {} 个目录：{}",
                            report.installed.len(),
                            labels.join("、")
                        )
                    };
                    self.status_detail = report
                        .installed
                        .iter()
                        .map(|(target, path)| format!("{}: {}", tr(target.label()), path.display()))
                        .collect::<Vec<_>>()
                        .join("\n");
                }
                if !report.failed.is_empty() {
                    self.error = report
                        .failed
                        .iter()
                        .map(|(target, path, err)| {
                            format!("{} ({}): {err}", tr(target.label()), path.display())
                        })
                        .collect::<Vec<_>>()
                        .join("；");
                }
            }
            Err(error) => {
                self.error = error;
            }
        }
    }
}

pub(super) fn dialog_style(ui: &mut egui::Ui, font_size: f32) {
    let style = ui.style_mut();
    style.spacing.item_spacing = egui::vec2(8.0, 8.0);
    style.spacing.button_padding = egui::vec2(12.0, 6.0);
    style.spacing.interact_size.y = 30.0;
    style.text_styles.insert(
        egui::TextStyle::Body,
        egui::FontId::proportional(font_size + 0.5),
    );
    style.text_styles.insert(
        egui::TextStyle::Button,
        egui::FontId::proportional(font_size + 0.5),
    );
    style.text_styles.insert(
        egui::TextStyle::Small,
        egui::FontId::proportional((font_size - 1.5).max(10.0)),
    );
}

pub(super) fn settings_page_header(
    ui: &mut egui::Ui,
    config: &Config,
    icon: crate::composer_icons::Icon,
    title: &str,
    subtitle: &str,
    reset_label: Option<&str>,
) -> bool {
    let dark = ui.visuals().dark_mode;
    let surface = crate::ui_appearance::modern_surface(config, dark);
    let mut reset_clicked = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.add(crate::composer_icons::image_sized(
            icon,
            18.0,
            surface.accent,
        ));
        ui.label(
            egui::RichText::new(title)
                .size(config.ui_font_size + 4.5)
                .strong()
                .color(ui.visuals().strong_text_color()),
        );
        if let Some(label) = reset_label {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let btn = egui::Button::image_and_text(
                    crate::composer_icons::image_sized(
                        crate::composer_icons::Icon::Reset,
                        12.5,
                        ui.visuals().weak_text_color(),
                    ),
                    egui::RichText::new(label)
                        .size((config.ui_font_size - 0.5).max(11.0))
                        .color(ui.visuals().text_color()),
                )
                .fill(surface.card_bg)
                .stroke(surface.border)
                .corner_radius(surface.corners.control);
                if ui.add(btn).clicked() {
                    reset_clicked = true;
                }
            });
        }
    });
    if !subtitle.is_empty() {
        ui.add_space(2.0);
        ui.label(
            egui::RichText::new(subtitle)
                .size((config.ui_font_size - 1.0).max(11.0))
                .color(ui.visuals().weak_text_color()),
        );
    }
    ui.add_space(6.0 * surface.density.scale);
    reset_clicked
}

pub(super) fn settings_card<R>(
    ui: &mut egui::Ui,
    config: &Config,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let dark = ui.visuals().dark_mode;
    let surface = crate::ui_appearance::modern_surface(config, dark);
    let compact = ui.available_width() < 360.0;
    let margin = if compact {
        8
    } else {
        surface.density.card_padding
    };
    egui::Frame::NONE
        .fill(surface.card_bg)
        .stroke(surface.border)
        .corner_radius(surface.corners.card)
        .inner_margin(egui::Margin::same(margin))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add_contents(ui)
        })
        .inner
}

pub(super) fn settings_card_divider(ui: &mut egui::Ui, config: &Config) {
    let dark = ui.visuals().dark_mode;
    let surface = crate::ui_appearance::modern_surface(config, dark);
    let pad = 4.0 * surface.density.scale;
    ui.add_space(pad);
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
    ui.painter().line_segment(
        [
            egui::pos2(rect.left(), rect.center().y),
            egui::pos2(rect.right(), rect.center().y),
        ],
        surface.subtle_stroke,
    );
    ui.add_space(pad);
}

pub(super) fn paint_toggle_switch(
    ui: &mut egui::Ui,
    config: &Config,
    value: &mut bool,
    label_for_a11y: &str,
) -> egui::Response {
    let dark = ui.visuals().dark_mode;
    let surface = crate::ui_appearance::modern_surface(config, dark);
    let size = egui::vec2(38.0, 21.0);
    let (rect, mut response) = ui.allocate_exact_size(size, egui::Sense::click());
    if response.clicked() && ui.is_enabled() {
        *value = !*value;
        response.mark_changed();
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(
            egui::Role::CheckBox,
            ui.is_enabled(),
            *value,
            label_for_a11y,
        )
    });
    let how_on = ui.ctx().animate_bool_responsive(response.id, *value);
    let off_bg = if dark {
        Color32::from_rgb(56, 65, 82)
    } else {
        Color32::from_rgb(209, 213, 219)
    };
    let on_bg = surface.accent;
    let lerp_u8 = |a: u8, b: u8, t: f32| (a as f32 * (1.0 - t) + b as f32 * t).round() as u8;
    let mut track_fill = Color32::from_rgb(
        lerp_u8(off_bg.r(), on_bg.r(), how_on),
        lerp_u8(off_bg.g(), on_bg.g(), how_on),
        lerp_u8(off_bg.b(), on_bg.b(), how_on),
    );
    if !ui.is_enabled() {
        track_fill = track_fill.gamma_multiply(0.45);
    }
    let radius = rect.height() * 0.5;
    ui.painter().rect_filled(rect, radius, track_fill);
    let primary_rgb = crate::ui_appearance::colors(config, dark).primary;
    let on_knob = crate::ui_appearance::text_on(primary_rgb);
    let knob_color = if *value && on_knob == Color32::BLACK {
        Color32::from_rgb(20, 24, 31)
    } else {
        Color32::WHITE
    };
    let knob_x = egui::lerp((rect.left() + radius)..=(rect.right() - radius), how_on);
    ui.painter().circle_filled(
        egui::pos2(knob_x, rect.center().y),
        radius - 2.5,
        if ui.is_enabled() {
            knob_color
        } else {
            knob_color.gamma_multiply(0.6)
        },
    );
    response
}

pub(super) fn settings_toggle_row(
    ui: &mut egui::Ui,
    config: &Config,
    value: &mut bool,
    title: &str,
    subtitle: Option<&str>,
) -> bool {
    let mut changed = false;
    let avail = ui.available_width();
    let text_w = (avail - 50.0).max(90.0);
    ui.horizontal(|ui| {
        let text_resp = ui
            .allocate_ui(egui::vec2(text_w, 0.0), |ui| {
                ui.set_max_width(text_w);
                let title_resp = ui.add(
                    egui::Label::new(egui::RichText::new(title).strong().color(
                        if ui.is_enabled() {
                            ui.visuals().text_color()
                        } else {
                            ui.visuals().weak_text_color()
                        },
                    ))
                    .wrap()
                    .sense(egui::Sense::click()),
                );
                if let Some(sub) = subtitle
                    && !sub.is_empty()
                {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(sub)
                                .size((config.ui_font_size - 1.5).max(10.5))
                                .color(ui.visuals().weak_text_color()),
                        )
                        .wrap(),
                    );
                }
                title_resp
            })
            .inner;
        if text_resp.clicked() && ui.is_enabled() {
            *value = !*value;
            changed = true;
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if paint_toggle_switch(ui, config, value, title).changed() {
                changed = true;
            }
        });
    });
    changed
}

pub(super) fn segmented_pills<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    config: &Config,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    current: T,
    options: &[(T, &str)],
) -> Option<T> {
    let dark = ui.visuals().dark_mode;
    let surface = crate::ui_appearance::modern_surface(config, dark);
    let mut selected_out = None;
    let font_size = (config.ui_font_size - 0.5).clamp(11.0, 16.0);
    let item_h = (25.0 * surface.density.scale).clamp(22.0, 30.0);
    let pad_x = (11.0 * surface.density.scale).clamp(8.0, 15.0);

    struct PillItem<'a, T> {
        val: T,
        label: &'a str,
        is_active: bool,
        text_color: Color32,
        galley: std::sync::Arc<egui::Galley>,
        width: f32,
    }
    let item_gap = 3.0_f32;
    let items: Vec<PillItem<'_, T>> = options
        .iter()
        .map(|&(val, label)| {
            let is_active = val == current;
            let text_color = if is_active {
                ui.visuals().strong_text_color()
            } else {
                ui.visuals().weak_text_color()
            };
            let galley = ui.fonts_mut(|f| {
                f.layout_no_wrap(
                    label.to_owned(),
                    egui::FontId::proportional(font_size),
                    text_color,
                )
            });
            let width = galley.size().x + pad_x * 2.0;
            PillItem {
                val,
                label,
                is_active,
                text_color,
                galley,
                width,
            }
        })
        .collect();
    let total_w: f32 = items.iter().map(|item| item.width).sum::<f32>()
        + item_gap * (items.len().saturating_sub(1) as f32);

    ui.push_id(id_salt, |ui| {
        egui::Frame::NONE
            .fill(surface.pill_bg)
            .stroke(surface.subtle_stroke)
            .corner_radius(surface.corners.control.saturating_add(2))
            .inner_margin(egui::Margin::same(3))
            .show(ui, |ui| {
                ui.allocate_ui_with_layout(
                    egui::vec2(total_w, item_h),
                    egui::Layout::left_to_right(egui::Align::Center),
                    |ui| {
                        ui.spacing_mut().item_spacing = egui::vec2(item_gap, item_gap);
                        for item in items {
                            let (rect, resp) = ui.allocate_exact_size(
                                egui::vec2(item.width, item_h),
                                egui::Sense::click(),
                            );
                            resp.widget_info(|| {
                                egui::WidgetInfo::selected(
                                    egui::Role::RadioButton,
                                    ui.is_enabled(),
                                    item.is_active,
                                    item.label,
                                )
                            });
                            if item.is_active {
                                ui.painter().rect(
                                    rect,
                                    egui::CornerRadius::same(surface.corners.control),
                                    surface.card_bg,
                                    surface.border,
                                    egui::StrokeKind::Inside,
                                );
                            } else if resp.hovered() {
                                ui.painter().rect_filled(
                                    rect,
                                    egui::CornerRadius::same(surface.corners.control),
                                    ui.visuals().widgets.hovered.weak_bg_fill,
                                );
                            }
                            ui.painter().galley(
                                egui::pos2(
                                    rect.center().x - item.galley.size().x * 0.5,
                                    rect.center().y - item.galley.size().y * 0.5,
                                ),
                                item.galley,
                                item.text_color,
                            );
                            if resp.clicked() && !item.is_active {
                                selected_out = Some(item.val);
                            }
                        }
                    },
                );
            });
    });
    selected_out
}

fn paint_accent_slider(
    ui: &mut egui::Ui,
    config: &Config,
    id_salt: impl std::hash::Hash + std::fmt::Debug,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    width: f32,
) -> bool {
    let dark = ui.visuals().dark_mode;
    let surface = crate::ui_appearance::modern_surface(config, dark);
    let min = *range.start();
    let max = *range.end();
    let (rect, resp) = ui
        .push_id(id_salt, |ui| {
            ui.allocate_exact_size(egui::vec2(width, 22.0), egui::Sense::click_and_drag())
        })
        .inner;
    let mut changed = false;
    let knob_r = 7.5_f32;
    let track_left = rect.left() + knob_r;
    let track_right = (rect.right() - knob_r).max(track_left + 1.0);
    if (resp.clicked() || resp.dragged())
        && let Some(pos) = resp.interact_pointer_pos()
    {
        let t = ((pos.x - track_left) / (track_right - track_left)).clamp(0.0, 1.0);
        let next = (min + t * (max - min)).round().clamp(min, max);
        if (next - *value).abs() > f32::EPSILON {
            *value = next;
            changed = true;
        }
    }
    let t = ((*value - min) / (max - min)).clamp(0.0, 1.0);
    let knob_x = track_left + t * (track_right - track_left);
    let track_rect = egui::Rect::from_min_max(
        egui::pos2(track_left, rect.center().y - 3.0),
        egui::pos2(track_right, rect.center().y + 3.0),
    );
    ui.painter().rect_filled(
        track_rect,
        3.0,
        if dark {
            Color32::from_rgb(48, 56, 72)
        } else {
            Color32::from_rgb(226, 230, 237)
        },
    );
    let active_rect = egui::Rect::from_min_max(
        track_rect.min,
        egui::pos2(knob_x.max(track_rect.left() + 3.0), track_rect.bottom()),
    );
    ui.painter().rect_filled(active_rect, 3.0, surface.accent);
    let center = egui::pos2(knob_x, rect.center().y);
    ui.painter()
        .circle_filled(center, knob_r + 1.5, surface.card_bg);
    ui.painter().circle_filled(center, knob_r, surface.accent);
    changed
}

fn draw_theme_preset_card(
    ui: &mut egui::Ui,
    config: &Config,
    preset: &crate::ui_appearance::ThemePreset,
    card_width: f32,
    selected: bool,
) -> bool {
    use crate::ui_appearance::color;
    let dark = ui.visuals().dark_mode;
    let surface = crate::ui_appearance::modern_surface(config, dark);
    let card_h = 128.0_f32;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(card_width, card_h), egui::Sense::click());
    let title = tr(preset.title);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, selected, title));

    let painter = ui.painter_at(rect.expand(2.0));
    let outer_stroke = if selected {
        egui::Stroke::new(2.0, surface.accent)
    } else if resp.hovered() {
        egui::Stroke::new(1.2, surface.accent.gamma_multiply(0.55))
    } else {
        surface.border
    };
    painter.rect(
        rect,
        egui::CornerRadius::same(surface.corners.card),
        surface.card_bg,
        outer_stroke,
        egui::StrokeKind::Inside,
    );

    // 上半部：微缩工作台示意图
    let preview_rect = egui::Rect::from_min_max(
        egui::pos2(rect.left() + 9.0, rect.top() + 9.0),
        egui::pos2(rect.right() - 9.0, rect.top() + 75.0),
    );
    let inner_r = surface.corners.control.min(8);
    painter.rect_filled(preview_rect, inner_r, color(preset.preview_canvas));
    let split_x = preview_rect.left() + preview_rect.width() * 0.34;
    let side_rect =
        egui::Rect::from_min_max(preview_rect.min, egui::pos2(split_x, preview_rect.bottom()));
    painter.rect_filled(
        side_rect,
        egui::CornerRadius {
            nw: inner_r,
            sw: inner_r,
            ne: 0,
            se: 0,
        },
        color(preset.preview_sidebar),
    );
    painter.line_segment(
        [
            egui::pos2(split_x, preview_rect.top()),
            egui::pos2(split_x, preview_rect.bottom()),
        ],
        egui::Stroke::new(1.0, color(preset.preview_border)),
    );
    painter.rect_stroke(
        preview_rect,
        inner_r,
        egui::Stroke::new(1.0, color(preset.preview_border)),
        egui::StrokeKind::Inside,
    );

    let bar_strong = color(preset.preview_bar);
    let bar_muted = bar_strong.gamma_multiply(0.32);
    // 左侧边栏占位胶囊条
    let sx = side_rect.left() + 7.0;
    let sw_max = (side_rect.width() - 14.0).max(10.0);
    painter.rect_filled(
        egui::Rect::from_min_size(
            egui::pos2(sx, side_rect.top() + 9.0),
            egui::vec2(sw_max * 0.68, 4.0),
        ),
        2.0,
        bar_strong,
    );
    for (idx, factor) in [(0, 0.85), (1, 0.72), (2, 0.56)] {
        painter.rect_filled(
            egui::Rect::from_min_size(
                egui::pos2(sx, side_rect.top() + 19.0 + idx as f32 * 8.0),
                egui::vec2(sw_max * factor, 3.5),
            ),
            2.0,
            bar_muted,
        );
    }

    // 右侧主工作区：标题条 + 内卡片
    let mx = split_x + 8.0;
    let mw = (preview_rect.right() - 8.0 - mx).max(16.0);
    painter.rect_filled(
        egui::Rect::from_min_size(
            egui::pos2(mx, preview_rect.top() + 9.0),
            egui::vec2(mw * 0.48, 4.0),
        ),
        2.0,
        bar_strong,
    );
    let mini_card = egui::Rect::from_min_max(
        egui::pos2(mx, preview_rect.top() + 19.0),
        egui::pos2(preview_rect.right() - 8.0, preview_rect.bottom() - 8.0),
    );
    painter.rect(
        mini_card,
        egui::CornerRadius::same(inner_r.min(5)),
        color(preset.preview_card),
        egui::Stroke::new(1.0, color(preset.preview_border)),
        egui::StrokeKind::Inside,
    );
    painter.rect_filled(
        egui::Rect::from_min_size(
            egui::pos2(mini_card.left() + 7.0, mini_card.top() + 8.0),
            egui::vec2((mini_card.width() - 14.0).max(8.0) * 0.72, 3.5),
        ),
        2.0,
        bar_muted,
    );
    painter.rect_filled(
        egui::Rect::from_min_size(
            egui::pos2(mini_card.left() + 7.0, mini_card.top() + 16.0),
            egui::vec2((mini_card.width() - 14.0).max(8.0) * 0.48, 3.5),
        ),
        2.0,
        bar_muted.gamma_multiply(0.75),
    );

    // 下半部：标题 + 副标题 + 右下角单选勾选圆
    let text_max_w = (rect.width() - 40.0).max(40.0);
    let mut title_job = egui::text::LayoutJob::simple_singleline(
        title.to_owned(),
        egui::FontId::proportional(config.ui_font_size + 0.5),
        ui.visuals().strong_text_color(),
    );
    title_job.wrap.max_width = text_max_w;
    title_job.wrap.max_rows = 1;
    let title_galley = ui.fonts_mut(|f| f.layout_job(title_job));
    painter.galley(
        egui::pos2(rect.left() + 10.0, rect.top() + 83.0),
        title_galley,
        ui.visuals().strong_text_color(),
    );

    let mut sub_job = egui::text::LayoutJob::simple_singleline(
        tr(preset.subtitle).to_owned(),
        egui::FontId::proportional((config.ui_font_size - 2.0).max(10.0)),
        ui.visuals().weak_text_color(),
    );
    sub_job.wrap.max_width = text_max_w;
    sub_job.wrap.max_rows = 1;
    let sub_galley = ui.fonts_mut(|f| f.layout_job(sub_job));
    painter.galley(
        egui::pos2(rect.left() + 10.0, rect.top() + 103.0),
        sub_galley,
        ui.visuals().weak_text_color(),
    );

    let check_center = egui::pos2(rect.right() - 17.0, rect.bottom() - 20.0);
    let check_r = 8.5_f32;
    if selected {
        painter.circle_filled(check_center, check_r, surface.accent);
        let fg = crate::ui_appearance::text_on(crate::ui_appearance::colors(config, dark).primary);
        crate::composer_icons::image_sized(crate::composer_icons::Icon::Check, 11.0, fg).paint_at(
            ui,
            egui::Rect::from_center_size(check_center, egui::vec2(11.0, 11.0)),
        );
    } else {
        painter.circle_stroke(check_center, check_r, surface.border);
    }

    resp.clicked()
}

fn draw_accent_pill(
    ui: &mut egui::Ui,
    config: &Config,
    label: &str,
    swatch_rgb: [u8; 3],
    is_ink: bool,
    selected: bool,
) -> bool {
    let dark = ui.visuals().dark_mode;
    let surface = crate::ui_appearance::modern_surface(config, dark);
    let font_size = (config.ui_font_size - 0.5).clamp(11.0, 16.0);
    let text_color = if selected {
        ui.visuals().strong_text_color()
    } else {
        ui.visuals().text_color()
    };
    let galley = ui.fonts_mut(|f| {
        f.layout_no_wrap(
            label.to_owned(),
            egui::FontId::proportional(font_size),
            text_color,
        )
    });
    let h = (30.0 * surface.density.scale).clamp(26.0, 36.0);
    let w = galley.size().x + 36.0;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(w, h), egui::Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, selected, label));

    let fill = if selected {
        surface.pill_active_bg
    } else if resp.hovered() {
        surface.pill_bg
    } else {
        surface.card_bg
    };
    let stroke = if selected {
        egui::Stroke::new(1.5, surface.accent)
    } else {
        surface.border
    };
    let pill_r = (h * 0.5).round() as u8;
    ui.painter().rect(
        rect,
        egui::CornerRadius::same(pill_r),
        fill,
        stroke,
        egui::StrokeKind::Inside,
    );

    let dot_center = egui::pos2(rect.left() + 14.0, rect.center().y);
    let dot_color = crate::ui_appearance::color(swatch_rgb);
    ui.painter().circle_filled(dot_center, 5.5, dot_color);
    if dark && is_ink {
        ui.painter().circle_stroke(
            dot_center,
            5.5,
            egui::Stroke::new(1.0, Color32::from_gray(150)),
        );
    }
    ui.painter().galley(
        egui::pos2(rect.left() + 24.5, rect.center().y - galley.size().y * 0.5),
        galley,
        text_color,
    );

    resp.clicked()
}

pub(super) fn modern_window_frame(ctx: &egui::Context, config: &Config) -> egui::Frame {
    let dark = !config.light_theme;
    let surface = crate::ui_appearance::modern_surface(config, dark);
    egui::Frame::window(&ctx.global_style())
        .fill(surface.canvas_bg)
        .stroke(surface.border)
        .corner_radius(surface.corners.window)
        .inner_margin(egui::Margin::same(surface.density.card_padding))
}

pub(super) fn primary_button(
    config: &Config,
    dark: bool,
    label: impl Into<String>,
) -> egui::Button<'static> {
    let surface = crate::ui_appearance::modern_surface(config, dark);
    let primary_rgb = crate::ui_appearance::colors(config, dark).primary;
    let fg = crate::ui_appearance::text_on(primary_rgb);
    egui::Button::new(egui::RichText::new(label.into()).strong().color(fg))
        .fill(surface.accent)
        .stroke(egui::Stroke::new(1.0, surface.accent))
        .corner_radius(surface.corners.control)
}

pub(super) fn draw_nav_item(
    ui: &mut egui::Ui,
    config: &Config,
    icon: crate::composer_icons::Icon,
    title: &str,
    selected: bool,
    width: f32,
) -> bool {
    let dark = ui.visuals().dark_mode;
    let surface = crate::ui_appearance::modern_surface(config, dark);
    let h = (32.0 * surface.density.scale).clamp(28.0, 38.0);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, h), egui::Sense::click());
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, title));

    if selected {
        ui.painter().rect_filled(
            rect,
            egui::CornerRadius::same(surface.corners.control),
            surface.pill_active_bg,
        );
        let bar = egui::Rect::from_center_size(
            egui::pos2(rect.left() + 2.5, rect.center().y),
            egui::vec2(3.0, (h - 12.0).max(10.0)),
        );
        ui.painter().rect_filled(bar, 1.5, surface.accent);
    } else if resp.hovered() {
        ui.painter().rect_filled(
            rect,
            egui::CornerRadius::same(surface.corners.control),
            ui.visuals().widgets.hovered.weak_bg_fill,
        );
    }

    let icon_center = egui::pos2(rect.left() + 18.0, rect.center().y);
    if config.sidebar_icon_style == SidebarIconStyle::ColorBadge {
        let badge_rect = egui::Rect::from_center_size(icon_center, egui::vec2(20.0, 20.0));
        ui.painter().rect_filled(
            badge_rect,
            egui::CornerRadius::same(surface.corners.badge),
            if selected {
                surface.accent
            } else {
                surface.pill_bg
            },
        );
        let tint = if selected {
            crate::ui_appearance::text_on(crate::ui_appearance::colors(config, dark).primary)
        } else {
            surface.accent
        };
        crate::composer_icons::image_sized(icon, 12.5, tint).paint_at(
            ui,
            egui::Rect::from_center_size(icon_center, egui::vec2(12.5, 12.5)),
        );
    } else {
        let icon_color = if selected {
            surface.accent
        } else {
            ui.visuals().weak_text_color()
        };
        crate::composer_icons::image_sized(icon, 14.0, icon_color).paint_at(
            ui,
            egui::Rect::from_center_size(icon_center, egui::vec2(14.0, 14.0)),
        );
    }

    let text_color = if selected {
        ui.visuals().strong_text_color()
    } else {
        ui.visuals().text_color()
    };
    let galley = ui.fonts_mut(|f| {
        f.layout_no_wrap(
            title.to_owned(),
            egui::FontId::proportional(config.ui_font_size),
            text_color,
        )
    });
    ui.painter().galley(
        egui::pos2(rect.left() + 34.0, rect.center().y - galley.size().y * 0.5),
        galley,
        text_color,
    );
    resp.clicked()
}

impl App {
    fn submit_ui_appearance(&mut self, patch: UiAppearancePatch) {
        self.submit(Action::UiAppearance(patch), Pending::SettingsUpdate);
    }

    pub(super) fn draw_settings(&mut self, ctx: &egui::Context) {
        if !self.settings {
            return;
        }
        let mut open = true;
        let dark = !self.config.light_theme;
        let surface = crate::ui_appearance::modern_surface(&self.config, dark);
        let content_height = (ctx.content_rect().height() - 76.0).clamp(320.0, 740.0);
        let default_width = (ctx.content_rect().width() - 56.0).clamp(700.0, 960.0);
        let window_frame = egui::Frame::window(&ctx.global_style())
            .fill(surface.canvas_bg)
            .stroke(surface.border)
            .corner_radius(surface.corners.window)
            .inner_margin(egui::Margin::same(12));

        let max_win_w = (ctx.content_rect().width() - 24.0).max(680.0);
        let default_width = default_width.min(max_win_w);
        let window = egui::Window::new(tr("设置"))
            .id(egui::Id::unique("app_settings"))
            .open(&mut open)
            .collapsible(false)
            .frame(window_frame)
            .default_size([default_width, content_height])
            .max_width(max_win_w)
            .max_height(ctx.content_rect().height() - 16.0)
            .min_width(680.0_f32.min(max_win_w))
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .show(ctx, |ui| {
                dialog_style(ui, self.config.ui_font_size);
                let palette = crate::ui_appearance::colors(&self.config, dark);
                ui.horizontal_top(|ui| {
                    // 左侧分组图标导航栏
                    let nav_width = 166.0_f32;
                    egui::Frame::NONE
                        .fill(crate::ui_appearance::color(palette.sidebar))
                        .stroke(surface.subtle_stroke)
                        .corner_radius(surface.corners.card)
                        .inner_margin(egui::Margin::same(8))
                        .show(ui, |ui| {
                            ui.vertical(|ui| {
                                ui.set_width(nav_width);
                                ui.set_min_height(content_height - 16.0);
                                ui.spacing_mut().item_spacing.y = 3.0;

                                let group_title = |ui: &mut egui::Ui, text: &str, top_pad: f32| {
                                    if top_pad > 0.0 {
                                        ui.add_space(top_pad);
                                    }
                                    ui.horizontal(|ui| {
                                        ui.add_space(6.0);
                                        ui.label(
                                            egui::RichText::new(text)
                                                .size((self.config.ui_font_size - 2.0).max(10.0))
                                                .color(ui.visuals().weak_text_color()),
                                        );
                                    });
                                    ui.add_space(2.0);
                                };

                                use crate::composer_icons::Icon;
                                egui::ScrollArea::vertical()
                                    .id_salt("settings_nav_scroll")
                                    .max_height(content_height - 16.0)
                                    .auto_shrink([false, false])
                                    .show(ui, |ui| {
                                        group_title(ui, tr("显示与交互"), 2.0);
                                        for (page, icon, title) in [
                                            (
                                                SettingsPage::Appearance,
                                                Icon::Palette,
                                                tr("界面外观"),
                                            ),
                                            (
                                                SettingsPage::Terminal,
                                                Icon::Terminal,
                                                tr("终端显示"),
                                            ),
                                            (SettingsPage::Shortcuts, Icon::Keyboard, tr("快捷键")),
                                        ] {
                                            if draw_nav_item(
                                                ui,
                                                &self.config,
                                                icon,
                                                title,
                                                self.settings_page == page,
                                                nav_width,
                                            ) {
                                                self.settings_page = page;
                                            }
                                        }

                                        group_title(ui, tr("安全与加密"), 8.0);
                                        if draw_nav_item(
                                            ui,
                                            &self.config,
                                            Icon::ShieldCheck,
                                            tr("数据加密"),
                                            self.settings_page == SettingsPage::Encryption,
                                            nav_width,
                                        ) {
                                            self.settings_page = SettingsPage::Encryption;
                                        }

                                        group_title(ui, tr("连接与工作流"), 8.0);
                                        for (page, icon, title) in [
                                            (SettingsPage::Session, Icon::Server, tr("会话")),
                                            (
                                                SettingsPage::Connection,
                                                Icon::Network,
                                                tr("连接与保活"),
                                            ),
                                            (SettingsPage::History, Icon::History, tr("命令历史")),
                                        ] {
                                            if draw_nav_item(
                                                ui,
                                                &self.config,
                                                icon,
                                                title,
                                                self.settings_page == page,
                                                nav_width,
                                            ) {
                                                self.settings_page = page;
                                            }
                                        }

                                        group_title(ui, tr("智能辅助"), 8.0);
                                        if draw_nav_item(
                                            ui,
                                            &self.config,
                                            Icon::Agent,
                                            "AI",
                                            self.settings_page == SettingsPage::Ai,
                                            nav_width,
                                        ) {
                                            self.settings_page = SettingsPage::Ai;
                                        }
                                        #[cfg(windows)]
                                        if draw_nav_item(
                                            ui,
                                            &self.config,
                                            Icon::Model,
                                            "MCP",
                                            self.settings_page == SettingsPage::Mcp,
                                            nav_width,
                                        ) {
                                            self.settings_page = SettingsPage::Mcp;
                                        }
                                    });
                            });
                        });

                    ui.add_space(12.0);
                    let pane_w = ui.available_width().max(460.0);
                    ui.vertical(|ui| {
                        ui.set_max_width(pane_w);
                        #[cfg(windows)]
                        if self.settings_page == SettingsPage::Mcp {
                            ui.allocate_ui(egui::vec2(pane_w, content_height), |ui| {
                                self.draw_mcp_settings(ui);
                            });
                            return;
                        }
                        egui::ScrollArea::vertical()
                            .id_salt(("settings_content", self.settings_page))
                            .max_height(content_height)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                // 避免字体与控件的亚像素舍入误差逐帧累加到窗口宽度。
                                ui.set_width(ui.available_width().min(pane_w).floor());
                                ui.spacing_mut().item_spacing.y = 10.0 * surface.density.scale;
                                match self.settings_page {
                                    SettingsPage::Appearance => self.draw_appearance_settings(ui),
                                    SettingsPage::Terminal => self.draw_terminal_settings(ui),
                                    SettingsPage::Encryption => self.draw_encryption_settings(ui),
                                    SettingsPage::Connection => self.draw_connection_settings(ui),
                                    SettingsPage::Shortcuts => self.draw_shortcut_settings(ui),
                                    SettingsPage::Session => self.draw_session_settings(ui),
                                    SettingsPage::History => self.draw_command_history_settings(ui),
                                    SettingsPage::Ai => self.draw_ai_settings(ui),
                                    SettingsPage::Mcp => {}
                                }
                                ui.add_space(6.0);
                            });
                    });
                });
            });

        // 未修改任何内容时，点击设置窗口以外的区域自动关闭。
        if open && outside_press(&window) {
            #[cfg(windows)]
            let mcp_dirty = self.mcp.has_unsaved_settings();
            #[cfg(not(windows))]
            let mcp_dirty = false;
            let scrollback_dirty = self
                .scrollback_draft
                .is_some_and(|lines| lines != self.config.scrollback_lines);
            let keep_alive_dirty = self.keep_alive_draft.as_ref().is_some_and(
                |(target, inherit, draft)| match target {
                    None => *draft != self.config.default_keep_alive,
                    Some(id) => self
                        .config
                        .profiles
                        .iter()
                        .find(|p| p.id == *id)
                        .is_some_and(|p| match &p.keep_alive {
                            None => !*inherit,
                            Some(saved) => *inherit || draft != saved,
                        }),
                },
            );
            let claude_dirty = self
                .claude_draft
                .as_ref()
                .is_some_and(|draft| *draft != self.config.ai.claude);
            let blocklist_dirty = self.ai_blocklist_draft.as_ref().is_some_and(|draft| {
                let commands: Vec<String> = draft
                    .lines()
                    .map(|line| line.trim().to_ascii_lowercase())
                    .filter(|line| !line.is_empty())
                    .collect();
                commands != self.config.ai.blocked_commands
            });
            let history_patterns_dirty = self
                .cmd_history
                .patterns_draft
                .as_ref()
                .is_some_and(|draft| *draft != self.config.command_history.ignore_patterns);
            let dirty = scrollback_dirty
                || keep_alive_dirty
                || self.shortcut_capture.is_some()
                || claude_dirty
                || blocklist_dirty
                || history_patterns_dirty
                || self.cmd_history.confirm_clear
                || self.ai_editor.is_some()
                || self.ai_delete.is_some()
                || self.encryption.modal_open()
                || mcp_dirty
                || self.pending.values().any(|p| {
                    matches!(
                        p,
                        Pending::SettingsUpdate | Pending::AiUpdate | Pending::AiSave(_)
                    )
                });
            if !dirty {
                open = false;
            }
        }
        self.settings = open;
        if !open {
            self.shortcut_capture = None;
            self.scrollback_draft = None;
            self.keep_alive_draft = None;
            self.claude_draft = None;
            self.ai_blocklist_draft = None;
            self.cmd_history.patterns_draft = None;
            self.cmd_history.patterns_error.clear();
            self.cmd_history.confirm_clear = false;
        }
    }

    fn draw_appearance_settings(&mut self, ui: &mut egui::Ui) {
        if settings_page_header(
            ui,
            &self.config,
            crate::composer_icons::Icon::Palette,
            tr("界面风格与外观"),
            tr("自定义主题、强调色、全局字体大小、信息密度、圆角与侧边栏图标，所有页面即时同步。"),
            Some(tr("恢复默认风格")),
        ) {
            self.submit(Action::ResetUiAppearance, Pending::SettingsUpdate);
        }

        // 卡片 1：主题预设（4 张微缩工作台可视化卡片 + 更多配色扩展）
        let config_snapshot = self.config.clone();
        let mut preset_patch: Option<UiAppearancePatch> = None;
        settings_card(ui, &config_snapshot, |ui| {
            let is_featured = crate::ui_appearance::THEME_PRESETS.iter().any(|p| {
                p.palette == config_snapshot.ui_palette
                    && p.light_theme == config_snapshot.light_theme
            });
            ui.horizontal(|ui| {
                ui.strong(tr("主题预设"));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let current_name = crate::ui_appearance::PALETTES
                        .iter()
                        .find(|(p, _, _)| *p == config_snapshot.ui_palette)
                        .map_or("自定义", |(_, name, _)| *name);
                    let combo_text = if is_featured {
                        tr("更多经典配色").to_owned()
                    } else {
                        format!("{}: {}", tr("经典配色"), tr(current_name))
                    };
                    egui::ComboBox::from_id_salt("ui_classic_palette")
                        .selected_text(combo_text)
                        .width(165.0)
                        .show_ui(ui, |ui| {
                            ui.weak(tr("明暗模式"));
                            ui.horizontal(|ui| {
                                for (label, light) in
                                    [(tr("深色界面"), false), (tr("浅色界面"), true)]
                                {
                                    if ui
                                        .selectable_label(
                                            config_snapshot.light_theme == light,
                                            label,
                                        )
                                        .clicked()
                                    {
                                        preset_patch = Some(UiAppearancePatch {
                                            light_theme: Some(light),
                                            ..Default::default()
                                        });
                                    }
                                }
                            });
                            ui.separator();
                            for (palette, label, preview) in &crate::ui_appearance::PALETTES[4..] {
                                ui.horizontal(|ui| {
                                    ui.colored_label(crate::ui_appearance::color(*preview), "●");
                                    if ui
                                        .selectable_label(
                                            config_snapshot.ui_palette == *palette,
                                            tr(label),
                                        )
                                        .clicked()
                                    {
                                        preset_patch = Some(UiAppearancePatch {
                                            palette: Some(*palette),
                                            ..Default::default()
                                        });
                                    }
                                });
                            }
                        });
                });
            });
            ui.add_space(6.0);

            let avail = ui.available_width();
            let gap = 10.0_f32;
            let cols = if avail >= 520.0 { 4 } else { 2 };
            let card_w = ((avail - gap * (cols as f32 - 1.0)) / cols as f32).max(115.0);

            for chunk in crate::ui_appearance::THEME_PRESETS.chunks(cols) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    for preset in chunk {
                        let selected = config_snapshot.ui_palette == preset.palette
                            && config_snapshot.light_theme == preset.light_theme;
                        if draw_theme_preset_card(ui, &config_snapshot, preset, card_w, selected) {
                            preset_patch = Some(UiAppearancePatch {
                                palette: Some(preset.palette),
                                light_theme: Some(preset.light_theme),
                                ..Default::default()
                            });
                        }
                    }
                });
            }

            if config_snapshot.ui_palette == UiPalette::Custom {
                settings_card_divider(ui, &config_snapshot);
                let mut custom = config_snapshot.custom_ui_colors.clone();
                let mut changed = false;
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    for (label, value) in [
                        (tr("背景"), &mut custom.background),
                        (tr("文字"), &mut custom.foreground),
                        (tr("强调色"), &mut custom.primary),
                        (tr("边框"), &mut custom.border),
                        (tr("侧栏"), &mut custom.sidebar),
                    ] {
                        ui.horizontal(|ui| {
                            ui.label(label);
                            changed |= ui.color_edit_button_srgb(value).changed();
                        });
                    }
                });
                if changed {
                    preset_patch = Some(UiAppearancePatch {
                        custom_colors: Some(custom),
                        ..Default::default()
                    });
                }
            }
        });
        if let Some(patch) = preset_patch {
            self.submit_ui_appearance(patch);
        }

        // 卡片 2：强调色（6 种）
        let mut chosen_accent = None;
        settings_card(ui, &config_snapshot, |ui| {
            ui.strong(tr("强调色（6 种）"));
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
                for &(accent, label, swatch, _, _) in crate::ui_appearance::ACCENTS {
                    if draw_accent_pill(
                        ui,
                        &config_snapshot,
                        tr(label),
                        swatch,
                        accent == UiAccent::Ink,
                        config_snapshot.ui_accent == accent,
                    ) && config_snapshot.ui_accent != accent
                    {
                        chosen_accent = Some(accent);
                    }
                }
            });
        });
        if let Some(accent) = chosen_accent {
            self.submit_ui_appearance(UiAppearancePatch {
                accent: Some(accent),
                ..Default::default()
            });
        }

        // 卡片 3：整体字体大小、信息密度、组件圆角风格、侧边栏图标风格、语言与字体
        let mut fine_patch = UiAppearancePatch::default();
        let mut fine_changed = false;
        let mut next_lang = None;
        settings_card(ui, &config_snapshot, |ui| {
            let desc_size = (config_snapshot.ui_font_size - 1.5).max(10.5);
            let draw_label_col = |ui: &mut egui::Ui, width: f32, title: &str, desc: &str| {
                ui.vertical(|ui| {
                    ui.set_width(width);
                    ui.spacing_mut().item_spacing.y = 2.0;
                    ui.strong(title);
                    ui.label(
                        egui::RichText::new(desc)
                            .size(desc_size)
                            .color(ui.visuals().weak_text_color()),
                    );
                });
            };

            // 1. 整体字体大小
            let current_px = config_snapshot.ui_font_size.clamp(11.0, 18.0).round();
            let mut next_px = current_px;
            ui.horizontal(|ui| {
                let left_w = (ui.available_width() - 255.0).max(160.0);
                draw_label_col(
                    ui,
                    left_w,
                    tr("整体字体大小"),
                    tr("等比调节侧边栏、面板、对话消息与设置页的全部文字字号（支持 11px – 18px）"),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(preset_px) = segmented_pills(
                        ui,
                        &config_snapshot,
                        "font_size_presets",
                        current_px as i32,
                        &[
                            (12, tr("小")),
                            (13, tr("标准")),
                            (14, tr("稍大")),
                            (16, tr("大")),
                            (18, tr("特大")),
                        ],
                    ) {
                        next_px = preset_px as f32;
                    }
                });
            });
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.set_width(ui.available_width());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let pct = ((next_px / 13.0) * 100.0).round() as i32;
                    ui.label(
                        egui::RichText::new(format!("{:.0}px · {}%", next_px, pct))
                            .monospace()
                            .size((config_snapshot.ui_font_size - 1.0).max(11.0))
                            .color(ui.visuals().weak_text_color()),
                    );
                    if ui
                        .add_enabled(
                            next_px < 18.0,
                            egui::Button::new("A+").min_size(egui::vec2(30.0, 24.0)),
                        )
                        .clicked()
                    {
                        next_px = (next_px + 1.0).min(18.0);
                    }
                    let _ = paint_accent_slider(
                        ui,
                        &config_snapshot,
                        "ui_font_slider",
                        &mut next_px,
                        11.0..=18.0,
                        148.0,
                    );
                    if ui
                        .add_enabled(
                            next_px > 11.0,
                            egui::Button::new("A-").min_size(egui::vec2(30.0, 24.0)),
                        )
                        .clicked()
                    {
                        next_px = (next_px - 1.0).max(11.0);
                    }
                });
            });
            if (next_px - config_snapshot.ui_font_size).abs() > f32::EPSILON {
                fine_patch.font_size = Some(next_px);
                fine_changed = true;
            }

            settings_card_divider(ui, &config_snapshot);

            // 2. 界面信息密度
            ui.horizontal(|ui| {
                let left_w = (ui.available_width() - 250.0).max(150.0);
                draw_label_col(
                    ui,
                    left_w,
                    tr("界面信息密度"),
                    tr("控制侧边栏行高、面板内边距与工作区分屏留白"),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(density) = segmented_pills(
                        ui,
                        &config_snapshot,
                        "ui_density_pills",
                        config_snapshot.ui_density,
                        &[
                            (UiDensity::Compact, tr("紧凑高效")),
                            (UiDensity::Standard, tr("标准均衡")),
                            (UiDensity::Relaxed, tr("舒展宽松")),
                        ],
                    ) {
                        fine_patch.density = Some(density);
                        fine_changed = true;
                    }
                });
            });

            settings_card_divider(ui, &config_snapshot);

            // 3. 组件圆角风格
            ui.horizontal(|ui| {
                let left_w = (ui.available_width() - 190.0).max(150.0);
                draw_label_col(
                    ui,
                    left_w,
                    tr("组件圆角风格"),
                    tr("调整卡片、按钮、输入框与徽章的边角弧度"),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(corner) = segmented_pills(
                        ui,
                        &config_snapshot,
                        "ui_corner_pills",
                        config_snapshot.ui_corner,
                        &[
                            (UiCornerStyle::Sharp, tr("利落")),
                            (UiCornerStyle::Standard, tr("标准")),
                            (UiCornerStyle::Soft, tr("柔和")),
                        ],
                    ) {
                        fine_patch.corner = Some(corner);
                        fine_changed = true;
                    }
                });
            });

            settings_card_divider(ui, &config_snapshot);

            // 4. 侧边栏图标风格（遵循 AGENTS.md：原生绘制，不使用 Emoji 字体）
            ui.horizontal(|ui| {
                let left_w = (ui.available_width() - 185.0).max(150.0);
                draw_label_col(
                    ui,
                    left_w,
                    tr("侧边栏图标风格"),
                    tr("选择极简线性矢量图标，或原生彩色首字项目徽章"),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(style) = segmented_pills(
                        ui,
                        &config_snapshot,
                        "sidebar_icon_pills",
                        config_snapshot.sidebar_icon_style,
                        &[
                            (SidebarIconStyle::Linear, tr("极简线性")),
                            (SidebarIconStyle::ColorBadge, tr("彩色徽章")),
                        ],
                    ) {
                        fine_patch.sidebar_icon_style = Some(style);
                        fine_changed = true;
                    }
                });
            });

            settings_card_divider(ui, &config_snapshot);

            // 5. 界面语言、UI 字体与全局缩放
            ui.horizontal(|ui| {
                let left_w = (ui.available_width() - 280.0).max(140.0);
                draw_label_col(
                    ui,
                    left_w,
                    tr("界面语言与字体"),
                    tr("切换后立即生效；系统字体不可用时回退 Geist"),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if let Some(font) = segmented_pills(
                        ui,
                        &config_snapshot,
                        "ui_font_pills",
                        config_snapshot.ui_font,
                        &[
                            (UiFont::Geist, "Geist"),
                            (UiFont::System, tr("系统中文字体")),
                        ],
                    ) {
                        fine_patch.font = Some(font);
                        fine_changed = true;
                    }
                    if let Some(lang) = segmented_pills(
                        ui,
                        &config_snapshot,
                        "ui_lang_pills",
                        config_snapshot.language,
                        &[(Language::Zh, "简体中文"), (Language::En, "English")],
                    ) {
                        next_lang = Some(lang);
                    }
                });
            });

            settings_card_divider(ui, &config_snapshot);

            ui.horizontal(|ui| {
                let left_w = (ui.available_width() - 220.0).max(140.0);
                draw_label_col(
                    ui,
                    left_w,
                    tr("界面缩放"),
                    tr("缩放作用于整个窗口（75% – 150%），终端字号可在「终端显示」单独调整"),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let mut zoom = (config_snapshot.ui_zoom * 100.0).round();
                    if (zoom - 100.0).abs() > 0.5 && ui.small_button("100%").clicked() {
                        fine_patch.zoom = Some(1.0);
                        fine_changed = true;
                    }
                    if ui
                        .add(egui::Slider::new(&mut zoom, 75.0..=150.0).suffix("%"))
                        .changed()
                    {
                        fine_patch.zoom = Some(zoom / 100.0);
                        fine_changed = true;
                    }
                });
            });
        });

        if let Some(lang) = next_lang {
            crate::i18n::set_language(lang);
            self.submit(Action::Language(lang), Pending::SettingsUpdate);
        }
        if fine_changed {
            self.submit_ui_appearance(fine_patch);
        }
    }

    fn draw_terminal_settings(&mut self, ui: &mut egui::Ui) {
        let _ = settings_page_header(
            ui,
            &self.config,
            crate::composer_icons::Icon::Terminal,
            tr("终端显示"),
            tr(
                "独立配置全部 SSH 与本地 Shell 标签页的等宽字体、ANSI 配色主题、复制粘贴与回看行数。",
            ),
            None,
        );

        let config_snapshot = self.config.clone();
        let mut pref_font = None;
        let mut pref_theme = None;
        let mut pref_size = None;
        let mut pref_aa = None;

        // 卡片 1：终端字体、主题、字号与抗锯齿
        settings_card(ui, &config_snapshot, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.vertical(|ui| {
                    ui.strong(tr("字体"));
                    let font_name = crate::terminal_appearance::FONTS
                        .iter()
                        .find(|(font, _, _)| *font == config_snapshot.terminal_font)
                        .unwrap()
                        .1;
                    egui::ComboBox::from_id_salt("terminal_font")
                        .selected_text(font_name)
                        .width(230.0)
                        .show_ui(ui, |ui| {
                            for (font, label, _) in crate::terminal_appearance::FONTS {
                                let available = crate::terminal_appearance::font_available(*font);
                                let display_label = if available {
                                    (*label).to_owned()
                                } else if crate::i18n::is_en() {
                                    format!("{label} (not installed)")
                                } else {
                                    format!("{label}（未安装）")
                                };
                                if ui
                                    .add_enabled(
                                        available,
                                        egui::Button::selectable(
                                            config_snapshot.terminal_font == *font,
                                            display_label,
                                        ),
                                    )
                                    .clicked()
                                {
                                    pref_font = Some(*font);
                                }
                            }
                        });
                });
                ui.add_space(12.0);
                ui.vertical(|ui| {
                    ui.strong(tr("主题"));
                    let theme_name = crate::terminal_appearance::THEMES
                        .iter()
                        .find(|(theme, _)| *theme == config_snapshot.terminal_theme)
                        .unwrap()
                        .1;
                    egui::ComboBox::from_id_salt("terminal_theme")
                        .selected_text(theme_name)
                        .width(185.0)
                        .show_ui(ui, |ui| {
                            for (theme, label) in crate::terminal_appearance::THEMES {
                                if ui
                                    .selectable_label(
                                        config_snapshot.terminal_theme == *theme,
                                        *label,
                                    )
                                    .clicked()
                                {
                                    pref_theme = Some(*theme);
                                }
                            }
                        });
                });
            });
            ui.weak(tr(
                "未安装的字体不可选；已有配置在字体缺失时回退 Geist Mono。中文使用系统字体回退。",
            ));

            settings_card_divider(ui, &config_snapshot);

            ui.horizontal_wrapped(|ui| {
                ui.strong(tr("终端字号"));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let mut size = config_snapshot.font_size;
                    ui.label(
                        egui::RichText::new(format!("{:.0}px", size))
                            .monospace()
                            .color(ui.visuals().weak_text_color()),
                    );
                    if paint_accent_slider(
                        ui,
                        &config_snapshot,
                        "term_font_slider",
                        &mut size,
                        10.0..=32.0,
                        190.0,
                    ) {
                        pref_size = Some(size);
                    }
                });
            });

            settings_card_divider(ui, &config_snapshot);

            let mut antialiasing = config_snapshot.terminal_antialiasing;
            if settings_toggle_row(
                ui,
                &config_snapshot,
                &mut antialiasing,
                tr("启用文字抗锯齿（DirectWrite / LCD 次像素）"),
                Some(tr(
                    "默认开启。使用 Windows DirectWrite / LCD 次像素渲染提升清晰度；关闭后回退为常规渲染。",
                )),
            ) {
                pref_aa = Some(antialiasing);
            }
        });

        if pref_font.is_some() || pref_theme.is_some() || pref_size.is_some() || pref_aa.is_some() {
            self.submit(
                Action::Preferences {
                    font_size: pref_size,
                    terminal_font: pref_font,
                    terminal_theme: pref_theme,
                    terminal_antialiasing: pref_aa,
                    light_theme: None,
                    copy_on_select: None,
                    trim_paste: None,
                },
                Pending::SettingsUpdate,
            );
        }

        // 卡片 2：终端配色实时预览
        settings_card(ui, &config_snapshot, |ui| {
            let corners = crate::ui_appearance::corner_tokens(config_snapshot.ui_corner);
            ui.strong(tr("终端配色预览"));
            ui.weak(tr(
                "主题影响默认色和 ANSI 16 色；应用界面明暗单独设置，远端真彩色保持原样。",
            ));
            ui.add_space(4.0);
            let (background, foreground, ansi) =
                crate::terminal_appearance::colors(config_snapshot.terminal_theme);
            egui::Frame::NONE
                .fill(egui::Color32::from_rgb(
                    background[0],
                    background[1],
                    background[2],
                ))
                .corner_radius(corners.control)
                .inner_margin(12.0)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(
                        egui::RichText::new("RShell  ~/project  $ ls -la")
                            .font(crate::terminal_appearance::font_id(
                                config_snapshot.terminal_font,
                                config_snapshot.font_size,
                            ))
                            .color(egui::Color32::from_rgb(
                                foreground[0],
                                foreground[1],
                                foreground[2],
                            )),
                    );
                    ui.add_space(4.0);
                    for offset in [0usize, 8usize] {
                        ui.horizontal_wrapped(|ui| {
                            for (index, name) in [
                                "black", "red", "green", "yellow", "blue", "magenta", "cyan",
                                "white",
                            ]
                            .iter()
                            .enumerate()
                            {
                                let rgb = ansi[index + offset];
                                let mut text = egui::RichText::new(*name)
                                    .monospace()
                                    .color(egui::Color32::from_rgb(rgb[0], rgb[1], rgb[2]));
                                if offset == 0 && index == 0 {
                                    text = text.background_color(egui::Color32::from_gray(100));
                                }
                                ui.label(text);
                            }
                        });
                    }
                });
        });

        // 卡片 3：复制粘贴、回看上限与配置文件
        let mut pref_copy = None;
        let mut pref_trim = None;
        let mut apply_scrollback = None;
        let path_display = self.path.display().to_string();
        let smoke_scroll = self.smoke && std::env::args().any(|a| a == "--smoke-history-settings");
        let current_scrollback = config_snapshot.scrollback_lines;
        let scrollback_draft = self.scrollback_draft.get_or_insert(current_scrollback);

        settings_card(ui, &config_snapshot, |ui| {
            ui.strong(tr("复制与粘贴"));
            ui.add_space(2.0);
            let mut copy = config_snapshot.copy_on_select;
            if settings_toggle_row(
                ui,
                &config_snapshot,
                &mut copy,
                tr("选定文本后自动复制到剪贴板"),
                Some(tr("Shift + 鼠标可强制选择文本。")),
            ) {
                pref_copy = Some(copy);
            }

            settings_card_divider(ui, &config_snapshot);

            let mut trim = config_snapshot.trim_paste;
            if settings_toggle_row(
                ui,
                &config_snapshot,
                &mut trim,
                tr("粘贴时自动删除尾部换行和空白"),
                Some(tr("清理后仍包含多行的内容，需要确认后粘贴。")),
            ) {
                pref_trim = Some(trim);
            }

            settings_card_divider(ui, &config_snapshot);

            ui.horizontal_wrapped(|ui| {
                ui.strong(tr("终端回看上限"));
                if smoke_scroll {
                    ui.scroll_to_cursor(Some(egui::Align::Center));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let lines = *scrollback_draft;
                    if ui
                        .add_enabled(lines != current_scrollback, egui::Button::new(tr("应用")))
                        .clicked()
                    {
                        apply_scrollback = Some(lines);
                    }
                    ui.add(
                        egui::DragValue::new(scrollback_draft)
                            .range(0..=rshell_core::config::MAX_SCROLLBACK_LINES)
                            .speed(100)
                            .suffix(tr(" 行")),
                    );
                });
            });
            ui.weak(tr(
                "范围 0–100000 行，0 表示不保留回看。应用到全部终端并保存；降低上限会丢弃超出的旧历史。",
            ));

            settings_card_divider(ui, &config_snapshot);

            ui.strong(tr("配置文件"));
            ui.add(egui::Label::new(egui::RichText::new(path_display).monospace().weak()).wrap());
        });

        if pref_copy.is_some() || pref_trim.is_some() {
            self.submit(
                Action::Preferences {
                    font_size: None,
                    terminal_font: None,
                    terminal_theme: None,
                    terminal_antialiasing: None,
                    light_theme: None,
                    copy_on_select: pref_copy,
                    trim_paste: pref_trim,
                },
                Pending::SettingsUpdate,
            );
        }
        if let Some(lines) = apply_scrollback {
            self.submit(Action::ScrollbackLines(lines), Pending::SettingsUpdate);
        }
    }

    fn draw_shortcut_settings(&mut self, ui: &mut egui::Ui) {
        if settings_page_header(
            ui,
            &self.config,
            crate::composer_icons::Icon::Keyboard,
            tr("快捷键"),
            tr("点击键位后按新组合键。需要 Ctrl 或 Alt；Esc 取消录入。修改后自动保存。"),
            Some(tr("恢复默认快捷键")),
        ) {
            self.shortcut_capture = None;
            self.submit(
                Action::Shortcuts(Default::default()),
                Pending::SettingsUpdate,
            );
        }

        let names = [
            "新建默认 Shell",
            "关闭当前标签",
            "上一个标签",
            "下一个标签",
            "上一个标签（备用）",
            "下一个标签（备用）",
            "复制终端选区",
            "查找终端内容",
            "会话搜索",
            "本地命令历史",
        ];
        let config_snapshot = self.config.clone();
        let shortcuts = config_snapshot.shortcuts.clone();
        let bindings = shortcuts.bindings();
        let dark = ui.visuals().dark_mode;
        let surface = crate::ui_appearance::modern_surface(&config_snapshot, dark);

        settings_card(ui, &config_snapshot, |ui| {
            for (index, name) in names.iter().enumerate() {
                if index > 0 {
                    settings_card_divider(ui, &config_snapshot);
                }
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(tr(name)).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let capturing = self.shortcut_capture == Some(index);
                        let label = if capturing {
                            tr("请按快捷键…").to_owned()
                        } else {
                            shortcut_label(bindings[index])
                        };
                        let btn = egui::Button::new(egui::RichText::new(label).monospace().color(
                            if capturing {
                                surface.accent
                            } else {
                                ui.visuals().strong_text_color()
                            },
                        ))
                        .fill(if capturing {
                            surface.pill_active_bg
                        } else {
                            surface.pill_bg
                        })
                        .stroke(if capturing {
                            egui::Stroke::new(1.5, surface.accent)
                        } else {
                            surface.border
                        })
                        .corner_radius(surface.corners.control)
                        .min_size(egui::vec2(158.0, 28.0));
                        if ui.add(btn).clicked() {
                            self.shortcut_capture = Some(index);
                        }
                    });
                });
            }
        });

        if let Some(index) = self.shortcut_capture
            && ui.ctx().current_pass_index() == 0
        {
            let pressed = ui.input(|input| {
                // Widgets may consume Ctrl+A, arrow keys and other shortcuts before
                // the picker is drawn. Capture the original event, not the leftovers.
                input.raw.events.iter().find_map(|event| match event {
                    egui::Event::Key {
                        key,
                        pressed: true,
                        repeat: false,
                        modifiers,
                        ..
                    } if !is_modifier_key(*key) => Some((*key, *modifiers)),
                    egui::Event::Copy => Some((egui::Key::C, input.modifiers)),
                    egui::Event::Cut => Some((egui::Key::X, input.modifiers)),
                    egui::Event::Paste(_) => Some((egui::Key::V, input.modifiers)),
                    _ => None,
                })
            });
            if let Some((key, modifiers)) = pressed {
                if key == egui::Key::Escape {
                    self.shortcut_capture = None;
                } else if modifiers.ctrl || modifiers.alt {
                    let mut shortcuts = self.config.shortcuts.clone();
                    *shortcuts.binding_mut(index) = rshell_core::config::KeyBinding::new(
                        &format!("{key:?}"),
                        modifiers.ctrl,
                        modifiers.alt,
                        modifiers.shift,
                    );
                    if modifiers.ctrl
                        && !modifiers.shift
                        && matches!(key, egui::Key::C | egui::Key::V | egui::Key::X)
                    {
                        self.message = tr("Ctrl+C、Ctrl+V、Ctrl+X 已由终端输入和剪贴板保留").into();
                    } else if shortcuts.valid() {
                        if self.submit(Action::Shortcuts(shortcuts), Pending::SettingsUpdate) {
                            self.shortcut_capture = None;
                        }
                    } else {
                        self.message = tr("快捷键重复，或使用了 Enter、Tab 等保留按键").into();
                    }
                }
            }
        }
    }

    fn draw_session_settings(&mut self, ui: &mut egui::Ui) {
        let _ = settings_page_header(
            ui,
            &self.config,
            crate::composer_icons::Icon::Server,
            tr("会话"),
            tr("管理本地命令行 CLI、AI 工具 Skill 集成、默认本地 Shell 与会话断开安全确认。"),
            None,
        );

        let config_snapshot = self.config.clone();
        let mut next_cli = None;
        let mut trigger_install = None;

        // 卡片 1：CLI 与 AI 工具 Skill
        settings_card(ui, &config_snapshot, |ui| {
            let mut enabled = config_snapshot.cli_enabled;
            if settings_toggle_row(
                ui,
                &config_snapshot,
                &mut enabled,
                tr("启用命令行（CLI）"),
                Some(tr(
                    "启用后可从 rshell-cli 使用已保存会话凭据执行远端命令和 SFTP 同步；不开放网络监听端口。",
                )),
            ) {
                next_cli = Some(enabled);
            }

            settings_card_divider(ui, &config_snapshot);

            ui.horizontal(|ui| {
                ui.strong(tr("AI 工具 Skill（rshell-cli）"));
                ui.add(crate::composer_icons::image(
                    crate::composer_icons::Icon::Help,
                    ui.visuals().weak_text_color(),
                ))
                .on_hover_text(tr(
                    "将内置的 rshell-cli Skill（SKILL.md、references/cli-reference.md、README.md）一键写入所选本机 AI 工具的 skills 目录。仅覆盖这 3 个文件，不影响目录中其他文件，也不会自动修改上方的 CLI 启用开关。",
                ));
            });
            ui.horizontal_wrapped(|ui| {
                for (index, target) in rshell_core::cli_skill::SkillTarget::ALL
                    .into_iter()
                    .enumerate()
                {
                    ui.checkbox(&mut self.cli_skill.selected[index], tr(target.label()));
                }
            });
            let busy = self.cli_skill.busy();
            let targets = self.cli_skill.selected_targets();
            ui.horizontal_wrapped(|ui| {
                let button = ui
                    .add_enabled(
                        !busy && !targets.is_empty(),
                        egui::Button::new(tr("一键应用 Skill 到本机")),
                    )
                    .on_disabled_hover_text(if busy {
                        tr("正在应用 Skill…")
                    } else {
                        tr("请至少选择一个目标 AI 工具目录")
                    });
                if button.clicked() {
                    trigger_install = Some(targets);
                }
                if busy {
                    ui.spinner();
                    ui.weak(tr("正在应用 Skill…"));
                } else if !self.cli_skill.status.is_empty() {
                    let ok_color = if ui.visuals().dark_mode {
                        Color32::from_rgb(74, 222, 128)
                    } else {
                        Color32::from_rgb(22, 163, 74)
                    };
                    let label = ui.colored_label(ok_color, &self.cli_skill.status);
                    if !self.cli_skill.status_detail.is_empty() {
                        label.on_hover_text(&self.cli_skill.status_detail);
                    }
                }
            });
            if !self.cli_skill.error.is_empty() {
                ui.colored_label(ui.visuals().error_fg_color, &self.cli_skill.error);
            }
        });

        if let Some(enabled) = next_cli {
            self.submit(Action::CliEnabled(enabled), Pending::SettingsUpdate);
        }
        if let Some(targets) = trigger_install {
            self.start_cli_skill_install(ui.ctx(), targets);
        }

        // 卡片 2：默认本地 Shell 与路径
        use rshell_core::config::DefaultShell;
        let mut options = config_snapshot.session_options.clone();
        let mut selected = options.selected_shell();
        let mut shell_action: Option<Action> = None;

        settings_card(ui, &config_snapshot, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.strong(tr("默认 Shell"));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    egui::ComboBox::from_id_salt("default-shell")
                        .selected_text(tr(selected.label()))
                        .width(170.0)
                        .show_ui(ui, |ui| {
                            for shell in [
                                DefaultShell::Builtin,
                                DefaultShell::GitBash,
                                DefaultShell::PowerShell,
                            ] {
                                ui.selectable_value(&mut selected, shell, tr(shell.label()));
                            }
                        });
                });
            });
            ui.weak(tr(
                "用于启动页、新建标签和断开后回车。内置 rubash 不依赖 Git；Git Bash 需要本机安装。",
            ));
            if selected == DefaultShell::Builtin {
                ui.weak(tr("程序路径：随 RShell 提供，无需配置"));
            } else {
                let saved = if selected == DefaultShell::GitBash {
                    &options.git_bash_path
                } else {
                    &options.powershell_path
                };
                let id = ui.make_persistent_id(("shell-path", selected as u8));
                let mut path = ui
                    .data(|data| data.get_temp::<String>(id))
                    .unwrap_or_else(|| saved.clone());
                ui.horizontal(|ui| {
                    ui.label(tr("程序路径"));
                    let response = ui.add(
                        egui::TextEdit::singleline(&mut path)
                            .desired_width((ui.available_width() - 160.0).max(110.0))
                            .hint_text(tr("未检测到，可填写程序绝对路径")),
                    );
                    if response.changed() {
                        ui.data_mut(|data| data.insert_temp(id, path.clone()));
                    }
                    if ui.button(tr("保存路径")).clicked() {
                        shell_action = Some(Action::ShellPath {
                            shell: selected,
                            path: path.trim().to_owned(),
                        });
                        ui.data_mut(|data| data.remove::<String>(id));
                    }
                    if ui.button(tr("自动检测")).clicked() {
                        shell_action = Some(Action::DetectShellPaths { replace: true });
                        ui.data_mut(|data| data.remove::<String>(id));
                    }
                });
            }
        });

        if selected != options.selected_shell() {
            self.submit(Action::DefaultShell(selected), Pending::SettingsUpdate);
        }
        if let Some(act) = shell_action {
            self.submit(act, Pending::SettingsUpdate);
        }

        // 卡片 3：会话生命周期与凭据选项
        settings_card(ui, &config_snapshot, |ui| {
            let _ = settings_toggle_row(
                ui,
                &config_snapshot,
                &mut options.confirm_exit,
                tr("退出 RShell 时确认断开连接"),
                None,
            );
            settings_card_divider(ui, &config_snapshot);
            let _ = settings_toggle_row(
                ui,
                &config_snapshot,
                &mut options.confirm_disconnect,
                tr("会话终止时确认断开连接"),
                None,
            );
            settings_card_divider(ui, &config_snapshot);
            let _ = settings_toggle_row(
                ui,
                &config_snapshot,
                &mut options.clear_scrollback_on_close,
                tr("清除滚动缓冲区，当连接关闭"),
                None,
            );
            settings_card_divider(ui, &config_snapshot);
            let _ = settings_toggle_row(
                ui,
                &config_snapshot,
                &mut options.auto_save_session,
                tr("自动将更改保存到当前会话文件"),
                Some(tr(
                    "自动保存适用于已保存会话的“连接”操作；凭据变更仍需显式保存。",
                )),
            );
            settings_card_divider(ui, &config_snapshot);
            let _ = settings_toggle_row(
                ui,
                &config_snapshot,
                &mut options.remember_secret_by_default,
                tr("新建 SSH 会话默认记住密码 / 口令"),
                Some(tr(
                    "只影响之后新建的 SSH 会话；保存会话时仍可单独取消勾选。",
                )),
            );
        });

        use rshell_core::store::SessionOption;
        for (field, before, after) in [
            (
                SessionOption::ConfirmExit,
                self.config.session_options.confirm_exit,
                options.confirm_exit,
            ),
            (
                SessionOption::ConfirmDisconnect,
                self.config.session_options.confirm_disconnect,
                options.confirm_disconnect,
            ),
            (
                SessionOption::ClearScrollbackOnClose,
                self.config.session_options.clear_scrollback_on_close,
                options.clear_scrollback_on_close,
            ),
            (
                SessionOption::AutoSaveSession,
                self.config.session_options.auto_save_session,
                options.auto_save_session,
            ),
            (
                SessionOption::RememberSecretByDefault,
                self.config.session_options.remember_secret_by_default,
                options.remember_secret_by_default,
            ),
        ] {
            if before != after {
                self.submit(Action::SessionOption(field, after), Pending::SettingsUpdate);
            }
        }
    }

    pub(super) fn start_cli_skill_install(
        &mut self,
        ctx: &egui::Context,
        targets: Vec<rshell_core::cli_skill::SkillTarget>,
    ) {
        if self.cli_skill.busy() {
            return;
        }
        let home_dir = self
            .cli_skill
            .home_override
            .clone()
            .or_else(|| directories::UserDirs::new().map(|dirs| dirs.home_dir().to_path_buf()));
        let Some(home_dir) = home_dir else {
            self.cli_skill.status.clear();
            self.cli_skill.status_detail.clear();
            self.cli_skill.error = tr("无法定位当前用户主目录").into();
            return;
        };
        self.cli_skill.status.clear();
        self.cli_skill.status_detail.clear();
        self.cli_skill.error.clear();
        let (tx, rx) = std::sync::mpsc::channel();
        self.cli_skill.job = Some(rx);
        let ctx = ctx.clone();
        self.runtime.spawn_blocking(move || {
            let result = rshell_core::cli_skill::install_to_home(&home_dir, &targets)
                .map_err(|error| format!("{error:#}"));
            let _ = tx.send(result);
            ctx.request_repaint();
        });
    }

    pub(super) fn poll_cli_skill_install(&mut self) {
        self.cli_skill.poll();
    }

    fn draw_connection_settings(&mut self, ui: &mut egui::Ui) {
        let narrow = ui.available_width() < 360.0;
        let _ = settings_page_header(
            ui,
            &self.config,
            crate::composer_icons::Icon::Network,
            tr("保持活动状态"),
            if narrow {
                ""
            } else {
                tr("SSH 会话默认使用全局设置，保存后在下次连接时生效。")
            },
            None,
        );

        let config_snapshot = self.config.clone();
        let profiles = &config_snapshot.profiles;
        let default = &config_snapshot.default_keep_alive;
        let (target, inherit, draft) = self
            .keep_alive_draft
            .get_or_insert_with(|| (None, false, default.clone()));
        let previous = *target;
        let selected = profiles
            .iter()
            .find(|p| Some(p.id) == *target && p.protocol == Protocol::Ssh);
        if selected.is_none() {
            *target = None;
        }

        let mut save_action: Option<Action> = None;
        settings_card(ui, &config_snapshot, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.strong(tr("作用范围"));
                egui::ComboBox::from_id_salt("keep_alive_profile")
                    .selected_text(selected.map_or(tr("全局默认"), |p| p.name.as_str()))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(target, None, tr("全局默认"));
                        for profile in profiles.iter().filter(|p| p.protocol == Protocol::Ssh) {
                            ui.selectable_value(
                                target,
                                Some(profile.id),
                                format!("{} · {}", profile.name, profile.endpoint()),
                            );
                        }
                    });
            });
            if *target != previous {
                let settings = profiles
                    .iter()
                    .find(|p| Some(p.id) == *target)
                    .and_then(|p| p.keep_alive.as_ref());
                *inherit = target.is_some() && settings.is_none();
                *draft = settings.unwrap_or(default).clone();
            }
            if target.is_some() {
                ui.checkbox(inherit, tr("使用全局默认"));
            }

            settings_card_divider(ui, &config_snapshot);

            let mut inherited = default.clone();
            let settings = if *inherit {
                &mut inherited
            } else {
                &mut *draft
            };
            ui.add_enabled_ui(!*inherit, |ui| {
                let _ = settings_toggle_row(
                    ui,
                    &config_snapshot,
                    &mut settings.ssh_enabled,
                    tr("连接会话期间发送保持活动状态消息"),
                    None,
                );
                if settings.ssh_enabled {
                    ui.horizontal(|ui| {
                        ui.weak(tr("间隔："));
                        ui.add(
                            egui::DragValue::new(&mut settings.ssh_interval_secs)
                                .range(1..=86400)
                                .suffix(tr(" 秒")),
                        );
                    });
                }

                settings_card_divider(ui, &config_snapshot);

                let _ = settings_toggle_row(
                    ui,
                    &config_snapshot,
                    &mut settings.idle_enabled,
                    tr("网络空闲时发送字符串"),
                    None,
                );
                if settings.idle_enabled {
                    ui.horizontal(|ui| {
                        ui.weak(tr("间隔："));
                        ui.add(
                            egui::DragValue::new(&mut settings.idle_interval_secs)
                                .range(1..=86400)
                                .suffix(tr(" 秒")),
                        );
                    });
                    ui.horizontal_wrapped(|ui| {
                        ui.weak(tr("字符串："));
                        ui.add(
                            egui::TextEdit::singleline(&mut settings.idle_text)
                                .char_limit(1024)
                                .desired_width((ui.available_width() - 20.0).clamp(90.0, 200.0)),
                        );
                    });
                    ui.weak(tr(
                        "按 UTF-8 原样发送到远端终端，内容会明文保存，请勿填写秘密。",
                    ));
                }

                settings_card_divider(ui, &config_snapshot);

                let _ = settings_toggle_row(
                    ui,
                    &config_snapshot,
                    &mut settings.tcp_enabled,
                    tr("启用 TCP 保持活动"),
                    Some(tr("TCP 探测使用系统默认时间。")),
                );
            });

            ui.add_space(if narrow { 6.0 } else { 10.0 });
            let dark = ui.visuals().dark_mode;
            let primary = crate::ui_appearance::colors(&config_snapshot, dark).primary;
            let save_btn = egui::Button::new(
                egui::RichText::new(tr("保存保活设置"))
                    .color(crate::ui_appearance::text_on(primary)),
            )
            .fill(crate::ui_appearance::color(primary));
            if ui.add(save_btn).clicked() {
                save_action = Some(match *target {
                    Some(id) => Action::KeepAlive {
                        id,
                        settings: (!*inherit).then(|| draft.clone()),
                    },
                    None => Action::DefaultKeepAlive(draft.clone()),
                });
            }
        });

        if let Some(action) = save_action {
            self.submit(action, Pending::SettingsUpdate);
        }

        settings_card(ui, &config_snapshot, |ui| {
            let mut timeout = config_snapshot.default_shell_idle_timeout;
            ui.horizontal_wrapped(|ui| {
                ui.label(tr("SSH Shell 默认空闲超时"));
                for (label, preset) in IDLE_PRESETS {
                    ui.selectable_value(&mut timeout, preset, tr(label));
                }
            });
            ui.weak(tr("仅在开启登录命令且内容为空时填入，不修改已保存的命令。"));
            if timeout != config_snapshot.default_shell_idle_timeout {
                self.submit(
                    Action::DefaultShellIdleTimeout(timeout),
                    Pending::SettingsUpdate,
                );
            }
        });
    }
}

#[cfg(test)]
mod shortcut_tests {
    use super::*;

    #[test]
    fn session_search_setting_captures_saves_and_restores_default() {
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
        let frame = |app: &mut App, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(520.0, 680.0),
                    )),
                    events,
                    focused: true,
                    ..Default::default()
                },
                |ui| app.draw_shortcut_settings(ui),
            );
            output.textures_delta.clear();
            output
        };
        let click = |app: &mut App, label: &str| {
            frame(app, vec![]);
            let output = frame(app, vec![]);
            let pos = output
                .shapes
                .iter()
                .find_map(|s| crate::composer_icons::find_text(&s.shape, label))
                .unwrap_or_else(|| panic!("{label} not drawn"))
                .visual_bounding_rect()
                .center();
            for pressed in [true, false] {
                frame(
                    app,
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
        let output = frame(&mut app, vec![]);
        assert!(
            output
                .shapes
                .iter()
                .any(|s| crate::composer_icons::find_text(&s.shape, "会话搜索").is_some())
        );
        click(&mut app, "Ctrl+Shift+R");
        assert_eq!(app.shortcut_capture, Some(8));
        frame(
            &mut app,
            vec![egui::Event::Key {
                key: egui::Key::S,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::CTRL | egui::Modifiers::ALT,
            }],
        );
        let wait = |app: &mut App| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !app.pending.is_empty() {
                app.poll_store(&ctx);
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(5));
            }
            assert!(app.message.is_empty(), "{}", app.message);
        };
        wait(&mut app);
        let custom = rshell_core::config::KeyBinding::new("S", true, true, false);
        assert_eq!(app.config.shortcuts.search_sessions, custom);
        assert_eq!(
            Config::load(&app.path).unwrap().shortcuts.search_sessions,
            custom
        );
        click(&mut app, "恢复默认快捷键");
        wait(&mut app);
        assert_eq!(
            Config::load(&app.path).unwrap().shortcuts.search_sessions,
            rshell_core::config::Shortcuts::default().search_sessions
        );
    }

    #[test]
    fn outside_press_protects_drafts_and_only_closes_top_dialog() {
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
        app.settings = true;
        app.settings_page = SettingsPage::Appearance;
        let frame = |app: &mut App, pressed: Option<bool>| {
            let pos = egui::pos2(10.0, 10.0);
            let events = pressed.map_or_else(Vec::new, |pressed| {
                vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    },
                ]
            });
            let mut out = ctx.run_pass(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1400.0, 960.0),
                    )),
                    events,
                    ..Default::default()
                },
                |ctx| {
                    app.draw_settings(ctx);
                    app.folder_dialog(ctx);
                    app.editor(ctx);
                },
            );
            out.textures_delta.clear();
        };
        let click = |app: &mut App| {
            frame(app, None);
            frame(app, None);
            frame(app, Some(true));
            frame(app, Some(false));
        };
        app.scrollback_draft = Some(app.config.scrollback_lines + 1);
        click(&mut app);
        assert!(app.settings);
        app.scrollback_draft = None;
        app.folder_editor = Some(FolderDraft::new(Folder {
            id: Uuid::new_v4(),
            parent_id: None,
            name: String::new(),
        }));
        app.folder_editor.as_mut().unwrap().value.name = "work".into();
        click(&mut app);
        assert!(app.settings && app.folder_editor.is_some());
        app.folder_editor.as_mut().unwrap().value.name.clear();
        click(&mut app);
        assert!(app.settings && app.folder_editor.is_none());
        app.pending
            .insert(Uuid::new_v4(), Pending::VaultStatusQuery);
        click(&mut app);
        assert!(!app.settings);
        app.editor = Some(Editor::new(Profile::default()));
        app.editor.as_mut().unwrap().profile.host = "localhost".into();
        click(&mut app);
        assert!(app.editor.is_some());
        app.editor.as_mut().unwrap().profile.host.clear();
        click(&mut app);
        assert!(app.editor.is_none());
    }

    #[test]
    fn settings_window_size_stays_stable() {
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
        app.settings = true;
        app.settings_page = SettingsPage::Appearance;
        crate::install_fonts(&ctx, app.config.ui_font);
        for (width, light) in [(1600.0, true), (900.0, false)] {
            app.config.light_theme = light;
            app.config.ui_palette = UiPalette::WarmPaper;
            app.config.ui_density = rshell_core::config::UiDensity::Compact;
            ctx.set_theme(if light {
                egui::Theme::Light
            } else {
                egui::Theme::Dark
            });
            crate::ui_appearance::apply_palette(&ctx, &app.config);
            let mut sizes = Vec::new();
            for _ in 0..12 {
                let mut output = ctx.run_pass(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(width, 900.0),
                        )),
                        ..Default::default()
                    },
                    |ctx| app.draw_settings(ctx),
                );
                output.textures_delta.clear();
                sizes.push(ctx.memory(|m| {
                    m.area_rect(egui::Id::unique("app_settings"))
                        .unwrap()
                        .size()
                }));
            }
            assert_eq!(sizes[3], sizes[11], "{sizes:?}");
        }
    }

    #[test]
    fn settings_window_navigation_and_key_capture_work() {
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
        app.settings = true;
        app.settings_page = SettingsPage::Appearance;
        let frame = |app: &mut App, events| {
            let mut output = ctx.run_pass(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(960.0, 760.0),
                    )),
                    events,
                    focused: true,
                    ..Default::default()
                },
                |ctx| app.draw_settings(ctx),
            );
            output.textures_delta.clear();
            output
        };
        let click = |app: &mut App, label: &str| {
            frame(app, vec![]);
            let output = frame(app, vec![]);
            let pos = output
                .shapes
                .iter()
                .find_map(|s| crate::composer_icons::find_text(&s.shape, label))
                .unwrap_or_else(|| panic!("{label} not drawn"))
                .visual_bounding_rect()
                .center();
            for pressed in [true, false] {
                frame(
                    app,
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
        click(&mut app, "快捷键");
        assert!(matches!(app.settings_page, SettingsPage::Shortcuts));
        assert!(
            frame(&mut app, vec![])
                .shapes
                .iter()
                .any(|s| { crate::composer_icons::find_text(&s.shape, "会话搜索").is_some() })
        );
        click(&mut app, "Ctrl+Shift+R");
        assert_eq!(app.shortcut_capture, Some(8));
        let modifier = |key, modifiers| {
            vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            }]
        };
        frame(
            &mut app,
            modifier(egui::Key::ControlLeft, egui::Modifiers::CTRL),
        );
        assert_eq!(app.shortcut_capture, Some(8));
        frame(
            &mut app,
            modifier(
                egui::Key::ShiftLeft,
                egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
            ),
        );
        assert_eq!(app.shortcut_capture, Some(8));
        frame(
            &mut app,
            modifier(egui::Key::R, egui::Modifiers::CTRL | egui::Modifiers::SHIFT),
        );
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.config.shortcuts.search_sessions
            != rshell_core::config::KeyBinding::new("R", true, false, true)
        {
            app.poll_store(&ctx);
            assert!(Instant::now() < deadline, "{}", app.message);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn keep_alive_default_saves_without_profiles_in_dark_narrow_view() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        let temp = tempfile::tempdir_in(root).unwrap();
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = App::new(
            &cc,
            Config::default(),
            temp.path().join("config.json"),
            tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap(),
            true,
            false,
        )
        .unwrap();
        let frame = |app: &mut App, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(300.0, 640.0),
                    )),
                    events,
                    focused: true,
                    ..Default::default()
                },
                |ui| app.draw_connection_settings(ui),
            );
            output.textures_delta.clear();
            output
        };
        frame(&mut app, vec![]);
        for label in ["启用 TCP 保持活动", "保存保活设置", "3 天"] {
            let output = frame(&mut app, vec![]);
            let bounds = output
                .shapes
                .iter()
                .find_map(|s| crate::composer_icons::find_text(&s.shape, label))
                .unwrap_or_else(|| panic!("{label} not drawn"))
                .visual_bounding_rect();
            assert!(
                ctx.content_rect().contains_rect(bounds),
                "{label} bounds {bounds:?} outside {:?}",
                ctx.content_rect()
            );
            let pos = bounds.center();
            for pressed in [true, false] {
                frame(
                    &mut app,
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
        let deadline = Instant::now() + Duration::from_secs(5);
        while !app.config.default_keep_alive.tcp_enabled
            || app.config.default_shell_idle_timeout != ShellIdleTimeout::ThreeDays
        {
            app.poll_store(&ctx);
            assert!(Instant::now() < deadline, "{}", app.message);
            std::thread::sleep(Duration::from_millis(5));
        }
        let loaded = Config::load(&app.path).unwrap();
        assert!(loaded.profiles.is_empty());
        assert!(loaded.default_keep_alive.tcp_enabled);
        assert_eq!(
            loaded.default_shell_idle_timeout,
            ShellIdleTimeout::ThreeDays
        );
    }

    #[test]
    fn cli_and_shell_settings_clicks_persist_in_both_themes() {
        let root =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/cli-settings-tests");
        std::fs::create_dir_all(&root).unwrap();
        for light_theme in [false, true] {
            let temp = tempfile::tempdir_in(&root).unwrap();
            let ctx = egui::Context::default();
            let cc = eframe::CreationContext::_new_kittest(ctx.clone());
            let runtime = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .unwrap();
            let mut app = App::new(
                &cc,
                Config {
                    light_theme,
                    ..Default::default()
                },
                temp.path().join("config.json"),
                runtime,
                true,
                false,
            )
            .unwrap();
            assert!(!app.config.cli_enabled);
            let frame = |app: &mut App, events| {
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(500.0, 640.0),
                        )),
                        events,
                        focused: true,
                        ..Default::default()
                    },
                    |ui| {
                        app.draw_session_settings(ui);
                    },
                );
                output.textures_delta.clear();
                output
            };
            for enabled in [true, false] {
                let output = frame(&mut app, vec![]);
                let pos = output
                    .shapes
                    .iter()
                    .find_map(|s| crate::composer_icons::find_text(&s.shape, "启用命令行（CLI）"))
                    .unwrap()
                    .visual_bounding_rect()
                    .center();
                for pressed in [true, false] {
                    frame(
                        &mut app,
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
                let deadline = Instant::now() + Duration::from_secs(5);
                while app.config.cli_enabled != enabled {
                    app.poll_store(&ctx);
                    assert!(Instant::now() < deadline, "{}", app.message);
                    std::thread::sleep(Duration::from_millis(5));
                }
                assert_eq!(Config::load(&app.path).unwrap().cli_enabled, enabled);
            }
            use rshell_core::config::DefaultShell;
            assert_eq!(
                app.config.session_options.selected_shell(),
                DefaultShell::Builtin
            );
            for (current, choice, enabled) in [
                (
                    DefaultShell::Builtin.label(),
                    DefaultShell::GitBash.label(),
                    DefaultShell::GitBash,
                ),
                (
                    DefaultShell::GitBash.label(),
                    DefaultShell::PowerShell.label(),
                    DefaultShell::PowerShell,
                ),
                (
                    DefaultShell::PowerShell.label(),
                    DefaultShell::Builtin.label(),
                    DefaultShell::Builtin,
                ),
            ] {
                for label in [current, choice] {
                    let output = frame(&mut app, vec![]);
                    let pos = output
                        .shapes
                        .iter()
                        .filter_map(|s| crate::composer_icons::find_text(&s.shape, label))
                        .next_back()
                        .unwrap()
                        .visual_bounding_rect()
                        .center();
                    for pressed in [true, false] {
                        frame(
                            &mut app,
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
                let deadline = Instant::now() + Duration::from_secs(5);
                while app.config.session_options.selected_shell() != enabled {
                    app.poll_store(&ctx);
                    assert!(Instant::now() < deadline, "{}", app.message);
                    std::thread::sleep(Duration::from_millis(5));
                }
                assert_eq!(
                    Config::load(&app.path)
                        .unwrap()
                        .session_options
                        .selected_shell(),
                    enabled
                );
            }
        }
    }

    #[test]
    fn captures_consumed_key_persists_and_triggers_terminal_search() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/shortcut-tests");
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
        assert_eq!(
            app.config.shortcuts.search_terminal,
            rshell_core::config::KeyBinding::new("F", true, false, true)
        );
        app.shortcut_capture = Some(7);
        let key = || egui::Event::Key {
            key: egui::Key::A,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::CTRL,
        };
        let mut output = ctx.run_ui(
            egui::RawInput {
                events: vec![key()],
                ..Default::default()
            },
            |ui| {
                // Reproduce a focused widget handling the shortcut before the picker.
                assert!(ctx.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::A)));
                app.draw_shortcut_settings(ui);
            },
        );
        output.textures_delta.clear();
        assert!(app.shortcut_capture.is_none());
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.config.shortcuts.search_terminal.key != "A" {
            app.poll_store(&ctx);
            assert!(Instant::now() < deadline, "{}", app.message);
            std::thread::sleep(Duration::from_millis(5));
        }
        let config = Config::load(&app.path).unwrap();
        assert_eq!(
            config.shortcuts.search_terminal,
            rshell_core::config::KeyBinding::new("A", true, false, false)
        );
        let tab = &mut app.tabs[0];
        tab.connected = true;
        tab.focus = true;
        for events in [vec![], vec![key()]] {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(800.0, 600.0),
                    )),
                    events,
                    focused: true,
                    ..Default::default()
                },
                |ui| {
                    crate::terminal_view::show(ui, tab, &config, true);
                },
            );
            output.textures_delta.clear();
        }
        assert!(tab.show_search);
        assert!(
            !tab.test_sent
                .iter()
                .any(|command| matches!(command, ssh::Command::Input(_)))
        );
    }

    #[test]
    fn appearance_presets_accents_font_density_corner_icons_and_reset_persist() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/appearance-settings-tests");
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
        app.settings = true;
        app.settings_page = SettingsPage::Appearance;

        let frame = |app: &mut App, events| {
            let mut output = ctx.run_pass(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(1020.0, 920.0),
                    )),
                    events,
                    focused: true,
                    ..Default::default()
                },
                |ctx| app.draw_settings(ctx),
            );
            output.textures_delta.clear();
            output
        };
        let wait = |app: &mut App| {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !app.pending.is_empty() {
                app.poll_store(&ctx);
                assert!(Instant::now() < deadline, "{}", app.message);
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let click = |app: &mut App, label: &str| {
            frame(app, vec![]);
            let output = frame(app, vec![]);
            let pos = output
                .shapes
                .iter()
                .find_map(|s| crate::composer_icons::find_text(&s.shape, label))
                .unwrap_or_else(|| panic!("{label} not drawn"))
                .visual_bounding_rect()
                .center();
            for pressed in [true, false] {
                frame(
                    app,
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
            wait(app);
        };

        click(&mut app, "清朗极简");
        assert_eq!(app.config.ui_palette, UiPalette::Minimal);
        assert!(app.config.light_theme);

        click(&mut app, "翡翠绿");
        assert_eq!(app.config.ui_accent, UiAccent::Emerald);

        click(&mut app, "大");
        assert_eq!(app.config.ui_font_size, 16.0);

        // Scroll inside the right pane so lower segmented rows are inside the ScrollArea clip rect.
        let scroll_pos = egui::pos2(620.0, 480.0);
        for _ in 0..3 {
            frame(
                &mut app,
                vec![
                    egui::Event::PointerMoved(scroll_pos),
                    egui::Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: egui::vec2(0.0, -140.0),
                        modifiers: egui::Modifiers::NONE,
                        phase: egui::TouchPhase::Move,
                        source: egui::MouseWheelSource::Unknown,
                    },
                ],
            );
        }

        click(&mut app, "舒展宽松");
        assert_eq!(app.config.ui_density, UiDensity::Relaxed);

        click(&mut app, "柔和");
        assert_eq!(app.config.ui_corner, UiCornerStyle::Soft);

        click(&mut app, "彩色徽章");
        assert_eq!(app.config.sidebar_icon_style, SidebarIconStyle::ColorBadge);

        let disk = Config::load(&app.path).unwrap();
        assert_eq!(disk.ui_palette, UiPalette::Minimal);
        assert!(disk.light_theme);
        assert_eq!(disk.ui_accent, UiAccent::Emerald);
        assert_eq!(disk.ui_font_size, 16.0);
        assert_eq!(disk.ui_density, UiDensity::Relaxed);
        assert_eq!(disk.ui_corner, UiCornerStyle::Soft);
        assert_eq!(disk.sidebar_icon_style, SidebarIconStyle::ColorBadge);

        for _ in 0..4 {
            frame(
                &mut app,
                vec![
                    egui::Event::PointerMoved(scroll_pos),
                    egui::Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: egui::vec2(0.0, 180.0),
                        modifiers: egui::Modifiers::NONE,
                        phase: egui::TouchPhase::Move,
                        source: egui::MouseWheelSource::Unknown,
                    },
                ],
            );
        }
        click(&mut app, "恢复默认风格");
        let defaults = Config::default();
        assert_eq!(app.config.ui_palette, defaults.ui_palette);
        assert_eq!(app.config.light_theme, defaults.light_theme);
        assert_eq!(app.config.ui_accent, defaults.ui_accent);
        assert_eq!(app.config.ui_font_size, defaults.ui_font_size);
        assert_eq!(app.config.ui_density, defaults.ui_density);
        assert_eq!(app.config.ui_corner, defaults.ui_corner);
        assert_eq!(app.config.sidebar_icon_style, defaults.sidebar_icon_style);
    }

    #[test]
    fn terminal_settings_page_switches_from_nav_and_toggles_antialiasing() {
        let root = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/terminal-settings-tests");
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
        assert!(app.config.terminal_antialiasing);
        app.settings = true;
        app.settings_page = SettingsPage::Appearance;

        let frame = |app: &mut App, events| {
            let mut output = ctx.run_pass(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(960.0, 800.0),
                    )),
                    events,
                    focused: true,
                    ..Default::default()
                },
                |ctx| app.draw_settings(ctx),
            );
            output.textures_delta.clear();
            output
        };

        // 从左侧导航切换到「终端显示」
        frame(&mut app, vec![]);
        let output = frame(&mut app, vec![]);
        let nav_pos = output
            .shapes
            .iter()
            .find_map(|s| crate::composer_icons::find_text(&s.shape, "终端显示"))
            .expect("左侧导航应绘制终端显示")
            .visual_bounding_rect()
            .center();
        for pressed in [true, false] {
            frame(
                &mut app,
                vec![
                    egui::Event::PointerMoved(nav_pos),
                    egui::Event::PointerButton {
                        pos: nav_pos,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
            );
        }
        assert_eq!(app.settings_page, SettingsPage::Terminal);

        for expected in [false, true] {
            let output = frame(&mut app, vec![]);
            let pos = output
                .shapes
                .iter()
                .find_map(|s| {
                    crate::composer_icons::find_text(
                        &s.shape,
                        "启用文字抗锯齿（DirectWrite / LCD 次像素）",
                    )
                })
                .expect("终端抗锯齿开关应已绘制")
                .visual_bounding_rect()
                .center();
            for pressed in [true, false] {
                frame(
                    &mut app,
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
            let deadline = Instant::now() + Duration::from_secs(5);
            while app.config.terminal_antialiasing != expected {
                app.poll_store(&ctx);
                assert!(Instant::now() < deadline, "{}", app.message);
                std::thread::sleep(Duration::from_millis(5));
            }
            assert_eq!(
                Config::load(&app.path).unwrap().terminal_antialiasing,
                expected
            );
        }
    }

    #[test]
    fn session_settings_applies_cli_skill_locally_in_background() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target");
        let temp = tempfile::tempdir_in(root).unwrap();
        let fake_home = temp.path().join("home");
        std::fs::create_dir_all(&fake_home).unwrap();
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
        app.cli_skill.home_override = Some(fake_home.clone());
        let frame = |app: &mut App, events| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(520.0, 640.0),
                    )),
                    events,
                    focused: true,
                    ..Default::default()
                },
                |ui| app.draw_session_settings(ui),
            );
            output.textures_delta.clear();
            output
        };
        frame(&mut app, vec![]);
        let output = frame(&mut app, vec![]);
        let pos = output
            .shapes
            .iter()
            .find_map(|s| crate::composer_icons::find_text(&s.shape, "一键应用 Skill 到本机"))
            .expect("missing apply skill button")
            .visual_bounding_rect()
            .center();
        for pressed in [true, false] {
            frame(
                &mut app,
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
        let deadline = Instant::now() + Duration::from_secs(5);
        while app.cli_skill.busy() || app.cli_skill.status.is_empty() {
            app.poll_cli_skill_install();
            assert!(Instant::now() < deadline, "{}", app.cli_skill.error);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(app.cli_skill.error.is_empty(), "{}", app.cli_skill.error);
        assert!(app.cli_skill.status.contains("4 个目录"));
        for target in rshell_core::cli_skill::SkillTarget::DEFAULT_SELECTED {
            assert!(target.install_dir(&fake_home).join("SKILL.md").is_file());
        }
    }
}
