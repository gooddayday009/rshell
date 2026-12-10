//! Lucide icons used by dbx, rendered natively. See assets/lucide/LICENSE.
use eframe::egui;

pub enum Icon {
    Connected,
    Disconnected,
    Connecting,
    Folder,
    FolderOpen,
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
}

#[cfg(test)]
pub fn find_text<'a>(shape: &'a egui::Shape, text: &str) -> Option<&'a egui::epaint::TextShape> {
    match shape {
        egui::Shape::Text(s) if s.galley.job.text == text => Some(s),
        egui::Shape::Vec(shapes) => shapes.iter().find_map(|s| find_text(s, text)),
        _ => None,
    }
}

pub fn image(icon: Icon, color: egui::Color32) -> egui::Image<'static> {
    let source = match icon {
        Icon::Connected => egui::include_image!("../assets/lucide/connected.svg"),
        Icon::Disconnected => egui::include_image!("../assets/lucide/disconnected.svg"),
        Icon::Connecting => egui::include_image!("../assets/lucide/connecting.svg"),
        Icon::Folder => egui::include_image!("../assets/lucide/folder.svg"),
        Icon::FolderOpen => egui::include_image!("../assets/lucide/folder-open.svg"),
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
    };
    egui::Image::new(source)
        .fit_to_exact_size(egui::vec2(14.0, 14.0))
        .tint(color)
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
        image(
            Icon::Send,
            if enabled {
                egui::Color32::WHITE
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
