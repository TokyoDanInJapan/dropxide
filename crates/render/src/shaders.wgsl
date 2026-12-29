// Texture coordinates have v = 0 at the top throughout.

@group(0) @binding(0) var tex: texture_2d<f32>;
@group(0) @binding(1) var samp: sampler;

struct Params {
    corners: array<vec4f, 4>,
    decay: f32,
    gamma: f32,
    echo_zoom: f32,
    echo_alpha: f32,
    echo_orient: u32,
    // bit 0 brighten, 1 darken, 2 solarize, 3 invert
    filters: u32,
    // feedback pixels for each output pixel, each way
    detail: f32,
    // while one preset replaces another: the scale and offset that turn the
    // order texture into a mix, or 0 to mix by the mesh, then half the width of
    // the lit edge in pixels
    mask: vec4f,
    // the colour of the lit edge, and how strong it is
    edge: vec4f,
}
@group(0) @binding(2) var<uniform> params: Params;

struct Screen {
    @builtin(position) pos: vec4f,
    @location(0) uv: vec2f,
    // below 1 where another preset shows through
    @location(1) alpha: f32,
}

// MilkDrop's surfaces hold 0..1. Ours are floating point, for smoother fades,
// so anything outside that range must be clamped as it is read.
fn read(uv: vec2f) -> vec3f {
    return clamp(textureSampleLevel(tex, samp, uv, 0.0).rgb, vec3f(0.0), vec3f(1.0));
}

@vertex
fn warp_vs(@location(0) pos: vec2f, @location(1) uv: vec2f, @location(2) alpha: f32) -> Screen {
    return Screen(vec4f(pos, 0.0, 1.0), uv, alpha);
}
@fragment
fn warp_fs(in: Screen) -> @location(0) vec4f {
    return vec4f(read(in.uv) * params.decay, in.alpha);
}

@vertex
fn copy_vs(@builtin(vertex_index) i: u32) -> Screen {
    let uv = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
    return Screen(vec4f(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0), uv, 1.0);
}
@fragment
fn copy_fs(in: Screen) -> @location(0) vec4f {
    return vec4f(read(in.uv), 1.0);
}

struct Coloured {
    @builtin(position) pos: vec4f,
    @location(0) uv: vec2f,
    @location(1) rgba: vec4f,
    @location(2) radius: f32,
}
@vertex
fn draw_vs(@location(0) pos: vec2f, @location(1) uv: vec2f, @location(2) rgba: vec4f,
           @location(3) radius: f32) -> Coloured {
    return Coloured(vec4f(pos, 0.0, 1.0), uv, rgba, radius);
}
@fragment
fn fill_fs(in: Coloured) -> @location(0) vec4f {
    return in.rgba;
}
// uv is the distance from the middle of a line or dot, in output pixels
@fragment
fn smooth_fs(in: Coloured) -> @location(0) vec4f {
    let cover = saturate((in.radius - length(in.uv)) * params.detail + 0.5);
    return vec4f(in.rgba.rgb, in.rgba.a * cover);
}
@fragment
fn textured_fs(in: Coloured) -> @location(0) vec4f {
    return vec4f(read(in.uv) * in.rgba.rgb, in.rgba.a);
}

// how bright the picture may get, which is above 1 only for glow
override highest: f32 = 1.0;

@vertex
fn screen_vs(@location(0) pos: vec2f, @location(2) alpha: f32) -> Screen {
    return Screen(vec4f(pos, 0.0, 1.0), pos * vec2f(0.5, -0.5) + 0.5, alpha);
}
@fragment
fn composite_fs(in: Screen) -> @location(0) vec4f {
    var c = read(in.uv);
    if params.echo_alpha > 0.001 {
        var uv = (in.uv - 0.5) / params.echo_zoom + 0.5;
        if (params.echo_orient & 1u) != 0u { uv.x = 1.0 - uv.x; }
        if (params.echo_orient & 2u) != 0u { uv.y = 1.0 - uv.y; }
        c = mix(c, read(uv), params.echo_alpha);
    }
    let bottom = mix(params.corners[0], params.corners[1], in.uv.x);
    let top = mix(params.corners[2], params.corners[3], in.uv.x);
    // the filters need values up to 1
    let most = select(highest, 1.0, params.filters != 0u);
    c = clamp(c * params.gamma * mix(top, bottom, in.uv.y).rgb, vec3f(0.0), vec3f(most));
    if (params.filters & 1u) != 0u { c = 1.0 - (1.0 - c) * (1.0 - c); }
    if (params.filters & 2u) != 0u { c = c * c; }
    if (params.filters & 4u) != 0u { c = c * (1.0 - c) * 2.0; }
    if (params.filters & 8u) != 0u { c = 1.0 - c; }
    return vec4f(c, in.alpha);
}

// While one preset replaces another, the old one is drawn first. This then
// writes how far each pixel has changed over as alpha, and the new preset is
// mixed in by that. Here `tex` holds the order in which the pixels change.
@fragment
fn mask_fs(in: Screen) -> @location(0) vec4f {
    let order = textureSampleLevel(tex, samp, in.uv, 0.0).r;
    let fine = saturate(order * params.mask.x + params.mask.y);
    return vec4f(0.0, 0.0, 0.0, select(in.alpha, fine, params.mask.x > 0.0));
}
// Once the new preset is mixed in, the picture is opaque again. A shader that
// leaves pixels out would otherwise leave the mask's alpha in them.
@fragment
fn opaque_fs(in: Screen) -> @location(0) vec4f {
    return vec4f(0.0, 0.0, 0.0, 1.0);
}
// A thin line of light where the two presets meet.
@fragment
fn edge_fs(in: Screen) -> @location(0) vec4f {
    let order = textureSampleLevel(tex, samp, in.uv, 0.0).r;
    let slope = fwidth(order);
    // how many pixels away the line is, as far as the slope here can tell
    let away = abs(order + (params.mask.y - 0.5) / params.mask.x) / max(slope, 1e-6);
    let line = saturate(1.0 - away / params.mask.z);
    return vec4f(params.edge.rgb, params.edge.a * line * line * step(1e-6, slope));
}
