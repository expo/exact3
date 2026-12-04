// Vertex-pulled deterministic soft-body, ribbon rope, and silk banner shader.

const SOFT_PI: f32 = 3.14159265;
const SOFT_MAX: f32 = 60000.0;

struct SoftLightPayload {
    v: array<vec4f, 8>,
}

struct SoftVertex {
    pos_u: vec4f,
    norm_v: vec4f,
    color: vec4f,
    trim: vec3f,
    flags: u32,
}

@group(1) @binding(0) var<storage, read> soft_payloads: array<SoftLightPayload>;
@group(1) @binding(1) var<storage, read> soft_vertices: array<SoftVertex>;

struct SoftOut {
    @builtin(position) position: vec4f,
    @location(0) world: vec3f,
    @location(1) normal: vec3f,
    @location(2) uv: vec2f,
    @location(3) color: vec4f,
    @location(4) trim: vec3f,
    @location(5) @interpolate(flat) flags: u32,
    @location(6) @interpolate(flat) payload: u32,
}

@vertex
fn soft_base_depth_vertex(@location(0) dummy: f32) -> @builtin(position) vec4f {
    return vec4f(dummy * 0.0, 0.0, 0.0, 1.0);
}

@vertex
fn soft_base_color_vertex(@location(0) dummy: f32) -> SoftOut {
    var out: SoftOut;
    out.position = vec4f(dummy * 0.0, 0.0, 0.0, 1.0);
    out.world = vec3f(0.0);
    out.normal = vec3f(0.0, 1.0, 0.0);
    out.uv = vec2f(0.0);
    out.color = vec4f(1.0);
    out.trim = vec3f(1.0);
    out.flags = 0u;
    out.payload = 0u;
    return out;
}

@vertex
fn soft_depth_vertex(@builtin(vertex_index) vid: u32) -> @builtin(position) vec4f {
    let v = soft_vertices[vid];
    return exact_clip(v.pos_u.xyz);
}

@vertex
fn soft_color_vertex(
    @builtin(vertex_index) vid: u32,
    @builtin(instance_index) instance: u32,
) -> SoftOut {
    let rec = exact_record(instance);
    let v = soft_vertices[vid];
    var out: SoftOut;
    out.position = exact_clip(v.pos_u.xyz);
    out.world = v.pos_u.xyz;
    out.normal = v.norm_v.xyz;
    out.uv = vec2f(v.pos_u.w, v.norm_v.w);
    out.color = v.color;
    out.trim = v.trim;
    out.flags = v.flags;
    out.payload = rec.payload;
    return out;
}

fn soft_det(a: vec3f, b: vec3f, c: vec3f) -> f32 {
    return dot(a, cross(b, c));
}

fn soft_cross4(a: vec4f, b: vec4f, c: vec4f) -> vec4f {
    return vec4f(
        soft_det(a.yzw, b.yzw, c.yzw),
        -soft_det(a.xzw, b.xzw, c.xzw),
        soft_det(a.xyw, b.xyw, c.xyw),
        -soft_det(a.xyz, b.xyz, c.xyz),
    );
}

fn soft_eye() -> vec4f {
    let m = transpose(exact_globals.view_proj);
    let e = soft_cross4(m[0], m[1], m[3]);
    return select(e, -e, dot(m[2], e) < 0.0);
}

fn soft_point(m: mat4x4f, x: f32, y: f32, z: f32) -> vec4f {
    let p = soft_cross4(m[0] - x * m[3], m[1] - y * m[3], m[2] - z * m[3]);
    return select(p, -p, dot(m[3], p) < 0.0);
}

fn soft_origin(e: vec4f, world: vec3f) -> vec3f {
    if (e.w > 0.0) {
        return e.xyz / e.w;
    }
    let clip = exact_globals.view_proj * vec4f(world, 1.0);
    let m = transpose(exact_globals.view_proj);
    let p = soft_point(m, clip.x / clip.w, clip.y / clip.w, 0.5);
    return p.xyz / p.w;
}

fn soft_toward_eye(world: vec3f) -> vec3f {
    let e = soft_eye();
    return normalize(e.xyz - world * e.w);
}

fn soft_fresnel(x: f32, f0: f32) -> f32 {
    let k = 1.0 - clamp(x, 0.0, 1.0);
    let k2 = k * k;
    return f0 + (1.0 - f0) * (k2 * k2 * k);
}

fn soft_ggx(n: vec3f, v: vec3f, l: vec3f, alpha: f32) -> f32 {
    let nl = max(dot(n, l), 0.0);
    if (nl <= 0.0) {
        return 0.0;
    }
    let nv = max(dot(n, v), 1e-4);
    let hv = l + v;
    let h = select(n, normalize(hv), dot(hv, hv) > 1e-8);
    let nh = max(dot(n, h), 0.0);
    let a2 = alpha * alpha;
    let d = nh * nh * (a2 - 1.0) + 1.0;
    let ndf = a2 / (SOFT_PI * d * d);
    let vis = 0.5 / (nl * sqrt(nv * nv * (1.0 - a2) + a2) + nv * sqrt(nl * nl * (1.0 - a2) + a2));
    return ndf * vis;
}

fn soft_direct(
    n: vec3f,
    v: vec3f,
    l: vec3f,
    lux: vec3f,
    base: vec3f,
    metallic: f32,
    alpha: f32,
    clearcoat: f32,
) -> vec3f {
    let nl = dot(n, l);
    if (nl <= 0.0) {
        return vec3f(0.0);
    }
    let nv = max(dot(n, v), 1e-4);
    let hv = l + v;
    let h = select(n, normalize(hv), dot(hv, hv) > 1e-8);
    let vh = max(dot(v, h), 0.0);
    let k = 1.0 - vh;
    let k5 = k * k * k * k * k;
    let f0 = mix(vec3f(0.04), base, metallic);
    let fresnel = f0 + (vec3f(1.0) - f0) * k5;
    let into = (1.0 - soft_fresnel(nl, 0.04)) * (1.0 - soft_fresnel(nv, 0.04));
    let diffuse = (1.0 - metallic) * into * base / SOFT_PI;
    let spec = soft_ggx(n, v, l, alpha) * fresnel;
    let coat = clearcoat * soft_ggx(n, v, l, 0.065) * soft_fresnel(vh, 0.04);
    return (diffuse + spec + vec3f(coat)) * lux * nl;
}

fn soft_backlit(
    n: vec3f,
    v: vec3f,
    l: vec3f,
    lux: vec3f,
    tint: vec3f,
    translucency: f32,
) -> vec3f {
    if (translucency <= 0.001) {
        return vec3f(0.0);
    }
    let h_back = normalize(l + n * 0.42);
    let view_glow = pow(clamp(dot(v, -h_back), 0.0, 1.0), 3.0);
    let wrap_back = max(dot(-n, l), 0.0);
    let transmit = 0.65 * view_glow + 0.35 * wrap_back;
    return tint * lux * (translucency * transmit * 0.42);
}

@fragment
fn soft_fragment(in: SoftOut, @builtin(front_facing) front: bool) -> @location(0) vec4f {
    let packed_meta = in.flags;
    let border = f32(packed_meta & 0xffu) / 255.0;
    let translucency = (f32((packed_meta >> 8u) & 0xffu) / 255.0) * 2.0;
    var rough = clamp(f32((packed_meta >> 16u) & 0xffu) / 255.0, 0.045, 1.0);
    let kind = (packed_meta >> 24u) & 0xffu;

    let l = soft_payloads[in.payload].v;
    let v = soft_toward_eye(in.world);

    var n = select(soft_toward_eye(in.world), normalize(in.normal), dot(in.normal, in.normal) > 1e-12);
    if (kind != 2u && !front) {
        n = -n;
    }

    var base = in.color.rgb;
    var metallic = 0.0;
    var clearcoat = 0.0;
    var rim_strength = 0.35;

    if (kind == 0u) {
        // Woven silk cloth with diagonal micro-twill and ornate metallic gold trim band.
        let twill = 0.94 + 0.06 * sin(in.uv.x * 115.0 + in.uv.y * 85.0) * sin(in.uv.y * 140.0);
        let filigree = 0.5 + 0.5 * sin((in.uv.x + in.uv.y) * 90.0) * sin((in.uv.x - in.uv.y) * 90.0);
        let gold_mask = smoothstep(0.22, 0.62, border + 0.14 * border * filigree);
        base = mix(base * twill, in.trim, gold_mask);
        metallic = mix(0.0, 0.72, gold_mask);
        rough = mix(rough, 0.24, gold_mask);
        clearcoat = mix(0.08, 0.35, gold_mask);
        rim_strength = 0.52;
    } else if (kind == 1u) {
        // Twisted braided rope ribbon shading across width and length.
        let strand = 0.88 + 0.12 * sin(in.uv.y * 120.0 + (in.uv.x - 0.5) * 9.0);
        let across = clamp(1.0 - abs(in.uv.x * 2.0 - 1.0) * 0.35, 0.55, 1.0);
        base = mix(base, in.trim, border * 0.5) * strand * across;
        rim_strength = 0.18;
    } else {
        // Translucent squishy gelatin cushion with glassy GGX clearcoat and glowing edges.
        clearcoat = 0.85;
        rim_strength = 0.95;
        let core_tint = mix(base, in.trim, clamp(border * 0.45, 0.0, 1.0));
        base = core_tint;
    }

    let alpha = rough * rough;
    let sun_dir = select(vec3f(0.0, 1.0, 0.0), normalize(l[0].xyz), dot(l[0].xyz, l[0].xyz) > 1e-12);
    let sun_lux = l[1].rgb * l[0].w;
    let fill_dir = select(vec3f(0.0, 1.0, 0.0), normalize(l[2].xyz), dot(l[2].xyz, l[2].xyz) > 1e-12);
    let fill_lux = l[3].rgb * l[2].w;

    var c = vec3f(0.0);
    c += soft_direct(n, v, sun_dir, sun_lux, base, metallic, alpha, clearcoat);
    c += soft_direct(n, v, fill_dir, fill_lux, base, metallic, alpha, clearcoat * 0.5);

    let subsurface_tint = mix(base, in.trim, 0.35);
    c += soft_backlit(n, v, sun_dir, sun_lux, subsurface_tint, translucency);
    c += soft_backlit(n, v, fill_dir, fill_lux, subsurface_tint, translucency * 0.6);

    let nv = max(dot(n, v), 0.001);
    let hemi = mix(l[6].rgb, (l[4].rgb + l[5].rgb) * 0.5, 0.5 + 0.5 * n.y);
    let refl = reflect(-v, n);
    let sky_spec = mix(l[5].rgb, l[4].rgb, sqrt(clamp(refl.y, 0.0, 1.0)));
    let fres = soft_fresnel(nv, mix(0.04, 0.85, metallic));
    c += (1.0 - metallic) * base * hemi * l[4].w * 0.42;
    c += sky_spec * fres * (0.25 + clearcoat * 0.65) * l[4].w * 0.25;

    let rim = pow(clamp(1.0 - nv, 0.0, 1.0), 3.0) * rim_strength;
    c += rim * (in.trim * hemi * 0.45 + sun_lux * 0.06 * subsurface_tint);

    // Linear height-attenuated fog matching Solids.
    if (l[5].w > 0.0) {
        let e = soft_eye();
        let eye = soft_origin(e, in.world);
        let far = distance(in.world, eye);
        var optical = l[5].w * far;
        if (l[6].w > 0.0) {
            let k = clamp(l[6].w * (in.world.y - eye.y), -40.0, 40.0);
            let safe_k = select(1.0, k, abs(k) > 0.0001);
            let spread = select(1.0, (1.0 - exp(-k)) / safe_k, abs(k) > 0.0001);
            let base_h = clamp(-l[6].w * (eye.y - l[7].x), -40.0, 40.0);
            optical = l[5].w * exp(base_h) * far * spread;
        }
        c = mix(c, l[5].rgb, 1.0 - exp(-max(optical, 0.0)));
    }
    return vec4f(min(c, vec3f(SOFT_MAX)), 1.0);
}
