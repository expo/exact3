// Work on display-referred tones after the tone curve, before the HUD.
fn neighbour(at: vec2i, last: vec2i) -> vec3f {
    return sqrt(max(textureLoad(post_colour, clamp(at, vec2i(0), last), 0).rgb, vec3f(0)));
}

fn effect(colour: vec4f, depth: vec4f, size: vec2f, point: vec2f, p: array<vec4f,8>) -> vec4f {
    if (p[0].x <= 0.0) { return colour; }
    let last = vec2i(size) - vec2i(1);
    let at = vec2i(point * size);
    let c = sqrt(max(colour.rgb, vec3f(0)));
    let a = neighbour(at - vec2i(1, 0), last);
    let b = neighbour(at + vec2i(1, 0), last);
    let u = neighbour(at - vec2i(0, 1), last);
    let v = neighbour(at + vec2i(0, 1), last);
    let weights = vec3f(0.2126, 0.7152, 0.0722);
    let energy = vec2f(dot(abs(a-c) + abs(b-c), weights), dot(abs(u-c) + abs(v-c), weights));
    let peak = max(energy.x, energy.y);
    if (peak < 0.06) { return colour; }
    let amount = 0.22 * p[0].x * smoothstep(0.06, 0.29, peak);
    let w = amount * energy / (energy.x + energy.y);
    let result = c + w.x * (a + b - 2.0*c) + w.y * (u + v - 2.0*c);
    return vec4f(result*result, colour.a);
}
