//! End-to-end GPU, seeded shader-mutation, and validation tests for
//! parameterized default-neutral `ToneMapGrading` (`FilmicToneMapPass`,
//! `EdrToneMapPass`) and the unified `UpscalerBackend::encode_frame` contract
//! (`TaauPass`, `Fsr3Pass`, plus default native-adapter delegation).
#![cfg(not(target_arch = "wasm32"))]

use exact_game_upscale::{
    ComputePassHandles, EdrToneMapPass, FilmicToneMapPass, Fsr3Pass, Fsr3PipelineHandles,
    MotionBackend, TaauParams, TaauPass, TaauPipelineHandles, ToneMapGrading, UpscaleDispatch,
    UpscaleError, UpscalerBackend, EDR_TONEMAP_ENTRY, EDR_TONEMAP_SHADER, TAAU_SHADER,
    TONEMAP_ENTRY, TONEMAP_SHADER,
};
use exact_gpu_device::{
    BindingKind, BindingLayout, BufferDesc, BufferUsage, ByteRange, Capabilities, Command,
    ComputePipelineDesc, DepthAttachment, DepthLoad, Device, Format, Frame, Handle, PassDesc, Rect,
    ReplyBody, SampleCount, Scalar, Size, Stages, Store, SubmissionId, TextureDesc, TextureUsage,
};

fn push_bytes(arena: &mut Vec<u8>, data: &[u8]) -> ByteRange {
    let offset = arena.len() as u32;
    arena.extend_from_slice(data);
    ByteRange {
        offset,
        length: data.len() as u32,
    }
}

fn f32_to_f16(v: f32) -> u16 {
    let bits = v.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xff) as i32;
    let frac = bits & 0x7fffff;
    if exp == 255 {
        return sign | 0x7c00 | if frac != 0 { 0x0200 } else { 0 };
    }
    let e = exp - 127 + 15;
    if e >= 31 {
        return sign | 0x7c00;
    }
    if e <= 0 {
        if e < -10 {
            return sign;
        }
        let m = (frac | 0x800000) >> (1 - e);
        return sign | ((m + 0x1000) >> 13) as u16;
    }
    sign | ((e as u16) << 10) | ((frac + 0x1000) >> 13) as u16
}

fn f16_to_f32(h: u16) -> f32 {
    let sign = ((h as u32) & 0x8000) << 16;
    let exp = ((h >> 10) & 0x1f) as i32;
    let frac = (h & 0x03ff) as u32;
    if exp == 0 {
        if frac == 0 {
            return f32::from_bits(sign);
        }
        let mut f = frac;
        let mut e = -14i32;
        while (f & 0x0400) == 0 {
            f <<= 1;
            e -= 1;
        }
        f &= 0x03ff;
        return f32::from_bits(sign | (((e + 127) as u32) << 23) | (f << 13));
    }
    if exp == 31 {
        return f32::from_bits(sign | 0x7f80_0000 | (frac << 13));
    }
    f32::from_bits(sign | (((exp - 15 + 127) as u32) << 23) | (frac << 13))
}

fn encode_rgba16f(pixels: &[[f32; 4]]) -> Vec<u8> {
    let mut out = Vec::with_capacity(pixels.len() * 8);
    for px in pixels {
        for &c in px {
            out.extend_from_slice(&f32_to_f16(c).to_le_bytes());
        }
    }
    out
}

fn decode_rgba16f(bytes: &[u8]) -> Vec<[f32; 4]> {
    bytes
        .chunks_exact(8)
        .map(|ch| {
            [
                f16_to_f32(u16::from_le_bytes([ch[0], ch[1]])),
                f16_to_f32(u16::from_le_bytes([ch[2], ch[3]])),
                f16_to_f32(u16::from_le_bytes([ch[4], ch[5]])),
                f16_to_f32(u16::from_le_bytes([ch[6], ch[7]])),
            ]
        })
        .collect()
}

fn submit_and_read(
    gpu: &mut exact_gpu_wgpu::WgpuDevice,
    sub: u64,
    frame: &Frame,
    expect_reads: usize,
) -> Vec<(u64, Vec<u8>)> {
    gpu.submit(SubmissionId(sub), frame);
    let mut out = Vec::new();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(15);
    while out.len() < expect_reads {
        for r in gpu.poll() {
            match r.body {
                ReplyBody::Readback { id, bytes, .. } => out.push((id, bytes)),
                ReplyBody::Refused(e) => panic!("GPU refused submission {sub}: {e:?}"),
                ReplyBody::Fault { reason, .. } => panic!("GPU fault on {sub}: {reason}"),
                ReplyBody::DeviceLost { .. } => panic!("GPU device lost on {sub}"),
                _ => {}
            }
        }
        assert!(
            std::time::Instant::now() < deadline,
            "timed out waiting for {expect_reads} readbacks (got {})",
            out.len()
        );
        std::thread::yield_now();
    }
    out.sort_by_key(|(id, _)| *id);
    out
}

fn filmic_srgb_u8(x: f32) -> u8 {
    let m = ((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14)).clamp(0.0, 1.0);
    let srgb = if m <= 0.0031308 {
        m * 12.92
    } else {
        1.055 * m.powf(1.0 / 2.4) - 0.055
    };
    (srgb * 255.0).round().clamp(0.0, 255.0) as u8
}

fn edr_curve(x: f32, peak: f32) -> f32 {
    ((x * (x * 1.15 + 0.02)) / (x * (x * (1.15 / peak) + 0.65) + 0.14)).clamp(0.0, peak)
}

fn emit_custom_tonemap_setup(
    handles: ComputePassHandles,
    shader: &str,
    entry: &str,
    out_kind: BindingKind,
    commands: &mut Vec<Command>,
    bytes: &mut Vec<u8>,
) {
    let src = push_bytes(bytes, shader.as_bytes());
    let ent = push_bytes(bytes, entry.as_bytes());
    commands.push(Command::CreateShaderModule(
        handles.shader,
        src,
        Capabilities::default(),
    ));
    commands.push(Command::CreateBindGroupLayout(
        handles.bgl,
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
                kind: out_kind,
            },
        ],
    ));
    commands.push(Command::CreatePipelineLayout(handles.pl, vec![handles.bgl]));
    commands.push(Command::CreateComputePipeline(
        handles.pipeline,
        ComputePipelineDesc {
            layout: handles.pl,
            shader: handles.shader,
            entry: ent,
        },
    ));
    commands.push(Command::CreateBuffer(
        handles.params_buffer,
        BufferDesc {
            size: FilmicToneMapPass::PARAMS_BYTES,
            usage: BufferUsage::UNIFORM | BufferUsage::COPY_DST,
        },
    ));
}

struct ToneMapPairOutput {
    sdr_neutral: Vec<u8>,
    sdr_painterly: Vec<u8>,
    edr_neutral: Vec<[f32; 4]>,
    edr_painterly: Vec<[f32; 4]>,
}

fn run_tonemap_pair(filmic_shader: &str, edr_shader: &str) -> ToneMapPairOutput {
    let mut gpu = pollster::block_on(exact_gpu_wgpu::WgpuDevice::new(Capabilities::default()))
        .expect("wgpu device");
    let size = [4u32, 1];
    let mut commands = Vec::new();
    let mut bytes = Vec::new();

    let filmic_h = ComputePassHandles {
        shader: Handle::new(1, 1),
        bgl: Handle::new(1, 1),
        pl: Handle::new(1, 1),
        pipeline: Handle::new(1, 1),
        params_buffer: Handle::new(1, 1),
    };
    let edr_h = ComputePassHandles {
        shader: Handle::new(2, 1),
        bgl: Handle::new(2, 1),
        pl: Handle::new(2, 1),
        pipeline: Handle::new(2, 1),
        params_buffer: Handle::new(2, 1),
    };
    emit_custom_tonemap_setup(
        filmic_h,
        filmic_shader,
        TONEMAP_ENTRY,
        BindingKind::StorageTextureWriteRgba8Unorm,
        &mut commands,
        &mut bytes,
    );
    emit_custom_tonemap_setup(
        edr_h,
        edr_shader,
        EDR_TONEMAP_ENTRY,
        BindingKind::StorageTextureWriteRgba16Float,
        &mut commands,
        &mut bytes,
    );

    let make_tex = |cmds: &mut Vec<Command>, id: u32, format: Format, usage: TextureUsage| {
        let t = Handle::new(id, 1);
        let v = Handle::new(id, 1);
        cmds.push(Command::CreateTexture(
            t,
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
        cmds.push(Command::CreateTextureView(v, t));
        (t, v)
    };
    let (hdr_t, hdr_v) = make_tex(
        &mut commands,
        10,
        Format::Rgba16Float,
        TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
    );
    let (sdr_neutral_t, sdr_neutral_v) = make_tex(
        &mut commands,
        11,
        Format::Rgba8Unorm,
        TextureUsage::STORAGE_BINDING | TextureUsage::COPY_SRC,
    );
    let (sdr_paint_t, sdr_paint_v) = make_tex(
        &mut commands,
        12,
        Format::Rgba8Unorm,
        TextureUsage::STORAGE_BINDING | TextureUsage::COPY_SRC,
    );
    let (edr_neutral_t, edr_neutral_v) = make_tex(
        &mut commands,
        13,
        Format::Rgba16Float,
        TextureUsage::STORAGE_BINDING | TextureUsage::COPY_SRC,
    );
    let (edr_paint_t, edr_paint_v) = make_tex(
        &mut commands,
        14,
        Format::Rgba16Float,
        TextureUsage::STORAGE_BINDING | TextureUsage::COPY_SRC,
    );

    // 0: dark neutral grey (shadow), 1: bright neutral grey (highlight),
    // 2: muted warm tone (vibrance), 3: high-contrast HDR (dim-channel precision).
    let pixels = vec![
        [0.08f32, 0.08, 0.08, 1.0],
        [2.0, 2.0, 2.0, 1.0],
        [0.5, 0.35, 0.25, 1.0],
        [4096.0, 0.02, 0.0, 1.0],
    ];
    let range = push_bytes(&mut bytes, &encode_rgba16f(&pixels));
    commands.push(Command::WriteTexture(
        hdr_t,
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

    let filmic = FilmicToneMapPass::new(filmic_h);
    let edr = EdrToneMapPass::new(edr_h);
    let painterly = ToneMapGrading::painterly();

    filmic
        .emit_dispatch(
            size,
            0.0,
            Handle::new(20, 1),
            hdr_v,
            sdr_neutral_v,
            1,
            &mut commands,
            &mut bytes,
        )
        .unwrap();
    filmic
        .emit_dispatch_graded(
            size,
            0.0,
            &painterly,
            Handle::new(21, 1),
            hdr_v,
            sdr_paint_v,
            2,
            &mut commands,
            &mut bytes,
        )
        .unwrap();
    edr.emit_dispatch(
        size,
        0.0,
        2.5,
        Handle::new(22, 1),
        hdr_v,
        edr_neutral_v,
        3,
        &mut commands,
        &mut bytes,
    )
    .unwrap();
    edr.emit_dispatch_graded(
        size,
        0.0,
        2.5,
        &painterly,
        Handle::new(23, 1),
        hdr_v,
        edr_paint_v,
        4,
        &mut commands,
        &mut bytes,
    )
    .unwrap();

    for (t, into) in [
        (sdr_neutral_t, 1u64),
        (sdr_paint_t, 2),
        (edr_neutral_t, 3),
        (edr_paint_t, 4),
    ] {
        commands.push(Command::ReadTexture { texture: t, into });
    }
    let got = submit_and_read(&mut gpu, 1, &Frame { commands, bytes }, 4);
    ToneMapPairOutput {
        sdr_neutral: got[0].1.clone(),
        sdr_painterly: got[1].1.clone(),
        edr_neutral: decode_rgba16f(&got[2].1),
        edr_painterly: decode_rgba16f(&got[3].1),
    }
}

fn check_neutral_oracle(sdr_n: &[u8], edr_n: &[[f32; 4]]) -> Result<(), String> {
    // Analytical neutral Filmic+sRGB & EDR on greys and chromatic pixel 2.
    let cases = [
        (0usize, [0.08f32, 0.08, 0.08]),
        (1, [2.0, 2.0, 2.0]),
        (2, [0.5, 0.35, 0.25]),
        (3, [4096.0, 0.02, 0.0]),
    ];
    for (idx, rgb) in cases {
        let off = idx * 4;
        for c in 0..3 {
            let exp_sdr = filmic_srgb_u8(rgb[c]);
            let got_sdr = sdr_n[off + c];
            if got_sdr.abs_diff(exp_sdr) > 2 {
                return Err(format!(
                    "neutral SDR pixel {idx} ch {c}: expected {exp_sdr}, got {got_sdr}"
                ));
            }
            let exp_edr = edr_curve(rgb[c], 2.5);
            let got_edr = edr_n[idx][c];
            if (got_edr - exp_edr).abs() > 0.015 {
                return Err(format!(
                    "neutral EDR pixel {idx} ch {c}: expected {exp_edr:.4}, got {got_edr:.4}"
                ));
            }
        }
    }
    // High-contrast pixel 3 dim green channel (0.02) must remain > 0 (not quantized away by lum).
    if edr_n[3][1] < 0.001 || sdr_n[13] == 0 {
        return Err(format!(
            "neutral dim channel lost precision: sdr={:?}, edr={:?}",
            &sdr_n[12..16],
            edr_n[3]
        ));
    }
    Ok(())
}

fn check_painterly_oracle(
    sdr_n: &[u8],
    sdr_p: &[u8],
    edr_n: &[[f32; 4]],
    edr_p: &[[f32; 4]],
) -> Result<(), String> {
    if !(sdr_p[2] > sdr_p[0] && sdr_p[4] > sdr_p[6]) {
        return Err(format!(
            "painterly SDR split missing: shadow={:?}, hi={:?}",
            &sdr_p[0..4],
            &sdr_p[4..8]
        ));
    }
    if !(edr_p[0][2] > edr_p[0][0] && edr_p[1][0] > edr_p[1][2]) {
        return Err(format!(
            "painterly EDR split missing: shadow={:?}, hi={:?}",
            edr_p[0], edr_p[1]
        ));
    }
    let sdr_spread_n = i32::from(sdr_n[8]) - i32::from(sdr_n[10]);
    let sdr_spread_p = i32::from(sdr_p[8]) - i32::from(sdr_p[10]);
    if sdr_spread_p <= sdr_spread_n + 8 {
        return Err(format!(
            "painterly SDR vibrance missing: p={sdr_spread_p}, n={sdr_spread_n}"
        ));
    }
    let edr_spread_n = edr_n[2][0] - edr_n[2][2];
    let edr_spread_p = edr_p[2][0] - edr_p[2][2];
    if edr_spread_p <= edr_spread_n + 0.04 {
        return Err(format!(
            "painterly EDR vibrance missing: p={edr_spread_p:.4}, n={edr_spread_n:.4}"
        ));
    }
    Ok(())
}

#[test]
fn tonemap_default_is_neutral_and_painterly_applies_vibrance_and_split() {
    let out = run_tonemap_pair(TONEMAP_SHADER, EDR_TONEMAP_SHADER);
    check_neutral_oracle(&out.sdr_neutral, &out.edr_neutral).unwrap();
    check_painterly_oracle(
        &out.sdr_neutral,
        &out.sdr_painterly,
        &out.edr_neutral,
        &out.edr_painterly,
    )
    .unwrap();
}

#[test]
fn seeded_tonemap_grading_validation_and_gpu_shader_mutants_are_refused() {
    assert_eq!(ToneMapGrading::default(), ToneMapGrading::NEUTRAL);
    assert!(ToneMapGrading::NEUTRAL.validate().is_ok());
    assert!(ToneMapGrading::painterly().validate().is_ok());
    assert_eq!(FilmicToneMapPass::PARAMS_BYTES, 64);
    assert_eq!(EdrToneMapPass::PARAMS_BYTES, 64);

    let handles = ComputePassHandles {
        shader: Handle::new(1, 1),
        bgl: Handle::new(1, 1),
        pl: Handle::new(1, 1),
        pipeline: Handle::new(1, 1),
        params_buffer: Handle::new(1, 1),
    };
    let filmic = FilmicToneMapPass::new(handles);
    let edr = EdrToneMapPass::new(handles);
    let mut cmds = Vec::new();
    let mut bytes = Vec::new();

    for bad in [
        ToneMapGrading {
            vibrance: f32::NAN,
            ..ToneMapGrading::NEUTRAL
        },
        ToneMapGrading {
            vibrance_boost: f32::INFINITY,
            ..ToneMapGrading::NEUTRAL
        },
        ToneMapGrading {
            split_low: f32::NAN,
            ..ToneMapGrading::NEUTRAL
        },
        ToneMapGrading {
            split_high: f32::NAN,
            ..ToneMapGrading::NEUTRAL
        },
        ToneMapGrading {
            shadow_tint: [1.0, f32::INFINITY, 1.0],
            ..ToneMapGrading::NEUTRAL
        },
        ToneMapGrading {
            highlight_tint: [1.0, 1.0, f32::NEG_INFINITY],
            ..ToneMapGrading::NEUTRAL
        },
    ] {
        assert_eq!(bad.validate(), Err(UpscaleError::NonFiniteInput));
        assert_eq!(
            filmic.emit_dispatch_graded(
                [64, 64],
                0.0,
                &bad,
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
            edr.emit_dispatch_graded(
                [64, 64],
                0.0,
                2.0,
                &bad,
                Handle::new(2, 1),
                Handle::new(3, 1),
                Handle::new(4, 1),
                1,
                &mut cmds,
                &mut bytes,
            ),
            Err(UpscaleError::NonFiniteInput)
        );
    }

    for bad in [
        ToneMapGrading {
            vibrance: -0.1,
            ..ToneMapGrading::NEUTRAL
        },
        ToneMapGrading {
            vibrance: 16.5,
            ..ToneMapGrading::NEUTRAL
        },
        ToneMapGrading {
            vibrance_boost: -0.01,
            ..ToneMapGrading::NEUTRAL
        },
        ToneMapGrading {
            vibrance_boost: 3e38,
            ..ToneMapGrading::NEUTRAL
        },
        ToneMapGrading {
            split_low: 0.5,
            split_high: 0.5,
            ..ToneMapGrading::NEUTRAL
        },
        ToneMapGrading {
            split_low: 0.5,
            split_high: 0.5 + 1e-7,
            ..ToneMapGrading::NEUTRAL
        },
        ToneMapGrading {
            split_low: 0.0,
            split_high: 60_001.0,
            ..ToneMapGrading::NEUTRAL
        },
        ToneMapGrading {
            split_low: -0.1,
            split_high: 1.0,
            ..ToneMapGrading::NEUTRAL
        },
        ToneMapGrading {
            shadow_tint: [-0.1, 1.0, 1.0],
            ..ToneMapGrading::NEUTRAL
        },
        ToneMapGrading {
            shadow_tint: [17.0, 1.0, 1.0],
            ..ToneMapGrading::NEUTRAL
        },
        ToneMapGrading {
            highlight_tint: [1.0, 1.0, -0.2],
            ..ToneMapGrading::NEUTRAL
        },
        ToneMapGrading {
            highlight_tint: [1.0, 20.0, 1.0],
            ..ToneMapGrading::NEUTRAL
        },
    ] {
        assert_eq!(bad.validate(), Err(UpscaleError::InvalidGrading));
        assert_eq!(
            filmic.emit_dispatch_graded(
                [64, 64],
                0.0,
                &bad,
                Handle::new(2, 1),
                Handle::new(3, 1),
                Handle::new(4, 1),
                1,
                &mut cmds,
                &mut bytes,
            ),
            Err(UpscaleError::InvalidGrading)
        );
        assert_eq!(
            edr.emit_dispatch_graded(
                [64, 64],
                0.0,
                2.0,
                &bad,
                Handle::new(2, 1),
                Handle::new(3, 1),
                Handle::new(4, 1),
                1,
                &mut cmds,
                &mut bytes,
            ),
            Err(UpscaleError::InvalidGrading)
        );
    }
    assert!(
        cmds.is_empty() && bytes.is_empty(),
        "refused grading dispatches must emit zero commands and zero bytes"
    );

    // Seeded GPU mutant 1: hardcoding painterly split in shaders must fail the neutral oracle.
    let hardcoded_from =
        "let split = mix(params.shadow_tint.xyz, params.highlight_tint.xyz, hi_w);";
    let hardcoded_to =
        "let split = mix(vec3<f32>(0.90, 1.00, 1.12), vec3<f32>(1.10, 1.00, 0.90), hi_w);";
    let bad_filmic = TONEMAP_SHADER.replace(hardcoded_from, hardcoded_to);
    let bad_edr = EDR_TONEMAP_SHADER.replace(hardcoded_from, hardcoded_to);
    assert_ne!(bad_filmic, TONEMAP_SHADER);
    assert_ne!(bad_edr, EDR_TONEMAP_SHADER);
    let bad_out = run_tonemap_pair(&bad_filmic, &bad_edr);
    assert!(
        check_neutral_oracle(&bad_out.sdr_neutral, &bad_out.edr_neutral).is_err(),
        "hardcoded split mutant must fail neutral oracle"
    );

    // Seeded GPU mutant 2: ignoring grading (`return exposed;`) must fail the painterly oracle.
    let skip_from = "return vivid * split;";
    let skip_to = "return exposed;";
    let skip_filmic = TONEMAP_SHADER.replace(skip_from, skip_to);
    let skip_edr = EDR_TONEMAP_SHADER.replace(skip_from, skip_to);
    assert_ne!(skip_filmic, TONEMAP_SHADER);
    assert_ne!(skip_edr, EDR_TONEMAP_SHADER);
    let skip_out = run_tonemap_pair(&skip_filmic, &skip_edr);
    assert!(
        check_painterly_oracle(
            &skip_out.sdr_neutral,
            &skip_out.sdr_painterly,
            &skip_out.edr_neutral,
            &skip_out.edr_painterly,
        )
        .is_err(),
        "ignored grading mutant must fail painterly oracle"
    );
}

#[test]
fn upscaler_backend_encode_frame_unifies_taau_and_fsr3_across_frames() {
    let mut gpu = pollster::block_on(exact_gpu_wgpu::WgpuDevice::new(Capabilities::default()))
        .expect("wgpu device");
    let rsize = [8u32, 8];
    let dsize = [16u32, 16];
    let mut commands = Vec::new();
    let mut bytes = Vec::new();

    let taau_h = TaauPipelineHandles {
        shader: Handle::new(1, 1),
        bind_group_layout: Handle::new(1, 1),
        pipeline_layout: Handle::new(1, 1),
        pipeline: Handle::new(1, 1),
        params_buffer: Handle::new(1, 1),
    };
    TaauPass::emit_setup(taau_h, TAAU_SHADER, &mut commands, &mut bytes);

    let fsr_h = Fsr3PipelineHandles {
        prepare_shader: Handle::new(2, 1),
        prepare_bgl: Handle::new(2, 1),
        prepare_pl: Handle::new(2, 1),
        prepare_pipeline: Handle::new(2, 1),
        accumulate_shader: Handle::new(3, 1),
        accumulate_bgl: Handle::new(3, 1),
        accumulate_pl: Handle::new(3, 1),
        accumulate_pipeline: Handle::new(3, 1),
        rcas_shader: Handle::new(4, 1),
        rcas_bgl: Handle::new(4, 1),
        rcas_pl: Handle::new(4, 1),
        rcas_pipeline: Handle::new(4, 1),
        params_buffer: Handle::new(2, 1),
    };
    Fsr3Pass::emit_setup(fsr_h, &mut commands, &mut bytes);

    let mk =
        |cmds: &mut Vec<Command>, id: u32, size: [u32; 2], format: Format, usage: TextureUsage| {
            let t = Handle::new(id, 1);
            let v = Handle::new(id, 1);
            cmds.push(Command::CreateTexture(
                t,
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
            cmds.push(Command::CreateTextureView(v, t));
            (t, v)
        };
    let rw = TextureUsage::TEXTURE_BINDING
        | TextureUsage::STORAGE_BINDING
        | TextureUsage::COPY_DST
        | TextureUsage::COPY_SRC;
    let (color1_t, color1_v) = mk(&mut commands, 10, rsize, Format::Rgba16Float, rw);
    let (color2_t, color2_v) = mk(&mut commands, 23, rsize, Format::Rgba16Float, rw);
    let (_depth_t, depth_v) = mk(
        &mut commands,
        11,
        rsize,
        Format::Depth32Float,
        TextureUsage::RENDER_ATTACHMENT | TextureUsage::TEXTURE_BINDING,
    );
    let (mv_t, mv_v) = mk(&mut commands, 12, rsize, Format::Rgba16Float, rw);
    let (react_t, react_v) = mk(
        &mut commands,
        13,
        rsize,
        Format::R8Unorm,
        TextureUsage::TEXTURE_BINDING | TextureUsage::COPY_DST,
    );
    let (pd_a_t, pd_a_v) = mk(&mut commands, 14, rsize, Format::R32Float, rw);
    let (_pd_b_t, pd_b_v) = mk(&mut commands, 15, rsize, Format::R32Float, rw);
    let (_dmv_t, dmv_v) = mk(&mut commands, 16, rsize, Format::Rgba16Float, rw);
    let (hist_a_t, hist_a_v) = mk(&mut commands, 17, dsize, Format::Rgba16Float, rw);
    let (taau_out_t, taau_out_v) = mk(&mut commands, 18, dsize, Format::Rgba16Float, rw);
    let (_fsr_acc_t, fsr_acc_v) = mk(&mut commands, 19, dsize, Format::Rgba16Float, rw);
    let (fsr_out_t, fsr_out_v) = mk(&mut commands, 20, dsize, Format::Rgba16Float, rw);
    let (taau_out2_t, taau_out2_v) = mk(&mut commands, 21, dsize, Format::Rgba16Float, rw);
    let (fsr_out2_t, fsr_out2_v) = mk(&mut commands, 22, dsize, Format::Rgba16Float, rw);

    commands.push(Command::BeginRenderPass(PassDesc {
        colors: Vec::new(),
        depth: Some(DepthAttachment {
            view: depth_v,
            load: DepthLoad::Clear(Scalar::new(0.5)),
            store: Store::Store,
        }),
        reads: Vec::new(),
        pass: 1,
    }));
    commands.push(Command::EndRenderPass);

    // Frame 1 color [0.6, 0.4, 0.2], Frame 2 color [0.5, 0.45, 0.3] (subtle shift that stays
    // inside temporal variance clamp so Frame 2 blends history instead of resetting).
    let r_color1 = push_bytes(&mut bytes, &encode_rgba16f(&vec![[0.6, 0.4, 0.2, 1.0]; 64]));
    let r_color2 = push_bytes(
        &mut bytes,
        &encode_rgba16f(&vec![[0.5, 0.45, 0.3, 1.0]; 64]),
    );
    let r_zero_r = push_bytes(&mut bytes, &encode_rgba16f(&vec![[0.0; 4]; 64]));
    let r_react = push_bytes(&mut bytes, &[0u8; 64]);
    let r_pd = push_bytes(&mut bytes, &[0u8; 64 * 4]);
    let r_hist = push_bytes(&mut bytes, &encode_rgba16f(&vec![[0.0; 4]; 256]));
    let rr = Rect {
        x: 0,
        y: 0,
        width: rsize[0],
        height: rsize[1],
    };
    let dr = Rect {
        x: 0,
        y: 0,
        width: dsize[0],
        height: dsize[1],
    };
    commands.push(Command::WriteTexture(
        color1_t,
        rr.clone(),
        r_color1,
        rsize[0] * 8,
        0,
    ));
    commands.push(Command::WriteTexture(
        color2_t,
        rr.clone(),
        r_color2,
        rsize[0] * 8,
        0,
    ));
    commands.push(Command::WriteTexture(
        mv_t,
        rr.clone(),
        r_zero_r,
        rsize[0] * 8,
        0,
    ));
    commands.push(Command::WriteTexture(
        react_t,
        rr.clone(),
        r_react,
        rsize[0],
        0,
    ));
    commands.push(Command::WriteTexture(pd_a_t, rr, r_pd, rsize[0] * 4, 0));
    commands.push(Command::WriteTexture(hist_a_t, dr, r_hist, dsize[0] * 8, 0));

    fn run_backend(
        backend: &mut dyn UpscalerBackend,
        dispatch: &UpscaleDispatch,
        commands: &mut Vec<Command>,
        bytes: &mut Vec<u8>,
    ) {
        let before = bytes.len();
        backend.encode_frame(dispatch, commands, bytes).unwrap();
        assert!(
            bytes.len() > before,
            "encode_frame must upload uniform parameters into frame arena"
        );
    }

    // Frame 1 + Frame 2 via dyn UpscalerBackend::encode_frame (zero separate write_params).
    let mut taau = TaauPass::new(taau_h, Handle::new(50, 1));
    run_backend(
        &mut taau,
        &UpscaleDispatch {
            render_size: rsize,
            display_size: dsize,
            jitter_px: [0.0, 0.0],
            pre_exposure: 1.0,
            reset: true,
            color: color1_v,
            depth: depth_v,
            motion: mv_v,
            reactive: react_v,
            history_in: hist_a_v,
            output: taau_out_v,
            pass_id: 10,
        },
        &mut commands,
        &mut bytes,
    );
    taau.set_frame_bind_group(Handle::new(51, 1));
    run_backend(
        &mut taau,
        &UpscaleDispatch {
            render_size: rsize,
            display_size: dsize,
            jitter_px: [0.0, 0.0],
            pre_exposure: 1.0,
            reset: false,
            color: color2_v,
            depth: depth_v,
            motion: mv_v,
            reactive: react_v,
            history_in: taau_out_v,
            output: taau_out2_v,
            pass_id: 11,
        },
        &mut commands,
        &mut bytes,
    );

    let mut fsr3 = Fsr3Pass::new(
        fsr_h,
        Handle::new(60, 1),
        Handle::new(61, 1),
        Handle::new(62, 1),
        pd_a_v,
        dmv_v,
        pd_b_v,
        fsr_acc_v,
    );
    run_backend(
        &mut fsr3,
        &UpscaleDispatch {
            render_size: rsize,
            display_size: dsize,
            jitter_px: [0.0, 0.0],
            pre_exposure: 1.0,
            reset: true,
            color: color1_v,
            depth: depth_v,
            motion: mv_v,
            reactive: react_v,
            history_in: hist_a_v,
            output: fsr_out_v,
            pass_id: 20,
        },
        &mut commands,
        &mut bytes,
    );
    fsr3.set_internal_views(pd_b_v, pd_a_v, hist_a_v);
    fsr3.set_frame_bind_groups(Handle::new(63, 1), Handle::new(64, 1), Handle::new(65, 1));
    run_backend(
        &mut fsr3,
        &UpscaleDispatch {
            render_size: rsize,
            display_size: dsize,
            jitter_px: [0.0, 0.0],
            pre_exposure: 1.0,
            reset: false,
            color: color2_v,
            depth: depth_v,
            motion: mv_v,
            reactive: react_v,
            history_in: fsr_acc_v,
            output: fsr_out2_v,
            pass_id: 30,
        },
        &mut commands,
        &mut bytes,
    );

    for (tex, id) in [
        (taau_out_t, 1u64),
        (taau_out2_t, 2),
        (fsr_out_t, 3),
        (fsr_out2_t, 4),
    ] {
        commands.push(Command::ReadTexture {
            texture: tex,
            into: id,
        });
    }
    let got = submit_and_read(&mut gpu, 1, &Frame { commands, bytes }, 4);
    let taau_f1 = decode_rgba16f(&got[0].1)[8 * 16 + 8];
    let taau_f2 = decode_rgba16f(&got[1].1)[8 * 16 + 8];
    let fsr_f1 = decode_rgba16f(&got[2].1)[8 * 16 + 8];
    let fsr_f2 = decode_rgba16f(&got[3].1)[8 * 16 + 8];

    // Frame 1 (reset=true) matches Frame 1 color [0.6, 0.4, 0.2].
    for (name, px) in [("TAAU-f1", taau_f1), ("FSR3-f1", fsr_f1)] {
        assert!(
            (px[0] - 0.6).abs() < 0.03 && (px[1] - 0.4).abs() < 0.03 && (px[2] - 0.2).abs() < 0.03,
            "{name} mismatch: {px:?}"
        );
    }
    // Frame 2 (reset=false) receives Frame 2 color [0.5, 0.45, 0.3], proving Frame-2 uniforms uploaded.
    for (name, f1, f2) in [("TAAU", taau_f1, taau_f2), ("FSR3", fsr_f1, fsr_f2)] {
        assert!(
            f2[0] < f1[0] - 0.02 && f2[2] > f1[2] + 0.02 && f2[0].is_finite(),
            "{name} Frame 2 did not reflect updated Frame-2 input/uniforms: f1={f1:?}, f2={f2:?}"
        );
    }
}

#[test]
fn taau_write_params_default_encode_frame_and_error_atomicity() {
    let taau_h = TaauPipelineHandles {
        shader: Handle::new(1, 1),
        bind_group_layout: Handle::new(1, 1),
        pipeline_layout: Handle::new(1, 1),
        pipeline: Handle::new(1, 1),
        params_buffer: Handle::new(1, 1),
    };
    let mut taau = TaauPass::new(taau_h, Handle::new(5, 1));
    let mut cmds = Vec::new();
    let mut bytes = Vec::new();

    // TaauPass::write_params happy path emits exactly one WriteBuffer of TaauParams::BYTE_SIZE.
    let ok_params = TaauParams::new([8, 8], [16, 16], [0.0, 0.0], 1.0, true);
    taau.write_params(&ok_params, &mut cmds, &mut bytes)
        .unwrap();
    assert_eq!(cmds.len(), 1);
    assert_eq!(bytes.len(), TaauParams::BYTE_SIZE as usize);
    cmds.clear();
    bytes.clear();

    // Error atomicity: invalid params/dispatch emit zero commands and zero bytes across
    // TaauPass::{write_params, encode, encode_frame} and Fsr3Pass::encode_frame.
    let bad_params = TaauParams::new([0, 8], [16, 16], [0.0, 0.0], 1.0, true);
    assert_eq!(
        taau.write_params(&bad_params, &mut cmds, &mut bytes),
        Err(UpscaleError::ZeroDimension([0, 8]))
    );
    let bad_dispatch = UpscaleDispatch {
        render_size: [16, 16],
        display_size: [8, 8],
        jitter_px: [0.0, 0.0],
        pre_exposure: 1.0,
        reset: true,
        color: Handle::new(1, 1),
        depth: Handle::new(2, 1),
        motion: Handle::new(3, 1),
        reactive: Handle::new(4, 1),
        history_in: Handle::new(5, 1),
        output: Handle::new(6, 1),
        pass_id: 1,
    };
    assert!(matches!(
        taau.encode(&bad_dispatch, &mut cmds),
        Err(UpscaleError::RenderExceedsDisplay { .. })
    ));
    assert!(matches!(
        taau.encode_frame(&bad_dispatch, &mut cmds, &mut bytes),
        Err(UpscaleError::RenderExceedsDisplay { .. })
    ));
    let fsr_h = Fsr3PipelineHandles {
        prepare_shader: Handle::new(2, 1),
        prepare_bgl: Handle::new(2, 1),
        prepare_pl: Handle::new(2, 1),
        prepare_pipeline: Handle::new(2, 1),
        accumulate_shader: Handle::new(3, 1),
        accumulate_bgl: Handle::new(3, 1),
        accumulate_pl: Handle::new(3, 1),
        accumulate_pipeline: Handle::new(3, 1),
        rcas_shader: Handle::new(4, 1),
        rcas_bgl: Handle::new(4, 1),
        rcas_pl: Handle::new(4, 1),
        rcas_pipeline: Handle::new(4, 1),
        params_buffer: Handle::new(2, 1),
    };
    let mut fsr3 = Fsr3Pass::new(
        fsr_h,
        Handle::new(10, 1),
        Handle::new(11, 1),
        Handle::new(12, 1),
        Handle::new(1, 1),
        Handle::new(2, 1),
        Handle::new(3, 1),
        Handle::new(4, 1),
    );
    assert!(matches!(
        fsr3.encode_frame(&bad_dispatch, &mut cmds, &mut bytes),
        Err(UpscaleError::RenderExceedsDisplay { .. })
    ));
    assert!(
        cmds.is_empty() && bytes.is_empty(),
        "failed calls must emit zero commands and zero bytes"
    );

    // Default UpscalerBackend::encode_frame delegates to encode() without touching bytes.
    struct MockNativeAdapter {
        calls: u32,
        fail: bool,
    }
    impl UpscalerBackend for MockNativeAdapter {
        fn kind(&self) -> MotionBackend {
            MotionBackend::MetalFxTemporal
        }
        fn encode(
            &mut self,
            _dispatch: &UpscaleDispatch,
            commands: &mut Vec<Command>,
        ) -> Result<(), UpscaleError> {
            self.calls += 1;
            if self.fail {
                return Err(UpscaleError::NonFiniteInput);
            }
            commands.push(Command::CreateBindGroupLayout(
                Handle::new(99, 1),
                Vec::new(),
            ));
            Ok(())
        }
    }
    let mut mock = MockNativeAdapter {
        calls: 0,
        fail: false,
    };
    mock.encode_frame(&bad_dispatch, &mut cmds, &mut bytes)
        .unwrap();
    assert_eq!(mock.calls, 1);
    assert_eq!(cmds.len(), 1);
    assert!(
        bytes.is_empty(),
        "default encode_frame must not touch bytes"
    );
    mock.fail = true;
    assert_eq!(
        mock.encode_frame(&bad_dispatch, &mut cmds, &mut bytes),
        Err(UpscaleError::NonFiniteInput)
    );
    assert_eq!(mock.calls, 2);
}
