//! Renders presets off screen, for tests and the `snapshot` example.

use milkdroxide_core::audio::{test_signal, Analyser, WAVE_SAMPLES};
use milkdroxide_core::blend::Kind;
use milkdroxide_core::engine::{Engine, DEFAULT_GRID};
use milkdroxide_render::Renderer;

pub const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
pub const FPS: f64 = 60.0;

pub fn gpu() -> (wgpu::Device, wgpu::Queue) {
    pollster::block_on(async {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let adapter = instance
            .request_adapter(&Default::default())
            .await
            .expect("a GPU adapter");
        adapter
            .request_device(&Default::default())
            .await
            .expect("a GPU device")
    })
}

pub struct Offscreen {
    pub engine: Engine,
    pub renderer: Renderer,
    /// What [`Offscreen::run`] draws on. Only [`FORMAT`] works without glow.
    pub format: wgpu::TextureFormat,
    analyser: Analyser,
    time: f64,
    silent: bool,
    /// How many times faster than usual the test sound plays.
    pub tempo: f64,
}

impl Offscreen {
    pub fn new(
        (device, queue): (wgpu::Device, wgpu::Queue),
        preset: &str,
        [w, h]: [u32; 2],
        silent: bool,
    ) -> Self {
        let mut engine = Engine::new(preset, w, h, DEFAULT_GRID, 1);
        let mut renderer = Renderer::new(device, queue, FORMAT, w, h);
        let (programs, warnings) = pollster::block_on(renderer.prepare(&engine.shaders));
        renderer.set_programs(programs);
        engine.warnings.extend(warnings);
        Self {
            engine,
            renderer,
            format: FORMAT,
            analyser: Analyser::default(),
            time: 0.0,
            silent,
            tempo: 1.0,
        }
    }

    /// Change to another preset over `seconds`.
    #[allow(dead_code)] // not every user of this module changes preset
    pub fn blend(&mut self, preset: &str, seconds: f64) {
        self.blend_as(preset, seconds, None);
    }

    /// The same, in a pattern of the caller's choice.
    #[allow(dead_code)]
    pub fn blend_as(&mut self, preset: &str, seconds: f64, kind: Option<Kind>) {
        let [w, h] = self.renderer.size();
        let mut engine = Engine::new(preset, w, h, DEFAULT_GRID, 1);
        engine.set_enhanced(self.engine.enhanced());
        let (programs, warnings) = pollster::block_on(self.renderer.prepare(&engine.shaders));
        engine.warnings.extend(warnings);
        std::mem::swap(&mut self.engine, &mut engine);
        match kind {
            Some(kind) => self.engine.blend_with(engine, seconds, kind),
            None => self.engine.blend_from(engine, seconds),
        }
        self.renderer.blend_programs(programs);
    }

    /// Render `n` frames and return the last one as tightly packed RGBA,
    /// in the format [`Offscreen::format`].
    pub fn run(&mut self, n: usize) -> Vec<u8> {
        let [w, h] = self.renderer.size();
        let device = self.renderer.device().clone();
        let size = wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        };
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: None,
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: self.format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let view = target.create_view(&Default::default());
        for _ in 0..n {
            self.time += 1.0 / FPS;
            let wave = if self.silent {
                [[0.0; WAVE_SAMPLES]; 2]
            } else {
                // a faster beat is the same sound with less time between the beats
                test_signal(self.time * self.tempo)
            };
            let sound = self.analyser.update(wave, FPS);
            self.engine.advance(&sound, 1.0 / FPS, FPS);
            self.renderer.render(&self.engine.frame, &view);
        }

        let pixel = self.format.block_copy_size(None).expect("a colour format");
        let row = (w * pixel).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: (row * h) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = device.create_command_encoder(&Default::default());
        enc.copy_texture_to_buffer(
            target.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: None,
                },
            },
            size,
        );
        self.renderer.queue().submit([enc.finish()]);
        buffer.map_async(wgpu::MapMode::Read, .., |r| r.expect("readable buffer"));
        device
            .poll(wgpu::PollType::wait_indefinitely())
            .expect("the GPU to finish");
        let data = buffer.get_mapped_range(..).expect("mapped buffer");
        data.chunks(row as usize)
            .flat_map(|r| r[..(w * pixel) as usize].to_vec())
            .collect()
    }
}
