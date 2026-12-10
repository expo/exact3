//! End-to-end shader baking, wgpu + Metal hardware rendering, OS-glyph + Gaussian blur
//! verification, and W1 seeded refusal tests for ChronoBounce.
#![cfg(not(target_arch = "wasm32"))]
#![cfg_attr(not(target_os = "linux"), forbid(unsafe_code))]

use chronobounce::{
    blur_selection, glyph_selection, hosted_with_bundle_for, painter_layout, painter_selection,
    producers, Args,
};
use exact_game_bake::{
    bake_spec, verify_bundle, BakeSpec, ProbeStep, RenderShaderDecl, RendererKind, TargetKind,
};
use exact_game_host::{Frame, FrameClock, HostTime, Input, Made, ViewFacts, WallTime};
use exact_game_render_core::ShaderKeys;
use exact_gpu_device::{
    Capabilities, Command, Device, Format, Handle, ReplyBody, SubmissionId, Texture,
};
#[cfg(target_os = "macos")]
use exact_gpu_painter::PAINTER_MEMORY_CAP_BYTES;
use exact_gpu_painter::{BLUR_WGSL, GLYPH_WGSL, PAINTER_WGSL};
use std::time::{Duration, Instant};

const PROBES: &[ProbeStep] = &[
    ProbeStep {
        frame: 1,
        post: "aim_right",
    },
    ProbeStep {
        frame: 2,
        post: "fire",
    },
    ProbeStep {
        frame: 3,
        post: "rewind",
    },
];

fn spec() -> BakeSpec {
    BakeSpec {
        name: "chronobounce",
        renderer: RendererKind::Standard,
        producers,
        make_world: |caps, eager| hosted_with_bundle_for(Args::default(), None, caps, eager),
        view: ViewFacts {
            points: [360.0, 640.0],
            scale: 1.0,
            safe: [0.0; 4],
        },
        frames: 4,
        period_ns: 16_666_667,
        probes: PROBES,
        compute_shaders: None,
        render_shaders: Some(|_| {
            let painter = painter_selection();
            let glyph = glyph_selection();
            let blur = blur_selection();
            vec![
                RenderShaderDecl {
                    name: painter.name,
                    words: painter.words,
                    wgsl: PAINTER_WGSL.into(),
                    layouts: vec![vec![painter_layout()]],
                },
                RenderShaderDecl {
                    name: glyph.name,
                    words: glyph.words,
                    wgsl: GLYPH_WGSL.into(),
                    layouts: vec![vec![painter_layout()]],
                },
                RenderShaderDecl {
                    name: blur.name,
                    words: blur.words,
                    wgsl: BLUR_WGSL.into(),
                    layouts: vec![vec![]],
                },
            ]
        }),
    }
}

fn submit_and_drain<D: Device>(
    dev: &mut D,
    id: SubmissionId,
    frame: &Frame,
    expect_readback_id: Option<u64>,
) -> (Vec<exact_gpu_device::Reply>, Option<Vec<u8>>) {
    dev.submit(id, frame);
    let mut all_replies = Vec::new();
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
            all_replies.push(reply);
        }
        if !committed || (expect_readback_id.is_some() && target_bytes.is_none()) {
            assert!(Instant::now() < deadline, "timed out waiting for {id:?}");
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    (all_replies, target_bytes)
}

fn count_bright_pixels(rgba: &[u8], w: u32, h: u32, y0: u32, y1: u32) -> usize {
    let mut count = 0usize;
    for y in y0..y1.min(h) {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            let (r, g, b) = (rgba[i], rgba[i + 1], rgba[i + 2]);
            if r > 60 || g > 60 || b > 60 {
                count += 1;
            }
        }
    }
    count
}

#[test]
fn seeded_chronobounce_refuses_bundle_missing_overlay_selection() {
    let captured =
        exact_game_bake::capture_shaders(&spec(), TargetKind::MetalMacOs).expect("capture");
    let mut tampered = captured.table.clone();
    assert!(
        tampered.0.remove(&blur_selection()).is_some(),
        "expected blur selection in EXGSKEY1"
    );
    let bad_bundle = tampered.encode();
    let world = hosted_with_bundle_for(
        Args::default(),
        Some(&bad_bundle),
        Capabilities::BASE_INSTANCE,
        false,
    )
    .expect("hosted world");
    let Made::Ready { mut world, .. } = world.into_made(None, WallTime(0)).expect("made") else {
        panic!("ready");
    };
    let err = world
        .shaders(Format::Bgra8Unorm, 1, &mut |_| Ok(()))
        .expect_err("bundle missing chronobounce.blur must be refused");
    assert!(
        err.0.contains("chronobounce.blur"),
        "expected missing blur selection refusal, got: {}",
        err.0
    );
}

#[test]
fn chronobounce_bakes_and_verifies_all_painter_slice2_shaders() {
    let s = spec();
    if cfg!(target_os = "macos") {
        let report = bake_spec(&s, TargetKind::MetalMacOs).expect("macOS Metal bake succeeds");
        let verified = verify_bundle(&s, &report.bundle, TargetKind::MetalMacOs)
            .expect("macOS Metal bundle verifies");
        assert_eq!(verified.bundle_sha256, report.bundle_sha256);
        assert!(report.key_rows >= 4, "expected 2d + 3 painter keys");
        let (keys, _) = ShaderKeys::decode(&report.bundle).expect("EXGSKEY1 decodes");
        for sel in [painter_selection(), glyph_selection(), blur_selection()] {
            assert!(keys.0.contains_key(&sel), "missing selection {sel:?}");
        }
    }
    if exact_game_bake::open_pinned_spirv_validator().is_ok() {
        let report = bake_spec(&s, TargetKind::Vulkan).expect("Vulkan SPIR-V bake succeeds");
        let verified =
            verify_bundle(&s, &report.bundle, TargetKind::Vulkan).expect("Vulkan bundle verifies");
        assert_eq!(verified.bundle_sha256, report.bundle_sha256);
        assert!(report.key_rows >= 4);
    }
}

#[test]
fn chronobounce_renders_arena_pill_blur_and_exgl_glyphs_on_wgpu() {
    let caps = Capabilities::BASE_INSTANCE;
    let mut dev = pollster::block_on(exact_gpu_wgpu::WgpuDevice::new_native_comparison(caps))
        .expect("wgpu native comparison device");
    let captured =
        exact_game_bake::capture_shaders(&spec(), TargetKind::MetalMacOs).expect("capture");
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
    dev.register_shaders(sources)
        .expect("register wgpu shaders");
    let bundle = captured.table.encode();

    let world =
        hosted_with_bundle_for(Args::default(), Some(&bundle), caps, false).expect("hosted world");
    let Made::Ready { mut world, .. } = world.into_made(None, WallTime(0)).expect("made") else {
        panic!("ready");
    };
    world
        .shaders(Format::Rgba8Unorm, 1, &mut |_| Ok(()))
        .expect("shaders");
    let pixels = world
        .view(ViewFacts {
            points: [360.0, 640.0],
            scale: 1.0,
            safe: [0.0; 4],
        })
        .expect("view");
    assert_eq!(pixels, [360, 640]);

    let mut last_picture: Option<Handle<Texture>> = None;
    let mut sub_id = 1u64;
    for i in 0..10u64 {
        let clock = FrameClock {
            began: HostTime(i * 16_666_667),
            target: HostTime((i + 1) * 16_666_667),
            period: 16_666_667,
        };
        if i == 1 {
            world
                .admit(Input::Post {
                    at: clock.began,
                    text: "aim_right",
                })
                .expect("aim_right");
        }
        if i == 2 {
            world
                .admit(Input::Post {
                    at: clock.began,
                    text: "fire",
                })
                .expect("fire");
        }
        if i == 7 {
            world
                .admit(Input::Post {
                    at: clock.began,
                    text: "rewind",
                })
                .expect("rewind");
        }
        let mut frame = Frame {
            commands: Vec::new(),
            bytes: Vec::new(),
        };
        let ans = world.frame(clock, &mut frame).expect("frame");
        assert_eq!(
            ans.next,
            exact_game_host::Next::Frame,
            "ChronoBounce must request continuous frames for smooth animation"
        );
        if let Some(pic) = ans.picture {
            last_picture = Some(pic);
        }
        let readback_tag = frame.commands.iter().rev().find_map(|c| match c {
            Command::ReadTexture { into, .. } => Some(*into),
            _ => None,
        });
        let (replies, _) = submit_and_drain(&mut dev, SubmissionId(sub_id), &frame, readback_tag);
        sub_id += 1;
        world.replies(&replies);
    }

    let pic = last_picture.expect("mounted picture");
    let read_frame = Frame {
        bytes: Vec::new(),
        commands: vec![Command::ReadTexture {
            texture: pic,
            into: 9999,
        }],
    };
    let (_, bytes) = submit_and_drain(&mut dev, SubmissionId(sub_id), &read_frame, Some(9999));
    let rgba = bytes.expect("readback");
    let pill_bright = count_bright_pixels(&rgba, 360, 640, 80, 175);
    let arena_bright = count_bright_pixels(&rgba, 360, 640, 180, 560);
    assert!(
        pill_bright > 120,
        "expected visible frosted status pill + EXGL glyphs, got {pill_bright} bright px"
    );
    assert!(
        arena_bright > 400,
        "expected visible midnight arena grid, bumpers, chimes, aim line, and orb, got {arena_bright} bright px"
    );

    let mut rec = String::new();
    let ans = world.record(&mut rec).expect("record");
    assert!(ans.sequence.is_some());
    assert!(rec.contains(r#""shardsCarried":1"#), "{rec}");
    assert!(rec.contains(r#""score":50"#), "{rec}");
}

#[cfg(target_os = "macos")]
#[test]
fn chronobounce_runs_end_to_end_on_metal_within_painter_memory_cap() {
    let caps = Capabilities::BASE_INSTANCE;
    let report = bake_spec(&spec(), TargetKind::MetalMacOs).expect("bake Metal bundle");
    let mut dev = exact_gpu_metal::MetalDevice::new(caps).expect("MetalDevice");

    let world = hosted_with_bundle_for(Args::default(), Some(&report.bundle), caps, false)
        .expect("hosted world");
    let Made::Ready { mut world, .. } = world.into_made(None, WallTime(0)).expect("made") else {
        panic!("ready");
    };
    world
        .shaders(Format::Bgra8Unorm, 1, &mut |manifest| {
            let variants = exact_gpu_manifest::decode_metal_manifest(manifest)?;
            dev.register_shaders(variants)
        })
        .expect("register Metal manifest");
    let pixels = world
        .view(ViewFacts {
            points: [360.0, 640.0],
            scale: 1.0,
            safe: [0.0; 4],
        })
        .expect("view");
    assert_eq!(pixels, [360, 640]);

    let mut last_picture = None;
    let mut sub_id = 1u64;
    for i in 0..8u64 {
        let clock = FrameClock {
            began: HostTime(i * 16_666_667),
            target: HostTime((i + 1) * 16_666_667),
            period: 16_666_667,
        };
        if i == 2 {
            world
                .admit(Input::Post {
                    at: clock.began,
                    text: "fire",
                })
                .expect("fire");
        }
        let mut frame = Frame {
            commands: Vec::new(),
            bytes: Vec::new(),
        };
        let ans = world.frame(clock, &mut frame).expect("metal frame");
        if let Some(pic) = ans.picture {
            last_picture = Some(pic);
        }
        let readback_tag = frame.commands.iter().rev().find_map(|c| match c {
            Command::ReadTexture { into, .. } => Some(*into),
            _ => None,
        });
        let (replies, _) = submit_and_drain(&mut dev, SubmissionId(sub_id), &frame, readback_tag);
        sub_id += 1;
        world.replies(&replies);
    }

    let pic = last_picture.expect("Metal picture");
    let read_frame = Frame {
        bytes: Vec::new(),
        commands: vec![Command::ReadTexture {
            texture: pic,
            into: 9999,
        }],
    };
    let (_, bytes) = submit_and_drain(&mut dev, SubmissionId(sub_id), &read_frame, Some(9999));
    let bgra = bytes.expect("Metal readback");
    let pill_bright = count_bright_pixels(&bgra, 360, 640, 80, 175);
    let arena_bright = count_bright_pixels(&bgra, 360, 640, 180, 560);
    assert!(
        pill_bright > 120,
        "Metal status pill + EXGL glyphs must render visibly (got {pill_bright})"
    );
    assert!(
        arena_bright > 400,
        "Metal ricochet arena must render visibly (got {arena_bright})"
    );

    #[cfg(debug_assertions)]
    {
        let mem = dev.memory();
        let tracked = mem.textures + mem.buffers + mem.belt_idle + mem.in_flight;
        assert!(
            tracked <= PAINTER_MEMORY_CAP_BYTES + 2 * 1024 * 1024,
            "unexpected Metal memory growth: {tracked} bytes"
        );
    }
}
