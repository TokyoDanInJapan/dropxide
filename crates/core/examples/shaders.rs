//! Compiles every shader in some presets and validates the result.
//!
//! Usage: `shaders [--wgsl <dir>] <preset.milk>...`
//! With `--wgsl`, also writes each compiled shader to that folder.

use milkdroxide_core::hlsl::{compile, Stage};
use milkdroxide_core::milk;
use std::{fs, path::Path, process::ExitCode};

fn check(wgsl: &str) -> Result<(), String> {
    let module = naga::front::wgsl::parse_str(wgsl).map_err(|e| e.emit_to_string(wgsl))?;
    naga::valid::Validator::new(Default::default(), Default::default())
        .validate(&module)
        .map_err(|e| e.emit_to_string(wgsl))?;
    Ok(())
}

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut dir = None;
    if args.first().is_some_and(|a| a == "--wgsl") && args.len() > 1 {
        dir = Some(args[1].clone());
        args.drain(..2);
        fs::create_dir_all(dir.as_ref().unwrap()).expect("a folder to write to");
    }
    let (mut good, mut refused, mut invalid) = (0, 0, 0);
    for path in &args {
        let text =
            String::from_utf8_lossy(&fs::read(path).expect("a readable preset")).into_owned();
        let preset = milk::parse(&text);
        let name = Path::new(path).file_stem().unwrap_or_default().display();
        for (stage, code) in [
            (Stage::Warp, preset.warp_shader),
            (Stage::Composite, preset.comp_shader),
        ] {
            if code.is_empty() {
                continue;
            }
            match compile(stage, &code) {
                Err(e) => {
                    refused += 1;
                    println!("REFUSED {name} ({stage:?}): {e}");
                }
                Ok(s) => {
                    if let Err(e) = check(&s.wgsl) {
                        invalid += 1;
                        println!("INVALID {name} ({stage:?}): {e}");
                    } else {
                        good += 1;
                    }
                    if let Some(d) = &dir {
                        fs::write(format!("{d}/{name}.{stage:?}.wgsl"), s.wgsl)
                            .expect("a written file");
                    }
                }
            }
        }
    }
    println!("{good} good, {refused} refused, {invalid} invalid");
    if refused + invalid == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
