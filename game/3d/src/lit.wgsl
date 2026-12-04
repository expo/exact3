// Lit solids: physically based, metallic and roughness, in linear light with
// physical units, times illuminance in lux and the cosine. The glossy lobe is
// the glTF 2.0 metallic-roughness model's (its specification's appendix B):
// GGX distribution, height-correlated masking, the fifth-power Fresnel
// approximation. The diffuse lobe, base / pi, which a metal does not have,
// leaves that appendix's simple coupling (one minus the Fresnel term of the
// half vector, which at a grazing view returns the mirror reflection and nearly
// all the diffuse light as well): a dielectric's diffuse light is what its
// surface lets in on the way in and on the way out, (1 - F(n.l)) (1 - F(n.v))
// with its F0 of 0.04, so the term returns no more light than arrives. The sky
// lights a surface by a hemisphere for its diffuse part and by the sky in its
// mirror direction for its glossy part, each weighted by the glossy lobe's
// reflectance integrated over the hemisphere (`lit_env`, the split-sum
// approximation): the dielectric's diffuse light by one minus it.

const LIT_PI: f32 = 3.14159265;
// The lights' payload: the producer's first.
const LIT_LIGHTS: u32 = 0u;
// The largest value written: under half precision's largest finite value.
const LIT_MAX: f32 = 60000.0;

// A material, or the lights of a world (see `producer.rs` for each slot).
struct LitPayload {
    v: array<vec4f, 8>,
}
@group(1) @binding(0) var<storage, read> lit_payloads: array<LitPayload>;

struct LitOut {
    @builtin(position) position: vec4f,
    @location(0) world: vec3f,
    @location(1) normal: vec3f,
    @location(2) colour: vec4f,
    @location(3) @interpolate(flat) material: u32,
}

fn lit_rotate(q: vec4f, v: vec3f) -> vec3f {
    return v + 2.0 * cross(q.xyz, cross(q.xyz, v) + q.w * v);
}

// Whether a scale reverses handedness: an odd count of negative components.
fn lit_mirrors(s: vec3f) -> bool {
    return (s.x < 0.0) != ((s.y < 0.0) != (s.z < 0.0));
}

// A slot's pose at the frame's phase, with the later tick's scale where its
// handedness changed between the two ticks: a record is drawn in its later
// tick's class, so its scale breaks interpolation and nothing else does. The
// producer's report keeps the same rule (`Solids::drawn`).
fn lit_pose(slot: u32) -> ExactPose {
    var pose = exact_pose(slot);
    var i = slot;
    if (slot >= 0x80000000u) {
        i = exact_globals.instance_base + (slot & 0x7fffffffu);
    }
    let s0 = vec3f(exact_pose_before[i * 10u + 7u], exact_pose_before[i * 10u + 8u],
        exact_pose_before[i * 10u + 9u]);
    let s1 = vec3f(exact_pose_now[i * 10u + 7u], exact_pose_now[i * 10u + 8u],
        exact_pose_now[i * 10u + 9u]);
    if (lit_mirrors(s0) != lit_mirrors(s1)) {
        pose.scale = s1;
    }
    return pose;
}

@vertex
fn lit_vertex(@location(0) at: vec3f, @location(1) normal: vec3f,
    @location(2) colour: vec4f, @builtin(instance_index) instance: u32) -> LitOut {
    let record = exact_record(instance);
    let pose = lit_pose(record.pose);
    var out: LitOut;
    out.world = exact_world(pose, at);
    out.position = exact_clip(out.world);
    // A normal goes by the cofactor of the pose's scale, turned outward again
    // where the scale mirrors: finite for a solid flattened along an axis. A
    // mirrored owner's solid is drawn from its triangles reversed, so
    // `front_facing` still names the face this normal leaves.
    let s = pose.scale;
    let outward = select(1.0, -1.0, lit_mirrors(s));
    out.normal = lit_rotate(pose.rotation, normal * vec3f(s.y * s.z, s.x * s.z, s.x * s.y) * outward);
    out.colour = colour;
    out.material = record.payload;
    return out;
}

fn lit_det(a: vec3f, b: vec3f, c: vec3f) -> f32 {
    return dot(a, cross(b, c));
}

// The vector orthogonal to three of four dimensions.
fn lit_cross4(a: vec4f, b: vec4f, c: vec4f) -> vec4f {
    return vec4f(lit_det(a.yzw, b.yzw, c.yzw), -lit_det(a.xzw, b.xzw, c.xzw),
        lit_det(a.xyw, b.xyw, c.xyw), -lit_det(a.xyz, b.xyz, c.xyz));
}

// The camera, from the pass's matrix: the point clip x, y and w all vanish at.
// Its w is zero for an orthographic lens, and its xyz then points at the camera.
fn lit_eye() -> vec4f {
    let m = transpose(exact_globals.view_proj);
    let e = lit_cross4(m[0], m[1], m[3]);
    return select(e, -e, dot(m[2], e) < 0.0);
}

// The world point, homogeneous, that lands at normalized x, y and depth z.
fn lit_point(m: mat4x4f, x: f32, y: f32, z: f32) -> vec4f {
    let p = lit_cross4(m[0] - x * m[3], m[1] - y * m[3], m[2] - z * m[3]);
    return select(p, -p, dot(m[3], p) < 0.0);
}

fn lit_sky(d: vec3f) -> vec3f {
    let l = lit_payloads[LIT_LIGHTS].v;
    if (d.y >= 0.0) {
        return mix(l[5].rgb, l[4].rgb, sqrt(d.y));
    }
    return mix(l[5].rgb, l[6].rgb, sqrt(-d.y));
}

// What the hemisphere around a normal gives a diffuse surface: the ground's
// below, the mean of zenith and horizon above.
fn lit_hemisphere(y: f32) -> vec3f {
    let l = lit_payloads[LIT_LIGHTS].v;
    return mix(l[6].rgb, (l[4].rgb + l[5].rgb) * 0.5, 0.5 + 0.5 * y);
}

// The glossy lobe's reflectance integrated over the hemisphere, as a scale A
// and a bias B of F0, fitted to this lobe's integral (`tests/glossy.rs` makes
// the fit and holds it within 0.02 of the integral, from n.v at the floor to
// one). With t = n.v / (n.v + r^2) for the perceptual roughness r, the whole
// A + B is a cubic in r and t, and B is (1 - n.v)^5 times another: each column
// of a matrix is a power of t, each row of a column a power of r. The whole is
// held to [0, 1] and B to [0, A + B]: no material reflects more than it
// receives, and a dielectric's diffuse weight is never negative.
const LIT_E = mat4x4f(1.01113, -0.05792, 0.05971, -0.01792, -0.63757, 3.07180, -5.74946,
    0.67214, 1.07564, -7.99081, 13.19774, -2.37705, -0.41998, 4.57494, -4.48335, -2.54397);
const LIT_B = mat4x4f(1.10273, -3.00517, 2.79416, -0.83250, -0.58102, 4.84396, -9.30897,
    5.02069, 0.50836, -3.63988, 3.88739, 0.19293, -0.02915, 2.77407, -1.70233, 0.31068);

fn lit_env(rough: f32, nv: f32) -> vec2f {
    let t = nv / (nv + rough * rough);
    let r = vec4f(1.0, rough, rough * rough, rough * rough * rough);
    let p = vec4f(1.0, t, t * t, t * t * t);
    let k = 1.0 - nv;
    let e = clamp(dot(r, LIT_E * p), 0.0, 1.0);
    let b = clamp(k * k * k * k * k * dot(r, LIT_B * p), 0.0, e);
    return vec2f(e - b, b);
}

// What a dielectric (F0 0.04) reflects of light at a cosine `x` to its normal.
fn lit_fresnel(x: f32) -> f32 {
    let k = 1.0 - x;
    let k2 = k * k;
    return 0.04 + 0.96 * k2 * k2 * k;
}

fn lit_direct(n: vec3f, v: vec3f, l: vec3f, lux: vec3f, base: vec3f, metallic: f32,
    alpha: f32) -> vec3f {
    let nl = dot(n, l);
    if (nl <= 0.0) {
        return vec3f(0.0);
    }
    let h = normalize(l + v);
    let nv = max(dot(n, v), 1e-4);
    let nh = max(dot(n, h), 0.0);
    let k = 1.0 - max(dot(v, h), 0.0);
    let a2 = alpha * alpha;
    let dd = nh * nh * (a2 - 1.0) + 1.0;
    let distribution = a2 / (LIT_PI * dd * dd);
    let visible = 0.5 / (nl * sqrt(nv * nv * (1.0 - a2) + a2) + nv * sqrt(nl * nl * (1.0 - a2) + a2));
    let k5 = k * k * k * k * k;
    let f0 = mix(vec3f(0.04), base, metallic);
    let fresnel = f0 + (vec3f(1.0) - f0) * k5;
    let into = (1.0 - lit_fresnel(nl)) * (1.0 - lit_fresnel(nv));
    let diffuse = (1.0 - metallic) * into * base / LIT_PI;
    return (diffuse + distribution * visible * fresnel) * lux * nl;
}

// Where the ray through a fragment starts: the camera under a perspective lens;
// under an orthographic one, the point on the camera's plane the fragment lies
// before, which the render core's orthographic depth puts at one half.
fn lit_origin(e: vec4f, world: vec3f) -> vec3f {
    if (e.w > 0.0) {
        return e.xyz / e.w;
    }
    let clip = exact_globals.view_proj * vec4f(world, 1.0);
    let m = transpose(exact_globals.view_proj);
    let p = lit_point(m, clip.x / clip.w, clip.y / clip.w, 0.5);
    return p.xyz / p.w;
}

// The direction toward the camera from a fragment.
fn lit_toward_eye(world: vec3f) -> vec3f {
    let e = lit_eye();
    return normalize(e.xyz - world * e.w);
}

// The unit normal of the face a fragment is on, out of its front or its back as
// it shows; toward the camera where the normal has no length.
fn lit_normal(in: LitOut, front: bool) -> vec3f {
    if (dot(in.normal, in.normal) < 1e-30) {
        return lit_toward_eye(in.world);
    }
    let n = normalize(in.normal);
    return select(-n, n, front);
}

// `sun`: the share of the sun's light that reaches the fragment.
fn lit_shade(in: LitOut, front: bool, sun: f32) -> vec4f {
    let m = lit_payloads[in.material].v;
    let l = lit_payloads[LIT_LIGHTS].v;
    let base = m[0].rgb * in.colour.rgb;
    let metallic = m[1].w;
    let rough = clamp(m[2].x, 0.045, 1.0);
    let alpha = rough * rough;
    let e = lit_eye();
    let v = lit_toward_eye(in.world);
    let n = lit_normal(in, front);
    var c = m[1].rgb;
    c += lit_direct(n, v, l[0].xyz, l[1].rgb * l[0].w, base, metallic, alpha) * sun;
    c += lit_direct(n, v, l[2].xyz, l[3].rgb * l[2].w, base, metallic, alpha);
    let nv = max(dot(n, v), 0.0001);
    let r = reflect(-v, n);
    let glossy = mix(lit_sky(r), lit_hemisphere(r.y), rough);
    let ab = lit_env(rough, nv);
    let f0 = mix(vec3f(0.04), base, metallic);
    // What a dielectric reflects of the sky; its diffuse light is the rest.
    let ed = 0.04 * ab.x + ab.y;
    let diffuse = (1.0 - metallic) * (1.0 - ed) * base * lit_hemisphere(n.y);
    let ambient = diffuse + glossy * (f0 * ab.x + ab.y);
    c += ambient * l[4].w;
    // Fog by distance, thinning with height, along the ray from its origin.
    let eye = lit_origin(e, in.world);
    let far = distance(in.world, eye);
    var optical = l[5].w * far;
    let k = max(l[6].w * (in.world.y - eye.y), -80.0);
    if (l[6].w > 0.0) {
        var spread = 1.0;
        if (abs(k) > 0.0001) {
            spread = (1.0 - exp(-k)) / k;
        }
        optical = l[5].w * exp(-l[6].w * (eye.y - l[7].x)) * far * spread;
    }
    c = mix(c, l[5].rgb, 1.0 - exp(-optical));
    return vec4f(min(c, vec3f(LIT_MAX)), 1.0);
}

@fragment
fn lit_opaque(in: LitOut, @builtin(front_facing) front: bool) -> @location(0) vec4f {
    return lit_shade(in, front, 1.0);
}

// Whether a cut-out keeps a fragment: one test for colour and depth.
fn lit_kept(in: LitOut) -> bool {
    return lit_payloads[in.material].v[0].a * in.colour.a >= lit_payloads[in.material].v[2].y;
}

@fragment
fn lit_cutout(in: LitOut, @builtin(front_facing) front: bool) -> @location(0) vec4f {
    if (!lit_kept(in)) {
        discard;
    }
    return lit_shade(in, front, 1.0);
}

// A cut-out's shape in depth.
@fragment
fn lit_cutout_depth(in: LitOut) {
    if (!lit_kept(in)) {
        discard;
    }
}

struct LitSky {
    @builtin(position) position: vec4f,
}

// One triangle over the whole target, at the far plane.
@vertex
fn lit_sky_vertex(@location(0) at: vec2f) -> LitSky {
    var out: LitSky;
    out.position = vec4f(at, 0.0, 1.0);
    return out;
}

@fragment
fn lit_sky_fragment(in: LitSky) -> @location(0) vec4f {
    // Left clear for a post effect that paints the sky under what is drawn here.
    if (lit_payloads[LIT_LIGHTS].v[7].y > 0.5) {
        return vec4f(0.0);
    }
    let size = exact_globals.viewport;
    let x = in.position.x / size.x * 2.0 - 1.0;
    let y = 1.0 - in.position.y / size.y * 2.0;
    let m = transpose(exact_globals.view_proj);
    let far = lit_point(m, x, y, 0.0);
    let near = lit_point(m, x, y, 1.0);
    let d = normalize(far.xyz * near.w - near.xyz * far.w);
    var c = lit_sky(d);
    let l = lit_payloads[LIT_LIGHTS].v;
    if (l[0].w > 0.0 && l[1].w > 0.0 && dot(d, l[0].xyz) > cos(l[1].w)) {
        c += l[1].rgb * l[0].w / (LIT_PI * l[1].w * l[1].w);
    }
    return vec4f(min(c, vec3f(LIT_MAX)), 1.0);
}
