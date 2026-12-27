//! Renders presets to PNG files with reproducible audio, time and randomness.
//!
//! Usage: `snapshot [--glow] [--enhanced[=<detail>]] <out-dir> <frames> <width>x<height> <file>...`
//!
//! Files are presets, and RGBA `.png` images for those presets to read.

#[path = "../tests/common/mod.rs"]
mod common;

use std::{error::Error, fs, path::Path, time::Instant};

type Image = (String, [u32; 2], Vec<u8>);

fn read_image(path: &Path) -> Result<Image, Box<dyn Error>> {
    let mut png = png::Decoder::new(std::io::BufReader::new(fs::File::open(path)?)).read_info()?;
    let mut rgba = vec![0; png.output_buffer_size().ok_or("the image is too large")?];
    let info = png.next_frame(&mut rgba)?;
    if (info.color_type, info.bit_depth) != (png::ColorType::Rgba, png::BitDepth::Eight) {
        return Err(format!("{}: must be 8-bit RGBA", path.display()).into());
    }
    let name = path.file_stem().ok_or("not a file")?.to_string_lossy();
    Ok((name.into_owned(), [info.width, info.height], rgba))
}

fn main() -> Result<(), Box<dyn Error>> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let glow = args.first().is_some_and(|a| a == "--glow");
    args.drain(..glow as usize);
    let enhanced = args.first().and_then(|a| a.strip_prefix("--enhanced"));
    let detail = match enhanced.map(|a| a.strip_prefix('=')) {
        Some(Some(detail)) => detail.parse()?,
        Some(None) => milkdroxide_render::ENHANCED_DETAIL,
        None => 1.0,
    };
    let enhanced = enhanced.is_some();
    args.drain(..enhanced as usize);
    let [out, frames, size, presets @ ..] = &args[..] else {
        return Err(
            "usage: snapshot [--glow] [--enhanced] <out-dir> <frames> <width>x<height> <preset>..."
                .into(),
        );
    };
    let (w, h) = size.split_once('x').ok_or("size must look like 640x480")?;
    let (w, h, frames) = (w.parse()?, h.parse()?, frames.parse()?);
    fs::create_dir_all(out)?;
    let gpu = common::gpu();
    let (images, presets): (Vec<_>, Vec<_>) = presets.iter().partition(|p| p.ends_with(".png"));
    let images = images.into_iter().map(|p| read_image(Path::new(p)));
    let images = images.collect::<Result<Vec<_>, _>>()?;
    for path in presets {
        let name = Path::new(path).file_stem().ok_or("not a file")?;
        let text = String::from_utf8_lossy(&fs::read(path)?).into_owned();
        let mut o = common::Offscreen::new(gpu.clone(), &text, [w, h], false);
        o.engine.set_enhanced(enhanced);
        o.renderer.set_detail(detail);
        if glow {
            o.renderer.set_glow(Some((common::FORMAT, false)));
        }
        for (name, size, rgba) in &images {
            o.renderer.set_image(name, *size, rgba)?;
        }
        let start = Instant::now();
        let img = o.run(frames);
        let ms = start.elapsed().as_secs_f64() * 1000.0 / frames as f64;
        println!("{}: {ms:.2} ms/frame", name.display());
        for warning in &o.engine.warnings {
            println!("  {warning}");
        }
        for image in o.renderer.missing_images() {
            println!("  image not supplied: {image}");
        }
        let file = fs::File::create(Path::new(out).join(format!("{}.png", name.display())))?;
        let mut png = png::Encoder::new(file, w, h);
        png.set_color(png::ColorType::Rgba);
        png.write_header()?.write_image_data(&img)?;
    }
    Ok(())
}
