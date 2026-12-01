// A model's shared material, optionally overridden for one instance.
fn model_material(in: LitOut) -> array<vec4f, 8> {
    var m = lit_payloads[in.material].v;
    if (in.over != 0u) {
        let o = lit_payloads[in.over].v;
        if (m[2].w == o[2].w) {
            let flags = u32(o[3].x);
            if ((flags & 1u) != 0u) { m[0] = o[0]; }
            if ((flags & 2u) != 0u) { m[1] = vec4f(o[1].rgb, m[1].w); }
            if ((flags & 12u) != 0u) {
                m[1].w = select(m[1].w, o[1].w, (flags & 4u) != 0u);
                m[2].x = select(m[2].x, o[2].x, (flags & 8u) != 0u);
            }
        }
    }
    return m;
}

fn model_axis(v: f32, wrap: u32, size: f32) -> f32 {
    if (wrap == 1u) { return fract(v); }
    let folded = select(v, 1.0 - abs(fract(v * 0.5) * 2.0 - 1.0), wrap == 2u);
    return clamp(folded, 0.5 / size, 1.0 - 0.5 / size);
}

fn model_uv(uv: vec2f, address: u32, size: f32) -> vec2f {
    return vec2f(model_axis(uv.x, address & 3u, size), model_axis(uv.y, address >> 2u, size));
}

// glTF 2.0 §§5.22.1–2, 5.22.5, 5.19.7–8 and 5.21.3. The colour
// pools decode sRGB; the metallic, roughness and occlusion channels are linear.
fn model_surface(in: LitOut) -> array<vec4f, 8> {
    var m = model_material(in);
    let dx = dpdx(in.uv);
    let dy = dpdy(in.uv);
    // glTF 2.0 §5.22.5: B is metallic and G is roughness.
    let mr = model_texel(in.uv, m[5].y, dx, dy);
    m[1].w *= mr.b;
    m[2].x *= mr.g;
    // glTF 2.0 §5.19.7: emissive RGB modulates the linear emission.
    m[1] = vec4f(m[1].rgb * model_texel(in.uv, m[5].z, dx, dy).rgb, m[1].w);
    // glTF 2.0 §§5.19.6, 5.21.3: R attenuates indirect light at the stated strength.
    m[5].w = mix(1.0, model_texel(in.uv, m[5].w, dx, dy).r, m[6].y);
    return m;
}

// glTF 2.0 §§5.19.5, 5.20.3, 5.19.11. Recover the orthonormal tangent frame
// from the position and UV gradients, preserving mirrored texture coordinates.
fn model_normal(in: LitOut, front: bool, slot: f32, scale: f32) -> vec3f {
    let face = lit_normal(in, front);
    let dx = dpdx(in.uv);
    let dy = dpdy(in.uv);
    let px = dpdx(in.world);
    let py = dpdy(in.world);
    let det = dx.x * dy.y - dy.x * dx.y;
    if (slot == 0.0 || abs(det) <= 1e-6 * length(dx) * length(dy)) { return face; }
    let n = select(-face, face, front);
    let du = (px * dy.y - py * dx.y) * sign(det);
    let dv = (py * dx.x - px * dy.x) * sign(det);
    let t = du - n * dot(n, du);
    let b = cross(n, t);
    let handed = dot(b, dv);
    if (dot(t, t) < 1e-30 || handed == 0.0) { return face; }
    let sample = model_texel(in.uv, slot, dx, dy).rgb * 2.0 - 1.0;
    let world = normalize(t) * (scale * sample.x) + normalize(b) * (sign(handed) * scale * sample.y) + n * sample.z;
    if (dot(world, world) < 1e-30) { return face; }
    return normalize(world) * select(-1.0, 1.0, front);
}

// glTF 2.0 §§5.22.1–2: base colour modulates the vertex colour and base factor.
// Cut-out depth and blended coverage read only its alpha.
fn model_picture(in: LitOut) -> vec4f {
    let p = lit_payloads[in.material].v[3];
    return model_texel(in.uv, p.x * 4096.0 + p.y * 16.0 + p.z, dpdx(in.uv), dpdy(in.uv));
}
