//! Browser bindings. Only built for wasm.
#![cfg(target_arch = "wasm32")]

use milkdroxide_core::audio::{test_signal, Analyser, WAVE_SAMPLES};
use milkdroxide_core::blend::Kind;
use milkdroxide_core::engine::{Engine, DEFAULT_GRID};
use milkdroxide_render::{Programs, Renderer, ENHANCED_DETAIL};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::{Arc, OnceLock};
use wasm_bindgen::prelude::*;
use web_sys::HtmlCanvasElement;

/// Extra detail is dropped for presets that run slower than this in frames per
/// second, for this many seconds.
const TOO_SLOW: (f64, f64) = (50.0, 2.0);

/// A preset whose shaders have finished compiling.
struct Ready {
    engine: Engine,
    programs: Programs,
    /// Seconds to spend changing over, or 0 to cut.
    blend: f64,
}

#[wasm_bindgen]
pub struct Player {
    surface: wgpu::Surface<'static>,
    config: wgpu::SurfaceConfiguration,
    /// The canvas format for ordinary colours.
    format: wgpu::TextureFormat,
    /// Whether the canvas can also show colours brighter than white.
    hdr: bool,
    renderer: Renderer,
    engine: Option<Engine>,
    /// The preset to switch to on the next frame.
    next: Rc<RefCell<Option<Ready>>>,
    /// Counts calls to `load`, so that a slow preset cannot replace a newer one.
    loads: Rc<Cell<u32>>,
    enhanced: bool,
    /// The pattern for every change of preset, if the page chose one.
    transition: Option<Kind>,
    /// Seconds for which the preset has been too slow.
    slow: f64,
    /// The page's limit in frames per second, or infinity.
    limit: f64,
    analyser: Analyser,
    fps: f64,
    clock: f64,
    /// Why the GPU stopped working, once it has.
    lost: Arc<OnceLock<String>>,
}

fn js_err(e: impl std::fmt::Display) -> JsError {
    JsError::new(&e.to_string())
}

#[wasm_bindgen]
impl Player {
    /// Set up WebGPU on a canvas. Nothing is drawn until a preset loads.
    pub async fn create(canvas: HtmlCanvasElement) -> Result<Player, JsError> {
        console_error_panic_hook::set_once();
        let (w, h) = (canvas.width().max(1), canvas.height().max(1));
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
        let surface = instance
            .create_surface(wgpu::SurfaceTarget::Canvas(canvas))
            .map_err(js_err)?;
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                compatible_surface: Some(&surface),
                ..Default::default()
            })
            .await
            .map_err(js_err)?;
        let (device, queue) = adapter
            .request_device(&Default::default())
            .await
            .map_err(js_err)?;
        let lost = Arc::new(OnceLock::new());
        let report = lost.clone();
        device.set_device_lost_callback(move |_, message| {
            let _ = report.set(message);
        });
        let mut config = surface
            .get_default_config(&adapter, w, h)
            .ok_or_else(|| JsError::new("this GPU cannot draw to the canvas"))?;
        config.format = config.format.remove_srgb_suffix();
        surface.configure(&device, &config);
        let hdr = surface
            .get_capabilities(&adapter)
            .color_spaces(wgpu::TextureFormat::Rgba16Float)
            .contains(wgpu::SurfaceColorSpaces::EXTENDED_SRGB);
        Ok(Player {
            renderer: Renderer::new(device, queue, config.format, w, h),
            format: config.format,
            hdr,
            engine: None,
            next: Default::default(),
            loads: Default::default(),
            enhanced: false,
            transition: None,
            slow: 0.0,
            limit: f64::INFINITY,
            analyser: Analyser::default(),
            fps: 60.0,
            clock: 0.0,
            lost,
            surface,
            config,
        })
    }

    /// Switch preset once its shaders are ready, over `blend` seconds. The
    /// current one plays on meanwhile.
    pub fn load(&mut self, preset: &str, seed: u32, blend: f64) {
        let [w, h] = self.renderer.size();
        let mut engine = Engine::new(preset, w, h, DEFAULT_GRID, seed as u64);
        let compiling = self.renderer.prepare(&engine.shaders);
        let (next, loads) = (self.next.clone(), self.loads.clone());
        let this = loads.get().wrapping_add(1);
        loads.set(this);
        wasm_bindgen_futures::spawn_local(async move {
            if let Err(e) = engine.compile_equations().await {
                let e = format!("The equations run slowly, because they did not compile: {e:?}");
                engine.warnings.push(e);
            }
            let (programs, warnings) = compiling.await;
            if loads.get() == this {
                engine.warnings.extend(warnings);
                next.replace(Some(Ready {
                    engine,
                    programs,
                    blend,
                }));
            }
        });
    }

    /// Say how many frames per second the page will draw at most.
    pub fn set_limit(&mut self, fps: f64) {
        self.limit = fps;
    }

    /// Choose between Enhanced mode and Classic, which matches MilkDrop.
    pub fn set_enhanced(&mut self, on: bool) {
        self.enhanced = on;
        if let Some(e) = &mut self.engine {
            e.set_enhanced(on);
        }
        self.restore_detail();
    }

    /// Change presets in the pattern with this name every time, such as
    /// "honeycomb". Any other name goes back to a random one each time. Classic
    /// mode only uses the patterns that MilkDrop has.
    pub fn set_transition(&mut self, name: &str) {
        self.transition = Kind::named(name);
    }

    /// Make bright parts of the picture glow, or stop. `hdr` says that the
    /// screen can show colours brighter than white.
    pub fn set_glow(&mut self, on: bool, hdr: bool) {
        use wgpu::SurfaceColorSpace::{Auto, ExtendedSrgb};
        let hdr = on && hdr && self.hdr;
        (self.config.format, self.config.color_space) = match hdr {
            true => (wgpu::TextureFormat::Rgba16Float, ExtendedSrgb),
            false => (self.format, Auto),
        };
        self.surface.configure(self.renderer.device(), &self.config);
        self.renderer
            .set_glow(on.then_some((self.config.format, hdr)));
    }

    fn restore_detail(&mut self) {
        self.slow = 0.0;
        let detail = if self.enhanced { ENHANCED_DETAIL } else { 1.0 };
        self.renderer.set_detail(detail);
    }

    /// Supply an image that presets can read by name, as RGBA bytes.
    pub fn set_image(&mut self, name: &str, w: u32, h: u32, rgba: &[u8]) -> Result<(), JsError> {
        self.renderer.set_image(name, [w, h], rgba).map_err(js_err)
    }

    /// The names of images that the current preset needs and does not have.
    pub fn missing_images(&self) -> Vec<String> {
        self.renderer.missing_images()
    }

    /// Parts of the current preset that could not be used.
    pub fn warnings(&self) -> Vec<String> {
        let mut all = self
            .engine
            .as_ref()
            .map_or(Vec::new(), |e| e.warnings.clone());
        let missing = self.renderer.missing_images();
        if !missing.is_empty() {
            all.push(format!(
                "This preset needs images. Drop them on the page: {}",
                missing.join(", ")
            ));
        }
        all
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        let max = self.renderer.device().limits().max_texture_dimension_2d;
        let (w, h) = (width.clamp(1, max), height.clamp(1, max));
        if (self.config.width, self.config.height) != (w, h) {
            (self.config.width, self.config.height) = (w, h);
            self.surface.configure(self.renderer.device(), &self.config);
            self.renderer.resize(w, h);
            if let Some(e) = &mut self.engine {
                e.resize(w, h);
            }
        }
    }

    /// Draw a frame. `left` and `right` hold the latest samples, newest last;
    /// if either is too short, a built-in test signal is used instead.
    /// Returns whether a new preset started on this frame.
    pub fn frame(&mut self, left: &[f32], right: &[f32], dt: f64) -> Result<bool, JsError> {
        if let Some(why) = self.lost.get() {
            return Err(JsError::new(&format!("the GPU stopped working ({why})")));
        }
        let ready = self.next.take();
        let started = ready.is_some();
        if let Some(Ready {
            mut engine,
            programs,
            blend,
        }) = ready
        {
            // the canvas may have changed size while the shaders compiled
            let [w, h] = self.renderer.size();
            engine.resize(w, h);
            engine.set_enhanced(self.enhanced);
            match self.engine.take() {
                Some(old) if blend > 0.0 => {
                    let classic = |k: &Kind| Kind::CLASSIC.contains(k);
                    match self.transition.filter(|k| self.enhanced || classic(k)) {
                        Some(kind) => engine.blend_with(old, blend, kind),
                        None => engine.blend_from(old, blend),
                    }
                    self.renderer.blend_programs(programs);
                }
                _ => self.renderer.set_programs(programs),
            }
            self.engine = Some(engine);
            self.restore_detail();
        }
        let Some(engine) = &mut self.engine else {
            return Ok(false);
        };
        let dt = dt.clamp(0.001, 0.1);
        self.fps = self.fps * 0.95 + 0.05 / dt;
        self.clock += dt;
        let (fps, seconds) = TOO_SLOW;
        // a limit that the user chose does not mean that the computer is slow
        let fps = fps.min(self.limit * 0.8);
        self.slow = if self.fps < fps { self.slow + dt } else { 0.0 };
        if self.slow > seconds {
            self.renderer.set_detail(1.0);
        }
        let wave = match (left.last_chunk(), right.last_chunk()) {
            (Some(l), Some(r)) => [*l, *r],
            _ => test_signal(self.clock),
        };
        const { assert!(WAVE_SAMPLES <= 1024) }; // the page captures 1024
        let sound = self.analyser.update(wave, self.fps);
        engine.advance(&sound, dt, self.fps);

        use wgpu::CurrentSurfaceTexture::*;
        let texture = match self.surface.get_current_texture() {
            Success(t) | Suboptimal(t) => t,
            Timeout | Occluded => return Ok(started),
            Outdated => {
                self.surface.configure(self.renderer.device(), &self.config);
                return Ok(started);
            }
            Lost | Validation => return Err(JsError::new("lost the canvas")),
        };
        let view = texture.texture.create_view(&Default::default());
        self.renderer.render(&engine.frame, &view);
        self.renderer.queue().present(texture);
        Ok(started)
    }
}
