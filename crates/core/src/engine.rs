//! Runs a preset: feeds its equations each frame and collects what to draw.

use crate::audio::Sound;
use crate::blend::{Builder, Kind, Mask};
use crate::constants::{Blur, Inputs, Random};
use crate::eel::{Context, Globals, Program};
use crate::geometry::{
    custom_wave, custom_wave_values, Aspect, Batch, MeshVertex, Motion, MotionVectors, Point,
    Shape, WarpField, Waveform, NUM_WAVE,
};
use crate::hlsl::{self, Shader, Stage, UNIFORMS};
use crate::milk::{self, PARAMS, SHAPE_PARAMS};

/// Warp mesh cells, MilkDrop's default.
pub const DEFAULT_GRID: [usize; 2] = [48, 36];
/// How many times finer Enhanced mode makes the warp mesh, each way. It fills the
/// gaps with curves. Running the equations there would be slow, and some presets
/// carry values from one vertex to the next.
const FINER: usize = 3;

/// Values the host supplies to every block of equations, in [`Host`] order.
const INPUTS: [&str; 16] = [
    "time", "frame", "fps", "progress", "meshx", "meshy", "pixelsx", "pixelsy", "aspectx",
    "aspecty", "bass", "mid", "treb", "bass_att", "mid_att", "treb_att",
];
type Host = [f64; INPUTS.len()];

/// What the other equations of a preset need from its per-frame ones, and how
/// to draw its shapes and waves.
struct Turn {
    host: Host,
    q: [f64; 32],
    /// The scale of its waves.
    scale: f64,
    /// Fades the shapes and waves of a preset that is coming or going.
    alpha: f64,
}

/// Declare a struct of variable slots, one field per variable name.
macro_rules! slots {
    ($name:ident { $($var:ident)* }) => {
        struct $name { $($var: usize),* }
        impl $name {
            fn new(c: &mut Context) -> Self {
                Self { $($var: c.slot(stringify!($var))),* }
            }
        }
    };
}

slots!(FrameVars {
    decay gamma echo_zoom echo_alpha echo_orient wrap darken_center brighten darken solarize
    invert fshader warp_anim_speed warp_scale
    wave_mode wave_a wave_mystery wave_x wave_y wave_r wave_g wave_b wave_scale wave_smoothing
    wave_mod_alpha_by_volume wave_mod_alpha_start wave_mod_alpha_end wave_brighten
    wave_additive wave_usedots wave_thick
    ob_size ob_r ob_g ob_b ob_a ib_size ib_r ib_g ib_b ib_a
    mv_x mv_y mv_dx mv_dy mv_l mv_r mv_g mv_b mv_a
    blur1_min blur2_min blur3_min blur1_max blur2_max blur3_max blur1_edge_darken
});
slots!(VertexVars { x y rad ang });
slots!(PointVars { sample value1 value2 x y r g b a });
slots!(ShapeVars {
    x y rad ang tex_ang tex_zoom r g b a r2 g2 b2 a2 border_r border_g border_b border_a
    sides additive textured thick instance instances
});

const MOTION: [&str; 10] = [
    "zoom", "zoomexp", "rot", "warp", "cx", "cy", "dx", "dy", "sx", "sy",
];

fn motion(c: &Context, s: &[usize; 10]) -> Motion {
    let [zoom, zoomexp, rot, warp, cx, cy, dx, dy, sx, sy] = s.map(|i| c.vars[i]);
    Motion {
        zoom,
        zoomexp,
        rot,
        warp,
        cx,
        cy,
        dx,
        dy,
        sx,
        sy,
    }
}

/// Slots of the variables every context shares with the host and each other.
struct Shared {
    inputs: [usize; INPUTS.len()],
    q: [usize; 32],
    t: [usize; 8],
}

impl Shared {
    fn new(c: &mut Context) -> Self {
        Self {
            inputs: c.slots(INPUTS),
            q: std::array::from_fn(|i| c.slot(&format!("q{}", i + 1))),
            t: std::array::from_fn(|i| c.slot(&format!("t{}", i + 1))),
        }
    }
}

fn load<const N: usize>(c: &mut Context, slots: &[usize; N], values: &[f64; N]) {
    for (s, v) in slots.iter().zip(values) {
        c.vars[*s] = *v;
    }
}
fn save<const N: usize>(c: &Context, slots: &[usize; N]) -> [f64; N] {
    slots.map(|s| c.vars[s])
}

struct Wave {
    spec: milk::Wave,
    ctx: Context,
    shared: Shared,
    per_frame: Option<Program>,
    frame_vars: [usize; 5],
    point_ctx: Context,
    point_shared: Shared,
    per_point: Option<Program>,
    point_vars: PointVars,
    init: Option<Program>,
    t: [f64; 8],
}

struct ShapeCode {
    spec: milk::Shape,
    ctx: Context,
    shared: Shared,
    init: Option<Program>,
    per_frame: Option<Program>,
    params: [usize; SHAPE_PARAMS.len()],
    vars: ShapeVars,
    t: [f64; 8],
}

impl FrameVars {
    /// Settings that change gradually from one preset to the next. Motion is
    /// not here, because the mesh changes over instead.
    #[rustfmt::skip]
    fn gradual(&self) -> [usize; 42] {
        [
            self.decay, self.gamma, self.echo_zoom, self.echo_alpha, self.fshader,
            self.wave_a, self.wave_mystery, self.wave_x, self.wave_y,
            self.wave_r, self.wave_g, self.wave_b, self.wave_scale, self.wave_smoothing,
            self.wave_mod_alpha_start, self.wave_mod_alpha_end,
            self.ob_size, self.ob_r, self.ob_g, self.ob_b, self.ob_a,
            self.ib_size, self.ib_r, self.ib_g, self.ib_b, self.ib_a,
            self.mv_x, self.mv_y, self.mv_dx, self.mv_dy, self.mv_l,
            self.mv_r, self.mv_g, self.mv_b, self.mv_a,
            self.blur1_min, self.blur2_min, self.blur3_min,
            self.blur1_max, self.blur2_max, self.blur3_max, self.blur1_edge_darken,
        ]
    }

    /// Settings that change at once, part way through.
    #[rustfmt::skip]
    fn sudden(&self) -> [usize; 11] {
        [
            self.echo_orient, self.wave_usedots, self.wave_thick, self.wave_additive,
            self.wave_brighten, self.darken_center, self.wrap,
            self.invert, self.brighten, self.darken, self.solarize,
        ]
    }
}

/// A change from another preset, which goes on running until it is over.
struct Transition {
    old: Engine,
    elapsed: f64,
    duration: f64,
    /// The pattern, which may take a few frames to make. The change waits for
    /// it, showing the old preset alone.
    pattern: Builder,
    /// The usual time between frames in seconds, or 0 before the first. Uneven
    /// frames would otherwise make the pattern stir the picture in jerks.
    interval: f64,
}

impl Transition {
    /// Move on by `dt` seconds, once the pattern is ready.
    fn advance(&mut self, sound: &Sound, dt: f64) {
        if let Some(pattern) = self.pattern.work() {
            self.elapsed += dt * pattern.pace(sound.now[0]);
            let first = self.interval == 0.0;
            self.interval += (dt - self.interval) * if first { 1.0 } else { 0.05 };
        }
    }

    /// How far it has gone, from 0 to 1.
    fn progress(&self) -> f64 {
        self.elapsed / self.duration
    }
}

/// MilkDrop's `CosineInterp`.
fn ease(t: f64) -> f64 {
    0.5 - 0.5 * (t * std::f64::consts::PI).cos()
}

/// How to show the finished picture.
#[derive(Clone, Copy, Debug, Default)]
pub struct Composite {
    pub gamma: f32,
    pub echo_zoom: f32,
    pub echo_alpha: f32,
    /// Bit 0 mirrors the echo horizontally, bit 1 vertically.
    pub echo_orient: u32,
    pub brighten: bool,
    pub darken: bool,
    pub solarize: bool,
    pub invert: bool,
    /// Tint of the bottom-left, bottom-right, top-left and top-right corners.
    pub corners: [[f32; 3]; 4],
}

/// Everything a renderer needs for one frame.
#[derive(Default)]
pub struct Frame {
    /// The warp mesh, `(grid[0] + 1) * (grid[1] + 1)` vertices.
    pub mesh: Vec<MeshVertex>,
    pub grid: [usize; 2],
    pub decay: f32,
    /// Whether the warp wraps round at the screen edge instead of clamping.
    pub wrap: bool,
    /// Drawn on the previous frame, before it is warped.
    pub before_warp: Batch,
    /// Drawn on top of the warped picture.
    pub after_warp: Batch,
    pub composite: Composite,
    /// What the preset's own shaders read. Empty if it has none.
    pub uniforms: Option<Box<[f32; UNIFORMS]>>,
    pub blur: Blur,
    /// While one preset replaces another, how far each mesh vertex has changed
    /// over, from 0 to 1. Otherwise empty.
    pub mix: Vec<f32>,
    /// Meanwhile, which presets show in each cell of the mesh: 1 for the old
    /// one, 2 for the new one, 3 for both.
    pub layers: Vec<u8>,
    /// Meanwhile, how to mix the presets pixel by pixel. Without this, the
    /// pattern is no finer than [`Frame::mix`].
    pub mask: Option<Mask>,
    /// [`Frame::uniforms`] of the preset being replaced.
    pub old_uniforms: Option<Box<[f32; UNIFORMS]>>,
}

/// A preset's own shaders. Without one, the renderer uses the standard look.
#[derive(Clone, Debug, Default)]
pub struct Shaders {
    pub warp: Option<Shader>,
    pub composite: Option<Shader>,
}

/// A loaded preset and its running state.
pub struct Engine {
    globals: Globals,
    ctx: Context,
    shared: Shared,
    vars: FrameVars,
    motion: [usize; 10],
    baseline: ([usize; PARAMS.len()], [f64; PARAMS.len()]),
    per_frame: Option<Program>,
    q_init: [f64; 32],
    pixel_ctx: Context,
    pixel_shared: Shared,
    pixel_vars: VertexVars,
    pixel_motion: [usize; 10],
    per_pixel: Option<Program>,
    waves: Vec<Wave>,
    shapes: Vec<ShapeCode>,
    hue: [f64; 3],
    time: f64,
    frame_no: u64,
    size: [f64; 2],
    random: Random,
    transition: Option<Box<Transition>>,
    /// The pattern in which this preset took over, so that the next differs.
    arrived_by: Option<Kind>,
    pub shaders: Shaders,
    /// Problems found while loading. The preset still runs without the parts
    /// they name.
    pub warnings: Vec<String>,
    enhanced: bool,
    /// The warp mesh that presets are told about. Enhanced mode's is finer.
    grid: [usize; 2],
    pub frame: Frame,
}

/// Fill in where the vertices between every [`FINER`]th one sample. They are
/// `stride` apart in `mesh`, with `gaps` gaps between the known ones.
fn fill_gaps(mesh: &mut [MeshVertex], stride: usize, gaps: usize) {
    for c in 2..4 {
        let known = |mesh: &[MeshVertex], i: usize| mesh[i * FINER * stride][c];
        // carry on in a straight line past both ends
        let mut from = known(mesh, 0);
        let mut before = from - (known(mesh, 1) - from);
        for i in 0..gaps {
            let to = known(mesh, i + 1);
            let after = match i + 2 {
                n if n <= gaps => known(mesh, n),
                _ => to + (to - from),
            };
            for part in 1..FINER {
                let t = part as f32 / FINER as f32;
                mesh[(i * FINER + part) * stride][c] = curve([before, from, to, after], t);
            }
            (before, from) = (from, to);
        }
    }
}

/// A Catmull-Rom curve from `b` to `c`, or a straight line beside sudden jumps,
/// where the curve would overshoot.
fn curve([a, b, c, d]: [f32; 4], t: f32) -> f32 {
    let (near, this, far) = ((b - a).abs(), (c - b).abs(), (d - c).abs());
    if this > 4.0 * near.min(far) + 1e-3 || near.max(far) > 4.0 * this + 1e-3 {
        return b + (c - b) * t;
    }
    let cubic = 3.0 * (b - c) + d - a;
    b + 0.5 * t * (c - a + t * (2.0 * a - 5.0 * b + 4.0 * c - d + t * cubic))
}

/// How fast each channel of the corner colours changes.
const TINT_SPEEDS: [f64; 3] = [0.0143, 0.0107, 0.0129];

struct Compiler(Vec<String>);

impl Compiler {
    fn compile(&mut self, c: &mut Context, code: &str, what: &str) -> Option<Program> {
        if code.trim().is_empty() {
            return None;
        }
        let (program, error) = c.compile_what_works(code);
        self.0.extend(error.map(|e| format!("{what}: {e}")));
        program
    }
}

impl Engine {
    /// Load preset text for a `width` × `height` picture. The same `seed`
    /// always gives the same random numbers.
    pub fn new(text: &str, width: u32, height: u32, grid: [usize; 2], seed: u64) -> Self {
        let p = milk::parse(text);
        let mut cc = Compiler(Vec::new());
        let mut shader = |name, stage, code: &str| {
            if code.is_empty() {
                return None;
            }
            hlsl::compile(stage, code)
                .map_err(|e| cc.0.push(format!("{name} shader: {e}")))
                .ok()
        };
        let shaders = Shaders {
            warp: shader("warp", Stage::Warp, &p.warp_shader),
            composite: shader("composite", Stage::Composite, &p.comp_shader),
        };

        let mut ctx = Context::default();
        let init = cc.compile(&mut ctx, &p.init, "per_frame_init");
        let per_frame = cc.compile(&mut ctx, &p.per_frame, "per_frame");
        let mut pixel_ctx = Context::default();
        let per_pixel = cc.compile(&mut pixel_ctx, &p.per_pixel, "per_pixel");
        let grid = grid.map(|g| g.max(1));

        let waves = p.waves.into_iter().map(|spec| {
            let i = spec.index;
            let (mut ctx, mut point_ctx) = (Context::default(), Context::default());
            Wave {
                init: cc.compile(&mut ctx, &spec.init, &format!("wave {i} init")),
                per_frame: cc.compile(&mut ctx, &spec.per_frame, &format!("wave {i} per_frame")),
                per_point: cc.compile(
                    &mut point_ctx,
                    &spec.per_point,
                    &format!("wave {i} per_point"),
                ),
                shared: Shared::new(&mut ctx),
                frame_vars: ctx.slots(["r", "g", "b", "a", "samples"]),
                point_shared: Shared::new(&mut point_ctx),
                point_vars: PointVars::new(&mut point_ctx),
                t: [0.0; 8],
                spec,
                ctx,
                point_ctx,
            }
        });
        let waves = waves.collect();
        let shapes = p.shapes.into_iter().map(|spec| {
            let i = spec.index;
            let mut ctx = Context::default();
            ShapeCode {
                init: cc.compile(&mut ctx, &spec.init, &format!("shape {i} init")),
                per_frame: cc.compile(&mut ctx, &spec.per_frame, &format!("shape {i} per_frame")),
                shared: Shared::new(&mut ctx),
                params: ctx.slots(SHAPE_PARAMS.map(|p| p.0)),
                vars: ShapeVars::new(&mut ctx),
                t: [0.0; 8],
                spec,
                ctx,
            }
        });
        let shapes = shapes.collect();

        let mut globals = Globals::new(seed);
        let hue = [64_841.0, 53_751.0, 42_661.0].map(|m| (globals.random() * m).floor() * 0.01);
        let random = Random::new(&mut globals);
        let mut e = Self {
            hue,
            random,
            transition: None,
            arrived_by: None,
            shaders,
            globals,
            shared: Shared::new(&mut ctx),
            vars: FrameVars::new(&mut ctx),
            motion: ctx.slots(MOTION),
            baseline: (ctx.slots(PARAMS.map(|p| p.1)), p.params),
            per_frame,
            q_init: [0.0; 32],
            pixel_shared: Shared::new(&mut pixel_ctx),
            pixel_vars: VertexVars::new(&mut pixel_ctx),
            pixel_motion: pixel_ctx.slots(MOTION),
            per_pixel,
            ctx,
            pixel_ctx,
            waves,
            shapes,
            time: 0.0,
            frame_no: 0,
            size: [width.max(1) as f64, height.max(1) as f64],
            warnings: cc.0,
            enhanced: false,
            grid,
            frame: Frame {
                grid,
                ..Default::default()
            },
        };
        e.reset_mesh();
        e.run_init(init);
        e
    }

    /// Compile the equations to WebAssembly, which gives the same results
    /// sooner. If this fails, the preset still works.
    #[cfg(target_arch = "wasm32")]
    pub async fn compile_equations(&mut self) -> Result<(), wasm_bindgen::JsValue> {
        let mut all: Vec<_> = self.per_frame.iter_mut().collect();
        all.extend(&mut self.per_pixel);
        for w in &mut self.waves {
            all.extend(&mut w.per_frame);
            all.extend(&mut w.per_point);
        }
        all.extend(self.shapes.iter_mut().flat_map(|s| &mut s.per_frame));
        crate::eel::machine::compile(all).await
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        self.size = [width.max(1) as f64, height.max(1) as f64];
        if let Some(t) = &mut self.transition {
            t.old.resize(width, height);
        }
    }

    /// Choose between improving on MilkDrop's drawing and matching it. Call this
    /// before [`Engine::blend_from`]: both presets must use the same mode.
    pub fn set_enhanced(&mut self, on: bool) {
        if self.enhanced == on {
            return;
        }
        self.enhanced = on;
        // its pattern no longer fits the mesh
        self.transition = None;
        self.end_blend();
        self.frame.grid = self.grid.map(|g| if on { g * FINER } else { g });
        self.reset_mesh();
    }

    /// Whether [`Engine::set_enhanced`] turned Enhanced mode on.
    pub fn enhanced(&self) -> bool {
        self.enhanced
    }

    /// Whether to draw smooth lines.
    fn smooth(&self) -> bool {
        let shaders = [Some(self), self.transition.as_ref().map(|t| &t.old)];
        let mut warps = shaders.into_iter().flatten().flat_map(|e| &e.shaders.warp);
        self.enhanced && !warps.any(|w| w.rounds_colours)
    }

    fn end_blend(&mut self) {
        self.frame.mix.clear();
        self.frame.layers.clear();
        self.frame.mask = None;
    }

    /// Take over from `old` gradually, in a random pattern across the screen.
    /// The renderer needs [`Frame::mix`] and both presets' shaders to show it.
    /// If `old` was itself still taking over from another preset, that one goes
    /// at once.
    pub fn blend_from(&mut self, old: Engine, seconds: f64) {
        self.blend(old, seconds, None);
    }

    /// The same, in a pattern of the caller's choice. Classic mode only uses
    /// MilkDrop's own, so there any other choice gives a random one.
    pub fn blend_with(&mut self, old: Engine, seconds: f64, kind: Kind) {
        let allowed = self.enhanced || Kind::CLASSIC.contains(&kind);
        self.blend(old, seconds, allowed.then_some(kind));
    }

    fn blend(&mut self, mut old: Engine, seconds: f64, kind: Option<Kind>) {
        if old.frame.grid != self.frame.grid || !(seconds > 0.0) {
            return;
        }
        let random = || Kind::random(&mut self.globals, self.enhanced, old.arrived_by);
        let kind = kind.unwrap_or_else(random);
        self.arrived_by = Some(kind);
        old.transition = None;
        // motion vectors trace this, so it must match the picture on screen
        self.frame.mesh.clone_from(&old.frame.mesh);
        // carry the corner colours on from where they are
        for (i, hue) in self.hue.iter_mut().enumerate() {
            *hue = old.hue[i] + old.time * 30.0 * TINT_SPEEDS[i];
        }
        let aspect = Aspect::new(self.size[0], self.size[1]);
        self.transition = Some(Box::new(Transition {
            pattern: Builder::new(kind, &mut self.globals, self.frame.grid, aspect),
            interval: 0.0,
            old,
            elapsed: 0.0,
            duration: seconds,
        }));
    }

    /// Lay the mesh out so that every vertex samples its own position.
    fn reset_mesh(&mut self) {
        let [gx, gy] = self.frame.grid;
        self.frame.mesh = (0..=gy)
            .flat_map(|j| (0..=gx).map(move |i| (i as f32 / gx as f32, j as f32 / gy as f32)))
            .map(|(x, y)| [x * 2.0 - 1.0, y * 2.0 - 1.0, x, 1.0 - y])
            .collect();
    }

    fn run_init(&mut self, init: Option<Program>) {
        let mut host = self.host(&Sound::default(), 60.0);
        host[10..].fill(0.0);
        load(&mut self.ctx, &self.baseline.0, &self.baseline.1);
        load(&mut self.ctx, &self.shared.inputs, &host);
        let g = &mut self.globals;
        if let Some(p) = init {
            self.ctx.run(&p, g);
        }
        self.q_init = save(&self.ctx, &self.shared.q);
        for w in &mut self.waves {
            load(&mut w.ctx, &w.shared.q, &self.q_init);
            if let Some(p) = &w.init.take() {
                w.ctx.run(p, g);
            }
            w.t = save(&w.ctx, &w.shared.t);
        }
        for s in &mut self.shapes {
            load(&mut s.ctx, &s.shared.q, &self.q_init);
            if let Some(p) = &s.init.take() {
                s.ctx.run(p, g);
            }
            s.t = save(&s.ctx, &s.shared.t);
        }
    }

    /// How far this preset is through its time, as its equations see it.
    fn progress(&self) -> f64 {
        (self.time / 30.0).min(1.0)
    }

    fn host(&self, sound: &Sound, fps: f64) -> Host {
        let a = Aspect::new(self.size[0], self.size[1]);
        let [gx, gy] = self.grid.map(|g| g as f64);
        let [bass, mid, treb] = sound.now;
        let [bass_att, mid_att, treb_att] = sound.att;
        [
            self.time,
            self.frame_no as f64,
            fps,
            self.progress(),
            gx,
            gy,
            self.size[0],
            self.size[1],
            1.0 / a.x,
            1.0 / a.y,
            bass,
            mid,
            treb,
            bass_att,
            mid_att,
            treb_att,
        ]
    }

    /// Move time on and run the per-frame equations.
    fn equations(&mut self, sound: &Sound, dt: f64, fps: f64) -> Turn {
        self.time += dt;
        self.globals.begin_frame();
        let host = self.host(sound, fps);

        // every frame starts from the preset's own values, not the last frame's
        load(&mut self.ctx, &self.baseline.0, &self.baseline.1);
        load(&mut self.ctx, &self.shared.q, &self.q_init);
        load(&mut self.ctx, &self.shared.inputs, &host);
        if let Some(p) = &self.per_frame {
            self.ctx.run(p, &mut self.globals);
        }
        Turn {
            host,
            q: save(&self.ctx, &self.shared.q),
            // custom waves keep this even if another preset's settings mix in
            scale: self.ctx.vars[self.vars.wave_scale],
            alpha: 1.0,
        }
    }

    /// Advance by `dt` seconds and rebuild [`Engine::frame`].
    pub fn advance(&mut self, sound: &Sound, dt: f64, fps: f64) {
        let smooth = self.smooth();
        let mut transition = self.transition.take();
        if let Some(t) = &mut transition {
            t.advance(sound, dt);
        }
        let mut transition = transition.filter(|t| t.elapsed < t.duration);

        let aspect = Aspect::new(self.size[0], self.size[1]);
        let mut turn = self.equations(sound, dt, fps);
        let mut morph = None;
        let mut old = transition.as_mut().map(|t| {
            let progress = t.progress();
            let mut old_turn = t.old.equations(sound, dt, fps);
            (turn.alpha, old_turn.alpha) = (progress, 1.0 - progress);
            self.mix_settings(&t.old, progress);
            morph = Some((t.old.ctx.vars[t.old.vars.wave_mode], ease(progress)));
            (t, old_turn)
        });

        self.frame.before_warp.clear();
        self.frame.before_warp.smooth = smooth;
        self.frame.after_warp.smooth = smooth;
        self.motion_vectors(); // these trace last frame's mesh
        self.warp(&turn, aspect);
        self.end_blend();
        if let Some((t, old_turn)) = &mut old {
            t.old.warp(old_turn, aspect);
            self.mix_meshes(t, aspect);
        }

        let mut out = std::mem::take(&mut self.frame.after_warp);
        out.clear();
        self.draw_shapes(&mut out, &turn, aspect);
        if let Some((t, old_turn)) = &mut old {
            t.old.draw_shapes(&mut out, old_turn, aspect);
        }
        self.draw_waves(&mut out, &turn, sound, aspect);
        if let Some((t, old_turn)) = &mut old {
            t.old.draw_waves(&mut out, old_turn, sound, aspect);
        }
        self.frame.after_warp = out;
        self.finish(sound, aspect, morph);

        let v = &self.vars;
        let g = |s: usize| self.ctx.vars[s];
        let blur = Blur::new(
            [g(v.blur1_min), g(v.blur2_min), g(v.blur3_min)],
            [g(v.blur1_max), g(v.blur2_max), g(v.blur3_max)],
            g(v.blur1_edge_darken),
        );
        self.frame.blur = blur;
        self.frame.uniforms = self.constants(sound, fps, &turn.q, blur);
        // both presets read the same blurred pictures, so both need its range
        self.frame.old_uniforms = old.and_then(|(t, old_turn)| {
            let uniforms = t.old.constants(sound, fps, &old_turn.q, blur);
            t.old.frame_no += 1;
            uniforms
        });
        self.frame_no += 1;
        self.transition = transition;
    }

    /// Mix the old preset's mesh into this one's, as far as the change has gone.
    fn mix_meshes(&mut self, t: &Transition, aspect: Aspect) {
        let (progress, pattern) = (t.progress(), t.pattern.ready());
        match pattern {
            Some(pattern) => {
                self.frame.mix.extend(pattern.at(progress));
                self.frame.layers.extend(pattern.layers(progress));
                self.frame.mask = pattern.mask(progress);
            }
            // until the pattern is ready, only the old preset shows
            None => {
                let [gx, gy] = self.frame.grid;
                self.frame.mix.resize(self.frame.mesh.len(), 0.0);
                self.frame.layers.resize(gx * gy, 1);
            }
        }
        let verts = self.frame.mesh.iter_mut().zip(&t.old.frame.mesh);
        for ((new, old), mix) in verts.zip(&self.frame.mix) {
            for i in 2..4 {
                new[i] = new[i] * mix + old[i] * (1.0 - mix);
            }
        }
        if let Some(pattern) = pattern {
            pattern.stir(progress, t.interval * 60.0, &mut self.frame.mesh, aspect);
        }
    }

    /// Move the settings that both presets share part way from the old ones.
    fn mix_settings(&mut self, old: &Engine, progress: f64) {
        let mix = ease(progress);
        // A composite shader ignores these settings. If only one preset has
        // one, use the other preset's settings throughout.
        let snap = match (&old.shaders.composite, &self.shaders.composite) {
            (Some(_), None) => -0.01,
            (None, Some(_)) => 1.01,
            _ => 0.5,
        };
        let (v, o) = (&self.vars, &old.vars);
        let turns = |x: f64| x.trunc().rem_euclid(4.0);
        let was = old.ctx.vars[o.echo_orient];
        let both = self.ctx.vars[v.echo_alpha].min(old.ctx.vars[o.echo_alpha]) > 0.01;
        let flips = both && turns(self.ctx.vars[v.echo_orient]) != turns(was);

        for (new, old_slot) in v.gradual().into_iter().zip(o.gradual()) {
            let value = &mut self.ctx.vars[new];
            *value = *value * mix + old.ctx.vars[old_slot] * (1.0 - mix);
        }
        if mix < snap {
            let values = save(&old.ctx, &o.sudden());
            load(&mut self.ctx, &v.sudden(), &values);
        }
        if flips {
            // fade the echo out and in again while it changes direction
            let fade = 1.0 - 2.0 * mix;
            self.ctx.vars[v.echo_alpha] *= if mix < snap { fade } else { -fade };
        }
    }

    fn motion_vectors(&mut self) {
        let v = &self.vars;
        let g = |s: usize| self.ctx.vars[s];
        let mv = MotionVectors {
            count: [g(v.mv_x), g(v.mv_y)],
            offset: [g(v.mv_dx), g(v.mv_dy)],
            length: g(v.mv_l),
            rgba: [g(v.mv_r), g(v.mv_g), g(v.mv_b), g(v.mv_a)],
        };
        let f = &mut self.frame;
        mv.draw(&mut f.before_warp, &f.mesh, f.grid, self.size);
    }

    fn warp(&mut self, Turn { host, q, .. }: &Turn, aspect: Aspect) {
        let m = motion(&self.ctx, &self.motion);
        let speed = self.ctx.vars[self.vars.warp_anim_speed];
        let field = WarpField::new(self.time * speed, self.ctx.vars[self.vars.warp_scale]);
        let c = &mut self.pixel_ctx;
        load(c, &self.pixel_shared.inputs, host);
        load(c, &self.pixel_shared.q, q);
        let frame_motion = save(&self.ctx, &self.motion);
        let step = if self.enhanced { FINER } else { 1 };
        let row = self.frame.grid[0] + 1;
        for (i, vert) in self.frame.mesh.iter_mut().enumerate() {
            if !(i % row).is_multiple_of(step) || !(i / row).is_multiple_of(step) {
                continue;
            }
            let (nx, ny) = (vert[0] as f64, vert[1] as f64);
            let (px, py) = (nx * aspect.x, ny * aspect.y);
            let rad = px.hypot(py);
            let uv = match &self.per_pixel {
                None => field.uv(nx, ny, rad, &m, aspect),
                Some(p) => {
                    let v = &self.pixel_vars;
                    c.vars[v.x] = px * 0.5 + 0.5;
                    // y runs down the screen, but ang turns anticlockwise
                    c.vars[v.y] = py * -0.5 + 0.5;
                    c.vars[v.rad] = rad;
                    c.vars[v.ang] = py.atan2(px);
                    load(c, &self.pixel_motion, &frame_motion);
                    c.run(p, &mut self.globals);
                    field.uv(nx, ny, rad, &motion(c, &self.pixel_motion), aspect)
                }
            };
            // a NaN or infinity here would smear across the whole picture
            for (o, v) in vert[2..].iter_mut().zip(uv) {
                *o = if v.is_finite() {
                    v.clamp(-1e4, 1e4) as f32
                } else {
                    0.5
                };
            }
        }
        if self.enhanced {
            let [gx, gy] = self.frame.grid;
            for y in (0..=gy).step_by(FINER) {
                fill_gaps(&mut self.frame.mesh[y * row..][..row], 1, gx / FINER);
            }
            for x in 0..=gx {
                fill_gaps(&mut self.frame.mesh[x..], row, gy / FINER);
            }
        }
    }

    fn draw_shapes(&mut self, out: &mut Batch, Turn { host, q, alpha, .. }: &Turn, aspect: Aspect) {
        for s in &mut self.shapes {
            for i in 0..s.spec.instances {
                let c = &mut s.ctx;
                load(c, &s.shared.q, q);
                load(c, &s.shared.t, &s.t);
                load(c, &s.shared.inputs, host);
                load(c, &s.params, &s.spec.params);
                let v = &s.vars;
                c.vars[v.instance] = i as f64;
                c.vars[v.instances] = s.spec.instances as f64;
                if let Some(p) = &s.per_frame {
                    c.run(p, &mut self.globals);
                }
                let g = |s: usize| c.vars[s];
                Shape {
                    x: g(v.x),
                    y: g(v.y),
                    rad: g(v.rad),
                    ang: g(v.ang),
                    tex_ang: g(v.tex_ang),
                    tex_zoom: g(v.tex_zoom),
                    sides: g(v.sides),
                    inner: [g(v.r), g(v.g), g(v.b), g(v.a) * alpha],
                    outer: [g(v.r2), g(v.g2), g(v.b2), g(v.a2) * alpha],
                    border: [
                        g(v.border_r),
                        g(v.border_g),
                        g(v.border_b),
                        g(v.border_a) * alpha,
                    ],
                    additive: g(v.additive).abs() >= 1.0,
                    textured: g(v.textured).abs() >= 1.0,
                    thick: g(v.thick).abs() >= 1.0,
                }
                .draw(out, aspect, self.size);
            }
        }
    }

    fn draw_waves(&mut self, out: &mut Batch, turn: &Turn, sound: &Sound, aspect: Aspect) {
        let Turn {
            host,
            q,
            scale,
            alpha,
        } = turn;
        for w in &mut self.waves {
            let (c, s) = (&mut w.ctx, &w.spec);
            load(c, &w.shared.q, q);
            load(c, &w.shared.t, &w.t);
            load(c, &w.shared.inputs, host);
            let [r, g, b, a] = s.rgba;
            load(c, &w.frame_vars, &[r, g, b, a, s.samples]);
            if let Some(p) = &w.per_frame {
                c.run(p, &mut self.globals);
            }
            let [r, g, b, a, samples] = save(c, &w.frame_vars);
            let max = if s.spectrum { 512.0 } else { NUM_WAVE as f64 };
            let n = samples.round().max(0.0).min(max) as usize;
            if n < if s.dots { 1 } else { 2 } {
                continue;
            }
            let [v1, v2] =
                custom_wave_values(sound, s.spectrum, n, s.sep, s.smoothing, s.scaling * scale);

            let t = save(c, &w.shared.t);
            let c = &mut w.point_ctx;
            load(c, &w.point_shared.q, q);
            load(c, &w.point_shared.t, &t);
            load(c, &w.point_shared.inputs, host);
            let v = &w.point_vars;
            let mut pts = Vec::with_capacity(n);
            for i in 0..n {
                for (slot, value) in [
                    (v.sample, i as f64 / (n - 1).max(1) as f64),
                    (v.value1, v1[i]),
                    (v.value2, v2[i]),
                    (v.x, 0.5 + v1[i]),
                    (v.y, 0.5 + v2[i]),
                    (v.r, r),
                    (v.g, g),
                    (v.b, b),
                    (v.a, a),
                ] {
                    c.vars[slot] = value;
                }
                if let Some(p) = &w.per_point {
                    c.run(p, &mut self.globals);
                }
                let get = |s: usize| c.vars[s];
                pts.push(Point {
                    x: (get(v.x) * 2.0 - 1.0) / aspect.x,
                    y: (1.0 - get(v.y) * 2.0) / aspect.y,
                    rgba: [get(v.r), get(v.g), get(v.b), get(v.a) * alpha],
                });
            }
            custom_wave(out, &pts, s.dots, s.thick, s.additive, self.size);
        }
    }

    /// The slowly changing colour of a corner.
    fn tint(&self, i: usize) -> [f64; 3] {
        let i = i as f64;
        let wave = |f: f64, p: f64| 0.6 + 0.3 * (self.time * 30.0 * f + p).sin();
        let c = [
            wave(TINT_SPEEDS[0], 3.0 + i * 21.0 + self.hue[0]),
            wave(TINT_SPEEDS[1], 1.0 + i * 13.0 + self.hue[1]),
            wave(TINT_SPEEDS[2], 6.0 + i * 9.0 + self.hue[2]),
        ];
        let max = c.iter().fold(0.0f64, |a, b| a.max(*b));
        c.map(|c| 0.5 + 0.5 * c / max)
    }

    /// What this preset's own shaders read, if it has any.
    fn constants(
        &mut self,
        sound: &Sound,
        fps: f64,
        q: &[f64; 32],
        blur: Blur,
    ) -> Option<Box<[f32; UNIFORMS]>> {
        if self.shaders.warp.is_none() && self.shaders.composite.is_none() {
            return None;
        }
        let inputs = Inputs {
            time: self.time,
            fps,
            frame: self.frame_no as f64,
            progress: self.progress(),
            sound,
            size: self.size,
            blur,
            q,
            // the shader path puts the same colours in the opposite corners
            hue: [3, 2, 1, 0].map(|i| self.tint(i).map(|c| c as f32)),
        };
        Some(inputs.uniforms(&self.random, &mut self.globals))
    }

    /// The built-in waveform, borders and composite settings.
    fn finish(&mut self, sound: &Sound, aspect: Aspect, morph: Option<(f64, f64)>) {
        let v = &self.vars;
        let g = |s: usize| self.ctx.vars[s];
        let on = |s: usize| g(s) != 0.0;
        let out = &mut self.frame.after_warp;
        Waveform {
            mode: g(v.wave_mode),
            alpha: g(v.wave_a),
            mystery: g(v.wave_mystery),
            x: g(v.wave_x),
            y: g(v.wave_y),
            rgb: [g(v.wave_r), g(v.wave_g), g(v.wave_b)],
            scale: g(v.wave_scale),
            smoothing: g(v.wave_smoothing).clamp(0.0, 1.0),
            alpha_by_volume: on(v.wave_mod_alpha_by_volume)
                .then(|| [g(v.wave_mod_alpha_start), g(v.wave_mod_alpha_end)]),
            brighten: on(v.wave_brighten),
            additive: on(v.wave_additive),
            dots: on(v.wave_usedots),
            thick: on(v.wave_thick),
            time: self.time,
            morph,
        }
        .draw(out, sound, aspect, self.size);
        if on(v.darken_center) {
            out.darken_centre(aspect.y);
        }
        let outer = 1.0 - g(v.ob_size);
        out.border(outer, 1.0, [g(v.ob_r), g(v.ob_g), g(v.ob_b), g(v.ob_a)]);
        out.border(
            outer - g(v.ib_size),
            outer,
            [g(v.ib_r), g(v.ib_g), g(v.ib_b), g(v.ib_a)],
        );

        let shade = g(v.fshader).clamp(0.0, 1.0);
        let corners = [0, 1, 2, 3].map(|i| self.tint(i).map(|c| (1.0 - shade + shade * c) as f32));
        let echo_zoom = g(v.echo_zoom);
        // an 8-bit colour in MilkDrop, so 0.98 is really 249/255
        self.frame.decay = ((g(v.decay).clamp(0.0, 1.0) * 255.0).floor() / 255.0) as f32;
        self.frame.wrap = g(v.wrap) > 0.5;
        self.frame.composite = Composite {
            gamma: g(v.gamma).clamp(0.0, 8.0) as f32,
            echo_zoom: if echo_zoom == 0.0 {
                1.0
            } else {
                echo_zoom as f32
            },
            echo_alpha: g(v.echo_alpha).clamp(0.0, 1.0) as f32,
            echo_orient: g(v.echo_orient).trunc().rem_euclid(4.0) as u32,
            brighten: on(v.brighten),
            darken: on(v.darken),
            solarize: on(v.solarize),
            invert: on(v.invert),
            corners,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn engine(text: &str) -> Engine {
        Engine::new(text, 640, 480, DEFAULT_GRID, 1)
    }

    #[test]
    fn per_frame_starts_from_the_file_values_each_time() {
        let mut e = engine("fDecay=0.5\nper_frame_1=decay = decay + 0.1; n = n + 1; q1 = n;");
        for _ in 0..3 {
            e.advance(&Sound::default(), 0.1, 60.0);
        }
        assert_eq!(e.frame.decay, 153.0 / 255.0);
        assert_eq!(e.ctx.get("q1"), 3.0, "user variables persist");
    }

    /// Presets draw from one random sequence, so running a block earlier or
    /// later would change every picture that uses `rand`.
    #[test]
    fn blocks_of_equations_run_in_the_order_that_keeps_random_numbers_the_same() {
        // each block adds its own number to a list, then uses a random number
        let note = |id: u32| format!("i=gmegabuf(0)+1; gmegabuf(0)=i; gmegabuf(i)={id}+rand(1);");
        let text = format!(
            "per_frame_init_1={}\nper_frame_1={}\nper_pixel_1={}\n\
             shapecode_0_enabled=1\nshapecode_0_num_inst=2\nshape_0_init1={}\nshape_0_per_frame1={}\n\
             wavecode_0_enabled=1\nwavecode_0_samples=3\nwave_0_init1={}\nwave_0_per_frame1={}\nwave_0_per_point1={}\n",
            note(1), note(2), note(3), note(4), note(5), note(6), note(7), note(8),
        );
        let runs = |e: &Engine| {
            let mut runs: Vec<(u32, u32)> = Vec::new();
            for i in 1..=e.globals.mem.get(0.0) as u32 {
                let id = e.globals.mem.get(i as f64) as u32;
                match runs.last_mut().filter(|r| r.0 == id) {
                    Some(r) => r.1 += 1,
                    None => runs.push((id, 1)),
                }
            }
            runs
        };
        let vertices = ((DEFAULT_GRID[0] + 1) * (DEFAULT_GRID[1] + 1)) as u32;
        let frame = [(2, 1), (3, vertices), (5, 2), (7, 1), (8, 3)];
        let mut want = vec![(1, 1), (6, 1), (4, 1)];
        want.extend(frame);
        let mut old = engine(&text);
        old.advance(&Sound::default(), 0.1, 60.0);
        assert_eq!(runs(&old), want);
        let mut new = engine(&text);
        new.blend_from(old, 1.0);
        new.advance(&Sound::default(), 0.1, 60.0);
        assert_eq!(runs(&new), want);
        want.extend(frame);
        assert_eq!(runs(&new.transition.as_ref().unwrap().old), want);
    }

    #[test]
    fn q_variables_reach_pixels_shapes_and_waves() {
        let mut e = engine(
            "per_frame_init_1=q1=7;\nper_frame_1=q2=q1*2;\nper_pixel_1=seen=q2; dx=0.25;\n\
             shapecode_0_enabled=1\nshape_0_per_frame1=seen=q2+instance;\nshapecode_0_num_inst=3\n\
             wavecode_0_enabled=1\nwave_0_per_frame1=t1=q2;\nwave_0_per_point1=seen=t1;",
        );
        assert_eq!(e.warnings, Vec::<String>::new());
        e.advance(&Sound::default(), 0.1, 60.0);
        assert_eq!(e.pixel_ctx.get("seen"), 14.0);
        assert_eq!(e.shapes[0].ctx.get("seen"), 16.0);
        assert_eq!(e.waves[0].point_ctx.get("seen"), 14.0);
    }

    #[test]
    fn per_pixel_code_sees_y_down_but_ang_anticlockwise() {
        // record what the last vertex, the top right corner, sees
        let mut e = engine("per_pixel_1=sx_=x; sy_=y; sr=rad; sa=ang;");
        e.advance(&Sound::default(), 0.1, 60.0);
        let got = ["sx_", "sy_", "sr", "sa"].map(|n| e.pixel_ctx.get(n));
        for (got, want) in got.iter().zip([1.0, 0.125, 1.25, 0.75f64.atan()]) {
            assert!((got - want).abs() < 1e-9, "{got} should be {want}");
        }
    }

    #[test]
    fn blending_moves_settings_and_mesh_from_the_old_preset_to_the_new() {
        let old = "fDecay=1\nwarp=0\nob_size=0\nbInvert=1\nper_frame_1=dx=0.2;\n\
                   shapecode_0_enabled=1\nshapecode_0_a=1\nshapecode_0_border_a=0\nfWaveAlpha=0\n";
        let new = "fDecay=0\nwarp=0\nob_size=0\nfWaveAlpha=0\n";
        let mut a = engine(old);
        a.advance(&Sound::default(), 0.1, 10.0);
        let still = engine(new).frame.mesh;
        let moved = a.frame.mesh.clone();
        let mut b = engine(new);
        b.blend_from(a, 1.0);
        let mut last = 0.0;
        for i in 1..10 {
            b.advance(&Sound::default(), 0.1, 10.0);
            let f = &b.frame;
            let mix = ease(i as f64 / 10.0);
            assert!((f.decay as f64 - (1.0 - mix)).abs() < 0.005);
            assert_eq!(f.composite.invert, mix < 0.5);
            let shape = f.after_warp.vertices[0].rgba[3];
            assert!((shape - (1.0 - i as f32 / 10.0)).abs() < 0.005, "{shape}");
            for (i, mix) in f.mix.iter().enumerate() {
                let want = still[i][2] * mix + moved[i][2] * (1.0 - mix);
                assert!((f.mesh[i][2] - want).abs() < 1e-5);
            }
            let sum = f.mix.iter().sum::<f32>();
            assert!(sum >= last);
            last = sum;
        }
        b.advance(&Sound::default(), 0.11, 10.0);
        assert!(b.frame.mix.is_empty() && b.frame.after_warp.vertices.is_empty());
        assert_eq!(b.frame.decay, 0.0);
    }

    #[test]
    fn classic_mode_blends_as_milkdrop_does_and_enhanced_mode_in_more_ways() {
        let kinds = |enhanced: bool| {
            let mut kinds = Vec::new();
            let mut e = Engine::new("", 640, 480, DEFAULT_GRID, 7);
            e.set_enhanced(enhanced);
            for seed in 0..60 {
                let mut next = Engine::new("", 640, 480, DEFAULT_GRID, seed);
                next.set_enhanced(enhanced);
                next.blend_from(e, 1.0);
                // a pattern that MilkDrop lacks takes a few frames to make
                for _ in 0..12 {
                    next.advance(&Sound::default(), 0.02, 50.0);
                }
                let f = &next.frame;
                let cells = f.grid[0] * f.grid[1];
                assert_eq!((f.mix.len(), f.layers.len()), (f.mesh.len(), cells));
                // only patterns that MilkDrop lacks are finer than the mesh
                let kind = next.arrived_by.unwrap();
                assert_eq!(f.mask.is_some(), !Kind::CLASSIC.contains(&kind));
                assert!(f.mesh.iter().flatten().all(|v| v.is_finite()));
                kinds.push(kind);
                e = next;
            }
            kinds
        };
        assert!(kinds(false).iter().all(|k| Kind::CLASSIC.contains(k)));
        let enhanced = kinds(true);
        assert!(Kind::CLASSIC.iter().all(|k| enhanced.contains(k)));
        assert!(enhanced.iter().any(|k| !Kind::CLASSIC.contains(k)));
        assert!(enhanced.windows(2).all(|w| w[0] != w[1]));
    }

    #[test]
    fn a_chosen_pattern_stirs_the_picture_only_while_it_lasts() {
        for kind in Kind::ALL {
            let mut still = engine("warp=0\n");
            still.set_enhanced(true);
            still.advance(&Sound::default(), 0.1, 60.0);
            let rest = still.frame.mesh.clone();
            let mut e = engine("warp=0\n");
            e.set_enhanced(true);
            e.blend_with(still, 1.0, kind);
            let apart = |mesh: &[MeshVertex]| {
                let pairs = mesh.iter().flatten().zip(rest.iter().flatten());
                pairs.map(|(a, b)| (a - b).abs()).fold(0.0, f32::max)
            };
            let mut moved = false;
            for _ in 0..45 {
                // loud bass must not keep a pattern from ending
                let sound = Sound {
                    now: [3.0; 3],
                    ..Default::default()
                };
                e.advance(&sound, 0.04, 25.0);
                moved |= apart(&e.frame.mesh) > 1e-4;
            }
            let stirs = [Kind::Raindrops, Kind::Melt, Kind::Zoom, Kind::Pulse];
            let turns = [Kind::Spiral, Kind::Fans];
            assert_eq!(
                moved,
                stirs.contains(&kind) || turns.contains(&kind),
                "{kind:?}"
            );
            assert!(e.frame.mix.is_empty() && e.frame.mask.is_none(), "{kind:?}");
            assert!(apart(&e.frame.mesh) < 1e-6, "{kind:?}");
        }
    }

    #[test]
    fn uneven_frames_stir_the_picture_evenly() {
        let mut still = engine("warp=0\n");
        still.set_enhanced(true);
        still.advance(&Sound::default(), 0.1, 60.0);
        let rest = still.frame.mesh[0][2];
        let mut e = engine("warp=0\n");
        e.set_enhanced(true);
        e.blend_with(still, 2.0, Kind::Zoom);
        let mut moves = Vec::new();
        for frame in 0..90 {
            // every other frame arrives late
            let dt = if frame % 2 == 0 {
                1.0 / 60.0
            } else {
                1.0 / 30.0
            };
            e.advance(&Sound::default(), dt, 40.0);
            moves.push(e.frame.mesh[0][2] - rest);
        }
        // while the zoom is at full strength, a late frame moves the picture
        // as far as an early one
        for pair in moves[25..70].windows(2) {
            let ratio = pair[1] / pair[0];
            assert!(pair[0] > 0.005 && (0.97..1.03).contains(&ratio), "{pair:?}");
        }
    }

    #[test]
    fn a_pattern_waits_until_it_is_made_and_shows_the_old_preset_meanwhile() {
        let mut old = engine("fDecay=0.5\n");
        old.set_enhanced(true);
        let mut e = engine("fDecay=1\n");
        e.set_enhanced(true);
        e.blend_with(old, 1.0, Kind::Ink);
        let mut waited = 0;
        while e.frame.mask.is_none() {
            e.advance(&Sound::default(), 0.01, 100.0);
            waited += 1;
            assert!(waited < 30);
            if e.frame.mask.is_none() {
                let f = &e.frame;
                assert!(f.mix.len() == f.mesh.len() && f.mix.iter().all(|m| *m == 0.0));
                assert!(f.layers.iter().all(|l| *l == 1) && f.decay == 127.0 / 255.0);
            }
        }
        // the change only starts to take its time once the pattern is there
        assert!(
            waited > 2 && e.frame.decay < 0.52,
            "{waited} {}",
            e.frame.decay
        );
    }

    #[test]
    fn classic_mode_refuses_other_patterns_and_a_refused_blend_uses_no_randomness() {
        let blend = |refused: bool| {
            let mut e = engine("");
            if refused {
                e.blend_from(engine(""), 0.0);
                let mut finer = engine("");
                finer.set_enhanced(true);
                e.blend_from(finer, 1.0);
                assert!(e.arrived_by.is_none());
            }
            e.blend_from(engine(""), 1.0);
            e.advance(&Sound::default(), 0.5, 60.0);
            (e.arrived_by, e.frame.mix.clone())
        };
        assert_eq!(blend(false), blend(true));
        let mut e = engine("");
        e.blend_with(engine(""), 1.0, Kind::Zoom);
        assert!(Kind::CLASSIC.contains(&e.arrived_by.unwrap()));
        e.blend_with(engine(""), 1.0, Kind::Circle);
        assert_eq!(e.arrived_by, Some(Kind::Circle));
    }

    #[test]
    fn every_pair_of_waveforms_can_blend() {
        let sound = Sound::default();
        let text = |mode: i32| format!("nWaveMode={mode}\nfWaveAlpha=1\nwarp=0\n");
        for (from, to) in (0..64).map(|i| (i / 8, i % 8)) {
            let mut b = engine(&text(to));
            b.blend_from(engine(&text(from)), 1.0);
            for _ in 0..10 {
                b.advance(&sound, 0.09, 11.0);
                let verts = &b.frame.after_warp.vertices;
                assert!(verts.iter().all(|v| v.pos[0].is_finite()), "{from} {to}");
            }
        }
    }

    #[test]
    fn a_broken_block_is_reported_and_the_rest_runs() {
        let mut e = engine("per_frame_1=zoom = (;\nper_pixel_1=dx = 1/0;");
        assert!(e.warnings[0].starts_with("per_frame:"), "{:?}", e.warnings);
        e.advance(&Sound::default(), 0.1, 60.0);
        assert!(e.frame.mesh.iter().flatten().all(|v| v.is_finite()));
    }

    #[test]
    fn enhanced_mode_fills_the_mesh_in_without_changing_the_equations() {
        let run = |code: &str, enhanced| {
            let text = format!("warp=0\n{code}");
            let mut e = Engine::new(&text, 640, 480, DEFAULT_GRID, 1);
            e.set_enhanced(enhanced);
            for _ in 0..3 {
                e.advance(&Sound::default(), 1.0 / 60.0, 60.0);
            }
            e.frame
        };
        // random numbers, a sudden jump, and a count of the vertices
        let odd = "per_pixel_1=n=n+1; dx=rand(9)*0.01+n*0.0001+above(x,0.5);\n";
        let (plain, fine) = (run(odd, false), run(odd, true));
        assert_eq!(fine.grid, plain.grid.map(|g| g * FINER));
        for (i, vert) in plain.mesh.iter().enumerate() {
            let (x, y) = (i % (plain.grid[0] + 1), i / (plain.grid[0] + 1));
            let same = fine.mesh[y * FINER * (fine.grid[0] + 1) + x * FINER];
            assert_eq!(*vert, same);
        }
        // a smooth motion comes out as the equations would have it
        let smooth = "per_pixel_1=dx=0.05*sin(x*9)*cos(y*7);\n";
        for vert in run(smooth, true).mesh {
            // the equations' x and y cover the screen's shape
            let (x, y) = (vert[0] * 0.5 + 0.5, vert[1] * -0.375 + 0.5);
            let want = x - 0.05 * (x * 9.0).sin() * (y * 7.0).cos();
            assert!((vert[2] - want).abs() < 3e-4, "{vert:?} {want}");
        }
    }

    #[test]
    fn presets_that_round_colours_keep_jagged_lines() {
        let smooth = |shader: &str| {
            let text = format!("MILKDROP_PRESET_VERSION=201\nwarp_1=`shader_body {{ {shader} }}\n");
            let mut e = Engine::new(&text, 640, 480, DEFAULT_GRID, 1);
            assert!(e.warnings.is_empty() && e.shaders.warp.is_some());
            e.set_enhanced(true);
            e.advance(&Sound::default(), 1.0 / 60.0, 60.0);
            e.frame.after_warp.smooth
        };
        assert!(smooth("ret = GetPixel(uv) - GetBlur1(uv);"));
        assert!(!smooth("ret = floor(GetBlur1(uv) * 7) / 7;"));
    }

    #[test]
    fn invalid_motion_samples_the_middle_of_the_picture() {
        // the square root of a negative number
        let mut e = engine("per_frame_1=zoom=-1; zoomexp=0.5;");
        e.advance(&Sound::default(), 0.1, 60.0);
        let mesh = &e.frame.mesh;
        assert_eq!(mesh[0][2..], [0.5; 2]);
        assert!(mesh.iter().flatten().all(|v| v.is_finite()));
    }

    #[test]
    fn a_change_that_takes_no_time_is_not_blended() {
        let mut e = engine("fDecay=0.5\n");
        e.blend_from(engine("fDecay=1\n"), 0.0);
        e.advance(&Sound::default(), 0.1, 60.0);
        assert!(e.frame.mix.is_empty());
        assert_eq!(e.frame.decay, 127.0 / 255.0);
    }

    #[test]
    fn an_echo_that_changes_direction_fades_out_on_the_way() {
        let echo = |way| format!("fVideoEchoAlpha=0.5\nnVideoEchoOrientation={way}\n");
        let mut e = engine(&echo(1));
        e.blend_from(engine(&echo(2)), 1.0);
        let seen: Vec<_> = (0..12)
            .map(|_| {
                e.advance(&Sound::default(), 0.1, 10.0);
                e.ctx.vars[e.vars.echo_alpha]
            })
            .collect();
        let least = seen.iter().copied().fold(1.0, f64::min);
        assert!(least < 0.06, "{seen:?}");
        assert!(seen.iter().all(|a| (0.0..=0.5).contains(a)), "{seen:?}");
        assert_eq!(seen[11], 0.5);
    }

    #[test]
    fn a_custom_wave_with_too_few_points_is_left_out() {
        let count = |samples: &str, dots: u8| {
            let mut e = engine(&format!(
                "fWaveAlpha=0\nob_size=0\nib_size=0\nwavecode_0_enabled=1\n\
                 wavecode_0_bUseDots={dots}\nwave_0_per_frame1=samples={samples};\n"
            ));
            e.advance(&Sound::default(), 0.1, 60.0);
            e.frame.after_warp.vertices.len()
        };
        assert_eq!((count("1", 0), count("0", 1), count("-5", 0)), (0, 0, 0));
        assert_eq!((count("2", 0), count("1", 1)), (4, 6));
        assert_eq!(count("9999", 1), NUM_WAVE * 6);
    }
}
