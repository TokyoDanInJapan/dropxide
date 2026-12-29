//! Draws a sheet of pictures for each way one preset can replace another, and
//! counts flashes during the change.
//!
//! Usage: `transitions [--classic] [--time] <out-dir> <width>x<height> <from> <to> [<kind>...]`
//!
//! Each sheet shows six moments of a change that takes two seconds. With no
//! kinds, it draws them all. The first two lines it prints are the old and the
//! new preset on their own, for comparison. With `--time` it only prints `ms`,
//! the milliseconds to draw a frame during the change. The other columns are:
//!
//! - `step`: the most that the average luminance changes in one frame
//! - `1+` and `>3`: how much of the picture flashes at least once, and more
//!   than three times, in some second
//! - `red 1+` and `red >3`: the same for flashes of saturated red
//!
//! A flash is what WCAG 2 calls a general flash or a red flash: a pair of
//! opposing changes in relative luminance of 10% or more where the darker
//! picture is below 0.80, or a pair of opposing changes of more than 20 in
//! (R - G - B) x 320 where either picture is saturated red. Every frame is
//! measured, from just before the change to just after it, on pictures shrunk
//! as for the sheets. Each pixel counts with its worst second, so the shares
//! are upper limits. Each is given for the whole picture and then, after a
//! stroke, for the part of it the size of WCAG's 10 degree field that has the
//! most. That takes the picture to fill about 30 degrees of view on its long
//! side. WCAG allows no more than three flashes in a second over a quarter of
//! such a field.

#[path = "../tests/common/mod.rs"]
mod common;

use milkdroxide_core::blend::Kind;
use std::{error::Error, fs, path::Path, time::Instant};

/// How long the old preset plays first, and how long the change takes.
const BEFORE: usize = 240;
const CHANGE: usize = 120;
/// The frames of the change to draw on the sheet.
const MOMENTS: [usize; 6] = [12, 30, 48, 66, 87, 108];
/// How many frames are measured before the change and after it. Some patterns
/// take a few frames to make, and those can follow the beat take longer.
const AROUND: usize = 6;
const LONGEST: usize = CHANGE * 2;
/// The widest that one picture on a sheet may be.
const WIDEST: u32 = 640;
/// How many of its last changes are remembered for each pixel.
const KEPT: usize = 8;

/// Counts the flashes of each pixel in one measure, such as luminance.
struct Flashes {
    /// The least a value must change by to count.
    least: f32,
    /// The lowest and highest value since the last change that counted.
    range: Vec<[f32; 2]>,
    /// Whether the last change that counted went up, down or neither.
    way: Vec<i8>,
    /// The frames of the last changes that counted, newest first.
    when: Vec<[u16; KEPT]>,
    /// The most flashes in any second.
    most: Vec<u8>,
    frame: u16,
}

impl Flashes {
    fn new(least: f32) -> Self {
        Self {
            least,
            range: Vec::new(),
            way: Vec::new(),
            when: Vec::new(),
            most: Vec::new(),
            frame: 0,
        }
    }

    /// Add a frame. A change only counts if `allowed` says so for the lower and
    /// the higher value and for the pixel.
    fn add(&mut self, values: &[f32], allowed: impl Fn(f32, f32, usize) -> bool) {
        if self.range.is_empty() {
            self.range = values.iter().map(|v| [*v; 2]).collect();
            self.way = vec![0; values.len()];
            self.when = vec![[0; KEPT]; values.len()];
            self.most = vec![0; values.len()];
        }
        self.frame += 1;
        let second = common::FPS as u16;
        for (i, v) in values.iter().copied().enumerate() {
            let [low, high] = &mut self.range[i];
            (*low, *high) = (low.min(v), high.max(v));
            let up = self.way[i] <= 0 && v - *low >= self.least && allowed(*low, v, i);
            let down = self.way[i] >= 0 && *high - v >= self.least && allowed(v, *high, i);
            if !(up || down) {
                continue;
            }
            self.way[i] = if up { 1 } else { -1 };
            self.range[i] = [v; 2];
            let when = &mut self.when[i];
            when.rotate_right(1);
            when[0] = self.frame;
            // two opposing changes make one flash
            let recent = when.iter().filter(|t| **t > 0 && self.frame - **t < second);
            self.most[i] = self.most[i].max(recent.count() as u8 / 2);
        }
    }

    /// The share of pixels that flashed at least `times` in a second, over the
    /// whole picture and over the worst field of it.
    fn share(&self, times: u8, [w, h]: [usize; 2]) -> [f32; 2] {
        // how many such pixels are above and to the left of each place
        let mut sums = vec![0u32; (w + 1) * (h + 1)];
        for y in 0..h {
            for x in 0..w {
                let here = (self.most[y * w + x] >= times) as u32;
                sums[(y + 1) * (w + 1) + x + 1] =
                    here + sums[y * (w + 1) + x + 1] + sums[(y + 1) * (w + 1) + x]
                        - sums[y * (w + 1) + x];
            }
        }
        let side = w.max(h) as f32 / 3.0;
        let (fw, fh) = (
            (side as usize).clamp(1, w),
            ((side * 0.75) as usize).clamp(1, h),
        );
        let mut worst = 0;
        for y in 0..=h - fh {
            for x in 0..=w - fw {
                let at = |x: usize, y: usize| sums[y * (w + 1) + x];
                let inside = at(x + fw, y + fh) + at(x, y) - at(x + fw, y) - at(x, y + fh);
                worst = worst.max(inside);
            }
        }
        [
            sums[sums.len() - 1] as f32 / (w * h) as f32,
            worst as f32 / (fw * fh) as f32,
        ]
    }
}

/// What a change does to the eye: see the top of this file.
struct Steadiness {
    size: [usize; 2],
    light: Flashes,
    red: Flashes,
    /// Whether each pixel has been saturated red yet.
    saturated: Vec<bool>,
    mean: Option<f32>,
    step: f32,
}

impl Steadiness {
    fn new(size: [u32; 2]) -> Self {
        Self {
            size: size.map(|v| v as usize),
            light: Flashes::new(0.1),
            red: Flashes::new(20.0),
            saturated: Vec::new(),
            mean: None,
            step: 0.0,
        }
    }

    fn add(&mut self, image: &[u8]) {
        // from the sRGB that a screen is sent to light
        let linear = |v: u8| {
            let v = v as f32 / 255.0;
            if v <= 0.04045 {
                v / 12.92
            } else {
                ((v + 0.055) / 1.055).powf(2.4)
            }
        };
        let table: Vec<f32> = (0..=255).map(linear).collect();
        let pixels = image
            .chunks(4)
            .map(|p| [0, 1, 2].map(|c| table[p[c] as usize]));
        let (mut light, mut red) = (Vec::new(), Vec::new());
        self.saturated.resize(image.len() / 4, false);
        for ([r, g, b], saturated) in pixels.zip(&mut self.saturated) {
            light.push(0.2126 * r + 0.7152 * g + 0.0722 * b);
            red.push((r - g - b).max(0.0) * 320.0);
            *saturated |= r / (r + g + b).max(1e-6) >= 0.8;
        }
        let mean = light.iter().sum::<f32>() / light.len() as f32;
        self.step = self.step.max((mean - self.mean.unwrap_or(mean)).abs());
        self.mean = Some(mean);
        self.light.add(&light, |darker, _, _| darker < 0.8);
        // this lets a few changes count that began after the red had gone
        let saturated = &self.saturated;
        self.red.add(&red, |_, _, i| saturated[i]);
    }

    fn columns(&self) -> String {
        let pair = |f: &Flashes, times| {
            let [whole, field] = f.share(times, self.size);
            format!("{:5.1}/{:5.1}", whole * 100.0, field * 100.0)
        };
        format!(
            "{:5.3}  {}  {}  {}  {}",
            self.step,
            pair(&self.light, 1),
            pair(&self.light, 4),
            pair(&self.red, 1),
            pair(&self.red, 4)
        )
    }
}

/// Shrink a picture by a whole number of times each way.
fn shrink(image: &[u8], [w, h]: [u32; 2], by: u32) -> Vec<u8> {
    let (w2, h2) = (w / by, h / by);
    let mut out = Vec::with_capacity((w2 * h2 * 4) as usize);
    for y in 0..h2 {
        for x in 0..w2 {
            for c in 0..3 {
                let at = |i: u32, j: u32| image[(((y * by + j) * w + x * by + i) * 4 + c) as usize];
                let sum: u32 = (0..by * by).map(|n| at(n % by, n / by) as u32).sum();
                out.push((sum / (by * by)) as u8);
            }
            out.push(255);
        }
    }
    out
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let classic = args.first().is_some_and(|a| a == "--classic");
    args.drain(..classic as usize);
    let time = args.first().is_some_and(|a| a == "--time");
    args.drain(..time as usize);
    let [out, size, from, to, kinds @ ..] = &args[..] else {
        return Err("usage: transitions [--classic] [--time] <out-dir> <width>x<height> <from> <to> [<kind>...]".into());
    };
    let (w, h) = size.split_once('x').ok_or("size must look like 640x360")?;
    let (w, h): (u32, u32) = (w.parse()?, h.parse()?);
    let named = |k: &String| Kind::named(k).ok_or(format!("no kind is called {k}"));
    let mut kinds = kinds.iter().map(named).collect::<Result<Vec<_>, _>>()?;
    if kinds.is_empty() {
        kinds = if classic {
            Kind::CLASSIC.into()
        } else {
            Kind::ALL.into()
        };
    }
    let read = |path: &String| fs::read(path).map(|t| String::from_utf8_lossy(&t).into_owned());
    let (from, to) = (read(from)?, read(to)?);
    fs::create_dir_all(out)?;
    let gpu = common::gpu();
    let start = |preset: &str| {
        let mut o = common::Offscreen::new(gpu.clone(), preset, [w, h], false);
        o.engine.set_enhanced(!classic);
        let detail = if classic {
            1.0
        } else {
            milkdroxide_render::ENHANCED_DETAIL
        };
        o.renderer.set_detail(detail);
        o.run(BEFORE - AROUND);
        o
    };
    let by = w.div_ceil(WIDEST);
    let small = [w / by, h / by];
    // Draw a change of this kind, or else the preset alone for as long. Every
    // frame is measured from just before the change until just after it ends,
    // unless only the time is wanted.
    let stops = |o: &mut common::Offscreen, kind: Option<Kind>| {
        let mut steady = Steadiness::new(small);
        let mut pictures = Vec::new();
        let change = |o: &mut common::Offscreen| {
            if let Some(kind) = kind {
                o.blend_as(&to, CHANGE as f64 / common::FPS, Some(kind));
            }
        };
        if time {
            o.run(AROUND);
            change(o);
            let begun = Instant::now();
            o.run(CHANGE - 1);
            let ms = begun.elapsed().as_secs_f64() * 1000.0 / (CHANGE - 1) as f64;
            return (format!("{ms:5.2}"), pictures);
        }
        for _ in 0..AROUND {
            steady.add(&shrink(&o.run(1), [w, h], by));
        }
        change(o);
        let mut after = 0;
        for frame in 1..=LONGEST {
            let image = shrink(&o.run(1), [w, h], by);
            steady.add(&image);
            if MOMENTS.contains(&frame) {
                pictures.push(image);
            }
            let over = match kind {
                Some(_) => o.engine.frame.mix.is_empty(),
                None => frame >= CHANGE,
            };
            after += (over || after > 0) as usize;
            if after > AROUND {
                break;
            }
        }
        (steady.columns(), pictures)
    };

    match time {
        true => println!("   ms  kind"),
        false => println!(
            " step  light 1+ %    light >3 %   red 1+ %     red >3 %     kind (whole/field)"
        ),
    }
    for (preset, name) in [(&from, "old"), (&to, "new")] {
        let columns = stops(&mut start(preset), None).0;
        println!("{columns}  (the {name} preset alone)");
    }
    for kind in kinds {
        let mut o = start(&from);
        let (columns, pictures) = stops(&mut o, Some(kind));
        println!("{columns}  {kind:?}");
        for warning in &o.engine.warnings {
            println!("  WARNING: {warning}");
        }
        if pictures.is_empty() {
            continue;
        }
        let [tw, th] = small;
        let across = if tw > th { 3 } else { 6 };
        let down = pictures.len() as u32 / across;
        let row = tw as usize * 4;
        let mut sheet = Vec::with_capacity(pictures.len() * row * th as usize);
        for line in 0..down * th {
            for picture in &pictures[(line / th * across) as usize..][..across as usize] {
                sheet.extend_from_slice(&picture[(line % th) as usize * row..][..row]);
            }
        }
        let file = fs::File::create(Path::new(out).join(format!("{kind:?}.png")))?;
        let mut png = png::Encoder::new(file, tw * across, th * down);
        png.set_color(png::ColorType::Rgba);
        png.write_header()?.write_image_data(&sheet)?;
    }
    Ok(())
}
