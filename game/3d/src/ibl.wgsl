// Image-based lighting (`Solids::ibl`): L2 spherical harmonics diffuse
// irradiance packed in `lit_payloads[LIT_IBL_SH]` and a square-root RGBM
// prefiltered equirectangular atlas in binding 15.

@group(1) @binding(15) var lit_ibl_atlas: texture_2d<f32>;

fn lit_ibl_decode(t: vec4f, max_range: f32) -> vec3f {
    let m = t.a;
    return t.rgb * (m * m * max_range);
}

fn lit_ibl_dir_uv(d: vec3f, yaw: f32) -> vec2f {
    let cy = cos(yaw);
    let sy = sin(yaw);
    let rx = d.x * cy - d.z * sy;
    let rz = d.x * sy + d.z * cy;
    let u = select(
        0.0,
        fract(atan2(rz, rx) / (2.0 * LIT_PI) + 0.5),
        rx * rx + rz * rz > 1e-12,
    );
    let v = acos(clamp(d.y, -1.0, 1.0)) / LIT_PI;
    return vec2f(u, v);
}

fn lit_ibl_level_rect(level: u32, w0: i32, h0: i32) -> vec4i {
    if (level == 0u) {
        return vec4i(0, 0, w0, h0);
    }
    if (level == 1u) {
        return vec4i(0, h0, w0 >> 1u, h0 >> 1u);
    }
    if (level == 2u) {
        return vec4i(w0 >> 1u, h0, w0 >> 2u, h0 >> 2u);
    }
    if (level == 3u) {
        return vec4i((w0 >> 1u) + (w0 >> 2u), h0, w0 >> 3u, h0 >> 3u);
    }
    return vec4i(
        (w0 >> 1u) + (w0 >> 2u) + (w0 >> 3u),
        h0,
        max(w0 >> 4u, 1),
        max(h0 >> 4u, 1),
    );
}

fn lit_ibl_sample_level(uv: vec2f, level: u32, w0: i32, h0: i32, max_range: f32) -> vec3f {
    let rect = lit_ibl_level_rect(level, w0, h0);
    let lw = rect.z;
    let lh = rect.w;
    let fx = uv.x * f32(lw) - 0.5;
    let fy = uv.y * f32(lh) - 0.5;
    let ix0 = i32(floor(fx));
    let iy0 = i32(floor(fy));
    let tx = fx - f32(ix0);
    let ty = fy - f32(iy0);
    let x0 = ((ix0 % lw) + lw) % lw;
    let x1 = (x0 + 1) % lw;
    let y0 = clamp(iy0, 0, lh - 1);
    let y1 = clamp(iy0 + 1, 0, lh - 1);
    let c00 = lit_ibl_decode(textureLoad(lit_ibl_atlas, vec2i(rect.x + x0, rect.y + y0), 0), max_range);
    let c10 = lit_ibl_decode(textureLoad(lit_ibl_atlas, vec2i(rect.x + x1, rect.y + y0), 0), max_range);
    let c01 = lit_ibl_decode(textureLoad(lit_ibl_atlas, vec2i(rect.x + x0, rect.y + y1), 0), max_range);
    let c11 = lit_ibl_decode(textureLoad(lit_ibl_atlas, vec2i(rect.x + x1, rect.y + y1), 0), max_range);
    return mix(mix(c00, c10, tx), mix(c01, c11, tx), ty);
}

fn lit_ibl_sky(d: vec3f) -> vec3f {
    let p = lit_payloads[LIT_IBL_SH].v;
    let max_range = p[6].w;
    let w0 = i32(p[7].x);
    let h0 = i32(p[7].y);
    let uv = lit_ibl_dir_uv(d, p[7].z);
    return lit_ibl_sample_level(uv, 0u, w0, h0, max_range);
}

fn lit_ibl_glossy(r: vec3f, rough: f32) -> vec3f {
    let p = lit_payloads[LIT_IBL_SH].v;
    let max_range = p[6].w;
    let w0 = i32(p[7].x);
    let h0 = i32(p[7].y);
    let uv = lit_ibl_dir_uv(r, p[7].z);
    let lod = clamp(rough * 4.0, 0.0, 4.0);
    let lo = u32(floor(lod));
    let hi = min(lo + 1u, 4u);
    let a = lit_ibl_sample_level(uv, lo, w0, h0, max_range);
    if (lo == hi) {
        return a;
    }
    let b = lit_ibl_sample_level(uv, hi, w0, h0, max_range);
    return mix(a, b, fract(lod));
}

fn lit_ibl_irradiance(n_world: vec3f) -> vec3f {
    let p = lit_payloads[LIT_IBL_SH].v;
    let yaw = p[7].z;
    let cy = cos(yaw);
    let sy = sin(yaw);
    let x = n_world.x * cy - n_world.z * sy;
    let y = n_world.y;
    let z = n_world.x * sy + n_world.z * cy;
    let c0 = p[0].xyz;
    let c1 = vec3f(p[0].w, p[1].x, p[1].y);
    let c2 = vec3f(p[1].z, p[1].w, p[2].x);
    let c3 = p[2].yzw;
    let c4 = p[3].xyz;
    let c5 = vec3f(p[3].w, p[4].x, p[4].y);
    let c6 = vec3f(p[4].z, p[4].w, p[5].x);
    let c7 = p[5].yzw;
    let c8 = p[6].xyz;
    let irr = c0 * 0.282095
        + c1 * (0.488603 * y)
        + c2 * (0.488603 * z)
        + c3 * (0.488603 * x)
        + c4 * (1.092548 * x * y)
        + c5 * (1.092548 * y * z)
        + c6 * (0.315392 * (3.0 * z * z - 1.0))
        + c7 * (1.092548 * x * z)
        + c8 * (0.546274 * (x * x - y * y));
    return max(irr, vec3f(0.0));
}
