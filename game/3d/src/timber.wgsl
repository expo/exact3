
// Orient the grain along the board. Filter each octave by its projected
// width so the fine fibres disappear first at a grazing angle.
fn fx_timber(input: FxSurface, p: vec3f, footprint: vec3f, pat: u32, amount: f32) -> FxSurface {
    var s = input;
    let axis = select(select(vec3f(0,0,1), vec3f(0,1,0), pat == 10u), vec3f(1,0,0), pat == 9u);
    // A changing shading normal must never move the fibres on curved posts.
    let side = abs(cross(axis, s.normal));
    let across = select(axis.yzx, axis.zxy, dot(side,axis.zxy) > dot(side,axis.yzx));
    let u = dot(p,axis);
    let v = dot(p,across);
    let width = dot(footprint, abs(across));
    let knot = fx_noise2(vec2f(u * 2.8, v * 7.0));
    let w = v + 0.014 * knot + 0.036 * fx_noise2(vec2f(u * 0.91, v * 3.0));
    let band = (fx_noise2(vec2f(u * 1.35, w * 46.0)) - 0.5) * (1.0 - smoothstep(0.006, 0.028, width));
    let ring = sin(w * 475.0 + knot * 2.7) * (1.0 - smoothstep(0.002, 0.009, width));
    let fibre = (fx_noise2(vec2f(u * 8.0, w * 245.0)) - 0.5) * (1.0 - smoothstep(0.001, 0.005, width));
    let grain = (0.83 * band + 0.115 * ring + 0.72 * fibre) * amount;
    s.base *= vec3f(1.0) + grain * vec3f(0.73, 0.92, 1.0);
    s.roughness -= 0.22 * grain;
    let tangent = across - dot(across,s.normal) * s.normal;
    s.normal = normalize(s.normal + tangent * (0.07 * fibre + 0.016 * ring) * amount);
    return s;
}
