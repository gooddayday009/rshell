use crate::terminal_appearance;
use anyhow::{Context, Result};
use rshell_core::config::TerminalFont;
use std::collections::HashMap;
use std::mem::ManuallyDrop;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_AXIS_TAG_WEIGHT, DWRITE_FONT_AXIS_VALUE,
    DWRITE_FONT_FACE_TYPE, DWRITE_FONT_FACE_TYPE_UNKNOWN, DWRITE_FONT_FILE_TYPE_UNKNOWN,
    DWRITE_FONT_METRICS, DWRITE_FONT_SIMULATIONS, DWRITE_FONT_SIMULATIONS_BOLD,
    DWRITE_FONT_SIMULATIONS_NONE, DWRITE_FONT_SIMULATIONS_OBLIQUE, DWRITE_FONT_STRETCH_NORMAL,
    DWRITE_FONT_STYLE_ITALIC, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_BOLD,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_GLYPH_METRICS, DWRITE_GLYPH_OFFSET, DWRITE_GLYPH_RUN,
    DWRITE_GRID_FIT_MODE_ENABLED, DWRITE_MEASURING_MODE_NATURAL, DWRITE_PIXEL_GEOMETRY,
    DWRITE_PIXEL_GEOMETRY_BGR, DWRITE_PIXEL_GEOMETRY_FLAT, DWRITE_PIXEL_GEOMETRY_RGB,
    DWRITE_READING_DIRECTION, DWRITE_READING_DIRECTION_LEFT_TO_RIGHT,
    DWRITE_RENDERING_MODE_CLEARTYPE_NATURAL_SYMMETRIC, DWRITE_TEXT_ANTIALIAS_MODE_CLEARTYPE,
    DWRITE_TEXTURE_CLEARTYPE_3x1, DWriteCreateFactory, IDWriteFactory2, IDWriteFactory5,
    IDWriteFactory6, IDWriteFont, IDWriteFontCollection, IDWriteFontFace, IDWriteFontFallback,
    IDWriteFontFile, IDWriteGlyphRunAnalysis, IDWriteInMemoryFontFileLoader,
    IDWriteNumberSubstitution, IDWriteRenderingParams, IDWriteTextAnalysisSource,
    IDWriteTextAnalysisSource_Impl,
};
use windows::core::{BOOL, Interface, OutRef, PCWSTR, implement};

const GEIST_MONO_BYTES: &[u8] = include_bytes!("../assets/fonts/GeistMono-Variable.ttf");
const MAX_GLYPH_DIMENSION_PX: u32 = 256;
const MAX_CLUSTER_CODEPOINTS: usize = 4;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FontStyle {
    pub bold: bool,
    pub italic: bool,
}

impl FontStyle {
    pub const REGULAR: Self = Self {
        bold: false,
        italic: false,
    };

    pub fn bits(self) -> u8 {
        u8::from(self.bold) | (u8::from(self.italic) << 1)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClearTypeParams {
    pub gamma: f32,
    pub enhanced_contrast: f32,
    pub clear_type_level: f32,
    pub bgr_subpixel: bool,
}

impl Default for ClearTypeParams {
    fn default() -> Self {
        Self {
            gamma: 1.8,
            enhanced_contrast: 0.5,
            clear_type_level: 1.0,
            bgr_subpixel: false,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CellMetrics {
    pub em_size_px: f32,
    pub cell_width_px: u32,
    pub cell_height_px: u32,
    pub baseline_px: f32,
    pub underline_y_px: f32,
    pub underline_thickness_px: f32,
    pub strikeout_y_px: f32,
    pub strikeout_thickness_px: f32,
}

#[derive(Clone, Debug)]
pub struct RasterizedGlyph {
    /// Horizontal offset from cell left in physical pixels.
    pub left_px: i32,
    /// Vertical offset from baseline in physical pixels (typically negative for glyphs above baseline).
    pub top_px: i32,
    pub width_px: u32,
    pub height_px: u32,
    /// Normalized RGBA8 coverage: (alpha_r, alpha_g, alpha_b, max_alpha).
    pub rgba_coverage: Vec<u8>,
}

impl RasterizedGlyph {
    pub fn empty() -> Self {
        Self {
            left_px: 0,
            top_px: 0,
            width_px: 0,
            height_px: 0,
            rgba_coverage: Vec::new(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.width_px == 0 || self.height_px == 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct FaceKey {
    font: TerminalFont,
    style: FontStyle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct MetricsKey {
    font: TerminalFont,
    em_size_px: u32,
}

#[implement(IDWriteTextAnalysisSource)]
struct SingleClusterAnalysisSource {
    utf16: Vec<u16>,
    locale: Vec<u16>,
}

impl SingleClusterAnalysisSource {
    fn new(text: &str, locale: &str) -> Self {
        let utf16: Vec<u16> = text.encode_utf16().collect();
        let locale: Vec<u16> = locale.encode_utf16().chain(Some(0)).collect();
        Self { utf16, locale }
    }
}

impl IDWriteTextAnalysisSource_Impl for SingleClusterAnalysisSource_Impl {
    fn GetTextAtPosition(
        &self,
        textposition: u32,
        textstring: *mut *mut u16,
        textlength: *mut u32,
    ) -> windows::core::Result<()> {
        let pos = textposition as usize;
        unsafe {
            if pos >= self.utf16.len() {
                *textstring = std::ptr::null_mut();
                *textlength = 0;
            } else {
                *textstring = self.utf16.as_ptr().add(pos) as *mut u16;
                *textlength = (self.utf16.len() - pos) as u32;
            }
        }
        Ok(())
    }

    fn GetTextBeforePosition(
        &self,
        textposition: u32,
        textstring: *mut *mut u16,
        textlength: *mut u32,
    ) -> windows::core::Result<()> {
        let pos = (textposition as usize).min(self.utf16.len());
        unsafe {
            if pos == 0 {
                *textstring = std::ptr::null_mut();
                *textlength = 0;
            } else {
                *textstring = self.utf16.as_ptr() as *mut u16;
                *textlength = pos as u32;
            }
        }
        Ok(())
    }

    fn GetParagraphReadingDirection(&self) -> DWRITE_READING_DIRECTION {
        DWRITE_READING_DIRECTION_LEFT_TO_RIGHT
    }

    fn GetLocaleName(
        &self,
        textposition: u32,
        textlength: *mut u32,
        localename: *mut *mut u16,
    ) -> windows::core::Result<()> {
        let pos = (textposition as usize).min(self.utf16.len());
        unsafe {
            *textlength = (self.utf16.len() - pos) as u32;
            *localename = self.locale.as_ptr() as *mut u16;
        }
        Ok(())
    }

    fn GetNumberSubstitution(
        &self,
        textposition: u32,
        textlength: *mut u32,
        numbersubstitution: OutRef<IDWriteNumberSubstitution>,
    ) -> windows::core::Result<()> {
        let pos = (textposition as usize).min(self.utf16.len());
        unsafe {
            *textlength = (self.utf16.len() - pos) as u32;
        }
        let _ = numbersubstitution.write(None);
        Ok(())
    }
}

struct GlyphRunGuard(DWRITE_GLYPH_RUN);

impl Drop for GlyphRunGuard {
    fn drop(&mut self) {
        unsafe {
            ManuallyDrop::drop(&mut self.0.fontFace);
        }
    }
}

pub struct DWriteEngine {
    factory: IDWriteFactory5,
    factory2: IDWriteFactory2,
    factory6: Option<IDWriteFactory6>,
    memory_loader: IDWriteInMemoryFontFileLoader,
    geist_font_file: IDWriteFontFile,
    system_collection: Option<IDWriteFontCollection>,
    system_fallback: Option<IDWriteFontFallback>,
    clear_type: ClearTypeParams,
    faces: HashMap<FaceKey, IDWriteFontFace>,
    metrics_cache: HashMap<MetricsKey, CellMetrics>,
    fallback_faces: HashMap<(u32, u8), Option<(IDWriteFontFace, f32)>>,
}

impl Drop for DWriteEngine {
    fn drop(&mut self) {
        // Drop cached faces and files before unregistering the in-memory font loader.
        self.faces.clear();
        self.fallback_faces.clear();
        unsafe {
            let _ = self.factory.UnregisterFontFileLoader(&self.memory_loader);
        }
    }
}

impl DWriteEngine {
    pub fn new() -> Result<Self> {
        let factory: IDWriteFactory5 = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }
            .context("创建 DirectWrite 工厂失败")?;
        let factory2: IDWriteFactory2 = factory.cast().context("获取 IDWriteFactory2 接口失败")?;
        let factory6 = factory.cast::<IDWriteFactory6>().ok();

        let memory_loader = unsafe { factory.CreateInMemoryFontFileLoader() }
            .context("创建 DirectWrite 内存字体加载器失败")?;
        unsafe { factory.RegisterFontFileLoader(&memory_loader) }
            .context("注册 DirectWrite 内存字体加载器失败")?;

        let geist_font_file = unsafe {
            memory_loader.CreateInMemoryFontFileReference(
                &factory,
                GEIST_MONO_BYTES.as_ptr().cast(),
                GEIST_MONO_BYTES.len() as u32,
                None,
            )
        }
        .context("加载内置 Geist Mono 字体到 DirectWrite 失败")?;

        let mut system_collection = None;
        unsafe {
            let _ = factory2.GetSystemFontCollection(&mut system_collection, false);
        }
        let system_fallback = unsafe { factory2.GetSystemFontFallback().ok() };
        let clear_type = read_clear_type_params(&factory);

        Ok(Self {
            factory,
            factory2,
            factory6,
            memory_loader,
            geist_font_file,
            system_collection,
            system_fallback,
            clear_type,
            faces: HashMap::new(),
            metrics_cache: HashMap::new(),
            fallback_faces: HashMap::new(),
        })
    }

    pub fn clear_type_params(&self) -> ClearTypeParams {
        self.clear_type
    }

    pub fn cell_metrics(&mut self, font: TerminalFont, em_size_px: f32) -> CellMetrics {
        let em_size_px = em_size_px.round().clamp(8.0, 96.0);
        let key = MetricsKey {
            font,
            em_size_px: em_size_px as u32,
        };
        if let Some(cached) = self.metrics_cache.get(&key) {
            return *cached;
        }

        let face = self
            .get_or_load_face(font, FontStyle::REGULAR)
            .expect("内置 Geist Mono 字体必须可用");
        let metrics = compute_cell_metrics(&face, em_size_px);
        self.metrics_cache.insert(key, metrics);
        metrics
    }

    pub fn rasterize_cluster(
        &mut self,
        font: TerminalFont,
        style: FontStyle,
        em_size_px: f32,
        text: &str,
        wide_cell: bool,
    ) -> RasterizedGlyph {
        if text.is_empty() || text.chars().all(|c| c == ' ' || c.is_control()) {
            return RasterizedGlyph::empty();
        }
        let em_size_px = em_size_px.round().clamp(8.0, 96.0);
        let metrics = self.cell_metrics(font, em_size_px);

        let mut chars = text
            .chars()
            .filter(|c| !c.is_control())
            .take(MAX_CLUSTER_CODEPOINTS);
        let Some(first) = chars.next() else {
            return RasterizedGlyph::empty();
        };
        let rest: Vec<char> = chars.collect();

        if rest.is_empty() {
            let Some((face, glyph_index, scale)) = self.resolve_glyph(font, style, first) else {
                return RasterizedGlyph::empty();
            };
            let glyph_em = (em_size_px * scale).clamp(6.0, 128.0);
            let mut glyph = self
                .rasterize_single_glyph(&face, glyph_index, glyph_em)
                .unwrap_or_else(|_| RasterizedGlyph::empty());
            if wide_cell && !glyph.is_empty() {
                adjust_wide_glyph_alignment(&mut glyph, metrics.cell_width_px * 2);
            }
            return glyph;
        }

        // Multi-codepoint grapheme cluster (e.g. base char + combining diacritics):
        // rasterize each component and composite their 3x1 LCD coverages.
        let mut combined: Option<RasterizedGlyph> = None;
        for ch in std::iter::once(first).chain(rest) {
            let Some((face, glyph_index, scale)) = self.resolve_glyph(font, style, ch) else {
                continue;
            };
            let glyph_em = (em_size_px * scale).clamp(6.0, 128.0);
            let part = self
                .rasterize_single_glyph(&face, glyph_index, glyph_em)
                .unwrap_or_else(|_| RasterizedGlyph::empty());
            if part.is_empty() {
                continue;
            }
            combined = Some(match combined {
                None => part,
                Some(base) => composite_glyphs(&base, &part),
            });
        }
        let mut glyph = combined.unwrap_or_else(RasterizedGlyph::empty);
        if wide_cell && !glyph.is_empty() {
            adjust_wide_glyph_alignment(&mut glyph, metrics.cell_width_px * 2);
        }
        glyph
    }

    fn resolve_glyph(
        &mut self,
        font: TerminalFont,
        style: FontStyle,
        ch: char,
    ) -> Option<(IDWriteFontFace, u16, f32)> {
        let codepoint = ch as u32;
        if let Ok(primary) = self.get_or_load_face(font, style)
            && let Some(index) = lookup_glyph_index(&primary, codepoint)
        {
            return Some((primary, index, 1.0));
        }

        if font != TerminalFont::GeistMono
            && let Ok(geist) = self.get_or_load_face(TerminalFont::GeistMono, style)
            && let Some(index) = lookup_glyph_index(&geist, codepoint)
        {
            return Some((geist, index, 1.0));
        }

        let cache_key = (codepoint, style.bits());
        if let Some(cached) = self.fallback_faces.get(&cache_key) {
            return cached.as_ref().and_then(|(face, scale)| {
                lookup_glyph_index(face, codepoint).map(|idx| (face.clone(), idx, *scale))
            });
        }

        let resolved = self.resolve_system_fallback(ch, style);
        let result = resolved.as_ref().and_then(|(face, scale)| {
            lookup_glyph_index(face, codepoint).map(|idx| (face.clone(), idx, *scale))
        });
        if self.fallback_faces.len() < 8192 {
            self.fallback_faces.insert(cache_key, resolved);
        }
        result
    }

    fn resolve_system_fallback(
        &self,
        ch: char,
        style: FontStyle,
    ) -> Option<(IDWriteFontFace, f32)> {
        let fallback = self.system_fallback.as_ref()?;
        let mut buf = [0u8; 4];
        let text = ch.encode_utf8(&mut buf);
        let utf16_len = text.encode_utf16().count() as u32;
        let source: IDWriteTextAnalysisSource =
            SingleClusterAnalysisSource::new(text, "zh-CN").into();

        let weight = if style.bold {
            DWRITE_FONT_WEIGHT_BOLD
        } else {
            DWRITE_FONT_WEIGHT_NORMAL
        };
        let dw_style = if style.italic {
            DWRITE_FONT_STYLE_ITALIC
        } else {
            DWRITE_FONT_STYLE_NORMAL
        };
        let mut mapped_len = 0u32;
        let mut mapped_font: Option<IDWriteFont> = None;
        let mut scale = 1.0f32;

        let hr = unsafe {
            fallback.MapCharacters(
                &source,
                0,
                utf16_len,
                self.system_collection.as_ref(),
                PCWSTR::null(),
                weight,
                dw_style,
                DWRITE_FONT_STRETCH_NORMAL,
                &mut mapped_len,
                &mut mapped_font,
                &mut scale,
            )
        };
        if hr.is_err() || mapped_len == 0 {
            return None;
        }
        let font = mapped_font?;
        let face = unsafe { font.CreateFontFace() }.ok()?;
        let scale = if scale.is_finite() && scale > 0.25 && scale < 4.0 {
            scale
        } else {
            1.0
        };
        Some((face, scale))
    }

    fn get_or_load_face(
        &mut self,
        font: TerminalFont,
        style: FontStyle,
    ) -> Result<IDWriteFontFace> {
        let key = FaceKey { font, style };
        if let Some(face) = self.faces.get(&key) {
            return Ok(face.clone());
        }
        let face = self.load_face(font, style)?;
        self.faces.insert(key, face.clone());
        Ok(face)
    }

    fn load_face(&self, font: TerminalFont, style: FontStyle) -> Result<IDWriteFontFace> {
        if font == TerminalFont::GeistMono {
            return self.create_face_from_file(&self.geist_font_file, style, true, false, false);
        }

        // Prefer dedicated Bold / Italic / BoldItalic font files when installed.
        let (preferred_files, has_dedicated_bold, has_dedicated_italic) =
            match (style.bold, style.italic) {
                (true, true) => (
                    terminal_appearance::bold_italic_font_files(font),
                    true,
                    true,
                ),
                (true, false) => (terminal_appearance::bold_font_files(font), true, false),
                (false, true) => (terminal_appearance::italic_font_files(font), false, true),
                (false, false) => (terminal_appearance::regular_font_files(font), false, false),
            };

        if let Some(path) = find_first_font_path(preferred_files)
            && let Ok(file) = self.open_font_file(&path)
        {
            let variable_bold = style.bold
                && !has_dedicated_bold
                && terminal_appearance::supports_variable_bold(font);
            if let Ok(face) = self.create_face_from_file(
                &file,
                style,
                variable_bold,
                has_dedicated_bold,
                has_dedicated_italic,
            ) {
                return Ok(face);
            }
        }

        // Fall back to regular file for this font with variable bold axis or DWrite simulations.
        if let Some(path) = find_first_font_path(terminal_appearance::regular_font_files(font))
            && let Ok(file) = self.open_font_file(&path)
        {
            let variable_bold = terminal_appearance::supports_variable_bold(font);
            if let Ok(face) = self.create_face_from_file(&file, style, variable_bold, false, false)
            {
                return Ok(face);
            }
        }

        // Final fallback: embedded Geist Mono.
        self.create_face_from_file(&self.geist_font_file, style, true, false, false)
    }

    fn open_font_file(&self, path: &Path) -> Result<IDWriteFontFile> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
        unsafe {
            self.factory
                .CreateFontFileReference(PCWSTR(wide.as_ptr()), None)
        }
        .with_context(|| format!("DirectWrite 打开字体文件失败：{}", path.display()))
    }

    fn create_face_from_file(
        &self,
        file: &IDWriteFontFile,
        style: FontStyle,
        use_variable_weight: bool,
        has_dedicated_bold: bool,
        has_dedicated_italic: bool,
    ) -> Result<IDWriteFontFace> {
        // Variable font bold via IDWriteFactory6 + wght=700 axis.
        if style.bold
            && use_variable_weight
            && !has_dedicated_bold
            && let Some(factory6) = &self.factory6
        {
            let sims = if style.italic && !has_dedicated_italic {
                DWRITE_FONT_SIMULATIONS_OBLIQUE
            } else {
                DWRITE_FONT_SIMULATIONS_NONE
            };
            let axes = [DWRITE_FONT_AXIS_VALUE {
                axisTag: DWRITE_FONT_AXIS_TAG_WEIGHT,
                value: 700.0,
            }];
            if let Ok(face_ref) = unsafe { factory6.CreateFontFaceReference(file, 0, sims, &axes) }
                && let Ok(face5) = unsafe { face_ref.CreateFontFace() }
                && let Ok(face) = face5.cast::<IDWriteFontFace>()
            {
                return Ok(face);
            }
        }

        let mut is_supported = BOOL(0);
        let mut file_type = DWRITE_FONT_FILE_TYPE_UNKNOWN;
        let mut face_type = DWRITE_FONT_FACE_TYPE_UNKNOWN;
        let mut num_faces = 0u32;
        unsafe {
            file.Analyze(
                &mut is_supported,
                &mut file_type,
                Some(&mut face_type),
                &mut num_faces,
            )
        }
        .context("分析字体文件格式失败")?;
        if !is_supported.as_bool() || face_type == DWRITE_FONT_FACE_TYPE_UNKNOWN {
            anyhow::bail!("DirectWrite 不支持此字体文件");
        }

        let mut sims = DWRITE_FONT_SIMULATIONS_NONE;
        if style.bold && !has_dedicated_bold {
            sims |= DWRITE_FONT_SIMULATIONS_BOLD;
        }
        if style.italic && !has_dedicated_italic {
            sims |= DWRITE_FONT_SIMULATIONS_OBLIQUE;
        }

        create_face_with_type(&self.factory, face_type, file, sims)
    }

    fn rasterize_single_glyph(
        &self,
        face: &IDWriteFontFace,
        glyph_index: u16,
        em_size_px: f32,
    ) -> Result<RasterizedGlyph> {
        let indices = [glyph_index];
        let advances = [0.0f32];
        let offsets = [DWRITE_GLYPH_OFFSET {
            advanceOffset: 0.0,
            ascenderOffset: 0.0,
        }];

        let run = GlyphRunGuard(DWRITE_GLYPH_RUN {
            fontFace: ManuallyDrop::new(Some(face.clone())),
            fontEmSize: em_size_px,
            glyphCount: 1,
            glyphIndices: indices.as_ptr(),
            glyphAdvances: advances.as_ptr(),
            glyphOffsets: offsets.as_ptr(),
            isSideways: BOOL(0),
            bidiLevel: 0,
        });

        let analysis: IDWriteGlyphRunAnalysis = unsafe {
            self.factory2.CreateGlyphRunAnalysis(
                &run.0,
                None,
                DWRITE_RENDERING_MODE_CLEARTYPE_NATURAL_SYMMETRIC,
                DWRITE_MEASURING_MODE_NATURAL,
                DWRITE_GRID_FIT_MODE_ENABLED,
                DWRITE_TEXT_ANTIALIAS_MODE_CLEARTYPE,
                0.0,
                0.0,
            )
        }
        .context("CreateGlyphRunAnalysis 失败")?;

        let bounds: RECT = unsafe { analysis.GetAlphaTextureBounds(DWRITE_TEXTURE_CLEARTYPE_3x1) }
            .context("GetAlphaTextureBounds 失败")?;

        let width = (bounds.right - bounds.left).max(0) as u32;
        let height = (bounds.bottom - bounds.top).max(0) as u32;
        if width == 0
            || height == 0
            || width > MAX_GLYPH_DIMENSION_PX
            || height > MAX_GLYPH_DIMENSION_PX
        {
            return Ok(RasterizedGlyph::empty());
        }

        let mut rgb = vec![0u8; (width as usize) * (height as usize) * 3];
        unsafe { analysis.CreateAlphaTexture(DWRITE_TEXTURE_CLEARTYPE_3x1, &bounds, &mut rgb) }
            .context("CreateAlphaTexture 失败")?;

        let rgba_coverage = pack_cleartype_rgb_to_rgba(&rgb, self.clear_type.bgr_subpixel);

        Ok(RasterizedGlyph {
            left_px: bounds.left,
            top_px: bounds.top,
            width_px: width,
            height_px: height,
            rgba_coverage,
        })
    }
}

fn create_face_with_type(
    factory: &IDWriteFactory5,
    face_type: DWRITE_FONT_FACE_TYPE,
    file: &IDWriteFontFile,
    sims: DWRITE_FONT_SIMULATIONS,
) -> Result<IDWriteFontFace> {
    let files = [Some(file.clone())];
    unsafe { factory.CreateFontFace(face_type, &files, 0, sims) }
        .context("DirectWrite CreateFontFace 失败")
}

fn find_first_font_path(files: &[&str]) -> Option<std::path::PathBuf> {
    files
        .iter()
        .flat_map(|file| terminal_appearance::font_paths(file))
        .find(|path| path.is_file())
}

fn lookup_glyph_index(face: &IDWriteFontFace, codepoint: u32) -> Option<u16> {
    let mut index = 0u16;
    unsafe { face.GetGlyphIndices(&codepoint, 1, &mut index) }.ok()?;
    (index != 0).then_some(index)
}

fn read_clear_type_params(factory: &IDWriteFactory5) -> ClearTypeParams {
    let Ok(params): windows::core::Result<IDWriteRenderingParams> =
        (unsafe { factory.CreateRenderingParams() })
    else {
        return ClearTypeParams::default();
    };
    let gamma = unsafe { params.GetGamma() };
    let enhanced_contrast = unsafe { params.GetEnhancedContrast() };
    let clear_type_level = unsafe { params.GetClearTypeLevel() };
    let geometry: DWRITE_PIXEL_GEOMETRY = unsafe { params.GetPixelGeometry() };

    let bgr_subpixel = geometry == DWRITE_PIXEL_GEOMETRY_BGR;
    // Keep LCD subpixel AA active even if the session reports FLAT (e.g. remote desktop),
    // while still honoring system gamma/contrast and RGB vs BGR subpixel ordering.
    let effective_ct_level = if geometry == DWRITE_PIXEL_GEOMETRY_FLAT || clear_type_level <= 0.01 {
        1.0
    } else {
        clear_type_level.clamp(0.0, 1.0)
    };
    let _ = DWRITE_PIXEL_GEOMETRY_RGB;

    ClearTypeParams {
        gamma: if gamma.is_finite() {
            gamma.clamp(1.0, 2.6)
        } else {
            1.8
        },
        enhanced_contrast: if enhanced_contrast.is_finite() {
            enhanced_contrast.clamp(0.0, 2.0)
        } else {
            0.5
        },
        clear_type_level: effective_ct_level,
        bgr_subpixel,
    }
}

fn compute_cell_metrics(face: &IDWriteFontFace, em_size_px: f32) -> CellMetrics {
    let mut font_metrics = DWRITE_FONT_METRICS::default();
    unsafe {
        face.GetMetrics(&mut font_metrics);
    }
    let upem = (font_metrics.designUnitsPerEm as f32).max(1.0);
    let scale = em_size_px / upem;

    let mut cell_width_px = (em_size_px * 0.6).round().max(1.0) as u32;
    if let Some(m_glyph) = lookup_glyph_index(face, 'M' as u32) {
        let mut gm = DWRITE_GLYPH_METRICS::default();
        if unsafe { face.GetDesignGlyphMetrics(&m_glyph, 1, &mut gm, false) }.is_ok()
            && gm.advanceWidth > 0
        {
            cell_width_px = (gm.advanceWidth as f32 * scale).round().max(1.0) as u32;
        }
    }

    let ascent_px = font_metrics.ascent as f32 * scale;
    let descent_px = font_metrics.descent as f32 * scale;
    let line_gap_px = (font_metrics.lineGap as f32 * scale).max(0.0);
    let raw_height = (ascent_px + descent_px + line_gap_px).max(1.0);
    let cell_height_px = raw_height.ceil().max(1.0) as u32;
    let extra_leading = (cell_height_px as f32 - (ascent_px + descent_px)).max(0.0);
    let baseline_px = (ascent_px + extra_leading * 0.5).round();

    let underline_thickness_px = (font_metrics.underlineThickness as f32 * scale)
        .round()
        .max(1.0);
    // DWrite underlinePosition is negative below the baseline.
    let underline_y_px = (baseline_px - font_metrics.underlinePosition as f32 * scale)
        .round()
        .clamp(
            1.0,
            (cell_height_px as f32 - underline_thickness_px).max(1.0),
        );

    let strikeout_thickness_px = (font_metrics.strikethroughThickness as f32 * scale)
        .round()
        .max(1.0);
    // DWrite strikethroughPosition is positive above the baseline.
    let strikeout_y_px = (baseline_px - font_metrics.strikethroughPosition as f32 * scale)
        .round()
        .clamp(
            1.0,
            (cell_height_px as f32 - strikeout_thickness_px).max(1.0),
        );

    CellMetrics {
        em_size_px,
        cell_width_px,
        cell_height_px,
        baseline_px,
        underline_y_px,
        underline_thickness_px,
        strikeout_y_px,
        strikeout_thickness_px,
    }
}

pub(crate) fn pack_cleartype_rgb_to_rgba(rgb: &[u8], bgr_subpixel: bool) -> Vec<u8> {
    let pixel_count = rgb.len() / 3;
    let mut out = Vec::with_capacity(pixel_count * 4);
    for &[c0, c1, c2] in rgb.as_chunks::<3>().0 {
        let (r, g, b) = if bgr_subpixel {
            (c2, c1, c0)
        } else {
            (c0, c1, c2)
        };
        let max_a = r.max(g).max(b);
        out.extend_from_slice(&[r, g, b, max_a]);
    }
    out
}

fn adjust_wide_glyph_alignment(glyph: &mut RasterizedGlyph, two_cell_width_px: u32) {
    let target = two_cell_width_px as i32;
    let right = glyph.left_px + glyph.width_px as i32;
    if glyph.left_px < 0 {
        glyph.left_px = 0;
    } else if right > target && (glyph.width_px as i32) <= target {
        glyph.left_px = (target - glyph.width_px as i32) / 2;
    }
}

fn composite_glyphs(a: &RasterizedGlyph, b: &RasterizedGlyph) -> RasterizedGlyph {
    let left = a.left_px.min(b.left_px);
    let top = a.top_px.min(b.top_px);
    let right = (a.left_px + a.width_px as i32).max(b.left_px + b.width_px as i32);
    let bottom = (a.top_px + a.height_px as i32).max(b.top_px + b.height_px as i32);
    let width = ((right - left).max(0) as u32).min(MAX_GLYPH_DIMENSION_PX);
    let height = ((bottom - top).max(0) as u32).min(MAX_GLYPH_DIMENSION_PX);
    let mut rgba = vec![0u8; (width as usize) * (height as usize) * 4];

    for src in [a, b] {
        let ox = src.left_px - left;
        let oy = src.top_px - top;
        for y in 0..src.height_px {
            let dy = oy + y as i32;
            if dy < 0 || dy >= height as i32 {
                continue;
            }
            for x in 0..src.width_px {
                let dx = ox + x as i32;
                if dx < 0 || dx >= width as i32 {
                    continue;
                }
                let si = ((y * src.width_px + x) as usize) * 4;
                let di = ((dy as u32 * width + dx as u32) as usize) * 4;
                for c in 0..3 {
                    let da = rgba[di + c] as u32;
                    let sa = src.rgba_coverage[si + c] as u32;
                    // Screen/union coverage: 1 - (1 - da)(1 - sa)
                    rgba[di + c] = (da + sa - (da * sa + 127) / 255).min(255) as u8;
                }
                rgba[di + 3] = rgba[di].max(rgba[di + 1]).max(rgba[di + 2]);
            }
        }
    }

    RasterizedGlyph {
        left_px: left,
        top_px: top,
        width_px: width,
        height_px: height,
        rgba_coverage: rgba,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dwrite_engine_produces_cleartype_subpixel_coverage_for_ascii_cjk_and_bold() {
        let mut engine = DWriteEngine::new().expect("DirectWrite 引擎应能正常初始化");
        let metrics = engine.cell_metrics(TerminalFont::GeistMono, 14.0);
        assert!(metrics.cell_width_px >= 6 && metrics.cell_width_px <= 16);
        assert!(metrics.cell_height_px >= 12 && metrics.cell_height_px <= 28);
        assert!(metrics.baseline_px > 0.0 && metrics.baseline_px < metrics.cell_height_px as f32);

        let glyph_m = engine.rasterize_cluster(
            TerminalFont::GeistMono,
            FontStyle::REGULAR,
            14.0,
            "M",
            false,
        );
        assert!(!glyph_m.is_empty());
        // Subpixel ClearType must produce asymmetric RGB channel coverage on curved/diagonal stems.
        let glyph_s = engine.rasterize_cluster(
            TerminalFont::GeistMono,
            FontStyle::REGULAR,
            14.0,
            "S",
            false,
        );
        assert!(!glyph_s.is_empty());
        let has_subpixel_variation = glyph_s
            .rgba_coverage
            .as_chunks::<4>()
            .0
            .iter()
            .any(|px| px[0] != px[1] || px[1] != px[2]);
        assert!(
            has_subpixel_variation,
            "DirectWrite 3x1 ClearType 应对斜/曲笔画产生 R/G/B 次像素差异"
        );

        // Bold & Italic & CJK fallback & combining accents should all rasterize cleanly.
        let glyph_bold = engine.rasterize_cluster(
            TerminalFont::GeistMono,
            FontStyle {
                bold: true,
                italic: false,
            },
            14.0,
            "W",
            false,
        );
        assert!(!glyph_bold.is_empty());

        let glyph_italic = engine.rasterize_cluster(
            TerminalFont::GeistMono,
            FontStyle {
                bold: false,
                italic: true,
            },
            14.0,
            "g",
            false,
        );
        assert!(!glyph_italic.is_empty());

        let glyph_cjk = engine.rasterize_cluster(
            TerminalFont::GeistMono,
            FontStyle::REGULAR,
            14.0,
            "中",
            true,
        );
        assert!(!glyph_cjk.is_empty());

        let glyph_combining = engine.rasterize_cluster(
            TerminalFont::GeistMono,
            FontStyle::REGULAR,
            14.0,
            "e\u{301}",
            false,
        );
        assert!(!glyph_combining.is_empty());

        let space = engine.rasterize_cluster(
            TerminalFont::GeistMono,
            FontStyle::REGULAR,
            14.0,
            " ",
            false,
        );
        assert!(space.is_empty());
    }

    #[test]
    fn bgr_subpixel_packing_swaps_red_and_blue_channels() {
        let raw = [10u8, 20, 30, 200, 150, 50];
        assert_eq!(
            pack_cleartype_rgb_to_rgba(&raw, false),
            vec![10, 20, 30, 30, 200, 150, 50, 200]
        );
        assert_eq!(
            pack_cleartype_rgb_to_rgba(&raw, true),
            vec![30, 20, 10, 30, 50, 150, 200, 200]
        );
    }
}
