// Screen-space expanding radial shockwave refraction effect (LLP 1208.007 §3).
// Evaluates up to 2 simultaneous blast waves with behind-camera guard, aspect-normalized
// derivative-Gaussian ring profile, and 4-tap manual bilinear RGB chromatic refraction.

fn sw_sample_bilinear(uv: vec2f, size: vec2f) -> vec4f {
    let max_px = vec2i(size) - vec2i(1);
    let fpx = clamp(uv, vec2f(0.0), vec2f(1.0)) * size - vec2f(0.5);
    let p0 = vec2i(floor(fpx));
    let frac = fract(fpx);
    let c00 = textureLoad(post_colour, clamp(p0, vec2i(0), max_px), 0);
    let c10 = textureLoad(post_colour, clamp(p0 + vec2i(1, 0), vec2i(0), max_px), 0);
    let c01 = textureLoad(post_colour, clamp(p0 + vec2i(0, 1), vec2i(0), max_px), 0);
    let c11 = textureLoad(post_colour, clamp(p0 + vec2i(1, 1), vec2i(0), max_px), 0);
    return mix(mix(c00, c10, frac.x), mix(c01, c11, frac.x), frac.y);
}

fn sw_wave_offset(geom: vec4f, params: vec4f, point: vec2f, aspect: f32) -> vec3f {
    let amp = params.x * params.w;
    if (amp <= 1e-4 || geom.w <= 1e-4) {
        return vec3f(0.0);
    }
    let vp = exact_globals.view_proj;
    let clip = vp * vec4f(geom.xyz, 1.0);
    if (clip.w <= 0.05) {
        return vec3f(0.0);
    }
    let ndc = clip.xy / clip.w;
    let center_uv = vec2f(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);

    let cam_up = normalize(vec3f(vp[0].y, vp[1].y, vp[2].y));
    let edge_clip = vp * vec4f(geom.xyz + cam_up * geom.w, 1.0);
    let ring_r = abs(edge_clip.y / max(edge_clip.w, 0.05) - ndc.y) * 0.5;

    let delta = point - center_uv;
    let delta_a = vec2f(delta.x * aspect, delta.y);
    let dist = length(delta_a);
    if (dist <= 1e-5) {
        return vec3f(0.0);
    }

    let width = max(params.y, 0.015);
    let x = (dist - ring_r) / width;
    // Until the ring is wider than its own profile the profile would reach the
    // centre, where every direction meets: it grows in as the ring opens.
    let opened = smoothstep(0.5 * width, 2.0 * width, ring_r);
    let wave = -x * exp(-0.5 * x * x) * 1.64872127 * opened;
    let dir_a = delta_a / dist;
    let disp = vec2f(dir_a.x / aspect, dir_a.y) * (wave * amp);
    return vec3f(disp.x, disp.y, abs(wave) * amp * params.z);
}

fn effect(colour: vec4f, depth: vec4f, size: vec2f, point: vec2f, p: array<vec4f, 8>) -> vec4f {
    let aspect = size.x / max(size.y, 1.0);
    let w0 = sw_wave_offset(p[0], p[1], point, aspect);
    let w1 = sw_wave_offset(p[2], p[3], point, aspect);
    let total_disp = w0.xy + w1.xy;
    let chroma = w0.z + w1.z;
    let disp2 = dot(total_disp, total_disp);
    if (disp2 <= 1e-10) {
        return colour;
    }
    let dir_n = total_disp / sqrt(disp2);
    let uv_g = point + total_disp;
    let uv_r = uv_g + dir_n * chroma;
    let uv_b = uv_g - dir_n * chroma;
    let sr = sw_sample_bilinear(uv_r, size).r;
    let sg = sw_sample_bilinear(uv_g, size);
    let sb = sw_sample_bilinear(uv_b, size).b;
    return vec4f(sr, sg.g, sb, colour.a);
}
