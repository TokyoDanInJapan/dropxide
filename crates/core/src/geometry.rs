//! Builds the triangles and lines that make up a frame.
//!
//! MilkDrop draws its waves, shapes and borders with y pointing *down* the
//! screen, so [`Point`] does too. Only [`Point::vertex`] converts to WebGPU's
//! clip space, where y points up. Texture coordinates have v = 0 at the top.

use crate::audio::{Sound, WAVE_SAMPLES};
use crate::ribbon;
use std::f64::consts::{FRAC_PI_4, TAU};
use std::ops::Range;

/// Waveform samples MilkDrop draws, out of the 576 it captures.
pub const NUM_WAVE: usize = 480;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vertex {
    pub pos: [f32; 2],
    pub uv: [f32; 2],
    pub rgba: [f32; 4],
    /// Half the width of a [`Kind::Smooth`] line, in pixels.
    pub radius: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Triangles in the vertex colour.
    Fill,
    /// Triangles showing the previous frame, tinted by the vertex colour.
    Textured,
    /// One-pixel lines, two vertices each.
    Lines,
    /// Triangles that make soft-edged lines and dots. `uv` holds the distance
    /// from the middle, in pixels.
    Smooth,
}

/// One draw call over a range of [`Batch::vertices`].
#[derive(Clone, Debug, PartialEq)]
pub struct Draw {
    pub kind: Kind,
    pub additive: bool,
    pub range: Range<u32>,
}

/// An ordered list of draws sharing one vertex buffer.
#[derive(Default)]
pub struct Batch {
    pub vertices: Vec<Vertex>,
    pub draws: Vec<Draw>,
    /// Draw lines and dots with soft edges and a width that suits the screen.
    pub smooth: bool,
}

/// Pixel nudges for the four passes of a thick line.
const NUDGES: [(f64, f64); 4] = [(0., 0.), (1., 0.), (1., 1.), (0., 1.)];

/// A point with a colour, before it becomes vertices.
#[derive(Clone, Copy, Default)]
pub struct Point {
    pub x: f64,
    pub y: f64,
    pub rgba: [f64; 4],
}

impl Point {
    /// `y` runs down the screen here. MilkDrop's projection turns it over, so
    /// that in presets `y` is 0 at the bottom for shapes and waves.
    fn place(&self, dx: f64, dy: f64) -> [f32; 2] {
        [(self.x + dx) as f32, -(self.y + dy) as f32]
    }
    pub(crate) fn vertex(&self, dx: f64, dy: f64) -> Vertex {
        Vertex {
            pos: self.place(dx, dy),
            uv: [0.0; 2],
            rgba: colour(self.rgba),
            radius: 0.0,
        }
    }
}

/// Convert to MilkDrop's 8-bit vertex colours. Values outside 0..1 wrap round
/// instead of clamping, which some presets use for colour cycling.
fn colour(c: [f64; 4]) -> [f32; 4] {
    c.map(|v| ((v * 255.0) as i64 & 0xFF) as f32 / 255.0)
}

impl Batch {
    pub fn clear(&mut self) {
        self.vertices.clear();
        self.draws.clear();
    }

    /// Record a draw of everything added since `start`, joining it to the
    /// previous draw when the state matches.
    pub(crate) fn finish(&mut self, kind: Kind, additive: bool, start: usize) {
        let range = start as u32..self.vertices.len() as u32;
        if range.is_empty() {
            return;
        }
        match self.draws.last_mut() {
            Some(d) if d.kind == kind && d.additive == additive && d.range.end == range.start => {
                d.range.end = range.end
            }
            _ => self.draws.push(Draw {
                kind,
                additive,
                range,
            }),
        }
    }

    /// Draw a connected line.
    fn strip(&mut self, pts: &[Point], additive: bool, thick: bool, size: [f64; 2]) {
        if self.smooth {
            return ribbon::lines(self, [pts], additive, thick, size);
        }
        let start = self.vertices.len();
        for (dx, dy) in &NUDGES[..if thick { 4 } else { 1 }] {
            let (dx, dy) = (dx * 2.0 / size[0], dy * 2.0 / size[1]);
            let mut pts = pts.iter().map(|p| p.vertex(dx, dy));
            let Some(mut from) = pts.next() else {
                continue;
            };
            for to in pts {
                self.vertices.extend([from, to]);
                from = to;
            }
        }
        self.finish(Kind::Lines, additive, start);
    }

    /// Draw square dots `px` pixels wide.
    fn dots(&mut self, pts: &[Point], additive: bool, px: f64, size: [f64; 2]) {
        if self.smooth {
            return ribbon::dots(self, pts, additive, px, size);
        }
        let start = self.vertices.len();
        let (w, h) = (px / size[0], px / size[1]);
        for p in pts {
            let [a, b, c, d] =
                [(-w, -h), (w, -h), (w, h), (-w, h)].map(|(dx, dy)| p.vertex(dx, dy));
            self.vertices.extend([a, b, c, a, c, d]);
        }
        self.finish(Kind::Fill, additive, start);
    }

    /// Outer or inner border: a square ring between two clip-space radii.
    pub fn border(&mut self, inner: f64, outer: f64, rgba: [f64; 4]) {
        if !(rgba[3] > 0.001) {
            return;
        }
        let start = self.vertices.len();
        let p = |x, y| Point { x, y, rgba }.vertex(0.0, 0.0);
        let (mut i, mut o) = ((inner, inner), (outer, outer));
        for _ in 0..4 {
            let quad = [p(i.0, i.1), p(o.0, o.1), p(o.1, -o.0), p(i.1, -i.0)];
            self.vertices
                .extend([0, 1, 2, 0, 2, 3].map(|n: usize| quad[n]));
            i = (-i.1, i.0);
            o = (-o.1, o.0);
        }
        self.finish(Kind::Fill, false, start);
    }

    /// The small dark diamond of `darken_center`.
    pub fn darken_centre(&mut self, aspect_y: f64) {
        let start = self.vertices.len();
        let p = |x: f64, y, a| {
            let rgba = [0.0, 0.0, 0.0, a];
            Point { x, y, rgba }.vertex(0.0, 0.0)
        };
        let (w, h) = (0.05 * aspect_y, 0.05);
        let tips = [p(-w, 0., 0.), p(0., -h, 0.), p(w, 0., 0.), p(0., h, 0.)];
        for i in 0..4 {
            self.vertices
                .extend([p(0., 0., 3.0 / 32.0), tips[i], tips[(i + 1) % 4]]);
        }
        self.finish(Kind::Fill, false, start);
    }
}

/// Aspect correction: the shorter side is scaled below 1.
#[derive(Clone, Copy, Debug)]
pub struct Aspect {
    pub x: f64,
    pub y: f64,
}

impl Aspect {
    pub fn new(w: f64, h: f64) -> Self {
        Self {
            x: (w / h).min(1.0),
            y: (h / w).min(1.0),
        }
    }
}

/// Motion parameters of one mesh vertex.
#[derive(Clone, Copy, Debug)]
pub struct Motion {
    pub zoom: f64,
    pub zoomexp: f64,
    pub rot: f64,
    pub warp: f64,
    pub cx: f64,
    pub cy: f64,
    pub dx: f64,
    pub dy: f64,
    pub sx: f64,
    pub sy: f64,
}

/// The slowly drifting state behind the `warp` effect.
pub struct WarpField {
    time: f64,
    inv_scale: f64,
    f: [f64; 4],
}

impl WarpField {
    /// `time` is in seconds, already multiplied by the animation speed.
    pub fn new(time: f64, scale: f64) -> Self {
        let f = [
            (11.68, 4.0, 1.413, 10.0),
            (8.77, 3.0, 1.113, 7.0),
            (10.54, 3.0, 1.233, 3.0),
            (11.49, 4.0, 0.933, 5.0),
        ]
        .map(|(base, amp, freq, phase): (f64, f64, f64, f64)| {
            base + amp * (time * freq + phase).cos()
        });
        let inv_scale = if scale == 0.0 { 1.0 } else { 1.0 / scale };
        Self { time, inv_scale, f }
    }

    /// Where in the previous frame the vertex at clip position (`nx`, `ny`)
    /// samples.
    ///
    /// MilkDrop also adds half a texel here. That cancelled Direct3D 9's
    /// half-pixel raster offset, which WebGPU does not have: adding it would
    /// make a still image drift and blur.
    pub fn uv(&self, nx: f64, ny: f64, rad: f64, m: &Motion, a: Aspect) -> [f64; 2] {
        let zoom = 1.0 / m.zoom.powf(m.zoomexp.powf(rad * 2.0 - 1.0));
        let mut u = nx * a.x * 0.5 * zoom + 0.5;
        let mut v = -ny * a.y * 0.5 * zoom + 0.5;
        u = (u - m.cx) / m.sx + m.cx;
        v = (v - m.cy) / m.sy + m.cy;

        let (w, s, t, f) = (m.warp * 0.0035, self.inv_scale, self.time, self.f);
        u += w * (t * 0.333 + s * (nx * f[0] - ny * f[3])).sin();
        v += w * (t * 0.375 - s * (nx * f[2] + ny * f[1])).cos();
        u += w * (t * 0.753 - s * (nx * f[1] - ny * f[2])).cos();
        v += w * (t * 0.825 + s * (nx * f[0] + ny * f[3])).sin();

        let (sin, cos) = m.rot.sin_cos();
        let (du, dv) = (u - m.cx, v - m.cy);
        u = du * cos - dv * sin + m.cx - m.dx;
        v = du * sin + dv * cos + m.cy - m.dy;
        [(u - 0.5) / a.x + 0.5, (v - 0.5) / a.y + 0.5]
    }
}

/// Mesh vertex `[x, y, u, v]`, in rows from the bottom of the screen.
pub type MeshVertex = [f32; 4];

pub struct MotionVectors {
    pub count: [f64; 2],
    pub offset: [f64; 2],
    pub length: f64,
    pub rgba: [f64; 4],
}

impl MotionVectors {
    /// Draw a grid of lines, each pointing to where that spot came from in the
    /// last frame's `mesh`.
    pub fn draw(&self, out: &mut Batch, mesh: &[MeshVertex], grid: [usize; 2], size: [f64; 2]) {
        if !(self.rgba[3] >= 0.001) {
            return;
        }
        let mut arrows = Vec::new();
        let axis = |v: f64, max: f64| {
            let n = v.floor();
            if n > max {
                (max, 0.0)
            } else {
                (n, v - n)
            }
        };
        let (nx, fx) = axis(self.count[0], 64.0);
        let (ny, fy) = axis(self.count[1], 48.0);
        let min_len = 1.0 / size[0];
        let inside = |v: f64| v > 0.0001 && v < 0.9999;
        for j in 0..ny.max(0.0) as usize {
            let y = (j as f64 + 0.25) / (ny + fy - 0.75) - self.offset[1];
            for i in 0..nx.max(0.0) as usize {
                let x = (i as f64 + 0.25) / (nx + fx - 0.75) + self.offset[0];
                if !inside(x) || !inside(y) {
                    continue;
                }
                let [sx, sy] = source_of(x, y, mesh, grid);
                let (mut dx, mut dy) = ((sx - x) * self.length, (sy - y) * self.length);
                let len = dx.hypot(dy);
                if len <= 1e-8 {
                    (dx, dy) = (min_len, min_len);
                } else if len <= min_len {
                    (dx, dy) = (dx * min_len / len, dy * min_len / len);
                }
                arrows.push([(x, y), (x + dx, y + dy)].map(|(x, y)| Point {
                    x: x * 2.0 - 1.0,
                    y: y * 2.0 - 1.0,
                    rgba: self.rgba,
                }));
            }
        }
        if out.smooth {
            return ribbon::lines(out, arrows.iter().map(|a| &a[..]), false, false, size);
        }
        let start = out.vertices.len();
        out.vertices
            .extend(arrows.iter().flatten().map(|p| p.vertex(0.0, 0.0)));
        out.finish(Kind::Lines, false, start);
    }
}

/// Interpolate the mesh at (`x`, `y`), both 0..1 with y up.
fn source_of(x: f64, y: f64, mesh: &[MeshVertex], [gx, gy]: [usize; 2]) -> [f64; 2] {
    let (px, py) = (x * gx as f64, y * gy as f64);
    let (x0, y0) = (px as usize, py as usize);
    let (fx, fy) = (px - x0 as f64, py - y0 as f64);
    let at = |c: usize| {
        let m = |i: usize, j: usize| mesh[(y0 + j) * (gx + 1) + x0 + i][c] as f64;
        (m(0, 0) * (1.0 - fx) + m(1, 0) * fx) * (1.0 - fy)
            + (m(0, 1) * (1.0 - fx) + m(1, 1) * fx) * fy
    };
    [at(2), 1.0 - at(3)]
}

/// The built-in waveform's settings, after the per-frame equations.
pub struct Waveform {
    pub mode: f64,
    pub alpha: f64,
    pub mystery: f64,
    pub x: f64,
    pub y: f64,
    pub rgb: [f64; 3],
    pub scale: f64,
    pub smoothing: f64,
    /// Start and end of the volume range alpha follows, if it does.
    pub alpha_by_volume: Option<[f64; 2]>,
    pub brighten: bool,
    pub additive: bool,
    pub dots: bool,
    pub thick: bool,
    pub time: f64,
    /// The mode to change from, and how far the change has gone.
    pub morph: Option<(f64, f64)>,
}

impl Waveform {
    pub fn draw(&self, out: &mut Batch, sound: &Sound, aspect: Aspect, size: [f64; 2]) {
        let mode = |m: f64| m.floor().rem_euclid(8.0) as u8;
        let (mut lines, mut alpha) = self.build(mode(self.mode), sound, aspect, size[0]);
        if let Some((from, mix)) = self.morph.filter(|m| mode(m.0) != mode(self.mode)) {
            let (old, old_alpha) = self.build(mode(from), sound, aspect, size[0]);
            lines = morph(lines, old, mix);
            alpha = alpha * mix + old_alpha * (1.0 - mix);
        }
        if !(alpha >= 0.004) {
            return;
        }
        let mut rgb = self.rgb.map(|c| c.clamp(0.0, 1.0));
        let max = rgb.iter().fold(0.0f64, |a, b| a.max(*b));
        if self.brighten && max > 0.01 {
            rgb = rgb.map(|c| c / max);
        }
        let rgba = [rgb[0], rgb[1], rgb[2], alpha];
        for line in lines.iter().filter(|l| l.len() > 1) {
            let pts: Vec<_> = line.iter().map(|&[x, y]| Point { x, y, rgba }).collect();
            let pts = smooth(&pts);
            let thick = (self.thick || self.dots) && size[0] >= 512.0;
            if self.dots {
                out.dots(&pts, self.additive, 1.0 + thick as u8 as f64, size);
            } else {
                out.strip(&pts, self.additive, thick, size);
            }
        }
    }

    /// The line or lines of a mode, and the final alpha.
    fn build(&self, mode: u8, sound: &Sound, a: Aspect, tex_w: f64) -> (Vec<Line>, f64) {
        let samples = |c: usize| {
            let mut out = [0.0f64; WAVE_SAMPLES];
            let mut prev = sound.wave[c][0] as f64 * self.scale;
            for (o, w) in out.iter_mut().zip(&sound.wave[c]) {
                prev = *w as f64 * self.scale * (1.0 - self.smoothing) + prev * self.smoothing;
                *o = prev;
            }
            out
        };
        let (l, r) = (samples(0), samples(1));

        let mut mystery = self.mystery;
        if matches!(mode, 0 | 1 | 4) && !(-1.0..=1.0).contains(&mystery) {
            mystery = (mystery * 0.5 + 0.5).rem_euclid(1.0) * 2.0 - 1.0;
        }
        let (px, py) = (self.x * 2.0 - 1.0, self.y * 2.0 - 1.0);
        let bucket = |v: [f64; 4]| {
            v[match tex_w {
                w if w <= 384.0 => 0,
                w if w <= 768.0 => 1,
                w if w <= 1536.0 => 2,
                _ => 3,
            }]
        };
        let mut alpha = match mode {
            1 => self.alpha * 1.25,
            2 | 5 => self.alpha * bucket([0.07, 0.09, 0.11, 0.13]),
            3 => bucket([0.075, 0.15, 0.22, 0.33]) * 1.3 * sound.raw_treb.powi(2),
            _ => self.alpha,
        };
        if let Some([start, end]) = self.alpha_by_volume {
            let vol = sound.now.iter().sum::<f64>() / 3.0;
            let range = if end == start { 1e-6 } else { end - start };
            alpha *= (vol - start) / range;
        }
        let alpha = alpha.max(0.0).min(1.0);

        let polar = |rad: f64, ang: f64| [rad * ang.cos() * a.y + px, rad * ang.sin() * a.x + py];
        let half = NUM_WAVE / 2;
        let capped = |n: usize| n.min((tex_w / 3.0) as usize).max(2);
        let mut lines = match mode {
            0 => {
                let off = (NUM_WAVE - half) / 2;
                let radius = |i: usize| 0.5 + 0.4 * r[i] + mystery;
                let mut line: Vec<_> = (0..half)
                    .map(|i| {
                        let mut rad = radius(i + off);
                        // blend the ends together so the circle closes
                        let t = i as f64 / (half as f64 * 0.1);
                        if t < 1.0 {
                            let mix = 0.5 - 0.5 * (t * 3.1416).cos();
                            rad = radius(i + half + off) * (1.0 - mix) + rad * mix;
                        }
                        polar(rad, i as f64 / (half - 1) as f64 * 6.28 + self.time * 0.2)
                    })
                    .collect();
                line.push(line[0]);
                vec![line]
            }
            1 => vec![(0..half)
                .map(|i| {
                    polar(
                        0.53 + 0.43 * r[i] + mystery,
                        l[i + 32] * 1.57 + self.time * 2.3,
                    )
                })
                .collect()],
            2 | 3 => vec![(0..NUM_WAVE)
                .map(|i| [r[i] * a.y + px, l[i + 32] * a.x + py])
                .collect()],
            4 => {
                let n = capped(NUM_WAVE);
                let off = (NUM_WAVE - n) / 2;
                let w1 = 0.45 + 0.5 * (mystery * 0.5 + 0.5);
                let mut line: Vec<[f64; 2]> = Vec::with_capacity(n);
                for i in 0..n {
                    let x = -1.0 + 2.0 * i as f64 / n as f64 + px + r[i + 25 + off] * 0.44;
                    let mut p = [x, l[i + off] * 0.47 + py];
                    if i > 1 {
                        for c in 0..2 {
                            p[c] = p[c] * (1.0 - w1) + w1 * (line[i - 1][c] * 2.0 - line[i - 2][c]);
                        }
                    }
                    line.push(p);
                }
                vec![line]
            }
            5 => {
                let (sin, cos) = (self.time * 0.3).sin_cos();
                vec![(0..NUM_WAVE)
                    .map(|i| {
                        let x = r[i] * l[i + 32] + l[i] * r[i + 32];
                        let y = r[i] * r[i] - l[i + 32] * l[i + 32];
                        [
                            (x * cos - y * sin) * a.y + px,
                            (x * sin + y * cos) * a.x + py,
                        ]
                    })
                    .collect()]
            }
            _ => {
                let n = capped(half);
                let off = (NUM_WAVE - n) / 2;
                let ang = 1.57 * mystery;
                let (nx, ny) = (px * (ang + 1.57).cos(), px * (ang + 1.57).sin());
                let (dx, dy) = (ang.cos() * 3.0, ang.sin() * 3.0);
                let [e0, e1] = clip_line([nx - dx, ny - dy], [nx + dx, ny + dy]);
                let step = [(e1[0] - e0[0]) / n as f64, (e1[1] - e0[1]) / n as f64];
                let normal = step[1].atan2(step[0]) + 1.57;
                let line = |s: &[f64; WAVE_SAMPLES], shift: f64| {
                    (0..n)
                        .map(|i| {
                            let h = 0.25 * s[i + off] + shift;
                            [
                                e0[0] + step[0] * i as f64 + normal.cos() * h,
                                e0[1] + step[1] * i as f64 + normal.sin() * h,
                            ]
                        })
                        .collect()
                };
                if mode == 6 {
                    vec![line(&l, 0.0)]
                } else {
                    let sep = (py * 0.5 + 0.5).powi(2);
                    vec![line(&l, sep), line(&r, -sep)]
                }
            }
        };
        // MilkDrop flips y here, so that wave_y = 1 is the top of the screen
        lines.iter_mut().flatten().for_each(|p| p[1] = -p[1]);
        (lines, alpha)
    }
}

type Line = Vec<[f64; 2]>;

/// Part way from one waveform to another. Only one mode draws two lines, so at
/// most one side has a gap.
fn morph(new: Vec<Line>, old: Vec<Line>, mix: f64) -> Vec<Line> {
    let gap = |lines: &[Line]| (lines.len() > 1).then(|| lines[0].len());
    let (mut split, old_gap) = (gap(&new), gap(&old));
    let (mut new, old) = (new.concat(), old.concat());
    let step = (old.len() - 1) as f64 / new.len() as f64;
    for (i, p) in new.iter_mut().enumerate() {
        let at = i as f64 * step;
        let (k, t) = (at as usize, at.fract());
        let from = if Some(k + 1) == old_gap {
            split = Some(i + 1);
            old[k]
        } else {
            [0, 1].map(|c| old[k][c] * (1.0 - t) + old[k + 1][c] * t)
        };
        *p = [0, 1].map(|c| p[c] * mix + from[c] * (1.0 - mix));
    }
    let second = new.split_off(split.unwrap_or(new.len()));
    vec![new, second]
}

/// Clip a line to a square slightly larger than the screen.
fn clip_line(a: [f64; 2], b: [f64; 2]) -> [[f64; 2]; 2] {
    let mut e = [a, b];
    for i in 0..2 {
        for (axis, limit) in [(0, 1.1), (0, -1.1), (1, 1.1), (1, -1.1f64)] {
            let (p, q) = (e[i], e[1 - i]);
            if p[axis] * limit.signum() > 1.1 {
                let t = (limit - q[axis]) / (p[axis] - q[axis]);
                e[i] = [q[0] + (p[0] - q[0]) * t, q[1] + (p[1] - q[1]) * t];
            }
        }
    }
    e
}

/// MilkDrop's `SmoothWave`: put a curve-fitted point between each pair.
fn smooth(p: &[Point]) -> Vec<Point> {
    let last = p.len() - 1;
    let mut out = Vec::with_capacity(p.len() * 2);
    for i in 0..last {
        let (a, b, c, d) = (p[i.max(1) - 1], p[i], p[i + 1], p[(i + 2).min(last)]);
        let mid = |a: f64, b: f64, c: f64, d: f64| (1.15 * (b + c) - 0.15 * (a + d)) / 2.0;
        out.push(b);
        out.push(Point {
            x: mid(a.x, b.x, c.x, d.x),
            y: mid(a.y, b.y, c.y, d.y),
            rgba: b.rgba,
        });
    }
    out.push(p[last]);
    out
}

/// A custom wave's points, already positioned by its equations.
pub fn custom_wave(
    out: &mut Batch,
    pts: &[Point],
    dots: bool,
    thick: bool,
    additive: bool,
    size: [f64; 2],
) {
    if dots {
        let px = if size[0] >= 1024.0 { 2.0 } else { 1.0 };
        out.dots(pts, additive, px + thick as u8 as f64, size);
    } else if pts.len() > 1 {
        out.strip(&smooth(pts), additive, thick, size);
    }
}

/// The samples a custom wave's per-point code sees as `value1` and `value2`.
pub fn custom_wave_values(
    sound: &Sound,
    spectrum: bool,
    n: usize,
    sep: f64,
    smoothing: f64,
    scale: f64,
) -> [Vec<f64>; 2] {
    let max = if spectrum { 512.0 } else { NUM_WAVE as f64 };
    let mix1 = (smoothing * 0.98).max(0.0).sqrt();
    let mix2 = 1.0 - mix1;
    [-1.0, 1.0].map(|side| {
        let c = (side > 0.0) as usize;
        // MilkDrop's waveform samples span about -128..128
        let (data, unit): (&[f32], f64) = if spectrum {
            (&sound.spectrum[c], 0.15)
        } else {
            (&sound.wave[c], 0.004 * 128.0)
        };
        let (step, off) = if spectrum {
            ((max - sep) / n as f64, 0.0)
        } else {
            (
                1.0,
                ((max - n as f64) / 2.0).trunc() + side * (sep / 2.0).trunc(),
            )
        };
        let at = |j: usize| {
            let i = (j as f64 * step).trunc() + off;
            if i >= 0.0 {
                data.get(i as usize).map_or(0.0, |v| *v as f64)
            } else {
                0.0
            }
        };
        let mut v: Vec<f64> = (0..n).map(at).collect();
        for j in 1..n {
            v[j] = v[j] * mix2 + v[j - 1] * mix1;
        }
        for j in (0..n.saturating_sub(1)).rev() {
            v[j] = v[j] * mix2 + v[j + 1] * mix1;
        }
        v.iter_mut().for_each(|v| *v *= unit * scale);
        v
    })
}

/// One instance of a custom shape, after its equations.
pub struct Shape {
    pub x: f64,
    pub y: f64,
    pub rad: f64,
    pub ang: f64,
    pub tex_ang: f64,
    pub tex_zoom: f64,
    pub sides: f64,
    pub inner: [f64; 4],
    pub outer: [f64; 4],
    pub border: [f64; 4],
    pub additive: bool,
    pub textured: bool,
    pub thick: bool,
}

/// Shapes stop here, just before the 256 MB that WebGPU allows in one buffer. No
/// preset can reach this alone, but two hostile ones could while they change over.
const MOST_VERTICES: usize = 7_000_000;

impl Shape {
    pub fn draw(&self, out: &mut Batch, aspect: Aspect, size: [f64; 2]) {
        if out.vertices.len() > MOST_VERTICES {
            return;
        }
        let sides = self.sides.trunc().max(3.0).min(100.0) as usize;
        let (cx, cy) = (self.x * 2.0 - 1.0, 1.0 - self.y * 2.0);
        let turn = |j: usize, by: f64| (j as f64 / sides as f64 * TAU + by + FRAC_PI_4).sin_cos();
        let filled = self.inner[3] > 0.0 || self.outer[3] > 0.0;
        let bordered = self.border[3] > 0.0;
        if !filled && !bordered {
            return;
        }
        // some presets draw thousands of shapes, so work each corner out once
        let mut rim = [Point::default(); 101];
        let rim = &mut rim[..=sides];
        for (j, p) in rim[..sides].iter_mut().enumerate() {
            let (sin, cos) = turn(j, self.ang);
            p.x = cx + self.rad * cos * aspect.y;
            p.y = cy + self.rad * sin;
        }
        rim[sides] = rim[0];
        if filled {
            let zoom = if self.tex_zoom == 0.0 {
                1.0
            } else {
                self.tex_zoom
            };
            let blank = |rgba| Point { x: cx, y: cy, rgba }.vertex(0.0, 0.0);
            let (mut centre, outer) = (blank(self.inner), blank(self.outer));
            centre.uv = [0.5; 2];
            let edge = |j: usize| {
                let mut v = outer;
                v.pos = rim[j].place(0.0, 0.0);
                if self.textured {
                    let (sin, cos) = turn(j, self.tex_ang);
                    v.uv = [
                        (0.5 + 0.5 * cos / zoom * aspect.y) as f32,
                        (0.5 + 0.5 * sin / zoom) as f32,
                    ];
                }
                v
            };
            let start = out.vertices.len();
            let first = edge(0);
            let mut from = first;
            for j in 1..=sides {
                let to = if j < sides { edge(j) } else { first };
                out.vertices.extend([centre, from, to]);
                from = to;
            }
            let kind = if self.textured {
                Kind::Textured
            } else {
                Kind::Fill
            };
            out.finish(kind, self.additive, start);
        }
        if bordered {
            rim.iter_mut().for_each(|p| p.rgba = self.border);
            out.strip(rim, self.additive, self.thick, size);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STILL: Motion = Motion {
        zoom: 1.0,
        zoomexp: 1.0,
        rot: 0.0,
        warp: 0.0,
        cx: 0.5,
        cy: 0.5,
        dx: 0.0,
        dy: 0.0,
        sx: 1.0,
        sy: 1.0,
    };

    #[test]
    fn a_still_preset_samples_exactly_where_it_draws() {
        let (f, a) = (WarpField::new(3.0, 1.0), Aspect::new(1600.0, 900.0));
        for (x, y) in [(-1.0, -1.0), (0.3, 0.7), (1.0, 1.0)] {
            let [u, v] = f.uv(x, y, 0.5, &STILL, a);
            assert!((u - (x + 1.0) / 2.0).abs() < 1e-12);
            assert!((v - (1.0 - y) / 2.0).abs() < 1e-12);
        }
    }

    #[test]
    fn zooming_in_samples_nearer_the_centre() {
        let m = Motion { zoom: 2.0, ..STILL };
        let uv = WarpField::new(0.0, 1.0).uv(1.0, 1.0, 1.0, &m, Aspect::new(1.0, 1.0));
        assert_eq!(uv, [0.75, 0.25]);
    }

    #[test]
    fn custom_wave_values_use_milkdrop_units() {
        let s = Sound {
            wave: [[0.5; WAVE_SAMPLES]; 2],
            ..Default::default()
        };
        let [l, r] = custom_wave_values(&s, false, 100, 0.0, 0.0, 1.0);
        assert!((l[50] - 0.256).abs() < 1e-9 && l == r);
    }

    #[test]
    fn every_wave_mode_draws_finite_geometry() {
        let sound = Sound {
            wave: crate::audio::test_signal(0.6),
            raw_treb: 1.0,
            ..Default::default()
        };
        for mode in 0..9 {
            for (dots, smooth) in [(false, false), (true, false), (false, true), (true, true)] {
                let mut b = Batch {
                    smooth,
                    ..Default::default()
                };
                let w = Waveform {
                    morph: None,
                    mode: mode as f64,
                    alpha: 1.0,
                    mystery: -1.7,
                    x: 0.4,
                    y: 0.6,
                    rgb: [0.2, 0.4, 0.1],
                    scale: 1.0,
                    smoothing: 0.75,
                    alpha_by_volume: None,
                    brighten: true,
                    additive: false,
                    dots,
                    thick: true,
                    time: 1.0,
                };
                w.draw(&mut b, &sound, Aspect::new(800.0, 600.0), [800.0, 600.0]);
                assert!(b.vertices.len() > 100, "mode {mode}");
                assert!(b
                    .vertices
                    .iter()
                    .all(|v| v.pos.iter().all(|p| p.is_finite())));
                assert_eq!(b.vertices[0].rgba[1], 1.0, "brightened");
            }
        }
    }

    #[test]
    fn draws_merge_only_when_state_matches() {
        let mut b = Batch::default();
        b.border(0.9, 1.0, [1.0; 4]);
        b.border(0.8, 0.9, [1.0; 4]);
        b.border(0.7, 0.8, [0.0; 4]);
        b.darken_centre(1.0);
        assert_eq!(b.draws.len(), 1);
        assert_eq!(b.draws[0].range, 0..60);
    }

    /// A mesh of one square that samples `shift` to the right of each spot.
    fn shifted(shift: f32) -> [MeshVertex; 4] {
        [(0.0, 0.0), (1.0, 0.0), (0.0, 1.0), (1.0, 1.0)]
            .map(|(x, y)| [x * 2.0 - 1.0, y * 2.0 - 1.0, x + shift, 1.0 - y])
    }
    fn vectors(count: f64, alpha: f64, shift: f32, smooth: bool) -> Batch {
        let mut b = Batch {
            smooth,
            ..Default::default()
        };
        let v = MotionVectors {
            count: [count; 2],
            offset: [0.0; 2],
            length: 1.0,
            rgba: [1.0, 1.0, 1.0, alpha],
        };
        v.draw(&mut b, &shifted(shift), [1, 1], [100.0, 100.0]);
        b
    }

    #[test]
    fn motion_vectors_point_to_where_each_spot_came_from() {
        let b = vectors(3.0, 1.0, 0.1, false);
        assert_eq!((b.vertices.len(), b.draws[0].kind), (8, Kind::Lines));
        for line in b.vertices.chunks(2) {
            let [dx, dy] = [0, 1].map(|c| line[1].pos[c] - line[0].pos[c]);
            assert!((dx - 0.2).abs() < 1e-5 && dy.abs() < 1e-5, "{dx} {dy}");
        }
        // a spot that stays still gets a dot about a pixel long
        for shift in [0.0, 0.001] {
            for line in vectors(3.0, 1.0, shift, false).vertices.chunks(2) {
                let dx = line[1].pos[0] - line[0].pos[0];
                assert!((dx - 0.02).abs() < 1e-5, "{dx}");
            }
        }
    }

    #[test]
    fn motion_vectors_keep_to_milkdrops_limits() {
        assert!(vectors(3.0, 0.0, 0.1, false).vertices.is_empty());
        assert!(vectors(0.0, 1.0, 0.1, false).vertices.is_empty());
        // at most 64 by 48, less the row and column on the screen's edge
        let most = vectors(1000.0, 1.0, 0.1, false).vertices.len();
        assert_eq!(most, 63 * 47 * 2);
        assert_eq!(vectors(3.0, 1.0, 0.1, true).draws[0].kind, Kind::Smooth);
    }

    const WAVE: Waveform = Waveform {
        mode: 6.0,
        alpha: 0.8,
        mystery: 0.0,
        x: 0.5,
        y: 0.5,
        rgb: [1.0; 3],
        scale: 1.0,
        smoothing: 0.0,
        alpha_by_volume: None,
        brighten: false,
        additive: false,
        dots: false,
        thick: false,
        time: 0.0,
        morph: None,
    };
    fn wave(w: Waveform, volume: f64) -> Batch {
        let sound = Sound {
            now: [volume; 3],
            ..Default::default()
        };
        let mut b = Batch::default();
        w.draw(&mut b, &sound, Aspect::new(1.0, 1.0), [512.0, 512.0]);
        b
    }

    #[test]
    fn wave_brightness_can_follow_the_volume() {
        let alpha = |range, volume| {
            let w = Waveform {
                alpha_by_volume: Some(range),
                ..WAVE
            };
            wave(w, volume).vertices.first().map(|v| v.rgba[3])
        };
        assert_eq!(alpha([0.5, 1.5], 0.5), None, "too quiet to see");
        assert!((alpha([0.5, 1.5], 1.0).unwrap() - 0.4).abs() < 0.005);
        assert_eq!(alpha([0.5, 1.5], 9.0), Some(1.0));
        assert_eq!(alpha([1.0, 1.0], 2.0), Some(1.0), "a range of no size");
    }

    #[test]
    fn changing_waves_never_joins_two_separate_lines() {
        // mode 7 draws two lines, far apart at this height
        for (from, to) in [(6.0, 7.0), (7.0, 6.0)] {
            for mix in [0.01, 0.5, 0.99] {
                let w = Waveform {
                    mode: to,
                    y: 0.9,
                    morph: Some((from, mix)),
                    ..WAVE
                };
                let b = wave(w, 1.0);
                assert_eq!(b.draws[0].kind, Kind::Lines);
                for line in b.vertices.chunks(2) {
                    let [dx, dy] = [0, 1].map(|c| line[1].pos[c] - line[0].pos[c]);
                    assert!(dx.hypot(dy) < 0.1, "{from} to {to} at {mix}: {dx} {dy}");
                }
            }
        }
    }

    #[test]
    fn custom_waves_draw_dots_or_lines() {
        let pts = [Point::default(); 5];
        let count = |n: usize, dots, thick| {
            let mut b = Batch::default();
            custom_wave(&mut b, &pts[..n], dots, thick, true, [1024.0; 2]);
            assert!(b.draws.iter().all(|d| d.additive));
            b.vertices.len()
        };
        assert_eq!(count(5, true, false), 5 * 6);
        // smoothing adds a point between each pair, which makes 8 segments
        assert_eq!(count(5, false, false), 8 * 2);
        assert_eq!(count(5, false, true), 8 * 2 * 4);
        assert_eq!((count(1, false, false), count(1, true, false)), (0, 6));
    }

    #[test]
    fn shapes_keep_to_milkdrops_limits() {
        let count = |sides, fill, border| {
            let s = Shape {
                x: 0.5,
                y: 0.5,
                rad: 0.1,
                ang: 0.0,
                tex_ang: 0.0,
                tex_zoom: 0.0,
                sides,
                inner: [1.0, 1.0, 1.0, fill],
                outer: [0.0; 4],
                border: [1.0, 1.0, 1.0, border],
                additive: false,
                textured: true,
                thick: false,
            };
            let mut b = Batch::default();
            s.draw(&mut b, Aspect::new(1.0, 1.0), [100.0; 2]);
            let finite = |v: &Vertex| v.uv.iter().chain(&v.pos).all(|n| n.is_finite());
            assert!(b.vertices.iter().all(finite));
            b.vertices.len()
        };
        assert_eq!(count(0.0, 1.0, 0.0), 3 * 3);
        assert_eq!(count(5000.0, 1.0, 0.0), 100 * 3);
        assert_eq!(count(4.0, 0.0, 1.0), 4 * 2);
        assert_eq!(count(4.0, 0.0, 0.0), 0);
    }
}
