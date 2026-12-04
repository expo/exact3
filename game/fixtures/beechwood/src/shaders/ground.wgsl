// The floor: two layers of fallen leaves over dark soil, each leaf with its own
// colour and curl, moss on the mounds around the trunks, and the lane worn to
// bare earth with fewer leaves. Far off, the leaves give way to their mean.

struct GroundOut {
    @builtin(position) position: vec4f,
    @location(0) world: vec3f,
    @location(1) normal: vec3f,
    @location(2) @interpolate(flat) info: u32,
    @location(3) moss: f32,
    @location(4) open: f32,
    @location(5) @interpolate(flat) eye: vec3f,
}

@vertex
fn ground_vertex(@location(0) at: vec3f, @location(1) normal: u32, @location(2) uv: vec2f,
    @location(3) info: u32) -> GroundOut {
    var out: GroundOut;
    out.world = at;
    out.position = exact_clip(at);
    out.normal = oct_decode(normal);
    out.info = info;
    out.moss = byte_of(info, 0u);
    out.open = byte_of(info, 1u);
    out.eye = eye_position();
    return out;
}

// One layer of litter: the topmost leaf at `p` among the cells around it, as
// (inside distance, along, across, a number of its own), and its direction.
struct Litter {
    d: f32,
    t: f32,
    b: f32,
    id: f32,
    dir: vec2f,
}

fn litter(p: vec2f, cell: f32, layer: f32) -> Litter {
    var best: Litter;
    best.d = 1e9;
    best.id = -1.0;
    var priority = -1.0;
    let base = floor(p / cell);
    for (var j = -1; j <= 1; j++) {
        for (var i = -1; i <= 1; i++) {
            let c = base + vec2f(f32(i), f32(j));
            let h = hash2(c + vec2f(layer * 17.3, layer * 5.1));
            let h2 = hash2(c * 1.37 + vec2f(3.7, layer));
            let h3 = hash2(c * 0.71 + vec2f(layer * 9.0, 1.3));
            let centre = (c + vec2f(0.15 + 0.7 * h, 0.15 + 0.7 * h2)) * cell;
            let angle = h3 * 6.2831;
            let dir = vec2f(cos(angle), sin(angle));
            let len = cell * (0.85 + 0.75 * h * h2);
            let rel = p - centre + dir * len * 0.5;
            let q = vec2f(dot(rel, dir), dot(rel, vec2f(-dir.y, dir.x)));
            let leaf = blade(q, len);
            if (leaf.x < 0.0 && h2 > priority) {
                priority = h2;
                best = Litter(leaf.x, leaf.y, leaf.z, hash2(c + vec2f(layer * 31.0, 7.7)), dir);
            } else if (priority < 0.0 && leaf.x < best.d) {
                best.d = leaf.x;
            }
        }
    }
    return best;
}

fn litter_colour(id: f32, fresh: f32) -> vec3f {
    let tawny = vec3f(0.4, 0.22, 0.09);
    let copper = vec3f(0.44, 0.15, 0.04);
    let rust = vec3f(0.3, 0.1, 0.03);
    let dark = vec3f(0.14, 0.065, 0.03);
    let gold = vec3f(0.62, 0.36, 0.06);
    var c = mix(dark, rust, smoothstep(0.0, 0.25, id));
    c = mix(c, copper, smoothstep(0.25, 0.6, id));
    c = mix(c, tawny, smoothstep(0.7, 0.9, id));
    c = mix(c, gold, smoothstep(0.9, 0.98, id) * fresh);
    return c;
}

// Fallen twigs: short dark sticks, one or none to a cell.
fn twigs(p: vec2f) -> f32 {
    let cell = 0.45;
    let base = floor(p / cell);
    var best = 1e9;
    for (var j = -1; j <= 1; j++) {
        for (var i = -1; i <= 1; i++) {
            let c = base + vec2f(f32(i), f32(j));
            let h = hash2(c * 3.1 + vec2f(7.0, 1.0));
            if (h > 0.45) {
                continue;
            }
            let centre = (c + vec2f(hash2(c + vec2f(1.0, 9.0)), hash2(c + vec2f(5.0, 2.0)))) * cell;
            let a = hash2(c + vec2f(3.0, 3.0)) * 6.2831;
            let dir = vec2f(cos(a), sin(a));
            let half_len = cell * (0.2 + 0.5 * h);
            let rel = p - centre;
            let along = clamp(dot(rel, dir), -half_len, half_len);
            let bend = 0.012 * sin(along * 30.0 + h * 9.0);
            let d = length(rel - dir * along - vec2f(-dir.y, dir.x) * bend) - (0.003 + 0.004 * h);
            best = min(best, d);
        }
    }
    return best;
}

fn lane_of(p: vec3f) -> f32 {
    let d = (p.x - lane_x(p.z)) / 1.35;
    let k = max(1.0 - d * d, 0.0);
    return k * k;
}

@fragment
fn ground_fragment(in: GroundOut) -> @location(0) vec4f {
    let p = in.world;
    let footprint = length(fwidth(p.xz));
    var n = normalize(in.normal);
    let v = normalize(in.eye - p);
    let lane = lane_of(p);
    let broad = fbm2(p.xz * 0.12, 3, footprint * 0.12);
    let mean = mix(vec3f(0.2, 0.1, 0.04), vec3f(0.3, 0.16, 0.06), broad);
    var albedo = mean;
    var curl = vec2f(0.0);
    var wet = 0.0;
    let near = 1.0 - smoothstep(0.012, 0.045, footprint);
    if (near > 0.0) {
        let soil = vec3f(0.05, 0.034, 0.022) * (0.7 + 0.6 * noise2(p.xz * 31.0));
        let top = litter(p.xz, 0.105, 1.0);
        let under = litter(p.xz + vec2f(0.031, 0.047), 0.092, 2.0);
        let deep = litter(p.xz + vec2f(0.057, 0.013), 0.078, 3.0);
        var leaves = soil;
        var on = deep;
        if (deep.id >= 0.0) {
            leaves = litter_colour(deep.id * 0.6, 0.2) * 0.5;
        }
        if (under.id >= 0.0) {
            leaves = litter_colour(under.id, 0.6) * 0.72 * (0.8 + 0.2 * smoothstep(-0.006, -0.0015, under.d));
            on = under;
        }
        // The lane loses most of its top layer to feet.
        let keep = top.id >= 0.0 && hash2(vec2f(top.id * 91.0, 3.0)) > lane * 0.85;
        if (keep) {
            leaves = litter_colour(top.id, 1.0);
            on = top;
            // A thin dark line where a top leaf lies over another.
            leaves *= 0.6 + 0.4 * smoothstep(-0.006, -0.0015, top.d);
        }
        if (on.id >= 0.0) {
            let vein = 1.0 - smoothstep(0.02, 0.08, abs(on.b));
            leaves = mix(leaves, leaves * 1.3 + vec3f(0.03, 0.02, 0.0), vein * 0.35);
            leaves *= 0.85 + 0.3 * noise2(p.xz * 140.0);
            // Curled: the middle of a leaf catches more light than its rim.
            leaves *= 0.72 + 0.28 * (1.0 - on.b * on.b) * smoothstep(0.0, 0.15, on.t);
            curl = on.dir * (on.t - 0.5) * 0.5 + vec2f(-on.dir.y, on.dir.x) * on.b * 0.35;
            wet = 0.35 + 0.4 * on.id;
        }
        let stick = twigs(p.xz);
        leaves = mix(leaves, vec3f(0.09, 0.06, 0.045) * (0.7 + 0.6 * noise2(p.xz * 60.0)), 1.0 - smoothstep(-0.001, 0.002, stick));
        // The lane: packed earth showing between what is left.
        let earth = vec3f(0.13, 0.085, 0.05) * (0.75 + 0.5 * fbm2(p.xz * 3.0, 3, footprint * 3.0));
        if (!keep && lane > 0.15) {
            leaves = mix(leaves, earth, smoothstep(0.15, 0.6, lane) * 0.85);
        }
        albedo = mix(mean, leaves, near);
    }
    // Moss: velvet on the mounds by the trunks, and in drifts.
    let drift = smoothstep(0.62, 0.78, fbm2(p.xz * 0.35 + 4.0, 4, footprint * 0.35));
    let moss = clamp(max(in.moss * 1.1, drift * 0.8) * (0.6 + 0.6 * noise2(p.xz * 6.0)) * (1.0 - lane), 0.0, 1.0);
    albedo = mix(albedo, vec3f(0.1, 0.22, 0.03) * (0.7 + 0.5 * noise2(p.xz * 45.0)), moss);

    let up = n;
    let tangent = normalize(cross(up, vec3f(0.0, 0.0, 1.0)));
    let bitangent = cross(tangent, up);
    n = normalize(up + (tangent * curl.x + bitangent * curl.y) * near * (1.0 - moss));

    let s = sunlit(p, up, 7, 1.6, 0.25);
    let ns = dot(n, SUN);
    var c = albedo * ambient(n, in.open);
    c += albedo * SUN_LIGHT * max(ns, 0.0) * s;
    // Waxy leaves throw the low sun back at the eye.
    c += SUN_LIGHT * s * glint(n, v, 0.42) * max(ns, 0.0) * wet * (1.0 - moss) * 2.0;
    let rim = pow(1.0 - max(dot(up, v), 0.0), 4.0) * max(dot(-v, SUN), 0.0);
    c += vec3f(0.4, 0.55, 0.1) * SUN_LIGHT * s * rim * moss * 0.3;
    return vec4f(misted(c, p, in.eye), 1.0);
}
