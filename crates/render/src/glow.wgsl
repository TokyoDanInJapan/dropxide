// Spreads light from the brightest parts of the finished picture, over itself.
// Each level is half the size of the last. Going back up, wide levels are mixed
// into narrow ones, so that light falls away smoothly at any distance.

@group(0) @binding(0) var tex: texture_2d<f32>;
@group(0) @binding(1) var samp: sampler;

struct Glow {
    strength: f32,
    // how far above white the screen may go: 0 for ordinary screens
    headroom: f32,
}
@group(0) @binding(2) var<uniform> glow: Glow;
@group(0) @binding(3) var spread: texture_2d<f32>;
@group(0) @binding(4) var widest: texture_2d<f32>;

struct Screen {
    @builtin(position) pos: vec4f,
    @location(0) uv: vec2f,
}
@vertex
fn vs(@builtin(vertex_index) i: u32) -> Screen {
    let uv = vec2f(f32((i << 1u) & 2u), f32(i & 2u));
    return Screen(vec4f(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, 0.0, 1.0), uv);
}

fn read(uv: vec2f) -> vec3f {
    return textureSampleLevel(tex, samp, uv, 0.0).rgb;
}
fn brightest(c: vec3f) -> f32 {
    return max(c.r, max(c.g, c.b));
}
// four overlapping reads around the middle, each an average of four pixels
fn shrink(uv: vec2f) -> vec3f {
    let d = 0.75 / vec2f(textureDimensions(tex));
    return 0.25 * (read(uv - d) + read(uv + d)
        + read(uv + vec2f(d.x, -d.y)) + read(uv + vec2f(-d.x, d.y)));
}

@fragment
fn first(in: Screen) -> @location(0) vec4f {
    // some presets go far past white all over, so do not let that count for more
    let c = min(shrink(in.uv), vec3f(1.0));
    return vec4f(c * smoothstep(0.35, 1.0, brightest(c)), 1.0);
}
@fragment
fn down(in: Screen) -> @location(0) vec4f {
    return vec4f(shrink(in.uv), 1.0);
}
// a 3 by 3 tent, so that the larger pixels do not show
@fragment
fn up(in: Screen) -> @location(0) vec4f {
    let d = 1.0 / vec2f(textureDimensions(tex));
    var sum = read(in.uv) * 4.0;
    sum += 2.0 * (read(in.uv + vec2f(d.x, 0.0)) + read(in.uv - vec2f(d.x, 0.0))
        + read(in.uv + vec2f(0.0, d.y)) + read(in.uv - vec2f(0.0, d.y)));
    sum += read(in.uv + d) + read(in.uv - d)
        + read(in.uv + vec2f(d.x, -d.y)) + read(in.uv + vec2f(-d.x, d.y));
    return vec4f(sum / 16.0, 0.7);
}

@fragment
fn show(in: Screen) -> @location(0) vec4f {
    let picture = read(in.uv);
    let base = min(picture, vec3f(1.0));
    // hold back where the whole neighbourhood is bright, or it would wash out
    let around = saturate(brightest(textureSampleLevel(widest, samp, in.uv, 0.0).rgb));
    let calm = (1.0 - around) * (1.0 - around);
    let light = textureSampleLevel(spread, samp, in.uv, 0.0).rgb * glow.strength * calm;
    // adding light this way never reaches white, so colours keep their hue
    var c = 1.0 - (1.0 - base) * exp(-light);
    // on screens that can show it, the light that white would have cut off
    c += (min(picture - base, vec3f(1.0)) * calm + min(light, vec3f(1.0)) * base) * glow.headroom;
    // dither, as smooth light shows steps in 8 bits
    let noise = fract(52.9829189 * fract(dot(in.pos.xy, vec2f(0.06711056, 0.00583715))));
    return vec4f(c + (noise - 0.5) / 255.0, 1.0);
}
