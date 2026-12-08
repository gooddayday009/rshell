use crate::terminal_dwrite::{CellMetrics, ClearTypeParams, DWriteEngine, FontStyle};
use bytemuck::{Pod, Zeroable};
use eframe::egui::{self, Color32, Rect};
use eframe::egui_wgpu::{self, CallbackResources, CallbackTrait, RenderState, ScreenDescriptor};
use eframe::wgpu;
use rshell_core::config::{TerminalFont, TerminalTheme};
use rshell_terminal::{Flags, Snapshot};
use std::collections::{HashMap, HashSet};
use std::num::NonZeroU64;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

const INITIAL_ATLAS_SIZE: u32 = 1024;
const MAX_ATLAS_SIZE: u32 = 4096;
const ATLAS_RESET_THRESHOLD: u32 = 3584;
const ATLAS_PADDING_PX: u32 = 1;

static NEXT_DRAW_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone)]
pub struct TerminalDWriteHandle {
    engine: Arc<Mutex<DWriteEngine>>,
}

impl TerminalDWriteHandle {
    pub fn cell_metrics(&self, font: TerminalFont, em_size_px: f32) -> CellMetrics {
        self.engine.lock().unwrap().cell_metrics(font, em_size_px)
    }
}

pub fn renderer_disabled_by_env() -> bool {
    std::env::var("RSHELL_TERMINAL_RENDERER")
        .map(|v| v.eq_ignore_ascii_case("egui") || v.eq_ignore_ascii_case("fallback"))
        .unwrap_or(false)
}

pub fn install(cc: &eframe::CreationContext<'_>) -> bool {
    if renderer_disabled_by_env() {
        return false;
    }
    let Some(render_state) = cc.wgpu_render_state.as_ref() else {
        return false;
    };
    let Ok(engine) = DWriteEngine::new() else {
        return false;
    };
    let engine = Arc::new(Mutex::new(engine));
    let renderer = TerminalWgpuRenderer::new(render_state, Arc::clone(&engine));
    render_state
        .renderer
        .write()
        .callback_resources
        .insert(renderer);

    let handle = TerminalDWriteHandle { engine };
    cc.egui_ctx
        .data_mut(|data| data.insert_temp(egui::Id::unique("rshell_terminal_dwrite"), handle));
    true
}

pub fn handle(ctx: &egui::Context) -> Option<TerminalDWriteHandle> {
    ctx.data(|data| {
        data.get_temp::<TerminalDWriteHandle>(egui::Id::unique("rshell_terminal_dwrite"))
    })
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct Uniforms {
    viewport_size_px: [f32; 2],
    atlas_size_px: [f32; 2],
    gamma: f32,
    enhanced_contrast: f32,
    clear_type_level: f32,
    is_srgb_target: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct RectInstance {
    pos_px: [f32; 2],
    size_px: [f32; 2],
    color: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct GlyphInstance {
    pos_px: [f32; 2],
    size_px: [f32; 2],
    uv_min_px: [f32; 2],
    uv_max_px: [f32; 2],
    fg_color: [f32; 4],
    bg_color: [f32; 4],
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct GlyphKey {
    font: TerminalFont,
    style_bits: u8,
    em_size_px: u32,
    wide: bool,
    text: String,
}

#[derive(Clone, Copy, Debug)]
struct AtlasEntry {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    left_px: i32,
    top_px: i32,
}

impl AtlasEntry {
    fn empty() -> Self {
        Self {
            x: 0,
            y: 0,
            width: 0,
            height: 0,
            left_px: 0,
            top_px: 0,
        }
    }

    fn is_empty(self) -> bool {
        self.width == 0 || self.height == 0
    }
}

struct PendingUpload {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

struct GlyphAtlas {
    size: u32,
    gpu_size: u32,
    cursor_x: u32,
    cursor_y: u32,
    row_height: u32,
    entries: HashMap<GlyphKey, AtlasEntry>,
    pending_uploads: Vec<PendingUpload>,
    texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
    bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
}

impl GlyphAtlas {
    fn new(device: &wgpu::Device) -> Self {
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("rshell_terminal_atlas_bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        multisampled: false,
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::NonFiltering),
                    count: None,
                },
            ],
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("rshell_terminal_atlas_sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            mipmap_filter: wgpu::MipmapFilterMode::Nearest,
            ..Default::default()
        });

        let (texture, bind_group) = create_atlas_texture_and_bind_group(
            device,
            &bind_group_layout,
            &sampler,
            INITIAL_ATLAS_SIZE,
        );

        Self {
            size: INITIAL_ATLAS_SIZE,
            gpu_size: INITIAL_ATLAS_SIZE,
            cursor_x: ATLAS_PADDING_PX,
            cursor_y: ATLAS_PADDING_PX,
            row_height: 0,
            entries: HashMap::new(),
            pending_uploads: Vec::new(),
            texture,
            bind_group,
            bind_group_layout,
            sampler,
        }
    }

    fn maybe_reset_between_frames(&mut self) {
        if self.size >= MAX_ATLAS_SIZE && self.cursor_y >= ATLAS_RESET_THRESHOLD {
            self.entries.clear();
            self.pending_uploads.clear();
            self.cursor_x = ATLAS_PADDING_PX;
            self.cursor_y = ATLAS_PADDING_PX;
            self.row_height = 0;
        }
    }

    fn get_or_rasterize(
        &mut self,
        engine: &mut DWriteEngine,
        font: TerminalFont,
        style: FontStyle,
        em_size_px: u32,
        wide: bool,
        text: &str,
    ) -> AtlasEntry {
        let key = GlyphKey {
            font,
            style_bits: style.bits(),
            em_size_px,
            wide,
            text: text.to_owned(),
        };
        if let Some(entry) = self.entries.get(&key) {
            return *entry;
        }

        let glyph = engine.rasterize_cluster(font, style, em_size_px as f32, text, wide);
        if glyph.is_empty() {
            let empty = AtlasEntry::empty();
            self.entries.insert(key, empty);
            return empty;
        }

        let Some((x, y)) = self.allocate_slot(glyph.width_px, glyph.height_px) else {
            return AtlasEntry::empty();
        };

        let entry = AtlasEntry {
            x,
            y,
            width: glyph.width_px,
            height: glyph.height_px,
            left_px: glyph.left_px,
            top_px: glyph.top_px,
        };
        self.pending_uploads.push(PendingUpload {
            x,
            y,
            width: glyph.width_px,
            height: glyph.height_px,
            rgba: glyph.rgba_coverage,
        });
        self.entries.insert(key, entry);
        entry
    }

    fn allocate_slot(&mut self, w: u32, h: u32) -> Option<(u32, u32)> {
        loop {
            if self.cursor_x + w + ATLAS_PADDING_PX > self.size {
                self.cursor_x = ATLAS_PADDING_PX;
                self.cursor_y = self
                    .cursor_y
                    .saturating_add(self.row_height)
                    .saturating_add(ATLAS_PADDING_PX);
                self.row_height = 0;
            }
            if self.cursor_y + h + ATLAS_PADDING_PX <= self.size {
                let pos = (self.cursor_x, self.cursor_y);
                self.cursor_x += w + ATLAS_PADDING_PX;
                self.row_height = self.row_height.max(h);
                return Some(pos);
            }
            if self.size < MAX_ATLAS_SIZE {
                self.size = (self.size * 2).min(MAX_ATLAS_SIZE);
                continue;
            }
            return None;
        }
    }

    fn flush_to_gpu(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
    ) {
        if self.size != self.gpu_size {
            let (new_texture, new_bind_group) = create_atlas_texture_and_bind_group(
                device,
                &self.bind_group_layout,
                &self.sampler,
                self.size,
            );
            encoder.copy_texture_to_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::TexelCopyTextureInfo {
                    texture: &new_texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::Extent3d {
                    width: self.gpu_size,
                    height: self.gpu_size,
                    depth_or_array_layers: 1,
                },
            );
            self.texture = new_texture;
            self.bind_group = new_bind_group;
            self.gpu_size = self.size;
        }

        for upload in self.pending_uploads.drain(..) {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: upload.x,
                        y: upload.y,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                &upload.rgba,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(upload.width * 4),
                    rows_per_image: Some(upload.height),
                },
                wgpu::Extent3d {
                    width: upload.width,
                    height: upload.height,
                    depth_or_array_layers: 1,
                },
            );
        }
    }
}

fn create_atlas_texture_and_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    size: u32,
) -> (wgpu::Texture, wgpu::BindGroup) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("rshell_terminal_glyph_atlas"),
        size: wgpu::Extent3d {
            width: size,
            height: size,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_DST
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("rshell_terminal_atlas_bg"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    });
    (texture, bind_group)
}

#[derive(Clone, Debug)]
struct DrawBatch {
    uniform_offset: u32,
    bg_rects: Range<u32>,
    glyphs: Range<u32>,
    overlay_rects: Range<u32>,
}

struct TerminalWgpuRenderer {
    engine: Arc<Mutex<DWriteEngine>>,
    atlas: GlyphAtlas,
    is_srgb_target: bool,
    uniform_stride: u32,

    rect_pipeline: wgpu::RenderPipeline,
    glyph_pipeline: wgpu::RenderPipeline,
    uniform_bgl: wgpu::BindGroupLayout,
    uniform_buffer: wgpu::Buffer,
    uniform_bind_group: wgpu::BindGroup,
    uniform_capacity_bytes: u64,

    rect_buffer: wgpu::Buffer,
    rect_capacity: usize,
    glyph_buffer: wgpu::Buffer,
    glyph_capacity: usize,

    current_pass_nr: u64,
    uploaded_this_frame: bool,
    uniform_slots: Vec<(Uniforms, u32)>,
    rect_staging: Vec<RectInstance>,
    glyph_staging: Vec<GlyphInstance>,
    batches: HashMap<u64, DrawBatch>,
}

impl TerminalWgpuRenderer {
    fn new(render_state: &RenderState, engine: Arc<Mutex<DWriteEngine>>) -> Self {
        let device = &render_state.device;
        let target_format = render_state.target_format;
        let is_srgb_target = target_format.is_srgb();
        let dual_source = device
            .features()
            .contains(wgpu::Features::DUAL_SOURCE_BLENDING);

        let min_align = device.limits().min_uniform_buffer_offset_alignment.max(32);
        let uniform_size = std::mem::size_of::<Uniforms>() as u32;
        let uniform_stride = uniform_size.div_ceil(min_align) * min_align;

        let atlas = GlyphAtlas::new(device);

        let uniform_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("rshell_terminal_uniform_bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: true,
                    min_binding_size: NonZeroU64::new(uniform_size as u64),
                },
                count: None,
            }],
        });

        let initial_uniform_bytes = (uniform_stride as u64) * 8;
        let uniform_buffer = create_uniform_buffer(device, initial_uniform_bytes);
        let uniform_bind_group =
            create_uniform_bind_group(device, &uniform_bgl, &uniform_buffer, uniform_size as u64);

        let base_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("rshell_terminal_lcd_base"),
            source: wgpu::ShaderSource::Wgsl(include_str!("terminal_lcd.wgsl").into()),
        });

        let rect_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("rshell_terminal_rect_pl"),
            bind_group_layouts: &[Some(&uniform_bgl)],
            immediate_size: 0,
        });

        let rect_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("rshell_terminal_rect_pipeline"),
            layout: Some(&rect_pipeline_layout),
            vertex: wgpu::VertexState {
                module: &base_shader,
                entry_point: Some("vs_rect"),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<RectInstance>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &wgpu::vertex_attr_array![
                        0 => Float32x2,
                        1 => Float32x2,
                        2 => Float32x4
                    ],
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &base_shader,
                entry_point: Some("fs_rect"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: target_format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: wgpu::PipelineCompilationOptions::default(),
            }),
            multiview_mask: None,
            cache: None,
        });

        let glyph_pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("rshell_terminal_glyph_pl"),
                bind_group_layouts: &[Some(&uniform_bgl), Some(&atlas.bind_group_layout)],
                immediate_size: 0,
            });

        let glyph_vertex_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<GlyphInstance>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &wgpu::vertex_attr_array![
                0 => Float32x2,
                1 => Float32x2,
                2 => Float32x2,
                3 => Float32x2,
                4 => Float32x4,
                5 => Float32x4
            ],
        };

        let glyph_pipeline = if dual_source {
            let dual_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("rshell_terminal_lcd_dual"),
                source: wgpu::ShaderSource::Wgsl(include_str!("terminal_lcd_dual.wgsl").into()),
            });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("rshell_terminal_glyph_dual_pipeline"),
                layout: Some(&glyph_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &dual_shader,
                    entry_point: Some("vs_glyph"),
                    buffers: &[Some(glyph_vertex_layout)],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &dual_shader,
                    entry_point: Some("fs_glyph_dual"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: target_format,
                        blend: Some(wgpu::BlendState {
                            color: wgpu::BlendComponent {
                                src_factor: wgpu::BlendFactor::Src1,
                                dst_factor: wgpu::BlendFactor::OneMinusSrc1,
                                operation: wgpu::BlendOperation::Add,
                            },
                            alpha: wgpu::BlendComponent {
                                src_factor: wgpu::BlendFactor::One,
                                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                                operation: wgpu::BlendOperation::Add,
                            },
                        }),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                multiview_mask: None,
                cache: None,
            })
        } else {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("rshell_terminal_glyph_fallback_pipeline"),
                layout: Some(&glyph_pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &base_shader,
                    entry_point: Some("vs_glyph"),
                    buffers: &[Some(glyph_vertex_layout)],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                primitive: wgpu::PrimitiveState {
                    topology: wgpu::PrimitiveTopology::TriangleList,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &base_shader,
                    entry_point: Some("fs_glyph_fallback"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: target_format,
                        blend: Some(wgpu::BlendState::REPLACE),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                multiview_mask: None,
                cache: None,
            })
        };

        let rect_capacity = 1024;
        let glyph_capacity = 4096;
        let rect_buffer = create_instance_buffer(
            device,
            "rshell_terminal_rect_instances",
            rect_capacity * std::mem::size_of::<RectInstance>(),
        );
        let glyph_buffer = create_instance_buffer(
            device,
            "rshell_terminal_glyph_instances",
            glyph_capacity * std::mem::size_of::<GlyphInstance>(),
        );

        Self {
            engine,
            atlas,
            is_srgb_target,
            uniform_stride,
            rect_pipeline,
            glyph_pipeline,
            uniform_bgl,
            uniform_buffer,
            uniform_bind_group,
            uniform_capacity_bytes: initial_uniform_bytes,
            rect_buffer,
            rect_capacity,
            glyph_buffer,
            glyph_capacity,
            current_pass_nr: u64::MAX,
            uploaded_this_frame: false,
            uniform_slots: Vec::new(),
            rect_staging: Vec::new(),
            glyph_staging: Vec::new(),
            batches: HashMap::new(),
        }
    }

    fn begin_frame_if_needed(&mut self, pass_nr: u64) {
        if self.current_pass_nr != pass_nr {
            self.current_pass_nr = pass_nr;
            self.uploaded_this_frame = false;
            self.uniform_slots.clear();
            self.rect_staging.clear();
            self.glyph_staging.clear();
            self.batches.clear();
            self.atlas.maybe_reset_between_frames();
        }
    }

    fn prepare_callback(&mut self, callback: &TerminalPaintCallback, screen: &ScreenDescriptor) {
        self.begin_frame_if_needed(callback.pass_nr);

        let viewport_px = egui::epaint::ViewportInPixels::from_points(
            &callback.rect,
            screen.pixels_per_point,
            screen.size_in_pixels,
        );
        if viewport_px.width_px <= 0 || viewport_px.height_px <= 0 {
            return;
        }

        let ppp = screen.pixels_per_point.max(1.0);
        let origin_x_px = (callback.inner_min.x * ppp).round() - viewport_px.left_px as f32;
        let origin_y_px = (callback.inner_min.y * ppp).round() - viewport_px.top_px as f32;
        let cell_w_px = callback.metrics.cell_width_px as f32;
        let cell_h_px = callback.metrics.cell_height_px as f32;
        let baseline_px = callback.metrics.baseline_px;
        let em_size_px = callback.metrics.em_size_px.round().max(8.0) as u32;

        let (bg_rgb, _, _) = crate::terminal_appearance::colors(callback.theme);
        let default_bg = Color32::from_rgb(bg_rgb[0], bg_rgb[1], bg_rgb[2]);
        let default_bg_f = color32_to_f32(default_bg);

        let bg_start = self.rect_staging.len() as u32;
        // Full terminal area background fill.
        self.rect_staging.push(RectInstance {
            pos_px: [0.0, 0.0],
            size_px: [viewport_px.width_px as f32, viewport_px.height_px as f32],
            color: default_bg_f,
        });

        let snapshot = &callback.snapshot;
        let mut cell_bgs: HashMap<(usize, usize), Color32> = HashMap::new();
        let mut bg_run: Option<(f32, f32, f32, Color32)> = None;
        for cell in &snapshot.cells {
            if cell.row >= snapshot.rows {
                continue;
            }
            let bg = if cell.selected {
                Color32::from_rgb(52, 78, 110)
            } else if callback.highlights.contains(&(cell.row, cell.col)) {
                Color32::from_rgb(117, 88, 22)
            } else {
                crate::terminal_appearance::themed_color(cell.bg, cell.bg_index, callback.theme)
            };
            if bg != default_bg {
                cell_bgs.insert((cell.row, cell.col), bg);
            }
            let x = origin_x_px + cell.col as f32 * cell_w_px;
            let y = origin_y_px + cell.row as f32 * cell_h_px;
            if let Some((rx, ry, rw, color)) = &mut bg_run
                && *color == bg
                && (*ry - y).abs() < 0.1
                && ((*rx + *rw) - x).abs() < 0.1
            {
                *rw += cell_w_px;
            } else {
                if let Some((rx, ry, rw, color)) = bg_run.take() {
                    self.rect_staging.push(RectInstance {
                        pos_px: [rx, ry],
                        size_px: [rw, cell_h_px],
                        color: color32_to_f32(color),
                    });
                }
                if bg != default_bg {
                    bg_run = Some((x, y, cell_w_px, bg));
                }
            }
        }
        if let Some((rx, ry, rw, color)) = bg_run {
            self.rect_staging.push(RectInstance {
                pos_px: [rx, ry],
                size_px: [rw, cell_h_px],
                color: color32_to_f32(color),
            });
        }

        let cursor_bg = Color32::from_rgb(0, 255, 0);
        if let Some((row, col)) = snapshot.cursor {
            self.rect_staging.push(RectInstance {
                pos_px: [
                    origin_x_px + col as f32 * cell_w_px,
                    origin_y_px + row as f32 * cell_h_px,
                ],
                size_px: [cell_w_px, cell_h_px],
                color: color32_to_f32(cursor_bg),
            });
        }
        let bg_end = self.rect_staging.len() as u32;

        let glyph_start = self.glyph_staging.len() as u32;
        let mut overlay_rects: Vec<RectInstance> = Vec::new();
        let clear_type: ClearTypeParams;

        {
            let mut engine = self.engine.lock().unwrap();
            clear_type = engine.clear_type_params();

            for cell in &snapshot.cells {
                if cell.row >= snapshot.rows {
                    continue;
                }
                if cell.flags.intersects(
                    Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER | Flags::HIDDEN,
                ) {
                    continue;
                }

                let is_cursor = snapshot.cursor == Some((cell.row, cell.col));
                let mut fg = if is_cursor {
                    Color32::BLACK
                } else {
                    crate::terminal_appearance::themed_color(cell.fg, cell.fg_index, callback.theme)
                };
                if !is_cursor
                    && callback.theme != TerminalTheme::Xterm
                    && cell.flags.contains(Flags::DIM)
                    && cell.fg_index.is_some()
                {
                    fg = Color32::from_rgb(
                        (fg.r() as f32 * 0.65) as u8,
                        (fg.g() as f32 * 0.65) as u8,
                        (fg.b() as f32 * 0.65) as u8,
                    );
                }

                let cell_bg = if is_cursor {
                    cursor_bg
                } else {
                    cell_bgs
                        .get(&(cell.row, cell.col))
                        .copied()
                        .unwrap_or(default_bg)
                };
                let cell_x = origin_x_px + cell.col as f32 * cell_w_px;
                let cell_y = origin_y_px + cell.row as f32 * cell_h_px;
                let wide = cell.flags.contains(Flags::WIDE_CHAR);
                let span_px = if wide { cell_w_px * 2.0 } else { cell_w_px };

                if !cell.text.is_empty() && !cell.text.chars().all(|c| c == ' ') {
                    let style = FontStyle {
                        bold: cell.flags.contains(Flags::BOLD),
                        italic: cell.flags.contains(Flags::ITALIC),
                    };
                    let entry = self.atlas.get_or_rasterize(
                        &mut engine,
                        callback.font,
                        style,
                        em_size_px,
                        wide,
                        &cell.text,
                    );
                    if !entry.is_empty() {
                        self.glyph_staging.push(GlyphInstance {
                            pos_px: [
                                cell_x + entry.left_px as f32,
                                cell_y + baseline_px + entry.top_px as f32,
                            ],
                            size_px: [entry.width as f32, entry.height as f32],
                            uv_min_px: [entry.x as f32, entry.y as f32],
                            uv_max_px: [
                                (entry.x + entry.width) as f32,
                                (entry.y + entry.height) as f32,
                            ],
                            fg_color: color32_to_f32(fg),
                            bg_color: color32_to_f32(cell_bg),
                        });
                    }
                }

                if cell.flags.intersects(Flags::ALL_UNDERLINES) {
                    let y = cell_y + callback.metrics.underline_y_px;
                    overlay_rects.push(RectInstance {
                        pos_px: [cell_x, y],
                        size_px: [span_px, callback.metrics.underline_thickness_px],
                        color: color32_to_f32(fg),
                    });
                    if cell.flags.contains(Flags::DOUBLE_UNDERLINE) {
                        overlay_rects.push(RectInstance {
                            pos_px: [
                                cell_x,
                                (y + callback.metrics.underline_thickness_px + 1.0)
                                    .min(cell_y + cell_h_px - 1.0),
                            ],
                            size_px: [span_px, callback.metrics.underline_thickness_px],
                            color: color32_to_f32(fg),
                        });
                    }
                }
                if cell.flags.contains(Flags::STRIKEOUT) {
                    overlay_rects.push(RectInstance {
                        pos_px: [cell_x, cell_y + callback.metrics.strikeout_y_px],
                        size_px: [span_px, callback.metrics.strikeout_thickness_px],
                        color: color32_to_f32(fg),
                    });
                }
            }
        }
        let glyph_end = self.glyph_staging.len() as u32;

        let overlay_start = self.rect_staging.len() as u32;
        self.rect_staging.extend(overlay_rects);
        let overlay_end = self.rect_staging.len() as u32;

        let uniform_offset = (self.uniform_slots.len() as u32) * self.uniform_stride;
        self.uniform_slots.push((
            Uniforms {
                viewport_size_px: [viewport_px.width_px as f32, viewport_px.height_px as f32],
                atlas_size_px: [self.atlas.size as f32, self.atlas.size as f32],
                gamma: clear_type.gamma,
                enhanced_contrast: clear_type.enhanced_contrast,
                clear_type_level: clear_type.clear_type_level,
                is_srgb_target: u32::from(self.is_srgb_target),
            },
            uniform_offset,
        ));

        self.batches.insert(
            callback.draw_id,
            DrawBatch {
                uniform_offset,
                bg_rects: bg_start..bg_end,
                glyphs: glyph_start..glyph_end,
                overlay_rects: overlay_start..overlay_end,
            },
        );
    }

    fn finish_prepare_frame(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
    ) {
        if self.uploaded_this_frame {
            return;
        }
        self.uploaded_this_frame = true;

        self.atlas.flush_to_gpu(device, queue, encoder);

        // Ensure every batch's uniform sees the final atlas size (in case a later pane grew the atlas).
        let final_atlas = [self.atlas.size as f32, self.atlas.size as f32];
        let required_uniform_bytes =
            (self.uniform_slots.len().max(1) as u64) * (self.uniform_stride as u64);
        if required_uniform_bytes > self.uniform_capacity_bytes {
            let new_cap = required_uniform_bytes.next_power_of_two();
            self.uniform_buffer = create_uniform_buffer(device, new_cap);
            self.uniform_bind_group = create_uniform_bind_group(
                device,
                &self.uniform_bgl,
                &self.uniform_buffer,
                std::mem::size_of::<Uniforms>() as u64,
            );
            self.uniform_capacity_bytes = new_cap;
        }
        for (uniform, offset) in &mut self.uniform_slots {
            uniform.atlas_size_px = final_atlas;
            queue.write_buffer(
                &self.uniform_buffer,
                *offset as u64,
                bytemuck::bytes_of(uniform),
            );
        }

        if !self.rect_staging.is_empty() {
            if self.rect_staging.len() > self.rect_capacity {
                self.rect_capacity = self.rect_staging.len().next_power_of_two();
                self.rect_buffer = create_instance_buffer(
                    device,
                    "rshell_terminal_rect_instances",
                    self.rect_capacity * std::mem::size_of::<RectInstance>(),
                );
            }
            queue.write_buffer(
                &self.rect_buffer,
                0,
                bytemuck::cast_slice(&self.rect_staging),
            );
        }

        if !self.glyph_staging.is_empty() {
            if self.glyph_staging.len() > self.glyph_capacity {
                self.glyph_capacity = self.glyph_staging.len().next_power_of_two();
                self.glyph_buffer = create_instance_buffer(
                    device,
                    "rshell_terminal_glyph_instances",
                    self.glyph_capacity * std::mem::size_of::<GlyphInstance>(),
                );
            }
            queue.write_buffer(
                &self.glyph_buffer,
                0,
                bytemuck::cast_slice(&self.glyph_staging),
            );
        }
    }

    fn paint_callback(&self, draw_id: u64, render_pass: &mut wgpu::RenderPass<'static>) {
        let Some(batch) = self.batches.get(&draw_id) else {
            return;
        };

        if !batch.bg_rects.is_empty() {
            render_pass.set_pipeline(&self.rect_pipeline);
            render_pass.set_bind_group(0, &self.uniform_bind_group, &[batch.uniform_offset]);
            render_pass.set_vertex_buffer(0, self.rect_buffer.slice(..));
            render_pass.draw(0..6, batch.bg_rects.clone());
        }

        if !batch.glyphs.is_empty() {
            render_pass.set_pipeline(&self.glyph_pipeline);
            render_pass.set_bind_group(0, &self.uniform_bind_group, &[batch.uniform_offset]);
            render_pass.set_bind_group(1, &self.atlas.bind_group, &[]);
            render_pass.set_vertex_buffer(0, self.glyph_buffer.slice(..));
            render_pass.draw(0..6, batch.glyphs.clone());
        }

        if !batch.overlay_rects.is_empty() {
            render_pass.set_pipeline(&self.rect_pipeline);
            render_pass.set_bind_group(0, &self.uniform_bind_group, &[batch.uniform_offset]);
            render_pass.set_vertex_buffer(0, self.rect_buffer.slice(..));
            render_pass.draw(0..6, batch.overlay_rects.clone());
        }
    }
}

pub struct TerminalPaintCallback {
    draw_id: u64,
    pass_nr: u64,
    rect: Rect,
    inner_min: egui::Pos2,
    font: TerminalFont,
    theme: TerminalTheme,
    metrics: CellMetrics,
    snapshot: Arc<Snapshot>,
    highlights: Arc<HashSet<(usize, usize)>>,
}

#[allow(clippy::too_many_arguments)]
pub fn paint_callback(
    ctx: &egui::Context,
    rect: Rect,
    inner_min: egui::Pos2,
    font: TerminalFont,
    theme: TerminalTheme,
    metrics: CellMetrics,
    snapshot: Arc<Snapshot>,
    highlights: HashSet<(usize, usize)>,
) -> egui::PaintCallback {
    let callback = TerminalPaintCallback {
        draw_id: NEXT_DRAW_ID.fetch_add(1, Ordering::Relaxed),
        pass_nr: ctx.cumulative_pass_nr(),
        rect,
        inner_min,
        font,
        theme,
        metrics,
        snapshot,
        highlights: Arc::new(highlights),
    };
    egui_wgpu::Callback::new_paint_callback(rect, callback)
}

impl CallbackTrait for TerminalPaintCallback {
    fn prepare(
        &self,
        _device: &wgpu::Device,
        _queue: &wgpu::Queue,
        screen_descriptor: &ScreenDescriptor,
        _egui_encoder: &mut wgpu::CommandEncoder,
        callback_resources: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        if let Some(renderer) = callback_resources.get_mut::<TerminalWgpuRenderer>() {
            renderer.prepare_callback(self, screen_descriptor);
        }
        Vec::new()
    }

    fn finish_prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        egui_encoder: &mut wgpu::CommandEncoder,
        callback_resources: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        if let Some(renderer) = callback_resources.get_mut::<TerminalWgpuRenderer>() {
            renderer.finish_prepare_frame(device, queue, egui_encoder);
        }
        Vec::new()
    }

    fn paint(
        &self,
        _info: egui::PaintCallbackInfo,
        render_pass: &mut wgpu::RenderPass<'static>,
        callback_resources: &CallbackResources,
    ) {
        if let Some(renderer) = callback_resources.get::<TerminalWgpuRenderer>() {
            renderer.paint_callback(self.draw_id, render_pass);
        }
    }
}

fn create_uniform_buffer(device: &wgpu::Device, size: u64) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("rshell_terminal_uniform_buffer"),
        size,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn create_uniform_bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    buffer: &wgpu::Buffer,
    binding_size: u64,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("rshell_terminal_uniform_bg"),
        layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer,
                offset: 0,
                size: NonZeroU64::new(binding_size),
            }),
        }],
    })
}

fn create_instance_buffer(device: &wgpu::Device, label: &str, size_bytes: usize) -> wgpu::Buffer {
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: (size_bytes.max(64)) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    })
}

fn color32_to_f32(color: Color32) -> [f32; 4] {
    [
        color.r() as f32 / 255.0,
        color.g() as f32 / 255.0,
        color.b() as f32 / 255.0,
        color.a() as f32 / 255.0,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gamma_correct_alpha_scalar(alpha: f32, fg: f32, gamma: f32) -> f32 {
        let inv_gamma = 1.0 / gamma.clamp(1.0, 2.6);
        let a_light = alpha.powf(inv_gamma);
        let a_dark = 1.0 - (1.0 - alpha).powf(inv_gamma);
        a_dark * (1.0 - fg) + a_light * fg
    }

    #[test]
    fn lcd_gamma_alpha_correction_matches_physical_blending_at_endpoints() {
        let gamma = 1.8_f32;
        for alpha in [0.0_f32, 0.25, 0.5, 0.75, 1.0] {
            // White text on black background: fg=1, bg=0 -> out = alpha^(1/gamma)
            let corr_white = gamma_correct_alpha_scalar(alpha, 1.0, gamma);
            let expected_white = alpha.powf(1.0 / gamma);
            assert!((corr_white - expected_white).abs() < 1e-5);

            // Black text on white background: fg=0, bg=1 -> out = (1 - alpha)^(1/gamma)
            let corr_black = gamma_correct_alpha_scalar(alpha, 0.0, gamma);
            let out_black = 1.0 - corr_black;
            let expected_black = (1.0 - alpha).powf(1.0 / gamma);
            assert!((out_black - expected_black).abs() < 1e-5);
        }
        // Alpha boundaries always remain exact for any foreground color.
        for fg in [0.0_f32, 0.3, 0.7, 1.0] {
            assert_eq!(gamma_correct_alpha_scalar(0.0, fg, gamma), 0.0);
            assert_eq!(gamma_correct_alpha_scalar(1.0, fg, gamma), 1.0);
        }
    }

    #[test]
    fn shader_uniforms_and_instance_layouts_are_aligned() {
        assert_eq!(std::mem::size_of::<Uniforms>() % 16, 0);
        assert_eq!(std::mem::size_of::<RectInstance>(), 32);
        assert_eq!(std::mem::size_of::<GlyphInstance>(), 64);
    }

    #[test]
    fn wgpu_dx12_compiles_lcd_shaders_and_pipelines() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        rt.block_on(async {
            let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
                backends: wgpu::Backends::DX12,
                ..wgpu::InstanceDescriptor::new_without_display_handle()
            });
            let Some(adapter) = instance
                .request_adapter(&wgpu::RequestAdapterOptions::default())
                .await
                .ok()
            else {
                return;
            };
            let supports_dual = adapter
                .features()
                .contains(wgpu::Features::DUAL_SOURCE_BLENDING);
            let required_features = if supports_dual {
                wgpu::Features::DUAL_SOURCE_BLENDING
            } else {
                wgpu::Features::empty()
            };
            let (device, _queue) = adapter
                .request_device(&wgpu::DeviceDescriptor {
                    label: Some("test_terminal_lcd_device"),
                    required_features,
                    ..Default::default()
                })
                .await
                .expect("DX12 device creation should succeed");

            let target_format = wgpu::TextureFormat::Bgra8Unorm;
            let uniform_size = std::mem::size_of::<Uniforms>() as u64;
            let uniform_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: None,
                entries: &[wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: NonZeroU64::new(uniform_size),
                    },
                    count: None,
                }],
            });
            let atlas = GlyphAtlas::new(&device);
            let base_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("test_base"),
                source: wgpu::ShaderSource::Wgsl(include_str!("terminal_lcd.wgsl").into()),
            });
            let glyph_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: None,
                bind_group_layouts: &[Some(&uniform_bgl), Some(&atlas.bind_group_layout)],
                immediate_size: 0,
            });
            let glyph_layout = wgpu::VertexBufferLayout {
                array_stride: std::mem::size_of::<GlyphInstance>() as u64,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &wgpu::vertex_attr_array![
                    0 => Float32x2,
                    1 => Float32x2,
                    2 => Float32x2,
                    3 => Float32x2,
                    4 => Float32x4,
                    5 => Float32x4
                ],
            };
            // Always validate fallback LCD pipeline.
            let _fallback = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("test_fallback"),
                layout: Some(&glyph_pl),
                vertex: wgpu::VertexState {
                    module: &base_shader,
                    entry_point: Some("vs_glyph"),
                    buffers: &[Some(glyph_layout.clone())],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &base_shader,
                    entry_point: Some("fs_glyph_fallback"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: target_format,
                        blend: Some(wgpu::BlendState::REPLACE),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                multiview_mask: None,
                cache: None,
            });
            // Validate dual-source LCD pipeline whenever DX12 adapter supports it.
            assert!(
                supports_dual,
                "Windows DX12 adapter should support DUAL_SOURCE_BLENDING"
            );
            let dual_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("test_dual"),
                source: wgpu::ShaderSource::Wgsl(include_str!("terminal_lcd_dual.wgsl").into()),
            });
            let _dual = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("test_dual_pipeline"),
                layout: Some(&glyph_pl),
                vertex: wgpu::VertexState {
                    module: &dual_shader,
                    entry_point: Some("vs_glyph"),
                    buffers: &[Some(glyph_layout)],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &dual_shader,
                    entry_point: Some("fs_glyph_dual"),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: target_format,
                        blend: Some(wgpu::BlendState {
                            color: wgpu::BlendComponent {
                                src_factor: wgpu::BlendFactor::Src1,
                                dst_factor: wgpu::BlendFactor::OneMinusSrc1,
                                operation: wgpu::BlendOperation::Add,
                            },
                            alpha: wgpu::BlendComponent {
                                src_factor: wgpu::BlendFactor::One,
                                dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
                                operation: wgpu::BlendOperation::Add,
                            },
                        }),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                }),
                multiview_mask: None,
                cache: None,
            });
        });
    }
}
