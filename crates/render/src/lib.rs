//! Draws [`Frame`]s with WebGPU.

mod custom;
mod glow;

pub use custom::Programs;

use bytemuck::{Pod, Zeroable};
use custom::Resources;
use glow::Glow;
use milkdroxide_core::blend::{Map, Mask};
use milkdroxide_core::engine::{Frame, Shaders};
use milkdroxide_core::geometry::{Batch, Kind, Vertex};
use std::future::Future;
use std::mem::size_of;
use std::ops::Range;
use std::sync::Arc;

const FEEDBACK: wgpu::TextureFormat = wgpu::TextureFormat::Rgba16Float;
/// How bright, as a multiple of white, the picture may get before glow is added.
const HIGHEST: f64 = 4.0;
/// What Enhanced mode passes to [`Renderer::set_detail`].
pub const ENHANCED_DETAIL: f32 = 2.0;
/// Extra detail stops here, at the size of a 4K screen, to limit the GPU's work.
const MAX_DETAILED_PIXELS: f32 = 3840.0 * 2160.0;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Params {
    corners: [[f32; 4]; 4],
    decay: f32,
    gamma: f32,
    echo_zoom: f32,
    echo_alpha: f32,
    echo_orient: u32,
    filters: u32,
    detail: f32,
    pad: u32,
    /// The scale and offset of [`Mask`], or 0 to mix by the mesh, then half the
    /// width of the line of light in pixels.
    mask: [f32; 4],
    edge: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GpuVertex([f32; 9]);

impl From<&Vertex> for GpuVertex {
    fn from(v: &Vertex) -> Self {
        let ([x, y], [s, t], [r, g, b, a]) = (v.pos, v.uv, v.rgba);
        Self([x, y, s, t, r, g, b, a, v.radius])
    }
}

struct DrawPipelines {
    /// Indexed by [`Kind`], then by whether blending is additive.
    by_kind: [[wgpu::RenderPipeline; 2]; 4],
}

/// A texture that frees its memory when dropped. Browsers would otherwise keep
/// it until they next collect garbage, and a full-screen one takes megabytes.
/// Drop it only after submitting the commands that use it.
struct Picture(wgpu::TextureView);

impl std::ops::Deref for Picture {
    type Target = wgpu::TextureView;
    fn deref(&self) -> &wgpu::TextureView {
        &self.0
    }
}

impl Drop for Picture {
    fn drop(&mut self) {
        self.0.texture().destroy();
    }
}

/// The two feedback textures, and bind groups for reading each of them.
struct Targets {
    views: [Picture; 2],
    /// Indexed by texture, then by whether sampling wraps.
    groups: [[wgpu::BindGroup; 2]; 2],
}

/// A buffer that is reused every frame and grows when needed.
struct Growable {
    buffer: wgpu::Buffer,
    usage: wgpu::BufferUsages,
}

impl Growable {
    fn new(device: &wgpu::Device, usage: wgpu::BufferUsages, size: u64) -> Self {
        let usage = usage | wgpu::BufferUsages::COPY_DST;
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size,
            usage,
            mapped_at_creation: false,
        });
        Self { buffer, usage }
    }

    fn write(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, data: &[u8]) {
        if data.len() as u64 > self.buffer.size() {
            self.buffer.destroy();
            *self = Self::new(device, self.usage, (data.len() as u64).next_power_of_two());
        }
        if !data.is_empty() {
            queue.write_buffer(&self.buffer, 0, data);
        }
    }
}

pub struct Renderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    layout: wgpu::BindGroupLayout,
    samplers: [wgpu::Sampler; 2],
    params: wgpu::Buffer,
    warp: wgpu::RenderPipeline,
    draw: DrawPipelines,
    /// For drawing on the output, then for drawing on the glow's scene.
    composite: [wgpu::RenderPipeline; 2],
    copy: wgpu::RenderPipeline,
    /// These write how far each pixel has changed over, on the feedback
    /// textures and on the output.
    mask: [wgpu::RenderPipeline; 2],
    /// These make the picture opaque again, in the same two passes.
    opaque: [wgpu::RenderPipeline; 2],
    /// These light the moving edge, on the output and on the glow's scene.
    edge: [wgpu::RenderPipeline; 2],
    order: Order,
    /// Vertices drawn before the warp, for the warp, and after it.
    vertices: [Growable; 3],
    /// Triangles of the warp mesh: first all of them, for this grid, and then
    /// those of each preset while one replaces another.
    indices: Growable,
    grid: [usize; 2],
    /// The size presets see, which is also the size of the output.
    size: [u32; 2],
    /// How many pixels the feedback textures have for each of those, each way:
    /// as asked for, and as used.
    wanted_detail: f32,
    detail: f32,
    targets: Targets,
    /// Which texture holds the previous frame.
    previous: usize,
    output: wgpu::TextureFormat,
    glow: Option<Glow>,
    resources: Resources,
    programs: Programs,
    /// Shaders of the preset being replaced, while that goes on.
    old: Option<Programs>,
}

/// Build a pipeline from two entry points of the shared shader module.
struct Builder<'a> {
    device: &'a wgpu::Device,
    module: wgpu::ShaderModule,
    layout: wgpu::PipelineLayout,
}

impl Builder<'_> {
    /// Build one pipeline to draw the finished picture on `output`, and one to
    /// draw it with brighter highlights for [`glow`].
    fn composites(
        &self,
        vs: &str,
        fs: &str,
        output: wgpu::TextureFormat,
    ) -> [wgpu::RenderPipeline; 2] {
        [(output, 1.0), (FEEDBACK, HIGHEST)].map(|(format, highest)| {
            self.build_with(
                (vs, fs),
                &[Some(mesh_layout())],
                wgpu::PrimitiveTopology::TriangleList,
                format,
                Some(layer_blend()),
                &[("highest", highest)],
            )
        })
    }

    fn build(
        &self,
        entries: (&str, &str),
        buffers: &[Option<wgpu::VertexBufferLayout>],
        topology: wgpu::PrimitiveTopology,
        format: wgpu::TextureFormat,
        blend: Option<wgpu::BlendState>,
    ) -> wgpu::RenderPipeline {
        self.build_with(entries, buffers, topology, format, blend, &[])
    }

    fn build_with(
        &self,
        (vs, fs): (&str, &str),
        buffers: &[Option<wgpu::VertexBufferLayout>],
        topology: wgpu::PrimitiveTopology,
        format: wgpu::TextureFormat,
        blend: Option<wgpu::BlendState>,
        constants: &[(&str, f64)],
    ) -> wgpu::RenderPipeline {
        self.device
            .create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(fs),
                layout: Some(&self.layout),
                vertex: wgpu::VertexState {
                    module: &self.module,
                    entry_point: Some(vs),
                    compilation_options: Default::default(),
                    buffers,
                },
                primitive: wgpu::PrimitiveState {
                    topology,
                    ..Default::default()
                },
                depth_stencil: None,
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &self.module,
                    entry_point: Some(fs),
                    compilation_options: wgpu::PipelineCompilationOptions {
                        constants,
                        ..Default::default()
                    },
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend,
                        write_mask: wgpu::ColorWrites::ALL,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
    }
}

fn blend(additive: bool) -> wgpu::BlendState {
    let part = wgpu::BlendComponent {
        src_factor: wgpu::BlendFactor::SrcAlpha,
        dst_factor: if additive {
            wgpu::BlendFactor::One
        } else {
            wgpu::BlendFactor::OneMinusSrcAlpha
        },
        operation: wgpu::BlendOperation::Add,
    };
    wgpu::BlendState {
        color: part,
        // keep the picture itself opaque
        alpha: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::One,
            dst_factor: wgpu::BlendFactor::OneMinusSrcAlpha,
            operation: wgpu::BlendOperation::Add,
        },
    }
}

/// How the warp and the finished picture are drawn. The alpha already in the
/// picture says how much of it they replace: all of it, unless one preset is
/// replacing another.
pub(crate) fn layer_blend() -> wgpu::BlendState {
    wgpu::BlendState {
        color: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::DstAlpha,
            dst_factor: wgpu::BlendFactor::OneMinusDstAlpha,
            operation: wgpu::BlendOperation::Add,
        },
        alpha: wgpu::BlendComponent::REPLACE,
    }
}

/// Write alpha and leave the colour alone.
fn alpha_only() -> wgpu::BlendState {
    wgpu::BlendState {
        color: wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::Zero,
            dst_factor: wgpu::BlendFactor::One,
            operation: wgpu::BlendOperation::Add,
        },
        alpha: wgpu::BlendComponent::REPLACE,
    }
}

/// A [`Map`] as a texture, and the map it holds.
struct Order {
    map: Option<Arc<Map>>,
    group: wgpu::BindGroup,
    /// What the group reads.
    _texture: Picture,
}

/// A number from 0 to 1 as a 16-bit float.
fn half(v: f32) -> u16 {
    let bits = v.clamp(0.0, 1.0).to_bits();
    let (exponent, fraction) = ((bits >> 23) as i32 - 112, bits & 0x7f_ffff);
    let half = match exponent {
        1.. => (exponent as u32) << 10 | fraction >> 13,
        -9..=0 => (fraction | 0x80_0000) >> (14 - exponent),
        _ => 0,
    };
    half as u16
}

/// The layout for a pass that reads one texture and one set of parameters.
fn simple_layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &[
            wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
        ]
        .into_iter()
        .enumerate()
        .map(|(i, ty)| wgpu::BindGroupLayoutEntry {
            binding: i as u32,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty,
            count: None,
        })
        .collect::<Vec<_>>(),
    })
}

fn simple_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    view: &wgpu::TextureView,
    sampler: &wgpu::Sampler,
    params: &wgpu::Buffer,
) -> wgpu::BindGroup {
    let resources = [
        wgpu::BindingResource::TextureView(view),
        wgpu::BindingResource::Sampler(sampler),
        params.as_entire_binding(),
    ];
    let mut binding = 0..;
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout,
        entries: &resources.map(|resource| wgpu::BindGroupEntry {
            binding: binding.next().unwrap(),
            resource,
        }),
    })
}

/// A texture to draw on and then read. It starts black, as WebGPU guarantees.
fn target(device: &wgpu::Device, label: &str, [width, height]: [u32; 2]) -> Picture {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: FEEDBACK,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    Picture(texture.create_view(&Default::default()))
}

/// A warp mesh vertex, then how opaque the layer is there.
type MeshPoint = [f32; 5];

/// Index the mesh's triangles, leaving out cells with nothing to show.
fn triangles([gx, gy]: [usize; 2], shown: impl Fn(usize) -> bool) -> Vec<u32> {
    let mut out = Vec::with_capacity(gx * gy * 6);
    for y in 0..gy {
        for x in 0..gx {
            let a = y * (gx + 1) + x;
            let c = a + gx + 1;
            if shown(y * gx + x) {
                out.extend([a, a + 1, c, a + 1, c + 1, c].map(|i| i as u32));
            }
        }
    }
    out
}

/// Triangles to draw from the mesh buffers.
type Layer = Range<u32>;

/// What to draw in the warp and composite passes.
struct Layers {
    /// The whole mesh.
    whole: Layer,
    /// Where the old and the new preset show, while one replaces the other.
    below: Layer,
    above: Layer,
    /// The vertex at which the copy of the mesh starts that says how far each
    /// one has changed over.
    copy: usize,
    blending: bool,
}

/// How one of those two passes draws a preset.
struct Stage<'a> {
    /// The preset's own shader for the pass, if it has one.
    own: fn(&Programs) -> &Option<custom::Pass>,
    /// Which of its pipelines to use, and which texture it reads.
    pipeline: usize,
    reads: usize,
    /// What to use without one.
    standard: (&'a wgpu::RenderPipeline, &'a wgpu::BindGroup),
    mask: &'a wgpu::RenderPipeline,
    opaque: &'a wgpu::RenderPipeline,
}

fn mesh_layout() -> wgpu::VertexBufferLayout<'static> {
    const PARTS: [wgpu::VertexAttribute; 3] =
        wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32];
    wgpu::VertexBufferLayout {
        array_stride: size_of::<MeshPoint>() as u64,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &PARTS,
    }
}

impl Renderer {
    /// `output` is the format of the views later passed to [`Renderer::render`].
    /// It must not be an sRGB format: presets work in display values.
    pub fn new(
        device: wgpu::Device,
        queue: wgpu::Queue,
        output: wgpu::TextureFormat,
        width: u32,
        height: u32,
    ) -> Self {
        let layout = simple_layout(&device);
        let b = Builder {
            device: &device,
            module: device.create_shader_module(wgpu::include_wgsl!("shaders.wgsl")),
            layout: device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: None,
                bind_group_layouts: &[Some(&layout)],
                immediate_size: 0,
            }),
        };
        use wgpu::PrimitiveTopology::{LineList, TriangleList};
        let verts = wgpu::VertexBufferLayout {
            array_stride: size_of::<GpuVertex>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &wgpu::vertex_attr_array![0 => Float32x2, 1 => Float32x2, 2 => Float32x4, 3 => Float32],
        };
        let draw = |fs, topology| {
            [false, true].map(|additive| {
                let buffers = [Some(verts.clone())];
                b.build(
                    ("draw_vs", fs),
                    &buffers,
                    topology,
                    FEEDBACK,
                    Some(blend(additive)),
                )
            })
        };
        let draw = DrawPipelines {
            by_kind: [
                draw("fill_fs", TriangleList),
                draw("textured_fs", TriangleList),
                draw("fill_fs", LineList),
                draw("smooth_fs", TriangleList),
            ],
        };
        let mesh = |fs, format, blend| {
            b.build(
                ("screen_vs", fs),
                &[Some(mesh_layout())],
                TriangleList,
                format,
                Some(blend),
            )
        };
        let warp = b.build(
            ("warp_vs", "warp_fs"),
            &[Some(mesh_layout())],
            TriangleList,
            FEEDBACK,
            Some(layer_blend()),
        );
        let mask = [FEEDBACK, output].map(|format| mesh("mask_fs", format, alpha_only()));
        let opaque = [FEEDBACK, output].map(|format| mesh("opaque_fs", format, alpha_only()));
        let edge = [output, FEEDBACK].map(|format| mesh("edge_fs", format, blend(true)));
        let composite = b.composites("screen_vs", "composite_fs", output);
        let copy = b.build(("copy_vs", "copy_fs"), &[], TriangleList, FEEDBACK, None);
        let samplers = [wgpu::AddressMode::ClampToEdge, wgpu::AddressMode::Repeat].map(|mode| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                address_mode_u: mode,
                address_mode_v: mode,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            })
        });
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("params"),
            size: size_of::<Params>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let vertices = [0; 3].map(|_| Growable::new(&device, wgpu::BufferUsages::VERTEX, 1 << 16));
        let indices = Growable::new(&device, wgpu::BufferUsages::INDEX, 1 << 16);
        let size = Self::limit(&device, [width, height]);
        let targets = Self::targets(&device, &layout, &samplers, &params, size);
        let (group, texture) = Self::order(
            &device,
            &queue,
            &layout,
            &samplers[0],
            &params,
            [1, 1],
            &[0],
        );
        let order = Order {
            map: None,
            group,
            _texture: texture,
        };
        let mut resources = Resources::new(&device, &queue);
        resources.resize(&device, size, &targets.views);
        Self {
            device,
            queue,
            layout,
            samplers,
            params,
            warp,
            draw,
            composite,
            copy,
            mask,
            opaque,
            edge,
            order,
            vertices,
            indices,
            grid: [0; 2],
            size,
            wanted_detail: 1.0,
            detail: 1.0,
            targets,
            previous: 0,
            output,
            glow: None,
            resources,
            programs: Programs::default(),
            old: None,
        }
    }

    fn targets(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        samplers: &[wgpu::Sampler; 2],
        params: &wgpu::Buffer,
        size: [u32; 2],
    ) -> Targets {
        let views = [0, 1].map(|_| target(device, "feedback", size));
        let groups = [&views[0], &views[1]].map(|view| {
            [&samplers[0], &samplers[1]].map(|s| simple_group(device, layout, view, s, params))
        });
        Targets { views, groups }
    }

    /// Make a texture of a [`Map`]'s values, and a bind group to read it with.
    fn order(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        params: &wgpu::Buffer,
        [width, height]: [u32; 2],
        halves: &[u16],
    ) -> (wgpu::BindGroup, Picture) {
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("order"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        queue.write_texture(
            texture.as_image_copy(),
            bytemuck::cast_slice(halves),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(width * 2),
                rows_per_image: Some(height),
            },
            size,
        );
        let view = Picture(texture.create_view(&Default::default()));
        let group = simple_group(device, layout, &view, sampler, params);
        (group, view)
    }

    /// Have the texture hold this frame's map, which lasts for a whole change.
    fn update_order(&mut self, mask: Option<&Mask>) {
        let map = mask.map(|m| &m.map);
        let same = match (&self.order.map, map) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if let (false, Some(map)) = (same, map) {
            let halves: Vec<u16> = map.order.iter().map(|v| half(*v)).collect();
            let (group, texture) = Self::order(
                &self.device,
                &self.queue,
                &self.layout,
                &self.samplers[0],
                &self.params,
                map.size.map(|s| s as u32),
                &halves,
            );
            (self.order.group, self.order._texture) = (group, texture);
        }
        self.order.map = map.cloned();
    }

    fn limit(device: &wgpu::Device, size: [u32; 2]) -> [u32; 2] {
        size.map(|s| s.clamp(1, device.limits().max_texture_dimension_2d))
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }
    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }
    /// The picture size, after limiting it to what the GPU supports.
    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    /// Change the picture size. The picture so far is stretched to fit.
    pub fn resize(&mut self, width: u32, height: u32) {
        let size = Self::limit(&self.device, [width, height]);
        if self.size != size {
            self.size = size;
            self.rebuild();
            if let Some(glow) = &mut self.glow {
                glow.resize(&self.device, size);
            }
        }
    }

    /// Make bright parts of the picture glow, or stop. While this is on, views
    /// passed to [`Renderer::render`] must have the format given here. The flag
    /// says that they show sRGB values above 1 as brighter than white.
    pub fn set_glow(&mut self, output: Option<(wgpu::TextureFormat, bool)>) {
        self.glow = output
            .map(|(format, hdr)| Glow::new(&self.device, &self.queue, format, self.size, hdr));
    }

    /// Feed the picture back at up to `detail` times the output size each way.
    /// Presets still see the output size, so that what they measure in pixels
    /// keeps its proportions. 1 is what MilkDrop does. It stays at 1 for presets
    /// whose patterns grow from single pixels.
    pub fn set_detail(&mut self, detail: f32) {
        self.wanted_detail = detail;
        self.update_detail();
    }

    /// The detail in use, after any limits.
    pub fn detail(&self) -> f32 {
        self.detail
    }

    fn update_detail(&mut self) {
        if self.detail != self.practical_detail() {
            self.rebuild();
        }
    }

    /// Pixels in the feedback textures for each output pixel, each way, after
    /// limiting it to what is practical.
    fn practical_detail(&self) -> f32 {
        if self.programs.fixed_detail || self.old.as_ref().is_some_and(|o| o.fixed_detail) {
            return 1.0;
        }
        let [w, h] = self.size.map(|s| s as f32);
        let largest = self.device.limits().max_texture_dimension_2d as f32;
        let most = (MAX_DETAILED_PIXELS / (w * h)).sqrt();
        self.wanted_detail
            .min(most)
            .min(largest / w.max(h))
            .max(1.0)
    }

    /// Replace the feedback textures, keeping the picture.
    fn rebuild(&mut self) {
        self.detail = self.practical_detail();
        let inner = self.size.map(|s| (s as f32 * self.detail) as u32);
        let targets = Self::targets(
            &self.device,
            &self.layout,
            &self.samplers,
            &self.params,
            Self::limit(&self.device, inner),
        );
        let old = std::mem::replace(&mut self.targets, targets);
        let old_blurs = self
            .resources
            .resize(&self.device, self.size, &self.targets.views);
        let mut enc = self.device.create_command_encoder(&Default::default());
        let mut copy = |to: &wgpu::TextureView, group: &wgpu::BindGroup| {
            let mut pass = begin(&mut enc, to, wgpu::LoadOp::Clear(wgpu::Color::BLACK));
            pass.set_pipeline(&self.copy);
            pass.set_bind_group(0, group, &[]);
            pass.draw(0..3, 0..1);
        };
        let previous = self.previous;
        copy(&self.targets.views[previous], &old.groups[previous][0]);
        // the next warp can read these before they are drawn again
        for (from, to) in old_blurs.iter().zip(self.resources.blurred()) {
            let (layout, clamp) = (&self.layout, &self.samplers[0]);
            copy(
                to,
                &simple_group(&self.device, layout, from, clamp, &self.params),
            );
        }
        self.queue.submit([enc.finish()]);
        self.bind();
    }

    /// Connect the shaders to the current textures.
    fn bind(&mut self) {
        for programs in [Some(&mut self.programs), self.old.as_mut()]
            .into_iter()
            .flatten()
        {
            self.resources
                .bind(&self.device, programs, &self.targets.views);
        }
    }

    /// Build pipelines for a preset's own shaders, ready for
    /// [`Renderer::set_programs`]. The renderer stays usable meanwhile.
    /// Also returns a warning for each shader that the GPU refused.
    pub fn prepare(
        &self,
        shaders: &Shaders,
    ) -> impl Future<Output = (Programs, Vec<String>)> + 'static {
        custom::prepare(self.device.clone(), self.output, shaders.clone())
    }

    /// Use these shaders from the next frame on. The picture carries over.
    pub fn set_programs(&mut self, programs: Programs) {
        self.programs = programs;
        self.old = None;
        self.bind();
        self.update_detail();
    }

    /// Change to these shaders gradually. Use this with
    /// [`Engine::blend_from`](milkdroxide_core::engine::Engine::blend_from),
    /// whose frames say how far the change has gone.
    pub fn blend_programs(&mut self, programs: Programs) {
        let old = std::mem::replace(&mut self.programs, programs);
        self.old = Some(old);
        self.bind();
        self.update_detail();
    }

    /// Supply an image that presets can read as `sampler_<name>`.
    pub fn set_image(&mut self, name: &str, size: [u32; 2], rgba: &[u8]) -> Result<(), String> {
        self.resources
            .set_image(&self.device, &self.queue, name, size, rgba)?;
        self.bind();
        Ok(())
    }

    /// Images that the current preset reads and nobody has supplied. They look
    /// black.
    pub fn missing_images(&self) -> Vec<String> {
        self.resources.missing(&self.programs)
    }

    /// Draw the next frame and show it on `output`.
    pub fn render(&mut self, frame: &Frame, output: &wgpu::TextureView) {
        // this can replace the textures, so it comes before anything uses them
        if frame.mix.is_empty() && self.old.take().is_some() {
            self.update_detail();
        }
        self.update_order(frame.mask.as_ref());
        self.write_params(frame);
        let layers = self.write_mesh(frame);

        let (prev, next) = (self.previous, 1 - self.previous);
        let [prev_view, next_view] = [prev, next].map(|i| &self.targets.views[i]);
        let mut enc = self.device.create_command_encoder(&Default::default());

        if !frame.before_warp.draws.is_empty() {
            let mut pass = begin(&mut enc, prev_view, wgpu::LoadOp::Load);
            // cannot read the texture being drawn on, so bind the other one
            pass.set_bind_group(0, &self.targets.groups[next][0], &[]);
            self.batch(&mut pass, &frame.before_warp, &self.vertices[0]);
        }
        {
            let mut pass = begin(&mut enc, next_view, wgpu::LoadOp::Clear(wgpu::Color::BLACK));
            let warp = Stage {
                own: |p| &p.warp,
                pipeline: 0,
                reads: prev,
                standard: (&self.warp, &self.targets.groups[prev][frame.wrap as usize]),
                mask: &self.mask[0],
                opaque: &self.opaque[0],
            };
            self.draw_layers(&mut pass, &layers, warp);
            // textured shapes always wrap
            pass.set_bind_group(0, &self.targets.groups[prev][1], &[]);
            self.batch(&mut pass, &frame.after_warp, &self.vertices[2]);
        }
        // MilkDrop blurs the frame before the warp, not after it
        let readers = [Some(&self.programs), self.old.as_ref()];
        let readers: Vec<_> = readers.into_iter().flatten().collect();
        self.resources.blur(&mut enc, &readers, prev);
        {
            let to = self.glow.as_ref().map_or(output, |g| g.scene());
            let glows = self.glow.is_some() as usize;
            let mut pass = begin(&mut enc, to, wgpu::LoadOp::Clear(wgpu::Color::BLACK));
            let composite = Stage {
                own: |p| &p.composite,
                pipeline: glows,
                reads: next,
                standard: (&self.composite[glows], &self.targets.groups[next][1]),
                mask: &self.mask[1 - glows],
                opaque: &self.opaque[1 - glows],
            };
            self.draw_layers(&mut pass, &layers, composite);
            let lit = frame.mask.as_ref().is_some_and(|m| m.edge[3] > 0.0);
            if layers.blending && lit {
                self.draw_mask(&mut pass, &self.edge[glows], &layers.above, 0);
            }
        }
        if let Some(glow) = &self.glow {
            glow.draw(&mut enc, output);
        }
        self.queue.submit([enc.finish()]);
        self.previous = next;
    }

    /// Hand the frame's settings to the shaders.
    fn write_params(&self, frame: &Frame) {
        let mask = frame.mask.as_ref();
        let (scale, offset) = mask.map_or((0.0, 0.0), |m| (m.scale, m.offset));
        let line = (self.size[0].min(self.size[1]) as f32 * 0.004).max(1.5);
        let c = &frame.composite;
        let filters = [c.brighten, c.darken, c.solarize, c.invert];
        let params = Params {
            corners: c.corners.map(|[r, g, b]| [r, g, b, 1.0]),
            decay: frame.decay,
            gamma: c.gamma,
            echo_zoom: c.echo_zoom,
            echo_alpha: c.echo_alpha,
            echo_orient: c.echo_orient,
            filters: filters.iter().rev().fold(0, |n, f| n << 1 | *f as u32),
            detail: self.detail,
            pad: 0,
            mask: [scale, offset, line, 0.0],
            edge: mask.map_or([0.0; 4], |m| m.edge),
        };
        self.queue
            .write_buffer(&self.params, 0, bytemuck::bytes_of(&params));
        for (programs, values) in [
            (Some(&self.programs), &frame.uniforms),
            (self.old.as_ref(), &frame.old_uniforms),
        ] {
            let buffer = programs.and_then(|p| p.uniforms.as_ref());
            if let (Some(buffer), Some(values)) = (buffer, values) {
                self.queue
                    .write_buffer(buffer, 0, bytemuck::cast_slice(&values[..]));
            }
        }
        self.resources.write(&self.queue, &frame.blur);
    }

    /// Hand the frame's vertices to the GPU.
    fn write_mesh(&mut self, frame: &Frame) -> Layers {
        let points = frame.mesh.iter().map(|[x, y, u, v]| [*x, *y, *u, *v, 1.0]);
        let mut mesh: Vec<MeshPoint> = points.collect();
        let every = (frame.grid[0] * frame.grid[1] * 6) as u32;
        let mut layers = Layers {
            whole: 0..every,
            below: 0..0,
            above: 0..0,
            copy: mesh.len(),
            blending: self.old.is_some() && !frame.layers.is_empty(),
        };
        // the list of all triangles only changes with the grid
        let mut list = Vec::new();
        if self.grid != frame.grid || layers.blending {
            list = triangles(frame.grid, |_| true);
            self.grid = frame.grid;
        }
        if layers.blending {
            for (i, mix) in frame.mix.iter().enumerate() {
                let [x, y, u, v, _] = mesh[i];
                mesh.push([x, y, u, v, *mix]);
            }
            // each preset is only drawn where some of it shows
            list.extend(triangles(frame.grid, |i| frame.layers[i] & 1 != 0));
            layers.below = every..list.len() as u32;
            list.extend(triangles(frame.grid, |i| frame.layers[i] & 2 != 0));
            layers.above = layers.below.end..list.len() as u32;
        }
        self.indices
            .write(&self.device, &self.queue, bytemuck::cast_slice(&list));
        let [before, after] = [&frame.before_warp, &frame.after_warp].map(|b| {
            b.vertices
                .iter()
                .map(Into::into)
                .collect::<Vec<GpuVertex>>()
        });
        let data = [
            bytemuck::cast_slice(&before),
            bytemuck::cast_slice(&mesh),
            bytemuck::cast_slice(&after),
        ];
        for (buffer, data) in self.vertices.iter_mut().zip(data) {
            buffer.write(&self.device, &self.queue, data);
        }
        layers
    }

    /// Draw the mesh once, or twice while one preset replaces another.
    ///
    /// One layer is enough unless at least one of the two presets has its own
    /// shader for the pass. Settings are already mixed. With two, the old preset
    /// is drawn first. Then the mask writes how far each pixel has changed over,
    /// from the map or else from the copy of the mesh, and the new preset is
    /// mixed in by that.
    fn draw_layers(&self, pass: &mut wgpu::RenderPass, layers: &Layers, stage: Stage) {
        pass.set_vertex_buffer(0, self.vertices[1].buffer.slice(..));
        pass.set_index_buffer(self.indices.buffer.slice(..), wgpu::IndexFormat::Uint32);
        let draw = |pass: &mut wgpu::RenderPass, own: Option<&custom::Pass>, layer: &Layer| {
            let (pipeline, group) = match own {
                Some(p) => (&p.pipelines[stage.pipeline], &p.groups[stage.reads]),
                None => stage.standard,
            };
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, group, &[]);
            pass.draw_indexed(layer.clone(), 0, 0..1);
        };
        let new = (stage.own)(&self.programs).as_ref();
        let old = self.old.as_ref().filter(|_| layers.blending);
        let old = old.map(|o| (stage.own)(o).as_ref());
        match old {
            Some(old) if old.is_some() || new.is_some() => {
                draw(pass, old, &layers.below);
                self.draw_mask(pass, stage.mask, &layers.above, layers.copy);
                draw(pass, new, &layers.above);
                // A shader may leave pixels out. Those still hold what the mask
                // wrote, and the picture must not stay partly clear there.
                if new.is_some() {
                    self.draw_mask(pass, stage.opaque, &layers.above, 0);
                }
            }
            _ => draw(pass, new, &layers.whole),
        }
    }

    /// Write how far the pixels of these triangles have changed over, or with
    /// another pipeline that they are opaque or lit. `copy` is the vertex at
    /// which the copy of the mesh to use starts.
    fn draw_mask(
        &self,
        pass: &mut wgpu::RenderPass,
        pipeline: &wgpu::RenderPipeline,
        layer: &Layer,
        copy: usize,
    ) {
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &self.order.group, &[]);
        pass.draw_indexed(layer.clone(), copy as i32, 0..1);
    }

    fn batch(&self, pass: &mut wgpu::RenderPass, batch: &Batch, vertices: &Growable) {
        pass.set_vertex_buffer(0, vertices.buffer.slice(..));
        for d in &batch.draws {
            let kind = match d.kind {
                Kind::Fill => 0,
                Kind::Textured => 1,
                Kind::Lines => 2,
                Kind::Smooth => 3,
            };
            pass.set_pipeline(&self.draw.by_kind[kind][d.additive as usize]);
            pass.draw(d.range.clone(), 0..1);
        }
    }
}

fn begin<'a>(
    enc: &'a mut wgpu::CommandEncoder,
    view: &wgpu::TextureView,
    load: wgpu::LoadOp<wgpu::Color>,
) -> wgpu::RenderPass<'a> {
    enc.begin_render_pass(&wgpu::RenderPassDescriptor {
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load,
                store: wgpu::StoreOp::Store,
            },
        })],
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::half;

    #[test]
    fn numbers_become_16_bit_floats() {
        for (v, want) in [
            (0.0, 0),
            (1.0, 0x3c00),
            (0.5, 0x3800),
            (0.75, 0x3a00),
            // the smallest normal number, one below it, and the smallest of all
            (2f32.powi(-14), 0x0400),
            (2f32.powi(-15), 0x0200),
            (2f32.powi(-24), 1),
            (2f32.powi(-26), 0),
            (-1.0, 0),
            (7.0, 0x3c00),
        ] {
            assert_eq!(half(v), want, "{v}");
        }
    }
}
