// The lens, in scene light: red and blue parting toward the corners, and darker
// corners.
fn ln_load(at: vec2f, size: vec2f) -> vec3f {
    let limit = vec2i(size) - vec2i(1);
    return textureLoad(post_colour, clamp(vec2i(at * size), vec2i(0), limit), 0).rgb;
}

fn effect(colour: vec4f, depth: vec4f, size: vec2f, point: vec2f, p: array<vec4f, 8>) -> vec4f {
    let fringe_px = p[0].x;
    let dark = p[1].x;
    let aspect = size.x / size.y;
    let centred = point - vec2f(0.5);
    let reach = length(centred * vec2f(aspect, 1.0));
    // Red outward, blue inward, more toward the corners.
    let shift = centred * (fringe_px * reach * reach * 4.0) / size * size.y / 1080.0;
    var rgb = vec3f(ln_load(point + shift, size).r, colour.g, ln_load(point - shift, size).b);
    rgb *= 1.0 - dark * smoothstep(0.38, 1.0, reach);
    return vec4f(rgb, colour.a);
}
