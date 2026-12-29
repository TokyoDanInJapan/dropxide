//! Reads `.milk` files: `key=value` lines, with code split over numbered keys.

use std::collections::HashMap;

pub const MAX_WAVES: usize = 4;
pub const MAX_SHAPES: usize = 4;
/// Every instance runs equations, and presets are untrusted, so cap them.
pub const MAX_SHAPE_INSTANCES: f64 = 1024.0;

/// `(file key, equation variable, default)` for every scalar parameter.
pub const PARAMS: [(&str, &str, f64); 69] = [
    ("frating", "rating", 3.0),
    ("fgammaadj", "gamma", 2.0),
    ("fdecay", "decay", 0.98),
    ("fvideoechozoom", "echo_zoom", 2.0),
    ("fvideoechoalpha", "echo_alpha", 0.0),
    ("nvideoechoorientation", "echo_orient", 0.0),
    ("nwavemode", "wave_mode", 0.0),
    ("badditivewaves", "wave_additive", 0.0),
    ("bwavedots", "wave_usedots", 0.0),
    ("bwavethick", "wave_thick", 0.0),
    ("bmodwavealphabyvolume", "wave_mod_alpha_by_volume", 0.0),
    ("bmaximizewavecolor", "wave_brighten", 1.0),
    ("btexwrap", "wrap", 1.0),
    ("bdarkencenter", "darken_center", 0.0),
    ("bbrighten", "brighten", 0.0),
    ("bdarken", "darken", 0.0),
    ("bsolarize", "solarize", 0.0),
    ("binvert", "invert", 0.0),
    ("fwavealpha", "wave_a", 0.8),
    ("fwavescale", "wave_scale", 1.0),
    ("fwavesmoothing", "wave_smoothing", 0.75),
    ("fwaveparam", "wave_mystery", 0.0),
    ("fmodwavealphastart", "wave_mod_alpha_start", 0.75),
    ("fmodwavealphaend", "wave_mod_alpha_end", 0.95),
    ("fwarpanimspeed", "warp_anim_speed", 1.0),
    ("fwarpscale", "warp_scale", 1.0),
    ("fzoomexponent", "zoomexp", 1.0),
    ("fshader", "fshader", 0.0),
    ("zoom", "zoom", 1.0),
    ("rot", "rot", 0.0),
    ("cx", "cx", 0.5),
    ("cy", "cy", 0.5),
    ("dx", "dx", 0.0),
    ("dy", "dy", 0.0),
    ("warp", "warp", 1.0),
    ("sx", "sx", 1.0),
    ("sy", "sy", 1.0),
    ("wave_r", "wave_r", 1.0),
    ("wave_g", "wave_g", 1.0),
    ("wave_b", "wave_b", 1.0),
    ("wave_x", "wave_x", 0.5),
    ("wave_y", "wave_y", 0.5),
    ("ob_size", "ob_size", 0.01),
    ("ob_r", "ob_r", 0.0),
    ("ob_g", "ob_g", 0.0),
    ("ob_b", "ob_b", 0.0),
    ("ob_a", "ob_a", 0.0),
    ("ib_size", "ib_size", 0.01),
    ("ib_r", "ib_r", 0.25),
    ("ib_g", "ib_g", 0.25),
    ("ib_b", "ib_b", 0.25),
    ("ib_a", "ib_a", 0.0),
    ("nmotionvectorsx", "mv_x", 12.0),
    ("nmotionvectorsy", "mv_y", 9.0),
    ("mv_dx", "mv_dx", 0.0),
    ("mv_dy", "mv_dy", 0.0),
    ("mv_l", "mv_l", 0.9),
    ("mv_r", "mv_r", 1.0),
    ("mv_g", "mv_g", 1.0),
    ("mv_b", "mv_b", 1.0),
    ("mv_a", "mv_a", 0.0), // see `parse` for older presets
    ("b1n", "blur1_min", 0.0),
    ("b2n", "blur2_min", 0.0),
    ("b3n", "blur3_min", 0.0),
    ("b1x", "blur1_max", 1.0),
    ("b2x", "blur2_max", 1.0),
    ("b3x", "blur3_max", 1.0),
    ("b1ed", "blur1_edge_darken", 0.25),
    ("bredbluestereo", "red_blue_stereo", 0.0),
];

/// Per-instance shape variables and their defaults.
pub const SHAPE_PARAMS: [(&str, f64); 22] = [
    ("x", 0.5),
    ("y", 0.5),
    ("rad", 0.1),
    ("ang", 0.0),
    ("tex_ang", 0.0),
    ("tex_zoom", 1.0),
    ("r", 1.0),
    ("g", 0.0),
    ("b", 0.0),
    ("a", 1.0),
    ("r2", 0.0),
    ("g2", 1.0),
    ("b2", 0.0),
    ("a2", 0.0),
    ("border_r", 1.0),
    ("border_g", 1.0),
    ("border_b", 1.0),
    ("border_a", 0.1),
    ("sides", 4.0),
    ("additive", 0.0),
    ("textured", 0.0),
    ("thick", 0.0),
];

pub struct Wave {
    /// Position in the file (0..3), for error messages.
    pub index: usize,
    pub samples: f64,
    pub sep: f64,
    pub spectrum: bool,
    pub dots: bool,
    pub thick: bool,
    pub additive: bool,
    pub scaling: f64,
    pub smoothing: f64,
    pub rgba: [f64; 4],
    pub init: String,
    pub per_frame: String,
    pub per_point: String,
}

pub struct Shape {
    pub index: usize,
    /// In [`SHAPE_PARAMS`] order.
    pub params: [f64; SHAPE_PARAMS.len()],
    pub instances: u32,
    pub init: String,
    pub per_frame: String,
}

pub struct Preset {
    /// In [`PARAMS`] order.
    pub params: [f64; PARAMS.len()],
    pub init: String,
    pub per_frame: String,
    pub per_pixel: String,
    /// HLSL source; empty when the preset has none.
    pub warp_shader: String,
    pub comp_shader: String,
    /// Enabled custom waves and shapes only.
    pub waves: Vec<Wave>,
    pub shapes: Vec<Shape>,
}

struct Ini(HashMap<String, String>);

impl Ini {
    fn num(&self, key: &str, default: f64) -> f64 {
        self.0
            .get(key)
            .and_then(|v| leading_number(v))
            .unwrap_or(default)
    }
    fn flag(&self, key: &str) -> bool {
        self.num(key, 0.0).round() != 0.0
    }
    fn lines(&self, prefix: &str) -> impl Iterator<Item = &str> {
        let prefix = prefix.to_owned();
        (1..).map_while(move |i| {
            let v = self.0.get(&format!("{prefix}{i}"))?;
            Some(v.strip_prefix('`').unwrap_or(v))
        })
    }
    /// Equation lines join with no separator: presets split even identifiers.
    fn code(&self, prefix: &str) -> String {
        self.lines(prefix)
            .map(|l| l.split("//").next().unwrap())
            .collect()
    }
    fn shader(&self, prefix: &str) -> String {
        let s = self.lines(prefix).collect::<Vec<_>>().join("\n");
        if s.trim().is_empty() {
            String::new()
        } else {
            s
        }
    }
}

/// Parse the number a string starts with, as C's `atof` would.
fn leading_number(s: &str) -> Option<f64> {
    let s = s.trim_start();
    let b = s.as_bytes();
    let sign = |i: usize| i + matches!(b.get(i), Some(b'+' | b'-')) as usize;
    let digits = |i: usize| i + b[i..].iter().take_while(|c| c.is_ascii_digit()).count();
    let mut end = digits(sign(0));
    if b.get(end) == Some(&b'.') {
        end = digits(end + 1);
    }
    if matches!(b.get(end), Some(b'e' | b'E')) {
        let first = sign(end + 1);
        let last = digits(first);
        // without digits, this is not an exponent
        if last > first {
            end = last;
        }
    }
    s[..end].parse().ok().filter(|v: &f64| v.is_finite())
}

/// Parse preset text. Unknown keys are ignored and missing ones take defaults,
/// so this cannot fail.
pub fn parse(text: &str) -> Preset {
    let ini = Ini(text
        .split(['\r', '\n'])
        .filter(|l| !l.starts_with(['[', ';']))
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.to_owned()))
        .collect());

    // a pixel shader version of 0 switches that shader off
    let version = ini.num("milkdrop_preset_version", 100.0);
    let shader = |prefix: &str| {
        let key = match prefix {
            _ if version < 201.0 => "psversion",
            "warp_" => "psversion_warp",
            _ => "psversion_comp",
        };
        if version >= 200.0 && ini.num(key, 2.0) >= 1.0 {
            ini.shader(prefix)
        } else {
            String::new()
        }
    };
    let waves = (0..MAX_WAVES)
        .filter(|i| ini.flag(&format!("wavecode_{i}_enabled")))
        .map(|i| {
            let k = |s: &str| format!("wavecode_{i}_{s}");
            Wave {
                index: i,
                samples: ini.num(&k("samples"), 512.0).round(),
                sep: ini.num(&k("sep"), 0.0).round(),
                spectrum: ini.flag(&k("bspectrum")),
                dots: ini.flag(&k("busedots")),
                thick: ini.flag(&k("bdrawthick")),
                additive: ini.flag(&k("badditive")),
                scaling: ini.num(&k("scaling"), 1.0),
                smoothing: ini.num(&k("smoothing"), 0.5),
                rgba: ["r", "g", "b", "a"].map(|c| ini.num(&k(c), 1.0)),
                init: ini.code(&format!("wave_{i}_init")),
                per_frame: ini.code(&format!("wave_{i}_per_frame")),
                per_point: ini.code(&format!("wave_{i}_per_point")),
            }
        })
        .collect();
    let shapes = (0..MAX_SHAPES)
        .filter(|i| ini.flag(&format!("shapecode_{i}_enabled")))
        .map(|i| Shape {
            index: i,
            params: SHAPE_PARAMS.map(|(name, default)| {
                let file_name = if name == "thick" {
                    "thickoutline"
                } else {
                    name
                };
                ini.num(&format!("shapecode_{i}_{file_name}"), default)
            }),
            instances: ini
                .num(&format!("shapecode_{i}_num_inst"), 1.0)
                .round()
                .clamp(0.0, MAX_SHAPE_INSTANCES) as u32,
            init: ini.code(&format!("shape_{i}_init")),
            per_frame: ini.code(&format!("shape_{i}_per_frame")),
        })
        .collect();

    Preset {
        params: PARAMS.map(|(key, _, default)| match key {
            // MilkDrop 1 could only switch motion vectors on or off
            "mv_a" => ini.num(key, ini.flag("bmotionvectorson") as u8 as f64),
            _ => ini.num(key, default),
        }),
        init: ini.code("per_frame_init_"),
        per_frame: ini.code("per_frame_"),
        per_pixel: ini.code("per_pixel_"),
        warp_shader: shader("warp_"),
        comp_shader: shader("comp_"),
        waves,
        shapes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn motion_vectors_follow_the_old_setting_unless_there_is_a_new_one() {
        let i = PARAMS.iter().position(|p| p.1 == "mv_a").unwrap();
        for (text, want) in [
            ("", 0.0),
            ("bMotionVectorsOn=0", 0.0),
            ("bMotionVectorsOn=1", 1.0),
            ("bMotionVectorsOn=1\nmv_a=0.25", 0.25),
        ] {
            assert_eq!(parse(text).params[i], want, "{text}");
        }
    }

    #[test]
    fn numbers_end_where_c_would_end_them() {
        for (text, want) in [
            ("5", Some(5.0)),
            (" -2.5e1x", Some(-25.0)),
            ("+.5", Some(0.5)),
            ("5.", Some(5.0)),
            ("1.2.3", Some(1.2)),
            ("1-2", Some(1.0)),
            ("1e", Some(1.0)),
            ("1e+", Some(1.0)),
            ("1E-2", Some(0.01)),
            ("1e999", None),
            ("+-1", None),
            ("-", None),
            (".", None),
            ("e5", None),
            ("", None),
        ] {
            assert_eq!(leading_number(text), want, "{text}");
        }
        // this took minutes when every length was tried in turn
        let long = "1".repeat(200) + &"-".repeat(2_000_000);
        assert!(leading_number(&long).is_some());
    }

    #[test]
    fn reads_scalars_code_and_shaders() {
        let p = parse(
            "MILKDROP_PRESET_VERSION=201\r\n[preset00]\r\nfDecay=0.5abc\r\nzoom=junk\r\n\
             per_frame_1=zo\r\nper_frame_2=om=2; // note\r\nper_frame_4=skipped\r\n\
             warp_1=`shader_body // x\r\nwarp_2=`{ }\r\n\
             wavecode_2_enabled=1\r\nwave_2_per_point1=x=0;\r\n\
             shapecode_1_enabled=1\r\nshapecode_1_num_inst=99999\r\nshapecode_1_thickOutline=1\r\n",
        );
        let param = |n| p.params[PARAMS.iter().position(|x| x.1 == n).unwrap()];
        assert_eq!((param("decay"), param("zoom")), (0.5, 1.0));
        assert_eq!(p.per_frame, "zoom=2; ");
        assert_eq!(p.warp_shader, "shader_body // x\n{ }");
        assert_eq!((p.waves.len(), p.waves[0].index), (1, 2));
        assert_eq!(p.waves[0].per_point, "x=0;");
        assert_eq!(p.shapes[0].instances, 1024);
        assert_eq!(p.shapes[0].params[21], 1.0);
    }
}
