struct Uniforms {
    viewport_size_px: vec2<f32>,
    atlas_size_px: vec2<f32>,
    gamma: f32,
    enhanced_contrast: f32,
    clear_type_level: f32,
    is_srgb_target: u32,
};

@group(0) @binding(0)
var<uniform> u_frame: Uniforms;

fn linear_from_gamma_rgb(srgb: vec3<f32>) -> vec3<f32> {
    let cutoff = srgb < vec3<f32>(0.04045);
    let lower = srgb / vec3<f32>(12.92);
    let higher = pow((srgb + vec3<f32>(0.055)) / vec3<f32>(1.055), vec3<f32>(2.4));
    return select(higher, lower, cutoff);
}

fn px_to_ndc(px: vec2<f32>) -> vec4<f32> {
    let size = max(u_frame.viewport_size_px, vec2<f32>(1.0, 1.0));
    let x = (px.x / size.x) * 2.0 - 1.0;
    let y = 1.0 - (px.y / size.y) * 2.0;
    return vec4<f32>(x, y, 0.0, 1.0);
}

fn quad_corner(vertex_index: u32) -> vec2<f32> {
    switch vertex_index {
        case 0u: { return vec2<f32>(0.0, 0.0); }
        case 1u: { return vec2<f32>(1.0, 0.0); }
        case 2u: { return vec2<f32>(0.0, 1.0); }
        case 3u: { return vec2<f32>(0.0, 1.0); }
        case 4u: { return vec2<f32>(1.0, 0.0); }
        default: { return vec2<f32>(1.0, 1.0); }
    }
}

struct RectOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) color: vec4<f32>,
};

@vertex
fn vs_rect(
    @builtin(vertex_index) vertex_index: u32,
    @location(0) rect_pos_px: vec2<f32>,
    @location(1) rect_size_px: vec2<f32>,
    @location(2) color: vec4<f32>,
) -> RectOut {
    let corner = quad_corner(vertex_index);
    let px = rect_pos_px + corner * rect_size_px;
    var out: RectOut;
    out.pos = px_to_ndc(px);
    out.color = color;
    return out;
}

@fragment
fn fs_rect(in: RectOut) -> @location(0) vec4<f32> {
    if u_frame.is_srgb_target != 0u {
        return vec4<f32>(linear_from_gamma_rgb(in.color.rgb), in.color.a);
    }
    return in.color;
}

struct GlyphOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) fg_color: vec4<f32>,
    @location(2) bg_color: vec4<f32>,
};

@group(1) @binding(0)
var atlas_tex: texture_2d<f32>;
@group(1) @binding(1)
var atlas_sampler: sampler;

@vertex
fn vs_glyph(
    @builtin(vertex_index) vertex_index: u32,
    @location(0) glyph_pos_px: vec2<f32>,
    @location(1) glyph_size_px: vec2<f32>,
    @location(2) uv_min: vec2<f32>,
    @location(3) uv_max: vec2<f32>,
    @location(4) fg_color: vec4<f32>,
    @location(5) bg_color: vec4<f32>,
) -> GlyphOut {
    let corner = quad_corner(vertex_index);
    let px = glyph_pos_px + corner * glyph_size_px;
    var out: GlyphOut;
    out.pos = px_to_ndc(px);
    let uv_px = mix(uv_min, uv_max, corner);
    out.uv = uv_px / max(u_frame.atlas_size_px, vec2<f32>(1.0, 1.0));
    out.fg_color = fg_color;
    out.bg_color = bg_color;
    return out;
}

fn dwrite_enhance_contrast(alpha: vec3<f32>, k: f32) -> vec3<f32> {
    return alpha * (k + 1.0) / (alpha * k + 1.0);
}

fn compute_lcd_coverage(raw_cov: vec3<f32>, fg_srgb: vec3<f32>) -> vec3<f32> {
    // Respect ClearType level by blending between grayscale average and RGB subpixel mask.
    let gray = vec3<f32>((raw_cov.r + raw_cov.g + raw_cov.b) / 3.0);
    var alpha = mix(gray, raw_cov, clamp(u_frame.clear_type_level, 0.0, 1.0));

    // DirectWrite contrast enhancement scales inversely with foreground luminance.
    let fg_luma = dot(fg_srgb, vec3<f32>(0.30, 0.59, 0.11));
    let contrast_k = u_frame.enhanced_contrast * (1.0 - fg_luma);
    alpha = clamp(dwrite_enhance_contrast(alpha, contrast_k), vec3<f32>(0.0), vec3<f32>(1.0));
    return alpha;
}

fn gamma_correct_alpha(alpha: vec3<f32>, fg_srgb: vec3<f32>, gamma: f32) -> vec3<f32> {
    let inv_gamma = 1.0 / clamp(gamma, 1.0, 2.6);
    let a_light = pow(alpha, vec3<f32>(inv_gamma));
    let a_dark = vec3<f32>(1.0) - pow(vec3<f32>(1.0) - alpha, vec3<f32>(inv_gamma));
    return mix(a_dark, a_light, fg_srgb);
}

// Fallback single-source LCD fragment shader when DUAL_SOURCE_BLENDING is unavailable.
@fragment
fn fs_glyph_fallback(in: GlyphOut) -> @location(0) vec4<f32> {
    let raw_cov = textureSample(atlas_tex, atlas_sampler, in.uv).rgb;
    if max(raw_cov.r, max(raw_cov.g, raw_cov.b)) <= 0.001 {
        discard;
    }
    let alpha = compute_lcd_coverage(raw_cov, in.fg_color.rgb);
    let gamma = clamp(u_frame.gamma, 1.0, 2.6);
    let fg_g = pow(max(in.fg_color.rgb, vec3<f32>(0.0)), vec3<f32>(gamma));
    let bg_g = pow(max(in.bg_color.rgb, vec3<f32>(0.0)), vec3<f32>(gamma));
    let blended_srgb = pow(mix(bg_g, fg_g, alpha), vec3<f32>(1.0 / gamma));
    if u_frame.is_srgb_target != 0u {
        return vec4<f32>(linear_from_gamma_rgb(blended_srgb), 1.0);
    }
    return vec4<f32>(blended_srgb, 1.0);
}
