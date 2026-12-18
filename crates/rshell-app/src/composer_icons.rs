//! Lucide icons used by dbx, rendered natively. See assets/lucide/LICENSE.
use eframe::egui;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Connected,
    Disconnected,
    Connecting,
    Folder,
    FolderOpen,
    FolderPlus,
    ChevronRight,
    ChevronDown,
    GripVertical,
    File,
    Plus,
    X,
    Agent,
    Ask,
    Model,
    Help,
    Send,
    History,
    Search,
    Reconnect,
    Disconnect,
    Settings,
    Terminal,
    Server,
    Network,
    SplitColumns,
    SplitRows,
    Copy,
    Transfer,
    QuickList,
    Palette,
    Keyboard,
    Check,
    Reset,
    ShieldCheck,
    KeyRound,
    Lock,
    Usb,
    HardDriveDownload,
    HardDriveUpload,
}

#[cfg(test)]
pub fn find_text<'a>(shape: &'a egui::Shape, text: &str) -> Option<&'a egui::epaint::TextShape> {
    match shape {
        egui::Shape::Text(s) if s.galley.job.text == text => Some(s),
        egui::Shape::Vec(shapes) => shapes.iter().find_map(|s| find_text(s, text)),
        _ => None,
    }
}

pub fn image_sized(icon: Icon, size: f32, color: egui::Color32) -> egui::Image<'static> {
    let source = match icon {
        Icon::Connected => egui::include_image!("../assets/lucide/connected.svg"),
        Icon::Disconnected => egui::include_image!("../assets/lucide/disconnected.svg"),
        Icon::Connecting => egui::include_image!("../assets/lucide/connecting.svg"),
        Icon::Folder => egui::include_image!("../assets/lucide/folder.svg"),
        Icon::FolderOpen => egui::include_image!("../assets/lucide/folder-open.svg"),
        Icon::FolderPlus => egui::include_image!("../assets/lucide/folder-plus.svg"),
        Icon::ChevronRight => egui::include_image!("../assets/lucide/chevron-right.svg"),
        Icon::ChevronDown => egui::include_image!("../assets/lucide/chevron-down.svg"),
        Icon::GripVertical => egui::include_image!("../assets/lucide/grip-vertical.svg"),
        Icon::File => egui::include_image!("../assets/lucide/file.svg"),
        Icon::Plus => egui::include_image!("../assets/lucide/plus.svg"),
        Icon::X => egui::include_image!("../assets/lucide/x.svg"),
        Icon::Agent => egui::include_image!("../assets/lucide/bot.svg"),
        Icon::Ask => egui::include_image!("../assets/lucide/message-square-plus.svg"),
        Icon::Model => egui::include_image!("../assets/lucide/cpu.svg"),
        Icon::Help => egui::include_image!("../assets/lucide/circle-question-mark.svg"),
        Icon::Send => egui::include_image!("../assets/lucide/arrow-up.svg"),
        Icon::History => egui::include_image!("../assets/lucide/history.svg"),
        Icon::Search => egui::include_image!("../assets/lucide/search.svg"),
        Icon::Reconnect => egui::include_image!("../assets/lucide/rotate-cw.svg"),
        Icon::Disconnect => egui::include_image!("../assets/lucide/unplug.svg"),
        Icon::Settings => egui::include_image!("../assets/lucide/sliders-horizontal.svg"),
        Icon::Terminal => egui::include_image!("../assets/lucide/square-terminal.svg"),
        Icon::Server => egui::include_image!("../assets/lucide/server.svg"),
        Icon::Network => egui::include_image!("../assets/lucide/network.svg"),
        Icon::SplitColumns => egui::include_image!("../assets/lucide/columns-2.svg"),
        Icon::SplitRows => egui::include_image!("../assets/lucide/rows-2.svg"),
        Icon::Copy => egui::include_image!("../assets/lucide/copy.svg"),
        Icon::Transfer => egui::include_image!("../assets/lucide/arrow-up-down.svg"),
        Icon::QuickList => egui::include_image!("../assets/lucide/pin.svg"),
        Icon::Palette => egui::include_image!("../assets/lucide/palette.svg"),
        Icon::Keyboard => egui::include_image!("../assets/lucide/keyboard.svg"),
        Icon::Check => egui::include_image!("../assets/lucide/check.svg"),
        Icon::Reset => egui::include_image!("../assets/lucide/rotate-ccw.svg"),
        Icon::ShieldCheck => egui::include_image!("../assets/lucide/shield-check.svg"),
        Icon::KeyRound => egui::include_image!("../assets/lucide/key-round.svg"),
        Icon::Lock => egui::include_image!("../assets/lucide/lock.svg"),
        Icon::Usb => egui::include_image!("../assets/lucide/usb.svg"),
        Icon::HardDriveDownload => egui::include_image!("../assets/lucide/hard-drive-download.svg"),
        Icon::HardDriveUpload => egui::include_image!("../assets/lucide/hard-drive-upload.svg"),
    };
    egui::Image::new(source)
        .fit_to_exact_size(egui::vec2(size, size))
        .tint(color)
}

pub fn image(icon: Icon, color: egui::Color32) -> egui::Image<'static> {
    image_sized(icon, 14.0, color)
}

pub fn icon_button(ui: &mut egui::Ui, icon: Icon, zoom: f32) -> egui::Response {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(26.0 * zoom, 24.0 * zoom), egui::Sense::click());
    if response.hovered() && ui.is_enabled() {
        ui.painter().rect_filled(
            rect,
            6.0,
            if response.is_pointer_button_down_on() {
                ui.visuals().widgets.active.weak_bg_fill
            } else {
                ui.visuals().widgets.hovered.weak_bg_fill
            },
        );
    }
    let tint = if !ui.is_enabled() {
        ui.visuals().weak_text_color().gamma_multiply(0.45)
    } else if response.hovered() {
        ui.visuals().strong_text_color()
    } else {
        ui.visuals().text_color()
    };
    let icon_px = 14.0 * zoom;
    image_sized(icon, icon_px, tint).paint_at(
        ui,
        egui::Rect::from_center_size(rect.center(), egui::vec2(icon_px, icon_px)),
    );
    response
}

pub fn send_button(ui: &mut egui::Ui, enabled: bool, accent: egui::Color32) -> egui::Response {
    ui.add_enabled_ui(enabled, |ui| {
        let (_, rect) = ui.allocate_space(egui::vec2(26.0, 26.0));
        let response = ui.interact(rect, egui::Id::unique("ai_send"), egui::Sense::click());
        let fill = if enabled {
            accent
        } else {
            accent.gamma_multiply(0.45)
        };
        ui.painter().rect_filled(rect, 13.0, fill);
        let icon_fg = crate::ui_appearance::text_on([accent.r(), accent.g(), accent.b()]);
        image(
            Icon::Send,
            if enabled {
                icon_fg
            } else {
                ui.visuals().weak_text_color()
            },
        )
        .paint_at(ui, rect.shrink(5.0));
        response
            .on_hover_text("发送 · Enter")
            .on_disabled_hover_text("输入内容后发送")
    })
    .inner
}

const BADGE_PALETTE: &[[u8; 3]] = &[
    [37, 99, 235],
    [5, 150, 105],
    [79, 70, 229],
    [217, 119, 6],
    [13, 148, 136],
    [225, 29, 72],
];

/// 原生矢量绘制彩色首字项目徽章（遵循 AGENTS.md 规范，不使用彩色 Emoji 字体）。
pub fn paint_color_badge(
    ui: &egui::Ui,
    rect: egui::Rect,
    label: &str,
    corner_radius: u8,
    fallback: char,
) {
    let first = label
        .trim()
        .chars()
        .find(|c| !c.is_whitespace())
        .unwrap_or(fallback);
    let glyph = if first.is_ascii_alphabetic() {
        first.to_ascii_uppercase().to_string()
    } else {
        first.to_string()
    };
    let mut hash = 2166136261u32;
    for byte in label.trim().as_bytes() {
        hash ^= u32::from(*byte);
        hash = hash.wrapping_mul(16777619);
    }
    let rgb = BADGE_PALETTE[(hash as usize) % BADGE_PALETTE.len()];
    let fill = egui::Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
    let painter = ui.painter_at(rect.expand(1.0));
    painter.rect_filled(rect, egui::CornerRadius::same(corner_radius), fill);
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        glyph,
        egui::FontId::proportional((rect.height() * 0.64).clamp(9.0, 16.0)),
        egui::Color32::WHITE,
    );
}
