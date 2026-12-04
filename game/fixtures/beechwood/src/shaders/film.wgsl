// The film, after tone mapping: cool shadows, warm highlights, lifted blacks, and
// a grain that changes every frame.
fn fm_hash(q: vec3f) -> f32 {
    var h = fract(q * vec3f(0.1031, 0.1030, 0.0973));
    h += dot(h, h.yxz + 33.33);
    return fract((h.x + h.y) * h.z);
}

fn effect(colour: vec4f, depth: vec4f, size: vec2f, point: vec2f, p: array<vec4f, 8>) -> vec4f {
    let amount = p[0].x;
    let frame = floor(p[1].x);
    let lean = p[2].x;
    let raise = p[3].x;
    var c = max(colour.rgb, vec3f(0.0));
    let l = dot(c, vec3f(0.2126, 0.7152, 0.0722));
    let cool = vec3f(0.93, 1.0, 1.07);
    let warm = vec3f(1.05, 1.0, 0.91);
    let tone = mix(cool, warm, smoothstep(0.04, 0.55, l));
    c *= mix(vec3f(1.0), tone, lean);
    c = c * (1.0 - raise) + vec3f(raise * 0.9, raise, raise * 1.1);
    let px = floor(point * size);
    let n = fm_hash(vec3f(px, frame)) + fm_hash(vec3f(px.yx + 19.19, frame + 7.0)) - 1.0;
    let mid = 4.0 * l * (1.0 - min(l, 1.0)) + 0.25;
    c += vec3f(n * amount * mid);
    return vec4f(max(c, vec3f(0.0)), colour.a);
}
