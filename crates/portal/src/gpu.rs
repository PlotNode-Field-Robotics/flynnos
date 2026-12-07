//! The wgpu cell renderer: turns a ratatui buffer into instanced quads
//! (backgrounds, procedural lines, glyphs from the atlas, and glow halos).

use flynnos_ui_core::{Role, Theme};
use flynnos_ui_tui::RenderInfo;
use ratatui_core::buffer::Buffer;
use ratatui_core::style::{Color, Modifier};

use crate::glyphs::{ATLAS_SIZE, Glyphs, is_box, is_horizontal_box, joined_corner, procedural};

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Quad {
    rect: [f32; 4],
    uv: [f32; 4],
    color: [f32; 4],
    params: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
struct Globals {
    screen: [f32; 2],
    atlas: [f32; 2],
}

/// One image quad: pixel rect and normalised texture coordinates.
#[repr(C)]
#[derive(Clone, Copy, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct ImageInst {
    rect: [f32; 4],
    uv: [f32; 4],
}

/// An image to draw this frame: its pixels (uploaded once per key) and
/// where it goes.
#[derive(Clone, Debug)]
pub struct ImageQuad {
    pub key: u64,
    pub width: u32,
    pub height: u32,
    pub rgba: std::sync::Arc<Vec<u8>>,
    pub inst: ImageInst,
}

/// The images of `info`, placed in pixels: each fills its cells' width with
/// its `src` part; the height follows the image's aspect, cut at the cells'
/// last row.
pub fn image_quads(info: &RenderInfo, cell: [f32; 2], origin: [f32; 2]) -> Vec<ImageQuad> {
    info.images
        .iter()
        .filter(|d| d.image.width > 0 && d.image.height > 0 && d.image.src[2] > 0.0)
        .map(|d| {
            let im = &d.image;
            let [sx, sy, sw, sh] = im.src;
            let w = f32::from(d.cols) * cell[0];
            let full_h = sh * w / sw;
            let max_h = f32::from(d.rows) * cell[1];
            // cut at the last row: take only the part of the source that fits
            let (h, sh) = if full_h > max_h {
                (max_h, sh * max_h / full_h)
            } else {
                (full_h, sh)
            };
            let (iw, ih) = (im.width as f32, im.height as f32);
            ImageQuad {
                key: im.key,
                width: im.width,
                height: im.height,
                rgba: std::sync::Arc::clone(&im.rgba),
                inst: ImageInst {
                    rect: [
                        origin[0] + f32::from(d.x) * cell[0],
                        origin[1] + f32::from(d.y) * cell[1],
                        w,
                        h,
                    ],
                    uv: [sx / iw, sy / ih, (sx + sw) / iw, (sy + sh) / ih],
                },
            }
        })
        .collect()
}

const KIND_SOLID: f32 = 0.0;
const KIND_GLYPH: f32 = 1.0;
const KIND_GLOW: f32 = 2.0;

/// The quads for one frame, in draw order.
#[derive(Default)]
pub struct Frame {
    pub quads: Vec<Quad>,
    /// Ranges: solids [0, glow_start), glows [glow_start, glyph_start),
    /// glyphs [glyph_start, len).
    pub glow_start: u32,
    pub glyph_start: u32,
    pub clear: [f64; 3],
    /// Real images, drawn after the cells (over their half-block stand-ins).
    pub images: Vec<ImageQuad>,
}

fn rgba(c: Color, fallback: [u8; 3], alpha: f32) -> [f32; 4] {
    let [r, g, b] = match c {
        Color::Rgb(r, g, b) => [r, g, b],
        _ => fallback,
    };
    [
        f32::from(r) / 255.0,
        f32::from(g) / 255.0,
        f32::from(b) / 255.0,
        alpha,
    ]
}

/// The background of the cell at (x + dx, y + dy); outside the buffer, or
/// unset, it is the clear colour.
fn bg_at(buf: &Buffer, x: u16, y: u16, dx: i32, dy: i32, clear: Color) -> Color {
    let nx = i32::from(x) + dx;
    let ny = i32::from(y) + dy;
    let (Ok(nx), Ok(ny)) = (u16::try_from(nx), u16::try_from(ny)) else {
        return clear;
    };
    match buf.cell((nx, ny)) {
        Some(c) if c.bg != Color::Reset => c.bg,
        _ => clear,
    }
}

/// The first character of the cell at (x + dx, y).
fn sym_at(buf: &Buffer, x: u16, y: u16, dx: i32) -> Option<char> {
    let nx = u16::try_from(i32::from(x) + dx).ok()?;
    buf.cell((nx, y))?.symbol().chars().next()
}

/// Is this (non-line) cell part of a border's top or bottom run, such as a
/// title written over the border (` COMMAND `)? True when its colour region
/// ends just above or below it and a horizontal border line continues on
/// both sides of it in the same colour.
fn on_border_run(buf: &Buffer, x: u16, y: u16, own: Color, clear: Color) -> bool {
    let up = bg_at(buf, x, y, 0, -1, clear);
    let down = bg_at(buf, x, y, 0, 1, clear);
    if up == own && down == own {
        return false;
    }
    let side = |step: i32| {
        let mut i = i32::from(x) + step;
        while let Ok(nx) = u16::try_from(i) {
            let Some(c) = buf.cell((nx, y)) else {
                return false;
            };
            let bg = if c.bg == Color::Reset { clear } else { c.bg };
            if bg != own {
                return false;
            }
            if c.symbol().chars().next().is_some_and(is_horizontal_box) {
                return true;
            }
            i += step;
        }
        false
    };
    side(-1) && side(1)
}

/// Builds the quads for `buf`, placed at `origin` (pixels) with the
/// glyphs' cell size. Colours are sRGB values blended in sRGB space, as a
/// browser does, so the window matches the mockups.
pub fn build_frame(
    buf: &Buffer,
    info: &RenderInfo,
    theme: &Theme,
    bg_role: Role,
    glyphs: &mut Glyphs,
    origin: [f32; 2],
) -> Frame {
    let cell = glyphs.cell;
    let clear_rgb = theme.color(bg_role);
    let clear = [clear_rgb.0, clear_rgb.1, clear_rgb.2];
    let text = theme.color(Role::Text);
    let text = [text.0, text.1, text.2];
    let mut solids = Vec::new();
    let mut lines = Vec::new();
    let mut glows = Vec::new();
    let mut glyph_quads = Vec::new();
    let area = buf.area;
    let glow_radius = (cell.h * 0.9).round();
    let clear_color = Color::Rgb(clear[0], clear[1], clear[2]);
    let norm = |c: Color| if c == Color::Reset { clear_color } else { c };
    for y in area.top()..area.bottom() {
        for x in area.left()..area.right() {
            let Some(c) = buf.cell((x, y)) else { continue };
            let px = origin[0] + f32::from(x) * cell.w;
            let py = origin[1] + f32::from(y) * cell.h;
            let raw = c.symbol().chars().next();
            // A viewfinder corner on a pane border joins the border.
            let first = raw.map(|ch| {
                let dx: i32 = if matches!(ch, '⌜' | '⌞') { 1 } else { -1 };
                joined_corner(ch, sym_at(buf, x, y, dx)).unwrap_or(ch)
            });
            let own = norm(c.bg);
            if first.is_some_and(is_box) || on_border_run(buf, x, y, own, clear_color) {
                // A border cell: the line runs through its middle, so only
                // the quarters on the inside of the line take the cell's
                // fill; the outer quarters take the neighbour's colour. This
                // keeps a pane's fill from showing as a half-cell band
                // outside its border.
                let (hx, hy) = ((cell.w / 2.0).floor(), (cell.h / 2.0).floor());
                for (dx, dy) in [(-1i32, -1i32), (1, -1), (-1, 1), (1, 1)] {
                    let h = bg_at(buf, x, y, dx, 0, clear_color);
                    let v = bg_at(buf, x, y, 0, dy, clear_color);
                    let colour = if v != own {
                        v
                    } else if h != own {
                        h
                    } else {
                        own
                    };
                    if colour == clear_color {
                        continue;
                    }
                    let (qx, qw) = if dx < 0 { (0.0, hx) } else { (hx, cell.w - hx) };
                    let (qy, qh) = if dy < 0 { (0.0, hy) } else { (hy, cell.h - hy) };
                    solids.push(Quad {
                        rect: [px + qx, py + qy, qw, qh],
                        uv: [0.0; 4],
                        color: rgba(colour, clear, 1.0),
                        params: [KIND_SOLID, 0.0, 0.0, 0.0],
                    });
                }
            } else if own != clear_color {
                solids.push(Quad {
                    rect: [px, py, cell.w, cell.h],
                    uv: [0.0; 4],
                    color: rgba(own, clear, 1.0),
                    params: [KIND_SOLID, 0.0, 0.0, 0.0],
                });
            }
            let Some(ch) = first else {
                continue;
            };
            if ch == ' ' {
                continue;
            }
            let fg = rgba(c.fg, text, 1.0);
            let glowing = info
                .glow
                .iter()
                .any(|r| x >= r.x && x < r.right() && y >= r.y && y < r.bottom());
            if glowing {
                let r = glow_radius;
                glows.push(Quad {
                    rect: [px - r, py - r, cell.w + 2.0 * r, cell.h + 2.0 * r],
                    uv: [0.0; 4],
                    color: [fg[0], fg[1], fg[2], 0.10],
                    params: [KIND_GLOW, r, 0.0, 0.0],
                });
            }
            if let Some(rects) = procedural(ch, &cell) {
                for r in rects {
                    lines.push(Quad {
                        rect: [px + r[0], py + r[1], r[2], r[3]],
                        uv: [0.0; 4],
                        color: fg,
                        params: [KIND_SOLID, 0.0, 0.0, 0.0],
                    });
                }
                continue;
            }
            let bold = c.modifier.contains(Modifier::BOLD);
            if let Some(s) = glyphs.slot(ch, bold) {
                let gx = (px + s.left as f32).round();
                let gy = (py + cell.baseline - s.top as f32).round();
                glyph_quads.push(Quad {
                    rect: [gx, gy, s.w as f32, s.h as f32],
                    uv: [
                        s.x as f32,
                        s.y as f32,
                        (s.x + s.w) as f32,
                        (s.y + s.h) as f32,
                    ],
                    color: fg,
                    params: [KIND_GLYPH, 0.0, 0.0, 0.0],
                });
            }
        }
    }
    let mut quads = solids;
    quads.extend(lines);
    let glow_start = quads.len() as u32;
    quads.extend(glows);
    let glyph_start = quads.len() as u32;
    quads.extend(glyph_quads);
    Frame {
        images: image_quads(info, [cell.w, cell.h], origin),
        quads,
        glow_start,
        glyph_start,
        clear: [
            f64::from(clear[0]) / 255.0,
            f64::from(clear[1]) / 255.0,
            f64::from(clear[2]) / 255.0,
        ],
    }
}

/// The most image textures kept on the GPU.
const MAX_TEXTURES: usize = 4;

/// A texture of one image, kept while frames keep drawing it.
struct ImageTex {
    bind: wgpu::BindGroup,
    used: u64,
}

pub struct Renderer {
    image_pipe: wgpu::RenderPipeline,
    image_layout: wgpu::BindGroupLayout,
    image_sampler: wgpu::Sampler,
    image_inst: wgpu::Buffer,
    image_cap: u64,
    image_globals: wgpu::BindGroup,
    textures: std::collections::HashMap<u64, ImageTex>,
    frame_no: u64,
    alpha: wgpu::RenderPipeline,
    additive: wgpu::RenderPipeline,
    globals: wgpu::Buffer,
    atlas: wgpu::Texture,
    bind: wgpu::BindGroup,
    instances: wgpu::Buffer,
    capacity: u64,
}

impl Renderer {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Renderer {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("portal cells"),
            source: wgpu::ShaderSource::Wgsl(include_str!("cells.wgsl").into()),
        });
        let globals = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("globals"),
            size: std::mem::size_of::<Globals>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let atlas = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("glyph atlas"),
            size: wgpu::Extent3d {
                width: ATLAS_SIZE,
                height: ATLAS_SIZE,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("atlas"),
            mag_filter: wgpu::FilterMode::Nearest,
            min_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("cells"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let view = atlas.create_view(&wgpu::TextureViewDescriptor::default());
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("cells"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: globals.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&sampler),
                },
            ],
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("cells"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let attrs = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4];
        let make = |blend: wgpu::BlendState| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("cells"),
                layout: Some(&pl),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs"),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: std::mem::size_of::<Quad>() as u64,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes: &attrs,
                    })],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: None,
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend: Some(blend),
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let alpha = make(wgpu::BlendState::ALPHA_BLENDING);
        let additive = make(wgpu::BlendState {
            color: wgpu::BlendComponent {
                src_factor: wgpu::BlendFactor::SrcAlpha,
                dst_factor: wgpu::BlendFactor::One,
                operation: wgpu::BlendOperation::Add,
            },
            alpha: wgpu::BlendComponent::OVER,
        });
        let capacity = 4096;
        let instances = Self::instance_buffer(device, capacity);

        // images: the globals (group 0) and one texture + sampler (group 1)
        let ishader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("portal images"),
            source: wgpu::ShaderSource::Wgsl(include_str!("image.wgsl").into()),
        });
        let glayout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("image globals"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let image_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("image"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let ipl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("images"),
            bind_group_layouts: &[Some(&glayout), Some(&image_layout)],
            immediate_size: 0,
        });
        let iattrs = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4];
        let image_pipe = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("images"),
            layout: Some(&ipl),
            vertex: wgpu::VertexState {
                module: &ishader,
                entry_point: Some("vs"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<ImageInst>() as u64,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: &iattrs,
                })],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            fragment: Some(wgpu::FragmentState {
                module: &ishader,
                entry_point: Some("fs"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let image_globals = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("image globals"),
            layout: &glayout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: globals.as_entire_binding(),
            }],
        });
        let image_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("image"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let image_cap = 4;
        let image_inst = Self::image_buffer(device, image_cap);
        Renderer {
            image_pipe,
            image_layout,
            image_sampler,
            image_inst,
            image_cap,
            image_globals,
            textures: std::collections::HashMap::new(),
            frame_no: 0,
            alpha,
            additive,
            globals,
            atlas,
            bind,
            instances,
            capacity,
        }
    }

    fn image_buffer(device: &wgpu::Device, capacity: u64) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("image quads"),
            size: capacity * std::mem::size_of::<ImageInst>() as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    /// Makes sure every image of the frame has its texture (uploaded once
    /// per key), and forgets textures no frame has drawn for a while.
    fn prepare_images(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, frame: &Frame) {
        self.frame_no += 1;
        for im in &frame.images {
            if let Some(t) = self.textures.get_mut(&im.key) {
                t.used = self.frame_no;
                continue;
            }
            let limit = device.limits().max_texture_dimension_2d;
            if im.width > limit
                || im.height > limit
                || im.rgba.len() as u64 != u64::from(im.width) * u64::from(im.height) * 4
            {
                continue;
            }
            let size = wgpu::Extent3d {
                width: im.width,
                height: im.height,
                depth_or_array_layers: 1,
            };
            let tex = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("image"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &im.rgba,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(im.width * 4),
                    rows_per_image: None,
                },
                size,
            );
            let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
            let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("image"),
                layout: &self.image_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::TextureView(&view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::Sampler(&self.image_sampler),
                    },
                ],
            });
            self.textures.insert(
                im.key,
                ImageTex {
                    bind,
                    used: self.frame_no,
                },
            );
        }
        // At most MAX_TEXTURES (each can be ~21 MB): window drags and zoom
        // make new width keys, so textures this frame does not draw go first,
        // least recently used first; their pixels stay cached in the viewer.
        let now = self.frame_no;
        while self.textures.len() > MAX_TEXTURES {
            let Some(old) = self
                .textures
                .iter()
                .filter(|(_, t)| t.used < now)
                .min_by_key(|(_, t)| t.used)
                .map(|(k, _)| *k)
            else {
                break;
            };
            self.textures.remove(&old);
        }
        let n = frame.images.len() as u64;
        if n > self.image_cap {
            self.image_cap = n.next_power_of_two();
            self.image_inst = Self::image_buffer(device, self.image_cap);
        }
        if n > 0 {
            let insts: Vec<ImageInst> = frame.images.iter().map(|i| i.inst).collect();
            queue.write_buffer(&self.image_inst, 0, bytemuck::cast_slice(&insts));
        }
    }

    fn instance_buffer(device: &wgpu::Device, capacity: u64) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("quads"),
            size: capacity * std::mem::size_of::<Quad>() as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    /// Uploads pending glyphs to the atlas.
    pub fn upload_glyphs(&self, queue: &wgpu::Queue, glyphs: &mut Glyphs) {
        for u in glyphs.uploads.drain(..) {
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.atlas,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: u.x,
                        y: u.y,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                &u.data,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(u.w),
                    rows_per_image: None,
                },
                wgpu::Extent3d {
                    width: u.w,
                    height: u.h,
                    depth_or_array_layers: 1,
                },
            );
        }
    }

    /// Records the frame into `target`.
    pub fn draw(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        size: [u32; 2],
        frame: &Frame,
    ) {
        queue.write_buffer(
            &self.globals,
            0,
            bytemuck::bytes_of(&Globals {
                screen: [size[0] as f32, size[1] as f32],
                atlas: [ATLAS_SIZE as f32, ATLAS_SIZE as f32],
            }),
        );
        self.prepare_images(device, queue, frame);
        let n = frame.quads.len() as u64;
        if n > self.capacity {
            self.capacity = n.next_power_of_two();
            self.instances = Self::instance_buffer(device, self.capacity);
        }
        if n > 0 {
            queue.write_buffer(&self.instances, 0, bytemuck::cast_slice(&frame.quads));
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("portal"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Clear(wgpu::Color {
                        r: frame.clear[0],
                        g: frame.clear[1],
                        b: frame.clear[2],
                        a: 1.0,
                    }),
                    store: wgpu::StoreOp::Store,
                },
            })],
            ..Default::default()
        });
        if n > 0 {
            pass.set_bind_group(0, &self.bind, &[]);
            pass.set_vertex_buffer(0, self.instances.slice(..));
            pass.set_pipeline(&self.alpha);
            pass.draw(0..6, 0..frame.glow_start);
            pass.set_pipeline(&self.additive);
            pass.draw(0..6, frame.glow_start..frame.glyph_start);
            pass.set_pipeline(&self.alpha);
            pass.draw(0..6, frame.glyph_start..n as u32);
        }
        // the real images, over the half-block cells that stand in for them
        if !frame.images.is_empty() {
            pass.set_pipeline(&self.image_pipe);
            pass.set_bind_group(0, &self.image_globals, &[]);
            pass.set_vertex_buffer(0, self.image_inst.slice(..));
            for (i, im) in frame.images.iter().enumerate() {
                if let Some(t) = self.textures.get(&im.key) {
                    pass.set_bind_group(1, &t.bind, &[]);
                    let i = i as u32;
                    pass.draw(0..6, i..i + 1);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui_core::layout::Rect;

    #[test]
    fn viewfinder_corners_join_the_border_and_stay_corners_in_text() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 9, 1));
        for (x, ch) in "⌜━⌝ ⌜AB⌟".chars().enumerate() {
            buf.cell_mut((x as u16, 0)).unwrap().set_char(ch);
        }
        let theme = Theme::field_kit();
        let mut glyphs = Glyphs::new(20.0);
        let frame = build_frame(
            &buf,
            &RenderInfo::default(),
            &theme,
            Role::Bg,
            &mut glyphs,
            [0.0, 0.0],
        );
        let cell = glyphs.cell;
        let cy = (cell.h / 2.0).floor();
        let solids = &frame.quads[..frame.glow_start as usize];
        // On the border: a line through the cell middle reaching its edge.
        let joined = solids.iter().any(|q| {
            q.rect[0] + q.rect[2] == cell.w && q.rect[1] < cy && q.rect[1] + q.rect[3] > cy
        });
        assert!(joined, "⌜ before ━ is drawn as a joined corner");
        // In text (⌜AB⌟): strokes on the cap line, not the middle.
        let cap_top = (cell.baseline - cell.cap).round();
        let x4 = 4.0 * cell.w;
        assert!(
            solids
                .iter()
                .any(|q| q.rect[0] >= x4 && q.rect[0] < x4 + cell.w && q.rect[1] == cap_top)
        );
    }

    /// A bordered pane over the window background: no pane-coloured fill
    /// may reach outside the centre of its border lines.
    #[test]
    fn pane_fill_stops_at_the_border_line() {
        let theme = Theme::field_kit();
        let pane = theme.color(Role::Pane);
        let pane_c = Color::Rgb(pane.0, pane.1, pane.2);
        let mut buf = Buffer::empty(Rect::new(0, 0, 7, 5));
        // A focused pane: viewfinder corners, heavy lines and a title cell
        // written over the top border.
        let rows = [" ⌜━T━⌝ ", " ┃   ┃ ", " ┃   ┃ ", " ⌞━━━⌟ ", "       "];
        for (y, row) in rows.iter().enumerate() {
            for (x, ch) in row.chars().enumerate() {
                let c = buf.cell_mut((x as u16, y as u16)).unwrap();
                c.set_char(ch);
                if (1..=5).contains(&x) && y <= 3 {
                    c.set_bg(pane_c);
                }
            }
        }
        let mut glyphs = Glyphs::new(20.0);
        let frame = build_frame(
            &buf,
            &RenderInfo::default(),
            &theme,
            Role::Bg,
            &mut glyphs,
            [0.0, 0.0],
        );
        let cell = glyphs.cell;
        let (hx, hy) = ((cell.w / 2.0).floor(), (cell.h / 2.0).floor());
        let want = rgba(pane_c, [0, 0, 0], 1.0);
        let fills: Vec<_> = frame.quads[..frame.glow_start as usize]
            .iter()
            .filter(|q| q.color == want)
            .collect();
        assert!(!fills.is_empty());
        let (left, right) = (cell.w + hx, 5.0 * cell.w + hx);
        let (top, bottom) = (hy, 3.0 * cell.h + hy);
        for q in fills {
            let [x, y, w, h] = q.rect;
            assert!(
                x >= left && x + w <= right,
                "x {x}..{} outside {left}..{right}",
                x + w
            );
            assert!(
                y >= top && y + h <= bottom,
                "y {y}..{} outside {top}..{bottom}",
                y + h
            );
        }
    }

    /// An image fills its cells' width; its height follows its aspect and
    /// is cut at the last row (and the source with it).
    #[test]
    fn image_quads_fill_the_width_and_cut_at_the_last_row() {
        let img = flynnos_ui_core::view::ImageRef {
            key: 7,
            width: 1000,
            height: 2000,
            rgba: std::sync::Arc::new(vec![0; 1000 * 2000 * 4]),
            src: [0.0, 100.0, 1000.0, 2000.0],
        };
        let mut info = RenderInfo::default();
        info.images.push(flynnos_ui_tui::ImageDraw {
            image: img,
            x: 2,
            y: 3,
            cols: 50,
            rows: 10,
        });
        let q = image_quads(&info, [10.0, 20.0], [5.0, 6.0]);
        assert_eq!(q.len(), 1);
        let r = q[0].inst.rect;
        assert_eq!(r, [25.0, 66.0, 500.0, 200.0]);
        // 200 px of a 1000 px drawn height: a fifth of the source shown
        let uv = q[0].inst.uv;
        assert!(
            (uv[1] - 0.05).abs() < 1e-4 && (uv[3] - (0.05 + 0.2)).abs() < 1e-4,
            "{uv:?}"
        );
        assert_eq!((uv[0], uv[2]), (0.0, 1.0));
    }
}
