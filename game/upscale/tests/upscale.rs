//! End-to-end verification and seeded negative controls for LLP 1183.028 (`game/upscale`).

use exact_game_core::math::{Pose, Quat, Vec3};
use exact_game_upscale::{
    apply_jitter, compute_motion_vector_for_backend, compute_motion_vector_uv,
    compute_sky_motion_vector_uv, halton, halton_jitter_px, invert_mat4, jitter_ndc, ndc_to_uv,
    phase_count, project_clip, same_tick_frame_poses, Fsr3FrameBindings, Fsr3Params, Fsr3Pass,
    Fsr3PipelineHandles, HistoryDecision, HistoryTracker, MotionBackend, MotionInput,
    QualityPreset, RenderGraphStage, TaauFrameBindings, TaauParams, TaauPass, TaauPipelineHandles,
    UpscaleConfig, UpscaleError, UpscalerBackend, BEHIND_CAMERA_MV_SENTINEL, RENDER_GRAPH_ORDER,
    TAAU_SHADER,
};
use exact_gpu_device::{
    ByteRange, Capabilities, Command, Compare, Cull, DepthAttachment, DepthLoad, DepthState,
    Device, Format, Frame, FrontFace, Handle, PassDesc, PipelineDesc, Rect, ReplyBody, SampleCount,
    Scalar, Size, Span, StencilState, Store, SubmissionId, TextureDesc, TextureUsage, Topology,
};

fn perspective_reverse_z(fov_y: f32, aspect: f32, near: f32, shift: [f32; 2]) -> [f32; 16] {
    let f = 1.0 / exact_game_core::math::tan(fov_y * 0.5);
    // Exact3 right-handed camera looking down -Z, reverse-Z infinite far (near -> 1, inf -> 0).
    [
        f / aspect,
        0.0,
        0.0,
        0.0,
        0.0,
        f,
        0.0,
        0.0,
        shift[0],
        shift[1],
        0.0,
        -1.0,
        0.0,
        0.0,
        near,
        0.0,
    ]
}

fn orthographic_reverse_z(height: f32, aspect: f32, depth: f32, shift: [f32; 2]) -> [f32; 16] {
    let sy = 2.0 / height;
    let sx = sy / aspect;
    let sz = 1.0 / (2.0 * depth);
    [
        sx, 0.0, 0.0, 0.0, 0.0, sy, 0.0, 0.0, 0.0, 0.0, sz, 0.0, shift[0], shift[1], 0.5, 1.0,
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

#[test]
fn jitter_motion_and_backend_conventions() {
    // 1. Scale, mip bias, grad_scale, and render-graph ordering.
    let native = UpscaleConfig::new([1920, 1080], QualityPreset::Native)
        .resolve()
        .unwrap();
    assert_eq!(native.render_size, [1920, 1080]);
    assert_eq!(native.mip_lod_bias, 0.0);
    assert!((native.grad_scale - 1.0).abs() < 1e-6);
    assert_eq!(native.phase_count, 8);

    let perf = UpscaleConfig::new([1920, 1080], QualityPreset::Performance)
        .resolve()
        .unwrap();
    assert_eq!(perf.render_size, [960, 540]);
    assert!((perf.ratio - 2.0).abs() < 1e-5);
    assert!((perf.mip_lod_bias - (-2.0)).abs() < 1e-5);
    assert!((perf.grad_scale - 0.25).abs() < 1e-5);
    assert_eq!(perf.phase_count, 32);

    assert_eq!(
        RENDER_GRAPH_ORDER[0],
        RenderGraphStage::ShadowCascadesUnjittered
    );
    assert_eq!(
        RENDER_GRAPH_ORDER[3],
        RenderGraphStage::TemporalUpscaleToDisplaySize
    );
    assert_eq!(RENDER_GRAPH_ORDER[6], RenderGraphStage::HudAtDisplaySize);

    // 2. 1-based Halton(2, 3) properties.
    assert!((halton(1, 2) - 0.5).abs() < 1e-6);
    assert!((halton(1, 3) - (1.0 / 3.0)).abs() < 1e-6);
    let j0 = halton_jitter_px(0, 8);
    assert!((j0[0] - 0.0).abs() < 1e-6);
    assert!((j0[1] - (1.0 / 3.0 - 0.5)).abs() < 1e-6);
    for frame in 0..phase_count(2.0) {
        let j = halton_jitter_px(frame, 32);
        assert!(j[0] >= -0.5 && j[0] <= 0.5);
        assert!(j[1] >= -0.5 && j[1] <= 0.5);
    }

    // 3. Universal apply_jitter on Perspective, Orthographic, combined VP, Lens::shift, and -0.0 preservation.
    let j_px = [0.25, -0.375];
    let j_ndc = jitter_ndc(j_px, [640, 360]);
    assert!(j_ndc[0] > 0.0 && j_ndc[1] > 0.0); // +y down in pixels -> +y up in NDC negates sign

    let persp = perspective_reverse_z(1.0, 16.0 / 9.0, 0.1, [0.15, -0.05]);
    let ortho = orthographic_reverse_z(10.0, 16.0 / 9.0, 1000.0, [-0.1, 0.2]);
    let view = mul_mat4(
        &yaw_mat4(0.35),
        &translation_mat4(Vec3::new(-1.0, 2.0, -5.0)),
    );
    let combined_persp = mul_mat4(&persp, &view);
    let combined_ortho = mul_mat4(&ortho, &view);

    for vp in [persp, ortho, combined_persp, combined_ortho] {
        let jvp = apply_jitter(&vp, j_ndc);
        for p in [
            Vec3::new(0.0, 0.0, -4.0),
            Vec3::new(1.5, -0.7, -8.0),
            Vec3::new(-2.0, 1.2, -2.5),
        ] {
            let c0 = project_clip(&vp, p);
            let c1 = project_clip(&jvp, p);
            let ndc0 = [c0[0] / c0[3], c0[1] / c0[3]];
            let ndc1 = [c1[0] / c1[3], c1[1] / c1[3]];
            assert!((ndc1[0] - (ndc0[0] + j_ndc[0])).abs() < 1e-5);
            assert!((ndc1[1] - (ndc0[1] + j_ndc[1])).abs() < 1e-5);
            assert!((c1[2] - c0[2]).abs() < 1e-6);
            assert!((c1[3] - c0[3]).abs() < 1e-6);
        }
    }

    // Exact -0.0 bit preservation when jitter is zero.
    let mut neg_zero = persp;
    neg_zero[0] = -0.0;
    neg_zero[5] = -0.0;
    let untouched = apply_jitter(&neg_zero, [0.0, 0.0]);
    assert_eq!(untouched[0].to_bits(), (-0.0_f32).to_bits());
    assert_eq!(untouched[5].to_bits(), (-0.0_f32).to_bits());

    // 4. Frame-to-frame motion vectors + same_tick_frame_poses + behind-camera sentinel + sky reprojection.
    let before = Pose::IDENTITY;
    let now = Pose {
        translation: Vec3::new(2.0, 0.0, 0.0),
        rotation: Quat::IDENTITY,
        scale: Vec3::ONE,
    };
    let (p_same_prev, p_same_curr) = same_tick_frame_poses(before, now, 0.5, 0.5, false);
    assert_eq!(p_same_prev, p_same_curr);
    let vp_static = perspective_reverse_z(1.0, 1.0, 0.1, [0.0, 0.0]);
    let mv_paused = compute_motion_vector_uv(&MotionInput {
        local_pos: Vec3::new(0.0, 0.0, -5.0),
        prev_rendered_pose: p_same_prev,
        curr_rendered_pose: p_same_curr,
        prev_unjittered_vp: vp_static,
        curr_unjittered_vp: vp_static,
    });
    assert_eq!(mv_paused, [0.0, 0.0]);

    let (p_sub_prev, p_sub_curr) = same_tick_frame_poses(before, now, 0.25, 0.75, false);
    let mv_moving = compute_motion_vector_uv(&MotionInput {
        local_pos: Vec3::new(0.0, 0.0, -5.0),
        prev_rendered_pose: p_sub_prev,
        curr_rendered_pose: p_sub_curr,
        prev_unjittered_vp: vp_static,
        curr_unjittered_vp: vp_static,
    });
    // Object moved right (+x), so prev_uv.x < curr_uv.x -> mv_uv.x < 0.
    assert!(mv_moving[0] < -0.01 && mv_moving[1].abs() < 1e-6);

    // Behind-camera point emits finite sentinel [2.0, 2.0].
    let mv_behind = compute_motion_vector_uv(&MotionInput {
        local_pos: Vec3::new(0.0, 0.0, 5.0), // behind camera (+z)
        prev_rendered_pose: Pose::IDENTITY,
        curr_rendered_pose: Pose::IDENTITY,
        prev_unjittered_vp: vp_static,
        curr_unjittered_vp: vp_static,
    });
    assert_eq!(mv_behind, BEHIND_CAMERA_MV_SENTINEL);

    // Sky reprojection under pure yaw rotation.
    let curr_vp = mul_mat4(&vp_static, &yaw_mat4(0.1));
    let prev_vp = vp_static;
    let curr_inv = invert_mat4(&curr_vp).unwrap();
    let sky_mv = compute_sky_motion_vector_uv([0.5, 0.5], &prev_vp, &curr_inv);
    assert!(sky_mv[0].is_finite() && sky_mv[0].abs() > 0.01);
    assert!(sky_mv[1].abs() < 1e-5);

    // 5. All 5 backend sign/scale conventions.
    let rsize = [960, 540];
    let mv_ex = compute_motion_vector_for_backend(
        &MotionInput {
            local_pos: Vec3::new(0.0, 0.0, -5.0),
            prev_rendered_pose: p_sub_prev,
            curr_rendered_pose: p_sub_curr,
            prev_unjittered_vp: vp_static,
            curr_unjittered_vp: vp_static,
        },
        MotionBackend::ExactPortable,
        rsize,
    );
    let mv_mfx = MotionBackend::MetalFxTemporal.backend_motion_vector(mv_ex, rsize);
    let mv_fsr2 = MotionBackend::Fsr2.backend_motion_vector(mv_ex, rsize);
    let mv_fsr3 = MotionBackend::Fsr3.backend_motion_vector(mv_ex, rsize);
    let mv_dlss = MotionBackend::Dlss.backend_motion_vector(mv_ex, rsize);
    assert!((mv_mfx[0] - mv_ex[0] * 960.0).abs() < 1e-4);
    assert_eq!(mv_mfx, mv_fsr2);
    assert_eq!(mv_fsr2, mv_fsr3);
    assert_eq!(mv_fsr3, mv_dlss);

    assert_eq!(
        MotionBackend::ExactPortable.backend_jitter_px(j_px, rsize),
        j_px
    );
    assert_eq!(
        MotionBackend::MetalFxTemporal.backend_jitter_px(j_px, rsize),
        j_px
    );
    assert_eq!(MotionBackend::Fsr2.backend_jitter_px(j_px, rsize), j_px);
    assert_eq!(MotionBackend::Fsr3.backend_jitter_px(j_px, rsize), j_px);
    // DLSS negates pixel jitter relative to ExactPortable/MetalFX/FSR.
    assert_eq!(
        MotionBackend::Dlss.backend_jitter_px(j_px, rsize),
        [-j_px[0], -j_px[1]]
    );
    assert!(
        MotionBackend::MetalFxTemporal
            .conventions(rsize)
            .requires_private_output
    );
    assert_eq!(
        MotionBackend::MetalFxTemporal
            .conventions(rsize)
            .reactive_min_os,
        Some("macOS 14.4 / iOS 17.4")
    );

    // 6. Explicit HistoryTracker decisions.
    let mut tracker = HistoryTracker::new();
    assert_eq!(
        tracker.next_frame([640, 360], [1280, 720], false, false),
        (0, HistoryDecision::ResetFirstFrame)
    );
    assert_eq!(
        tracker.next_frame([640, 360], [1280, 720], false, false),
        (1, HistoryDecision::Accumulate)
    );
    assert_eq!(
        tracker.next_frame([640, 360], [1280, 720], true, false),
        (2, HistoryDecision::ResetCameraCut)
    );
    assert_eq!(
        tracker.next_frame([640, 360], [1280, 720], false, true),
        (3, HistoryDecision::ResetExplicit)
    );
    assert_eq!(
        tracker.next_frame([853, 480], [1280, 720], false, false),
        (4, HistoryDecision::ResetResize)
    );
    assert_eq!(
        tracker.next_frame([853, 480], [1280, 720], false, false),
        (5, HistoryDecision::Accumulate)
    );
}

// IEEE-754 binary16 helpers for RGBA16F / RG16F GPU test fixtures.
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

fn pack_rgba16f(pixels: &[[f32; 4]]) -> Vec<u8> {
    let mut out = Vec::with_capacity(pixels.len() * 8);
    for p in pixels {
        for &c in p {
            out.extend_from_slice(&f32_to_f16(c).to_le_bytes());
        }
    }
    out
}

fn pack_rgba16f_raw(pixels: &[[u16; 4]]) -> Vec<u8> {
    let mut out = Vec::with_capacity(pixels.len() * 8);
    for p in pixels {
        for &c in p {
            out.extend_from_slice(&c.to_le_bytes());
        }
    }
    out
}

fn pack_rg16f(pixels: &[[f32; 2]]) -> Vec<u8> {
    let mut out = Vec::with_capacity(pixels.len() * 4);
    for p in pixels {
        out.extend_from_slice(&f32_to_f16(p[0]).to_le_bytes());
        out.extend_from_slice(&f32_to_f16(p[1]).to_le_bytes());
    }
    out
}

fn unpack_rgba16f(bytes: &[u8]) -> Vec<[f32; 4]> {
    bytes
        .chunks_exact(8)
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

fn push_bytes(arena: &mut Vec<u8>, data: &[u8]) -> ByteRange {
    let offset = arena.len() as u32;
    arena.extend_from_slice(data);
    ByteRange {
        offset,
        length: data.len() as u32,
    }
}

const DEPTH_SPLIT_SHADER: &str = r#"
@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> @builtin(position) vec4<f32> {
    var pos = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    return vec4<f32>(pos[idx], 0.5, 1.0);
}

@fragment
fn fs_main(@builtin(position) pos: vec4<f32>) -> @builtin(frag_depth) f32 {
    // Left half foreground (reverse-Z near = 0.8), right half background (far = 0.2).
    return select(0.2, 0.8, pos.x < 2.0);
}
"#;

struct TaauCase<'a> {
    shader: &'a str,
    color_pixels: &'a [[f32; 4]],
    motion_pixels: &'a [[f32; 2]],
    reactive_pixels: &'a [u8],
    history_raw_u16: &'a [[u16; 4]],
    params: TaauParams,
    split_depth: bool,
}

fn run_taau_shader_case(case: &TaauCase<'_>) -> Vec<[f32; 4]> {
    let shader = case.shader;
    let render_size = case.params.render_size;
    let display_size = case.params.display_size;
    let color_pixels = case.color_pixels;
    let motion_pixels = case.motion_pixels;
    let reactive_pixels = case.reactive_pixels;
    let history_raw_u16 = case.history_raw_u16;
    let params = case.params;
    let split_depth = case.split_depth;
    let mut gpu = pollster::block_on(exact_gpu_wgpu::WgpuDevice::new(Capabilities::default()))
        .expect("headless wgpu adapter");

    let mut commands = Vec::new();
    let mut bytes = Vec::new();

    let h_shader = Handle::new(1, 1);
    let h_bgl = Handle::new(2, 1);
    let h_pl = Handle::new(3, 1);
    let h_pipeline = Handle::new(4, 1);
    let h_params = Handle::new(5, 1);
    let h_bg = Handle::new(6, 1);

    let h_color = Handle::new(10, 1);
    let h_color_v = Handle::new(11, 1);
    let h_depth = Handle::new(12, 1);
    let h_depth_v = Handle::new(13, 1);
    let h_motion = Handle::new(14, 1);
    let h_motion_v = Handle::new(15, 1);
    let h_reactive = Handle::new(16, 1);
    let h_reactive_v = Handle::new(17, 1);
    let h_hist_in = Handle::new(18, 1);
    let h_hist_in_v = Handle::new(19, 1);
    let h_hist_out = Handle::new(20, 1);
    let h_hist_out_v = Handle::new(21, 1);

    let handles = TaauPipelineHandles {
        shader: h_shader,
        bind_group_layout: h_bgl,
        pipeline_layout: h_pl,
        pipeline: h_pipeline,
        params_buffer: h_params,
    };
    TaauPass::emit_setup(handles, shader, &mut commands, &mut bytes);

    let [rw, rh] = render_size;
    let [dw, dh] = display_size;
    for (t, v, w, h, format, usage) in [
        (
            h_color,
            h_color_v,
            rw,
            rh,
            Format::Rgba16Float,
            TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
        ),
        (
            h_depth,
            h_depth_v,
            rw,
            rh,
            Format::Depth32Float,
            TextureUsage::TEXTURE_BINDING | TextureUsage::RENDER_ATTACHMENT,
        ),
        (
            h_motion,
            h_motion_v,
            rw,
            rh,
            Format::Rg16Float,
            TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
        ),
        (
            h_reactive,
            h_reactive_v,
            rw,
            rh,
            Format::R8Unorm,
            TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
        ),
        (
            h_hist_in,
            h_hist_in_v,
            dw,
            dh,
            Format::Rgba16Float,
            TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
        ),
        (
            h_hist_out,
            h_hist_out_v,
            dw,
            dh,
            Format::Rgba16Float,
            TextureUsage::STORAGE_BINDING | TextureUsage::COPY_SRC,
        ),
    ] {
        commands.push(Command::CreateTexture(
            t,
            TextureDesc {
                size: Size {
                    width: w,
                    height: h,
                },
                format,
                usage,
                samples: SampleCount::One,
                layers: 0,
            },
        ));
        commands.push(Command::CreateTextureView(v, t));
    }

    let c_range = push_bytes(&mut bytes, &pack_rgba16f(color_pixels));
    commands.push(Command::WriteTexture(
        h_color,
        Rect {
            x: 0,
            y: 0,
            width: rw,
            height: rh,
        },
        c_range,
        rw * 8,
        0,
    ));
    let m_range = push_bytes(&mut bytes, &pack_rg16f(motion_pixels));
    commands.push(Command::WriteTexture(
        h_motion,
        Rect {
            x: 0,
            y: 0,
            width: rw,
            height: rh,
        },
        m_range,
        rw * 4,
        0,
    ));
    let r_range = push_bytes(&mut bytes, reactive_pixels);
    commands.push(Command::WriteTexture(
        h_reactive,
        Rect {
            x: 0,
            y: 0,
            width: rw,
            height: rh,
        },
        r_range,
        rw,
        0,
    ));
    let hi_range = push_bytes(&mut bytes, &pack_rgba16f_raw(history_raw_u16));
    commands.push(Command::WriteTexture(
        h_hist_in,
        Rect {
            x: 0,
            y: 0,
            width: dw,
            height: dh,
        },
        hi_range,
        dw * 8,
        0,
    ));

    // Populate reverse-Z depth texture via a real render pass.
    if split_depth {
        let d_shader = Handle::new(30, 1);
        let d_pl = Handle::new(31, 1);
        let d_pipe = Handle::new(32, 1);
        let ds = push_bytes(&mut bytes, DEPTH_SPLIT_SHADER.as_bytes());
        let vs = push_bytes(&mut bytes, b"vs_main");
        let fs = push_bytes(&mut bytes, b"fs_main");
        commands.push(Command::CreateShaderModule(
            d_shader,
            ds,
            Capabilities::default(),
        ));
        commands.push(Command::CreatePipelineLayout(d_pl, vec![]));
        commands.push(Command::CreateRenderPipeline(
            d_pipe,
            PipelineDesc {
                layout: d_pl,
                shader: d_shader,
                vertex_entry: vs,
                fragment_entry: Some(fs),
                vertices: vec![],
                targets: vec![],
                depth: Some(DepthState {
                    format: Format::Depth32Float,
                    write: true,
                    compare: Compare::Always,
                    stencil: StencilState::default(),
                    bias_constant: 0,
                    bias_slope: Scalar::new(0.0),
                }),
                topology: Topology::TriangleList,
                strip_index: None,
                samples: SampleCount::One,
                cull: Cull::None,
                front: FrontFace::Ccw,
            },
        ));
        commands.push(Command::BeginRenderPass(PassDesc {
            colors: vec![],
            depth: Some(DepthAttachment {
                view: h_depth_v,
                load: DepthLoad::Clear(Scalar::new(0.0)),
                store: Store::Store,
            }),
            reads: vec![],
            pass: 1,
        }));
        commands.push(Command::SetPipeline(d_pipe));
        commands.push(Command::Draw(
            Span { start: 0, end: 3 },
            Span { start: 0, end: 1 },
        ));
        commands.push(Command::EndRenderPass);
    } else {
        commands.push(Command::BeginRenderPass(PassDesc {
            colors: vec![],
            depth: Some(DepthAttachment {
                view: h_depth_v,
                load: DepthLoad::Clear(Scalar::new(0.5)),
                store: Store::Store,
            }),
            reads: vec![],
            pass: 1,
        }));
        commands.push(Command::EndRenderPass);
    }

    let pass = TaauPass::new(handles, h_bg);
    pass.emit_dispatch(
        &params,
        &TaauFrameBindings {
            bind_group: h_bg,
            color: h_color_v,
            depth: h_depth_v,
            motion: h_motion_v,
            reactive: h_reactive_v,
            history_in: h_hist_in_v,
            history_out: h_hist_out_v,
        },
        2,
        &mut commands,
        &mut bytes,
    )
    .expect("valid TaauParams");

    commands.push(Command::ReadTexture {
        texture: h_hist_out,
        into: 99,
    });

    let frame = Frame { commands, bytes };
    gpu.submit(SubmissionId(1), &frame);
    let mut got_pixels = None;
    for _ in 0..10_000 {
        for reply in gpu.poll() {
            match reply.body {
                ReplyBody::Readback { id: 99, bytes, .. } => got_pixels = Some(bytes),
                ReplyBody::Refused(r) => {
                    panic!("GPU refused TAAU cmd {}: {}", r.command_index, r.reason)
                }
                ReplyBody::Fault { reason, .. } => panic!("GPU fault: {reason}"),
                _ => {}
            }
        }
        if got_pixels.is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    unpack_rgba16f(&got_pixels.expect("Pixels reply from ReadTexture"))
}

#[test]
fn taau_gpu_compute_end_to_end() {
    let rsize = [4, 4];
    let dsize = [8, 8];
    let r_count = (rsize[0] * rsize[1]) as usize;
    let d_count = (dsize[0] * dsize[1]) as usize;

    // 1. NaN-safe reset: history is filled with IEEE f16 NaN (0x7e00) and +Inf (0x7c00).
    let nan_history = vec![[0x7e00u16, 0x7c00, 0xfe00, 0x3c00]; d_count];
    let current_color = vec![[0.25, 0.5, 0.75, 1.0]; r_count];
    let zero_mv = vec![[0.0, 0.0]; r_count];
    let zero_reactive = vec![0u8; r_count];
    let out_reset = run_taau_shader_case(&TaauCase {
        shader: TAAU_SHADER,
        color_pixels: &current_color,
        motion_pixels: &zero_mv,
        reactive_pixels: &zero_reactive,
        history_raw_u16: &nan_history,
        params: TaauParams::new(rsize, dsize, [0.0, 0.0], 1.0, true),
        split_depth: false,
    });
    assert_eq!(out_reset.len(), d_count);
    for px in &out_reset {
        assert!(px[0].is_finite() && px[1].is_finite() && px[2].is_finite());
        assert!((px[0] - 0.25).abs() < 0.02);
        assert!((px[1] - 0.50).abs() < 0.02);
        assert!((px[2] - 0.75).abs() < 0.02);
    }

    // 2. HDR highlight with pre_exposure Karis compression stays finite and clamped <= 60000.
    let hdr_color = vec![[6500.0, 20000.0, 60000.0, 1.0]; r_count];
    let clean_history = vec![[f32_to_f16(1.0); 4]; d_count];
    let out_hdr = run_taau_shader_case(&TaauCase {
        shader: TAAU_SHADER,
        color_pixels: &hdr_color,
        motion_pixels: &zero_mv,
        reactive_pixels: &zero_reactive,
        history_raw_u16: &clean_history,
        params: TaauParams::new(rsize, dsize, [0.125, -0.125], 1.0 / 6500.0, false),
        split_depth: false,
    });
    for px in &out_hdr {
        for &c in &px[0..3] {
            assert!(c.is_finite() && (0.0..=60000.0).contains(&c));
        }
        assert!(px[0] > 100.0);
    }

    // 3. Reverse-Z 3x3 max(d) closest-depth dilation selects foreground MV over background MV.
    // Left half (x < 2) has depth 0.8 and MV = [0.0, 0.0] (hits dark-left history).
    // Right half (x >= 2) has depth 0.2 and MV = [0.5, 0.0] (points off into bright-right history).
    // At display x = 4 (render x = 2, adjacent to foreground x = 1), max(d) MUST pick x = 1's MV [0, 0]!
    let mut split_mv = vec![[0.0, 0.0]; r_count];
    for y in 0..4 {
        for x in 0..4 {
            split_mv[y * 4 + x] = if x < 2 { [0.0, 0.0] } else { [0.35, 0.0] };
        }
    }
    // History has 0.2 on left/center and 0.9 on far right (x >= 6).
    let mut split_hist = vec![
        [
            f32_to_f16(0.2),
            f32_to_f16(0.2),
            f32_to_f16(0.2),
            f32_to_f16(1.0)
        ];
        d_count
    ];
    for y in 0..8 {
        for x in 6..8 {
            split_hist[y * 8 + x] = [
                f32_to_f16(0.9),
                f32_to_f16(0.9),
                f32_to_f16(0.9),
                f32_to_f16(1.0),
            ];
        }
    }
    // Neighborhood spans [0.2, 0.9] so neither 0.2 nor 0.9 gets clamped out.
    let mut wide_color = vec![[0.5, 0.5, 0.5, 1.0]; r_count];
    wide_color[0] = [0.1, 0.1, 0.1, 1.0];
    wide_color[1] = [0.95, 0.95, 0.95, 1.0];
    wide_color[4] = [0.1, 0.1, 0.1, 1.0];
    wide_color[5] = [0.95, 0.95, 0.95, 1.0];
    wide_color[6] = [0.1, 0.1, 0.1, 1.0];
    wide_color[7] = [0.95, 0.95, 0.95, 1.0];
    wide_color[9] = [0.1, 0.1, 0.1, 1.0];
    wide_color[10] = [0.95, 0.95, 0.95, 1.0];
    let out_dilated = run_taau_shader_case(&TaauCase {
        shader: TAAU_SHADER,
        color_pixels: &wide_color,
        motion_pixels: &split_mv,
        reactive_pixels: &zero_reactive,
        history_raw_u16: &split_hist,
        params: TaauParams::new(rsize, dsize, [0.0, 0.0], 1.0, false),
        split_depth: true,
    });
    // Display pixel (4, 2) maps to render_x = 2 (adjacent to x = 1 foreground depth 0.8 -> MV = 0 -> hist 0.2).
    let edge_px = out_dilated[2 * 8 + 4][0];
    assert!(
        edge_px < 0.45,
        "reverse-Z max(d) dilation must pick foreground MV [0,0] (hist 0.2), got {edge_px}"
    );

    // 4. ReactiveMask = 255 forces immediate override to current without history ghosting.
    // Put dark neighbors at (1,1) and (3,3) inside render (2,2)'s 3x3 box so YCoCg variance clamp
    // retains dark history (0.1) inside the neighborhood; only ReactiveMask prevents ghosting.
    let mut react_color = vec![[0.8, 0.8, 0.8, 1.0]; r_count];
    react_color[5] = [0.1, 0.1, 0.1, 1.0];
    react_color[15] = [0.1, 0.1, 0.1, 1.0];
    let dark_hist = vec![
        [
            f32_to_f16(0.1),
            f32_to_f16(0.1),
            f32_to_f16(0.1),
            f32_to_f16(1.0)
        ];
        d_count
    ];
    let full_reactive = vec![255u8; r_count];
    let out_reactive = run_taau_shader_case(&TaauCase {
        shader: TAAU_SHADER,
        color_pixels: &react_color,
        motion_pixels: &zero_mv,
        reactive_pixels: &full_reactive,
        history_raw_u16: &dark_hist,
        params: TaauParams::new(rsize, dsize, [0.0, 0.0], 1.0, false),
        split_depth: false,
    });
    // Display (5, 5) maps to render (2, 2) whose center is 0.8 (neighborhood includes 0.1).
    let p_react = out_reactive[5 * 8 + 5][0];
    assert!(
        p_react > 0.60,
        "full reactive mask must immediately show current (~0.75), got {p_react}"
    );

    // 5. Out-of-bounds MV sentinel ([2.0, 2.0]) falls back to current cleanly.
    let oob_mv = vec![BEHIND_CAMERA_MV_SENTINEL; r_count];
    let out_oob = run_taau_shader_case(&TaauCase {
        shader: TAAU_SHADER,
        color_pixels: &react_color,
        motion_pixels: &oob_mv,
        reactive_pixels: &zero_reactive,
        history_raw_u16: &dark_hist,
        params: TaauParams::new(rsize, dsize, [0.0, 0.0], 1.0, false),
        split_depth: false,
    });
    assert!(
        out_oob[5 * 8 + 5][0] > 0.60,
        "OOB sentinel MV must reject history and output current, got {}",
        out_oob[5 * 8 + 5][0]
    );
}

#[test]
fn seeded_col2_jitter_breaks_orthographic_projection() {
    let ortho = orthographic_reverse_z(10.0, 1.0, 1000.0, [0.0, 0.0]);
    let j_ndc = jitter_ndc([0.25, -0.25], [640, 360]);
    // Seeded fault: mutating column 2 (m[8], m[9]) instead of left-multiplying row 3.
    let mut broken = ortho;
    broken[8] += j_ndc[0];
    broken[9] += j_ndc[1];
    let p = Vec3::new(0.0, 0.0, -5.0);
    let c_good = project_clip(&apply_jitter(&ortho, j_ndc), p);
    let c_bad = project_clip(&broken, p);
    let ndc_good_x = c_good[0] / c_good[3];
    let ndc_bad_x = c_bad[0] / c_bad[3];
    assert!((ndc_good_x - ndc_bad_x).abs() > 1e-4);
}

#[test]
fn seeded_tick_endpoint_mv_drifts_on_paused_frame() {
    let before = Pose::IDENTITY;
    let now = Pose {
        translation: Vec3::new(3.0, 0.0, 0.0),
        rotation: Quat::IDENTITY,
        scale: Vec3::ONE,
    };
    let vp = perspective_reverse_z(1.0, 1.0, 0.1, [0.0, 0.0]);
    // Correct same-tick paused frame: prev_phase == curr_phase -> zero MV.
    let (p0, p1) = same_tick_frame_poses(before, now, 0.4, 0.4, false);
    let good = compute_motion_vector_uv(&MotionInput {
        local_pos: Vec3::new(0.0, 0.0, -5.0),
        prev_rendered_pose: p0,
        curr_rendered_pose: p1,
        prev_unjittered_vp: vp,
        curr_unjittered_vp: vp,
    });
    assert_eq!(good, [0.0, 0.0]);
    // Seeded fault: passing raw tick endpoints (before, now) smears a paused frame.
    let bad = compute_motion_vector_uv(&MotionInput {
        local_pos: Vec3::new(0.0, 0.0, -5.0),
        prev_rendered_pose: before,
        curr_rendered_pose: now,
        prev_unjittered_vp: vp,
        curr_unjittered_vp: vp,
    });
    assert!(bad[0].abs() > 0.1);
}

#[test]
fn seeded_unguarded_behind_camera_produces_nan_or_inf() {
    let vp = perspective_reverse_z(1.0, 1.0, 0.1, [0.0, 0.0]);
    // Point directly on camera plane (z = 0 -> w = 0).
    let clip = project_clip(&vp, Vec3::ZERO);
    assert_eq!(clip[3], 0.0);
    assert!(!(clip[0] / clip[3]).is_finite());
    // Guarded function returns finite off-screen sentinel.
    let guarded = compute_motion_vector_uv(&MotionInput {
        local_pos: Vec3::ZERO,
        prev_rendered_pose: Pose::IDENTITY,
        curr_rendered_pose: Pose::IDENTITY,
        prev_unjittered_vp: vp,
        curr_unjittered_vp: vp,
    });
    assert_eq!(guarded, BEHIND_CAMERA_MV_SENTINEL);
    assert!(guarded[0].is_finite() && guarded[1].is_finite());
}

#[test]
fn seeded_flipped_dlss_jitter_sign_and_invalid_configs_refused() {
    let j = [0.25, -0.125];
    let dlss_j = MotionBackend::Dlss.backend_jitter_px(j, [960, 540]);
    assert_ne!(dlss_j, j, "DLSS jitter must be negated vs ExactPortable");
    assert_eq!(dlss_j, [-0.25, 0.125]);

    // MSAA refused.
    let mut cfg = UpscaleConfig::new([1920, 1080], QualityPreset::Quality);
    cfg.samples = SampleCount::Four;
    assert_eq!(
        cfg.resolve(),
        Err(UpscaleError::MsaaUnsupported(SampleCount::Four))
    );

    // Render > display refused.
    assert_eq!(
        UpscaleConfig::new(
            [1280, 720],
            QualityPreset::Custom {
                render_size: [1920, 1080]
            }
        )
        .resolve(),
        Err(UpscaleError::RenderExceedsDisplay {
            render: [1920, 1080],
            display: [1280, 720]
        })
    );

    // Zero and oversized dimensions refused.
    assert!(matches!(
        UpscaleConfig::new([0, 720], QualityPreset::Native).resolve(),
        Err(UpscaleError::ZeroDimension(_))
    ));
    assert!(matches!(
        UpscaleConfig::new([16384, 720], QualityPreset::Native).resolve(),
        Err(UpscaleError::DimensionExceedsMax { .. })
    ));

    // Non-positive or NaN pre_exposure refused.
    let mut bad_exp = UpscaleConfig::new([1280, 720], QualityPreset::Quality);
    bad_exp.pre_exposure = 0.0;
    assert!(matches!(
        bad_exp.resolve(),
        Err(UpscaleError::InvalidPreExposure(_))
    ));
    bad_exp.pre_exposure = f32::NAN;
    assert!(matches!(
        bad_exp.resolve(),
        Err(UpscaleError::InvalidPreExposure(_))
    ));

    // Confirm ndc_to_uv y-axis orientation (+y NDC -> top 0.0 UV).
    assert_eq!(ndc_to_uv([-1.0, 1.0]), [0.0, 0.0]);
    assert_eq!(ndc_to_uv([1.0, -1.0]), [1.0, 1.0]);
}

#[test]
fn seeded_min_depth_dilation_and_mix_nan_reset_fail_oracle() {
    let rsize = [4, 4];
    let dsize = [8, 8];
    let r_count = 16;
    let d_count = 64;

    // Seeded fault A: replacing reverse-Z `>` with `<` (min dilation) picks background MV on silhouette.
    let bad_min_shader = TAAU_SHADER
        .replace("var best_depth = -1.0;", "var best_depth = 2.0;")
        .replace("if (d > best_depth)", "if (d < best_depth)");
    assert_ne!(bad_min_shader, TAAU_SHADER);

    let mut split_mv = vec![[0.0, 0.0]; r_count];
    for y in 0..4 {
        for x in 0..4 {
            split_mv[y * 4 + x] = if x < 2 { [0.0, 0.0] } else { [0.35, 0.0] };
        }
    }
    let mut split_hist = vec![
        [
            f32_to_f16(0.2),
            f32_to_f16(0.2),
            f32_to_f16(0.2),
            f32_to_f16(1.0)
        ];
        d_count
    ];
    for y in 0..8 {
        for x in 6..8 {
            split_hist[y * 8 + x] = [
                f32_to_f16(0.9),
                f32_to_f16(0.9),
                f32_to_f16(0.9),
                f32_to_f16(1.0),
            ];
        }
    }
    let mut wide_color = vec![[0.5, 0.5, 0.5, 1.0]; r_count];
    for i in [0, 4, 6, 9] {
        wide_color[i] = [0.1, 0.1, 0.1, 1.0];
    }
    for i in [1, 5, 7, 10] {
        wide_color[i] = [0.95, 0.95, 0.95, 1.0];
    }
    let out_bad_min = run_taau_shader_case(&TaauCase {
        shader: &bad_min_shader,
        color_pixels: &wide_color,
        motion_pixels: &split_mv,
        reactive_pixels: &vec![0u8; r_count],
        history_raw_u16: &split_hist,
        params: TaauParams::new(rsize, dsize, [0.0, 0.0], 1.0, false),
        split_depth: true,
    });
    // With broken min dilation, display pixel (4, 2) grabs background MV [0.35, 0.0] -> hist 0.9!
    assert!(
        out_bad_min[2 * 8 + 4][0] > 0.70,
        "seeded min-dilation fault must pull background history > 0.70, got {}",
        out_bad_min[2 * 8 + 4][0]
    );

    // Seeded fault B: ignoring ReactiveMask leaves history ghosting.
    let bad_reactive_shader = TAAU_SHADER.replace(
        "let alpha = mix(alpha_base, 1.0, reactive);",
        "let alpha = alpha_base;",
    );
    assert_ne!(bad_reactive_shader, TAAU_SHADER);
    let mut react_color = vec![[0.8, 0.8, 0.8, 1.0]; r_count];
    react_color[5] = [0.1, 0.1, 0.1, 1.0];
    react_color[15] = [0.1, 0.1, 0.1, 1.0];
    let dark_hist = vec![
        [
            f32_to_f16(0.1),
            f32_to_f16(0.1),
            f32_to_f16(0.1),
            f32_to_f16(1.0)
        ];
        d_count
    ];
    let out_bad_react = run_taau_shader_case(&TaauCase {
        shader: &bad_reactive_shader,
        color_pixels: &react_color,
        motion_pixels: &vec![[0.0, 0.0]; r_count],
        reactive_pixels: &vec![255u8; r_count],
        history_raw_u16: &dark_hist,
        params: TaauParams::new(rsize, dsize, [0.0, 0.0], 1.0, false),
        split_depth: false,
    });
    assert!(
        out_bad_react[5 * 8 + 5][0] < 0.45,
        "seeded ignored-reactive fault must ghost toward dark history < 0.45, got {}",
        out_bad_react[5 * 8 + 5][0]
    );

    // Seeded fault C: blending unguarded NaN history via (1 - 1.0) * NaN + 1.0 * curr poisons reset.
    let bad_nan_reset = TAAU_SHADER
        .replace("if (params.reset == 0u && !out_of_bounds) {", "if (true) {")
        .replace(
            "final_comp = mix(clamped_hist, current_comp, alpha);",
            "let raw_h = textureLoad(history_in, vec2<i32>(gid.xy), 0).rgb; let a_r = select(alpha, 1.0, params.reset != 0u); final_comp = raw_h * (1.0 - a_r) + current_comp * a_r;",
        );
    assert_ne!(bad_nan_reset, TAAU_SHADER);
    let nan_history = vec![[0x7e00u16, 0x7c00, 0xfe00, 0x3c00]; d_count];
    let out_bad_nan = run_taau_shader_case(&TaauCase {
        shader: &bad_nan_reset,
        color_pixels: &vec![[0.5, 0.5, 0.5, 1.0]; r_count],
        motion_pixels: &vec![[0.0, 0.0]; r_count],
        reactive_pixels: &vec![0u8; r_count],
        history_raw_u16: &nan_history,
        params: TaauParams::new(rsize, dsize, [0.0, 0.0], 1.0, true),
        split_depth: false,
    });
    assert!(
        (out_bad_nan[0][0] - 0.5).abs() > 0.2,
        "seeded NaN*0 + curr reset must corrupt output away from 0.5, got {}",
        out_bad_nan[0][0]
    );
}

#[test]
fn fsr3_gpu_compute_prepare_accumulate_rcas_end_to_end() {
    let mut gpu = pollster::block_on(exact_gpu_wgpu::WgpuDevice::new(Capabilities::default()))
        .expect("GPU adapter required for FSR 3-style compute check");
    let rsize = [8u32, 8u32];
    let dsize = [16u32, 16u32];
    let r_count = (rsize[0] * rsize[1]) as usize;
    let d_count = (dsize[0] * dsize[1]) as usize;
    let push_arena = |arena: &mut Vec<u8>, data: &[u8]| -> ByteRange {
        let offset = arena.len() as u32;
        arena.extend_from_slice(data);
        ByteRange {
            offset,
            length: data.len() as u32,
        }
    };
    let rect = |sz: [u32; 2]| Rect {
        x: 0,
        y: 0,
        width: sz[0],
        height: sz[1],
    };

    let mut commands = Vec::new();
    let mut bytes = Vec::new();

    let handles = Fsr3PipelineHandles {
        prepare_shader: Handle::new(100, 1),
        prepare_bgl: Handle::new(100, 1),
        prepare_pl: Handle::new(100, 1),
        prepare_pipeline: Handle::new(100, 1),
        accumulate_shader: Handle::new(101, 1),
        accumulate_bgl: Handle::new(101, 1),
        accumulate_pl: Handle::new(101, 1),
        accumulate_pipeline: Handle::new(101, 1),
        rcas_shader: Handle::new(102, 1),
        rcas_bgl: Handle::new(102, 1),
        rcas_pl: Handle::new(102, 1),
        rcas_pipeline: Handle::new(102, 1),
        params_buffer: Handle::new(100, 1),
    };
    Fsr3Pass::emit_setup(handles, &mut commands, &mut bytes);

    // Helper to create 2D texture + view.
    let mut make_tex = |idx: u32, size: [u32; 2], format: Format, usage: TextureUsage| {
        let tex = Handle::new(idx, 1);
        let view = Handle::new(idx, 1);
        commands.push(Command::CreateTexture(
            tex,
            TextureDesc {
                size: Size {
                    width: size[0],
                    height: size[1],
                },
                format,
                usage,
                samples: SampleCount::One,
                layers: 0,
            },
        ));
        commands.push(Command::CreateTextureView(view, tex));
        (tex, view)
    };

    let (color_tex, color_view) = make_tex(
        200,
        rsize,
        Format::Rgba16Float,
        TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
    );
    let (depth_tex, depth_view) = make_tex(
        201,
        rsize,
        Format::Depth32Float,
        TextureUsage::RENDER_ATTACHMENT | TextureUsage::TEXTURE_BINDING,
    );
    let (mv_tex, mv_view) = make_tex(
        202,
        rsize,
        Format::Rg16Float,
        TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
    );
    let (react_tex, react_view) = make_tex(
        203,
        rsize,
        Format::R8Unorm,
        TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
    );
    let (prev_depth_tex, prev_depth_view) = make_tex(
        204,
        rsize,
        Format::R32Float,
        TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
    );
    let (_dilated_mv_tex, dilated_mv_view) = make_tex(
        205,
        rsize,
        Format::Rgba16Float,
        TextureUsage::TEXTURE_BINDING | TextureUsage::STORAGE_BINDING,
    );
    let (_dilated_depth_tex, dilated_depth_view) = make_tex(
        206,
        rsize,
        Format::R32Float,
        TextureUsage::TEXTURE_BINDING | TextureUsage::STORAGE_BINDING,
    );
    let (hist_in_tex, hist_in_view) = make_tex(
        207,
        dsize,
        Format::Rgba16Float,
        TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
    );
    let (_hist_out_tex, hist_out_view) = make_tex(
        208,
        dsize,
        Format::Rgba16Float,
        TextureUsage::TEXTURE_BINDING | TextureUsage::STORAGE_BINDING,
    );
    let (sharp_out_tex, sharp_out_view) = make_tex(
        209,
        dsize,
        Format::Rgba16Float,
        TextureUsage::STORAGE_BINDING | TextureUsage::COPY_SRC,
    );
    let (unsharp_out_tex, unsharp_out_view) = make_tex(
        210,
        dsize,
        Format::Rgba16Float,
        TextureUsage::STORAGE_BINDING | TextureUsage::COPY_SRC,
    );
    let _ = depth_tex;

    // Clear depth to 0.5 via empty render pass.
    commands.push(Command::BeginRenderPass(PassDesc {
        colors: Vec::new(),
        depth: Some(DepthAttachment {
            view: depth_view,
            load: DepthLoad::Clear(Scalar::new(0.5)),
            store: Store::Store,
        }),
        reads: Vec::new(),
        pass: 1,
    }));
    commands.push(Command::EndRenderPass);

    // High-contrast vertical edge at x = 4 (left dark 0.15, right bright 0.85) to verify RCAS edge sharpening.
    let mut color_raw = Vec::with_capacity(r_count * 8);
    for _y in 0..rsize[1] {
        for x in 0..rsize[0] {
            let v = if x < 4 { 0.15 } else { 0.85 };
            for c in [v, v, v, 1.0] {
                color_raw.extend_from_slice(&f32_to_f16(c).to_le_bytes());
            }
        }
    }
    let color_range = push_arena(&mut bytes, &color_raw);
    commands.push(Command::WriteTexture(
        color_tex,
        rect(rsize),
        color_range,
        rsize[0] * 8,
        0,
    ));

    let mv_raw = vec![0u8; r_count * 4];
    let mv_range = push_arena(&mut bytes, &mv_raw);
    commands.push(Command::WriteTexture(
        mv_tex,
        rect(rsize),
        mv_range,
        rsize[0] * 4,
        0,
    ));

    let react_raw = vec![0u8; r_count];
    let react_range = push_arena(&mut bytes, &react_raw);
    commands.push(Command::WriteTexture(
        react_tex,
        rect(rsize),
        react_range,
        rsize[0],
        0,
    ));

    let prev_depth_raw: Vec<u8> = (0..r_count).flat_map(|_| 0.5f32.to_le_bytes()).collect();
    let pd_range = push_arena(&mut bytes, &prev_depth_raw);
    commands.push(Command::WriteTexture(
        prev_depth_tex,
        rect(rsize),
        pd_range,
        rsize[0] * 4,
        0,
    ));

    // Poison history with NaN to verify NaN-safe reset branch in FSR 3-style accumulate.
    let mut nan_hist = Vec::with_capacity(d_count * 8);
    for _ in 0..d_count {
        for bits in [0x7e00u16, 0x7c00, 0xfe00, 0x7e00] {
            nan_hist.extend_from_slice(&bits.to_le_bytes());
        }
    }
    let hist_range = push_arena(&mut bytes, &nan_hist);
    commands.push(Command::WriteTexture(
        hist_in_tex,
        rect(dsize),
        hist_range,
        dsize[0] * 8,
        0,
    ));

    let fsr3 = Fsr3Pass::new(
        handles,
        Handle::new(300, 1),
        Handle::new(301, 1),
        Handle::new(302, 1),
        prev_depth_view,
        dilated_mv_view,
        dilated_depth_view,
        hist_out_view,
    );
    assert_eq!(fsr3.kind(), MotionBackend::ExactPortable);

    // Run once with sharpness = 0.0 (unsharpened) and once with sharpness = 0.85 (RCAS).
    let params_unsharp = Fsr3Params::new(rsize, dsize, [0.0, 0.0], 1.0, 0.0, true);
    fsr3.emit_dispatch(
        &params_unsharp,
        &Fsr3FrameBindings {
            prepare_bg: Handle::new(300, 1),
            accumulate_bg: Handle::new(301, 1),
            rcas_bg: Handle::new(302, 1),
            color: color_view,
            depth: depth_view,
            motion: mv_view,
            reactive: react_view,
            prev_depth: prev_depth_view,
            dilated_mv: dilated_mv_view,
            dilated_depth: dilated_depth_view,
            history_in: hist_in_view,
            history_out: hist_out_view,
            sharpened_out: unsharp_out_view,
        },
        10,
        &mut commands,
        &mut bytes,
    )
    .unwrap();

    let params_sharp = Fsr3Params::new(rsize, dsize, [0.0, 0.0], 1.0, 0.85, true);
    fsr3.emit_dispatch(
        &params_sharp,
        &Fsr3FrameBindings {
            prepare_bg: Handle::new(303, 1),
            accumulate_bg: Handle::new(304, 1),
            rcas_bg: Handle::new(305, 1),
            color: color_view,
            depth: depth_view,
            motion: mv_view,
            reactive: react_view,
            prev_depth: prev_depth_view,
            dilated_mv: dilated_mv_view,
            dilated_depth: dilated_depth_view,
            history_in: hist_in_view,
            history_out: hist_out_view,
            sharpened_out: sharp_out_view,
        },
        20,
        &mut commands,
        &mut bytes,
    )
    .unwrap();

    commands.push(Command::ReadTexture {
        texture: unsharp_out_tex,
        into: 1,
    });
    commands.push(Command::ReadTexture {
        texture: sharp_out_tex,
        into: 2,
    });

    let frame = Frame { commands, bytes };
    gpu.submit(SubmissionId(1), &frame);
    let mut got = Vec::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while got.len() < 2 {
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
    got.sort_by_key(|(id, _)| *id);
    let decode_rgba16f = |raw: &[u8]| -> Vec<[f32; 4]> {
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
    };
    let unsharp = decode_rgba16f(&got[0].1);
    let sharp = decode_rgba16f(&got[1].1);

    // Every pixel must be finite and within [0.05, 1.1] (no NaN leak, no wild RCAS overshoot).
    for px in unsharp.iter().chain(sharp.iter()) {
        assert!(
            px[0].is_finite() && (0.05..=1.1).contains(&px[0]),
            "px={px:?}"
        );
    }
    // Edge transition across x=7 -> x=8 on row 8 must have higher contrast with RCAS enabled.
    let row = 8 * 16;
    let edge_unsharp = sharp_step(&unsharp, row);
    let edge_sharp = sharp_step(&sharp, row);
    assert!(
        edge_sharp > edge_unsharp + 0.02,
        "RCAS must increase edge contrast without ringing: unsharp={edge_unsharp:.4}, sharp={edge_sharp:.4}"
    );
}

fn sharp_step(img: &[[f32; 4]], row: usize) -> f32 {
    img[row + 8][0] - img[row + 7][0]
}
