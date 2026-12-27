@vertex
fn vs(@location(0) pos: vec2f, @location(1) uv: vec2f, @location(2) alpha: f32) -> Screen {
    return Screen(vec4f(pos, 0.0, 1.0), vec4f(uv, pos * vec2f(0.5, -0.5) + 0.5), alpha);
}
@fragment
fn fs(in: Screen) -> @location(0) vec4f {
    in_uv = in.uv;
    // here ang turns anticlockwise, from -pi to pi
    let p = (in.uv.zw * 2.0 - 1.0) * vec2f(u.c[0].x, -u.c[0].y);
    in_rad_ang = vec2f(length(p), atan2(p.y, p.x));
    in_vDiffuse = vec4f(1.0);
    return vec4f(finish().rgb, in.alpha);
}
