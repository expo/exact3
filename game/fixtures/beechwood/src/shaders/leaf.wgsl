// Sprays of beech leaves. A spray is a card of two folded halves along its twig,
// and a fragment works out which of its seven leaves it is on: the outline, the
// wavy margin, the midrib and the straight side veins, the pleats between them,
// and the colour that autumn has given that leaf. Lit from behind, a leaf glows.

struct Placed {
    world: vec3f,
    uv: vec2f,
    normal: vec3f,
    axis: vec3f,
    item: u32,
}

struct SprayOut {
    @builtin(position) position: vec4f,
    @location(0) world: vec3f,
    @location(1) uv: vec2f,
    @location(2) normal: vec3f,
    @location(3) axis: vec3f,
    @location(4) @interpolate(flat) item: u32,
    @location(5) @interpolate(flat) eye: vec3f,
}

struct DepthOut {
    @builtin(position) position: vec4f,
    @location(0) uv: vec2f,
    @location(1) @interpolate(flat) item: u32,
}

struct LeafPixel {
    @location(0) colour: vec4f,
    @builtin(sample_mask) mask: u32,
}

// What a point of a spray is on: how far inside the leaves it is (negative
// inside, in spray lengths), where on its leaf (along, and across from the
// midrib, -1 to 1), which leaf (7 for the twig), and that leaf's direction and
// length on the card.
struct Hit {
    d: f32,
    t: f32,
    b: f32,
    k: u32,
    dir: vec2f,
    len: f32,
}

// A beech leaf from its base along +x: ovate, widest below the middle, with a
// short point and a margin that waves between the vein ends.
fn blade(q: vec2f, len: f32) -> vec3f {
    let t = q.x / len;
    let tt = clamp(t, 0.0, 1.0);
    var w = len * 0.3 * pow(max(sin(PI * pow(tt, 0.8)), 0.0), 0.8);
    w *= 1.0 + 0.05 * sin(tt * 2.0 * PI * 8.0 + 0.6);
    let side = abs(q.y) - w;
    let ends = max(-q.x, q.x - len);
    return vec3f(max(side, ends), t, q.y / max(w, 1e-4));
}

fn spray_leaves(p: vec2f, seed: u32) -> Hit {
    var top: Hit;
    top.d = 1e9;
    top.k = 99u;
    var union_d = 1e9;
    let first = select(-1.0, 1.0, (seed & 1u) == 1u);
    for (var k = 0u; k < 7u; k++) {
        let r1 = rnd(seed, k * 3u);
        let r2 = rnd(seed, k * 3u + 1u);
        let r3 = rnd(seed, k * 3u + 2u);
        var base = vec2f(0.0, 0.86);
        var angle = (r2 - 0.5) * 0.45;
        var len = 0.25 * (0.9 + 0.2 * r3);
        if (k < 6u) {
            let side = first * select(1.0, -1.0, (k & 1u) == 1u);
            base = vec2f(side * 0.012, 0.07 + 0.142 * f32(k) + (r1 - 0.5) * 0.03);
            angle = (0.8 + 0.4 * r2) * side;
            len = 0.265 * (0.8 + 0.3 * sin(PI * (f32(k) + 1.0) / 7.0)) * (0.86 + 0.24 * r3);
        }
        let dir = vec2f(sin(angle), cos(angle));
        let rel = p - base;
        let q = vec2f(dot(rel, dir), dot(rel, vec2f(dir.y, -dir.x))) - vec2f(0.022, 0.0);
        let leaf = blade(q, len);
        union_d = min(union_d, leaf.x);
        // A later leaf lies over an earlier one; outside every leaf, the nearest.
        if (leaf.x < 0.0 || (top.d >= 0.0 && leaf.x < top.d)) {
            top = Hit(leaf.x, leaf.y, leaf.z, k, dir, len);
        }
    }
    // The twig, zigzagging from node to node.
    let ty = clamp(p.y, 0.0, 0.87);
    let zig = 0.012 * (abs(fract(ty / 0.284 + 0.25) * 2.0 - 1.0) * 2.0 - 1.0) * first;
    let twig = length(vec2f(p.x - zig, p.y - ty)) - 0.0065 * (1.25 - 0.6 * ty);
    if (twig < 0.0 && top.d >= 0.0) {
        top = Hit(twig, ty, 0.0, 7u, vec2f(0.0, 1.0), 0.9);
    }
    top.d = min(union_d, twig);
    return top;
}

// The colour autumn has turned a leaf to, from summer green through gold and
// orange to copper.
fn autumn(turn: f32) -> vec3f {
    let green = vec3f(0.11, 0.23, 0.035);
    let lime = vec3f(0.34, 0.42, 0.05);
    let gold = vec3f(0.66, 0.46, 0.07);
    let orange = vec3f(0.66, 0.26, 0.04);
    let copper = vec3f(0.38, 0.13, 0.035);
    if (turn < 0.3) {
        return mix(green, lime, turn / 0.3);
    }
    if (turn < 0.52) {
        return mix(lime, gold, (turn - 0.3) / 0.22);
    }
    if (turn < 0.76) {
        return mix(gold, orange, (turn - 0.52) / 0.24);
    }
    return mix(orange, copper, (turn - 0.76) / 0.24);
}

fn spray_place(vid: u32, instance: u32) -> Placed {
    let record = exact_record(instance);
    let index = record.payload + vid / 24u;
    let it = grove_items[index];
    let origin = it.a.xyz;
    let size = it.a.w;
    let seed = it.b.z;
    let flex = byte_of(it.b.w, 0u);
    let t = seconds();
    let phase = dot(origin, vec3f(0.13, 0.05, 0.07));
    let sway = wind(origin, flex, t, phase, gust_of(record.word0, t));
    let axis0 = normalize(oct_decode(it.b.x) + sway * (0.5 / max(size, 0.2)));
    let up0 = oct_decode(it.b.y);
    var n = normalize(up0 - axis0 * dot(up0, axis0));
    let quiver = (sin(t * (2.6 + 2.4 * rnd(seed, 9u)) + rnd(seed, 13u) * 40.0) * 0.16
        + 0.07 * sin(t * 7.7 + rnd(seed, 14u) * 13.0)) * (0.3 + flex);
    let side0 = normalize(cross(axis0, n));
    let side = normalize(side0 * cos(quiver) + n * sin(quiver));
    n = normalize(cross(side, axis0));
    let corner = array<u32, 6>(0u, 1u, 2u, 0u, 2u, 3u)[vid % 6u];
    let quad = (vid % 24u) / 6u;
    let cu = select(0.0, 1.0, corner == 1u || corner == 2u);
    let cv = select(0.0, 1.0, corner >= 2u);
    let u = select(cu - 1.0, cu, (quad & 1u) == 1u);
    let y = -0.05 + (f32(quad >> 1u) + cv) * 0.5 * 1.17;
    let x = u * 0.43;
    let fold = 0.14 + 0.12 * rnd(seed, 11u);
    let droop = 0.1 + 0.2 * rnd(seed, 12u);
    var out: Placed;
    out.world = origin + sway + (axis0 * y + side * x + n * (abs(x) * fold - droop * y * y)) * size;
    out.normal = normalize(n - side * sign(x) * fold + axis0 * (2.0 * droop * y));
    out.axis = axis0;
    out.uv = vec2f(x, y);
    out.item = index;
    return out;
}

@vertex
fn spray_vertex(@builtin(vertex_index) vid: u32, @builtin(instance_index) instance: u32) -> SprayOut {
    let p = spray_place(vid, instance);
    var out: SprayOut;
    out.position = exact_clip(p.world);
    out.world = p.world;
    out.uv = p.uv;
    out.normal = p.normal;
    out.axis = p.axis;
    out.item = p.item;
    out.eye = eye_position();
    return out;
}

@vertex
fn spray_depth_vertex(@builtin(vertex_index) vid: u32, @builtin(instance_index) instance: u32) -> DepthOut {
    let p = spray_place(vid, instance);
    var out: DepthOut;
    out.position = exact_clip(p.world);
    out.uv = p.uv;
    out.item = p.item;
    return out;
}

@fragment
fn spray_depth_fragment(in: DepthOut) {
    let hit = spray_leaves(in.uv, grove_items[in.item].b.z);
    if (hit.d > 0.0) {
        discard;
    }
}

// Light on a leaf: the sky and the litter, the sun on the face we see and the
// sun through it from behind, its waxy shine, and the mist in front.
fn shade_leaf(world: vec3f, eye: vec3f, n_in: vec3f, albedo: vec3f, vein: f32, open: f32, shine: f32) -> vec3f {
    let v = normalize(eye - world);
    let n = select(-n_in, n_in, dot(n_in, v) >= 0.0);
    let s = sunlit(world, n, 4, 1.4, 0.3);
    let ns = dot(n, SUN);
    var c = albedo * ambient(n, open);
    c += albedo * SUN_LIGHT * max(ns, 0.0) * s;
    c += SUN_LIGHT * s * glint(n, v, 0.38) * max(ns, 0.0) * shine;
    // Through the leaf: a warmer, brighter colour, strongest looking at the sun;
    // the veins carry less green and show pale.
    let through = max(-ns, 0.0);
    let toward = pow(max(dot(-v, SUN), 0.0), 6.0);
    var glow = min(pow(albedo, vec3f(0.82)) * vec3f(1.55, 1.45, 0.75), vec3f(1.0));
    glow = mix(glow, vec3f(0.95, 0.88, 0.45), vein * 0.45);
    c += glow * SUN_LIGHT * s * (0.32 * through + 0.85 * toward * (0.25 + 0.75 * through));
    c += glow * SKY_LIGHT * 0.12 * open;
    return misted(c, world, eye);
}

@fragment
fn spray_fragment(in: SprayOut) -> LeafPixel {
    let footprint = length(fwidth(in.uv)) * 0.75;
    let it = grove_items[in.item];
    let seed = it.b.z;
    let packed = it.b.w;
    let hit = spray_leaves(in.uv, seed);
    // Near, the leaves' own outlines; far, the spray as a speckled cloud.
    let sharp = clamp(0.5 - hit.d / max(footprint, 1e-5), 0.0, 1.0);
    let envelope = length((in.uv - vec2f(0.0, 0.5)) / vec2f(0.37, 0.56));
    let cloud = 0.66 * (1.0 - smoothstep(0.7, 1.0, envelope));
    let far = smoothstep(0.025, 0.08, footprint);
    let cover = mix(sharp, cloud, far);
    var out: LeafPixel;
    out.mask = coverage_mask(cover, in.position.xy, hash_u(seed));
    if (out.mask == 0u) {
        discard;
    }
    let turn_spray = byte_of(packed, 2u);
    let r = rnd(seed, 40u + hit.k);
    let turn = clamp(turn_spray + (r - 0.5) * 0.32, 0.0, 1.0);
    var albedo = autumn(turn) * (0.82 + 0.36 * rnd(seed, 60u + hit.k));
    var n = normalize(in.normal);
    let axis = normalize(in.axis);
    let side = normalize(cross(axis, n));
    var vein = 0.0;
    if (hit.k == 7u) {
        albedo = vec3f(0.16, 0.11, 0.07);
    } else if (far < 0.99) {
        // Browning at the margin, freckles, and the veins.
        let margin = smoothstep(-0.018, 0.0, hit.d) * smoothstep(0.3, 0.85, turn);
        albedo = mix(albedo, vec3f(0.24, 0.1, 0.03), margin * 0.75);
        let freckle = noise2(in.uv * 95.0 + vec2f(f32(seed & 255u)));
        albedo *= 0.9 + 0.2 * freckle;
        let phase = (hit.t - abs(hit.b) * 0.3) * 8.5;
        let lateral = 1.0 - smoothstep(0.0, 0.09, abs(fract(phase + 0.5) - 0.5));
        let mid = 1.0 - smoothstep(0.03, 0.09, abs(hit.b));
        let inside = step(0.06, hit.t) * step(hit.t, 0.95) * step(abs(hit.b), 0.92);
        vein = max(mid, lateral * inside * 0.8) * (1.0 - far);
        albedo = mix(albedo, albedo * vec3f(1.25, 1.2, 0.8) + vec3f(0.03, 0.03, 0.0), vein * 0.4);
        // The pleats between the veins and the cup across the leaf.
        let leaf_dir = side * hit.dir.x + axis * hit.dir.y;
        let across = normalize(cross(n, leaf_dir));
        let pleat = cos(phase * 2.0 * PI) * 0.18 * (1.0 - far);
        n = normalize(n + across * (hit.b * 0.32 + pleat * sign(hit.b)) - leaf_dir * pleat * 0.5);
    }
    let open = byte_of(packed, 1u) * (0.7 + 0.3 * clamp(hit.t, 0.0, 1.0));
    let c = shade_leaf(in.world, in.eye, n, albedo, vein, open, 2.6);
    out.colour = vec4f(c, 1.0);
    return out;
}

// ---- leaves falling through the light ----

struct FallOut {
    @builtin(position) position: vec4f,
    @location(0) world: vec3f,
    @location(1) uv: vec2f,
    @location(2) normal: vec3f,
    @location(3) @interpolate(flat) seed: u32,
    @location(4) @interpolate(flat) eye: vec3f,
}

fn lane_x(z: f32) -> f32 {
    return 1.4 * sin(0.05 * z) + 0.6 * sin(0.13 * z + 1.3);
}

@vertex
fn falling_vertex(@builtin(vertex_index) vid: u32) -> FallOut {
    let i = vid / 6u;
    let seed = hash_u(i * 7919u + 13u);
    let t = seconds();
    let z0 = mix(-28.0, 5.0, rnd(seed, 1u));
    let x0 = lane_x(z0) + mix(-8.0, 9.0, rnd(seed, 2u));
    let speed = mix(0.45, 0.85, rnd(seed, 3u));
    let top = 14.0;
    let fall = fract(rnd(seed, 4u) + t * speed / top);
    let y = top * (1.0 - fall) - 0.4;
    let spin = mix(1.2, 2.6, rnd(seed, 5u));
    let around = t * spin + rnd(seed, 6u) * 6.283;
    let radius = mix(0.15, 0.6, rnd(seed, 7u));
    let centre = vec3f(x0 + radius * sin(around) + 0.4 * sin(t * 0.3 + f32(i)), y, z0 + radius * cos(around));
    let shown = smoothstep(0.0, 0.05, fall) * (1.0 - smoothstep(0.93, 1.0, fall));
    return tumbling(vid, seed, centre, t, shown);
}

// A gust's flurry: leaves torn from the crowns about where the eye stood when it
// began (the record's second word), letting go over its first second and a half,
// blown along the gust's way as they fall.
@vertex
fn flurry_vertex(@builtin(vertex_index) vid: u32, @builtin(instance_index) instance: u32) -> FallOut {
    let record = exact_record(instance);
    let i = vid / 6u;
    let seed = hash_u(i * 7919u + record.word0 * 31u + 5u);
    let t = seconds();
    let since = t - f32(record.word0) / 60.0;
    let s = max(since - rnd(seed, 1u) * 1.5, 0.0);
    let zc = bitcast<f32>(record.word1);
    let z0 = zc + mix(-24.0, 5.0, rnd(seed, 2u));
    let x0 = lane_x(z0) + mix(-9.0, 10.0, rnd(seed, 3u));
    let y0 = mix(7.0, 17.0, rnd(seed, 4u));
    let height = y0 - mix(0.55, 1.1, rnd(seed, 5u)) * s;
    let blown = (1.0 - exp(-s * 0.45)) / 0.45 * mix(1.4, 3.2, rnd(seed, 6u));
    let around = t * mix(1.2, 2.6, rnd(seed, 7u)) + rnd(seed, 8u) * 6.283;
    let radius = mix(0.15, 0.6, rnd(seed, 9u));
    let centre = vec3f(x0 + radius * sin(around), max(height, 0.0), z0 + radius * cos(around))
        + GUST_WAY * blown;
    let let_go = select(0.0, 1.0, record.word0 != 0u && s > 0.0);
    let shown = let_go * smoothstep(0.0, 0.3, s) * smoothstep(0.0, 0.8, height);
    return tumbling(vid, seed, centre, t, shown);
}

// A leaf `shown` of its size about `centre`, tumbling: its plane turns about two
// axes at their own rates.
fn tumbling(vid: u32, seed: u32, centre: vec3f, t: f32, shown: f32) -> FallOut {
    let a = t * mix(1.5, 3.5, rnd(seed, 8u)) + rnd(seed, 9u) * 6.283;
    let b = t * mix(0.7, 1.9, rnd(seed, 10u)) + rnd(seed, 11u) * 6.283;
    let along = normalize(vec3f(cos(a), 0.35 * sin(b), sin(a)));
    let flat_n = normalize(vec3f(-sin(a) * sin(b), cos(b), cos(a) * sin(b)));
    let across = normalize(cross(flat_n, along));
    let normal = normalize(cross(along, across));
    let size = mix(0.075, 0.105, rnd(seed, 12u)) * shown;
    let corner = array<u32, 6>(0u, 1u, 2u, 0u, 2u, 3u)[vid % 6u];
    let cu = select(-0.36, 0.36, corner == 1u || corner == 2u);
    let cv = select(-0.04, 1.02, corner >= 2u);
    var out: FallOut;
    out.world = centre + (along * cv + across * cu) * size;
    out.position = exact_clip(out.world);
    out.uv = vec2f(cu, cv);
    out.normal = normal;
    out.seed = seed;
    out.eye = eye_position();
    return out;
}

@fragment
fn falling_fragment(in: FallOut) -> LeafPixel {
    let footprint = length(fwidth(in.uv)) * 0.75;
    let leaf = blade(vec2f(in.uv.y, in.uv.x), 1.0);
    var out: LeafPixel;
    let cover = clamp(0.5 - leaf.x / max(footprint, 1e-5), 0.0, 1.0);
    out.mask = coverage_mask(cover, in.position.xy, in.seed);
    if (out.mask == 0u) {
        discard;
    }
    let turn = mix(0.45, 1.0, rnd(in.seed, 20u));
    var albedo = autumn(turn) * (0.85 + 0.3 * rnd(in.seed, 21u));
    let phase = (leaf.y - abs(leaf.z) * 0.3) * 8.5;
    let vein = max(1.0 - smoothstep(0.03, 0.09, abs(leaf.z)),
        (1.0 - smoothstep(0.0, 0.09, abs(fract(phase + 0.5) - 0.5))) * 0.8);
    albedo = mix(albedo, vec3f(0.24, 0.1, 0.03), smoothstep(-0.03, 0.0, leaf.x) * 0.6);
    let c = shade_leaf(in.world, in.eye, normalize(in.normal), albedo, vein, 0.9, 3.0);
    out.colour = vec4f(c, 1.0);
    return out;
}
