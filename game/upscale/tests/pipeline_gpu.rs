//! End-to-end GPU compute tests for `CameraMotionPass`, `BilinearPass`,
//! `FilmicToneMapPass`, `EdrToneMapPass`, and multi-frame moving `Fsr3Pass`
//! accumulation/disocclusion.

use exact_game_core::math::{Pose, Vec3};
use exact_game_upscale::{
    compute_motion_vector_uv, compute_sky_motion_vector_uv, invert_mat4, jitter_ndc, BilinearPass,
    CameraMotionPass, ComputePassHandles, EdrToneMapPass, FilmicToneMapPass, Fsr3FrameBindings,
    Fsr3Params, Fsr3Pass, Fsr3PipelineHandles, MotionInput, ToneMapGrading, UpscaleError,
    MAX_DIMENSION,
};
use exact_gpu_device::{
    ByteRange, Capabilities, Command, DepthAttachment, DepthLoad, Device, Format, Frame, Handle,
    Kind, PassDesc, Rect, ReplyBody, SampleCount, Scalar, Size, Store, SubmissionId, TextureDesc,
    TextureUsage,
};

fn perspective_reverse_z(fov_y: f32, aspect: f32, near: f32) -> [f32; 16] {
    let f = 1.0 / exact_game_core::math::tan(fov_y * 0.5);
    [
        f / aspect,
        0.0,
        0.0,
        0.0,
        0.0,
        f,
        0.0,
        0.0,
        0.0,
        0.0,
        0.0,
        -1.0,
        0.0,
        0.0,
        near,
        0.0,
    ]
}

fn mul_mat4(a: &[f32; 16], b: &[f32; 16]) -> [f32; 16] {
    let mut out = [0.0_f32; 16];
    for col in 0..4 {
        for row in 0..4 {
            out[col * 4 + row] = a[row] * b[col * 4]
                + a[4 + row] * b[col * 4 + 1]
                + a[8 + row] * b[col * 4 + 2]
                + a[12 + row] * b[col * 4 + 3];
        }
    }
    out
}

fn translation_mat4(t: Vec3) -> [f32; 16] {
    [
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, t.x, t.y, t.z, 1.0,
    ]
}

fn yaw_mat4(radians: f32) -> [f32; 16] {
    let (s, c) = exact_game_core::math::sin_cos(radians);
    [
        c, 0.0, -s, 0.0, 0.0, 1.0, 0.0, 0.0, s, 0.0, c, 0.0, 0.0, 0.0, 0.0, 1.0,
    ]
}

fn f32_to_f16(v: f32) -> u16 {
    let bits = v.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xff) as i32;
    let frac = bits & 0x7fffff;
    if exp == 255 {
        return sign | 0x7c00 | if frac != 0 { 0x0200 } else { 0 };
    }
    let new_exp = exp - 127 + 15;
    if new_exp >= 31 {
        return sign | 0x7c00;
    }
    if new_exp <= 0 {
        if new_exp < -10 {
            return sign;
        }
        let mant = (frac | 0x800000) >> (1 - new_exp + 13);
        return sign | (mant as u16);
    }
    sign | ((new_exp as u16) << 10) | ((frac >> 13) as u16)
}

fn f16_to_f32(h: u16) -> f32 {
    let sign = ((h & 0x8000) as u32) << 16;
    let exp = ((h >> 10) & 0x1f) as i32;
    let frac = (h & 0x03ff) as u32;
    if exp == 0 {
        if frac == 0 {
            return f32::from_bits(sign);
        }
        let mut e = -14;
        let mut m = frac;
        while (m & 0x0400) == 0 {
            m <<= 1;
            e -= 1;
        }
        m &= 0x03ff;
        let f_exp = ((e + 127) as u32) << 23;
        return f32::from_bits(sign | f_exp | (m << 13));
    }
    if exp == 31 {
        return f32::from_bits(sign | 0x7f800000 | (frac << 13));
    }
    let f_exp = ((exp - 15 + 127) as u32) << 23;
    f32::from_bits(sign | f_exp | (frac << 13))
}

fn decode_rgba16f(raw: &[u8]) -> Vec<[f32; 4]> {
    raw.chunks_exact(8)
        .map(|c| {
            [
                f16_to_f32(u16::from_le_bytes([c[0], c[1]])),
                f16_to_f32(u16::from_le_bytes([c[2], c[3]])),
                f16_to_f32(u16::from_le_bytes([c[4], c[5]])),
                f16_to_f32(u16::from_le_bytes([c[6], c[7]])),
            ]
        })
        .collect()
}

fn encode_rgba16f(pixels: &[[f32; 4]]) -> Vec<u8> {
    let mut out = Vec::with_capacity(pixels.len() * 8);
    for p in pixels {
        for &c in p {
            out.extend_from_slice(&f32_to_f16(c).to_le_bytes());
        }
    }
    out
}

fn push_bytes(arena: &mut Vec<u8>, data: &[u8]) -> ByteRange {
    let offset = arena.len() as u32;
    arena.extend_from_slice(data);
    ByteRange {
        offset,
        length: data.len() as u32,
    }
}

fn submit_and_read(
    gpu: &mut exact_gpu_wgpu::WgpuDevice,
    id: u64,
    frame: &Frame,
    expected_readbacks: usize,
) -> Vec<(u64, Vec<u8>)> {
    gpu.submit(SubmissionId(id), frame);
    let mut got = Vec::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while got.len() < expected_readbacks {
        for reply in gpu.poll() {
            match reply.body {
                ReplyBody::Readback { id, bytes, .. } => got.push((id, bytes)),
                ReplyBody::Fault { reason, .. } => panic!("GPU fault: {reason}"),
                ReplyBody::Refused(r) => panic!("GPU refused: {r:?}"),
                _ => {}
            }
        }
        assert!(std::time::Instant::now() < deadline, "GPU watchdog");
        std::thread::yield_now();
    }
    got.sort_by_key(|(rid, _)| *rid);
    got
}

#[test]
fn camera_motion_pass_matches_analytical_projection_and_sky() {
    let mut gpu = pollster::block_on(exact_gpu_wgpu::WgpuDevice::new(Capabilities::default()))
        .expect("headless wgpu adapter");

    let rsize = [8u32, 8u32];
    let mut commands = Vec::new();
    let mut bytes = Vec::new();

    let handles = ComputePassHandles {
        shader: Handle::new(10, 1),
        bgl: Handle::new(10, 1),
        pl: Handle::new(10, 1),
        pipeline: Handle::new(10, 1),
        params_buffer: Handle::new(10, 1),
    };
    CameraMotionPass::emit_setup(handles, &mut commands, &mut bytes);
    let pass = CameraMotionPass::new(handles);

    let make_tex = |idx: u32, format: Format, usage: TextureUsage, cmds: &mut Vec<Command>| {
        let t = Handle::new(idx, 1);
        let v = Handle::new(idx, 1);
        cmds.push(Command::CreateTexture(
            t,
            TextureDesc {
                size: Size {
                    width: rsize[0],
                    height: rsize[1],
                },
                format,
                usage,
                samples: SampleCount::One,
                layers: 0,
            },
        ));
        cmds.push(Command::CreateTextureView(v, t));
        (t, v)
    };

    let (_, depth_geom_view) = make_tex(
        20,
        Format::Depth32Float,
        TextureUsage::TEXTURE_BINDING | TextureUsage::RENDER_ATTACHMENT,
        &mut commands,
    );
    let (_, depth_sky_view) = make_tex(
        21,
        Format::Depth32Float,
        TextureUsage::TEXTURE_BINDING | TextureUsage::RENDER_ATTACHMENT,
        &mut commands,
    );
    let (mv_static_tex, mv_static_view) = make_tex(
        22,
        Format::Rgba16Float,
        TextureUsage::STORAGE_BINDING | TextureUsage::COPY_SRC,
        &mut commands,
    );
    let (mv_geom_tex, mv_geom_view) = make_tex(
        23,
        Format::Rgba16Float,
        TextureUsage::STORAGE_BINDING | TextureUsage::COPY_SRC,
        &mut commands,
    );
    let (mv_sky_tex, mv_sky_view) = make_tex(
        24,
        Format::Rgba16Float,
        TextureUsage::STORAGE_BINDING | TextureUsage::COPY_SRC,
        &mut commands,
    );

    // Clear depth_geom to 0.02 (z = near/0.02 = 5.0m for near=0.1) and depth_sky to 0.0 (far/sky).
    let near = 0.1_f32;
    let geom_depth = 0.02_f32;
    for (view, clear_d, pid) in [(depth_geom_view, geom_depth, 1), (depth_sky_view, 0.0, 2)] {
        commands.push(Command::BeginRenderPass(PassDesc {
            colors: Vec::new(),
            depth: Some(DepthAttachment {
                view,
                load: DepthLoad::Clear(Scalar::new(clear_d)),
                store: Store::Store,
            }),
            reads: Vec::new(),
            pass: pid,
        }));
        commands.push(Command::EndRenderPass);
    }

    let proj = perspective_reverse_z(0.8, 1.0, near);
    let prev_vp = proj;
    // Move camera right (+0.2m) and yaw slightly (0.04 rad).
    let curr_view = mul_mat4(
        &yaw_mat4(0.04),
        &translation_mat4(Vec3::new(-0.2, 0.0, 0.0)),
    );
    let curr_vp = mul_mat4(&proj, &curr_view);
    let curr_inv_vp = invert_mat4(&curr_vp).expect("invertible curr_vp");
    let prev_inv_vp = invert_mat4(&prev_vp).expect("invertible prev_vp");
    let j_ndc = jitter_ndc([0.25, -0.375], rsize);

    // 1. Static camera with non-zero jitter must produce exact [0, 0] MV.
    pass.emit_dispatch(
        rsize,
        j_ndc,
        &prev_inv_vp,
        &prev_vp,
        false,
        Handle::new(50, 1),
        depth_geom_view,
        mv_static_view,
        10,
        &mut commands,
        &mut bytes,
    )
    .unwrap();

    // 2. Moving camera on geometry depth = 0.02 (unjittered).
    pass.emit_dispatch(
        rsize,
        [0.0, 0.0],
        &curr_inv_vp,
        &prev_vp,
        false,
        Handle::new(51, 1),
        depth_geom_view,
        mv_geom_view,
        11,
        &mut commands,
        &mut bytes,
    )
    .unwrap();

    // 3. Moving camera on sky depth = 0.0 (unjittered).
    pass.emit_dispatch(
        rsize,
        [0.0, 0.0],
        &curr_inv_vp,
        &prev_vp,
        false,
        Handle::new(52, 1),
        depth_sky_view,
        mv_sky_view,
        12,
        &mut commands,
        &mut bytes,
    )
    .unwrap();

    commands.push(Command::ReadTexture {
        texture: mv_static_tex,
        into: 1,
    });
    commands.push(Command::ReadTexture {
        texture: mv_geom_tex,
        into: 2,
    });
    commands.push(Command::ReadTexture {
        texture: mv_sky_tex,
        into: 3,
    });

    let got = submit_and_read(&mut gpu, 1, &Frame { commands, bytes }, 3);
    let mv_static = decode_rgba16f(&got[0].1);
    let mv_geom = decode_rgba16f(&got[1].1);
    let mv_sky = decode_rgba16f(&got[2].1);

    for px in &mv_static {
        assert!(
            px[0].abs() < 1e-3 && px[1].abs() < 1e-3,
            "static camera MV must be 0, got {:?}",
            &px[0..2]
        );
    }

    // Center pixel (4, 4): compare GPU geometry MV against analytical compute_motion_vector_uv.
    let cx = 4usize;
    let cy = 4usize;
    let uv = [(cx as f32 + 0.5) / 8.0, (cy as f32 + 0.5) / 8.0];
    let ndc = [uv[0] * 2.0 - 1.0, 1.0 - uv[1] * 2.0];
    let world_h = [
        curr_inv_vp[0] * ndc[0]
            + curr_inv_vp[4] * ndc[1]
            + curr_inv_vp[8] * geom_depth
            + curr_inv_vp[12],
        curr_inv_vp[1] * ndc[0]
            + curr_inv_vp[5] * ndc[1]
            + curr_inv_vp[9] * geom_depth
            + curr_inv_vp[13],
        curr_inv_vp[2] * ndc[0]
            + curr_inv_vp[6] * ndc[1]
            + curr_inv_vp[10] * geom_depth
            + curr_inv_vp[14],
        curr_inv_vp[3] * ndc[0]
            + curr_inv_vp[7] * ndc[1]
            + curr_inv_vp[11] * geom_depth
            + curr_inv_vp[15],
    ];
    let world_pt = Vec3::new(
        world_h[0] / world_h[3],
        world_h[1] / world_h[3],
        world_h[2] / world_h[3],
    );
    let expected_geom = compute_motion_vector_uv(&MotionInput {
        local_pos: world_pt,
        prev_rendered_pose: Pose::IDENTITY,
        curr_rendered_pose: Pose::IDENTITY,
        prev_unjittered_vp: prev_vp,
        curr_unjittered_vp: curr_vp,
    });
    let got_geom = mv_geom[cy * 8 + cx];
    assert!(
        (got_geom[0] - expected_geom[0]).abs() < 2e-3
            && (got_geom[1] - expected_geom[1]).abs() < 2e-3,
        "geometry MV mismatch: got={:?}, expected={expected_geom:?}",
        &got_geom[0..2]
    );

    let expected_sky = compute_sky_motion_vector_uv(uv, &prev_vp, &curr_inv_vp);
    let got_sky = mv_sky[cy * 8 + cx];
    assert!(
        (got_sky[0] - expected_sky[0]).abs() < 2e-3 && (got_sky[1] - expected_sky[1]).abs() < 2e-3,
        "sky MV mismatch: got={:?}, expected={expected_sky:?}",
        &got_sky[0..2]
    );
}

#[test]
fn bilinear_and_filmic_tonemap_passes_end_to_end() {
    let mut gpu = pollster::block_on(exact_gpu_wgpu::WgpuDevice::new(Capabilities::default()))
        .expect("headless wgpu adapter");

    let rsize = [4u32, 4u32];
    let dsize = [8u32, 8u32];
    let mut commands = Vec::new();
    let mut bytes = Vec::new();

    let bil_handles = ComputePassHandles {
        shader: Handle::new(100, 1),
        bgl: Handle::new(100, 1),
        pl: Handle::new(100, 1),
        pipeline: Handle::new(100, 1),
        params_buffer: Handle::new(100, 1),
    };
    BilinearPass::emit_setup(bil_handles, &mut commands, &mut bytes);
    let bil = BilinearPass::new(bil_handles);

    let tm_handles = ComputePassHandles {
        shader: Handle::new(101, 1),
        bgl: Handle::new(101, 1),
        pl: Handle::new(101, 1),
        pipeline: Handle::new(101, 1),
        params_buffer: Handle::new(101, 1),
    };
    FilmicToneMapPass::emit_setup(tm_handles, &mut commands, &mut bytes);
    let tm = FilmicToneMapPass::new(tm_handles);

    let hdr_in_tex = Handle::new(110, 1);
    let hdr_in_view = Handle::new(110, 1);
    let hdr_up_tex = Handle::new(111, 1);
    let hdr_up_view = Handle::new(111, 1);
    let ldr_out_tex = Handle::new(112, 1);
    let ldr_out_view = Handle::new(112, 1);

    for (t, v, sz, fmt, usage) in [
        (
            hdr_in_tex,
            hdr_in_view,
            rsize,
            Format::Rgba16Float,
            TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
        ),
        (
            hdr_up_tex,
            hdr_up_view,
            dsize,
            Format::Rgba16Float,
            TextureUsage::TEXTURE_BINDING | TextureUsage::STORAGE_BINDING | TextureUsage::COPY_SRC,
        ),
        (
            ldr_out_tex,
            ldr_out_view,
            dsize,
            Format::Rgba8Unorm,
            TextureUsage::STORAGE_BINDING | TextureUsage::COPY_SRC,
        ),
    ] {
        commands.push(Command::CreateTexture(
            t,
            TextureDesc {
                size: Size {
                    width: sz[0],
                    height: sz[1],
                },
                format: fmt,
                usage,
                samples: SampleCount::One,
                layers: 0,
            },
        ));
        commands.push(Command::CreateTextureView(v, t));
    }

    // Physical HDR horizontal ramp: 0, 8192, 16384, 32768 cd/m^2.
    let mut hdr_pixels = Vec::with_capacity(16);
    for _y in 0..4 {
        for x in 0..4 {
            let v = match x {
                0 => 0.0,
                1 => 8192.0,
                2 => 16384.0,
                _ => 32768.0,
            };
            hdr_pixels.push([v, v, v, 1.0]);
        }
    }
    let range = push_bytes(&mut bytes, &encode_rgba16f(&hdr_pixels));
    commands.push(Command::WriteTexture(
        hdr_in_tex,
        Rect {
            x: 0,
            y: 0,
            width: rsize[0],
            height: rsize[1],
        },
        range,
        rsize[0] * 8,
        0,
    ));

    bil.emit_dispatch(
        rsize,
        dsize,
        Handle::new(120, 1),
        hdr_in_view,
        hdr_up_view,
        10,
        &mut commands,
        &mut bytes,
    )
    .unwrap();
    tm.emit_dispatch(
        dsize,
        -15.0,
        Handle::new(121, 1),
        hdr_up_view,
        ldr_out_view,
        11,
        &mut commands,
        &mut bytes,
    )
    .unwrap();

    commands.push(Command::ReadTexture {
        texture: hdr_up_tex,
        into: 1,
    });
    commands.push(Command::ReadTexture {
        texture: ldr_out_tex,
        into: 2,
    });

    let got = submit_and_read(&mut gpu, 1, &Frame { commands, bytes }, 2);
    let up = decode_rgba16f(&got[0].1);
    let ldr = &got[1].1;

    // Row 4 must be monotonically increasing in both linear HDR and tonemapped sRGB.
    let row = 4 * 8;
    for x in 0..7 {
        assert!(
            up[row + x][0] <= up[row + x + 1][0] + 1.0,
            "bilinear ramp must be monotonic: {} vs {}",
            up[row + x][0],
            up[row + x + 1][0]
        );
        let a = ldr[(row + x) * 4];
        let b = ldr[(row + x + 1) * 4];
        assert!(a <= b, "tonemapped ramp must be monotonic: {a} vs {b}");
    }
    assert_eq!(ldr[row * 4], 0, "zero radiance maps to black");
    let right_srgb = ldr[(row + 7) * 4];
    assert!(
        (190..=245).contains(&right_srgb),
        "32768 cd/m^2 at -15 EV (1.0 exposed) should land in filmic shoulder, got {right_srgb}"
    );
}

#[test]
fn fsr3_disocclusion_resets_revealed_background_cleanly() {
    let mut gpu = pollster::block_on(exact_gpu_wgpu::WgpuDevice::new(Capabilities::default()))
        .expect("headless wgpu adapter");

    let rsize = [8u32, 8u32];
    let dsize = [16u32, 16u32];
    let r_count = (rsize[0] * rsize[1]) as usize;
    let d_count = (dsize[0] * dsize[1]) as usize;

    let mut commands = Vec::new();
    let mut bytes = Vec::new();

    let handles = Fsr3PipelineHandles {
        prepare_shader: Handle::new(200, 1),
        prepare_bgl: Handle::new(200, 1),
        prepare_pl: Handle::new(200, 1),
        prepare_pipeline: Handle::new(200, 1),
        accumulate_shader: Handle::new(201, 1),
        accumulate_bgl: Handle::new(201, 1),
        accumulate_pl: Handle::new(201, 1),
        accumulate_pipeline: Handle::new(201, 1),
        rcas_shader: Handle::new(202, 1),
        rcas_bgl: Handle::new(202, 1),
        rcas_pl: Handle::new(202, 1),
        rcas_pipeline: Handle::new(202, 1),
        params_buffer: Handle::new(200, 1),
    };
    Fsr3Pass::emit_setup(handles, &mut commands, &mut bytes);

    let mut make_tex = |idx: u32, sz: [u32; 2], fmt: Format, usage: TextureUsage| {
        let t = Handle::new(idx, 1);
        let v = Handle::new(idx, 1);
        commands.push(Command::CreateTexture(
            t,
            TextureDesc {
                size: Size {
                    width: sz[0],
                    height: sz[1],
                },
                format: fmt,
                usage,
                samples: SampleCount::One,
                layers: 0,
            },
        ));
        commands.push(Command::CreateTextureView(v, t));
        (t, v)
    };

    let (color_tex, color_view) = make_tex(
        210,
        rsize,
        Format::Rgba16Float,
        TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
    );
    let (_, depth_view) = make_tex(
        211,
        rsize,
        Format::Depth32Float,
        TextureUsage::TEXTURE_BINDING | TextureUsage::RENDER_ATTACHMENT,
    );
    let (mv_tex, mv_view) = make_tex(
        212,
        rsize,
        Format::Rgba16Float,
        TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
    );
    let (react_tex, react_view) = make_tex(
        213,
        rsize,
        Format::R8Unorm,
        TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
    );
    let (prev_depth_tex, prev_depth_view) = make_tex(
        214,
        rsize,
        Format::R32Float,
        TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
    );
    let (_, dilated_mv_view) = make_tex(
        215,
        rsize,
        Format::Rgba16Float,
        TextureUsage::TEXTURE_BINDING | TextureUsage::STORAGE_BINDING,
    );
    let (_, dilated_depth_view) = make_tex(
        216,
        rsize,
        Format::R32Float,
        TextureUsage::TEXTURE_BINDING | TextureUsage::STORAGE_BINDING,
    );
    let (hist_in_tex, hist_in_view) = make_tex(
        217,
        dsize,
        Format::Rgba16Float,
        TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
    );
    let (_, hist_out_view) = make_tex(
        218,
        dsize,
        Format::Rgba16Float,
        TextureUsage::TEXTURE_BINDING | TextureUsage::STORAGE_BINDING,
    );
    let (out_tex, out_view) = make_tex(
        219,
        dsize,
        Format::Rgba16Float,
        TextureUsage::STORAGE_BINDING | TextureUsage::COPY_SRC,
    );

    // Current frame is newly revealed bright sky (depth = 0.0, color = 0.9) where
    // previous frame had close foreground (prev_depth = 0.5, history = dark 0.1).
    commands.push(Command::BeginRenderPass(PassDesc {
        colors: Vec::new(),
        depth: Some(DepthAttachment {
            view: depth_view,
            load: DepthLoad::Clear(Scalar::new(0.0)),
            store: Store::Store,
        }),
        reads: Vec::new(),
        pass: 1,
    }));
    commands.push(Command::EndRenderPass);

    let r_rect = || Rect {
        x: 0,
        y: 0,
        width: rsize[0],
        height: rsize[1],
    };
    let d_rect = Rect {
        x: 0,
        y: 0,
        width: dsize[0],
        height: dsize[1],
    };
    // Include one dark corner pixel so neighborhood AABB spans [0.1, 0.9]; only depth
    // disocclusion rejects the dark foreground history at the center!
    let mut color_px = vec![[0.9_f32, 0.9, 0.9, 1.0]; r_count];
    color_px[3 * 8 + 3] = [0.1, 0.1, 0.1, 1.0];
    let c_range = push_bytes(&mut bytes, &encode_rgba16f(&color_px));
    commands.push(Command::WriteTexture(
        color_tex,
        r_rect(),
        c_range,
        rsize[0] * 8,
        0,
    ));

    let mv_px = vec![[0.0_f32, 0.0, 0.0, 0.0]; r_count];
    let m_range = push_bytes(&mut bytes, &encode_rgba16f(&mv_px));
    commands.push(Command::WriteTexture(
        mv_tex,
        r_rect(),
        m_range,
        rsize[0] * 8,
        0,
    ));

    let react_px = vec![0u8; r_count];
    let re_range = push_bytes(&mut bytes, &react_px);
    commands.push(Command::WriteTexture(
        react_tex,
        r_rect(),
        re_range,
        rsize[0],
        0,
    ));

    let prev_depth_raw: Vec<u8> = (0..r_count).flat_map(|_| 0.5_f32.to_le_bytes()).collect();
    let pd_range = push_bytes(&mut bytes, &prev_depth_raw);
    commands.push(Command::WriteTexture(
        prev_depth_tex,
        r_rect(),
        pd_range,
        rsize[0] * 4,
        0,
    ));

    let hist_px = vec![[0.1_f32, 0.1, 0.1, 16.0]; d_count];
    let h_range = push_bytes(&mut bytes, &encode_rgba16f(&hist_px));
    commands.push(Command::WriteTexture(
        hist_in_tex,
        d_rect,
        h_range,
        dsize[0] * 8,
        0,
    ));

    let fsr3 = Fsr3Pass::new(
        handles,
        Handle::new(230, 1),
        Handle::new(231, 1),
        Handle::new(232, 1),
        prev_depth_view,
        dilated_mv_view,
        dilated_depth_view,
        hist_out_view,
    );
    let params = Fsr3Params::new(rsize, dsize, [0.0, 0.0], 1.0, 0.0, false);
    fsr3.emit_dispatch(
        &params,
        &Fsr3FrameBindings {
            prepare_bg: Handle::new(230, 1),
            accumulate_bg: Handle::new(231, 1),
            rcas_bg: Handle::new(232, 1),
            color: color_view,
            depth: depth_view,
            motion: mv_view,
            reactive: react_view,
            prev_depth: prev_depth_view,
            dilated_mv: dilated_mv_view,
            dilated_depth: dilated_depth_view,
            history_in: hist_in_view,
            history_out: hist_out_view,
            sharpened_out: out_view,
        },
        10,
        &mut commands,
        &mut bytes,
    )
    .unwrap();

    commands.push(Command::ReadTexture {
        texture: out_tex,
        into: 1,
    });

    let got = submit_and_read(&mut gpu, 1, &Frame { commands, bytes }, 1);
    let out = decode_rgba16f(&got[0].1);
    // Pixel (9, 9) sits near render (4, 4) (adjacent to dark corner (3,3) so AABB includes 0.1);
    // depth disocclusion (0.5 -> 0.0) must drive output close to newly revealed 0.9 sky.
    let center = out[9 * 16 + 9][0];
    assert!(
        center > 0.72,
        "depth disocclusion must reject dark foreground history (0.1) in favor of sky (0.9), got {center:.4}"
    );
}

#[test]
fn edr_tonemap_preserves_hdr_headroom_and_sanitizes_nan() {
    let mut gpu = pollster::block_on(exact_gpu_wgpu::WgpuDevice::new(Capabilities::default()))
        .expect("GPU adapter required for EDR tonemap check");
    let size = [8u32, 8u32];
    let mut commands = Vec::new();
    let mut bytes = Vec::new();

    let handles = ComputePassHandles {
        shader: Handle::new(1, 1),
        bgl: Handle::new(1, 1),
        pl: Handle::new(1, 1),
        pipeline: Handle::new(1, 1),
        params_buffer: Handle::new(1, 1),
    };
    EdrToneMapPass::emit_setup(handles, &mut commands, &mut bytes);

    let hdr_tex = Handle::new(10, 1);
    let hdr_view = Handle::new(10, 1);
    let edr_tex = Handle::new(11, 1);
    let edr_view = Handle::new(11, 1);
    commands.push(Command::CreateTexture(
        hdr_tex,
        TextureDesc {
            size: Size {
                width: size[0],
                height: size[1],
            },
            format: Format::Rgba16Float,
            usage: TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
            samples: SampleCount::One,
            layers: 0,
        },
    ));
    commands.push(Command::CreateTextureView(hdr_view, hdr_tex));
    commands.push(Command::CreateTexture(
        edr_tex,
        TextureDesc {
            size: Size {
                width: size[0],
                height: size[1],
            },
            format: Format::Rgba16Float,
            usage: TextureUsage::STORAGE_BINDING | TextureUsage::COPY_SRC,
            samples: SampleCount::One,
            layers: 0,
        },
    ));
    commands.push(Command::CreateTextureView(edr_view, edr_tex));

    let mut pixels = vec![[0.5f32, 0.5, 0.5, 1.0]; (size[0] * size[1]) as usize];
    pixels[0] = [0.0, 0.0, 0.0, 1.0];
    pixels[1] = [100.0, 100.0, 100.0, 1.0];
    let mut raw = encode_rgba16f(&pixels);
    // Inject NaN into pixel 2 directly in half-float bits.
    for ch in 0..3 {
        let at = 2 * 8 + ch * 2;
        raw[at..at + 2].copy_from_slice(&0x7e00u16.to_le_bytes());
    }
    let range = push_bytes(&mut bytes, &raw);
    commands.push(Command::WriteTexture(
        hdr_tex,
        Rect {
            x: 0,
            y: 0,
            width: size[0],
            height: size[1],
        },
        range,
        size[0] * 8,
        0,
    ));

    let pass = EdrToneMapPass::new(handles);
    let headroom = 2.5;
    pass.emit_dispatch(
        size,
        0.0,
        headroom,
        Handle::new(20, 1),
        hdr_view,
        edr_view,
        1,
        &mut commands,
        &mut bytes,
    )
    .unwrap();
    commands.push(Command::ReadTexture {
        texture: edr_tex,
        into: 1,
    });

    let got = submit_and_read(&mut gpu, 1, &Frame { commands, bytes }, 1);
    let out = decode_rgba16f(&got[0].1);
    assert!(out[0][0] <= 1e-4, "black should stay black: {:?}", out[0]);
    assert!(
        out[1][0] > 1.5 && out[1][0] <= headroom + 1e-3,
        "bright HDR highlight should extend above 1.0 within headroom {headroom}: {:?}",
        out[1]
    );
    assert!(
        out[2][0].is_finite() && out[2][0] == 0.0,
        "NaN input must sanitize to 0.0: {:?}",
        out[2]
    );
}

#[test]
fn seeded_fsr3_and_pipeline_invalid_inputs_are_refused() {
    let valid_fsr = Fsr3Params::new([64, 64], [128, 128], [0.0, 0.0], 1.0, 0.5, false);
    assert!(valid_fsr.validate().is_ok());

    assert_eq!(
        Fsr3Params::new([0, 64], [128, 128], [0.0, 0.0], 1.0, 0.5, false).validate(),
        Err(UpscaleError::ZeroDimension([0, 64]))
    );
    assert_eq!(
        Fsr3Params::new([64, 64], [0, 128], [0.0, 0.0], 1.0, 0.5, false).validate(),
        Err(UpscaleError::ZeroDimension([0, 128]))
    );
    assert_eq!(
        Fsr3Params::new([129, 64], [128, 128], [0.0, 0.0], 1.0, 0.5, false).validate(),
        Err(UpscaleError::RenderExceedsDisplay {
            render: [129, 64],
            display: [128, 128],
        })
    );
    assert_eq!(
        Fsr3Params::new(
            [64, 64],
            [MAX_DIMENSION + 1, 128],
            [0.0, 0.0],
            1.0,
            0.5,
            false
        )
        .validate(),
        Err(UpscaleError::DimensionExceedsMax {
            size: [MAX_DIMENSION + 1, 128],
            max: MAX_DIMENSION,
        })
    );
    assert_eq!(
        Fsr3Params::new([64, 64], [128, 128], [f32::NAN, 0.0], 1.0, 0.5, false).validate(),
        Err(UpscaleError::NonFiniteInput)
    );
    assert_eq!(
        Fsr3Params::new([64, 64], [128, 128], [0.0, 0.0], 1.0, f32::INFINITY, false).validate(),
        Err(UpscaleError::NonFiniteInput)
    );
    assert_eq!(
        Fsr3Params::new([64, 64], [128, 128], [0.0, 0.0], 0.0, 0.5, false).validate(),
        Err(UpscaleError::InvalidPreExposure(0.0))
    );
    let mut bad_alpha = valid_fsr;
    bad_alpha.alpha_min = 0.0;
    assert!(matches!(
        bad_alpha.validate(),
        Err(UpscaleError::InvalidHistoryAlpha { .. })
    ));
    let mut bad_samples = valid_fsr;
    bad_samples.max_samples = 0.0;
    assert_eq!(bad_samples.validate(), Err(UpscaleError::NonFiniteInput));
    let mut bad_gamma = valid_fsr;
    bad_gamma.gamma = -1.0;
    assert_eq!(bad_gamma.validate(), Err(UpscaleError::InvalidGamma(-1.0)));

    let handles = ComputePassHandles {
        shader: Handle::new(1, 1),
        bgl: Handle::new(1, 1),
        pl: Handle::new(1, 1),
        pipeline: Handle::new(1, 1),
        params_buffer: Handle::new(1, 1),
    };
    let mut cmds = Vec::new();
    let mut bytes = Vec::new();
    let ident = [
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ];
    let mut bad_mat = ident;
    bad_mat[0] = f32::NAN;

    let cam = CameraMotionPass::new(handles);
    assert_eq!(
        cam.emit_dispatch(
            [64, 64],
            [0.0, 0.0],
            &bad_mat,
            &ident,
            false,
            Handle::new(2, 1),
            Handle::new(3, 1),
            Handle::new(4, 1),
            1,
            &mut cmds,
            &mut bytes,
        ),
        Err(UpscaleError::NonFiniteInput)
    );

    let bil = BilinearPass::new(handles);
    assert_eq!(
        bil.emit_dispatch(
            [0, 64],
            [128, 128],
            Handle::new(2, 1),
            Handle::new(3, 1),
            Handle::new(4, 1),
            1,
            &mut cmds,
            &mut bytes,
        ),
        Err(UpscaleError::ZeroDimension([0, 64]))
    );

    let filmic = FilmicToneMapPass::new(handles);
    assert_eq!(
        filmic.emit_dispatch(
            [128, 128],
            f32::NAN,
            Handle::new(2, 1),
            Handle::new(3, 1),
            Handle::new(4, 1),
            1,
            &mut cmds,
            &mut bytes,
        ),
        Err(UpscaleError::NonFiniteInput)
    );
    assert!(matches!(
        filmic.emit_dispatch(
            [128, 128],
            200.0,
            Handle::new(2, 1),
            Handle::new(3, 1),
            Handle::new(4, 1),
            1,
            &mut cmds,
            &mut bytes,
        ),
        Err(UpscaleError::InvalidPreExposure(_))
    ));

    let edr = EdrToneMapPass::new(handles);
    assert_eq!(
        edr.emit_dispatch(
            [128, 128],
            0.0,
            0.5,
            Handle::new(2, 1),
            Handle::new(3, 1),
            Handle::new(4, 1),
            1,
            &mut cmds,
            &mut bytes,
        ),
        Err(UpscaleError::NonFiniteInput)
    );
    assert_eq!(
        edr.emit_dispatch(
            [128, 128],
            f32::INFINITY,
            2.0,
            Handle::new(2, 1),
            Handle::new(3, 1),
            Handle::new(4, 1),
            1,
            &mut cmds,
            &mut bytes,
        ),
        Err(UpscaleError::NonFiniteInput)
    );
    assert!(
        cmds.is_empty(),
        "refused dispatches must emit zero commands"
    );
}

#[test]
fn persistent_bind_groups_reuse_across_frames_with_zero_handle_churn() {
    let mut gpu = pollster::block_on(exact_gpu_wgpu::WgpuDevice::new(Capabilities::default()))
        .expect("headless wgpu adapter");

    let rsize = [4u32, 4u32];
    let dsize = [8u32, 8u32];
    let mut setup_cmds = Vec::new();
    let mut setup_bytes = Vec::new();

    let bil_h = ComputePassHandles {
        shader: Handle::new(500, 1),
        bgl: Handle::new(500, 1),
        pl: Handle::new(500, 1),
        pipeline: Handle::new(500, 1),
        params_buffer: Handle::new(500, 1),
    };
    BilinearPass::emit_setup(bil_h, &mut setup_cmds, &mut setup_bytes);
    let bil = BilinearPass::new(bil_h);

    let tm_h = ComputePassHandles {
        shader: Handle::new(501, 1),
        bgl: Handle::new(501, 1),
        pl: Handle::new(501, 1),
        pipeline: Handle::new(501, 1),
        params_buffer: Handle::new(501, 1),
    };
    FilmicToneMapPass::emit_setup(tm_h, &mut setup_cmds, &mut setup_bytes);
    let tm = FilmicToneMapPass::new(tm_h);

    let in_tex = Handle::new(510, 1);
    let in_view = Handle::new(510, 1);
    let hdr_tex = Handle::new(511, 1);
    let hdr_view = Handle::new(511, 1);
    let ldr_tex = Handle::new(512, 1);
    let ldr_view = Handle::new(512, 1);

    let rw = TextureUsage::TEXTURE_BINDING | TextureUsage::STORAGE_BINDING;
    setup_cmds.push(Command::CreateTexture(
        in_tex,
        TextureDesc {
            size: Size {
                width: rsize[0],
                height: rsize[1],
            },
            format: Format::Rgba16Float,
            usage: TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
            samples: SampleCount::One,
            layers: 0,
        },
    ));
    setup_cmds.push(Command::CreateTextureView(in_view, in_tex));
    setup_cmds.push(Command::CreateTexture(
        hdr_tex,
        TextureDesc {
            size: Size {
                width: dsize[0],
                height: dsize[1],
            },
            format: Format::Rgba16Float,
            usage: rw,
            samples: SampleCount::One,
            layers: 0,
        },
    ));
    setup_cmds.push(Command::CreateTextureView(hdr_view, hdr_tex));
    setup_cmds.push(Command::CreateTexture(
        ldr_tex,
        TextureDesc {
            size: Size {
                width: dsize[0],
                height: dsize[1],
            },
            format: Format::Rgba8Unorm,
            usage: rw | TextureUsage::COPY_SRC,
            samples: SampleCount::One,
            layers: 0,
        },
    ));
    setup_cmds.push(Command::CreateTextureView(ldr_view, ldr_tex));

    let px_bytes = encode_rgba16f(&[[2.0, 1.5, 1.0, 1.0]; 16]);
    let px_range = push_bytes(&mut setup_bytes, &px_bytes);
    setup_cmds.push(Command::WriteTexture(
        in_tex,
        Rect {
            x: 0,
            y: 0,
            width: rsize[0],
            height: rsize[1],
        },
        px_range,
        rsize[0] * 8,
        0,
    ));

    let bil_bg = Handle::new(520, 1);
    let tm_bg = Handle::new(521, 1);
    bil.emit_create_bind_group(bil_bg, in_view, hdr_view, &mut setup_cmds);
    tm.emit_create_bind_group(tm_bg, hdr_view, ldr_view, &mut setup_cmds);

    let setup_frame = Frame {
        commands: setup_cmds,
        bytes: setup_bytes,
    };
    submit_and_read(&mut gpu, 1, &setup_frame, 0);

    // Run 5 frames reusing the exact same persistent bind groups with zero CreateBindGroup/Destroy churn.
    let mut last_readback = Vec::new();
    for frame_i in 0..5u64 {
        let mut cmds = Vec::new();
        let mut bytes = Vec::new();
        bil.emit_dispatch_bound(
            rsize,
            dsize,
            bil_bg,
            in_view,
            hdr_view,
            10,
            &mut cmds,
            &mut bytes,
        )
        .unwrap();
        tm.emit_dispatch_graded_bound(
            dsize,
            0.0,
            &ToneMapGrading::NEUTRAL,
            tm_bg,
            hdr_view,
            ldr_view,
            11,
            &mut cmds,
            &mut bytes,
        )
        .unwrap();
        assert!(
            !cmds.iter().any(|c| matches!(
                c,
                Command::CreateBindGroup(..) | Command::Destroy(Kind::BindGroup, _)
            )),
            "persistent bind group dispatch must emit zero CreateBindGroup/Destroy commands"
        );
        let readback = frame_i == 4;
        if readback {
            cmds.push(Command::ReadTexture {
                texture: ldr_tex,
                into: 1,
            });
        }
        let frame = Frame {
            commands: cmds,
            bytes,
        };
        let got = submit_and_read(&mut gpu, frame_i + 2, &frame, usize::from(readback));
        if let Some((_, rb)) = got.into_iter().next() {
            last_readback = rb;
        }
    }
    assert_eq!(last_readback.len(), (dsize[0] * dsize[1] * 4) as usize);
    assert!(
        last_readback[0] > 100 && last_readback[0] > last_readback[2],
        "expected warm lit output from persistent bind group frames, got {:?}",
        &last_readback[..4]
    );
}
