//! Draws a sheet of pictures for each preset, and measures what a still picture hides.
//!
//! Usage: `review <out-dir> <width>x<height> <preset>...`
//!
//! Each sheet shows 1.5, 10 and 25 seconds with the test sound, then 10 seconds in silence.
//! For one preset, the columns it prints are:
//!
//! - `ms`: milliseconds to draw a frame
//! - `mean`: average brightness, from 0 to 1
//! - `step`: the most that average changes in 50 ms
//! - `flash`: the most of the picture that gets much brighter in 50 ms
//! - `moves`: how much a pixel changes in 50 ms, on average
//! - `sound`: how much a pixel differs from the picture drawn in silence, on average

#[path = "../tests/common/mod.rs"]
mod common;

use std::{error::Error, fs, path::Path, time::Instant};

/// The frames to draw on the sheet. The measurements run between the last two.
const FRAMES: [usize; 3] = [90, 600, 1500];
/// 50 ms.
const STEP: usize = 3;
/// How long to measure for: ten seconds.
const MEASURED: usize = 600;
/// A pixel that brightens by more than this counts towards `flash`.
const BRIGHTER: f32 = 0.2;

fn brightness(image: &[u8]) -> Vec<f32> {
    let grey = |p: &[u8]| 0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32;
    image.chunks(4).map(|p| grey(p) / 255.0).collect()
}

fn mean(values: impl ExactSizeIterator<Item = f32>) -> f32 {
    let n = values.len() as f32;
    values.sum::<f32>() / n
}

fn difference(a: &[f32], b: &[f32]) -> f32 {
    mean(a.iter().zip(b).map(|(a, b)| (a - b).abs()))
}

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [out, size, presets @ ..] = &args[..] else {
        return Err("usage: review <out-dir> <width>x<height> <preset>...".into());
    };
    let (w, h) = size.split_once('x').ok_or("size must look like 480x270")?;
    let (w, h): (u32, u32) = (w.parse()?, h.parse()?);
    fs::create_dir_all(out)?;
    let gpu = common::gpu();
    println!("   ms  mean  step flash moves sound  preset");
    for path in presets {
        let name = Path::new(path).file_stem().ok_or("not a file")?.display();
        let text = String::from_utf8_lossy(&fs::read(path)?).into_owned();
        let mut o = common::Offscreen::new(gpu.clone(), &text, [w, h], false);
        let start = Instant::now();
        let mut pictures = vec![o.run(FRAMES[0])];
        pictures.push(o.run(FRAMES[1] - FRAMES[0]));
        let ms = start.elapsed().as_secs_f64() * 1000.0 / FRAMES[1] as f64;

        let mut last = brightness(&pictures[1]);
        let loud = last.clone();
        let (mut total, mut step, mut flash, mut moves) = (0.0, 0.0f32, 0.0f32, 0.0);
        let n = MEASURED / STEP;
        for _ in 0..n {
            let now = brightness(&o.run(STEP));
            let average = mean(now.iter().copied());
            total += average;
            step = step.max((average - mean(last.iter().copied())).abs());
            let lit = now.iter().zip(&last).filter(|(a, b)| *a - *b > BRIGHTER);
            flash = flash.max(lit.count() as f32 / now.len() as f32);
            moves += difference(&now, &last);
            last = now;
        }
        pictures.push(o.run(FRAMES[2] - FRAMES[1] - MEASURED));
        let mut silent = common::Offscreen::new(gpu.clone(), &text, [w, h], true);
        pictures.push(silent.run(FRAMES[1]));
        let sound = difference(&loud, &brightness(&pictures[3]));
        println!(
            "{ms:5.1} {:5.2} {step:5.3} {flash:5.2} {:5.3} {sound:5.3}  {name}",
            total / n as f32,
            moves / n as f32,
        );
        for warning in &o.engine.warnings {
            println!("  WARNING: {warning}");
        }

        let row = w as usize * 4;
        let mut sheet = Vec::with_capacity(pictures.len() * row * h as usize);
        for y in 0..h as usize {
            for picture in &pictures {
                sheet.extend_from_slice(&picture[y * row..][..row]);
            }
        }
        sheet.iter_mut().skip(3).step_by(4).for_each(|a| *a = 255);
        let file = fs::File::create(Path::new(out).join(format!("{name}.png")))?;
        let mut png = png::Encoder::new(file, w * pictures.len() as u32, h);
        png.set_color(png::ColorType::Rgba);
        png.write_header()?.write_image_data(&sheet)?;
    }
    Ok(())
}
