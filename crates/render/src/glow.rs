//! An optional last step that makes the brightest parts of the picture glow.
//! It never feeds back, so it cannot change how a preset develops.

use super::{begin, target, Builder, Picture, FEEDBACK};

/// How strongly bright parts glow.
const STRENGTH: f32 = 4.0;
/// How far above white highlights may go on HDR screens. They get up to twice
/// this, half for being cut off at white and half for glowing.
const HEADROOM: f32 = 0.4;
/// The widest level has about this many rows, so that light spreads equally far
/// at any resolution.
const LAST_ROWS: u32 = 3;

struct Level {
    view: Picture,
    /// For reading what is one step larger, then for reading this one.
    groups: [wgpu::BindGroup; 2],
}

pub(super) struct Glow {
    first: wgpu::RenderPipeline,
    down: wgpu::RenderPipeline,
    up: wgpu::RenderPipeline,
    show: wgpu::RenderPipeline,
    /// The layouts for one step, and for [`Glow::show`].
    layouts: [wgpu::BindGroupLayout; 2],
    sampler: wgpu::Sampler,
    params: wgpu::Buffer,
    pictures: Pictures,
}

/// The parts that depend on the size of the picture.
struct Pictures {
    scene: Picture,
    levels: Vec<Level>,
    /// For reading the scene and its glow.
    group: wgpu::BindGroup,
}

impl Glow {
    /// `hdr` says that `output` can show values above 1 as brighter than white.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        output: wgpu::TextureFormat,
        size: [u32; 2],
        hdr: bool,
    ) -> Self {
        let simple = super::simple_layout(device);
        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let extra = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("glow"),
            entries: &[
                texture(0),
                wgpu::BindGroupLayoutEntry {
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    ..texture(1)
                },
                wgpu::BindGroupLayoutEntry {
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    ..texture(2)
                },
                texture(3),
                texture(4),
            ],
        });
        let module = device.create_shader_module(wgpu::include_wgsl!("glow.wgsl"));
        let builder = |layout: &wgpu::BindGroupLayout| Builder {
            device,
            module: module.clone(),
            layout: device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: None,
                bind_group_layouts: &[Some(layout)],
                immediate_size: 0,
            }),
        };
        let list = wgpu::PrimitiveTopology::TriangleList;
        let step = builder(&simple);
        let pipeline = |fs, blend| step.build(("vs", fs), &[], list, FEEDBACK, blend);
        let (first, down) = (pipeline("first", None), pipeline("down", None));
        let up = pipeline("up", Some(super::blend(false)));
        let show = builder(&extra).build(("vs", "show"), &[], list, output, None);

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("glow"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let values = [STRENGTH, if hdr { HEADROOM } else { 0.0 }, 0.0, 0.0];
        queue.write_buffer(&params, 0, bytemuck::bytes_of(&values));

        let layouts = [simple, extra];
        Self {
            first,
            down,
            up,
            show,
            pictures: Pictures::new(device, &layouts, &sampler, &params, size),
            layouts,
            sampler,
            params,
        }
    }

    pub fn resize(&mut self, device: &wgpu::Device, size: [u32; 2]) {
        self.pictures = Pictures::new(device, &self.layouts, &self.sampler, &self.params, size);
    }

    /// Where the picture goes, in place of the output.
    pub fn scene(&self) -> &wgpu::TextureView {
        &self.pictures.scene
    }

    /// Draw the scene on `output`, with its glow.
    pub fn draw(&self, enc: &mut wgpu::CommandEncoder, output: &wgpu::TextureView) {
        let clear = wgpu::LoadOp::Clear(wgpu::Color::BLACK);
        let mut draw = |view, load, pipeline, group| {
            let mut pass = begin(enc, view, load);
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, group, &[]);
            pass.draw(0..3, 0..1);
        };
        for (i, level) in self.pictures.levels.iter().enumerate() {
            let pipeline = if i == 0 { &self.first } else { &self.down };
            draw(&level.view, clear, pipeline, &level.groups[0]);
        }
        for pair in self.pictures.levels.windows(2).rev() {
            let [to, from] = pair else { continue };
            draw(&to.view, wgpu::LoadOp::Load, &self.up, &from.groups[1]);
        }
        draw(output, clear, &self.show, &self.pictures.group);
    }
}

impl Pictures {
    fn new(
        device: &wgpu::Device,
        [simple, extra]: &[wgpu::BindGroupLayout; 2],
        sampler: &wgpu::Sampler,
        params: &wgpu::Buffer,
        mut size: [u32; 2],
    ) -> Self {
        let scene = target(device, "scene", size);
        let read =
            |view: &wgpu::TextureView| super::simple_group(device, simple, view, sampler, params);
        let mut levels: Vec<Level> = Vec::new();
        while levels.is_empty() || size[1] > LAST_ROWS * 3 / 2 {
            size = size.map(|s| s.div_ceil(2));
            let view = target(device, "glow", size);
            let larger = read(levels.last().map_or(&scene, |l| &l.view));
            let groups = [larger, read(&view)];
            levels.push(Level { view, groups });
        }
        let views = [&scene, &levels[0].view, &levels[levels.len() - 1].view];
        let [picture, spread, widest] = views.map(|v| wgpu::BindingResource::TextureView(v));
        let entry = |binding, resource| wgpu::BindGroupEntry { binding, resource };
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("glow"),
            layout: extra,
            entries: &[
                entry(0, picture),
                entry(1, wgpu::BindingResource::Sampler(sampler)),
                entry(2, params.as_entire_binding()),
                entry(3, spread),
                entry(4, widest),
            ],
        });
        Self {
            scene,
            levels,
            group,
        }
    }
}
