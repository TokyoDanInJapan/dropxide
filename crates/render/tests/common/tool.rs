//! What the example tools share: reading presets, writing pictures, and finding
//! flashes by the rules of the web accessibility guidelines (WCAG 2.3.1).

#![allow(dead_code)] // no tool uses all of it

use std::{error::Error, fs, path::Path};

/// Parse a size such as `640x360`.
pub fn parse_size(s: &str) -> Result<[u32; 2], Box<dyn Error>> {
    let (w, h) = s.split_once('x').ok_or("size must look like 640x360")?;
    Ok([w.parse()?, h.parse()?])
}

/// Read a preset. Old ones are not all UTF-8.
pub fn read_preset(path: &str) -> std::io::Result<String> {
    Ok(String::from_utf8_lossy(&fs::read(path)?).into_owned())
}

/// Write RGBA pixels to `<name>.png` in the folder `dir`.
pub fn write_png(
    dir: &str,
    name: impl std::fmt::Display,
    [w, h]: [u32; 2],
    rgba: &[u8],
) -> Result<(), Box<dyn Error>> {
    let file = fs::File::create(Path::new(dir).join(format!("{name}.png")))?;
    let mut png = png::Encoder::new(file, w, h);
    png.set_color(png::ColorType::Rgba);
    png.write_header()?.write_image_data(rgba)?;
    Ok(())
}

/// Join pictures of one size into rows of `across`. Returns the sheet and its size.
pub fn sheet(pictures: &[Vec<u8>], [w, h]: [u32; 2], across: usize) -> (Vec<u8>, [u32; 2]) {
    let row = w as usize * 4;
    let mut out = Vec::with_capacity(pictures.len() * row * h as usize);
    for line in pictures.chunks_exact(across) {
        for y in 0..h as usize {
            for picture in line {
                out.extend_from_slice(&picture[y * row..][..row]);
            }
        }
    }
    let down = (pictures.len() / across) as u32;
    (out, [w * across as u32, h * down])
}

/// From the sRGB that a screen is sent to light, for each value of a byte.
pub fn linear() -> [f32; 256] {
    std::array::from_fn(|v| {
        let v = v as f32 / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    })
}

/// What WCAG measures in a pixel, given its light.
pub struct Seen {
    /// Relative luminance.
    pub light: f32,
    /// (R - G - B) x 320.
    pub red: f32,
    /// Whether it is a saturated red.
    pub saturated: bool,
}

pub fn seen([r, g, b]: [f32; 3]) -> Seen {
    Seen {
        light: 0.2126 * r + 0.7152 * g + 0.0722 * b,
        red: (r - g - b).max(0.0) * 320.0,
        saturated: r / (r + g + b).max(1e-6) >= 0.8,
    }
}

/// The least change that counts in each measure, and the darker value that a
/// change of luminance must stay below.
pub const LEAST_LIGHT: f32 = 0.1;
pub const LEAST_RED: f32 = 20.0;
pub const DARK: f32 = 0.8;

/// Finds the opposing changes in one measure of each pixel. Two make a flash.
pub struct Changes {
    /// The least a value must change by to count.
    least: f32,
    /// The lowest and highest value since the last change that counted.
    range: Vec<[f32; 2]>,
    /// Whether that change went up, down or, before the first, neither.
    way: Vec<i8>,
}

impl Changes {
    pub fn new(least: f32) -> Self {
        Self {
            least,
            range: Vec::new(),
            way: Vec::new(),
        }
    }

    /// Add a frame. Gives 1 for each pixel that has now changed upwards, -1 for
    /// downwards and 0 for the rest. A change only counts if `allowed` says so
    /// for the lower value and the pixel.
    pub fn add(&mut self, values: &[f32], allowed: impl Fn(f32, usize) -> bool) -> Vec<i8> {
        if self.range.is_empty() {
            self.range = values.iter().map(|v| [*v; 2]).collect();
            self.way = vec![0; values.len()];
        }
        let mut changes = vec![0; values.len()];
        for (i, v) in values.iter().copied().enumerate() {
            let [low, high] = &mut self.range[i];
            (*low, *high) = (low.min(v), high.max(v));
            let up = self.way[i] <= 0 && v - *low >= self.least && allowed(*low, i);
            let down = self.way[i] >= 0 && *high - v >= self.least && allowed(v, i);
            if up || down {
                self.way[i] = if up { 1 } else { -1 };
                self.range[i] = [v; 2];
                changes[i] = self.way[i];
            }
        }
        changes
    }
}

/// The part of a picture the size of WCAG's 10 degree field. That takes the
/// picture to fill about 30 degrees of view on its long side.
pub fn field([w, h]: [usize; 2]) -> [usize; 2] {
    let side = w.max(h);
    [(side / 3).clamp(1, w), (side / 4).clamp(1, h)]
}

/// Sums over any rectangle of a picture.
pub struct Sums {
    row: usize,
    sums: Vec<i32>,
}

impl Sums {
    pub fn new(w: usize, values: impl Iterator<Item = i32>) -> Self {
        let row = w + 1;
        let mut sums = vec![0; row];
        for (i, v) in values.enumerate() {
            if i % w == 0 {
                sums.push(0);
            }
            let n = sums.len();
            sums.push(v + sums[n - 1] + sums[n - row] - sums[n - row - 1]);
        }
        Self { row, sums }
    }

    pub fn field(&self, [x, y]: [usize; 2], [w, h]: [usize; 2]) -> i32 {
        let at = |x: usize, y: usize| self.sums[y * self.row + x];
        at(x + w, y + h) + at(x, y) - at(x + w, y) - at(x, y + h)
    }
}
