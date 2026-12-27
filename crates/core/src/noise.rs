//! MilkDrop's noise textures. They are the same on every run.

use crate::eel::Globals;

/// A square or cubic RGBA texture of random values.
pub struct Noise {
    pub name: &'static str,
    pub size: u32,
    pub volume: bool,
    pub rgba: Vec<u8>,
}

/// Make all six textures.
pub fn textures() -> Vec<Noise> {
    let mut rng = Globals::new(0x6d69_6c6b);
    [
        ("noise_lq", 256, 1, false),
        ("noise_lq_lite", 32, 1, false),
        ("noise_mq", 256, 4, false),
        ("noise_hq", 256, 8, false),
        ("noisevol_lq", 32, 1, true),
        ("noisevol_hq", 32, 4, true),
    ]
    .map(|(name, size, zoom, volume)| Noise {
        name,
        size: size as u32,
        volume,
        rgba: texture(&mut rng, size, zoom, volume),
    })
    .into()
}

/// Random points `zoom` texels apart, with a cubic curve through them.
fn texture(rng: &mut Globals, size: usize, zoom: usize, volume: bool) -> Vec<u8> {
    // MilkDrop's smoothed noise covers 108..324, and wraps past 255
    let range = if zoom > 1 { 216.0 } else { 256.0 };
    let depth = if volume { size } else { 1 };
    let mut t: Vec<u8> = (0..size * size * depth * 4)
        .map(|_| (rng.random() * range + range / 2.0) as u32 as u8)
        .collect();
    if zoom == 1 {
        return t;
    }
    // fill in along x, then y, then z, each time from the points already set
    let strides = [1, size, size * size];
    for axis in 0..if volume { 3 } else { 2 } {
        let stride = strides[axis];
        for i in 0..size * size * depth {
            let at = strides.map(|s| i / s % size);
            let on_grid = (axis + 1..3).all(|a| at[a] % zoom == 0);
            let step = at[axis] % zoom;
            if step == 0 || !on_grid {
                continue;
            }
            let base = at[axis] - step + size;
            let line = i - at[axis] * stride;
            let points =
                [base - zoom, base, base + zoom, base + zoom * 2].map(|p| line + p % size * stride);
            for c in 0..4 {
                let y = points.map(|p| t[p * 4 + c] as f32 / 255.0);
                let v = cubic(y, step as f32 / zoom as f32);
                t[i * 4 + c] = (v.clamp(0.0, 1.0) * 255.0) as u8;
            }
        }
    }
    t
}

fn cubic([y0, y1, y2, y3]: [f32; 4], t: f32) -> f32 {
    let a = y3 - y2 - y0 + y1;
    let b = y0 - y1 - a;
    ((a * t + b) * t + y2 - y0) * t + y1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn noise_is_repeatable_and_smooth_where_it_should_be() {
        let (a, b) = (textures(), textures());
        assert_eq!(a.len(), 6);
        let roughness = |n: &Noise| {
            let row = &n.rgba[..n.size as usize * 4];
            let steps = row.chunks(4).zip(row[4..].chunks(4));
            let sum: i32 = steps.map(|(x, y)| (x[0] as i32 - y[0] as i32).abs()).sum();
            sum as f32 / n.size as f32
        };
        for (x, y) in a.iter().zip(&b) {
            assert_eq!(x.rgba, y.rgba);
            let depth = if x.volume { x.size } else { 1 };
            assert_eq!(x.rgba.len() as u32, x.size * x.size * depth * 4);
        }
        assert!(roughness(&a[0]) > 2.0 * roughness(&a[2]));
        assert!(roughness(&a[2]) > roughness(&a[3]));
    }
}
