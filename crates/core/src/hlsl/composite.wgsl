@vertex
fn vs(@location(0) pos: vec2f, @location(2) alpha: f32) -> Screen {
    return Screen(vec4f(pos, 0.0, 1.0), (pos * vec2f(0.5, -0.5) + 0.5).xyxy, alpha);
}
@fragment
fn fs(in: Screen) -> @location(0) vec4f {
    in_uv = in.uv;
    // unlike the warp, ang turns clockwise from 0 to 2 pi, and rad is 1 in the corners
    let p = (in.uv.xy * 2.0 - 1.0) * u.c[0].xy;
    let ang = atan2(p.y, p.x);
    in_rad_ang = vec2f(length(p) / length(u.c[0].xy), select(ang, ang + 6.2831853, ang < 0.0));
    let bottom = mix(u.hue[0], u.hue[1], in.uv.x);
    let top = mix(u.hue[2], u.hue[3], in.uv.x);
    in_vDiffuse = mix(top, bottom, in.uv.y);
    return vec4f(finish().rgb, in.alpha);
}
