//! The pattern in which one preset replaces another across the screen.

use crate::eel::Globals;
use crate::geometry::Aspect;

/// Says when each vertex of the warp mesh changes over.
pub struct Pattern {
    /// How much of the pattern is changing at once, as a fraction.
    band: f64,
    /// 0 to 1 for each vertex. The highest change first.
    order: Vec<f64>,
}

impl Pattern {
    /// Pick a wipe, a plasma or a circle at random, as MilkDrop does.
    pub fn random(rng: &mut Globals, grid: [usize; 2], aspect: Aspect) -> Self {
        match (rng.random() * 3.0) as u32 {
            0 => {
                let (sin, cos) = (rng.random() * 6.28).sin_cos();
                let band = 0.1 + 0.2 * rng.random();
                Self::new(band, grid, aspect, |x, y| {
                    (x * cos + y * sin) / 2f64.sqrt() + 0.5
                })
            }
            1 => Self {
                band: 0.12 + 0.13 * rng.random(),
                order: plasma(rng, grid, aspect),
            },
            _ => {
                let band = 0.02 + 0.14 * rng.random() + 0.34 * rng.random();
                let inwards = rng.random() < 0.5;
                Self::new(band, grid, aspect, |x, y| {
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

    /// `order` gets positions from the centre of the screen, -0.5 to 0.5.
    fn new(
        band: f64,
        [gx, gy]: [usize; 2],
        aspect: Aspect,
        order: impl Fn(f64, f64) -> f64,
    ) -> Self {
        let at = |i: usize, n: usize| i as f64 / n as f64 - 0.5;
        let order = (0..=gy)
            .flat_map(|y| (0..=gx).map(move |x| (x, y)))
            .map(|(x, y)| order(at(x, gx) * aspect.x, at(y, gy) * aspect.y))
            .collect();
        Self { band, order }
    }

    /// How far each vertex has changed over, 0 to 1.
    pub fn at(&self, progress: f64) -> impl Iterator<Item = f32> + '_ {
        self.order.iter().map(move |t| {
            let v = ((1.0 + self.band) * progress - 1.0 + t) / self.band;
            v.clamp(0.0, 1.0) as f32
        })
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

    #[test]
    fn every_pattern_starts_with_the_old_preset_and_ends_with_the_new() {
        let mut rng = Globals::new(3);
        for grid in [[48, 36], [1, 1], [7, 50]] {
            for _ in 0..40 {
                let p = Pattern::random(&mut rng, grid, Aspect::new(1600.0, 900.0));
                assert_eq!(p.order.len(), (grid[0] + 1) * (grid[1] + 1));
                assert!(p.at(0.0).all(|v| v < 1e-6));
                assert!(p.at(1.0).all(|v| v > 1.0 - 1e-6));
                let sum = |t: f64| p.at(t).sum::<f32>();
                assert!((1..=10).all(|i| sum(i as f64 / 10.0) >= sum(i as f64 / 10.0 - 0.1)));
            }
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
