const AGX_MIN_EV: f32 = -12.47393;
const AGX_MAX_EV: f32 = 4.026069;

const AGX_INSET: mat3x3f = mat3x3f(
    0.842479062253094, 0.0423282422610123, 0.0423756549057051,
    0.0784335999999992, 0.878468636469772, 0.0784336,
    0.0792237451477643, 0.0791661274605434, 0.879142973793104,
);

const AGX_OUTSET: mat3x3f = mat3x3f(
    1.19687900512017, -0.0528968517574562, -0.0529716355144438,
    -0.0980208811401368, 1.15190312990417, -0.0980434501171241,
    -0.0990297440797205, -0.0989611768448433, 1.15107367264116,
);

fn agx_poly(t: vec3f) -> vec3f {
    let t2 = t * t;
    let t4 = t2 * t2;
    return 15.5 * t4 * t2
        - 40.14 * t4 * t
        + 31.96 * t4
        - 6.868 * t2 * t
        + 0.4298 * t2
        + 0.1191 * t
        - vec3f(0.00232);
}

fn agx_contrast(v: vec3f, k: f32) -> vec3f {
    let u = clamp(v, vec3f(0.0), vec3f(1.0));
    let e = max(k, 0.01);
    let lo = 0.5 * pow(max(2.0 * u, vec3f(1e-6)), vec3f(e));
    let hi = vec3f(1.0) - 0.5 * pow(max(2.0 * (vec3f(1.0) - u), vec3f(1e-6)), vec3f(e));
    let mid = select(lo, hi, u >= vec3f(0.5));
    return select(select(mid, vec3f(0.0), u <= vec3f(0.0)), vec3f(1.0), u >= vec3f(1.0));
}

fn agx_srgb_to_linear(s: vec3f) -> vec3f {
    return select(
        s / 12.92,
        pow((s + vec3f(0.055)) / 1.055, vec3f(2.4)),
        s > vec3f(0.04045),
    );
}

fn effect(colour: vec4f, depth: vec4f, size: vec2f, point: vec2f, p: array<vec4f, 8>) -> vec4f {
    let hdr = select(vec3f(0.0), min(colour.rgb, vec3f(60000.0)), colour.rgb >= vec3f(0.0));
    let exposed = hdr * exp2(clamp(p[0].x, -12.0, 12.0));
    let inset = max(AGX_INSET * exposed, vec3f(1e-10));
    let ev = clamp(log2(inset), vec3f(AGX_MIN_EV), vec3f(AGX_MAX_EV));
    let norm = (ev - vec3f(AGX_MIN_EV)) / (AGX_MAX_EV - AGX_MIN_EV);
    let curved = agx_poly(norm);
    let outset = clamp(AGX_OUTSET * curved, vec3f(0.0), vec3f(1.0));
    let contrasted = agx_contrast(outset, p[1].x);
    let power = 1.0 + max(p[3].x, 0.0) * 0.35;
    let punched = select(
        pow(max(contrasted, vec3f(1e-6)), vec3f(power)),
        vec3f(0.0),
        contrasted <= vec3f(0.0),
    );
    let luma = dot(punched, vec3f(0.2126, 0.7152, 0.0722));
    let graded = clamp(mix(vec3f(luma), punched, max(p[2].x, 0.0)), vec3f(0.0), vec3f(1.0));
    return vec4f(agx_srgb_to_linear(graded), colour.a);
}
