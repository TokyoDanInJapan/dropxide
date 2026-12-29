//! Presets' own shaders, and the blurred pictures, noise and images they read.

use super::{begin, Picture, FEEDBACK};
use milkdroxide_core::constants::Blur;
use milkdroxide_core::engine::Shaders;
use milkdroxide_core::hlsl::{Shader, Texture, UNIFORMS};
use milkdroxide_core::noise;
use std::collections::BTreeMap;

const LEVELS: usize = 3;

/// Pipelines for one preset, from [`Renderer::prepare`](super::Renderer::prepare).
#[derive(Default)]
pub struct Programs {
    pub(super) warp: Option<Pass>,
    pub(super) composite: Option<Pass>,
    /// Whether extra detail would change the look, not just sharpen it.
    pub(super) fixed_detail: bool,
    /// What these shaders read. A preset that is being replaced needs its own.
    pub(super) uniforms: Option<wgpu::Buffer>,
}

pub(super) struct Pass {
    /// One for a warp shader. For a composite shader, one to draw on the output
    /// and one to draw on the glow's scene.
    pub pipelines: Vec<wgpu::RenderPipeline>,
    layout: wgpu::BindGroupLayout,
    textures: Vec<Texture>,
    /// Indexed by which feedback texture `sampler_main` reads.
    pub groups: Vec<wgpu::BindGroup>,
}

impl Programs {
    fn textures(&self) -> impl Iterator<Item = &Texture> {
        let passes = [&self.warp, &self.composite].into_iter().flatten();
        passes.flat_map(|p| &p.textures)
    }
}

/// Build a composite pass if there is an `output`, or else a warp pass. Errors in
/// the shader only show up later, in an error scope.
fn pass(device: &wgpu::Device, shader: &Shader, output: Option<wgpu::TextureFormat>) -> Pass {
    use wgpu::BindingType as B;
    let filtering = wgpu::SamplerBindingType::Filtering;
    let mut types = vec![
        B::Buffer {
            ty: wgpu::BufferBindingType::Uniform,
            has_dynamic_offset: false,
            min_binding_size: None,
        },
        B::Sampler(filtering),
        B::Sampler(filtering),
        B::Sampler(filtering),
        B::Sampler(filtering),
    ];
    types.extend(shader.textures.iter().map(|t| B::Texture {
        sample_type: wgpu::TextureSampleType::Float { filterable: true },
        view_dimension: if t.volume {
            wgpu::TextureViewDimension::D3
        } else {
            wgpu::TextureViewDimension::D2
        },
        multisampled: false,
    }));
    let entries: Vec<_> = types
        .into_iter()
        .zip(0..)
        .map(|(ty, binding)| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty,
            count: None,
        })
        .collect();
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: None,
        entries: &entries,
    });
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("preset"),
        source: wgpu::ShaderSource::Wgsl(shader.wgsl.as_str().into()),
    });
    let builder = super::Builder {
        device,
        module,
        layout: device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: None,
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        }),
    };
    let pipelines = match output {
        Some(output) => builder.composites("vs", "fs", output).into(),
        None => vec![builder.build(
            ("vs", "fs"),
            &[Some(super::mesh_layout())],
            wgpu::PrimitiveTopology::TriangleList,
            FEEDBACK,
            Some(super::layer_blend()),
        )],
    };
    Pass {
        pipelines,
        layout,
        textures: shader.textures.clone(),
        groups: Vec::new(),
    }
}

/// Build a preset's pipelines. The warnings name shaders the GPU refused.
pub(super) async fn prepare(
    device: wgpu::Device,
    output: wgpu::TextureFormat,
    shaders: Shaders,
) -> (Programs, Vec<String>) {
    // start both before waiting, so that they can compile at the same time
    let build = |shader: &Option<Shader>, output| {
        shader.as_ref().map(|s| {
            // the second is for shaders that only the graphics driver refuses
            let invalid = device.push_error_scope(wgpu::ErrorFilter::Validation);
            let refused = device.push_error_scope(wgpu::ErrorFilter::Internal);
            let pass = pass(&device, s, output);
            (pass, [refused, invalid].map(|scope| scope.pop()))
        })
    };
    let warp = build(&shaders.warp, None);
    let composite = build(&shaders.composite, Some(output));
    let mut warnings = Vec::new();
    let mut settle = async |name: &str, built: Option<(Pass, _)>| {
        let (pass, [refused, invalid]) = built?;
        let error: Option<wgpu::Error> = refused.await;
        match error.or(invalid.await) {
            None => Some(pass),
            Some(e) => {
                warnings.push(format!("{name} shader: {e}"));
                None
            }
        }
    };
    let warp = settle("warp", warp).await;
    let composite = settle("composite", composite).await;
    let uniforms = (warp.is_some() || composite.is_some()).then(|| {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("preset constants"),
            size: UNIFORMS as u64 * 4,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    });
    let programs = Programs {
        fixed_detail: warp.is_some() && shaders.warp.is_some_and(|s| s.compares_pixels),
        warp,
        composite,
        uniforms,
    };
    (programs, warnings)
}

struct BlurPass {
    view: Picture,
    params: wgpu::Buffer,
    /// How wide the source counts as.
    width: f32,
    /// One for each feedback texture if this reads the picture, or just one.
    groups: Vec<wgpu::BindGroup>,
}

/// Everything preset shaders read, apart from the feedback textures.
pub(super) struct Resources {
    samplers: [wgpu::Sampler; 4],
    /// Noise and images, by lower-case name.
    textures: BTreeMap<String, Picture>,
    images: Vec<String>,
    black: Picture,
    blur_pipelines: [wgpu::RenderPipeline; 2],
    blur_layout: wgpu::BindGroupLayout,
    blurs: Vec<BlurPass>,
}

fn upload(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    [w, h, d]: [u32; 3],
    volume: bool,
    rgba: &[u8],
) -> Picture {
    let levels = if volume { 1 } else { w.max(h).ilog2() + 1 };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: d,
        },
        mip_level_count: levels,
        sample_count: 1,
        dimension: if volume {
            wgpu::TextureDimension::D3
        } else {
            wgpu::TextureDimension::D2
        },
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let (mut w, mut h, mut data) = (w, h, rgba.to_vec());
    for level in 0..levels {
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                mip_level: level,
                ..texture.as_image_copy()
            },
            &data,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(w * 4),
                rows_per_image: Some(h),
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: d,
            },
        );
        // halve it for the next level
        let (w2, h2) = ((w / 2).max(1), (h / 2).max(1));
        if level + 1 < levels {
            let at = |x: u32, y: u32, c: u32| {
                data[((y.min(h - 1) * w + x.min(w - 1)) * 4 + c) as usize] as u32
            };
            data = (0..w2 * h2 * 4)
                .map(|i| {
                    let (x, y, c) = (i / 4 % w2 * 2, i / 4 / w2 * 2, i % 4);
                    let sum = at(x, y, c) + at(x + 1, y, c) + at(x, y + 1, c) + at(x + 1, y + 1, c);
                    ((sum + 2) / 4) as u8
                })
                .collect();
        }
        (w, h) = (w2, h2);
    }
    Picture(texture.create_view(&Default::default()))
}

impl Resources {
    pub fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        use wgpu::{AddressMode::*, FilterMode::*};
        let sampler = |(filter, mode): (wgpu::FilterMode, wgpu::AddressMode)| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                address_mode_u: mode,
                address_mode_v: mode,
                address_mode_w: mode,
                mag_filter: filter,
                min_filter: filter,
                mipmap_filter: match filter {
                    Linear => wgpu::MipmapFilterMode::Linear,
                    Nearest => wgpu::MipmapFilterMode::Nearest,
                },
                ..Default::default()
            })
        };
        let blur_layout = super::simple_layout(device);
        let builder = super::Builder {
            device,
            module: device.create_shader_module(wgpu::include_wgsl!("blur.wgsl")),
            layout: device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: None,
                bind_group_layouts: &[Some(&blur_layout)],
                immediate_size: 0,
            }),
        };
        let list = wgpu::PrimitiveTopology::TriangleList;
        let textures = noise::textures().into_iter().map(|n| {
            let depth = if n.volume { n.size } else { 1 };
            let view = upload(device, queue, [n.size, n.size, depth], n.volume, &n.rgba);
            (n.name.to_owned(), view)
        });
        Self {
            // in the order the compiled shaders bind them
            samplers: [
                (Linear, Repeat),
                (Linear, ClampToEdge),
                (Nearest, Repeat),
                (Nearest, ClampToEdge),
            ]
            .map(sampler),
            textures: textures.collect(),
            images: Vec::new(),
            black: upload(device, queue, [1, 1, 1], false, &[0, 0, 0, 255]),
            blur_pipelines: ["across", "down"]
                .map(|fs| builder.build(("vs", fs), &[], list, FEEDBACK, None)),
            blur_layout,
            blurs: Vec::new(),
        }
    }

    /// Make the blurred pictures' textures for a new screen size. The feedback
    /// textures `main` may be larger. Returns the pictures these replace.
    pub fn resize(
        &mut self,
        device: &wgpu::Device,
        [w, h]: [u32; 2],
        main: &[Picture; 2],
    ) -> Vec<Picture> {
        let (mut w, mut h) = (w, h);
        let old = std::mem::take(&mut self.blurs);
        let mut width = w as f32;
        for i in 0..LEVELS * 2 {
            if i % 2 == 0 || i < 2 {
                (w, h) = ((w / 2).max(16), (h / 2).max(16));
            }
            let size = [(w + 3) / 16 * 16, h.div_ceil(4) * 4];
            let view = super::target(device, "blur", size);
            let params = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("blur"),
                size: 16,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let sources = match self.blurs.last() {
                Some(b) => std::slice::from_ref(&b.view),
                None => main,
            };
            let clamp = &self.samplers[1];
            let groups = sources
                .iter()
                .map(|s| super::simple_group(device, &self.blur_layout, s, clamp, &params))
                .collect();
            self.blurs.push(BlurPass {
                view,
                params,
                width,
                groups,
            });
            width = size[0] as f32;
        }
        old.into_iter().map(|b| b.view).collect()
    }

    /// The blurred pictures, and the halfway stage of each.
    pub fn blurred(&self) -> impl Iterator<Item = &wgpu::TextureView> {
        self.blurs.iter().map(|b| &*b.view)
    }

    pub fn set_image(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        name: &str,
        size: [u32; 2],
        rgba: &[u8],
    ) -> Result<(), String> {
        let max = device.limits().max_texture_dimension_2d;
        let [w, h] = size;
        if w == 0 || h == 0 || w > max || h > max {
            return Err(format!("images must be from 1 to {max} pixels each way"));
        }
        if rgba.len() as u64 != w as u64 * h as u64 * 4 {
            return Err("the image data is the wrong length".into());
        }
        let name = name.to_ascii_lowercase();
        if self.textures.contains_key(&name) && !self.images.contains(&name) {
            return Err(format!("{name} is the name of a built-in texture"));
        }
        let view = upload(device, queue, [w, h, 1], false, rgba);
        if self.textures.insert(name.clone(), view).is_none() {
            self.images.push(name);
            self.images.sort();
        }
        Ok(())
    }

    /// The image a name stands for. `rand00` means any image, and
    /// `rand00_leaf` any whose name starts with "leaf".
    fn image<'a>(&'a self, name: &'a str) -> Option<&'a str> {
        if self.textures.contains_key(name) {
            return Some(name);
        }
        let rest = name.strip_prefix("rand")?;
        let slot: usize = rest.get(..2)?.parse().ok()?;
        let prefix = match rest.get(2..)? {
            "" => "",
            p => p.strip_prefix('_')?,
        };
        let fits: Vec<_> = self
            .images
            .iter()
            .filter(|i| i.starts_with(prefix))
            .collect();
        fits.get(slot % fits.len().max(1)).map(|i| i.as_str())
    }

    /// Images that a preset needs and nobody has supplied.
    pub fn missing(&self, programs: &Programs) -> Vec<String> {
        let mut names: Vec<_> = programs
            .textures()
            .filter(|t| t.name != "main" && t.blur_level() == 0 && self.image(&t.name).is_none())
            .map(|t| t.name.clone())
            .collect();
        names.sort();
        names.dedup();
        names
    }

    pub fn bind(&self, device: &wgpu::Device, programs: &mut Programs, main: &[Picture; 2]) {
        let Some(uniforms) = &programs.uniforms else {
            return;
        };
        for pass in [&mut programs.warp, &mut programs.composite]
            .into_iter()
            .flatten()
        {
            let groups = main.iter().map(|main| {
                let mut resources = vec![uniforms.as_entire_binding()];
                resources.extend(self.samplers.iter().map(wgpu::BindingResource::Sampler));
                resources.extend(pass.textures.iter().map(|t| {
                    wgpu::BindingResource::TextureView(match t.blur_level() {
                        _ if t.name == "main" => main,
                        0 => match self.image(&t.name) {
                            Some(name) => &self.textures[name],
                            None => &self.black,
                        },
                        level => &self.blurs[level * 2 - 1].view,
                    })
                }));
                let entries: Vec<_> = resources
                    .into_iter()
                    .zip(0..)
                    .map(|(resource, binding)| wgpu::BindGroupEntry { binding, resource })
                    .collect();
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: None,
                    layout: &pass.layout,
                    entries: &entries,
                })
            });
            pass.groups = groups.collect();
        }
    }

    pub fn write(&self, queue: &wgpu::Queue, blur: &Blur) {
        for (i, pass) in self.blurs.iter().enumerate() {
            let [scale, bias] = blur.pack(i / 2);
            // darken only once, or the later levels get wide black edges
            let edge = if i == 1 { blur.edge_darken } else { 0.0 };
            queue.write_buffer(
                &pass.params,
                0,
                bytemuck::bytes_of(&[scale, bias, edge, pass.width]),
            );
        }
    }

    /// Blur feedback texture `main`, as far as the presets need.
    pub fn blur(&self, enc: &mut wgpu::CommandEncoder, programs: &[&Programs], main: usize) {
        let level = programs
            .iter()
            .flat_map(|p| p.textures())
            .map(Texture::blur_level)
            .max()
            .unwrap_or(0);
        for (i, b) in self.blurs[..level * 2].iter().enumerate() {
            let mut pass = begin(enc, &b.view, wgpu::LoadOp::Clear(wgpu::Color::BLACK));
            pass.set_pipeline(&self.blur_pipelines[i % 2]);
            pass.set_bind_group(0, &b.groups[main % b.groups.len()], &[]);
            pass.draw(0..3, 0..1);
        }
    }
}
