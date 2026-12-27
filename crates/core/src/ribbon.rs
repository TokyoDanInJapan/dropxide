//! Smooth lines and round dots for Enhanced mode, built from triangles.
//!
//! Each vertex says how far it is from the middle of the line, and the
//! renderer turns that distance into a soft edge.

use crate::geometry::{Batch, Kind, Point};

/// Room for the soft edge, which reaches half a pixel past the line.
const SOFT: f64 = 0.5;

/// A jagged line covers one pixel per step along its longer axis, so it is
/// thinner the closer it is to a diagonal. This is the average, 2√2/π, which
/// keeps Enhanced mode as bright as Classic.
const JAGGED: f64 = 0.9;

/// MilkDrop's lines are one or two pixels wide whatever the screen size. Here
/// they keep the share of the picture that they have at 720 lines.
fn scale(size: [f64; 2]) -> f64 {
    (size[0].min(size[1]) / 720.0).max(1.0)
}

type Px = [f64; 2];

fn add([ax, ay]: Px, [bx, by]: Px, scale: f64) -> Px {
    [ax + bx * scale, ay + by * scale]
}
fn dot([ax, ay]: Px, [bx, by]: Px) -> f64 {
    ax * bx + ay * by
}

/// Turns pixel positions back into vertices.
struct Pen<'a> {
    out: &'a mut Batch,
    half: Px,
    radius: f64,
}

/// A place in pixels, its colour, and its offset from the middle of the line.
type Corner = (Px, [f64; 4], Px);

impl Pen<'_> {
    fn quad(&mut self, corners: [Corner; 4]) {
        let v = corners.map(|([x, y], rgba, [u, v])| {
            let (x, y) = (x / self.half[0], y / self.half[1]);
            let mut vertex = Point { x, y, rgba }.vertex(0.0, 0.0);
            vertex.uv = [u as f32, v as f32];
            vertex.radius = self.radius as f32;
            vertex
        });
        self.out.vertices.extend([0, 1, 2, 0, 2, 3].map(|i| v[i]));
    }

    /// A rounded end at `at`, facing `dir`.
    fn cap(&mut self, at: Px, dir: Px, rgba: [f64; 4]) {
        let r = self.radius + SOFT;
        let side = [-dir[1], dir[0]];
        let tip = add(at, dir, r);
        self.quad([
            (add(at, side, r), rgba, [r, 0.0]),
            (add(tip, side, r), rgba, [r, r]),
            (add(tip, side, -r), rgba, [-r, r]),
            (add(at, side, -r), rgba, [-r, 0.0]),
        ]);
    }

    fn line(&mut self, pts: &[Point]) {
        let r = self.radius + SOFT;
        let Some((first, last)) = pts.first().zip(pts.last()) else {
            return;
        };
        let px = |p: &Point| [p.x * self.half[0], p.y * self.half[1]].map(|v| v.clamp(-1e6, 1e6));
        let apart = |a: Px, b: Px| (a[0] - b[0]).hypot(a[1] - b[1]);
        // points closer together than the line is wide would fold it over itself
        let mut kept: Vec<(Px, [f64; 4])> = vec![(px(first), first.rgba)];
        for p in &pts[1..] {
            if apart(px(p), kept[kept.len() - 1].0) >= r {
                kept.push((px(p), p.rgba));
            }
        }
        let end = (px(last), last.rgba);
        if kept.len() > 1 {
            *kept.last_mut().unwrap() = end;
        } else {
            kept.push(end);
        }
        kept.dedup_by(|b, a| apart(a.0, b.0) < 1e-3);
        if kept.len() < 2 {
            return;
        }

        let dirs: Vec<Px> = kept
            .windows(2)
            .map(|w| {
                let len = apart(w[0].0, w[1].0);
                [0, 1].map(|i| (w[1].0[i] - w[0].0[i]) / len)
            })
            .collect();
        let normal = |d: Px| [-d[1], d[0]];
        // where two pieces meet, the way to the edge that both share
        let join = |a: Px, b: Px| {
            let cos = dot(a, b);
            // a very sharp turn would stick out too far
            (cos > -0.5).then(|| {
                let sum = add(normal(a), normal(b), 1.0);
                sum.map(|v| v / (1.0 + cos))
            })
        };
        let n = dirs.len();
        let closed = n > 2 && apart(kept[0].0, kept[n].0) < 1e-3;
        let around = if closed {
            join(dirs[n - 1], dirs[0])
        } else {
            None
        };
        let mut before = around;
        for i in 0..n {
            let (dir, (a, a_rgba), (b, b_rgba)) = (dirs[i], kept[i], kept[i + 1]);
            let after = match dirs.get(i + 1) {
                Some(next) => join(dir, *next),
                None => around,
            };
            if before.is_none() && i == 0 {
                self.cap(a, dir.map(|v| -v), a_rgba);
            }
            if after.is_none() {
                self.cap(b, dir, b_rgba);
            }
            let (na, nb) = (before.unwrap_or(normal(dir)), after.unwrap_or(normal(dir)));
            self.quad([
                (add(a, na, r), a_rgba, [r, 0.0]),
                (add(b, nb, r), b_rgba, [r, 0.0]),
                (add(b, nb, -r), b_rgba, [-r, 0.0]),
                (add(a, na, -r), a_rgba, [-r, 0.0]),
            ]);
            before = after;
        }
    }
}

/// Draw connected lines, each a run of points.
pub(crate) fn lines<'a>(
    out: &mut Batch,
    lines: impl IntoIterator<Item = &'a [Point]>,
    additive: bool,
    thick: bool,
    size: [f64; 2],
) {
    let start = out.vertices.len();
    let mut pen = Pen {
        half: size.map(|s| s / 2.0),
        radius: scale(size) * JAGGED * if thick { 1.0 } else { 0.5 },
        out,
    };
    lines.into_iter().for_each(|l| pen.line(l));
    if thick {
        // MilkDrop draws thick lines four times, covering each pixel twice
        for v in &mut out.vertices[start..] {
            let a = v.rgba[3];
            v.rgba[3] = if additive { 2.0 * a } else { a * (2.0 - a) };
        }
    }
    out.finish(Kind::Smooth, additive, start);
}

/// Draw round dots with the area of squares `px` pixels wide.
pub(crate) fn dots(out: &mut Batch, pts: &[Point], additive: bool, px: f64, size: [f64; 2]) {
    let start = out.vertices.len();
    let half = size.map(|s| s / 2.0);
    let radius = px.max(scale(size)) / std::f64::consts::PI.sqrt();
    let mut pen = Pen { out, half, radius };
    let r = radius + SOFT;
    for p in pts {
        let at = [p.x * half[0], p.y * half[1]];
        pen.quad([[-r, -r], [r, -r], [r, r], [-r, r]].map(|by| (add(at, by, 1.0), p.rgba, by)));
    }
    out.finish(Kind::Smooth, additive, start);
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: [f64; 2] = [200.0, 100.0];
    fn draw(pts: &[[f64; 2]]) -> Vec<[f64; 2]> {
        let rgba = [1.0; 4];
        let pts: Vec<_> = pts
            .iter()
            .map(|&[x, y]| Point {
                x: x / 100.0,
                y: y / 50.0,
                rgba,
            })
            .collect();
        let mut out = Batch::default();
        lines(&mut out, [&pts[..]], false, false, SIZE);
        let px = |v: &crate::geometry::Vertex| [v.pos[0] as f64 * 100.0, v.pos[1] as f64 * -50.0];
        out.vertices.iter().map(px).collect()
    }

    #[test]
    fn a_corner_is_joined_and_a_loop_has_no_ends() {
        // two caps and two pieces, meeting at the outer corner
        let v = draw(&[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]]);
        assert_eq!(v.len(), 4 * 6);
        let near = |p: [f64; 2]| {
            v.iter()
                .filter(|q| (q[0] - p[0]).hypot(q[1] - p[1]) < 1e-4)
                .count()
        };
        assert!(
            near([10.95, -0.95]) >= 2 && near([9.05, 0.95]) >= 2,
            "{v:?}"
        );
        let square = [[0.0, 0.0], [9.0, 0.0], [9.0, 9.0], [0.0, 9.0], [0.0, 0.0]];
        assert_eq!(draw(&square).len(), 4 * 6);
    }

    #[test]
    fn awkward_lines_stay_near_their_points() {
        for pts in [
            vec![[0.0, 0.0], [20.0, 0.0], [0.0, 0.1], [20.0, 0.2]], // turns back
            vec![[1.0, 1.0], [1.1, 1.0], [1.0, 1.1]],               // tiny
            vec![[1.0, 1.0]; 9],                                    // no length
            vec![[1.0, 1.0]],
        ] {
            for p in draw(&pts) {
                let far = pts.iter().map(|q| (q[0] - p[0]).hypot(q[1] - p[1]));
                assert!(far.fold(f64::MAX, f64::min) < 2.5, "{p:?} for {pts:?}");
            }
        }
        assert!(draw(&[[1e300, 0.0], [0.0, 0.0]])
            .iter()
            .flatten()
            .all(|v| v.is_finite()));
    }
}
