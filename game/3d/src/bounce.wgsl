
// Integral along a great-circle arc. The scale of the two rays cancels
// from both the angle and the unit axis.
fn lit_arc(a: vec3f, b: vec3f, n: vec3f) -> f32 {
    let axis = cross(a,b);
    let s = length(axis);
    if (s < 1e-10) { return 0.0; }
    return dot(n,axis) * (atan2(s,dot(a,b)) / s);
}

// Projected solid angle / pi. Integrate the visible part of each edge
// immediately and close the clipped polygon along the receiver's horizon.
fn lit_patch(p: vec3f, n: vec3f, size: vec2f) -> f32 {
    var a = p - vec3f(size.x,0.0,size.y);
    var da = dot(n,a);
    var entering = vec3f(0.0);
    var leaving = vec3f(0.0);
    var sum = 0.0;
    for (var i = 0u; i < 4u; i++) {
        let b = p + vec3f(select(size.x,-size.x,i >= 2u), 0.0, select(-size.y,size.y,i == 1u || i == 2u));
        let db = dot(n,b);
        if (da > 0.0 && db > 0.0) {
            sum += lit_arc(a,b,n);
        } else if (da > 0.0) {
            leaving = mix(a,b,da/(da-db));
            sum += lit_arc(a,leaving,n);
        } else if (db > 0.0) {
            entering = mix(a,b,da/(da-db));
            sum += lit_arc(entering,b,n);
        }
        a = b;
        da = db;
    }
    sum += lit_arc(leaving,entering,n);
    return clamp(sum / (2.0 * LIT_PI), 0.0, 1.0);
}

fn lit_bounce(world: vec3f, n: vec3f, slot: u32) -> vec3f {
    var result = vec3f(0.0);
    let patches = lit_payloads[slot].v;
    for (var i = 0u; i < 8u; i += 2u) {
        let p = patches[i].xyz - world;
        let radiance = patches[i+1u].rgb;
        let size = vec2f(patches[i].w, patches[i+1u].w);
        if (p.y >= -0.001 || any(size <= vec2f(0.0)) || all(radiance == vec3f(0.0))) { continue; }
        if (dot(n,p) + dot(abs(n.xz),size) <= 0.0) { continue; }
        result += radiance * lit_patch(p,n,size);
    }
    return result;
}
