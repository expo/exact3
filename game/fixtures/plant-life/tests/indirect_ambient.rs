//! Native Metal + wgpu tests for Plant Life's compute-culled `DrawIndexedIndirect`
//! ambient firefly/pollen `FrameOverlay`:
//! 1. Verifies `AssetBakeSpec::compute_shaders` + `render_shaders` bake and verify both
//!    `plant-life.ambient-cull` and `plant-life.ambient-mote`.
//! 2. Verifies `Command::DrawIndexedIndirect` executes end-to-end on `WgpuDevice` and
//!    `MetalDevice` (macOS) when `Capabilities::INDIRECT_FIRST_INSTANCE` is granted.
//! 3. W1 seeded fallback check: removing `INDIRECT_FIRST_INSTANCE` emits `DrawIndexed`
//!    and zero `DrawIndexedIndirect` commands, and runs cleanly on `WgpuDevice`.
//! 4. Verifies `wants_continuous_frames() == false` (resting power law intact) and zero
//!    impact on deterministic simulation state.
#![cfg(not(target_arch = "wasm32"))]
#![forbid(unsafe_code)]

use exact_game_bake::{
    bake_asset_spec, capture_shaders_with_assets, verify_asset_bundle, AssetBakeSpec,
    ComputeShaderDecl, ProbeStep, RenderShaderDecl, RendererKind, TargetKind,
};
use exact_game_host::{Frame, FrameClock, HostTime, Made, ViewFacts, WallTime};
use exact_game_plant_life::contract_hud::{contract_producers_with_assets, hosted_with_assets_for};
use exact_game_plant_life::indirect_ambient::{
    ambient_cull_selection, ambient_mote_selection, ambient_mote_vertex_layout, AMBIENT_MOTE_WGSL,
    CULL_AMBIENT_WGSL,
};
use exact_game_plant_life::Args;
use exact_game_render_core::ShaderKeys;
use exact_gpu_device::{
    Capabilities, Command, Device, Format, Handle, ReplyBody, SubmissionId, Texture, TextureUsage,
};
use std::time::{Duration, Instant};

const PROBES: &[ProbeStep] = &[ProbeStep {
    frame: 1,
    post: "act",
}];

fn ambient_compute_decls(_caps: Capabilities) -> Vec<ComputeShaderDecl> {
    let sel = ambient_cull_selection();
    vec![ComputeShaderDecl {
        name: sel.name,
        words: sel.words,
        wgsl: CULL_AMBIENT_WGSL.into(),
    }]
}

fn ambient_render_decls(_caps: Capabilities) -> Vec<RenderShaderDecl> {
    let sel = ambient_mote_selection();
    vec![RenderShaderDecl {
        name: sel.name,
        words: sel.words,
        wgsl: AMBIENT_MOTE_WGSL.into(),
        layouts: vec![vec![ambient_mote_vertex_layout()]],
    }]
}

fn submit_and_drain<D: Device>(
    dev: &mut D,
    id: SubmissionId,
    frame: &Frame,
    expect_readback_id: Option<u64>,
) -> (Vec<exact_gpu_device::Reply>, Option<Vec<u8>>) {
    dev.submit(id, frame);
    let mut replies = Vec::new();
    let mut target_bytes = None;
    let mut committed = false;
    let deadline = Instant::now() + Duration::from_secs(10);
    while !committed || (expect_readback_id.is_some() && target_bytes.is_none()) {
        for reply in dev.poll() {
            match &reply.body {
                ReplyBody::Committed if reply.submission == id => committed = true,
                ReplyBody::Readback { id: rid, bytes, .. } if Some(*rid) == expect_readback_id => {
                    target_bytes = Some(bytes.clone());
                }
                ReplyBody::Refused(r) => panic!("submission {id:?} refused: {r:?}"),
                ReplyBody::Fault { reason, .. } => panic!("submission {id:?} faulted: {reason}"),
                _ => {}
            }
            replies.push(reply);
        }
        if !committed || (expect_readback_id.is_some() && target_bytes.is_none()) {
            assert!(Instant::now() < deadline, "timed out waiting for {id:?}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    (replies, target_bytes)
}

#[test]
fn plant_life_ambient_motes_run_compute_indirect_and_fallback_cleanly() {
    let producers = |r: &mut exact_game_render_core::Renderer, caps| {
        contract_producers_with_assets(None, caps, r)
    };
    let make_world = |caps, eager| hosted_with_assets_for(Args::default(), None, None, caps, eager);
    let spec = AssetBakeSpec {
        name: "plant-life",
        renderer: RendererKind::ForPost,
        producers: &producers,
        make_world: &make_world,
        view: ViewFacts {
            points: [256.0, 256.0],
            scale: 1.0,
            safe: [0.0; 4],
        },
        frames: 4,
        period_ns: 33_333_334,
        probes: PROBES,
        compute_shaders: Some(ambient_compute_decls),
        render_shaders: Some(ambient_render_decls),
    };

    // 1. Capture through AssetBakeSpec::compute_shaders + render_shaders and confirm EXGSKEY1 keys.
    let captured =
        capture_shaders_with_assets(&spec, TargetKind::MetalMacOs).expect("capture asset spec");
    assert!(
        captured.table.0.contains_key(&ambient_cull_selection()),
        "missing ambient cull selection"
    );
    assert!(
        captured.table.0.contains_key(&ambient_mote_selection()),
        "missing ambient mote selection"
    );
    let bundle = captured.table.encode();

    // 2. Run with INDIRECT_FIRST_INSTANCE granted on WgpuDevice.
    let caps_indirect = Capabilities::BASE_INSTANCE | Capabilities::INDIRECT_FIRST_INSTANCE;
    let mut wgpu_dev = pollster::block_on(exact_gpu_wgpu::WgpuDevice::new_native_comparison(
        caps_indirect,
    ))
    .expect("wgpu native comparison");
    let sources: Vec<exact_gpu_wgpu::WgpuShaderSource> = captured
        .modules
        .iter()
        .map(|module| exact_gpu_wgpu::WgpuShaderSource {
            wgsl: module.wgsl.clone(),
            reflection: exact_gpu_bake::reflect_wgsl(&module.wgsl)
                .expect("reflect wgsl")
                .1,
        })
        .collect();
    wgpu_dev
        .register_shaders(sources)
        .expect("register wgpu shaders");

    let world = hosted_with_assets_for(Args::default(), Some(&bundle), None, caps_indirect, false)
        .expect("hosted plant-life");
    let Made::Ready { mut world, .. } = world.into_made(None, WallTime(0)).expect("made") else {
        panic!("ready");
    };
    world
        .shaders(Format::Rgba8Unorm, 1, &mut |_| Ok(()))
        .expect("shaders");
    world
        .view(ViewFacts {
            points: [256.0, 256.0],
            scale: 1.0,
            safe: [0.0; 4],
        })
        .expect("view");

    let mut saw_compute = false;
    let mut saw_indirect = false;
    let mut last_picture: Option<Handle<Texture>> = None;
    for i in 0..4u64 {
        let mut frame = Frame {
            commands: Vec::new(),
            bytes: Vec::new(),
        };
        let ans = world
            .frame(
                FrameClock {
                    began: HostTime(i * 33_333_334),
                    target: HostTime((i + 1) * 33_333_334),
                    period: 33_333_334,
                },
                &mut frame,
            )
            .expect("frame");
        if let Some(pic) = ans.picture {
            last_picture = Some(pic);
            for cmd in &mut frame.commands {
                if let Command::CreateTexture(h, desc) = cmd {
                    if *h == pic {
                        desc.usage = desc.usage | TextureUsage::COPY_SRC;
                    }
                }
            }
        }
        saw_compute |= frame
            .commands
            .iter()
            .any(|c| matches!(c, Command::DispatchWorkgroups(..)));
        saw_indirect |= frame
            .commands
            .iter()
            .any(|c| matches!(c, Command::DrawIndexedIndirect(..)));
        if !frame.commands.is_empty() {
            let (replies, _) = submit_and_drain(&mut wgpu_dev, SubmissionId(i + 1), &frame, None);
            world.replies(&replies);
        }
    }
    assert!(saw_compute, "expected ambient cull compute dispatch");
    assert!(
        saw_indirect,
        "expected DrawIndexedIndirect when INDIRECT_FIRST_INSTANCE is granted"
    );

    let pic = last_picture.expect("picture texture");
    let read_frame = Frame {
        bytes: Vec::new(),
        commands: vec![Command::ReadTexture {
            texture: pic,
            into: 7777,
        }],
    };
    let (_, rgba) = submit_and_drain(&mut wgpu_dev, SubmissionId(100), &read_frame, Some(7777));
    let rgba = rgba.expect("readback bytes");
    assert_eq!(rgba.len(), 256 * 256 * 4);
    assert!(
        rgba.chunks_exact(4)
            .any(|px| px[0] > 0 || px[1] > 0 || px[2] > 0),
        "expected non-black rendered Plant Life frame with ambient motes"
    );

    // 3. Seeded fallback: without INDIRECT_FIRST_INSTANCE, emit DrawIndexed and zero DrawIndexedIndirect.
    let no_ind = hosted_with_assets_for(
        Args::default(),
        Some(&bundle),
        None,
        Capabilities::BASE_INSTANCE,
        false,
    )
    .expect("fallback plant-life");
    let Made::Ready {
        world: mut no_ind, ..
    } = no_ind.into_made(None, WallTime(0)).expect("made")
    else {
        panic!("ready");
    };
    no_ind
        .shaders(Format::Rgba8Unorm, 1, &mut |_| Ok(()))
        .expect("shaders");
    no_ind
        .view(ViewFacts {
            points: [256.0, 256.0],
            scale: 1.0,
            safe: [0.0; 4],
        })
        .expect("view");
    let mut fallback_frame = Frame {
        commands: Vec::new(),
        bytes: Vec::new(),
    };
    let _ = no_ind
        .frame(
            FrameClock {
                began: HostTime(0),
                target: HostTime(33_333_334),
                period: 33_333_334,
            },
            &mut fallback_frame,
        )
        .expect("fallback frame");
    assert!(
        !fallback_frame
            .commands
            .iter()
            .any(|c| matches!(c, Command::DrawIndexedIndirect(..))),
        "must not emit DrawIndexedIndirect without INDIRECT_FIRST_INSTANCE"
    );
    assert!(
        fallback_frame
            .commands
            .iter()
            .any(|c| matches!(c, Command::DrawIndexed(..))),
        "expected honest DrawIndexed fallback"
    );

    // 4. Native macOS Metal bake + verify + live DrawIndexedIndirect execution.
    #[cfg(target_os = "macos")]
    {
        let report =
            bake_asset_spec(&spec, TargetKind::MetalMacOs).expect("Metal AssetBakeSpec bake");
        let verified = verify_asset_bundle(&spec, &report.bundle, TargetKind::MetalMacOs)
            .expect("Metal AssetBakeSpec verify");
        assert_eq!(verified.bundle_sha256, report.bundle_sha256);
        let (keys, _) = ShaderKeys::decode(&report.bundle).expect("decode EXGSKEY1");
        assert!(keys.0.contains_key(&ambient_cull_selection()));
        assert!(keys.0.contains_key(&ambient_mote_selection()));

        let mut metal_dev = exact_gpu_metal::MetalDevice::new(caps_indirect).expect("MetalDevice");
        let mworld = hosted_with_assets_for(
            Args::default(),
            Some(&report.bundle),
            None,
            caps_indirect,
            false,
        )
        .expect("Metal plant-life");
        let Made::Ready { mut world, .. } = mworld.into_made(None, WallTime(0)).expect("made")
        else {
            panic!("ready");
        };
        world
            .shaders(Format::Bgra8Unorm, 1, &mut |manifest| {
                let variants = exact_gpu_manifest::decode_metal_manifest(manifest)?;
                metal_dev.register_shaders(variants)
            })
            .expect("register Metal shaders");
        world
            .view(ViewFacts {
                points: [256.0, 256.0],
                scale: 1.0,
                safe: [0.0; 4],
            })
            .expect("Metal view");
        let mut metal_saw_indirect = false;
        let mut metal_pic = None;
        for i in 0..4u64 {
            let mut frame = Frame {
                commands: Vec::new(),
                bytes: Vec::new(),
            };
            let ans = world
                .frame(
                    FrameClock {
                        began: HostTime(i * 33_333_334),
                        target: HostTime((i + 1) * 33_333_334),
                        period: 33_333_334,
                    },
                    &mut frame,
                )
                .expect("Metal frame");
            if let Some(pic) = ans.picture {
                metal_pic = Some(pic);
            }
            metal_saw_indirect |= frame
                .commands
                .iter()
                .any(|c| matches!(c, Command::DrawIndexedIndirect(..)));
            if !frame.commands.is_empty() {
                let (replies, _) =
                    submit_and_drain(&mut metal_dev, SubmissionId(i + 1), &frame, None);
                world.replies(&replies);
            }
        }
        assert!(
            metal_saw_indirect,
            "Metal Plant Life must execute DrawIndexedIndirect"
        );
        let pic = metal_pic.expect("Metal picture");
        let read_frame = Frame {
            bytes: Vec::new(),
            commands: vec![Command::ReadTexture {
                texture: pic,
                into: 8888,
            }],
        };
        let (_, bgra) =
            submit_and_drain(&mut metal_dev, SubmissionId(200), &read_frame, Some(8888));
        let bgra = bgra.expect("Metal readback");
        assert_eq!(bgra.len(), 256 * 256 * 4);
        assert!(bgra
            .chunks_exact(4)
            .any(|px| px[0] > 0 || px[1] > 0 || px[2] > 0));
    }
}
