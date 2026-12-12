use eframe::egui::{self, Color32};
use rshell_core::config::{Config, UiAccent, UiCornerStyle, UiDensity, UiPalette};

#[derive(Clone, Copy)]
pub struct ThemePreset {
    pub palette: UiPalette,
    pub light_theme: bool,
    pub title: &'static str,
    pub subtitle: &'static str,
    pub preview_sidebar: [u8; 3],
    pub preview_canvas: [u8; 3],
    pub preview_card: [u8; 3],
    pub preview_border: [u8; 3],
    pub preview_bar: [u8; 3],
}

pub const THEME_PRESETS: &[ThemePreset] = &[
    ThemePreset {
        palette: UiPalette::Minimal,
        light_theme: true,
        title: "清朗极简",
        subtitle: "T3 / Linear 浅色工作台",
        preview_sidebar: [232, 235, 240],
        preview_canvas: [246, 247, 249],
        preview_card: [255, 255, 255],
        preview_border: [223, 227, 234],
        preview_bar: [55, 65, 81],
    },
    ThemePreset {
        palette: UiPalette::Midnight,
        light_theme: false,
        title: "午夜深空",
        subtitle: "低疲劳暗色工程界面",
        preview_sidebar: [16, 20, 29],
        preview_canvas: [12, 15, 22],
        preview_card: [22, 28, 40],
        preview_border: [40, 50, 68],
        preview_bar: [107, 118, 138],
    },
    ThemePreset {
        palette: UiPalette::WarmPaper,
        light_theme: true,
        title: "暖纸护眼",
        subtitle: "温润米白羊皮纸调",
        preview_sidebar: [235, 227, 211],
        preview_canvas: [246, 241, 231],
        preview_card: [252, 250, 244],
        preview_border: [221, 210, 191],
        preview_bar: [87, 75, 60],
    },
    ThemePreset {
        palette: UiPalette::CoolSlate,
        light_theme: true,
        title: "石墨冷灰",
        subtitle: "冷静专业蓝灰质感",
        preview_sidebar: [222, 230, 240],
        preview_canvas: [239, 244, 249],
        preview_card: [250, 252, 255],
        preview_border: [203, 213, 225],
        preview_bar: [62, 78, 99],
    },
];

pub type AccentSpec = (UiAccent, &'static str, [u8; 3], [u8; 3], [u8; 3]);

pub const ACCENTS: &[AccentSpec] = &[
    (
        UiAccent::Ink,
        "墨黑默认",
        [24, 24, 27],
        [24, 24, 27],
        [226, 232, 240],
    ),
    (
        UiAccent::Cobalt,
        "钴蓝",
        [37, 99, 235],
        [37, 99, 235],
        [59, 130, 246],
    ),
    (
        UiAccent::Indigo,
        "靛紫",
        [79, 70, 229],
        [79, 70, 229],
        [129, 140, 248],
    ),
    (
        UiAccent::Emerald,
        "翡翠绿",
        [5, 150, 105],
        [5, 150, 105],
        [52, 211, 153],
    ),
    (
        UiAccent::Amber,
        "琥珀橙",
        [217, 119, 6],
        [217, 119, 6],
        [245, 158, 11],
    ),
    (
        UiAccent::Rose,
        "玫瑰红",
        [225, 29, 72],
        [225, 29, 72],
        [251, 113, 133],
    ),
];

pub const PALETTES: &[(UiPalette, &str, [u8; 3])] = &[
    (UiPalette::Minimal, "清朗极简", [246, 247, 249]),
    (UiPalette::Midnight, "午夜深空", [20, 25, 35]),
    (UiPalette::WarmPaper, "暖纸护眼", [246, 241, 231]),
    (UiPalette::CoolSlate, "石墨冷灰", [228, 234, 242]),
    (UiPalette::Rshell, "RShell 默认", [44, 99, 183]),
    (UiPalette::Pearl, "洁白", [255, 255, 255]),
    (UiPalette::Mist, "雾灰", [228, 234, 242]),
    (UiPalette::Graphite, "钛灰", [216, 220, 228]),
    (UiPalette::Cobalt, "钴蓝", [216, 230, 247]),
    (UiPalette::Sage, "青绿", [219, 233, 226]),
    (UiPalette::Amber, "暖黄", [244, 228, 184]),
    (UiPalette::Blush, "樱粉", [244, 217, 230]),
    (UiPalette::VsCode, "VS Code", [0, 122, 204]),
    (UiPalette::Idea, "IDEA", [75, 110, 175]),
    (UiPalette::Xcode, "Xcode", [10, 132, 255]),
    (UiPalette::JetBrains, "JetBrains", [123, 97, 255]),
    (UiPalette::Cursor, "Cursor", [107, 164, 255]),
    (UiPalette::Claude, "Claude Code", [196, 122, 80]),
    (UiPalette::Custom, "自定义", [23, 23, 23]),
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Colors {
    pub background: [u8; 3],
    pub foreground: [u8; 3],
    pub primary: [u8; 3],
    pub border: [u8; 3],
    pub sidebar: [u8; 3],
}

pub fn colors(config: &Config, dark: bool) -> Colors {
    use UiPalette::*;
    let (background, foreground, base_primary, border, sidebar) = match (config.ui_palette, dark) {
        (Minimal, false) => (
            [255, 255, 255],
            [17, 24, 39],
            [24, 24, 27],
            [225, 229, 235],
            [243, 244, 246],
        ),
        (Minimal, true) => (
            [20, 22, 26],
            [229, 231, 235],
            [228, 231, 236],
            [52, 56, 65],
            [15, 17, 21],
        ),
        (Midnight, false) => (
            [247, 249, 252],
            [24, 33, 47],
            [24, 24, 27],
            [208, 216, 227],
            [237, 241, 247],
        ),
        (Midnight, true) => (
            [20, 25, 35],
            [226, 232, 240],
            [226, 232, 240],
            [42, 52, 68],
            [15, 19, 28],
        ),
        (WarmPaper, false) => (
            [251, 248, 241],
            [46, 39, 31],
            [46, 39, 31],
            [221, 210, 191],
            [239, 232, 218],
        ),
        (WarmPaper, true) => (
            [33, 30, 26],
            [225, 217, 203],
            [225, 217, 203],
            [74, 67, 57],
            [27, 24, 21],
        ),
        (CoolSlate, false) => (
            [248, 250, 252],
            [30, 41, 59],
            [30, 41, 59],
            [203, 213, 225],
            [228, 234, 242],
        ),
        (CoolSlate, true) => (
            [23, 29, 39],
            [216, 224, 235],
            [216, 224, 235],
            [56, 68, 84],
            [18, 23, 32],
        ),
        (Rshell, false) => (
            [247, 249, 252],
            [30, 41, 59],
            [37, 99, 235],
            [203, 213, 225],
            [238, 242, 248],
        ),
        (Rshell, true) => (
            [17, 21, 30],
            [220, 226, 236],
            [59, 130, 246],
            [42, 52, 68],
            [13, 16, 23],
        ),
        (Pearl, false) => (
            [255, 255, 255],
            [10, 10, 10],
            [23, 23, 23],
            [229, 229, 229],
            [250, 250, 250],
        ),
        (Pearl, true) => (
            [19, 20, 22],
            [215, 215, 219],
            [208, 208, 214],
            [110, 110, 114],
            [25, 25, 28],
        ),
        (Mist, false) => (
            [250, 251, 253],
            [40, 44, 52],
            [46, 95, 166],
            [208, 215, 224],
            [239, 242, 246],
        ),
        (Mist, true) => (
            [31, 33, 37],
            [202, 206, 214],
            [157, 177, 205],
            [72, 76, 84],
            [34, 37, 42],
        ),
        (Graphite, false) => (
            [249, 250, 252],
            [42, 45, 51],
            [72, 80, 93],
            [210, 215, 224],
            [235, 238, 243],
        ),
        (Graphite, true) => (
            [30, 32, 36],
            [198, 201, 207],
            [174, 181, 192],
            [72, 76, 84],
            [33, 35, 40],
        ),
        (Cobalt, false) => (
            [247, 250, 253],
            [32, 43, 58],
            [43, 99, 183],
            [200, 212, 229],
            [232, 239, 248],
        ),
        (Cobalt, true) => (
            [25, 31, 42],
            [198, 207, 219],
            [137, 173, 223],
            [60, 72, 90],
            [28, 35, 48],
        ),
        (Sage, false) => (
            [248, 250, 248],
            [36, 48, 43],
            [58, 123, 106],
            [203, 217, 211],
            [235, 242, 238],
        ),
        (Sage, true) => (
            [27, 35, 33],
            [198, 208, 204],
            [138, 184, 169],
            [65, 78, 72],
            [30, 39, 36],
        ),
        (Amber, false) => (
            [255, 252, 242],
            [56, 48, 32],
            [149, 95, 28],
            [224, 207, 168],
            [247, 238, 213],
        ),
        (Amber, true) => (
            [37, 34, 27],
            [217, 208, 188],
            [213, 169, 75],
            [82, 74, 55],
            [41, 37, 29],
        ),
        (Blush, false) => (
            [255, 248, 251],
            [61, 48, 56],
            [184, 86, 123],
            [226, 202, 214],
            [248, 234, 241],
        ),
        (Blush, true) => (
            [42, 35, 40],
            [221, 205, 214],
            [226, 160, 184],
            [82, 68, 77],
            [47, 38, 45],
        ),
        (VsCode, false) => (
            [255, 255, 255],
            [51, 51, 51],
            [0, 122, 204],
            [224, 224, 224],
            [243, 243, 243],
        ),
        (VsCode, true) => (
            [30, 30, 30],
            [204, 204, 204],
            [0, 122, 204],
            [60, 60, 60],
            [37, 37, 38],
        ),
        (Idea, false) => (
            [250, 250, 250],
            [43, 43, 43],
            [75, 110, 175],
            [213, 215, 219],
            [235, 236, 240],
        ),
        (Idea, true) => (
            [43, 43, 43],
            [187, 187, 187],
            [106, 135, 197],
            [85, 86, 87],
            [49, 51, 53],
        ),
        (Xcode, false) => (
            [250, 252, 255],
            [31, 41, 55],
            [10, 132, 255],
            [207, 216, 228],
            [242, 245, 250],
        ),
        (Xcode, true) => (
            [31, 35, 41],
            [215, 221, 231],
            [10, 132, 255],
            [68, 74, 86],
            [37, 41, 50],
        ),
        (JetBrains, false) => (
            [248, 249, 251],
            [31, 35, 40],
            [108, 93, 211],
            [211, 216, 224],
            [242, 243, 245],
        ),
        (JetBrains, true) => (
            [30, 31, 34],
            [223, 225, 229],
            [123, 97, 255],
            [77, 80, 86],
            [43, 45, 48],
        ),
        (Cursor, false) => (
            [251, 252, 254],
            [31, 36, 45],
            [59, 130, 246],
            [213, 218, 226],
            [244, 245, 247],
        ),
        (Cursor, true) => (
            [15, 17, 26],
            [213, 215, 222],
            [107, 164, 255],
            [58, 62, 74],
            [21, 24, 33],
        ),
        (Claude, false) => (
            [251, 247, 239],
            [51, 43, 35],
            [184, 107, 60],
            [221, 205, 187],
            [239, 231, 220],
        ),
        (Claude, true) => (
            [33, 31, 28],
            [216, 208, 196],
            [210, 138, 95],
            [82, 74, 66],
            [42, 39, 35],
        ),
        (Custom, _) => {
            let c = &config.custom_ui_colors;
            (c.background, c.foreground, c.primary, c.border, c.sidebar)
        }
    };
    let is_modern_preset = matches!(
        config.ui_palette,
        Minimal | Midnight | WarmPaper | CoolSlate
    );
    let primary = if config.ui_accent == UiAccent::Ink && !is_modern_preset {
        base_primary
    } else {
        ACCENTS
            .iter()
            .find(|(a, _, _, _, _)| *a == config.ui_accent)
            .map(|(_, _, _, light_rgb, dark_rgb)| if dark { *dark_rgb } else { *light_rgb })
            .unwrap_or(base_primary)
    };
    Colors {
        background,
        foreground,
        primary,
        border,
        sidebar,
    }
}

pub fn color(rgb: [u8; 3]) -> Color32 {
    Color32::from_rgb(rgb[0], rgb[1], rgb[2])
}

pub fn text_on(rgb: [u8; 3]) -> Color32 {
    let brightness = (rgb[0] as u32 * 299 + rgb[1] as u32 * 587 + rgb[2] as u32 * 114) / 1000;
    if brightness > 145 {
        Color32::BLACK
    } else {
        Color32::WHITE
    }
}

fn mix(a: [u8; 3], b: [u8; 3], weight: f32) -> [u8; 3] {
    std::array::from_fn(|i| (a[i] as f32 * (1.0 - weight) + b[i] as f32 * weight).round() as u8)
}

pub fn divider(rgb: [u8; 3]) -> egui::Stroke {
    egui::Stroke::new(1.0, color(rgb).gamma_multiply(0.38))
}

#[derive(Clone, Copy)]
pub struct CornerTokens {
    pub window: u8,
    pub card: u8,
    pub menu: u8,
    pub control: u8,
    pub badge: u8,
}

pub fn corner_tokens(style: UiCornerStyle) -> CornerTokens {
    match style {
        UiCornerStyle::Sharp => CornerTokens {
            window: 4,
            card: 4,
            menu: 3,
            control: 3,
            badge: 2,
        },
        UiCornerStyle::Standard => CornerTokens {
            window: 10,
            card: 10,
            menu: 7,
            control: 6,
            badge: 4,
        },
        UiCornerStyle::Soft => CornerTokens {
            window: 16,
            card: 14,
            menu: 11,
            control: 10,
            badge: 7,
        },
    }
}

#[derive(Clone, Copy)]
pub struct DensityTokens {
    pub scale: f32,
    pub dock_gap: f32,
    pub card_padding: i8,
    pub row_spacing: f32,
    pub session_row_height: f32,
    pub folder_row_height: f32,
}

pub fn density_tokens(density: UiDensity) -> DensityTokens {
    match density {
        UiDensity::Compact => DensityTokens {
            scale: 0.88,
            dock_gap: 4.0,
            card_padding: 10,
            row_spacing: 6.0,
            session_row_height: 24.0,
            folder_row_height: 25.0,
        },
        UiDensity::Standard => DensityTokens {
            scale: 1.0,
            dock_gap: 6.0,
            card_padding: 14,
            row_spacing: 8.0,
            session_row_height: 28.0,
            folder_row_height: 29.0,
        },
        UiDensity::Relaxed => DensityTokens {
            scale: 1.14,
            dock_gap: 9.0,
            card_padding: 18,
            row_spacing: 11.0,
            session_row_height: 32.0,
            folder_row_height: 33.0,
        },
    }
}

#[derive(Clone, Copy)]
pub struct ModernSurface {
    pub canvas_bg: Color32,
    pub card_bg: Color32,
    pub card_header_bg: Color32,
    pub pill_bg: Color32,
    pub pill_active_bg: Color32,
    pub subtle_stroke: egui::Stroke,
    pub border: egui::Stroke,
    pub accent: Color32,
    pub corners: CornerTokens,
    pub density: DensityTokens,
}

pub fn modern_surface(config: &Config, dark: bool) -> ModernSurface {
    let c = colors(config, dark);
    let corners = corner_tokens(config.ui_corner);
    let density = density_tokens(config.ui_density);
    let canvas_bg = color(if dark {
        mix(c.sidebar, [0, 0, 0], 0.22)
    } else {
        mix(c.sidebar, c.border, 0.16)
    });
    let card_bg = color(c.background);
    let card_header_bg = color(mix(c.background, c.sidebar, if dark { 0.58 } else { 0.62 }));
    let pill_bg = color(mix(
        c.background,
        c.foreground,
        if dark { 0.06 } else { 0.045 },
    ));
    let pill_active_bg = color(mix(c.background, c.primary, if dark { 0.22 } else { 0.14 }));
    let subtle_stroke = egui::Stroke::new(
        1.0,
        color(c.border).gamma_multiply(if dark { 0.36 } else { 0.45 }),
    );
    let border = egui::Stroke::new(
        1.0,
        color(c.border).gamma_multiply(if dark { 0.62 } else { 0.72 }),
    );
    let accent = color(c.primary);
    ModernSurface {
        canvas_bg,
        card_bg,
        card_header_bg,
        pill_bg,
        pill_active_bg,
        subtle_stroke,
        border,
        accent,
        corners,
        density,
    }
}

#[cfg(windows)]
pub fn apply_native_window_chrome(frame: &eframe::Frame, colors: Colors, dark: bool) -> bool {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::ffi::c_void;

    #[link(name = "dwmapi")]
    unsafe extern "system" {
        fn DwmSetWindowAttribute(
            hwnd: *mut c_void,
            attribute: u32,
            value: *const c_void,
            value_size: u32,
        ) -> i32;
    }

    let Ok(handle) = frame.window_handle() else {
        return false;
    };
    let RawWindowHandle::Win32(window) = handle.as_raw() else {
        return false;
    };
    let hwnd = window.hwnd.get() as *mut c_void;
    let colorref =
        |rgb: [u8; 3]| u32::from(rgb[0]) | (u32::from(rgb[1]) << 8) | (u32::from(rgb[2]) << 16);
    let bg_colorref = colorref(colors.background);
    let attributes = [
        (20, u32::from(dark)),
        (34, colorref(colors.border)),
        (35, bg_colorref),
        (36, colorref(colors.foreground)),
    ];
    for (attribute, value) in attributes {
        // Unsupported attributes are ignored by older Windows versions.
        unsafe {
            DwmSetWindowAttribute(
                hwnd,
                attribute,
                &value as *const u32 as *const c_void,
                std::mem::size_of::<u32>() as u32,
            );
        }
    }
    win32_top_gap::install_or_update(hwnd, bg_colorref);
    true
}

#[cfg(windows)]
mod win32_top_gap {
    use std::ffi::c_void;
    use std::ptr;

    const SUBCLASS_ID: usize = 0x5253_484C;
    const WM_NCDESTROY: u32 = 0x0082;
    const WM_NCPAINT: u32 = 0x0085;
    const WM_NCACTIVATE: u32 = 0x0086;
    const RDW_INVALIDATE: u32 = 0x0001;
    const RDW_UPDATENOW: u32 = 0x0100;
    const RDW_FRAME: u32 = 0x0400;
    const BPBF_TOPDOWNDIB: i32 = 2;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Point {
        x: i32,
        y: i32,
    }

    type SubclassProc = unsafe extern "system" fn(
        hwnd: *mut c_void,
        msg: u32,
        wparam: usize,
        lparam: isize,
        uid_subclass: usize,
        dw_ref_data: usize,
    ) -> isize;

    #[link(name = "comctl32")]
    unsafe extern "system" {
        fn SetWindowSubclass(
            hwnd: *mut c_void,
            pfn_subclass: SubclassProc,
            uid_subclass: usize,
            dw_ref_data: usize,
        ) -> i32;
        fn GetWindowSubclass(
            hwnd: *mut c_void,
            pfn_subclass: SubclassProc,
            uid_subclass: usize,
            pdw_ref_data: *mut usize,
        ) -> i32;
        fn RemoveWindowSubclass(
            hwnd: *mut c_void,
            pfn_subclass: SubclassProc,
            uid_subclass: usize,
        ) -> i32;
        fn DefSubclassProc(hwnd: *mut c_void, msg: u32, wparam: usize, lparam: isize) -> isize;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetWindowDC(hwnd: *mut c_void) -> *mut c_void;
        fn ReleaseDC(hwnd: *mut c_void, hdc: *mut c_void) -> i32;
        fn GetWindowRect(hwnd: *mut c_void, rect: *mut Rect) -> i32;
        fn ClientToScreen(hwnd: *mut c_void, point: *mut Point) -> i32;
        fn FillRect(hdc: *mut c_void, rect: *const Rect, hbr: *mut c_void) -> i32;
        fn RedrawWindow(hwnd: *mut c_void, rect: *const Rect, rgn: *mut c_void, flags: u32) -> i32;
    }

    #[link(name = "gdi32")]
    unsafe extern "system" {
        fn CreateSolidBrush(color: u32) -> *mut c_void;
        fn DeleteObject(obj: *mut c_void) -> i32;
    }

    #[link(name = "uxtheme")]
    unsafe extern "system" {
        fn BufferedPaintInit() -> i32;
        fn BufferedPaintUnInit() -> i32;
        fn BeginBufferedPaint(
            hdc_target: *mut c_void,
            rc_target: *const Rect,
            format: i32,
            paint_params: *const c_void,
            phdc: *mut *mut c_void,
        ) -> *mut c_void;
        fn BufferedPaintSetAlpha(h_buffered_paint: *mut c_void, prc: *const Rect, alpha: u8)
        -> i32;
        fn EndBufferedPaint(h_buffered_paint: *mut c_void, f_update_target: i32) -> i32;
    }

    /// 遮盖 winit 无边框阴影在非最大化窗口顶部留出的 1px 非客户区缝隙。
    pub fn install_or_update(hwnd: *mut c_void, bg_colorref: u32) {
        unsafe {
            let mut existing = 0usize;
            let already_installed =
                GetWindowSubclass(hwnd, subclass_proc, SUBCLASS_ID, &mut existing) != 0;
            if !already_installed {
                let _ = BufferedPaintInit();
            }
            if SetWindowSubclass(hwnd, subclass_proc, SUBCLASS_ID, bg_colorref as usize) != 0 {
                let _ = RedrawWindow(
                    hwnd,
                    ptr::null(),
                    ptr::null_mut(),
                    RDW_FRAME | RDW_INVALIDATE | RDW_UPDATENOW,
                );
            } else if !already_installed {
                let _ = BufferedPaintUnInit();
            }
        }
    }

    unsafe fn paint_top_nc_strip(hwnd: *mut c_void, bg_colorref: u32) {
        let mut win_rect = Rect::default();
        if unsafe { GetWindowRect(hwnd, &mut win_rect) } == 0 {
            return;
        }
        let mut client_origin = Point::default();
        if unsafe { ClientToScreen(hwnd, &mut client_origin) } == 0 {
            return;
        }
        let top_nc = client_origin.y - win_rect.top;
        let width = win_rect.right - win_rect.left;
        if !should_paint_top_nc_strip(top_nc, width) {
            return;
        }
        let hdc = unsafe { GetWindowDC(hwnd) };
        if hdc.is_null() {
            return;
        }
        let strip = Rect {
            left: 0,
            top: 0,
            right: width,
            bottom: top_nc,
        };
        let brush = unsafe { CreateSolidBrush(bg_colorref) };
        if !brush.is_null() {
            let mut mem_dc = ptr::null_mut();
            let hbp = unsafe {
                BeginBufferedPaint(hdc, &strip, BPBF_TOPDOWNDIB, ptr::null(), &mut mem_dc)
            };
            if !hbp.is_null() && !mem_dc.is_null() {
                unsafe {
                    FillRect(mem_dc, &strip, brush);
                    BufferedPaintSetAlpha(hbp, &strip, 255);
                    EndBufferedPaint(hbp, 1);
                }
            } else {
                unsafe {
                    FillRect(hdc, &strip, brush);
                }
            }
            unsafe {
                DeleteObject(brush);
            }
        }
        unsafe {
            ReleaseDC(hwnd, hdc);
        }
    }

    /// 仅填充 winit undecorated_shadow 在顶边留出的极窄非客户区缝隙（通常为 1px）。
    pub(super) fn should_paint_top_nc_strip(top_nc: i32, width: i32) -> bool {
        (1..=4).contains(&top_nc) && width > 0
    }

    unsafe extern "system" fn subclass_proc(
        hwnd: *mut c_void,
        msg: u32,
        wparam: usize,
        lparam: isize,
        uid_subclass: usize,
        dw_ref_data: usize,
    ) -> isize {
        match msg {
            WM_NCPAINT | WM_NCACTIVATE => {
                let res = unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) };
                unsafe { paint_top_nc_strip(hwnd, dw_ref_data as u32) };
                res
            }
            WM_NCDESTROY => {
                let _ = unsafe { RemoveWindowSubclass(hwnd, subclass_proc, uid_subclass) };
                let _ = unsafe { BufferedPaintUnInit() };
                unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
            }
            _ => unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) },
        }
    }
}

pub fn apply_palette(ctx: &egui::Context, config: &Config) {
    let corners = corner_tokens(config.ui_corner);
    let density = density_tokens(config.ui_density);
    for (theme, dark) in [(egui::Theme::Light, false), (egui::Theme::Dark, true)] {
        let c = colors(config, dark);
        ctx.style_mut_of(theme, |style| {
            style.spacing.window_margin = egui::Margin::same(density.card_padding);
            style.spacing.menu_margin = egui::Margin::symmetric(6, 5);
            style.spacing.item_spacing =
                egui::vec2(density.row_spacing, (density.row_spacing * 0.85).round());
            style.spacing.button_padding = egui::vec2(
                (10.0 * density.scale).round(),
                (5.0 * density.scale).round(),
            );
            style.spacing.scroll.bar_width = 5.0;
            style.spacing.scroll.bar_inner_margin = 2.0;
            style.spacing.scroll.bar_outer_margin = 2.0;
            let v = &mut style.visuals;
            let bg = color(c.background);
            let fg = color(c.foreground);
            let canvas_bg = color(if dark {
                mix(c.sidebar, [0, 0, 0], 0.22)
            } else {
                mix(c.sidebar, c.border, 0.16)
            });
            let border = divider(c.border);
            let control_border = egui::Stroke::new(
                1.0,
                if dark {
                    color(c.border).gamma_multiply(0.68)
                } else {
                    color(mix(c.border, c.foreground, 0.14))
                },
            );
            let hover_border = egui::Stroke::new(
                1.0,
                color(mix(c.border, c.primary, if dark { 0.55 } else { 0.45 })),
            );
            let input_bg = color(if dark {
                mix(c.sidebar, [0, 0, 0], 0.26)
            } else {
                c.background
            });
            let button_bg = color(if dark {
                mix(c.background, c.foreground, 0.065)
            } else {
                mix(c.background, c.sidebar, 0.36)
            });
            let hover = color(mix(c.background, c.primary, if dark { 0.16 } else { 0.09 }));
            v.panel_fill = bg;
            v.window_fill = canvas_bg;
            v.text_options.font_hinting = true;
            v.text_options.subpixel_binning = false;
            v.text_options.color_transfer_function = if dark {
                egui::epaint::FontColorTransferFunction::Gamma(0.75)
            } else {
                egui::epaint::FontColorTransferFunction::LIGHT_MODE_DEFAULT
            };
            v.extreme_bg_color = input_bg;
            v.text_edit_bg_color = Some(input_bg);
            v.faint_bg_color = color(c.sidebar);
            v.override_text_color = None;
            v.window_stroke = egui::Stroke::new(1.0, color(c.border).gamma_multiply(0.78));
            v.window_corner_radius = egui::CornerRadius::same(corners.window);
            v.menu_corner_radius = egui::CornerRadius::same(corners.menu);
            v.popup_shadow = egui::epaint::Shadow {
                offset: [0, 6],
                blur: 18,
                spread: 0,
                color: Color32::from_black_alpha(if dark { 104 } else { 32 }),
            };
            v.widgets.noninteractive.bg_fill = canvas_bg;
            v.widgets.noninteractive.weak_bg_fill = canvas_bg;
            v.widgets.noninteractive.bg_stroke = border;
            v.widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0, fg);
            v.widgets.noninteractive.corner_radius = egui::CornerRadius::same(corners.control);
            v.widgets.inactive.bg_fill = button_bg;
            v.widgets.inactive.weak_bg_fill = button_bg;
            v.widgets.inactive.bg_stroke = control_border;
            v.widgets.inactive.fg_stroke = egui::Stroke::new(1.0, fg);
            v.widgets.hovered.bg_fill = hover;
            v.widgets.hovered.weak_bg_fill = hover;
            v.widgets.hovered.bg_stroke = hover_border;
            v.widgets.hovered.fg_stroke = egui::Stroke::new(1.0, fg);
            v.widgets.active.bg_fill =
                color(mix(c.background, c.primary, if dark { 0.24 } else { 0.16 }));
            v.widgets.active.weak_bg_fill = v.widgets.active.bg_fill;
            v.widgets.active.bg_stroke = egui::Stroke::new(1.5, color(c.primary));
            v.widgets.active.fg_stroke = egui::Stroke::new(1.0, fg);
            v.widgets.open.bg_fill = hover;
            v.widgets.open.weak_bg_fill = hover;
            v.widgets.open.bg_stroke = egui::Stroke::new(1.0, color(c.primary));
            v.widgets.open.fg_stroke = egui::Stroke::new(1.0, fg);
            v.widgets.inactive.corner_radius = egui::CornerRadius::same(corners.control);
            v.widgets.hovered.corner_radius = egui::CornerRadius::same(corners.control);
            v.widgets.active.corner_radius = egui::CornerRadius::same(corners.control);
            v.widgets.open.corner_radius = egui::CornerRadius::same(corners.control);
            v.selection.bg_fill =
                color(mix(c.background, c.primary, if dark { 0.24 } else { 0.13 }));
            v.selection.stroke = egui::Stroke::new(1.2, if dark { fg } else { color(c.primary) });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(windows)]
    #[test]
    fn top_nc_strip_only_targets_narrow_borderless_gap() {
        assert!(win32_top_gap::should_paint_top_nc_strip(1, 1180));
        assert!(win32_top_gap::should_paint_top_nc_strip(2, 800));
        assert!(!win32_top_gap::should_paint_top_nc_strip(0, 1920));
        assert!(!win32_top_gap::should_paint_top_nc_strip(-1, 1920));
        assert!(!win32_top_gap::should_paint_top_nc_strip(31, 1180));
        assert!(!win32_top_gap::should_paint_top_nc_strip(1, 0));
    }

    #[test]
    fn apply_palette_sets_opaque_panel_fill_for_clear_color() {
        let ctx = egui::Context::default();
        let config = Config::default();
        apply_palette(&ctx, &config);
        for (theme, dark) in [(egui::Theme::Light, false), (egui::Theme::Dark, true)] {
            let expected = color(colors(&config, dark).background);
            let actual = ctx.style_of(theme).visuals.panel_fill;
            assert_eq!(actual, expected);
            assert_eq!(actual.a(), 255);
        }
    }

    #[test]
    fn presets_accents_corners_and_density_apply_to_style() {
        let ctx = egui::Context::default();
        for preset in THEME_PRESETS {
            for &(accent, _, _, light_rgb, dark_rgb) in ACCENTS {
                let config = Config {
                    ui_palette: preset.palette,
                    light_theme: preset.light_theme,
                    ui_accent: accent,
                    ui_corner: UiCornerStyle::Soft,
                    ui_density: UiDensity::Compact,
                    ..Default::default()
                };
                apply_palette(&ctx, &config);
                let dark = !config.light_theme;
                let c = colors(&config, dark);
                let expected_primary = if dark { dark_rgb } else { light_rgb };
                assert_eq!(c.primary, expected_primary);
                let theme = if dark {
                    egui::Theme::Dark
                } else {
                    egui::Theme::Light
                };
                let style = ctx.style_of(theme);
                assert_eq!(
                    style.visuals.window_corner_radius,
                    egui::CornerRadius::same(16)
                );
                assert_eq!(
                    style.visuals.widgets.inactive.corner_radius,
                    egui::CornerRadius::same(10)
                );
                assert_eq!(style.spacing.window_margin, egui::Margin::same(10));
            }
        }
    }
}
