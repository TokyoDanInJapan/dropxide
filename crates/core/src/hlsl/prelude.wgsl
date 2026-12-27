diagnostic(off, derivative_uniformity);

struct Uniforms {
    rand_frame: vec4f,
    rand_preset: vec4f,
    c: array<vec4f, 14>,
    q: array<vec4f, 8>,
    // tint of the bottom-left, bottom-right, top-left and top-right corners
    hue: array<vec4f, 4>,
    rot: array<mat4x3f, 24>,
}
@group(0) @binding(0) var<uniform> u: Uniforms;
@group(0) @binding(1) var linear_wrap: sampler;
@group(0) @binding(2) var linear_clamp: sampler;
@group(0) @binding(3) var nearest_wrap: sampler;
@group(0) @binding(4) var nearest_clamp: sampler;

var<private> in_uv: vec4f;
var<private> in_rad_ang: vec2f;
var<private> in_vDiffuse: vec4f;
var<private> in_ret: vec3f;

struct Screen {
    @builtin(position) pos: vec4f,
    // where to read, then where on the screen this is
    @location(0) uv: vec4f,
    // below 1 where another preset shows through
    @location(1) alpha: f32,
}

// Our pictures are floating point, but presets expect values from 0 to 1.
fn picture(t: texture_2d<f32>, s: sampler, uv: vec2f) -> vec4f {
    return vec4f(min(max(textureSampleLevel(t, s, uv, 0.0).rgb, vec3f(0.0)), vec3f(1.0)), 1.0);
}
fn size_of(size: vec2u) -> vec4f {
    return vec4f(vec2f(size), 1.0 / vec2f(size));
}
// Direct3D 9 gives zero for a vector with no length.
fn normalize2(v: vec2f) -> vec2f { return v * inverseSqrt(max(dot(v, v), 1e-30)); }
fn normalize3(v: vec3f) -> vec3f { return v * inverseSqrt(max(dot(v, v), 1e-30)); }
fn normalize4(v: vec4f) -> vec4f { return v * inverseSqrt(max(dot(v, v), 1e-30)); }

// MilkDrop cuts composite shaders' colours off at 1, but glow can use the rest.
override highest: f32 = 1.0;

fn finish() -> vec4f {
    init_globals();
    in_ret = vec3f(0.0);
    shader_body();
    return vec4f(min(max(in_ret, vec3f(0.0)), vec3f(highest)), 1.0);
}
