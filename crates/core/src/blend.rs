//! The patterns in which one preset replaces another across the screen.

use crate::eel::Globals;
use crate::geometry::{Aspect, MeshVertex};
use std::f64::consts::TAU;
use std::sync::Arc;

/// A way for one preset to replace another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A straight edge that crosses the screen.
    Wipe,
    /// Clouds.
    Plasma,
    /// A soft circle that grows or shrinks.
    Circle,
    /// Curved arms that turn about the centre.
    Spiral,
    /// One or two hands that sweep round.
    Clock,
    /// An opening with petals.
    Flower,
    /// Hexagons that open one after another.
    Honeycomb,
    /// Slanted slats.
    Blinds,
    /// Rings that spread from several points and push the picture.
    Raindrops,
    /// Blots with ragged edges.
    Ink,
    /// Thin columns that run down the screen and drag the picture.
    Melt,
    /// A flight into the picture.
    Zoom,
    /// Mirrored fans that open while the picture turns.
    Fans,
    /// Rings that the bass drives outwards.
    Pulse,
}

impl Kind {
    /// MilkDrop's own.
    pub const CLASSIC: [Kind; 3] = [Kind::Wipe, Kind::Plasma, Kind::Circle];
    #[rustfmt::skip]
    pub const ALL: [Kind; 14] = [
        Kind::Wipe, Kind::Plasma, Kind::Circle, Kind::Spiral, Kind::Clock, Kind::Flower,
        Kind::Honeycomb, Kind::Blinds, Kind::Raindrops, Kind::Ink, Kind::Melt, Kind::Zoom,
        Kind::Fans, Kind::Pulse,
    ];

    /// Pick one at random. Classic mode picks as MilkDrop does. Enhanced mode
    /// has more to pick from, and avoids the `last` one.
    pub fn random(rng: &mut Globals, enhanced: bool, last: Option<Kind>) -> Kind {
        if !enhanced {
            return Self::CLASSIC[(rng.random() * 3.0) as usize];
        }
        let fresh = |k: &&Kind| Some(**k) != last;
        let n = Self::ALL.iter().filter(fresh).count();
        let pick = (rng.random() * n as f64) as usize;
        *Self::ALL
            .iter()
            .filter(fresh)
            .nth(pick)
            .unwrap_or(&Kind::Wipe)
    }

    /// The kind with this name, in any case.
    pub fn named(name: &str) -> Option<Kind> {
        let same = |k: &&Kind| format!("{k:?}").eq_ignore_ascii_case(name);
        Self::ALL.iter().find(same).copied()
    }
}

/// The order in which the pixels change, in more detail than the warp mesh has.
pub struct Map {
    pub size: [usize; 2],
    /// 0 to 1 for each texel, in rows from the top. The highest change first.
    pub order: Vec<f32>,
}

/// How the renderer finds each pixel's mix: `order * scale + offset`, kept
/// between 0 and 1.
#[derive(Clone)]
pub struct Mask {
    pub map: Arc<Map>,
    pub scale: f32,
    pub offset: f32,
    /// The colour of a thin line of light where the mix is a half, and how
    /// strong it is.
    pub edge: [f32; 4],
}

/// What a pattern does apart from its order.
#[derive(Clone, Copy, Default)]
struct Look {
    /// How much of the pattern is changing at once, as a fraction.
    band: f64,
    /// How strong the line of light on the moving edge is, from 0 to 1.
    edge: f64,
    /// How far the edge carries the picture along each frame at 60 frames per
    /// second, as a fraction of the longer side.
    push: f64,
    /// How far the whole picture grows each frame, as a fraction.
    zoom: f64,
    /// How far the whole picture turns each frame, in radians.
    twist: f64,
    /// How much the bass changes the speed.
    beat: f64,
}

/// The order of one place, and the way the edge carries the picture there.
type Place = (f64, [f64; 2]);

/// The longest side of a [`Map`], in texels.
const MAP: f64 = 512.0;
/// How many places of ink a [`Builder`] works out in one go. Other patterns
/// and other stages are quicker, so it does several times as much of them.
const STEP: usize = 10_000;
/// How many parts the range of orders is divided into to count them.
const BINS: usize = 256;
/// The brightest that the line of light gets.
const EDGE: f64 = 0.2;
/// How near the edge the picture is pushed, as a difference in order.
const REACH: f64 = 0.09;
/// Spare room when deciding which cells a layer covers, because the renderer
/// stores the map less exactly.
const SPARE: f64 = 0.004;

/// Says when each part of the screen changes over.
pub struct Pattern {
    pub kind: Kind,
    look: Look,
    /// 0 to 1 for each vertex. The highest change first.
    order: Vec<f64>,
    /// The lowest and highest order in each cell of the mesh.
    cells: Vec<[f64; 2]>,
    map: Option<Arc<Map>>,
    /// The way the edge carries the picture at each vertex, if it does.
    flow: Vec<[f32; 2]>,
    tint: [f32; 3],
}

fn fract(x: f64) -> f64 {
    x - x.floor()
}

fn smooth(x: f64) -> f64 {
    let x = x.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// The direction of a point as a fraction of a turn, -0.5 to 0.5. It is within
/// a hundredth of a degree, and much quicker than `atan2`.
fn direction(x: f64, y: f64) -> f64 {
    let (ax, ay) = (x.abs(), y.abs());
    let z = ax.min(ay) / ax.max(ay).max(1e-30);
    let zz = z * z;
    // fitted to the arc tangent from 0 to 1
    let fitted = z * (0.99920765 + zz * (-0.32108872 + zz * (0.14591824 - zz * 0.03863912)));
    let mut turn = fitted / TAU;
    if ay > ax {
        turn = 0.25 - turn;
    }
    if x < 0.0 {
        turn = 0.5 - turn;
    }
    turn.copysign(y)
}

/// A number from 0 to 1 for each whole point.
fn hash(x: i64, y: i64, seed: u64) -> f64 {
    let mut z = seed ^ (x as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30) ^ (y as u64).rotate_left(32)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    ((z ^ (z >> 31)) >> 11) as f64 / (1u64 << 53) as f64
}

/// Smooth noise from 0 to 1, with `octaves` sizes of detail. Each is half the
/// size of the last and `rough` times as strong.
fn noise(x: f64, y: f64, seed: u64, octaves: u32, rough: f64) -> f64 {
    let (mut sum, mut size, mut strength, mut total) = (0.0, 1.0, 1.0, 0.0);
    for octave in 0..octaves {
        let (px, py) = (x / size, y / size);
        let (ix, iy) = (px.floor(), py.floor());
        let (fx, fy) = (smooth(px - ix), smooth(py - iy));
        let at = |dx: i64, dy: i64| hash(ix as i64 + dx, iy as i64 + dy, seed + octave as u64);
        let top = at(0, 0) * (1.0 - fx) + at(1, 0) * fx;
        let bottom = at(0, 1) * (1.0 - fx) + at(1, 1) * fx;
        sum += (top * (1.0 - fy) + bottom * fy) * strength;
        total += strength;
        size *= 0.5;
        strength *= rough;
    }
    sum / total
}

impl Pattern {
    /// Make a pattern of this kind for a mesh of `grid` cells. The rest of it
    /// is random. For a kind that MilkDrop lacks this takes longer than a frame
    /// should, so a player uses [`Builder`] instead.
    pub fn new(kind: Kind, rng: &mut Globals, grid: [usize; 2], aspect: Aspect) -> Self {
        let mut builder = Builder::new(kind, rng, grid, aspect);
        while builder.work().is_none() {}
        builder.pattern.take().expect("a finished pattern")
    }

    /// One of MilkDrop's own patterns.
    fn classic(kind: Kind, rng: &mut Globals, grid: [usize; 2], aspect: Aspect) -> Self {
        match kind {
            Kind::Wipe => {
                let (sin, cos) = (rng.random() * 6.28).sin_cos();
                let band = 0.1 + 0.2 * rng.random();
                Self::coarse(kind, band, grid, aspect, |x, y| {
                    (x * cos + y * sin) / 2f64.sqrt() + 0.5
                })
            }
            Kind::Plasma => {
                let band = 0.12 + 0.13 * rng.random();
                let order = plasma(rng, grid, aspect);
                Self::from_vertices(kind, band, grid, order)
            }
            _ => {
                let band = 0.02 + 0.14 * rng.random() + 0.34 * rng.random();
                let inwards = rng.random() < 0.5;
                Self::coarse(kind, band, grid, aspect, |x, y| {
                    let t = x.hypot(y) * 2f64.sqrt();
                    if inwards {
                        t
                    } else {
                        1.0 - t
                    }
                })
            }
        }
    }

    /// One of MilkDrop's patterns, which have no more detail than the mesh.
    /// `order` gets positions from the centre of the screen, -0.5 to 0.5.
    fn coarse(
        kind: Kind,
        band: f64,
        grid: [usize; 2],
        aspect: Aspect,
        order: impl Fn(f64, f64) -> f64,
    ) -> Self {
        let order = vertices(grid, aspect).map(|(x, y)| order(x, y)).collect();
        Self::from_vertices(kind, band, grid, order)
    }

    fn from_vertices(kind: Kind, band: f64, [gx, gy]: [usize; 2], order: Vec<f64>) -> Self {
        let corner = |x: usize, y: usize| order[y * (gx + 1) + x];
        let cells = (0..gy)
            .flat_map(|y| (0..gx).map(move |x| (x, y)))
            .map(|(x, y)| {
                let all = [
                    corner(x, y),
                    corner(x + 1, y),
                    corner(x, y + 1),
                    corner(x + 1, y + 1),
                ];
                let low = all.iter().copied().fold(f64::MAX, f64::min);
                [low, all.iter().copied().fold(f64::MIN, f64::max)]
            })
            .collect();
        Self {
            kind,
            look: Look {
                band,
                ..Default::default()
            },
            order,
            cells,
            map: None,
            flow: Vec::new(),
            tint: [0.0; 3],
        }
    }

    fn mix(&self, progress: f64, order: f64) -> f64 {
        let band = self.look.band;
        ((1.0 + band) * progress - 1.0 + order) / band
    }

    /// How far each vertex has changed over, 0 to 1.
    pub fn at(&self, progress: f64) -> impl Iterator<Item = f32> + '_ {
        self.order
            .iter()
            .map(move |t| self.mix(progress, *t).clamp(0.0, 1.0) as f32)
    }

    /// Which presets show in each cell of the mesh: 1 for the old one, 2 for the
    /// new one, 3 for both.
    pub fn layers(&self, progress: f64) -> impl Iterator<Item = u8> + '_ {
        self.cells.iter().map(move |[low, high]| {
            let old = self.mix(progress, *low) < 1.0;
            let new = self.mix(progress, *high) > 0.0;
            old as u8 | (new as u8) << 1
        })
    }

    /// What the renderer needs to mix the presets pixel by pixel, if this
    /// pattern is finer than the mesh.
    pub fn mask(&self, progress: f64) -> Option<Mask> {
        let map = self.map.clone()?;
        let glow = (EDGE * self.look.edge * fade(progress)) as f32;
        let [r, g, b] = self.tint;
        Some(Mask {
            map,
            scale: (1.0 / self.look.band) as f32,
            offset: self.mix(progress, 0.0) as f32,
            edge: [r, g, b, glow],
        })
    }

    /// How fast the change goes for this sound: 1 is the usual speed. It is
    /// never slow enough for the change to take half as long again.
    pub fn pace(&self, bass: f64) -> f64 {
        if self.look.beat == 0.0 || !bass.is_finite() {
            return 1.0;
        }
        (1.0 + self.look.beat * (bass - 1.0)).clamp(0.7, 2.5)
    }

    /// Move where the mesh samples, so that the change stirs the picture.
    /// `frames` is the time since the last frame, in sixtieths of a second.
    pub fn stir(&self, progress: f64, frames: f64, mesh: &mut [MeshVertex], aspect: Aspect) {
        let look = &self.look;
        let amount = fade(progress) * frames.min(3.0);
        let still = look.zoom == 0.0 && look.twist == 0.0 && self.flow.is_empty();
        if still || amount == 0.0 {
            return;
        }
        let (sin, cos) = (look.twist * amount).sin_cos();
        let grow = 1.0 - look.zoom * amount;
        let edge = -self.mix(progress, 0.0) * look.band + 0.5 * look.band;
        for (i, vertex) in mesh.iter_mut().enumerate() {
            let x = (vertex[2] as f64 - 0.5) * aspect.x;
            let y = (vertex[3] as f64 - 0.5) * aspect.y;
            let (mut x, mut y) = ((x * cos - y * sin) * grow, (x * sin + y * cos) * grow);
            if let Some([fx, fy]) = self.flow.get(i) {
                let near = 1.0 - ((self.order[i] - edge) / REACH).powi(2);
                let push = look.push * amount * near.max(0.0).powi(2);
                // sample from behind, and texture coordinates run downwards
                x -= *fx as f64 * push;
                y += *fy as f64 * push;
            }
            vertex[2] = (x / aspect.x + 0.5) as f32;
            vertex[3] = (y / aspect.y + 0.5) as f32;
        }
    }
}

/// What a [`Builder`] does next.
enum Stage {
    /// Work out the order of each vertex, then of each texel.
    Place,
    /// Count how many texels have each order.
    Count,
    /// Spread the orders out.
    Even,
    /// Find the range of orders in each cell of the mesh.
    Cells,
}

/// Makes a [`Pattern`] a part at a time, one part for each call of
/// [`Builder::work`]. A pattern with a [`Map`] takes several parts, because the
/// whole of it takes longer than a frame should.
pub struct Builder {
    stage: Stage,
    /// How much of this stage is done.
    done: usize,
    kind: Kind,
    grid: [usize; 2],
    aspect: Aspect,
    look: Look,
    tint: [f32; 3],
    place: Box<dyn Fn(f64, f64) -> Place>,
    size: [usize; 2],
    /// The order of each vertex, then of each texel.
    order: Vec<f64>,
    flow: Vec<[f32; 2]>,
    /// The lowest and highest order so far.
    range: [f64; 2],
    /// The share of texels below each part of the range.
    below: [f64; BINS + 1],
    cells: Vec<[f64; 2]>,
    pattern: Option<Pattern>,
}

impl Builder {
    pub fn new(kind: Kind, rng: &mut Globals, grid: [usize; 2], aspect: Aspect) -> Self {
        let classic = Kind::CLASSIC.contains(&kind);
        let pattern = classic.then(|| Pattern::classic(kind, rng, grid, aspect));
        let (look, place) = match classic {
            true => (Look::default(), Box::new(|_, _| (0.0, [0.0; 2])) as Box<_>),
            false => shape(kind, rng, aspect),
        };
        // MilkDrop's patterns must use no more random numbers than they did
        let hue = if classic { 0.0 } else { rng.random() };
        let tint = [0.0, 1.0, 2.0].map(|i| (0.7 + 0.3 * (TAU * (hue + i / 3.0)).cos()) as f32);
        // the noise in ink has nothing finer than half of this
        let fine = if kind == Kind::Ink { 0.5 } else { 1.0 };
        let longest = fine * MAP;
        Self {
            stage: Stage::Place,
            done: 0,
            kind,
            grid,
            aspect,
            look,
            tint,
            place,
            size: [aspect.x, aspect.y].map(|a| ((longest * a).ceil() as usize).max(8)),
            order: Vec::new(),
            flow: Vec::new(),
            range: [f64::MAX, f64::MIN],
            below: [0.0; BINS + 1],
            cells: Vec::new(),
            pattern,
        }
    }

    /// The pattern, once it is ready.
    pub fn ready(&self) -> Option<&Pattern> {
        self.pattern.as_ref()
    }

    /// Do the next part, unless the pattern is ready. Returns it once it is.
    pub fn work(&mut self) -> Option<&Pattern> {
        let ([gx, gy], [w, h]) = (self.grid, self.size);
        let vertices = (gx + 1) * (gy + 1);
        let [low, high] = self.range;
        let scale = 1.0 / (high - low).max(1e-9);
        // which part of the range an order is in, and how far through it
        let bin = |v: f64| {
            let at = ((v - low) * scale).clamp(0.0, 1.0) * BINS as f64;
            let bin = (at as usize).min(BINS - 1);
            (bin, at - bin as f64)
        };
        // the part of a stage to do now, of `all` items at `speed` times the
        // usual rate, and whether that ends the stage
        let mut turn = |all: usize, speed: usize| {
            let from = self.done;
            self.done = all.min(from + STEP * speed);
            (from..self.done, self.done == all)
        };
        match self.stage {
            _ if self.pattern.is_some() => {}
            Stage::Place => {
                let speed = if self.kind == Kind::Ink { 2 } else { 6 };
                let (part, last) = turn(vertices + w * h, speed);
                let aspect = self.aspect;
                for i in part {
                    let (order, flow) = match i.checked_sub(vertices) {
                        None => {
                            let at = |i: usize, n: usize| i as f64 / n as f64 - 0.5;
                            let (x, y) = (at(i % (gx + 1), gx), at(i / (gx + 1), gy));
                            (self.place)(x * aspect.x, y * aspect.y)
                        }
                        // the mesh starts at the bottom, and the map at the top
                        Some(i) => {
                            let at = |i: usize, n: usize| (i as f64 + 0.5) / n as f64 - 0.5;
                            (self.place)(at(i % w, w) * aspect.x, -at(i / w, h) * aspect.y)
                        }
                    };
                    self.range = [self.range[0].min(order), self.range[1].max(order)];
                    self.order.push(order);
                    if i < vertices && self.look.push != 0.0 {
                        self.flow.push(flow.map(|v| v as f32));
                    }
                }
                if last {
                    (self.stage, self.done) = (Stage::Count, 0);
                }
            }
            Stage::Count => {
                let (part, last) = turn(w * h, 36);
                for v in &self.order[vertices..][part] {
                    self.below[bin(*v).0 + 1] += 1.0;
                }
                if last {
                    for i in 0..BINS {
                        self.below[i + 1] = self.below[i] + self.below[i + 1] / (w * h) as f64;
                    }
                    (self.stage, self.done) = (Stage::Even, 0);
                }
            }
            // Use the whole range, so that the change takes the whole time. Also
            // move each order half way towards changing equal areas in equal
            // times, so that no pattern does most of its work early or late.
            Stage::Even => {
                let (part, last) = turn(vertices + w * h, 36);
                for v in &mut self.order[part] {
                    let (bin, part) = bin(*v);
                    let even = self.below[bin] + (self.below[bin + 1] - self.below[bin]) * part;
                    *v = 0.5 * ((bin as f64 + part) / BINS as f64 + even);
                }
                if last {
                    (self.stage, self.done) = (Stage::Cells, 0);
                }
            }
            Stage::Cells => {
                let (part, last) = turn(gx * gy, 3);
                // the renderer reads between texels, so count each cell's
                // neighbours too
                let span = |i: usize, g: usize, n: usize| {
                    let from = (i as f64 / g as f64 * n as f64 - 0.5).floor().max(0.0) as usize;
                    let to = ((i + 1) as f64 / g as f64 * n as f64 - 0.5).ceil() as usize;
                    from..to.min(n - 1) + 1
                };
                let (order, map) = self.order.split_at(vertices);
                let corner = |i: usize| order[i / gx * (gx + 1) + i % gx..][..2].iter();
                for i in part {
                    let corners = corner(i).chain(corner(i + gx)).copied();
                    let [mut low, mut high] =
                        corners.fold([f64::MAX, f64::MIN], |[l, h], v| [l.min(v), h.max(v)]);
                    for y in span(gy - 1 - i / gx, gy, h) {
                        for v in &map[y * w..][span(i % gx, gx, w)] {
                            (low, high) = (low.min(*v), high.max(*v));
                        }
                    }
                    self.cells.push([low - SPARE, high + SPARE]);
                }
                if last {
                    let map = self.order.split_off(vertices);
                    self.pattern = Some(Pattern {
                        kind: self.kind,
                        look: self.look,
                        order: std::mem::take(&mut self.order),
                        cells: std::mem::take(&mut self.cells),
                        map: Some(Arc::new(Map {
                            size: self.size,
                            order: map.into_iter().map(|v| v as f32).collect(),
                        })),
                        flow: std::mem::take(&mut self.flow),
                        tint: self.tint,
                    });
                }
            }
        }
        self.pattern.as_ref()
    }
}

/// Bring an effect in after the start and take it away before the end.
fn fade(progress: f64) -> f64 {
    smooth(progress / 0.15) * smooth((1.0 - progress) / 0.15)
}

/// Where the mesh's vertices are, from the centre of the screen: -0.5 to 0.5
/// on the longer side, with y upwards.
fn vertices([gx, gy]: [usize; 2], aspect: Aspect) -> impl Iterator<Item = (f64, f64)> {
    let at = |i: usize, n: usize| i as f64 / n as f64 - 0.5;
    (0..=gy)
        .flat_map(move |y| (0..=gx).map(move |x| (x, y)))
        .map(move |(x, y)| (at(x, gx) * aspect.x, at(y, gy) * aspect.y))
}

/// The shape of one of the patterns that MilkDrop lacks. Its order may have
/// any range.
fn shape(kind: Kind, rng: &mut Globals, aspect: Aspect) -> (Look, Box<dyn Fn(f64, f64) -> Place>) {
    let far = 0.5 * aspect.x.hypot(aspect.y);
    // `hypot` is slower, and these numbers are far from too large for this
    let length = |x: f64, y: f64| (x * x + y * y).sqrt();
    let polar = move |x: f64, y: f64| (length(x, y) / far, direction(x, y));
    let either = |rng: &mut Globals| if rng.random() < 0.5 { -1.0 } else { 1.0 };
    let whole =
        |rng: &mut Globals, from: f64, to: f64| (from + rng.random() * (to - from + 1.0)).floor();
    let spot = |rng: &mut Globals| {
        [
            (rng.random() - 0.5) * aspect.x,
            (rng.random() - 0.5) * aspect.y,
        ]
    };
    let seed = (rng.random() * 1e9) as u64;
    let still = [0.0; 2];
    match kind {
        Kind::Spiral => {
            let (arms, turn, phase) = (whole(rng, 2.0, 3.0), either(rng), rng.random());
            let wind = turn * (1.2 + 1.3 * rng.random());
            let look = Look {
                band: 0.05,
                edge: 0.6,
                twist: turn * 0.012,
                ..Default::default()
            };
            let place = move |x, y| {
                let (r, a) = polar(x, y);
                let arm = fract(arms * a + wind * r + phase);
                (-0.45 * r - 0.55 * arm, still)
            };
            (look, Box::new(place))
        }
        Kind::Clock => {
            let hands = if rng.random() < 0.6 { 1.0 } else { 2.0 };
            let (turn, phase) = (either(rng), rng.random());
            let look = Look {
                band: 0.04,
                edge: 1.0,
                ..Default::default()
            };
            (
                look,
                Box::new(move |x, y| (-fract(hands * (turn * polar(x, y).1 + phase)), still)),
            )
        }
        Kind::Flower => {
            let (petals, phase, inwards) = (whole(rng, 5.0, 8.0), rng.random(), rng.random() < 0.4);
            let curl = either(rng) * 0.08;
            let look = Look {
                band: 0.05,
                edge: 1.0,
                ..Default::default()
            };
            let place = move |x, y| {
                let (r, a) = polar(x, y);
                let petal = 1.0 + 0.3 * (TAU * (petals * (a + curl * r) + phase)).cos();
                (if inwards { r / petal } else { -r / petal }, still)
            };
            (look, Box::new(place))
        }
        Kind::Honeycomb => {
            let (size, from) = (0.08 + 0.05 * rng.random(), spot(rng));
            let look = Look {
                band: 0.05,
                edge: 0.6,
                ..Default::default()
            };
            let place = move |x: f64, y: f64| {
                // hexagons sit on two grids of rectangles, one a half step along
                let (qx, qy) = (x / size, y / size);
                let (wide, tall) = (1.0, 3f64.sqrt());
                let nearest = |shift: f64| {
                    let cx = ((qx - shift * wide) / wide + 0.5).floor() * wide + shift * wide;
                    let cy = ((qy - shift * tall) / tall + 0.5).floor() * tall + shift * tall;
                    (cx, cy, (qx - cx).powi(2) + (qy - cy).powi(2))
                };
                let (a, b) = (nearest(0.0), nearest(0.5));
                let (cx, cy, _) = if a.2 < b.2 { a } else { b };
                let (lx, ly) = ((qx - cx).abs(), (qy - cy).abs());
                let inside = 1.0 - 2.0 * lx.max(0.5 * lx + 0.5 * tall * ly);
                let away = length(cx * size - from[0], cy * size - from[1]) / (2.0 * far);
                let own = hash(
                    (cx * 2.0 + 0.5).floor() as i64,
                    (cy + 0.5).floor() as i64,
                    seed,
                );
                (0.3 * inside - 0.62 * away - 0.08 * own, still)
            };
            (look, Box::new(place))
        }
        Kind::Blinds => {
            let (sin, cos) = (rng.random() * TAU).sin_cos();
            let slats = whole(rng, 6.0, 9.0);
            let look = Look {
                band: 0.08,
                ..Default::default()
            };
            let place = move |x: f64, y: f64| {
                let across = (x * cos + y * sin) / (2.0 * far) + 0.5;
                let along = (y * cos - x * sin) / (2.0 * far) + 0.5;
                (-0.7 * fract(across * slats) - 0.3 * along, still)
            };
            (look, Box::new(place))
        }
        Kind::Raindrops => {
            let drops: Vec<_> = (0..whole(rng, 4.0, 6.0) as usize)
                .map(|i| (spot(rng), if i == 0 { 0.0 } else { 0.5 * rng.random() }))
                .collect();
            let look = Look {
                band: 0.06,
                edge: 0.8,
                push: 0.004,
                ..Default::default()
            };
            let place = move |x: f64, y: f64| {
                let (mut first, mut out) = (f64::MAX, still);
                for ([cx, cy], wait) in &drops {
                    let d = length(x - cx, y - cy);
                    if wait + d / (1.4 * far) < first {
                        first = wait + d / (1.4 * far);
                        out = [(x - cx) / d.max(1e-9), (y - cy) / d.max(1e-9)];
                    }
                }
                (-first, out)
            };
            (look, Box::new(place))
        }
        Kind::Ink => {
            let blots: Vec<_> = (0..whole(rng, 2.0, 3.0) as usize)
                .map(|_| spot(rng))
                .collect();
            let look = Look {
                band: 0.035,
                ..Default::default()
            };
            let place = move |x: f64, y: f64| {
                let away = blots.iter().map(|[cx, cy]| length(x - cx, y - cy));
                let nearest = away.fold(f64::MAX, f64::min) / far;
                // veins, where the noise crosses its middle
                let veins = (2.0 * noise(x * 9.0, y * 9.0, seed + 9, 3, 0.6) - 1.0).abs();
                let rough = 0.5 * noise(x * 4.0, y * 4.0, seed, 5, 0.72) - 0.1 * veins.sqrt();
                (rough - 0.45 * nearest, still)
            };
            (look, Box::new(place))
        }
        Kind::Melt => {
            let columns = whole(rng, 50.0, 80.0);
            let half = (columns * 0.5 * aspect.x).ceil() as i64 + 1;
            let waits: Vec<f64> = (-half..=half)
                .map(|c| 0.7 * noise(c as f64 * 0.13, 0.0, seed, 2, 0.5) + 0.3 * hash(c, 7, seed))
                .collect();
            let look = Look {
                band: 0.05,
                push: 0.005,
                ..Default::default()
            };
            let place = move |x: f64, y: f64| {
                let column = ((x * columns).floor() as i64 + half).clamp(0, 2 * half) as usize;
                (
                    0.6 * (y / aspect.y + 0.5) - 0.4 * waits[column],
                    [0.0, -1.0],
                )
            };
            (look, Box::new(place))
        }
        Kind::Zoom => {
            let look = Look {
                band: 0.35,
                zoom: 0.03,
                ..Default::default()
            };
            (look, Box::new(move |x, y| (-length(x, y), still)))
        }
        Kind::Fans => {
            let (blades, turn, phase) = (whole(rng, 3.0, 6.0), either(rng), rng.random());
            let look = Look {
                band: 0.08,
                edge: 0.5,
                twist: turn * 0.015,
                ..Default::default()
            };
            let place = move |x, y| {
                let (r, a) = polar(x, y);
                let fold = (2.0 * fract(blades * a + phase) - 1.0).abs();
                (-0.8 * fold - 0.2 * r, still)
            };
            (look, Box::new(place))
        }
        _ => {
            let rings = whole(rng, 4.0, 6.0);
            let look = Look {
                band: 0.06,
                edge: 0.8,
                push: 0.004,
                beat: 0.8,
                ..Default::default()
            };
            let place = move |x: f64, y: f64| {
                let d = length(x, y).max(1e-9);
                let r = d / far;
                (-0.6 * r - 0.4 * fract(r * rings), [x / d, y / d])
            };
            (look, Box::new(place))
        }
    }
}

/// Cloud-like heights from 0 to 1, by moving midpoints at random.
fn plasma(rng: &mut Globals, [gx, gy]: [usize; 2], aspect: Aspect) -> Vec<f64> {
    let mut p = Plasma {
        rng,
        row: gx + 1,
        aspect,
        heights: vec![0.0; (gx + 1) * (gy + 1)],
    };
    for (x, y) in [(0, 0), (gx, 0), (0, gy), (gx, gy)] {
        p.heights[y * (gx + 1) + x] = p.rng.random();
    }
    p.divide([0, gx], [0, gy], 0.25);
    let min = p.heights.iter().copied().fold(f64::MAX, f64::min);
    let max = p.heights.iter().copied().fold(f64::MIN, f64::max);
    let scale = 1.0 / (max - min).max(1e-9);
    p.heights.iter().map(|h| (h - min) * scale).collect()
}

struct Plasma<'a> {
    rng: &'a mut Globals,
    row: usize,
    aspect: Aspect,
    heights: Vec<f64>,
}

impl Plasma<'_> {
    fn get(&self, x: usize, y: usize) -> f64 {
        self.heights[y * self.row + x]
    }
    fn set(&mut self, x: usize, y: usize, near: f64, shift: f64) {
        self.heights[y * self.row + x] = near + (self.rng.random() * 2.0 - 1.0) * shift;
    }

    fn divide(&mut self, [x0, x1]: [usize; 2], [y0, y1]: [usize; 2], shift: f64) {
        let (mx, my) = ((x0 + x1) / 2, (y0 + y1) / 2);
        let (tall, wide) = (y1 - y0 >= 2, x1 - x0 >= 2);
        // neighbours share edges, so only the first of them sets the near ones
        if tall {
            for x in [x0, x1] {
                if x == x1 || x0 == 0 {
                    let near = 0.5 * (self.get(x, y0) + self.get(x, y1));
                    self.set(x, my, near, shift * self.aspect.y);
                }
            }
        }
        if wide {
            for y in [y0, y1] {
                if y == y1 || y0 == 0 {
                    let near = 0.5 * (self.get(x0, y) + self.get(x1, y));
                    self.set(mx, y, near, shift * self.aspect.x);
                }
            }
        }
        if tall && wide {
            let sides = [(x0, my), (x1, my), (mx, y0), (mx, y1)];
            let near = sides.iter().map(|&(x, y)| self.get(x, y)).sum::<f64>() / 4.0;
            self.set(mx, my, near, shift);
        }
        // MilkDrop stops as soon as one side is a single cell, which leaves
        // vertices unset on grids whose sides divide unevenly
        if tall || wide {
            let xs = if wide {
                vec![[x0, mx], [mx, x1]]
            } else {
                vec![[x0, x1]]
            };
            let ys = if tall {
                vec![[y0, my], [my, y1]]
            } else {
                vec![[y0, y1]]
            };
            for y in &ys {
                for x in &xs {
                    self.divide(*x, *y, shift * 0.5);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREENS: [[f64; 2]; 3] = [[1600.0, 900.0], [360.0, 640.0], [500.0, 500.0]];

    #[test]
    fn every_pattern_starts_with_the_old_preset_and_ends_with_the_new() {
        let mut rng = Globals::new(3);
        for kind in Kind::ALL {
            for grid in [[48, 36], [1, 1], [7, 50], [144, 108]] {
                for i in 0..6 {
                    let [w, h] = SCREENS[i % 3];
                    let aspect = Aspect::new(w, h);
                    let p = Pattern::new(kind, &mut rng, grid, aspect);
                    assert_eq!(p.order.len(), (grid[0] + 1) * (grid[1] + 1));
                    assert!(p.at(0.0).all(|v| v < 1e-6), "{kind:?}");
                    assert!(p.at(1.0).all(|v| v > 1.0 - 1e-6), "{kind:?}");
                    assert!(p.layers(0.0).all(|l| l & 1 != 0), "{kind:?}");
                    assert!(p.layers(1.0).all(|l| l & 2 != 0), "{kind:?}");
                    let sum = |t: f64| p.at(t).sum::<f32>();
                    let steps = (1..=20).map(|i| i as f64 / 20.0);
                    assert!(steps.clone().all(|t| sum(t) >= sum(t - 0.05)), "{kind:?}");
                    // nothing extra at either end, or the picture would jump
                    for t in [0.0, 1.0] {
                        let mut mesh = vec![[0.0, 0.0, 0.3, 0.6]; p.order.len()];
                        p.stir(t, 1.0, &mut mesh, aspect);
                        assert!(mesh.iter().all(|v| *v == [0.0, 0.0, 0.3, 0.6]), "{kind:?}");
                        assert!(p.mask(t).is_none_or(|m| m.edge[3] == 0.0));
                    }
                    let Some(mask) = p.mask(0.5) else {
                        assert!(Kind::CLASSIC.contains(&kind));
                        continue;
                    };
                    let whole = |v: &f32| (0.0..=1.0).contains(v);
                    assert!(mask.map.order.iter().all(whole), "{kind:?}");
                    assert_eq!(mask.map.order.len(), mask.map.size[0] * mask.map.size[1]);
                    // each texel changes later than the ones with more order
                    let mix = |t: f64| -> Vec<f32> {
                        let m = p.mask(t).unwrap();
                        let at = |v: &f32| (v * m.scale + m.offset).clamp(0.0, 1.0);
                        m.map.order.iter().map(at).collect()
                    };
                    let all = steps.map(|t| mix(t).iter().sum()).collect::<Vec<f32>>();
                    assert!(all.windows(2).all(|w| w[0] <= w[1]), "{kind:?}");
                    assert!(mix(0.0).iter().all(|v| *v < 1e-5), "{kind:?}");
                    assert!(mix(1.0).iter().all(|v| *v > 1.0 - 1e-5), "{kind:?}");
                }
            }
        }
    }

    #[test]
    fn the_change_is_spread_over_the_whole_time() {
        // no step of a twentieth of the time may change over a third of the screen
        let mut rng = Globals::new(11);
        for kind in Kind::ALL {
            for i in 0..12 {
                let [w, h] = SCREENS[i % 3];
                let p = Pattern::new(kind, &mut rng, [144, 108], Aspect::new(w, h));
                let share = |t: f64| p.at(t).sum::<f32>() / p.order.len() as f32;
                for step in 0..20 {
                    let t = step as f64 / 20.0;
                    let change = share(t + 0.05) - share(t);
                    assert!(change < 0.34, "{kind:?} changes {change} at {t}");
                }
            }
        }
    }

    #[test]
    fn cells_know_which_presets_show_in_them() {
        let mut rng = Globals::new(5);
        for kind in Kind::ALL {
            let p = Pattern::new(kind, &mut rng, [12, 9], Aspect::new(640.0, 480.0));
            for t in [0.1, 0.35, 0.6, 0.9] {
                let mix: Vec<f32> = p.at(t).collect();
                for (i, layers) in p.layers(t).enumerate() {
                    let a = i / 12 * 13 + i % 12;
                    for v in [a, a + 1, a + 13, a + 14].map(|i| mix[i]) {
                        assert!(v == 0.0 || layers & 2 != 0, "{kind:?}");
                        assert!(v == 1.0 || layers & 1 != 0, "{kind:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn classic_mode_only_uses_the_patterns_of_milkdrop() {
        let mut rng = Globals::new(9);
        let mut seen = Vec::new();
        for _ in 0..200 {
            let kind = Kind::random(&mut rng, false, seen.last().copied());
            assert!(Kind::CLASSIC.contains(&kind));
            seen.push(kind);
        }
        assert!(Kind::CLASSIC.iter().all(|k| seen.contains(k)));
        // it may repeat itself, as MilkDrop does
        assert!(seen.windows(2).any(|w| w[0] == w[1]));
    }

    #[test]
    fn enhanced_mode_uses_every_pattern_and_never_one_twice_running() {
        let mut rng = Globals::new(9);
        let mut seen = vec![Kind::random(&mut rng, true, None)];
        for _ in 0..400 {
            seen.push(Kind::random(&mut rng, true, seen.last().copied()));
        }
        assert!(Kind::ALL.iter().all(|k| seen.contains(k)));
        assert!(seen.windows(2).all(|w| w[0] != w[1]));
        assert_eq!(Kind::named("honeycomb"), Some(Kind::Honeycomb));
        assert_eq!(Kind::named("none"), None);
    }

    #[test]
    fn only_the_beat_pattern_follows_the_bass() {
        let mut rng = Globals::new(2);
        for kind in Kind::ALL {
            let p = Pattern::new(kind, &mut rng, [8, 6], Aspect::new(4.0, 3.0));
            assert_eq!(p.pace(1.0), 1.0);
            // a sound that is not a number must not end the change
            assert_eq!((p.pace(f64::NAN), p.pace(f64::INFINITY)), (1.0, 1.0));
            assert_eq!(p.pace(1.5) > 1.0, kind == Kind::Pulse);
            // it always ends, however quiet or loud the music is
            assert!(p.pace(0.0) >= 0.7 && p.pace(50.0) <= 2.5);
        }
    }

    #[test]
    fn plasma_has_no_unset_vertices() {
        let heights = plasma(&mut Globals::new(5), [48, 36], Aspect::new(1.0, 1.0));
        // neighbours are never far apart, as a forgotten vertex would be
        for y in 0..=36 {
            for w in heights[y * 49..][..49].windows(2) {
                assert!((w[0] - w[1]).abs() < 0.4, "{w:?}");
            }
        }
    }
}
