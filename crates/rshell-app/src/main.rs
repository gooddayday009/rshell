#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod brand;
mod composer_icons;
mod dock_layout;
mod i18n;
mod terminal_appearance;
#[cfg(windows)]
mod terminal_dwrite;
#[cfg(windows)]
mod terminal_renderer;
mod terminal_view;
mod tunnel_view;
mod ui_appearance;

use anyhow::{Context, Result};
use directories::ProjectDirs;
use eframe::egui;
use rshell_core::config::Config;
use std::{fs, path::PathBuf};

fn main() {
    if let Err(error) = run() {
        eprintln!("RShell: {error:#}");
        #[cfg(windows)]
        if !std::env::args_os().any(|arg| {
            arg == "--smoke-test"
                || arg == "--agent-mcp"
                || arg == "--mcp-server"
                || arg == rshell_core::windows_usb_key::PROVISION_CLI_FLAG
        }) {
            show_error(&format!("RShell 启动失败\n\n{error:#}"));
        }
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--mcp-server")
    {
        #[cfg(windows)]
        {
            let args: Vec<_> = std::env::args_os().skip(2).collect();
            let [connection, id, config, directory] = args.as_slice() else {
                anyhow::bail!("用法：rshell --mcp-server --connection <UUID> --config-dir <目录>");
            };
            anyhow::ensure!(
                connection == "--connection" && config == "--config-dir",
                "MCP 参数无效"
            );
            let id = uuid::Uuid::parse_str(id.to_str().context("MCP 连接 ID 无效")?)?;
            let directory = PathBuf::from(directory);
            anyhow::ensure!(directory.is_absolute(), "MCP 配置目录必须为绝对路径");
            return rshell_core::mcp::serve_stdio(&directory, id);
        }
        #[cfg(not(windows))]
        anyhow::bail!("外部 MCP 当前支持 Windows x64");
    }
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == rshell_core::windows_usb_key::PROVISION_CLI_FLAG)
    {
        let args: Vec<_> = std::env::args_os().skip(2).collect();
        return rshell_core::windows_usb_key::run_elevated_usb_provision_cli(&args);
    }
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--apply-update")
    {
        return rshell_core::update::apply_update(&std::env::args_os().skip(2).collect::<Vec<_>>());
    }
    if std::env::args().any(|arg| arg == "--agent-mcp") {
        return rshell_core::claude_agent::serve_stdio();
    }
    let dir = match std::env::var_os("RSHELL_CONFIG_DIR") {
        Some(path) => PathBuf::from(path),
        None => ProjectDirs::from("com", "RShell", "RShell")
            .context("找不到用户配置目录")?
            .config_dir()
            .to_path_buf(),
    };
    fs::create_dir_all(&dir)?;
    let instance = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("instance.lock"))?;
    instance
        .try_lock()
        .context("RShell 已在运行，或无法锁定配置目录")?;
    let path = dir.join("config.json");
    let mut config = Config::load(&path)?;
    let has_saved_language = fs::read_to_string(&path)
        .ok()
        .and_then(|raw| serde_json::from_str::<serde_json::Value>(&raw).ok())
        .and_then(|value| value.get("language").cloned())
        .is_some();
    if !has_saved_language {
        config.language = i18n::detect_system_language();
    }
    i18n::set_language(config.language);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()?;
    let demo = std::env::args().any(|arg| arg == "--demo");
    let smoke = std::env::args().any(|arg| arg == "--smoke-test");
    let full_hd_capture = smoke && std::env::var_os("RSHELL_SCREENSHOT").is_some();
    let initial_size = if smoke
        && std::env::args()
            .any(|arg| arg == "--smoke-mcp-settings" || arg == "--smoke-encryption-narrow")
    {
        [800.0, 520.0]
    } else if full_hd_capture {
        [1920.0, 1080.0]
    } else {
        [1180.0, 780.0]
    };
    let options = eframe::NativeOptions {
        clipboard_shortcuts: false,
        wgpu_options: wgpu_options(),
        viewport: egui::ViewportBuilder::default()
            .with_title("RShell · Rust SSH Client")
            .with_inner_size(initial_size)
            .with_decorations(false)
            .with_icon(brand::window_icon())
            .with_min_inner_size([800.0, 520.0]),
        ..Default::default()
    };
    eframe::run_native(
        "RShell",
        options,
        Box::new(move |cc| {
            install_fonts(&cc.egui_ctx, config.ui_font);
            Ok(Box::new(app::App::new(
                cc, config, path, runtime, demo, smoke,
            )?))
        }),
    )
    .map_err(|e| anyhow::anyhow!("原生窗口或图形后端初始化失败：{e}"))?;
    drop(instance);
    Ok(())
}

fn wgpu_options() -> eframe::WgpuConfiguration {
    let mut config = eframe::WgpuConfiguration::default();
    #[cfg(windows)]
    if let eframe::egui_wgpu::WgpuSetup::CreateNew(ref mut setup) = config.wgpu_setup {
        // Prefer DX12 by default on Windows to avoid loading stale/faulty Vulkan ICDs
        // (e.g. older Intel igvk64.dll) during instance/adapter probing.
        setup.instance_descriptor.backends =
            eframe::wgpu::Backends::from_env().unwrap_or(eframe::wgpu::Backends::DX12);
        let prev_device_descriptor = std::sync::Arc::clone(&setup.device_descriptor);
        setup.device_descriptor = std::sync::Arc::new(move |adapter| {
            let mut desc = prev_device_descriptor(adapter);
            if adapter
                .features()
                .contains(eframe::wgpu::Features::DUAL_SOURCE_BLENDING)
            {
                desc.required_features |= eframe::wgpu::Features::DUAL_SOURCE_BLENDING;
            }
            desc
        });
    }
    config
}

fn crisp_font_tweak() -> egui::FontTweak {
    egui::FontTweak {
        hinting: Some(true),
        hinting_target: egui::epaint::text::HintingTarget::Smooth(
            egui::epaint::text::SmoothHinting {
                light: false,
                symmetric_rendering: false,
                preserve_linear_metrics: false,
            },
        ),
        subpixel_binning: Some(false),
        ..Default::default()
    }
}

fn bold_variable_font_tweak() -> egui::FontTweak {
    let mut tweak = crisp_font_tweak();
    tweak.coords = egui::epaint::text::VariationCoords::new([(b"wght", 700.0)]);
    tweak
}

fn install_fonts(ctx: &egui::Context, ui_font: rshell_core::config::UiFont) {
    let crisp = crisp_font_tweak();
    let bold_var = bold_variable_font_tweak();
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "geist".into(),
        egui::FontData::from_static(include_bytes!("../assets/fonts/Geist-Variable.ttf"))
            .tweak(crisp.clone())
            .into(),
    );
    fonts.font_data.insert(
        "geist_mono".into(),
        egui::FontData::from_static(include_bytes!("../assets/fonts/GeistMono-Variable.ttf"))
            .tweak(crisp.clone())
            .into(),
    );
    fonts.font_data.insert(
        "geist_mono_bold".into(),
        egui::FontData::from_static(include_bytes!("../assets/fonts/GeistMono-Variable.ttf"))
            .tweak(bold_var.clone())
            .into(),
    );
    fonts
        .families
        .entry(egui::FontFamily::Proportional)
        .or_default()
        .insert(0, "geist".into());
    fonts
        .families
        .entry(egui::FontFamily::Monospace)
        .or_default()
        .insert(0, "geist_mono".into());
    fonts.families.insert(
        egui::FontFamily::Name("geist_mono_bold".into()),
        vec!["geist_mono_bold".into(), "geist_mono".into()],
    );
    let windows = std::env::var_os("WINDIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("C:\\Windows"));
    for (font, name, files) in [
        (
            rshell_core::config::TerminalFont::FiraCode,
            "fira_code",
            &["FiraCode-Regular.ttf"][..],
        ),
        (
            rshell_core::config::TerminalFont::JetBrainsMono,
            "jetbrains_mono",
            &["JetBrainsMono-Regular.ttf"][..],
        ),
        (
            rshell_core::config::TerminalFont::CascadiaCode,
            "cascadia_code",
            &["CascadiaCode.ttf", "CascadiaMono.ttf"][..],
        ),
        (
            rshell_core::config::TerminalFont::Consolas,
            "consolas",
            &["consola.ttf"][..],
        ),
    ] {
        let regular = files
            .iter()
            .flat_map(|file| terminal_appearance::font_paths(file))
            .find_map(|path| fs::read(path).ok())
            .map(|bytes| egui::FontData::from_owned(bytes).tweak(crisp.clone()));
        if let Some(regular_data) = regular {
            fonts
                .font_data
                .insert(name.into(), regular_data.clone().into());
            fonts.families.insert(
                egui::FontFamily::Name(name.into()),
                vec![name.into(), "geist_mono".into()],
            );
            let bold_name = terminal_appearance::bold_family_name(font);
            let bold_data = terminal_appearance::bold_font_files(font)
                .iter()
                .flat_map(|file| terminal_appearance::font_paths(file))
                .find_map(|path| fs::read(path).ok())
                .map(|bytes| egui::FontData::from_owned(bytes).tweak(crisp.clone()))
                .or_else(|| {
                    terminal_appearance::supports_variable_bold(font)
                        .then(|| regular_data.tweak(bold_var.clone()))
                });
            if let Some(bold_data) = bold_data {
                fonts.font_data.insert(bold_name.into(), bold_data.into());
                fonts.families.insert(
                    egui::FontFamily::Name(bold_name.into()),
                    vec![bold_name.into(), name.into(), "geist_mono_bold".into()],
                );
            }
        }
    }
    for (font, _, name) in terminal_appearance::FONTS {
        fonts
            .families
            .entry(egui::FontFamily::Name((*name).into()))
            .or_insert_with(|| vec!["geist_mono".into()]);
        fonts
            .families
            .entry(egui::FontFamily::Name(
                terminal_appearance::bold_family_name(*font).into(),
            ))
            .or_insert_with(|| vec!["geist_mono_bold".into(), "geist_mono".into()]);
    }
    let cjk_paths: Vec<PathBuf> = if cfg!(target_os = "macos") {
        [
            "/System/Library/Fonts/PingFang.ttc",
            "/System/Library/Fonts/STHeiti Light.ttc",
        ]
        .iter()
        .map(PathBuf::from)
        .collect()
    } else {
        ["msyh.ttc", "simhei.ttf", "simsun.ttc"]
            .iter()
            .map(|file| windows.join("Fonts").join(file))
            .collect()
    };
    let cjk_bold_paths: Vec<PathBuf> = if cfg!(target_os = "macos") {
        Vec::new()
    } else {
        ["msyhbd.ttc"]
            .iter()
            .map(|file| windows.join("Fonts").join(file))
            .collect()
    };
    let has_cjk_bold = cjk_bold_paths.into_iter().any(|path| {
        if let Ok(bytes) = fs::read(path) {
            fonts.font_data.insert(
                "cjk_bold".into(),
                egui::FontData::from_owned(bytes)
                    .tweak(crisp.clone())
                    .into(),
            );
            true
        } else {
            false
        }
    });
    for path in cjk_paths {
        if let Ok(bytes) = fs::read(&path) {
            // YaHei UI is the second face. Keep the original face for terminal cells.
            let mut data = egui::FontData::from_owned(bytes).tweak(crisp.clone());
            fonts.font_data.insert("cjk".into(), data.clone().into());
            fonts
                .families
                .entry(egui::FontFamily::Monospace)
                .or_default()
                .push("cjk".into());
            let bytes = data.font.as_ref().as_ref();
            if path.ends_with("msyh.ttc")
                && bytes.starts_with(b"ttcf")
                && bytes.get(8..12).is_some_and(|n| n >= &[0, 0, 0, 2][..])
            {
                data.index = 1;
            }
            fonts.font_data.insert("cjk_ui".into(), data.into());
            let family = fonts
                .families
                .entry(egui::FontFamily::Proportional)
                .or_default();
            if ui_font == rshell_core::config::UiFont::System {
                family.insert(0, "cjk_ui".into());
            } else {
                family.push("cjk_ui".into());
            }
            for (font, _, name) in terminal_appearance::FONTS {
                fonts
                    .families
                    .entry(egui::FontFamily::Name((*name).into()))
                    .or_default()
                    .push("cjk".into());
                let bold_family = fonts
                    .families
                    .entry(egui::FontFamily::Name(
                        terminal_appearance::bold_family_name(*font).into(),
                    ))
                    .or_default();
                if has_cjk_bold {
                    bold_family.push("cjk_bold".into());
                }
                bold_family.push("cjk".into());
            }
            break;
        }
    }
    ctx.set_fonts(fonts);
}

#[cfg(windows)]
fn show_error(message: &str) {
    #[link(name = "user32")]
    unsafe extern "system" {
        fn MessageBoxW(
            hwnd: *mut std::ffi::c_void,
            text: *const u16,
            caption: *const u16,
            kind: u32,
        ) -> i32;
    }
    let text: Vec<u16> = message.encode_utf16().chain(Some(0)).collect();
    let title: Vec<u16> = "RShell".encode_utf16().chain(Some(0)).collect();
    // Both buffers are NUL terminated and live for the synchronous Windows call.
    unsafe {
        MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), 0x10);
    }
}
