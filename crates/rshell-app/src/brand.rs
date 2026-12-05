//! RShell 原生品牌图标：直接复用仓库内置的 `assets/rshell-icon.png`，保持与 exe / 任务栏图标一致。
use eframe::egui;

const ICON_PNG: &[u8] = include_bytes!("../assets/rshell-icon.png");

pub fn window_icon() -> egui::IconData {
    let img = image::load_from_memory(ICON_PNG)
        .expect("embedded rshell-icon.png must be valid")
        .to_rgba8();
    let (width, height) = img.dimensions();
    egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    }
}

pub fn logo_image(ctx: &egui::Context) -> egui::Image<'static> {
    let id = egui::Id::unique("rshell_brand_logo_texture");
    let handle = ctx
        .data(|d| d.get_temp::<egui::TextureHandle>(id))
        .unwrap_or_else(|| {
            let icon = window_icon();
            let color_image = egui::ColorImage::from_rgba_unmultiplied(
                [icon.width as usize, icon.height as usize],
                &icon.rgba,
            );
            let tex = ctx.load_texture(
                "rshell_brand_logo",
                color_image,
                egui::TextureOptions::LINEAR,
            );
            ctx.data_mut(|d| d.insert_temp(id, tex.clone()));
            tex
        });
    egui::Image::from_texture(&handle).fit_to_exact_size(egui::vec2(20.0, 20.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_icon_decodes_to_nonempty_rgba() {
        let icon = window_icon();
        assert!(icon.width > 0 && icon.height > 0);
        assert_eq!(icon.rgba.len(), (icon.width * icon.height * 4) as usize);
    }

    #[test]
    fn logo_image_loads_without_png_image_loader() {
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let resp = ui.add(logo_image(ui.ctx()));
            assert_eq!(resp.rect.size(), egui::vec2(20.0, 20.0));
        });
        assert!(!output.textures_delta.set.is_empty());
        output.textures_delta.clear();
    }
}
