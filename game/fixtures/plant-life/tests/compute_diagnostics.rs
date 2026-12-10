//! Opt-in baked compute diagnostics parity, hardware measurement, and falsifiable W1
//! determinism isolation tests for Plant Life (LLP 1232.002 D6).
#![cfg(any(target_os = "linux", target_os = "macos"))]
#![forbid(unsafe_code)]

mod support;

use exact_game_bake::{
    bake_spec, verify_bundle, BakeSpec, ComputeShaderDecl, ProbeStep, RenderShaderDecl,
    RendererKind, TargetKind,
};
use exact_game_host::ViewFacts;
use exact_game_plant_life::contract_hud::{contract_producers, hosted_with_bundle_for};
use exact_game_plant_life::diagnostics::{
    decode_histogram, histogram_frame, histogram_selection, HISTOGRAM_BINS, HISTOGRAM_SHADER,
};
use exact_game_plant_life::indirect_ambient::{
    ambient_cull_selection, ambient_mote_selection, ambient_mote_vertex_layout, AMBIENT_MOTE_WGSL,
    CULL_AMBIENT_WGSL,
};
use exact_game_plant_life::{Args, Command as PlantCommand, SEED};
use exact_game_render_core::ShaderKeys;
use exact_gpu_device::{Capabilities, Device, Frame, ReplyBody, SubmissionId};
use std::time::{Duration, Instant};
use support::Garden;

const PROBES: &[ProbeStep] = &[
    ProbeStep {
        frame: 1,
        post: "act",
    },
    ProbeStep {
        frame: 2,
        post: "water",
    },
];

fn opt_in_spec() -> BakeSpec {
    BakeSpec {
        name: "plant-life-diagnostics",
        renderer: RendererKind::ForPost,
        producers: contract_producers,
        make_world: |caps, eager| hosted_with_bundle_for(Args::default(), None, caps, eager),
        view: ViewFacts {
            points: [390.0, 844.0],
            scale: 2.0,
            safe: [0.0; 4],
        },
        frames: 4,
        period_ns: 16_666_667,
        probes: PROBES,
        compute_shaders: Some(|_| {
            let hist = histogram_selection();
            let cull = ambient_cull_selection();
            vec![
                ComputeShaderDecl {
                    name: hist.name,
                    words: hist.words,
                    wgsl: HISTOGRAM_SHADER.into(),
                },
                ComputeShaderDecl {
                    name: cull.name,
                    words: cull.words,
                    wgsl: CULL_AMBIENT_WGSL.into(),
                },
            ]
        }),
        render_shaders: Some(|_| {
            let mote = ambient_mote_selection();
            vec![RenderShaderDecl {
                name: mote.name,
                words: mote.words,
                wgsl: AMBIENT_MOTE_WGSL.into(),
                layouts: vec![vec![ambient_mote_vertex_layout()]],
            }]
        }),
    }
}

fn synthetic_garden_picture(width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity((width * height * 4) as usize);
    for y in 0..height {
        for x in 0..width {
            let r = ((x * 255) / width.max(1)) as u8;
            let g = ((y * 255) / height.max(1)) as u8;
            let b = (((x + y) * 127) / (width + height).max(1)) as u8;
            out.extend_from_slice(&[r, g, b, 255]);
        }
    }
    out
}

fn reference_histogram(rgba: &[u8]) -> [u32; HISTOGRAM_BINS] {
    let mut bins = [0u32; HISTOGRAM_BINS];
    for px in rgba.chunks_exact(4) {
        let luma8 = (u32::from(px[0]) * 54 + u32::from(px[1]) * 183 + u32::from(px[2]) * 19) >> 8;
        let bin = (luma8 >> 4).min((HISTOGRAM_BINS - 1) as u32) as usize;
        bins[bin] += 1;
    }
    bins
}

fn run_frame_readback<D: Device>(
    dev: &mut D,
    frame: &Frame,
    expect_pass_time: bool,
) -> (Vec<u8>, Option<u64>) {
    dev.submit(SubmissionId(1), frame);
    let mut readback = None;
    let mut pass_nanos = None;
    let deadline = Instant::now() + Duration::from_secs(10);
    while readback.is_none() || (expect_pass_time && pass_nanos.is_none()) {
        for reply in dev.poll() {
            match reply.body {
                ReplyBody::BufferReadback { id, bytes } => {
                    assert_eq!(id, 1);
                    readback = Some(bytes);
                }
                ReplyBody::PassTime { pass: 101, nanos } => {
                    pass_nanos = Some(nanos.unwrap_or(0));
                }
                ReplyBody::Refused(r) => panic!("frame refused: {r:?}"),
                ReplyBody::Fault { reason, .. } => panic!("frame faulted: {reason}"),
                _ => {}
            }
        }
        if readback.is_none() || (expect_pass_time && pass_nanos.is_none()) {
            assert!(Instant::now() < deadline, "timed out waiting for readback");
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    (readback.unwrap(), pass_nanos)
}

#[test]
fn plant_life_opt_in_compute_histogram_bakes_verifies_and_matches_hardware() {
    let spec = opt_in_spec();
    let expected_key =
        if cfg!(target_os = "linux") || exact_game_bake::open_pinned_spirv_validator().is_ok() {
            let vk_report =
                bake_spec(&spec, TargetKind::Vulkan).expect("opt-in compute Vulkan bake succeeds");
            let vk_verified = verify_bundle(&spec, &vk_report.bundle, TargetKind::Vulkan)
                .expect("Vulkan bundle verifies");
            assert_eq!(vk_verified.bundle_sha256, vk_report.bundle_sha256);
            let (vk_keys, _) = ShaderKeys::decode(&vk_report.bundle).expect("decode EXGSKEY1");
            vk_keys
                .0
                .get(&histogram_selection())
                .expect("opt-in compute selection registered in EXGSKEY1")
                .key
        } else {
            let captured = exact_game_bake::capture_shaders(&spec, TargetKind::MetalMacOs)
                .expect("capture opt-in compute selection");
            captured
                .table
                .0
                .get(&histogram_selection())
                .expect("opt-in compute selection registered in EXGSKEY1")
                .key
        };
    assert_eq!(
        expected_key,
        exact_gpu_manifest::shader_text_key(HISTOGRAM_SHADER)
    );

    let (w, h) = (128u32, 128u32);
    let pixels = synthetic_garden_picture(w, h);
    let cpu_bins = reference_histogram(&pixels);
    assert_eq!(cpu_bins.iter().sum::<u32>(), w * h);

    // Reference wgpu execution from WGSL source.
    let mut wgpu_dev = pollster::block_on(exact_gpu_wgpu::WgpuDevice::new(Capabilities::default()))
        .expect("headless wgpu device");
    let wgpu_frame = histogram_frame(1, w, h, &pixels, None, 101, 1);
    let (wgpu_bytes, _) = run_frame_readback(&mut wgpu_dev, &wgpu_frame, false);
    let wgpu_bins = decode_histogram(&wgpu_bytes).expect("decode wgpu histogram");
    assert_eq!(
        wgpu_bins, cpu_bins,
        "wgpu histogram must match exact CPU reference"
    );

    // Live macOS Metal baked compute execution + hardware latency & timestamp reading.
    #[cfg(target_os = "macos")]
    {
        use exact_gpu_bake::{bake_game, GameShaderLedger, GameTarget, ShaderRequest};
        use exact_gpu_manifest::{sha256, MetalMathMode, MetalTarget};
        let empty_layouts: &[exact_gpu_device::VertexLayout] = &[];
        let ledger: GameShaderLedger<'_> = [(
            "plant-life-histogram",
            vec![ShaderRequest {
                source_sha256: sha256(HISTOGRAM_SHADER.as_bytes()),
                wgsl: HISTOGRAM_SHADER,
                vertices: empty_layouts,
            }],
        )]
        .into();
        let metal_manifest = bake_game(
            &ledger,
            "plant-life-histogram",
            &GameTarget::Metal(MetalTarget::MacOs, MetalMathMode::DefaultFast),
        )
        .expect("opt-in compute Metal bake succeeds");
        let variants = exact_gpu_manifest::decode_metal_manifest(&metal_manifest)
            .expect("decode Metal manifest");
        let mut metal_dev = exact_gpu_metal::MetalDevice::new(Capabilities::TIMESTAMP_QUERIES)
            .expect("headless Metal device");
        metal_dev
            .register_shaders(variants)
            .expect("register Metal baked bundle");
        let has_ts = metal_dev
            .capabilities()
            .contains(Capabilities::TIMESTAMP_QUERIES);
        let metal_frame = histogram_frame(1, w, h, &pixels, Some(expected_key), 101, 1);
        let start = Instant::now();
        let (metal_bytes, gpu_nanos) = run_frame_readback(&mut metal_dev, &metal_frame, has_ts);
        let wall_us = start.elapsed().as_micros();
        let metal_bins = decode_histogram(&metal_bytes).expect("decode Metal histogram");
        assert_eq!(
            metal_bins, wgpu_bins,
            "baked Metal compute histogram must match wgpu bit-for-bit"
        );
        println!(
            "plant-life baked Metal compute histogram (128x128): wall={wall_us}us gpu_nanos={gpu_nanos:?} bins={metal_bins:?}"
        );
    }
}

/// Drives one Plant Life session alongside a compute `ReadBuffer` diagnostic payload.
///
/// Lawful hosts (`inject_readback_into_sim = false`) consume `ReadBuffer` strictly for
/// render/diagnostics telemetry. A mutated host (`inject_readback_into_sim = true`) feeds
/// backend-varying `ReadBuffer` bytes back into `Sim`, which must fail cross-backend replay.
fn run_session_with_readback(
    readback_bytes: &[u8],
    inject_readback_into_sim: bool,
) -> (u64, Vec<u8>) {
    let mut g = Garden::new(SEED);
    g.send(PlantCommand::Act);
    g.step(20);
    g.send(PlantCommand::Water);
    g.step(20);

    // Diagnostics side-channel consumes ReadBuffer without touching Sim.
    let bins = decode_histogram(readback_bytes).expect("valid diagnostic readback");
    let _mean_bin: u32 = bins
        .iter()
        .enumerate()
        .map(|(i, &c)| (i as u32) * c)
        .sum::<u32>()
        / bins.iter().sum::<u32>().max(1);

    // Seeded violation: feed backend-varying readback byte back into simulation commands.
    if inject_readback_into_sim && (readback_bytes[0] & 1) != 0 {
        g.send(PlantCommand::Buy(0));
    }

    g.step(20);
    (g.sim.hash(), g.sim.save())
}

#[test]
fn compute_readback_isolation_preserves_sim_hash_and_seeded_injection_fails_replay() {
    let pixels = synthetic_garden_picture(32, 32);
    let mut wgpu_dev = pollster::block_on(exact_gpu_wgpu::WgpuDevice::new(Capabilities::default()))
        .expect("headless wgpu device");
    let frame = histogram_frame(1, 32, 32, &pixels, None, 101, 1);
    let (readback_a, _) = run_frame_readback(&mut wgpu_dev, &frame, false);

    // Simulate a 1-LSB cross-backend variance in a non-bit-exact float diagnostic ReadBuffer.
    let mut readback_b = readback_a.clone();
    readback_b[0] ^= 1;
    assert_ne!(readback_a, readback_b);

    // Lawful render-only path: ReadBuffer never enters Sim::tick or saved state.
    let (hash_a, save_a) = run_session_with_readback(&readback_a, false);
    let (hash_b, save_b) = run_session_with_readback(&readback_b, false);
    assert_eq!(
        hash_a, hash_b,
        "lawful render-only compute ReadBuffer must preserve bit-identical Sim::hash"
    );
    assert_eq!(
        save_a, save_b,
        "lawful render-only compute ReadBuffer must preserve byte-identical saves"
    );

    // Falsifiable W1 seed: injecting backend-varying ReadBuffer bytes into Sim fails replay.
    let (mutated_hash_a, mutated_save_a) = run_session_with_readback(&readback_a, true);
    let (mutated_hash_b, mutated_save_b) = run_session_with_readback(&readback_b, true);
    assert_ne!(
        mutated_hash_a, mutated_hash_b,
        "seeded ReadBuffer-into-Sim injection must diverge Sim::hash across backends"
    );
    assert_ne!(
        mutated_save_a, mutated_save_b,
        "seeded ReadBuffer-into-Sim injection must diverge saved state across backends"
    );
}
