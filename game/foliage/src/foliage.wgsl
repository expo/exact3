struct FoliagePayload {
    v: array<vec4f, 20>,
}

@group(1) @binding(0) var<storage, read> foliage_payloads: array<FoliagePayload>;

struct FoliageOut {
    @builtin(position) position: vec4f,
    @location(0) world: vec3f,
    @location(1) normal: vec3f,
    @location(2) uv_rand: vec4f, // (u_across, t_height, blade_rand, is_head)
    @location(3) @interpolate(flat) payload: u32,
}

fn fol_hash(x_in: u32) -> u32 {
    var x = x_in;
    x ^= x >> 16u;
    x *= 0x7feb352du;
    x ^= x >> 15u;
    x *= 0x846ca68bu;
    x ^= x >> 16u;
    return x;
}

fn fol_rand(seed: u32, id: u32, ch: u32) -> f32 {
    let h = fol_hash(seed ^ (id * 747796405u + ch * 2891336453u + 13u));
    return f32(h & 0x00ffffffu) / 16777216.0;
}

fn fol_det(a: vec3f, b: vec3f, c: vec3f) -> f32 {
    return dot(a, cross(b, c));
}

fn fol_cross4(a: vec4f, b: vec4f, c: vec4f) -> vec4f {
    return vec4f(
        fol_det(a.yzw, b.yzw, c.yzw),
        -fol_det(a.xzw, b.xzw, c.xzw),
        fol_det(a.xyw, b.xyw, c.xyw),
        -fol_det(a.xyz, b.xyz, c.xyz),
    );
}

fn fol_eye() -> vec3f {
    let m = transpose(exact_globals.view_proj);
    let p = fol_cross4(m[0], m[1], m[2]);
    let q = select(p, -p, dot(m[3], p) < 0.0);
    return q.xyz / max(abs(q.w), 1e-6) * select(1.0, -1.0, q.w < 0.0);
}

struct BladeGeom {
    world: vec3f,
    normal: vec3f,
    uv_rand: vec4f,
    culled: bool,
}

fn fol_eval_blade(vid: u32, payload_idx: u32) -> BladeGeom {
    var g: BladeGeom;
    g.culled = false;

    let d = foliage_payloads[payload_idx].v;
    let wind = d[7];           // (dir.x, dir.z, strength_m, wave_speed)
    let cs2 = d[10];           // (..., tick_hz, ...)
    let r0 = d[11];
    let r1 = d[12];
    let bounds = d[13];        // (min_x, min_z, max_x, max_z)
    let focus_counts = d[14];  // (focus_x, focus_z, total_count, seed_f)
    let blade_dim = d[15];     // (height, width, translucency, vortex_pull)
    let vortex_xy = d[16];     // (vortex_x, vortex_z, near_half_x, near_depth_z)
    let yard = d[17];          // (yard_min_x, yard_min_z, yard_max_x, yard_max_z)

    let blade_id = vid / 21u;
    let local_v = vid % 21u;
    let total = max(u32(round(focus_counts.z)), 1u);
    let seed = u32(round(focus_counts.w));

    // Stratified two-tier layout inside ONE record:
    // 60% dense slender hero wheat stalks near camera focus, 40% wider golden stalks across full prairie.
    let hero_count = max((total * 60u) / 100u, 1u);
    let is_hero = blade_id < hero_count;

    var rx: f32;
    var rz: f32;
    var width_scale: f32;
    if (is_hero) {
        let cols = max(u32(sqrt(f32(hero_count) * 1.45)), 1u);
        let rows = max((hero_count + cols - 1u) / cols, 1u);
        let gx = blade_id % cols;
        let gz = blade_id / cols;
        let u = (f32(gx) + fol_rand(seed, blade_id, 0u)) / f32(cols);
        let v = (f32(gz) + fol_rand(seed, blade_id, 1u)) / f32(rows);
        // Bias density toward foreground (`v^1.35`) so roadside wheat looks super lush!
        let vb = pow(v, 1.32);
        let near_hx = max(vortex_xy.z, 12.0);
        let near_dz = max(vortex_xy.w, 16.0);
        let spread_x = mix(near_hx * 0.42, near_hx, vb);
        rx = focus_counts.x + (u * 2.0 - 1.0) * spread_x;
        rz = focus_counts.y + 8.0 - vb * near_dz;
        width_scale = 1.0 + 0.55 * vb;
    } else {
        let far_id = blade_id - hero_count;
        let far_count = max(total - hero_count, 1u);
        let cols = max(u32(sqrt(f32(far_count) * 1.6)), 1u);
        let rows = max((far_count + cols - 1u) / cols, 1u);
        let gx = far_id % cols;
        let gz = far_id / cols;
        let u = (f32(gx) + fol_rand(seed, blade_id, 0u)) / f32(cols);
        let v = (f32(gz) + fol_rand(seed, blade_id, 1u)) / f32(rows);
        rx = mix(bounds.x, bounds.z, u);
        rz = mix(bounds.y, bounds.w, v);
        width_scale = 2.35;
    }

    // Exclude the dirt roadbed and farmhouse yard cleanly.
    let road_cx = exact_road_center_x(rz, r1);
    let road_dx = abs(rx - road_cx);
    let edge_jit = (fol_rand(seed, blade_id, 2u) - 0.5) * 0.55;
    if (road_dx < r0.x + 0.14 + edge_jit * 0.85) {
        g.culled = true;
        return g;
    }
    if (rx >= yard.x && rx <= yard.z && rz >= yard.y && rz <= yard.w) {
        g.culled = true;
        return g;
    }

    let ry = exact_road_elevation(rx, rz, r0, r1);
    let r_h = fol_rand(seed, blade_id, 3u);
    let r_ang = fol_rand(seed, blade_id, 4u) * 6.2831853;
    let r_lean = fol_rand(seed, blade_id, 5u);
    let r_tint = fol_rand(seed, blade_id, 6u);

    // Shorter wispy stalks right along the road shoulder, full tall wheat in the fields.
    let edge_height = smoothstep(r0.x + 0.25, r0.x + 1.85, road_dx);
    let h = blade_dim.x * (0.68 + 0.58 * r_h) * (0.55 + 0.45 * edge_height);
    let w_base = blade_dim.y * width_scale * (0.82 + 0.36 * r_lean);

    // 7 triangles = 21 vertices: 3 stem quads (18 verts) + 1 plump golden wheat-ear tip tri (3 verts).
    let tri = local_v / 3u;
    let corner = local_v % 3u;
    var seg: u32 = 0u;
    var side: f32 = 0.0;
    var is_top: bool = false;
    var is_head: f32 = 0.0;

    if (tri < 6u) {
        seg = tri / 2u;
        let second = (tri % 2u) == 1u;
        if (!second) {
            if (corner == 0u) { side = -1.0; is_top = false; }
            else if (corner == 1u) { side = 1.0; is_top = false; }
            else { side = 1.0; is_top = true; }
        } else {
            if (corner == 0u) { side = -1.0; is_top = false; }
            else if (corner == 1u) { side = 1.0; is_top = true; }
            else { side = -1.0; is_top = true; }
        }
    } else {
        seg = 3u;
        is_head = 1.0;
        if (corner == 0u) { side = -1.0; is_top = false; }
        else if (corner == 1u) { side = 1.0; is_top = false; }
        else { side = 0.0; is_top = true; }
    }

    let levels = array<f32, 5>(0.0, 0.30, 0.62, 0.84, 1.0);
    // Wheat stalks taper cleanly, then swell slightly at the golden seed head (t = 0.84)!
    let widths = array<f32, 5>(0.85, 0.62, 0.45, 1.35, 0.0);
    let lv = seg + select(0u, 1u, is_top);
    let t = levels[lv];
    let half_w = w_base * widths[lv] * 0.5;
    if (lv >= 3u) {
        is_head = 1.0;
    }

    // Wind gust wave + storm inflow toward tornado vortex.
    let tick_hz = max(cs2.z, 1.0);
    let time_s = (f32(exact_globals.time.x) + f32(exact_globals.time.z) / 256.0) / tick_hz;
    let wdir_raw = wind.xy;
    let wdir = normalize(wdir_raw + vec2f(select(0.0, 1.0, dot(wdir_raw, wdir_raw) < 1e-6), 0.0));
    let gust_phase = dot(vec2f(rx, rz), wdir) * 0.14 - time_s * wind.w;
    let gust = 0.55 + 0.45 * sin(gust_phase) + 0.25 * sin(gust_phase * 2.3 + rx * 0.27);

    let to_vortex = vortex_xy.xy - vec2f(rx, rz);
    let v_dist = max(length(to_vortex), 1.0);
    let v_dir = to_vortex / v_dist;
    let v_swirl = normalize(v_dir * 0.72 + vec2f(-v_dir.y, v_dir.x) * 0.68);
    let pull = blade_dim.w * (1.0 / (1.0 + v_dist * 0.008));

    let lean_dir = normalize(vec2f(cos(r_ang), sin(r_ang)) * 0.35 + wdir * (0.65 + 0.55 * gust) + v_swirl * pull);
    let bend_amt = (0.18 + 0.36 * r_lean + wind.z * (0.55 + 0.65 * gust) + pull * 0.45) * h;
    let bend = t * t * bend_amt;
    // Slight droop on the heavy seed head at t = 1.0.
    let y_curve = h * (t - 0.18 * (bend / max(h, 0.1)) * t);

    // Orient ribbon face partly perpendicular to wind and partly rotated by per-blade yaw.
    let face_ang = r_ang * 0.65 + atan2(lean_dir.y, lean_dir.x) * 0.35;
    let right_xz = vec2f(-sin(face_ang), cos(face_ang));
    let world = vec3f(
        rx + lean_dir.x * bend + right_xz.x * side * half_w,
        ry + y_curve,
        rz + lean_dir.y * bend + right_xz.y * side * half_w,
    );

    // Curved upward-biased stalk normal so golden light wraps gracefully around fields.
    let tangent = normalize(vec3f(lean_dir.x * (2.0 * t * bend_amt), max(h, 0.1), lean_dir.y * (2.0 * t * bend_amt)));
    let side_vec = vec3f(right_xz.x, 0.0, right_xz.y);
    let blade_n = normalize(mix(cross(side_vec, tangent), vec3f(0.0, 1.0, 0.0), 0.38));

    g.world = world;
    g.normal = blade_n;
    g.uv_rand = vec4f(side * 0.5 + 0.5, t, r_tint, is_head);
    return g;
}

@vertex
fn foliage_vs(@builtin(vertex_index) vid: u32, @builtin(instance_index) instance: u32) -> FoliageOut {
    var out: FoliageOut;
    let rec = exact_record(instance);
    out.payload = rec.payload;
    let g = fol_eval_blade(vid, rec.payload);
    if (g.culled) {
        out.position = vec4f(0.0, 0.0, 2.0, 1.0);
        out.world = vec3f(0.0);
        out.normal = vec3f(0.0, 1.0, 0.0);
        out.uv_rand = vec4f(0.0);
        return out;
    }
    out.world = g.world;
    out.normal = g.normal;
    out.uv_rand = g.uv_rand;
    out.position = exact_clip(g.world);
    return out;
}

@vertex
fn foliage_depth_vs(@builtin(vertex_index) vid: u32, @builtin(instance_index) instance: u32) -> @builtin(position) vec4f {
    let rec = exact_record(instance);
    let g = fol_eval_blade(vid, rec.payload);
    if (g.culled) {
        return vec4f(0.0, 0.0, 2.0, 1.0);
    }
    return exact_clip(g.world);
}

fn fol_shade(in: FoliageOut, front: bool, shadow_sunlit: f32) -> vec4f {
    let d = foliage_payloads[in.payload].v;
    let toward_sun = d[0].xyz;
    let sun_lux = d[0].w;
    let sun_rgb = d[1].rgb;
    let fill_dir = d[2].xyz;
    let fill_lux = d[2].w;
    let fill_rgb = d[3].rgb;
    let zenith = d[4].rgb;
    let ambient_gain = d[4].w;
    let horizon = d[5].rgb;
    let ground_env = d[6].rgb;
    let cs0 = d[8];
    let cs1 = d[9];
    let cs2 = d[10];
    let translucency = d[15].z;
    let base_col = d[18].rgb;
    let tip_col = d[19].rgb;

    let t = clamp(in.uv_rand.y, 0.0, 1.0);
    let r_tint = in.uv_rand.z;
    let is_head = in.uv_rand.w;

    // Warm golden wheat stem-to-ear colour gradient with organic per-blade variation.
    let patch_wave = 0.84 + 0.30 * sin(in.world.x * 0.14 + in.world.z * 0.09) * cos(in.world.z * 0.11 - in.world.x * 0.06);
    let var_tint = mix(vec3f(0.76, 0.68, 0.56), vec3f(1.22, 1.14, 0.94), r_tint) * patch_wave;
    var albedo = mix(base_col, tip_col, pow(t, 0.85)) * var_tint;
    // Plump seed ear gets slightly brighter warm cream-gold sheen.
    albedo = mix(albedo, tip_col * vec3f(1.24, 1.16, 0.92), is_head * 0.45);

    // Rich root-to-tip analytical AO grounds blades into the prairie floor.
    let ao = mix(0.075, 1.0, pow(smoothstep(0.0, 0.76, t), 1.12));

    let raw_n = normalize(in.normal);
    let n = select(-raw_n, raw_n, front);
    let eye = fol_eye();
    let v = normalize(eye - in.world);

    let tick_hz = max(cs2.z, 1.0);
    let time_s = (f32(exact_globals.time.x) + f32(exact_globals.time.z) / 256.0) / tick_hz;
    let cloud_t = exact_cloud_transmittance(in.world, toward_sun, time_s, cs0, cs1, cs2);
    let sun_vis = shadow_sunlit * cloud_t;

    let pi = 3.14159265;
    // Two-sided wrapped diffuse + subtle waxy straw sheen.
    let ndl_front = max(dot(n, toward_sun), 0.0);
    let ndl_wrap = clamp(abs(dot(n, toward_sun)) * 0.45 + ndl_front * 0.55 + 0.16, 0.0, 1.0);
    let h_vec = normalize(toward_sun + v);
    let sheen = pow(max(dot(n, h_vec), 0.0), 14.0) * 0.12 * (0.3 + 0.7 * t);

    // Intense backlit golden translucency when looking toward the low golden sun!
    let back_dot = pow(clamp(dot(-v, toward_sun), 0.0, 1.0), 2.4);
    let rim_dot = pow(1.0 - max(abs(dot(n, v)), 0.0), 2.0);
    let sss_tint = mix(albedo, tip_col * vec3f(1.35, 1.12, 0.62), 0.55);
    let sss = sss_tint * (translucency * (0.28 + 0.95 * back_dot + 0.25 * rim_dot) * (0.35 + 0.65 * t));

    var c = ((albedo * ndl_wrap + sss) / pi + vec3f(sheen)) * (sun_rgb * sun_lux * sun_vis * ao);

    let fndl = clamp(abs(dot(n, fill_dir)) * 0.6 + 0.25, 0.0, 1.0);
    c += (albedo / pi) * (fill_rgb * fill_lux * fndl * ao);

    let sky_hemi = mix(horizon, zenith, clamp(n.y * 0.5 + 0.5, 0.0, 1.0));
    let hemi = mix(ground_env, sky_hemi, clamp(n.y * 0.5 + 0.5, 0.0, 1.0));
    c += albedo * hemi * ambient_gain * ao * mix(0.65, 1.0, cloud_t);

    return vec4f(min(max(c, vec3f(0.0)), vec3f(65000.0)), 1.0);
}

@fragment
fn foliage_fs(in: FoliageOut, @builtin(front_facing) front: bool) -> @location(0) vec4f {
    return fol_shade(in, front, 1.0);
}

@fragment
fn foliage_fs_sun(in: FoliageOut, @builtin(front_facing) front: bool) -> @location(0) vec4f {
    let toward_sun = foliage_payloads[in.payload].v[0].xyz;
    let sunlit = exact_shadow_sunlit(in.world, vec3f(0.0, 1.0, 0.0), toward_sun);
    return fol_shade(in, front, sunlit);
}
