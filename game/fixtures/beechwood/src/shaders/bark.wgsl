// Bark: the smooth grey skin of a beech, mottled, with pale lichen, green algae
// on its shaded side, dark rain tracks, and moss where it meets the ground;
// roots and fallen logs mossy on top, and a log's cut end showing its rings.

struct BarkOut {
    @builtin(position) position: vec4f,
    @location(0) world: vec3f,
    @location(1) normal: vec3f,
    @location(2) uv: vec2f,
    @location(3) @interpolate(flat) info: u32,
    @location(4) @interpolate(flat) eye: vec3f,
}

fn bark_moved(at: vec3f, info: u32, instance: u32) -> vec3f {
    let flex = byte_of(info, 0u);
    let t = seconds();
    let g = gust_of(exact_record(instance).word0, t);
    return at + wind(at, flex, t, dot(at, vec3f(0.13, 0.05, 0.07)), g);
}

@vertex
fn bark_vertex(@location(0) at: vec3f, @location(1) normal: u32, @location(2) uv: vec2f,
    @location(3) info: u32, @builtin(instance_index) instance: u32) -> BarkOut {
    var out: BarkOut;
    out.world = bark_moved(at, info, instance);
    out.position = exact_clip(out.world);
    out.normal = oct_decode(normal);
    out.uv = uv;
    out.info = info;
    out.eye = eye_position();
    return out;
}

@vertex
fn bark_depth_vertex(@location(0) at: vec3f, @location(1) normal: u32, @location(2) uv: vec2f,
    @location(3) info: u32, @builtin(instance_index) instance: u32) -> @builtin(position) vec4f {
    return exact_clip(bark_moved(at, info, instance));
}

@fragment
fn bark_fragment(in: BarkOut) -> @location(0) vec4f {
    let kind = (in.info >> 16u) & 255u;
    let open = byte_of(in.info, 1u);
    let tree = byte_of(in.info, 3u) * 37.0;
    let p = in.world;
    let footprint = length(fwidth(p));
    var n = normalize(in.normal);
    let v = normalize(in.eye - p);
    let q = p + vec3f(tree);

    // The beech's grey, mottled lighter and darker.
    let mottle = fbm3(q * vec3f(1.6, 0.55, 1.6), 4);
    let blotch = fbm3(q * vec3f(5.0, 2.2, 5.0) + 7.0, 3);
    var albedo = vec3f(0.36, 0.355, 0.335) * (0.62 + 0.62 * mottle);
    albedo = mix(albedo, vec3f(0.24, 0.24, 0.23), smoothstep(0.6, 0.75, blotch) * 0.35);
    // Pale lichen in rosettes.
    let lichen = smoothstep(0.63, 0.7, fbm3(q * 9.0 + 3.1, 3));
    albedo = mix(albedo, vec3f(0.56, 0.58, 0.5), lichen * 0.5);
    // Algae on the shaded, rain side.
    let shaded_side = normalize(vec3f(-0.55, 0.0, 0.83));
    let flat_n = normalize(vec3f(n.x, 0.0, n.z) + vec3f(0.0, 1e-4, 0.0));
    let algae = smoothstep(-0.2, 0.9, dot(flat_n, shaded_side)) * smoothstep(0.35, 0.75, fbm3(q * 0.9, 3));
    albedo = mix(albedo, vec3f(0.15, 0.22, 0.07), algae * 0.75);
    // Rain tracks: dark streaks drawn down the trunk.
    let streak = noise3(q * vec3f(7.0, 0.3, 7.0));
    albedo *= 1.0 - 0.35 * smoothstep(0.62, 0.85, streak) * (1.0 - smoothstep(0.0, 0.05, footprint));

    // Moss: up the foot of a trunk, on the tops of roots and logs.
    var moss = 0.0;
    let moss_noise = fbm3(q * 3.0 + 11.0, 3);
    if (kind == 0u) {
        let height = in.uv.y - 0.4;
        moss = 1.0 - smoothstep(0.05, 0.8 + 1.0 * moss_noise, height);
        moss *= 0.55 + 0.45 * smoothstep(-0.3, 0.6, dot(flat_n, shaded_side));
    } else if (kind == 2u || kind == 3u) {
        let patches = smoothstep(0.42, 0.62, fbm3(q * 1.7 + 4.0, 3));
        moss = smoothstep(0.05, 0.7, n.y + (moss_noise - 0.5) * 1.1) * (0.35 + 0.65 * patches);
    }
    moss = clamp(moss * (0.75 + 0.5 * moss_noise), 0.0, 1.0);
    let moss_colour = vec3f(0.1, 0.24, 0.03) * (0.65 + 0.7 * noise3(q * 22.0));
    albedo = mix(albedo, moss_colour, moss);
    if (kind == 5u) {
        albedo = vec3f(0.23, 0.19, 0.15) * (0.8 + 0.4 * mottle);
    }
    // A log's cut end: pale wood in rings, darkened at the rim.
    if (kind == 3u && in.uv.y < -0.5) {
        let r = -1.0 - in.uv.y;
        let rings = 0.5 + 0.5 * sin(r * 140.0 + noise3(q * 9.0) * 3.0);
        albedo = mix(vec3f(0.42, 0.3, 0.17), vec3f(0.3, 0.2, 0.11), rings * 0.6);
        albedo = mix(albedo, vec3f(0.12, 0.08, 0.05), smoothstep(0.75, 1.0, r / 0.4) * 0.8);
        moss = 0.0;
    }

    // A little relief: bark ridges, and moss's pile.
    let bump = vec3f(noise3(q * 18.0), noise3(q * 18.0 + 5.0), noise3(q * 18.0 + 9.0)) - 0.5;
    let fade = 1.0 - smoothstep(0.004, 0.03, footprint);
    n = normalize(n + bump * (0.12 + 0.5 * moss) * fade);

    let s = sunlit(p, n, 5, 1.3, 0.3);
    let ns = dot(n, SUN);
    var c = albedo * ambient(n, open);
    c += albedo * SUN_LIGHT * max(ns, 0.0) * s;
    // Smooth bark shines a little where the sun grazes it; moss glows at its rim
    // when the sun is behind it.
    c += SUN_LIGHT * s * glint(n, v, 0.55) * max(ns, 0.0) * (1.0 - moss);
    let rim = pow(1.0 - max(dot(n, v), 0.0), 3.0) * max(dot(-v, SUN), 0.0);
    c += vec3f(0.45, 0.6, 0.12) * SUN_LIGHT * s * rim * moss * 0.35;
    return vec4f(misted(c, p, in.eye), 1.0);
}
