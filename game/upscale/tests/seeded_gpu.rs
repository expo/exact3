//! W1 GPU shader-mutation seeded tests and multi-frame edge-case GPU tests
//! for `Fsr3Pass`, `CameraMotionPass`, `FilmicToneMapPass`, and `EdrToneMapPass`.

use exact_game_upscale::{
    CameraMotionPass, ComputePassHandles, EdrToneMapPass, FilmicToneMapPass, Fsr3FrameBindings,
    Fsr3Params, Fsr3Pass, Fsr3PipelineHandles, UpscaleDispatch, UpscalerBackend,
    CAMERA_MOTION_ENTRY, CAMERA_MOTION_SHADER, EDR_TONEMAP_ENTRY, EDR_TONEMAP_SHADER,
    FSR3_ACCUMULATE_ENTRY, FSR3_ACCUMULATE_SHADER, FSR3_PREPARE_ENTRY, FSR3_PREPARE_SHADER,
    FSR3_RCAS_ENTRY, FSR3_RCAS_SHADER,
};
use exact_gpu_device::{
    BindingKind, BindingLayout, BufferDesc, BufferUsage, ByteRange, Capabilities, Command,
    ComputePipelineDesc, DepthAttachment, DepthLoad, Device, Format, Frame, Handle, PassDesc, Rect,
    ReplyBody, SampleCount, Scalar, Size, Stages, Store, SubmissionId, TextureDesc, TextureUsage,
    TextureView,
};

fn f32_to_f16(v: f32) -> u16 {
    let bits = v.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xff) as i32 - 127;
    let mant = bits & 0x007f_ffff;
    if exp == 128 {
        return sign | 0x7c00 | if mant != 0 { 0x0200 } else { 0 };
    }
    if exp > 15 {
        return sign | 0x7c00;
    }
    if exp < -14 {
        if exp < -24 {
            return sign;
        }
        let m = (mant | 0x0080_0000) >> (-14 - exp + 13);
        return sign | (m as u16);
    }
    sign | (((exp + 15) as u16) << 10) | ((mant >> 13) as u16)
}

fn f16_to_f32(h: u16) -> f32 {
    let sign = ((h & 0x8000) as u32) << 16;
    let exp = ((h >> 10) & 0x1f) as u32;
    let mant = (h & 0x03ff) as u32;
    let bits = if exp == 0 {
        if mant == 0 {
            sign
        } else {
            let mut m = mant;
            let mut e = 127 - 14;
            while (m & 0x0400) == 0 {
                m <<= 1;
                e -= 1;
            }
            m &= 0x03ff;
            sign | (e << 23) | (m << 13)
        }
    } else if exp == 31 {
        sign | 0x7f80_0000 | (mant << 13)
    } else {
        sign | ((exp + (127 - 15)) << 23) | (mant << 13)
    };
    f32::from_bits(bits)
}

fn encode_rgba16f(pixels: &[[f32; 4]]) -> Vec<u8> {
    let mut out = Vec::with_capacity(pixels.len() * 8);
    for px in pixels {
        for c in px {
            out.extend_from_slice(&f32_to_f16(*c).to_le_bytes());
        }
    }
    out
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
    expected: usize,
) -> Vec<(u64, Vec<u8>)> {
    gpu.submit(SubmissionId(id), frame);
    let mut got = Vec::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while got.len() < expected {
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
    got.sort_by_key(|(k, _)| *k);
    got
}

fn make_tex(
    commands: &mut Vec<Command>,
    idx: u32,
    size: [u32; 2],
    format: Format,
    usage: TextureUsage,
) -> (Handle<exact_gpu_device::Texture>, Handle<TextureView>) {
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
}

fn rect(sz: [u32; 2]) -> Rect {
    Rect {
        x: 0,
        y: 0,
        width: sz[0],
        height: sz[1],
    }
}

fn fsr3_handles(base: u32) -> Fsr3PipelineHandles {
    Fsr3PipelineHandles {
        prepare_shader: Handle::new(base, 1),
        prepare_bgl: Handle::new(base, 1),
        prepare_pl: Handle::new(base, 1),
        prepare_pipeline: Handle::new(base, 1),
        accumulate_shader: Handle::new(base + 1, 1),
        accumulate_bgl: Handle::new(base + 1, 1),
        accumulate_pl: Handle::new(base + 1, 1),
        accumulate_pipeline: Handle::new(base + 1, 1),
        rcas_shader: Handle::new(base + 2, 1),
        rcas_bgl: Handle::new(base + 2, 1),
        rcas_pl: Handle::new(base + 2, 1),
        rcas_pipeline: Handle::new(base + 2, 1),
        params_buffer: Handle::new(base, 1),
    }
}

fn setup_fsr3_with_shaders(
    handles: Fsr3PipelineHandles,
    prepare_wgsl: &str,
    accumulate_wgsl: &str,
    rcas_wgsl: &str,
    commands: &mut Vec<Command>,
    bytes: &mut Vec<u8>,
) {
    let prep_src = push_bytes(bytes, prepare_wgsl.as_bytes());
    let prep_entry = push_bytes(bytes, FSR3_PREPARE_ENTRY.as_bytes());
    commands.push(Command::CreateShaderModule(
        handles.prepare_shader,
        prep_src,
        Capabilities::default(),
    ));
    commands.push(Command::CreateBindGroupLayout(
        handles.prepare_bgl,
        vec![
            BindingLayout {
                binding: 0,
                visibility: Stages::Compute,
                kind: BindingKind::Uniform,
            },
            BindingLayout {
                binding: 1,
                visibility: Stages::Compute,
                kind: BindingKind::DepthTexture,
            },
            BindingLayout {
                binding: 2,
                visibility: Stages::Compute,
                kind: BindingKind::TextureUnfilterable,
            },
            BindingLayout {
                binding: 3,
                visibility: Stages::Compute,
                kind: BindingKind::TextureUnfilterable,
            },
            BindingLayout {
                binding: 4,
                visibility: Stages::Compute,
                kind: BindingKind::TextureUnfilterable,
            },
            BindingLayout {
                binding: 5,
                visibility: Stages::Compute,
                kind: BindingKind::StorageTextureWriteRgba16Float,
            },
            BindingLayout {
                binding: 6,
                visibility: Stages::Compute,
                kind: BindingKind::StorageTextureWriteR32Float,
            },
        ],
    ));
    commands.push(Command::CreatePipelineLayout(
        handles.prepare_pl,
        vec![handles.prepare_bgl],
    ));
    commands.push(Command::CreateComputePipeline(
        handles.prepare_pipeline,
        ComputePipelineDesc {
            layout: handles.prepare_pl,
            shader: handles.prepare_shader,
            entry: prep_entry,
        },
    ));

    let acc_src = push_bytes(bytes, accumulate_wgsl.as_bytes());
    let acc_entry = push_bytes(bytes, FSR3_ACCUMULATE_ENTRY.as_bytes());
    commands.push(Command::CreateShaderModule(
        handles.accumulate_shader,
        acc_src,
        Capabilities::default(),
    ));
    commands.push(Command::CreateBindGroupLayout(
        handles.accumulate_bgl,
        vec![
            BindingLayout {
                binding: 0,
                visibility: Stages::Compute,
                kind: BindingKind::Uniform,
            },
            BindingLayout {
                binding: 1,
                visibility: Stages::Compute,
                kind: BindingKind::TextureUnfilterable,
            },
            BindingLayout {
                binding: 2,
                visibility: Stages::Compute,
                kind: BindingKind::TextureUnfilterable,
            },
            BindingLayout {
                binding: 3,
                visibility: Stages::Compute,
                kind: BindingKind::TextureUnfilterable,
            },
            BindingLayout {
                binding: 4,
                visibility: Stages::Compute,
                kind: BindingKind::StorageTextureWriteRgba16Float,
            },
        ],
    ));
    commands.push(Command::CreatePipelineLayout(
        handles.accumulate_pl,
        vec![handles.accumulate_bgl],
    ));
    commands.push(Command::CreateComputePipeline(
        handles.accumulate_pipeline,
        ComputePipelineDesc {
            layout: handles.accumulate_pl,
            shader: handles.accumulate_shader,
            entry: acc_entry,
        },
    ));

    let rcas_src = push_bytes(bytes, rcas_wgsl.as_bytes());
    let rcas_entry = push_bytes(bytes, FSR3_RCAS_ENTRY.as_bytes());
    commands.push(Command::CreateShaderModule(
        handles.rcas_shader,
        rcas_src,
        Capabilities::default(),
    ));
    commands.push(Command::CreateBindGroupLayout(
        handles.rcas_bgl,
        vec![
            BindingLayout {
                binding: 0,
                visibility: Stages::Compute,
                kind: BindingKind::Uniform,
            },
            BindingLayout {
                binding: 1,
                visibility: Stages::Compute,
                kind: BindingKind::TextureUnfilterable,
            },
            BindingLayout {
                binding: 2,
                visibility: Stages::Compute,
                kind: BindingKind::StorageTextureWriteRgba16Float,
            },
        ],
    ));
    commands.push(Command::CreatePipelineLayout(
        handles.rcas_pl,
        vec![handles.rcas_bgl],
    ));
    commands.push(Command::CreateComputePipeline(
        handles.rcas_pipeline,
        ComputePipelineDesc {
            layout: handles.rcas_pl,
            shader: handles.rcas_shader,
            entry: rcas_entry,
        },
    ));
    commands.push(Command::CreateBuffer(
        handles.params_buffer,
        BufferDesc {
            size: Fsr3Params::BYTE_SIZE,
            usage: BufferUsage::UNIFORM | BufferUsage::COPY_DST,
        },
    ));
}

fn run_disocclusion_probe(prepare_wgsl: &str) -> f32 {
    let mut gpu = pollster::block_on(exact_gpu_wgpu::WgpuDevice::new(Capabilities::default()))
        .expect("GPU adapter required");
    let rsize = [8u32, 8u32];
    let dsize = [16u32, 16u32];
    let r_count = (rsize[0] * rsize[1]) as usize;
    let d_count = (dsize[0] * dsize[1]) as usize;
    let mut commands = Vec::new();
    let mut bytes = Vec::new();
    let handles = fsr3_handles(10);
    setup_fsr3_with_shaders(
        handles,
        prepare_wgsl,
        FSR3_ACCUMULATE_SHADER,
        FSR3_RCAS_SHADER,
        &mut commands,
        &mut bytes,
    );

    let (color_tex, color_view) = make_tex(
        &mut commands,
        20,
        rsize,
        Format::Rgba16Float,
        TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
    );
    let (_depth_tex, depth_view) = make_tex(
        &mut commands,
        21,
        rsize,
        Format::Depth32Float,
        TextureUsage::RENDER_ATTACHMENT | TextureUsage::TEXTURE_BINDING,
    );
    let (mv_tex, mv_view) = make_tex(
        &mut commands,
        22,
        rsize,
        Format::Rg16Float,
        TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
    );
    let (react_tex, react_view) = make_tex(
        &mut commands,
        23,
        rsize,
        Format::R8Unorm,
        TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
    );
    let (prev_depth_tex, prev_depth_view) = make_tex(
        &mut commands,
        24,
        rsize,
        Format::R32Float,
        TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
    );
    let (_dmv_tex, dmv_view) = make_tex(
        &mut commands,
        25,
        rsize,
        Format::Rgba16Float,
        TextureUsage::TEXTURE_BINDING | TextureUsage::STORAGE_BINDING,
    );
    let (_dd_tex, dd_view) = make_tex(
        &mut commands,
        26,
        rsize,
        Format::R32Float,
        TextureUsage::TEXTURE_BINDING | TextureUsage::STORAGE_BINDING,
    );
    let (hist_in_tex, hist_in_view) = make_tex(
        &mut commands,
        27,
        dsize,
        Format::Rgba16Float,
        TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
    );
    let (_hist_out_tex, hist_out_view) = make_tex(
        &mut commands,
        28,
        dsize,
        Format::Rgba16Float,
        TextureUsage::TEXTURE_BINDING | TextureUsage::STORAGE_BINDING,
    );
    let (out_tex, out_view) = make_tex(
        &mut commands,
        29,
        dsize,
        Format::Rgba16Float,
        TextureUsage::STORAGE_BINDING | TextureUsage::COPY_SRC,
    );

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

    let mut color_px = vec![[0.9f32, 0.9, 0.9, 1.0]; r_count];
    color_px[3 * 8 + 3] = [0.1, 0.1, 0.1, 1.0];
    let r = push_bytes(&mut bytes, &encode_rgba16f(&color_px));
    commands.push(Command::WriteTexture(
        color_tex,
        rect(rsize),
        r,
        rsize[0] * 8,
        0,
    ));

    let r = push_bytes(&mut bytes, &vec![0u8; r_count * 4]);
    commands.push(Command::WriteTexture(
        mv_tex,
        rect(rsize),
        r,
        rsize[0] * 4,
        0,
    ));

    let r = push_bytes(&mut bytes, &vec![0u8; r_count]);
    commands.push(Command::WriteTexture(
        react_tex,
        rect(rsize),
        r,
        rsize[0],
        0,
    ));

    let prev_depth: Vec<u8> = (0..r_count).flat_map(|_| 0.5f32.to_le_bytes()).collect();
    let r = push_bytes(&mut bytes, &prev_depth);
    commands.push(Command::WriteTexture(
        prev_depth_tex,
        rect(rsize),
        r,
        rsize[0] * 4,
        0,
    ));

    let hist_px = vec![[0.1f32, 0.1, 0.1, 16.0]; d_count];
    let r = push_bytes(&mut bytes, &encode_rgba16f(&hist_px));
    commands.push(Command::WriteTexture(
        hist_in_tex,
        rect(dsize),
        r,
        dsize[0] * 8,
        0,
    ));

    let pass = Fsr3Pass::new(
        handles,
        Handle::new(40, 1),
        Handle::new(41, 1),
        Handle::new(42, 1),
        prev_depth_view,
        dmv_view,
        dd_view,
        hist_out_view,
    );
    let params = Fsr3Params::new(rsize, dsize, [0.0, 0.0], 1.0, 0.0, false);
    pass.emit_dispatch(
        &params,
        &Fsr3FrameBindings {
            prepare_bg: Handle::new(40, 1),
            accumulate_bg: Handle::new(41, 1),
            rcas_bg: Handle::new(42, 1),
            color: color_view,
            depth: depth_view,
            motion: mv_view,
            reactive: react_view,
            prev_depth: prev_depth_view,
            dilated_mv: dmv_view,
            dilated_depth: dd_view,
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
    decode_rgba16f(&got[0].1)[9 * 16 + 9][0]
}

#[test]
fn seeded_fsr3_prepare_disabled_disocclusion_fails_oracle() {
    let good = run_disocclusion_probe(FSR3_PREPARE_SHADER);
    assert!(
        good > 0.72,
        "unmutated prepare must pass > 0.72, got {good:.4}"
    );

    let mutated = FSR3_PREPARE_SHADER.replace(
        "disocclusion = smoothstep(depth_thresh, depth_thresh * 3.0, gap);",
        "disocclusion = 0.0;",
    );
    assert_ne!(mutated, FSR3_PREPARE_SHADER);
    let bad = run_disocclusion_probe(&mutated);
    assert!(
        bad < 0.50,
        "seeded disabled disocclusion must ghost toward dark history (< 0.50), got {bad:.4}"
    );
}

#[test]
fn seeded_fsr3_rcas_zero_lobe_fails_sharpening_oracle() {
    let run_edge = |rcas_wgsl: &str, sharpness: f32| -> f32 {
        let mut gpu = pollster::block_on(exact_gpu_wgpu::WgpuDevice::new(Capabilities::default()))
            .expect("GPU adapter required");
        let rsize = [8u32, 8u32];
        let dsize = [16u32, 16u32];
        let r_count = (rsize[0] * rsize[1]) as usize;
        let d_count = (dsize[0] * dsize[1]) as usize;
        let mut commands = Vec::new();
        let mut bytes = Vec::new();
        let handles = fsr3_handles(10);
        setup_fsr3_with_shaders(
            handles,
            FSR3_PREPARE_SHADER,
            FSR3_ACCUMULATE_SHADER,
            rcas_wgsl,
            &mut commands,
            &mut bytes,
        );
        let (color_tex, color_view) = make_tex(
            &mut commands,
            20,
            rsize,
            Format::Rgba16Float,
            TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
        );
        let (_depth_tex, depth_view) = make_tex(
            &mut commands,
            21,
            rsize,
            Format::Depth32Float,
            TextureUsage::RENDER_ATTACHMENT | TextureUsage::TEXTURE_BINDING,
        );
        let (mv_tex, mv_view) = make_tex(
            &mut commands,
            22,
            rsize,
            Format::Rg16Float,
            TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
        );
        let (react_tex, react_view) = make_tex(
            &mut commands,
            23,
            rsize,
            Format::R8Unorm,
            TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
        );
        let (pd_tex, pd_view) = make_tex(
            &mut commands,
            24,
            rsize,
            Format::R32Float,
            TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
        );
        let (_dmv, dmv_view) = make_tex(
            &mut commands,
            25,
            rsize,
            Format::Rgba16Float,
            TextureUsage::TEXTURE_BINDING | TextureUsage::STORAGE_BINDING,
        );
        let (_dd, dd_view) = make_tex(
            &mut commands,
            26,
            rsize,
            Format::R32Float,
            TextureUsage::TEXTURE_BINDING | TextureUsage::STORAGE_BINDING,
        );
        let (hin, hin_view) = make_tex(
            &mut commands,
            27,
            dsize,
            Format::Rgba16Float,
            TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
        );
        let (_hout, hout_view) = make_tex(
            &mut commands,
            28,
            dsize,
            Format::Rgba16Float,
            TextureUsage::TEXTURE_BINDING | TextureUsage::STORAGE_BINDING,
        );
        let (out_tex, out_view) = make_tex(
            &mut commands,
            29,
            dsize,
            Format::Rgba16Float,
            TextureUsage::STORAGE_BINDING | TextureUsage::COPY_SRC,
        );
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
        let mut color_px = Vec::with_capacity(r_count);
        for _y in 0..rsize[1] {
            for x in 0..rsize[0] {
                let v = if x < 4 { 0.15 } else { 0.85 };
                color_px.push([v, v, v, 1.0]);
            }
        }
        let r = push_bytes(&mut bytes, &encode_rgba16f(&color_px));
        commands.push(Command::WriteTexture(
            color_tex,
            rect(rsize),
            r,
            rsize[0] * 8,
            0,
        ));
        let r = push_bytes(&mut bytes, &vec![0u8; r_count * 4]);
        commands.push(Command::WriteTexture(
            mv_tex,
            rect(rsize),
            r,
            rsize[0] * 4,
            0,
        ));
        let r = push_bytes(&mut bytes, &vec![0u8; r_count]);
        commands.push(Command::WriteTexture(
            react_tex,
            rect(rsize),
            r,
            rsize[0],
            0,
        ));
        let r = push_bytes(
            &mut bytes,
            &(0..r_count)
                .flat_map(|_| 0.5f32.to_le_bytes())
                .collect::<Vec<_>>(),
        );
        commands.push(Command::WriteTexture(
            pd_tex,
            rect(rsize),
            r,
            rsize[0] * 4,
            0,
        ));
        let r = push_bytes(&mut bytes, &encode_rgba16f(&vec![[0.0; 4]; d_count]));
        commands.push(Command::WriteTexture(hin, rect(dsize), r, dsize[0] * 8, 0));

        let pass = Fsr3Pass::new(
            handles,
            Handle::new(40, 1),
            Handle::new(41, 1),
            Handle::new(42, 1),
            pd_view,
            dmv_view,
            dd_view,
            hout_view,
        );
        let params = Fsr3Params::new(rsize, dsize, [0.0, 0.0], 1.0, sharpness, true);
        pass.emit_dispatch(
            &params,
            &Fsr3FrameBindings {
                prepare_bg: Handle::new(40, 1),
                accumulate_bg: Handle::new(41, 1),
                rcas_bg: Handle::new(42, 1),
                color: color_view,
                depth: depth_view,
                motion: mv_view,
                reactive: react_view,
                prev_depth: pd_view,
                dilated_mv: dmv_view,
                dilated_depth: dd_view,
                history_in: hin_view,
                history_out: hout_view,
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
        let img = decode_rgba16f(&got[0].1);
        img[8 * 16 + 8][0] - img[8 * 16 + 7][0]
    };

    let unsharp = run_edge(FSR3_RCAS_SHADER, 0.0);
    let sharp = run_edge(FSR3_RCAS_SHADER, 0.85);
    assert!(sharp > unsharp + 0.02);

    let mutated = FSR3_RCAS_SHADER.replace("let w = -lobe_mag;", "let w = 0.0;");
    assert_ne!(mutated, FSR3_RCAS_SHADER);
    let bad = run_edge(&mutated, 0.85);
    assert!(
        bad <= unsharp + 0.005,
        "seeded zero-lobe RCAS must not sharpen edge: bad={bad:.4}, unsharp={unsharp:.4}"
    );
}

#[test]
fn seeded_camera_motion_unsubtracted_jitter_fails_static_oracle() {
    let run_static = |wgsl: &str| -> [f32; 2] {
        let mut gpu = pollster::block_on(exact_gpu_wgpu::WgpuDevice::new(Capabilities::default()))
            .expect("GPU adapter required");
        let size = [8u32, 8u32];
        let mut commands = Vec::new();
        let mut bytes = Vec::new();
        let h = ComputePassHandles {
            shader: Handle::new(1, 1),
            bgl: Handle::new(1, 1),
            pl: Handle::new(1, 1),
            pipeline: Handle::new(1, 1),
            params_buffer: Handle::new(1, 1),
        };
        let src = push_bytes(&mut bytes, wgsl.as_bytes());
        let entry = push_bytes(&mut bytes, CAMERA_MOTION_ENTRY.as_bytes());
        commands.push(Command::CreateShaderModule(
            h.shader,
            src,
            Capabilities::default(),
        ));
        commands.push(Command::CreateBindGroupLayout(
            h.bgl,
            vec![
                BindingLayout {
                    binding: 0,
                    visibility: Stages::Compute,
                    kind: BindingKind::Uniform,
                },
                BindingLayout {
                    binding: 1,
                    visibility: Stages::Compute,
                    kind: BindingKind::DepthTexture,
                },
                BindingLayout {
                    binding: 2,
                    visibility: Stages::Compute,
                    kind: BindingKind::StorageTextureWriteRgba16Float,
                },
            ],
        ));
        commands.push(Command::CreatePipelineLayout(h.pl, vec![h.bgl]));
        commands.push(Command::CreateComputePipeline(
            h.pipeline,
            ComputePipelineDesc {
                layout: h.pl,
                shader: h.shader,
                entry,
            },
        ));
        commands.push(Command::CreateBuffer(
            h.params_buffer,
            BufferDesc {
                size: CameraMotionPass::PARAMS_BYTES,
                usage: BufferUsage::UNIFORM | BufferUsage::COPY_DST,
            },
        ));
        let (_dtex, dview) = make_tex(
            &mut commands,
            10,
            size,
            Format::Depth32Float,
            TextureUsage::RENDER_ATTACHMENT | TextureUsage::TEXTURE_BINDING,
        );
        let (mtex, mview) = make_tex(
            &mut commands,
            11,
            size,
            Format::Rgba16Float,
            TextureUsage::STORAGE_BINDING | TextureUsage::COPY_SRC,
        );
        commands.push(Command::BeginRenderPass(PassDesc {
            colors: Vec::new(),
            depth: Some(DepthAttachment {
                view: dview,
                load: DepthLoad::Clear(Scalar::new(0.25)),
                store: Store::Store,
            }),
            reads: Vec::new(),
            pass: 1,
        }));
        commands.push(Command::EndRenderPass);

        let ident = [
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
        ];
        CameraMotionPass::new(h)
            .emit_dispatch(
                size,
                [0.125, -0.0625],
                &ident,
                &ident,
                false,
                Handle::new(20, 1),
                dview,
                mview,
                2,
                &mut commands,
                &mut bytes,
            )
            .unwrap();
        commands.push(Command::ReadTexture {
            texture: mtex,
            into: 1,
        });
        let got = submit_and_read(&mut gpu, 1, &Frame { commands, bytes }, 1);
        let px = decode_rgba16f(&got[0].1)[4 * 8 + 4];
        [px[0], px[1]]
    };

    let good = run_static(CAMERA_MOTION_SHADER);
    assert!(
        good[0].abs() < 1e-3 && good[1].abs() < 1e-3,
        "static jittered camera must produce ~0 MV, got {good:?}"
    );

    let mutated = CAMERA_MOTION_SHADER.replace(
        "let curr_uv = vec2<f32>(ndc.x * 0.5 + 0.5, 0.5 - ndc.y * 0.5);",
        "let curr_uv = uv;",
    );
    assert_ne!(mutated, CAMERA_MOTION_SHADER);
    let bad = run_static(&mutated);
    assert!(
        bad[0].abs() > 0.02 || bad[1].abs() > 0.02,
        "seeded unsubtracted jitter must fail static zero-MV oracle, got {bad:?}"
    );
}

#[test]
fn seeded_edr_tonemap_clamped_to_sdr_fails_headroom_oracle() {
    let run_edr = |wgsl: &str| -> f32 {
        let mut gpu = pollster::block_on(exact_gpu_wgpu::WgpuDevice::new(Capabilities::default()))
            .expect("GPU adapter required");
        let size = [8u32, 8u32];
        let mut commands = Vec::new();
        let mut bytes = Vec::new();
        let h = ComputePassHandles {
            shader: Handle::new(1, 1),
            bgl: Handle::new(1, 1),
            pl: Handle::new(1, 1),
            pipeline: Handle::new(1, 1),
            params_buffer: Handle::new(1, 1),
        };
        let src = push_bytes(&mut bytes, wgsl.as_bytes());
        let entry = push_bytes(&mut bytes, EDR_TONEMAP_ENTRY.as_bytes());
        commands.push(Command::CreateShaderModule(
            h.shader,
            src,
            Capabilities::default(),
        ));
        commands.push(Command::CreateBindGroupLayout(
            h.bgl,
            vec![
                BindingLayout {
                    binding: 0,
                    visibility: Stages::Compute,
                    kind: BindingKind::Uniform,
                },
                BindingLayout {
                    binding: 1,
                    visibility: Stages::Compute,
                    kind: BindingKind::TextureUnfilterable,
                },
                BindingLayout {
                    binding: 2,
                    visibility: Stages::Compute,
                    kind: BindingKind::StorageTextureWriteRgba16Float,
                },
            ],
        ));
        commands.push(Command::CreatePipelineLayout(h.pl, vec![h.bgl]));
        commands.push(Command::CreateComputePipeline(
            h.pipeline,
            ComputePipelineDesc {
                layout: h.pl,
                shader: h.shader,
                entry,
            },
        ));
        commands.push(Command::CreateBuffer(
            h.params_buffer,
            BufferDesc {
                size: EdrToneMapPass::PARAMS_BYTES,
                usage: BufferUsage::UNIFORM | BufferUsage::COPY_DST,
            },
        ));
        let (htex, hview) = make_tex(
            &mut commands,
            10,
            size,
            Format::Rgba16Float,
            TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
        );
        let (etex, eview) = make_tex(
            &mut commands,
            11,
            size,
            Format::Rgba16Float,
            TextureUsage::STORAGE_BINDING | TextureUsage::COPY_SRC,
        );
        let r = push_bytes(
            &mut bytes,
            &encode_rgba16f(&vec![[80.0, 80.0, 80.0, 1.0]; 64]),
        );
        commands.push(Command::WriteTexture(htex, rect(size), r, size[0] * 8, 0));

        EdrToneMapPass::new(h)
            .emit_dispatch(
                size,
                0.0,
                2.5,
                Handle::new(20, 1),
                hview,
                eview,
                1,
                &mut commands,
                &mut bytes,
            )
            .unwrap();
        commands.push(Command::ReadTexture {
            texture: etex,
            into: 1,
        });
        let got = submit_and_read(&mut gpu, 1, &Frame { commands, bytes }, 1);
        decode_rgba16f(&got[0].1)[0][0]
    };

    let good = run_edr(EDR_TONEMAP_SHADER);
    assert!(good > 1.5, "unmutated EDR must exceed 1.5, got {good:.4}");

    let mutated = EDR_TONEMAP_SHADER.replace(
        "let peak = clamp(params.headroom, 1.0, 60000.0);",
        "let peak = 1.0;",
    );
    assert_ne!(mutated, EDR_TONEMAP_SHADER);
    let bad = run_edr(&mutated);
    assert!(
        bad <= 1.01,
        "seeded SDR-clamped EDR must fail headroom oracle (> 1.5), got {bad:.4}"
    );
}

#[test]
fn fsr3_multiframe_encode_catmull_rom_borders_and_saturated_hdr() {
    let mut gpu = pollster::block_on(exact_gpu_wgpu::WgpuDevice::new(Capabilities::default()))
        .expect("GPU adapter required");
    let rsize = [8u32, 8u32];
    let dsize = [16u32, 16u32];
    let r_count = (rsize[0] * rsize[1]) as usize;
    let d_count = (dsize[0] * dsize[1]) as usize;

    let mut commands = Vec::new();
    let mut bytes = Vec::new();
    let handles = fsr3_handles(10);
    Fsr3Pass::emit_setup(handles, &mut commands, &mut bytes);

    let (color_tex, color_view) = make_tex(
        &mut commands,
        20,
        rsize,
        Format::Rgba16Float,
        TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
    );
    let (_depth_tex, depth_view) = make_tex(
        &mut commands,
        21,
        rsize,
        Format::Depth32Float,
        TextureUsage::RENDER_ATTACHMENT | TextureUsage::TEXTURE_BINDING,
    );
    let (mv_tex, mv_view) = make_tex(
        &mut commands,
        22,
        rsize,
        Format::Rg16Float,
        TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
    );
    let (react_tex, react_view) = make_tex(
        &mut commands,
        23,
        rsize,
        Format::R8Unorm,
        TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
    );
    let (pd_a, pd_a_view) = make_tex(
        &mut commands,
        24,
        rsize,
        Format::R32Float,
        TextureUsage::TEXTURE_BINDING | TextureUsage::STORAGE_BINDING | TextureUsage::COPY_DST,
    );
    let (_pd_b, pd_b_view) = make_tex(
        &mut commands,
        25,
        rsize,
        Format::R32Float,
        TextureUsage::TEXTURE_BINDING | TextureUsage::STORAGE_BINDING,
    );
    let (_dmv, dmv_view) = make_tex(
        &mut commands,
        26,
        rsize,
        Format::Rgba16Float,
        TextureUsage::TEXTURE_BINDING | TextureUsage::STORAGE_BINDING,
    );
    let (hist_a, hist_a_view) = make_tex(
        &mut commands,
        27,
        dsize,
        Format::Rgba16Float,
        TextureUsage::TEXTURE_BINDING | TextureUsage::STORAGE_BINDING | TextureUsage::COPY_DST,
    );
    let (_hist_b, hist_b_view) = make_tex(
        &mut commands,
        28,
        dsize,
        Format::Rgba16Float,
        TextureUsage::TEXTURE_BINDING | TextureUsage::STORAGE_BINDING,
    );
    let (out_tex, out_view) = make_tex(
        &mut commands,
        29,
        dsize,
        Format::Rgba16Float,
        TextureUsage::STORAGE_BINDING | TextureUsage::COPY_SRC,
    );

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

    // Top-left (0,0) is bright 0.8 next to dark (1,0)=0.05 to test corner Lanczos2 jitter stability;
    // right half is saturated HDR blue (0.0, 0.0, 4.0) to verify RCAS peak_compress preserves HDR blue.
    let mut color_px = Vec::with_capacity(r_count);
    for y in 0..rsize[1] {
        for x in 0..rsize[0] {
            if x >= 4 {
                color_px.push([0.0, 0.0, 4.0, 1.0]);
            } else if x == 0 && y == 0 {
                color_px.push([0.8, 0.8, 0.8, 1.0]);
            } else {
                let checker = if (x + y) % 2 == 0 { 0.65 } else { 0.15 };
                color_px.push([checker, checker, checker, 1.0]);
            }
        }
    }
    let r = push_bytes(&mut bytes, &encode_rgba16f(&color_px));
    commands.push(Command::WriteTexture(
        color_tex,
        rect(rsize),
        r,
        rsize[0] * 8,
        0,
    ));

    // Fractional UV motion vector (0.5 display texels = 1/32 UV) so Catmull-Rom 12-load path runs.
    let mut mv_raw = Vec::with_capacity(r_count * 4);
    for _ in 0..r_count {
        mv_raw.extend_from_slice(&f32_to_f16(0.03125).to_le_bytes());
        mv_raw.extend_from_slice(&f32_to_f16(0.03125).to_le_bytes());
    }
    let r = push_bytes(&mut bytes, &mv_raw);
    commands.push(Command::WriteTexture(
        mv_tex,
        rect(rsize),
        r,
        rsize[0] * 4,
        0,
    ));

    let r = push_bytes(&mut bytes, &vec![0u8; r_count]);
    commands.push(Command::WriteTexture(
        react_tex,
        rect(rsize),
        r,
        rsize[0],
        0,
    ));
    let r = push_bytes(
        &mut bytes,
        &(0..r_count)
            .flat_map(|_| 0.5f32.to_le_bytes())
            .collect::<Vec<_>>(),
    );
    commands.push(Command::WriteTexture(pd_a, rect(rsize), r, rsize[0] * 4, 0));
    let r = push_bytes(&mut bytes, &encode_rgba16f(&vec![[0.0; 4]; d_count]));
    commands.push(Command::WriteTexture(
        hist_a,
        rect(dsize),
        r,
        dsize[0] * 8,
        0,
    ));

    let mut pass = Fsr3Pass::new(
        handles,
        Handle::new(100, 1),
        Handle::new(101, 1),
        Handle::new(102, 1),
        pd_a_view,
        dmv_view,
        pd_b_view,
        hist_b_view,
    )
    .with_sharpness(0.85);

    // Frame 1 via UpscalerBackend::encode (reset = true, extreme corner jitter [-0.5, -0.5]).
    let p1 = Fsr3Params::new(rsize, dsize, [-0.5, -0.5], 1.0, 0.85, true);
    pass.write_params(&p1, &mut commands, &mut bytes).unwrap();
    pass.encode(
        &UpscaleDispatch {
            render_size: rsize,
            display_size: dsize,
            jitter_px: [-0.5, -0.5],
            pre_exposure: 1.0,
            reset: true,
            color: color_view,
            depth: depth_view,
            motion: mv_view,
            reactive: react_view,
            history_in: hist_a_view,
            output: out_view,
            pass_id: 10,
        },
        &mut commands,
    )
    .unwrap();

    // Frame 2 via UpscalerBackend::encode with fresh BindGroups & ping-ponged views (Catmull-Rom + clip_aabb).
    pass.set_internal_views(pd_b_view, pd_a_view, hist_a_view);
    pass.set_frame_bind_groups(
        Handle::new(103, 1),
        Handle::new(104, 1),
        Handle::new(105, 1),
    );
    let p2 = Fsr3Params::new(rsize, dsize, [0.25, -0.25], 1.0, 0.85, false);
    pass.write_params(&p2, &mut commands, &mut bytes).unwrap();
    pass.encode(
        &UpscaleDispatch {
            render_size: rsize,
            display_size: dsize,
            jitter_px: [0.25, -0.25],
            pre_exposure: 1.0,
            reset: false,
            color: color_view,
            depth: depth_view,
            motion: mv_view,
            reactive: react_view,
            history_in: hist_b_view,
            output: out_view,
            pass_id: 20,
        },
        &mut commands,
    )
    .unwrap();

    commands.push(Command::ReadTexture {
        texture: out_tex,
        into: 1,
    });
    let got = submit_and_read(&mut gpu, 1, &Frame { commands, bytes }, 1);
    let out = decode_rgba16f(&got[0].1);

    // Corner pixel (0, 0) must not collapse to dark neighbor under extreme corner jitter.
    assert!(
        out[0][0] > 0.45 && out[0][0].is_finite(),
        "corner (0,0) collapsed under border jitter: {:?}",
        out[0]
    );
    // Saturated HDR blue at (12, 8) must stay > 3.5 (no RCAS 0.9999 Karis clipping).
    let blue = out[8 * 16 + 12];
    assert!(
        blue[2] > 3.5 && blue[0] < 0.05 && blue[1] < 0.05,
        "RCAS must preserve saturated HDR blue (0, 0, 4.0) without hue shift or clipping: {blue:?}"
    );
}

#[test]
fn camera_motion_reset_behind_camera_and_high_exposure_tonemap_stay_valid() {
    let mut gpu = pollster::block_on(exact_gpu_wgpu::WgpuDevice::new(Capabilities::default()))
        .expect("GPU adapter required");
    let size = [8u32, 8u32];
    let mut commands = Vec::new();
    let mut bytes = Vec::new();

    let cam_h = ComputePassHandles {
        shader: Handle::new(1, 1),
        bgl: Handle::new(1, 1),
        pl: Handle::new(1, 1),
        pipeline: Handle::new(1, 1),
        params_buffer: Handle::new(1, 1),
    };
    let filmic_h = ComputePassHandles {
        shader: Handle::new(2, 1),
        bgl: Handle::new(2, 1),
        pl: Handle::new(2, 1),
        pipeline: Handle::new(2, 1),
        params_buffer: Handle::new(2, 1),
    };
    let edr_h = ComputePassHandles {
        shader: Handle::new(3, 1),
        bgl: Handle::new(3, 1),
        pl: Handle::new(3, 1),
        pipeline: Handle::new(3, 1),
        params_buffer: Handle::new(3, 1),
    };
    CameraMotionPass::emit_setup(cam_h, &mut commands, &mut bytes);
    FilmicToneMapPass::emit_setup(filmic_h, &mut commands, &mut bytes);
    EdrToneMapPass::emit_setup(edr_h, &mut commands, &mut bytes);

    let (_dtex, dview) = make_tex(
        &mut commands,
        10,
        size,
        Format::Depth32Float,
        TextureUsage::RENDER_ATTACHMENT | TextureUsage::TEXTURE_BINDING,
    );
    let (mv_reset_tex, mv_reset_view) = make_tex(
        &mut commands,
        11,
        size,
        Format::Rgba16Float,
        TextureUsage::STORAGE_BINDING | TextureUsage::COPY_SRC,
    );
    let (mv_behind_tex, mv_behind_view) = make_tex(
        &mut commands,
        12,
        size,
        Format::Rgba16Float,
        TextureUsage::STORAGE_BINDING | TextureUsage::COPY_SRC,
    );
    let (hdr_tex, hdr_view) = make_tex(
        &mut commands,
        13,
        size,
        Format::Rgba16Float,
        TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
    );
    let (ldr_tex, ldr_view) = make_tex(
        &mut commands,
        14,
        size,
        Format::Rgba8Unorm,
        TextureUsage::STORAGE_BINDING | TextureUsage::COPY_SRC,
    );
    let (edr_tex, edr_view) = make_tex(
        &mut commands,
        15,
        size,
        Format::Rgba16Float,
        TextureUsage::STORAGE_BINDING | TextureUsage::COPY_SRC,
    );

    commands.push(Command::BeginRenderPass(PassDesc {
        colors: Vec::new(),
        depth: Some(DepthAttachment {
            view: dview,
            load: DepthLoad::Clear(Scalar::new(0.5)),
            store: Store::Store,
        }),
        reads: Vec::new(),
        pass: 1,
    }));
    commands.push(Command::EndRenderPass);

    let ident = [
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ];
    // Negated W row forces prev_clip.w = -1.0 (behind camera).
    let behind_vp = [
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, -1.0,
    ];
    let cam = CameraMotionPass::new(cam_h);
    cam.emit_dispatch(
        size,
        [0.0, 0.0],
        &ident,
        &behind_vp,
        true,
        Handle::new(30, 1),
        dview,
        mv_reset_view,
        2,
        &mut commands,
        &mut bytes,
    )
    .unwrap();
    cam.emit_dispatch(
        size,
        [0.0, 0.0],
        &ident,
        &behind_vp,
        false,
        Handle::new(31, 1),
        dview,
        mv_behind_view,
        3,
        &mut commands,
        &mut bytes,
    )
    .unwrap();

    let r = push_bytes(&mut bytes, &encode_rgba16f(&vec![[1.0; 4]; 64]));
    commands.push(Command::WriteTexture(
        hdr_tex,
        rect(size),
        r,
        size[0] * 8,
        0,
    ));

    // Extreme finite exposure (2^64) must clamp safely without Inf/Inf -> NaN.
    FilmicToneMapPass::new(filmic_h)
        .emit_dispatch(
            size,
            64.0,
            Handle::new(32, 1),
            hdr_view,
            ldr_view,
            4,
            &mut commands,
            &mut bytes,
        )
        .unwrap();
    EdrToneMapPass::new(edr_h)
        .emit_dispatch(
            size,
            64.0,
            2.5,
            Handle::new(33, 1),
            hdr_view,
            edr_view,
            5,
            &mut commands,
            &mut bytes,
        )
        .unwrap();

    commands.push(Command::ReadTexture {
        texture: mv_reset_tex,
        into: 1,
    });
    commands.push(Command::ReadTexture {
        texture: mv_behind_tex,
        into: 2,
    });
    commands.push(Command::ReadTexture {
        texture: ldr_tex,
        into: 3,
    });
    commands.push(Command::ReadTexture {
        texture: edr_tex,
        into: 4,
    });

    let got = submit_and_read(&mut gpu, 1, &Frame { commands, bytes }, 4);
    let mv_reset = decode_rgba16f(&got[0].1)[0];
    let mv_behind = decode_rgba16f(&got[1].1)[0];
    let ldr_px = &got[2].1[0..4];
    let edr_px = decode_rgba16f(&got[3].1)[0];

    assert_eq!([mv_reset[0], mv_reset[1]], [0.0, 0.0]);
    assert!(
        (mv_behind[0] - 2.0).abs() < 1e-3 && (mv_behind[1] - 2.0).abs() < 1e-3,
        "behind-camera point must emit (2.0, 2.0) sentinel: {mv_behind:?}"
    );
    assert!(
        ldr_px[0] >= 250 && ldr_px[1] >= 250 && ldr_px[2] >= 250,
        "high-exposure Filmic SDR must saturate near white without NaN: {ldr_px:?}"
    );
    assert!(
        edr_px[0].is_finite() && (edr_px[0] - 2.5).abs() < 0.05,
        "high-exposure EDR must saturate cleanly at headroom 2.5 without NaN: {edr_px:?}"
    );
}
