//! The values MilkDrop hands to shaders each frame.

use crate::audio::Sound;
use crate::eel::Globals;
use crate::geometry::Aspect;
use crate::hlsl::UNIFORMS;

/// The range each blurred picture stores, and how dark its edges go.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Blur {
    pub min: [f32; 3],
    pub max: [f32; 3],
    pub edge_darken: f32,
}

impl Default for Blur {
    fn default() -> Self {
        Self {
            min: [0.0; 3],
            max: [1.0; 3],
            edge_darken: 0.25,
        }
    }
}

impl Blur {
    /// Each range must fit inside the one before, and span at least 0.1.
    pub fn new(min: [f64; 3], max: [f64; 3], edge_darken: f64) -> Self {
        let mut b = Self {
            min: min.map(|v| v as f32),
            max: max.map(|v| v as f32),
            edge_darken: edge_darken as f32,
        };
        for i in 0..3 {
            if i > 0 {
                b.max[i] = b.max[i].min(b.max[i - 1]);
                b.min[i] = b.min[i].max(b.min[i - 1]);
            }
            if b.max[i].is_nan() || b.min[i].is_nan() {
                (b.min[i], b.max[i]) = (0.0, 1.0);
            }
            if b.max[i] - b.min[i] < 0.1 {
                // MilkDrop makes both ends equal here, then divides by zero
                let middle = (b.min[i] + b.max[i]) * 0.5;
                (b.min[i], b.max[i]) = (middle - 0.05, middle + 0.05);
            }
        }
        b
    }

    /// Scale and bias to turn stored values of level `i` back into colours.
    pub fn unpack(&self, i: usize) -> [f32; 2] {
        [self.max[i] - self.min[i], self.min[i]]
    }
    /// Scale and bias to turn values of level `i - 1` into those of level `i`.
    pub fn pack(&self, i: usize) -> [f32; 2] {
        let [scale, bias] = if i == 0 {
            [1.0, 0.0]
        } else {
            self.unpack(i - 1)
        };
        let [span, min] = self.unpack(i);
        [scale / span, (bias - min) / span]
    }
}

/// Random values that last as long as the preset.
pub struct Random {
    preset: [f32; 4],
    /// Shift, angles and turning speeds of the first 20 rotations.
    rotations: [[[f64; 3]; 3]; 20],
}

impl Random {
    pub fn new(rng: &mut Globals) -> Self {
        Self {
            preset: [(); 4].map(|_| rng.random() as f32),
            rotations: std::array::from_fn(|k| {
                let speed = 0.9 * (k as f64 / 8.0).powf(3.2);
                let mut three =
                    |scale: f64, from: f64| [(); 3].map(|_| (rng.random() + from) * scale);
                [three(2.0, -0.5), three(6.28, 0.0), three(2.0 * speed, -0.5)]
            }),
        }
    }
}

/// Rows of a rotation about x, a shift, then rotations about z and y.
fn rotation(shift: [f64; 3], [x, y, z]: [f64; 3]) -> [[f64; 3]; 4] {
    let turn = |[px, py, pz]: [f64; 3]| {
        let (s, c) = z.sin_cos();
        let (px, py) = (px * c - py * s, px * s + py * c);
        let (s, c) = y.sin_cos();
        [px * c + pz * s, py, pz * c - px * s]
    };
    let (s, c) = x.sin_cos();
    [
        turn([1.0, 0.0, 0.0]),
        turn([0.0, c, s]),
        turn([0.0, -s, c]),
        turn(shift),
    ]
}

pub struct Inputs<'a> {
    pub time: f64,
    pub fps: f64,
    pub frame: f64,
    pub progress: f64,
    pub sound: &'a Sound,
    pub size: [f64; 2],
    pub blur: Blur,
    pub q: &'a [f64; 32],
    /// Tint of the bottom-left, bottom-right, top-left and top-right corners.
    pub hue: [[f32; 3]; 4],
}

impl Inputs<'_> {
    /// Lay the values out as the compiled shaders' `Uniforms`.
    pub fn uniforms(&self, random: &Random, rng: &mut Globals) -> Box<[f32; UNIFORMS]> {
        let mut out = Box::new([0.0; UNIFORMS]);
        let mut at = 0;
        let mut put = |v: [f64; 4]| {
            for (o, v) in out[at..at + 4].iter_mut().zip(v) {
                *o = if v.is_finite() { v as f32 } else { 0.0 };
            }
            at += 4;
        };
        let t = self.time;
        let waves =
            |f: fn(f64) -> f64, w: [(f64, f64); 4]| w.map(|(r, p)| 0.5 + 0.5 * f(t * r + p));
        let fast = [(0.329, 1.2), (1.293, 3.9), (5.07, 2.5), (20.051, 5.4)];
        let slow = [(0.005, 2.7), (0.0085, 5.3), (0.0133, 4.5), (0.0217, 3.8)];
        // MilkDrop meant vol to be an average, but a slip makes it treb / 3.
        // Presets were tuned by eye against that.
        let levels = |[b, m, t]: [f64; 3]| [b, m, t, t * 0.3333];
        let a = Aspect::new(self.size[0], self.size[1]);
        let [w, h] = self.size;
        let b = &self.blur;
        let f = |v: f32| v as f64;
        let [[s1, b1], [s2, b2], [s3, b3]] = [0, 1, 2].map(|i| b.unpack(i).map(f));

        put([(); 4].map(|_| rng.random()));
        put(random.preset.map(f));
        put([a.x, a.y, 1.0 / a.x, 1.0 / a.y]);
        put([0.0; 4]);
        put([t % 10_000.0, self.fps, self.frame, self.progress]);
        put(levels(self.sound.now));
        put(levels(self.sound.att));
        put([s1, b1, s2, b2]);
        put([s3, b3, f(b.min[0]), f(b.max[0])]);
        put([w, h, 1.0 / w, 1.0 / h]);
        put(waves(f64::cos, fast));
        put(waves(f64::sin, fast));
        put(waves(f64::cos, slow));
        put(waves(f64::sin, slow));
        put([w.log2(), w.log2(), w.log2(), 0.0]); // MilkDrop uses the width for both
        put([f(b.min[1]), f(b.max[1]), f(b.min[2]), f(b.max[2])]);
        for q in self.q.chunks(4) {
            put([q[0], q[1], q[2], q[3]]);
        }
        for [r, g, b] in self.hue {
            put([f(r), f(g), f(b), 1.0]);
        }
        for [shift, angle, speed] in random.rotations {
            for [x, y, z] in rotation(shift, std::array::from_fn(|i| angle[i] + speed[i] * t)) {
                put([x, y, z, 0.0]);
            }
        }
        for _ in 0..4 {
            let shift = [(); 3].map(|_| rng.random());
            for [x, y, z] in rotation(shift, [(); 3].map(|_| rng.random() * 6.28)) {
                put([x, y, z, 0.0]);
            }
        }
        debug_assert_eq!(at, UNIFORMS);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blur_ranges_nest_and_never_collapse() {
        let b = Blur::new([0.2, 0.0, 0.5], [0.9, 1.0, 0.5], 0.0);
        assert_eq!((b.min[1], b.max[1]), (0.2, 0.9));
        assert!((b.max[2] - b.min[2] - 0.1).abs() < 1e-6);
        // packing down to a level and unpacking again gives the colour back
        let mut v = 0.6;
        for i in 0..2 {
            let [scale, bias] = b.pack(i);
            v = v * scale + bias;
            let [span, min] = b.unpack(i);
            assert!((v * span + min - 0.6).abs() < 1e-6);
        }
    }

    #[test]
    fn rotations_keep_lengths_and_angles() {
        let m = rotation([1.0, 2.0, 3.0], [0.4, 1.1, -2.0]);
        let dot = |a: [f64; 3], b: [f64; 3]| (0..3).map(|i| a[i] * b[i]).sum::<f64>();
        for i in 0..3 {
            for j in 0..3 {
                let want = (i == j) as u8 as f64;
                assert!((dot(m[i], m[j]) - want).abs() < 1e-9);
            }
        }
        assert!((dot(m[3], m[3]) - 14.0).abs() < 1e-9);
    }
}
