// MilkDrop's blur: a wide horizontal pass, then a narrower vertical one.
// Each sample falls between two texels, so filtering averages them for free.

struct Blur {
    scale: f32,
    bias: f32,
    edge_darken: f32,
    // of what is being blurred, ignoring any extra detail
    width: f32,
}
@group(0) @binding(0) var tex: texture_2d<f32>;
@group(0) @binding(1) var samp: sampler;
@group(0) @binding(2) var<uniform> blur: Blur;

struct Screen {
    @builtin(position) pos: vec4f,
    @location(0) uv: vec2f,
}
@vertex
fn vs(@builtin(vertex_index) i: u32) -> Screen {
    let uv = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
    return Screen(vec4f(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0), uv);
}

fn limit(c: vec3f) -> vec3f {
    return min(max(c, vec3f(0.0)), vec3f(1.0));
}
fn pair(uv: vec2f, step: vec2f) -> vec3f {
    return limit(textureSampleLevel(tex, samp, uv + step, 0.0).rgb)
        + limit(textureSampleLevel(tex, samp, uv - step, 0.0).rgb);
}

@fragment
fn across(in: Screen) -> @location(0) vec4f {
    let x = vec2f(1.0 / blur.width, 0.0);
    let sum = pair(in.uv, x * 0.974359) * 7.8
        + pair(in.uv, x * 2.90625) * 6.4
        + pair(in.uv, x * 4.774194) * 3.1
        + pair(in.uv, x * 6.6) * 1.0;
    return vec4f(limit(sum / 36.6 * blur.scale + blur.bias), 1.0);
}
@fragment
fn down(in: Screen) -> @location(0) vec4f {
    let y = vec2f(0.0, 1.0 / f32(textureDimensions(tex).y));
    let sum = pair(in.uv, y * 0.901408) * 14.2 + pair(in.uv, y * 2.487805) * 4.1;
    let edge = min(min(in.uv.x, in.uv.y), 1.0 - max(in.uv.x, in.uv.y));
    let dark = mix(1.0, saturate(sqrt(max(edge, 0.0)) * 5.0), blur.edge_darken);
    return vec4f(limit(sum / 36.6 * dark), 1.0);
}
