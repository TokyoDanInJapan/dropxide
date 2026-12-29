//! Checks the pixels presets produce. Needs a GPU, or a software Vulkan driver.

mod common;
use common::{gpu, Offscreen};
use milkdroxide_core::blend::Kind;

const SIZE: [u32; 2] = [160, 120];
/// A preset that draws nothing and holds its picture still.
const BLANK: &str = "fDecay=1\nwarp=0\nfWaveAlpha=0\nmv_a=0\nfGammaAdj=1\n";
/// A white square, drawn on the first frame only.
const FLASH: &str = "shapecode_0_enabled=1\nshapecode_0_rad=0.4\nshapecode_0_g=1\n\
    shapecode_0_b=1\nshapecode_0_r2=1\nshapecode_0_g2=1\nshapecode_0_b2=1\n\
    shapecode_0_border_a=0\nshape_0_per_frame1=a=below(frame,1); a2=a;\n";

fn run(extra: &str, frames: usize) -> Vec<u8> {
    let text = format!("{BLANK}{extra}");
    let mut o = Offscreen::new(gpu(), &text, SIZE, true);
    assert!(o.engine.warnings.is_empty(), "{:?}", o.engine.warnings);
    o.run(frames)
}
fn pixel(img: &[u8], x: u32, y: u32) -> [u8; 3] {
    let i = ((y * SIZE[0] + x) * 4) as usize;
    img[i..i + 3].try_into().unwrap()
}

/// milkslop adds half a texel per frame, which would smear this picture.
#[test]
fn a_still_picture_stays_sharp_and_still() {
    let first = run(FLASH, 1);
    assert_eq!(pixel(&first, 80, 60), [255; 3]);
    assert_eq!(pixel(&first, 2, 2), [0; 3]);
    let later = run(FLASH, 200);
    let worst = first.iter().zip(&later).map(|(a, b)| a.abs_diff(*b)).max();
    // Mesa's software driver rounds one edge by 1/2000 of a pixel each frame
    let software = gpu().0.adapter_info().device_type == wgpu::DeviceType::Cpu;
    let limit = if software { 32 } else { 2 };
    assert!(worst.unwrap() <= limit, "changed by {worst:?}");
}

#[test]
fn decay_fades_once_per_frame() {
    let img = run(&format!("{FLASH}per_frame_1=decay=0.5;\n"), 3);
    assert!(pixel(&img, 80, 60)[0].abs_diff(64) <= 1);
}

#[test]
fn dx_moves_right_to_left_and_dy_up() {
    // sampling from further left/up moves the picture right/down
    let img = run(&format!("{FLASH}per_frame_1=dx=0.1; dy=0.1;\n"), 4);
    assert_eq!(pixel(&img, 128, 96), [255; 3]);
    assert_eq!(pixel(&img, 40, 30), [0; 3]);
}

/// Shapes and waves put 0 at the bottom, unlike per-pixel code's y.
#[test]
fn shapes_and_waves_have_y_zero_at_the_bottom() {
    let img = run(
        &format!("{FLASH}shapecode_0_x=0.25\nshapecode_0_y=0.25\n"),
        1,
    );
    assert_eq!(pixel(&img, 40, 90), [255; 3]);
    assert_eq!(pixel(&img, 40, 30), [0; 3]);

    let wave = "nWaveMode=2\nfWaveAlpha=100\nwave_y=0.75\nwave_x=0.25\nbWaveDots=1\n";
    let img = run(wave, 1);
    let lit =
        |x: u32, y: u32| (0..9u32).any(|i| pixel(&img, x + i % 3 - 1, y + i / 3 - 1)[0] > 200);
    assert!(lit(40, 30) && !lit(40, 90));
}

#[test]
fn textured_shapes_show_the_previous_frame_upright() {
    let corner = "shapecode_0_x=0.25\nshapecode_0_y=0.25\nshapecode_0_rad=0.2\n";
    let copy = "shapecode_1_enabled=1\nshapecode_1_textured=1\nshapecode_1_rad=1.5\n\
        shapecode_1_tex_zoom=0.6666667\nshapecode_1_g=1\nshapecode_1_b=1\nshapecode_1_r2=1\n\
        shapecode_1_g2=1\nshapecode_1_b2=1\nshapecode_1_border_a=0\n\
        shape_1_per_frame1=a=above(frame,0); a2=a;\n";
    let img = run(&format!("{FLASH}{corner}{copy}"), 2);
    assert_eq!(pixel(&img, 40, 90), [255; 3]);
    for (x, y) in [(40, 30), (120, 30), (120, 90)] {
        assert_eq!(pixel(&img, x, y), [0; 3]);
    }
}

#[test]
fn filters_and_borders_reach_the_screen() {
    let img = run("bInvert=1\nob_size=0.1\nob_r=1\nob_a=1\n", 1);
    assert_eq!(pixel(&img, 80, 60), [255; 3]);
    assert_eq!(pixel(&img, 1, 60), [0, 255, 255]);
    assert_eq!(pixel(&img, 80, 118), [0, 255, 255]);
}

#[test]
fn the_same_seed_gives_the_same_picture() {
    let preset = "per_frame_1=wave_r=rand(100)/100; zoom=1.02; rot=0.02;\n";
    let go = || Offscreen::new(gpu(), preset, SIZE, false).run(30);
    let a = go();
    assert_eq!(a, go());
    assert!(a.iter().step_by(4).any(|v| *v > 50));
}

/// Preset text with one custom shader, warp or comp.
fn shader(stage: &str, code: &str) -> String {
    let lines = code
        .lines()
        .zip(1..)
        .map(|(l, i)| format!("{stage}_{i}=`{l}\n"));
    format!("MILKDROP_PRESET_VERSION=201\n{}", lines.collect::<String>())
}

fn near(got: [u8; 3], want: [u8; 3]) -> bool {
    got.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 2)
}

#[test]
fn composite_shaders_see_the_screen_the_way_milkdrop_does() {
    // uv starts top left, rad is 1 in the corners, ang runs clockwise from the right
    let img = run(
        &shader("comp", "shader_body {\nret = float3(uv, rad);\n}"),
        1,
    );
    assert!(near(pixel(&img, 0, 0), [1, 1, 254]));
    assert!(near(pixel(&img, 159, 119), [254, 254, 254]));
    assert!(near(pixel(&img, 159, 0), [254, 1, 254]));
    let img = run(
        &shader("comp", "shader_body {\nret = ang / 6.2831853;\n}"),
        1,
    );
    assert!(near(pixel(&img, 80, 110), [64; 3]));
    assert!(near(pixel(&img, 80, 10), [191; 3]));
}

#[test]
fn warp_shaders_feed_back_and_their_angle_turns_the_other_way() {
    let img = run(
        &shader("warp", "shader_body {\nret = GetPixel(uv_orig) + 0.1;\n}"),
        3,
    );
    assert!(
        near(pixel(&img, 80, 60), [76; 3]),
        "{:?}",
        pixel(&img, 80, 60)
    );
    let img = run(
        &shader("warp", "shader_body {\nret = (ang > 0) * 0.4;\n}"),
        1,
    );
    assert!(
        near(pixel(&img, 40, 20), [102; 3]),
        "{:?}",
        pixel(&img, 40, 20)
    );
    assert_eq!(pixel(&img, 40, 100), [0; 3]);
}

#[test]
fn blur_spreads_light_without_changing_flat_colour() {
    // the blurred picture is of the frame before the warp, so it takes two frames
    let flat = "ob_size=1\nob_r=0.6\nob_g=0.6\nob_b=0.6\nob_a=1\nfWarpAmount=0\nb1ed=0\n";
    let comp = shader(
        "comp",
        "shader_body {\nret = float3(GetBlur1(uv).x, GetBlur2(uv).x, GetBlur3(uv).x);\n}",
    );
    let img = run(&format!("{flat}{comp}"), 3);
    assert!(
        near(pixel(&img, 80, 60), [153; 3]),
        "{:?}",
        pixel(&img, 80, 60)
    );

    let img = run(
        &format!("{FLASH}shapecode_0_rad=0.1\nfWarpAmount=0\n{comp}"),
        3,
    );
    let (centre, beside) = (pixel(&img, 80, 60), pixel(&img, 104, 60));
    assert!(centre[0] > 100 && centre[0] > centre[2]);
    assert!(beside[2] > beside[0], "{beside:?}");
    // and it stays centred
    let (l, r) = (pixel(&img, 49, 60)[2], pixel(&img, 110, 60)[2]);
    assert!(l.abs_diff(r) <= 4, "{l} {r}");
}

#[test]
fn images_can_be_supplied_and_missing_ones_are_named() {
    let text = shader("comp", "sampler sampler_leaf;\nshader_body {\nret = tex2D(sampler_leaf, uv) * texsize_leaf.x / 2;\n}");
    let mut o = common::Offscreen::new(common::gpu(), &text, SIZE, true);
    assert_eq!(o.engine.warnings, Vec::<String>::new());
    assert_eq!(o.renderer.missing_images(), ["leaf"]);
    assert_eq!(pixel(&o.run(1), 80, 60), [0; 3]);
    o.renderer
        .set_image("Leaf", [2, 2], &[200, 100, 50, 255].repeat(4))
        .unwrap();
    assert!(o.renderer.missing_images().is_empty());
    assert_eq!(pixel(&o.run(1), 80, 60), [200, 100, 50]);
    assert!(o.renderer.set_image("noise_lq", [2, 2], &[0; 16]).is_err());
}

#[test]
fn a_shader_that_will_not_compile_leaves_the_rest_of_the_preset_working() {
    let text = format!(
        "{FLASH}{}",
        shader("comp", "shader_body {\nret = nonsense;\n}")
    );
    let mut o = common::Offscreen::new(common::gpu(), &text, SIZE, true);
    assert_eq!(
        o.engine.warnings,
        ["composite shader: line 2: nonsense is not defined"]
    );
    assert_eq!(pixel(&o.run(1), 80, 60), [255; 3]);
}

/// A shader that our compiler accepts can still fail in the browser's.
#[test]
fn a_shader_that_the_gpu_refuses_is_named_and_left_out() {
    let mut o = Offscreen::new(gpu(), &grey(0.6, true), SIZE, true);
    let good = o.engine.shaders.clone();
    let mut bad = good.clone();
    bad.composite.as_mut().unwrap().wgsl += "nonsense";
    let (programs, warnings) = pollster::block_on(o.renderer.prepare(&bad));
    assert_eq!(warnings.len(), 1);
    assert!(warnings[0].starts_with("composite shader: "));
    o.renderer.set_programs(programs);
    assert_eq!(pixel(&o.run(1), 80, 60), [0; 3]);
    let (programs, warnings) = pollster::block_on(o.renderer.prepare(&good));
    assert_eq!(warnings, Vec::<String>::new());
    o.renderer.set_programs(programs);
    assert_eq!(pixel(&o.run(1), 80, 60), [153; 3]);
}

/// The warp reads the blurred pictures before they are drawn again.
#[test]
fn a_change_of_window_size_keeps_the_blurred_pictures() {
    let code = "shader_body {\nret = frame < 4 ? 0.6 : GetBlur1(uv);\n}";
    let edges = "b1ed=0\n";
    let text = format!("{}{BLANK}{edges}", shader("warp", code));
    let mut o = Offscreen::new(gpu(), &text, SIZE, true);
    let before = pixel(&o.run(8), 80, 60);
    assert!(near(before, [153; 3]), "{before:?}");
    o.renderer.resize(SIZE[0], SIZE[1] * 2);
    let after = pixel(&o.run(1), 80, 120);
    assert!(near(after, [153; 3]), "{after:?}");
}

/// Halfway through a change, each pixel should lie between the two presets.
/// All four mixes of presets with and without shaders take different paths.
#[test]
fn presets_blend_with_or_without_their_own_shaders() {
    for (from, to) in [(false, false), (false, true), (true, false), (true, true)] {
        let mut o = Offscreen::new(gpu(), &grey(0.2, from), SIZE, true);
        let start = o.run(2);
        assert!(near(pixel(&start, 80, 60), [51; 3]));
        o.blend(&grey(0.8, to), 1.0);
        let middle = o.run(30);
        assert!(!o.engine.frame.mix.is_empty());
        // where a preset has no picture of its own, the other's shows until
        // the border has faded, so allow anything that is not a hole or a flash
        for y in 0..SIZE[1] {
            for x in 0..SIZE[0] {
                let v = pixel(&middle, x, y)[0];
                assert!((20..=206).contains(&v), "{from} {to}: {v} at {x},{y}");
            }
        }
        let end = o.run(31);
        assert!(o.engine.frame.mix.is_empty());
        assert!(
            near(pixel(&end, 80, 60), [204; 3]),
            "{:?}",
            pixel(&end, 80, 60)
        );
    }
}

/// A preset whose whole picture is one shade of grey, with or without a shader.
fn grey(v: f64, own: bool) -> String {
    match own {
        true => shader("comp", &format!("shader_body {{\nret = {v};\n}}")) + BLANK,
        false => format!("{BLANK}ob_size=1\nob_r={v}\nob_g={v}\nob_b={v}\nob_a=1\n"),
    }
}

/// The darkest and brightest pixel, and the average.
fn range(img: &[u8]) -> (u8, u8, f64) {
    let values = || img.iter().step_by(4);
    let sum = values().map(|v| *v as f64).sum::<f64>();
    let (low, high) = (values().min().unwrap(), values().max().unwrap());
    (*low, *high, sum / (img.len() / 4) as f64)
}

/// The most that the line of light on the moving edge may add.
const EDGE: u8 = 52;

#[test]
fn every_pattern_goes_steadily_from_the_old_picture_to_the_new() {
    for size in [SIZE, [90, 160]] {
        for kind in Kind::ALL {
            let mut o = Offscreen::new(gpu(), &grey(0.2, true), size, true);
            o.engine.set_enhanced(true);
            o.renderer.set_detail(milkdroxide_render::ENHANCED_DETAIL);
            assert_eq!(range(&o.run(2)), (51, 51, 51.0));
            o.blend_as(&grey(0.6, true), 1.0, Some(kind));
            let fine = !Kind::CLASSIC.contains(&kind);
            let mut last = 51.0;
            let (mut frames, mut sharp, mut lit) = (0, false, false);
            loop {
                let img = o.run(1);
                let (low, high, mean) = range(&img);
                frames += 1;
                // the picture itself stays opaque
                assert!(img.iter().skip(3).step_by(4).all(|a| *a == 255));
                if o.engine.frame.mix.is_empty() {
                    // the new preset alone, with nothing left over
                    assert_eq!((low, high), (153, 153), "{kind:?}");
                    break;
                }
                if fine && o.engine.frame.mask.is_none() {
                    // a fine pattern takes a few frames to make, and until
                    // then the old preset shows alone
                    assert!((low, high) == (51, 51) && frames < 12, "{kind:?}");
                    continue;
                }
                // never a hole or a flash, and never a step back
                assert!(low >= 50 && high <= 154 + EDGE, "{kind:?}: {low} to {high}");
                assert!(mean > last - 1.0, "{kind:?}: {last} then {mean}");
                // the first and last frames are almost all one preset
                let limit = if frames == 1 { 55.0 } else { last + 10.0 };
                assert!(
                    mean < limit,
                    "{kind:?}: {last} then {mean} on frame {frames}"
                );
                // a fine pattern shows both presets untouched side by side
                sharp |= low <= 52 && high >= 152;
                lit |= high > 157;
                last = mean;
                assert!(frames < 200, "{kind:?} never ends");
            }
            assert!(last > 149.0, "{kind:?} ended from {last}");
            assert!(sharp || !fine, "{kind:?}");
            assert!(!lit || fine, "{kind:?}");
        }
    }
}

#[test]
fn fine_patterns_blend_presets_with_or_without_their_own_shaders() {
    let kinds = [Kind::Honeycomb, Kind::Raindrops, Kind::Zoom, Kind::Clock];
    for (i, (from, to)) in [(false, false), (false, true), (true, false), (true, true)]
        .into_iter()
        .enumerate()
    {
        let mut o = Offscreen::new(gpu(), &grey(0.2, from), SIZE, true);
        o.engine.set_enhanced(true);
        o.run(2);
        o.blend_as(&grey(0.6, to), 1.0, Some(kinds[i]));
        let (low, high, _) = range(&o.run(30));
        assert!(o.engine.frame.mask.is_some());
        // A preset without a shader shows the picture that both share. A shader
        // that ignores that picture leaves it dark, so expect no more of the
        // parts that have changed over than that they do not flash.
        let dark = if from && !to { 0 } else { 20 };
        assert!(
            low >= dark && high <= 155 + EDGE,
            "{from} {to}: {low} to {high}"
        );
        // another change may start before this one ends, and the picture may
        // change shape
        o.blend_as(&grey(0.4, from), 0.5, Some(kinds[3 - i]));
        o.run(10);
        o.renderer.resize(90, 160);
        o.engine.resize(90, 160);
        let (low, high, _) = range(&o.run(10));
        assert!(high <= 155 + EDGE, "{from} {to}: {low} to {high}");
        // the pattern took a few frames to make before the change began
        let (low, high, _) = range(&o.run(22));
        assert!(o.engine.frame.mix.is_empty());
        assert!(low >= 100 && high <= 104, "{from} {to}: {low} to {high}");
    }
}

#[test]
fn a_shader_that_leaves_pixels_out_still_leaves_the_picture_opaque() {
    let white = shader("comp", "shader_body {\nret = 1;\n}") + BLANK;
    // The new warp shader draws nothing at all, and the new composite shader
    // draws half the screen. Nothing reads the alpha that the warp pass leaves,
    // so only the composite pass shows here.
    let warp = shader("warp", "shader_body {\nclip(uv.x - 2);\nret = 0;\n}");
    let comp = "shader_body {\nclip(uv.y - 0.5);\nret = 1;\n}";
    let clipped = warp + &shader("comp", comp) + BLANK;
    for kind in [Kind::Plasma, Kind::Zoom] {
        let mut o = Offscreen::new(gpu(), &white, SIZE, true);
        o.engine.set_enhanced(true);
        o.run(2);
        o.blend_as(&clipped, 1.0, Some(kind));
        for frames in [25, 15] {
            let img = o.run(frames);
            // part of the picture is part way through the change
            let mix = &o.engine.frame.mix;
            assert!(mix.iter().any(|m| *m > 0.2 && *m < 0.8), "{kind:?}");
            // Where only the new preset is drawn, what it leaves out is black.
            let odd = img
                .chunks(4)
                .find(|p| p[3] != 255 || (2..254).contains(&p[0]));
            assert!(odd.is_none(), "{kind:?}: {odd:?}");
        }
    }
}

#[test]
fn blending_a_warp_shader_shows_the_old_and_new_parts() {
    let warp = |v: f64| shader("warp", &format!("shader_body {{\nret = {v};\n}}")) + BLANK;
    let mut o = Offscreen::new(gpu(), &warp(0.2), SIZE, true);
    o.run(1);
    o.blend(&warp(0.8), 1.0);
    let img = o.run(30);
    let values: Vec<_> = img.chunks(4).map(|p| p[0]).collect();
    assert!(values.iter().all(|v| (50..=205).contains(v)));
    assert!(values.iter().any(|v| *v < 60) && values.iter().any(|v| *v > 195));
    // a picture-sized change part way through must not lose the old shaders
    o.renderer.resize(200, 100);
    o.engine.resize(200, 100);
    let img = o.run(1);
    assert!(img.chunks(4).all(|p| (50..=205).contains(&p[0])));
}

#[test]
fn enhanced_lines_have_soft_edges_and_the_same_brightness() {
    // a turned square, so that its sides are jagged in Classic mode
    let outline = "shapecode_0_enabled=1\nshapecode_0_rad=0.5\nshapecode_0_ang=0.3\n\
        shapecode_0_a=0\nshapecode_0_a2=0\nshapecode_0_border_a=0.5\n";
    for thick in [0, 1] {
        let text = format!("{BLANK}fDecay=0\n{outline}shapecode_0_thickOutline={thick}\n");
        let [classic, enhanced] = [false, true].map(|enhanced| {
            let mut o = Offscreen::new(gpu(), &text, SIZE, true);
            o.engine.set_enhanced(enhanced);
            o.run(1)
        });
        let light = |img: &[u8]| img.iter().step_by(4).map(|v| *v as f64).sum::<f64>();
        let ratio = light(&enhanced) / light(&classic);
        assert!((0.85..1.25).contains(&ratio), "thick {thick}: {ratio}");
        let shades = |img: &[u8]| {
            let set: std::collections::BTreeSet<_> = img.iter().step_by(4).collect();
            set.len()
        };
        assert!(shades(&classic) < 6 && shades(&enhanced) > 20);
    }
}

#[test]
fn extra_detail_keeps_the_picture_and_what_presets_measure_in_pixels() {
    // a flat colour, a shape and a pattern measured in pixels
    let stripes = shader(
        "comp",
        "shader_body {\nret = GetPixel(uv) * 0.5 + 0.5 * (frac(uv.x * texsize.x / 16) > 0.5);\n}",
    );
    let text = format!("{BLANK}{FLASH}{stripes}");
    let mut o = Offscreen::new(gpu(), &text, SIZE, true);
    let plain = o.run(3);
    // changing part way through must not lose the shape from the first frame
    for detail in [2.0, 1.0, 1.5] {
        o.renderer.set_detail(detail);
        assert_eq!(o.renderer.size(), SIZE);
        let img = o.run(2);
        for (x, y) in [(80, 60), (85, 60), (2, 2), (10, 2), (150, 110)] {
            let (a, b) = (pixel(&plain, x, y), pixel(&img, x, y));
            assert!(near(a, b), "{detail} at {x},{y}: {a:?} {b:?}");
        }
    }
}

#[test]
fn extra_detail_softens_the_edges_of_shapes() {
    let square = "shapecode_0_enabled=1\nshapecode_0_rad=0.5\nshapecode_0_ang=0.3\n\
        shapecode_0_g=1\nshapecode_0_b=1\nshapecode_0_a=1\nshapecode_0_r2=1\n\
        shapecode_0_g2=1\nshapecode_0_b2=1\nshapecode_0_a2=1\nshapecode_0_border_a=0\n";
    let mut o = Offscreen::new(gpu(), &format!("{BLANK}fDecay=0\n{square}"), SIZE, true);
    let between = |img: &[u8]| {
        let grey = img.iter().step_by(4).filter(|v| (20..236).contains(*v));
        grey.count()
    };
    assert_eq!(between(&o.run(1)), 0);
    o.renderer.set_detail(2.0);
    assert!(between(&o.run(1)) > 100);
}

/// Such patterns would come out finer, which changes the preset's look.
#[test]
fn presets_that_compare_pixels_get_no_extra_detail() {
    let edges = "shader_body {\nret = GetPixel(uv_orig) * 0.5 + 0.1;\nret += \
        abs(GetPixel(uv_orig + texsize.zw) - GetPixel(uv_orig - texsize.zw));\n}";
    let text = format!("{BLANK}{FLASH}{}", shader("warp", edges));
    let run = |detail| {
        let mut o = Offscreen::new(gpu(), &text, SIZE, true);
        assert!(o.engine.warnings.is_empty(), "{:?}", o.engine.warnings);
        o.renderer.set_detail(detail);
        o.run(6)
    };
    assert_eq!(run(1.0), run(2.0));

    // the limit lasts until the preset has gone
    let mut o = Offscreen::new(gpu(), &text, SIZE, true);
    o.renderer.set_detail(2.0);
    assert_eq!(o.renderer.detail(), 1.0);
    o.blend(BLANK, 0.2);
    o.run(3);
    assert_eq!(o.renderer.detail(), 1.0);
    o.run(20);
    assert_eq!(o.renderer.detail(), 2.0);
}

#[test]
fn glow_lights_what_is_near_and_never_feeds_back() {
    let square = "shapecode_0_rad=0.2\n";
    let new = || Offscreen::new(gpu(), &format!("{BLANK}{FLASH}{square}"), SIZE, true);
    let plain = new().run(6);
    let mut o = new();
    o.renderer.set_glow(Some((common::FORMAT, false)));
    let glowing = o.run(3);
    // just outside the square, a corner, and the middle
    assert_eq!(pixel(&plain, 80, 75), [0; 3]);
    assert!(pixel(&glowing, 80, 75)[0] > 20);
    assert!(pixel(&glowing, 0, 0)[0] < pixel(&glowing, 80, 75)[0] / 2);
    assert_eq!(pixel(&glowing, 80, 60), [255; 3]);
    // a new size needs new textures
    o.renderer.resize(200, 100);
    o.run(1);
    o.renderer.resize(SIZE[0], SIZE[1]);
    o = new();
    o.renderer.set_glow(Some((common::FORMAT, false)));
    o.run(5);
    o.renderer.set_glow(None);
    assert_eq!(plain, o.run(1));
}

#[test]
fn glow_leaves_black_and_flat_white_alone() {
    for value in [0, 1] {
        let text = shader("comp", &format!("shader_body {{\nret = {value};\n}}"));
        let mut o = Offscreen::new(gpu(), &text, SIZE, true);
        o.renderer.set_glow(Some((common::FORMAT, false)));
        assert!(near(pixel(&o.run(1), 80, 60), [value * 255; 3]));
    }
}

#[test]
fn hdr_screens_get_highlights_brighter_than_white() {
    // half of the screen goes far beyond white
    let bright = shader("comp", "shader_body {\nret = (uv.x > 0.9) * 3;\n}");
    let standard = "bVideoEcho=0\nfGammaAdj=4\nob_size=0.2\nob_r=1\nob_a=1\n".to_owned();
    for (text, x) in [(bright, 155), (standard, 2)] {
        for hdr in [false, true] {
            let mut o = Offscreen::new(gpu(), &text, SIZE, true);
            o.format = wgpu::TextureFormat::Rgba16Float;
            o.renderer.set_glow(Some((o.format, hdr)));
            let img = o.run(2);
            let red = ((60 * SIZE[0] + x) * 8) as usize;
            // half-precision numbers: 1 is 0x3c00, 1.25 is 0x3d00 and 2 is 0x4000
            let red = u16::from_le_bytes([img[red], img[red + 1]]);
            let expected = if hdr { 0x3d00..0x4000 } else { 0x3a00..0x3c04 };
            assert!(expected.contains(&red), "hdr {hdr}: {red:x}");
        }
    }
}

/// Work out many answers in one picture. Each gets a stripe, white if right.
fn check_answers(declarations: &str, answers: &[(&str, &str)]) {
    let n = answers.len() as u32;
    assert!(n * 2 <= SIZE[0], "the stripes are too thin");
    let mut code = format!("{declarations}\nshader_body {{\nint stripe = uv.x * {n}; ret = 0;\n");
    for (i, (got, want)) in answers.iter().enumerate() {
        code += &format!("if (stripe == {i}) ret = all(abs(({got}) - ({want})) < 0.001);\n");
    }
    let img = run(&shader("comp", &(code + "}")), 1);
    for (i, (got, want)) in (0..).zip(answers) {
        let stripe = pixel(&img, (2 * i + 1) * SIZE[0] / (2 * n), 60);
        assert_eq!(stripe, [255; 3], "{got} should be {want}");
    }
}

#[test]
fn shader_functions_give_hlsls_answers() {
    // globals, so that the answers are worked out while the shader runs
    let declarations =
        "static float half_ = 0.5; static float two = 2; static float3 v = {1, 2, 3};\n\
        static float2x2 m = {1, 2, 3, 4}; static int five = 5;\n\
        static float3x3 big = {1, 2, 3, 4, 5, 6, 7, 8, 10};";
    check_answers(
        declarations,
        &[
            ("frac(-two * 0.65)", "0.7"),
            ("fmod(-5.5, two)", "-1.5"),
            ("-5.5 % two", "-1.5"),
            ("saturate(v * half_)", "float3(0.5, 1, 1)"),
            ("lerp(v, 0, half_)", "float3(0.5, 1, 1.5)"),
            ("smoothstep(0, two, half_)", "0.15625"),
            ("step(two, v)", "float3(0, 1, 1)"),
            ("clamp(v, 1.5, two)", "float3(1.5, 2, 2)"),
            ("mad(v, two, 1)", "float3(3, 5, 7)"),
            ("pow(-two, 3)", "8"),
            ("rsqrt(two * 2)", "0.5"),
            ("log2(two * 4)", "3"),
            ("log10(two * 50)", "2"),
            ("sign(-v)", "-1"),
            ("abs(-five)", "5"),
            ("degrees(3.14159265 * half_)", "90"),
            ("atan2(two, -two)", "2.3561945"),
            ("length(v.xy * two)", "4.472136"),
            ("normalize(two)", "1"),
            ("distance(v, v.zyx)", "2.828427"),
            ("dot(v, v)", "14"),
            ("dot(two, 3)", "6"),
            ("cross(v, v.zyx)", "float3(-4, 8, -4)"),
            ("reflect(v.xy, float2(0, 1))", "float2(1, -2)"),
            (
                "refract(float2(0, -1), float2(0, 1), half_)",
                "float2(0, -1)",
            ),
            ("faceforward(v, v, v)", "-v"),
            ("any(v.xy - v.xy)", "0"),
            ("all(v)", "1"),
            ("transpose(m)[0]", "float2(1, 3)"),
            ("determinant(m)", "-2"),
            // whole numbers divide and shift as whole numbers
            ("five / 2", "2"),
            ("five << 2 | 1", "21"),
            ("(five >> 1) ^ 3", "1"),
            ("~five & 7", "2"),
            // a vector on the left is a row, and on the right a column
            ("mul(v.xy, m)", "float2(7, 10)"),
            ("mul(m, v.xy)", "float2(5, 11)"),
            ("mul(m, m)[1]", "float2(15, 22)"),
            ("mul(v, v)", "14"),
            ("mul(v, two)", "float3(2, 4, 6)"),
            ("(m * m)[1]", "float2(9, 16)"),
            ("(-m)[0]", "float2(-1, -2)"),
            ("m._12_m11", "float2(2, 4)"),
            ("((float2x2)float4(1, 2, 3, 4))[1]", "float2(3, 4)"),
            ("((float4)m).zw", "float2(3, 4)"),
            ("((float2x2)big)[1]", "float2(4, 5)"),
            ("(two > 1 ? m : m * 2)[1]", "float2(3, 4)"),
            ("v > 1.5 ? v : 0", "float3(0, 2, 3)"),
            ("v.x.xxx + v.rgb", "float3(2, 3, 4)"),
            ("float3x3(v, v.zyx, 7, 8, 9)[1]", "float3(3, 2, 1)"),
            ("v[five]", "3"),
        ],
    );
}

#[test]
fn shader_assignments_give_hlsls_answers() {
    let declarations = "static int calls = 0;\n\
        float next() { calls++; return calls; }\n\
        float2x2 turned(float2x2 m) { m[0].yx = m[0]; m._22 = 9; return m; }\n\
        float bits(int a) { a <<= 3; a |= 1; a &= 25; a ^= 2; a >>= 1; a %= 8; return a; }\n\
        float2 steps(int a) { int b = a++ + 1; int c = --a - b--; return float2(b, c); }\n\
        float listed() { float3 a; a = {1, 2, 3}; a.zy.x /= 2; a.xy -= 1; return dot(a, 1); }\n\
        float comma() { int a, b; for (a = 0, b = 9; a < b; a++, b--) { } return a; }\n\
        float looped() { float a = 0; do { a += 1; if (a < 3) continue; } while (a < 5); return a; }";
    check_answers(
        declarations,
        &[
            ("next() + next() * 10", "21"),
            ("turned(float2x2(1, 2, 3, 4))[0]", "float2(2, 1)"),
            ("turned(1)[1]", "float2(1, 9)"),
            ("bits(5)", "5"),
            ("steps(5)", "float2(5, -1)"),
            ("listed()", "2.5"),
            ("comma()", "5"),
            ("looped()", "5"),
        ],
    );
}

#[test]
fn every_way_of_reading_a_texture_works() {
    let reads = [
        ("tex2D(sampler_pc_leaf, float2(0.25, 1))", "red"),
        ("tex2D(sampler_pc_leaf, float2(1.25, 1))", "green"),
        ("tex2D(sampler_pw_leaf, float2(1.25, 1))", "red"),
        ("tex2D(sampler_fc_leaf, 0.5)", "(red + green) / 2"),
        ("tex2Dlod(sampler_pc_leaf, float4(0.75, 1, 0, 0))", "green"),
        ("tex2Dbias(sampler_pc_leaf, float4(0.75, 1, 0, 0))", "green"),
        ("tex2Dproj(sampler_pc_leaf, float4(0.5, 1, 0, 2))", "red"),
        ("tex2Dproj(sampler_pc_leaf, float4(1.5, 1, 0, 2))", "green"),
        ("tex2Dgrad(sampler_pc_leaf, float2(0.75, 1), 0, 0)", "green"),
        ("tex2D(sampler_pc_leaf, float2(0.25, 1), 0, 0)", "red"),
        ("tex2D(sampler_pc_rand00_le, float2(0.75, 1))", "green"),
        ("texsize_leaf", "float4(2, 1, 0.5, 1)"),
    ];
    let mut code = "sampler sampler_pc_leaf; sampler sampler_pw_leaf; sampler sampler_fc_leaf;\n\
        sampler sampler_pc_rand00_le; float4 texsize_leaf;\n\
        static float4 red = {1, 0, 0, 1}; static float4 green = {0, 1, 0, 1};\n\
        shader_body {\nret = 1;\n"
        .to_owned();
    for (i, (got, want)) in reads.iter().enumerate() {
        let n = reads.len();
        code += &format!("if ((int)(uv.x * {n}) == {i}) ret = all(abs({got} - {want}) < 0.01);\n");
    }
    let text = shader("comp", &(code + "}"));
    let mut o = Offscreen::new(gpu(), &text, SIZE, true);
    assert_eq!(o.engine.warnings, Vec::<String>::new());
    o.renderer
        .set_image("leaf", [2, 1], &[255, 0, 0, 255, 0, 255, 0, 255])
        .unwrap();
    assert!(o.renderer.missing_images().is_empty());
    let img = o.run(1);
    for (i, (got, want)) in (0..).zip(reads) {
        let x = (2 * i + 1) * SIZE[0] / (2 * reads.len() as u32);
        assert_eq!(pixel(&img, x, 60), [255; 3], "{got} should be {want}");
    }
}

#[test]
fn images_of_the_wrong_size_are_refused() {
    let mut o = Offscreen::new(gpu(), BLANK, SIZE, true);
    for (size, bytes) in [([0, 1], 0), ([1 << 20, 1], 4 << 20), ([2, 2], 15)] {
        let error = o.renderer.set_image("leaf", size, &vec![0; bytes]);
        assert!(error.is_err(), "{size:?}");
    }
}

#[test]
fn a_change_of_window_size_keeps_the_glow() {
    // how much of the screen the square and its glow cover
    let lit = |glow| {
        let mut o = Offscreen::new(gpu(), &format!("{BLANK}{FLASH}"), SIZE, true);
        o.renderer.set_glow(glow);
        let [w, h] = SIZE.map(|n| n * 2);
        o.renderer.resize(w, h);
        o.engine.resize(w, h);
        let img = o.run(1);
        assert_eq!(img.len() as u32, w * h * 4);
        img.chunks(4).filter(|p| p[0] > 5).count() as f64 / (w * h) as f64
    };
    let (plain, glowing) = (lit(None), lit(Some((common::FORMAT, false))));
    assert!(glowing > plain + 0.1, "{plain} {glowing}");
}
