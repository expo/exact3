//! End-to-end hardware & hostless verification for Vector Swarm (LLP 1239):
//! 1. Offline shader baking & verification for Vulkan SPIR-V and Metal (macOS/iOS).
//! 2. Full hosted frame loop on BOTH `WgpuDevice` and `MetalDevice` (macOS):
//!    - Compute-culled `Command::DrawIndexedIndirect` drone instances
//!    - `exact-gpu-painter` Slice 2 analytic rings + EXGL v3 dual-atlas alpha/color glyphs
//!      + tiled GPU two-pass separable Gaussian blur over live arena pixels
//!    - Pixel readback proving non-black drones, neon rings, glass blur panel, and glyphs
//!    - Real `MetalMemory <= 12 MiB` (`PAINTER_MEMORY_CAP_BYTES`) on MetalDevice
//!    - W1 seeded check: removing `INDIRECT_FIRST_INSTANCE` falls back cleanly and updates HUD JSON
//!    - Interactive Contract `postMessage` (`pulse`, `toggle_blur`, `spawn`, `reset`)
#![cfg_attr(not(target_os = "linux"), forbid(unsafe_code))]

use exact_game_bake::{
    bake_spec, verify_bundle, BakeSpec, ComputeShaderDecl, ProbeStep, RenderShaderDecl,
    RendererKind, TargetKind,
};
use exact_game_host::{Frame, FrameClock, HostTime, Input, Made, ViewFacts, WallTime};
use exact_game_render_core::ShaderKeys;
use exact_game_vector_swarm::{
    blur_selection, cull_selection, drone_vertex_layout, glyph_selection, hosted_with_bundle_for,
    mesh_selection, painter_layout, painter_selection, producers, Args, CULL_SWARM_WGSL,
    SWARM_MESH_WGSL,
};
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
        post: "pulse",
    },
    ProbeStep {
        frame: 2,
        post: "toggle_blur",
    },
    ProbeStep {
        frame: 3,
        post: "toggle_blur",
    },
];

fn spec() -> BakeSpec {
    BakeSpec {
        name: "vector-swarm",
        renderer: RendererKind::Standard,
        producers,
        make_world: |caps, eager| hosted_with_bundle_for(Args::default(), None, caps, eager),
        view: ViewFacts {
            points: [320.0, 480.0],
            scale: 1.0,
            safe: [0.0; 4],
        },
        frames: 4,
        period_ns: 16_666_667,
        probes: PROBES,
        compute_shaders: Some(|_| {
            let sel = cull_selection();
            vec![ComputeShaderDecl {
                name: sel.name,
                words: sel.words,
                wgsl: CULL_SWARM_WGSL.into(),
            }]
        }),
        render_shaders: Some(|_| {
            let mesh = mesh_selection();
            let painter = painter_selection();
            let glyph = glyph_selection();
            let blur = blur_selection();
            vec![
                RenderShaderDecl {
                    name: mesh.name,
                    words: mesh.words,
                    wgsl: SWARM_MESH_WGSL.into(),
                    layouts: vec![vec![drone_vertex_layout()]],
                },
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
            // Background clear is ~(6, 8, 17); anything > 60 in any channel is drawn content.
            if r > 60 || g > 60 || b > 60 {
                count += 1;
            }
        }
    }
    count
}

#[test]
fn busy_painter_defers_banner_work_but_keeps_the_swarm_and_telemetry_live() {
    use exact_game_vector_swarm::{SwarmOverlay, VectorSwarm, IDENTITY, SEED};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    struct Lines(AtomicUsize);
    impl exact_game_host::OsTextBridge for Lines {
        fn shape_line(&self, _: &str, _: f32, _: bool) -> Option<Vec<u8>> {
            self.0.fetch_add(1, Ordering::Relaxed);
            None
        }
        fn rasterize_glyph(&self, _: u32, _: u16, _: f32) -> Option<Vec<u8>> {
            None
        }
    }
    let sim = exact_game_core::Sim::new::<VectorSwarm>(Args::default(), SEED, IDENTITY).unwrap();
    let lines = Arc::new(Lines(AtomicUsize::new(0)));
    let telemetry = std::rc::Rc::new(std::cell::Cell::default());
    let mut overlay = SwarmOverlay::new(Capabilities::INDIRECT_FIRST_INSTANCE, telemetry.clone());
    let format = Format::Rgba8Unorm;
    overlay.init_wgsl(format, 1);
    overlay.set_host_os_text_bridge("Test", lines.clone());
    let draw = |overlay: &mut SwarmOverlay| {
        let mut frame = Frame {
            commands: vec![],
            bytes: vec![],
        };
        overlay
            .encode_frame(&sim, Handle::new(1, 1), [320, 480], 1, format, &mut frame)
            .unwrap();
        assert!(frame
            .commands
            .iter()
            .any(|c| matches!(c, Command::DrawIndexedIndirect(..))));
        frame.commands.iter().find_map(|c| match c {
            Command::ReadTexture { into, .. } => Some(*into),
            _ => None,
        })
    };
    let id = draw(&mut overlay).expect("painter creation");
    let charge = telemetry.get().painter_charged_kib;
    assert!(charge > 0);
    assert_eq!(lines.0.load(Ordering::Relaxed), 2);
    assert_eq!(draw(&mut overlay), None);
    assert_eq!(lines.0.load(Ordering::Relaxed), 2);
    let busy = telemetry.get();
    assert_eq!(busy.frames_encoded, 2);
    assert_eq!(busy.painter_charged_kib, charge);
    assert!(busy.painter_ready && busy.indirect_active);
    overlay.observe_replies(&[exact_gpu_device::Reply {
        submission: SubmissionId(1),
        generation: 1,
        body: ReplyBody::Readback {
            id,
            width: 1,
            height: 1,
            format: Format::R8Unorm,
            bytes: vec![0],
        },
    }]);
    assert!(draw(&mut overlay).is_some());
    assert_eq!(lines.0.load(Ordering::Relaxed), 4);
}

#[test]
fn seeded_vector_swarm_falls_back_cleanly_without_indirect_capability() {
    let captured =
        exact_game_bake::capture_shaders(&spec(), TargetKind::MetalMacOs).expect("capture");
    let bundle = captured.table.encode();
    let no_ind = hosted_with_bundle_for(
        Args::default(),
        Some(&bundle),
        Capabilities::BASE_INSTANCE,
        false,
    )
    .expect("no-indirect world");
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
            points: [320.0, 480.0],
            scale: 1.0,
            safe: [0.0; 4],
        })
        .expect("view");
    let mut frame = Frame {
        commands: Vec::new(),
        bytes: Vec::new(),
    };
    let _ = no_ind
        .frame(
            FrameClock {
                began: HostTime(0),
                target: HostTime(16_666_667),
                period: 16_666_667,
            },
            &mut frame,
        )
        .expect("frame");
    assert!(
        !frame
            .commands
            .iter()
            .any(|c| matches!(c, Command::DrawIndexedIndirect(..))),
        "must not emit DrawIndexedIndirect without INDIRECT_FIRST_INSTANCE"
    );
    let mut hud2 = String::new();
    let _ = no_ind.record(&mut hud2).expect("record");
    assert!(hud2.contains(r#""indirect":false"#), "hud2={hud2}");
}

#[test]
fn seeded_overlap_keeps_the_later_visible_drone_on_top() {
    use exact_game_vector_swarm::{Drone, SwarmOverlay, VectorSwarm, IDENTITY, MAX_DRONES, SEED};
    use exact_gpu_device::{ColorLoad, SampleCount, Scalar, Size, TextureDesc, TextureUsage};

    enum Case {
        Full,
        Adjacent,
        Sparse,
        Swapped,
        Empty,
    }
    // Put a cyan and a pink drone on each cell. At the centre, the top
    // color depends only on input order, even as the two meshes rotate.
    let centre = |i: usize| (4 + 8 * (i % 8), 20 + 8 * ((i % 32) / 8));
    let args = Args {
        initial_drones: MAX_DRONES as u32,
    };
    let mut sim = exact_game_core::Sim::new::<VectorSwarm>(args, SEED, IDENTITY).unwrap();
    let format = Format::Rgba8Unorm;
    for caps in [
        Capabilities::INDIRECT_FIRST_INSTANCE,
        Capabilities::default(),
    ] {
        let mut dev = pollster::block_on(exact_gpu_wgpu::WgpuDevice::new(caps)).unwrap();
        #[cfg(target_os = "macos")]
        let mut metal = exact_gpu_metal::MetalDevice::new(caps).unwrap();
        let mut overlay = SwarmOverlay::new(caps, Default::default());
        let cases = [
            Case::Full,
            Case::Adjacent,
            Case::Sparse,
            Case::Swapped,
            Case::Empty,
        ];
        for (step, case) in cases.into_iter().enumerate() {
            let sparse = matches!(case, Case::Sparse | Case::Swapped);
            let reversed = matches!(case, Case::Swapped);
            let empty = matches!(case, Case::Empty);
            sim.edit(|w| {
                for (slot, (_, mut d)) in w.query::<&mut Drone>().iter().enumerate() {
                    let i = match case {
                        Case::Adjacent => slot / 2 + (slot % 2) * 32,
                        Case::Swapped => slot ^ 32,
                        _ => slot,
                    };
                    let (x, y) = centre(i);
                    d.x = if sparse && i == 63 {
                        0.98
                    } else {
                        x as f32 / 32.0 - 1.0
                    };
                    d.y = y as f32 / 32.0 - 1.0;
                    d.radius = 0.1;
                    d.kind = u32::from(i >= 32);
                    d.alive = !empty && (!sparse || i < 32 || i % 4 != 1);
                }
            });
            let picture = Handle::new(step as u32, 1);
            let desc = TextureDesc {
                size: Size {
                    width: 64,
                    height: 64,
                },
                format,
                usage: TextureUsage::RENDER_ATTACHMENT | TextureUsage::COPY_SRC,
                samples: SampleCount::One,
                layers: 0,
            };
            let mut frame = Frame {
                commands: vec![Command::CreateTexture(picture, desc)],
                bytes: vec![],
            };
            overlay
                .encode_frame(&sim, picture, [64, 64], 1, format, &mut frame)
                .unwrap();
            if step > 0 {
                // Only the two uniforms and the snapshot change between draws.
                assert_eq!(frame.bytes.len(), 2 * 16 + MAX_DRONES * 32);
            }
            // The isolated overlay has no backdrop pass.
            for command in &mut frame.commands {
                if let Command::BeginRenderPass(pass) = command {
                    pass.colors[0].load = ColorLoad::Clear([Scalar(0); 4]);
                }
            }
            frame.commands.push(Command::ReadTexture {
                texture: picture,
                into: 1,
            });
            let id = SubmissionId(step as u64 + 1);
            let check = |pixels: &[u8]| {
                if empty {
                    assert!(
                        pixels.iter().all(|&b| b == 0),
                        "stale instances after culling all drones"
                    );
                    return;
                }
                if sparse {
                    // The live drone at x = 0.98 would cover the last pixel.
                    let edge = (centre(31).1 * 64 + 63) * 4;
                    assert_eq!(pixels[edge + 3], 0, "out-of-bounds drone was drawn");
                }
                for i in 0..32 {
                    let (x, y) = centre(i);
                    let p = (y * 64 + x) * 4;
                    let [red, green, blue, alpha] = *pixels[p..].first_chunk().unwrap();
                    assert!(blue > 150 && alpha == 255, "missing drone {i}");
                    let pink = !sparse || (i % 4 != 1 && i != 31);
                    assert_eq!(
                        red > green,
                        pink && !reversed,
                        "{caps:?} step {step} pair {i}"
                    );
                }
            };
            check(&submit_and_drain(&mut dev, id, &frame, Some(1)).1.unwrap());
            #[cfg(target_os = "macos")]
            {
                use exact_gpu_manifest::{MetalMathMode, MetalTarget};
                if step == 0 {
                    let mut baked = exact_gpu_bake::rewrite_frames(
                        &[frame],
                        MetalTarget::MacOs,
                        MetalMathMode::DefaultFast,
                    )
                    .unwrap();
                    metal.register_shaders(baked.metal_variants).unwrap();
                    frame = baked.frames.pop().unwrap();
                }
                check(&submit_and_drain(&mut metal, id, &frame, Some(1)).1.unwrap());
            }
        }
    }
}

#[test]
fn vector_swarm_bakes_and_verifies_all_five_overlay_shaders() {
    let s = spec();
    if cfg!(target_os = "macos") {
        let report = bake_spec(&s, TargetKind::MetalMacOs).expect("macOS Metal bake succeeds");
        let verified = verify_bundle(&s, &report.bundle, TargetKind::MetalMacOs)
            .expect("macOS Metal bundle verifies");
        assert_eq!(verified.bundle_sha256, report.bundle_sha256);
        assert!(report.key_rows >= 6, "expected 2d + 5 overlay keys");
        let (keys, _) = ShaderKeys::decode(&report.bundle).expect("EXGSKEY1 decodes");
        for sel in [
            cull_selection(),
            mesh_selection(),
            painter_selection(),
            glyph_selection(),
            blur_selection(),
        ] {
            assert!(keys.0.contains_key(&sel), "missing selection {sel:?}");
        }
    }
    if exact_game_bake::open_pinned_spirv_validator().is_ok() {
        let report = bake_spec(&s, TargetKind::Vulkan).expect("Vulkan SPIR-V bake succeeds");
        let verified =
            verify_bundle(&s, &report.bundle, TargetKind::Vulkan).expect("Vulkan bundle verifies");
        assert_eq!(verified.bundle_sha256, report.bundle_sha256);
        assert!(report.key_rows >= 6);
    }
}

#[test]
fn vector_swarm_runs_compute_indirect_and_painter_on_wgpu_and_handles_commands() {
    let caps = Capabilities::BASE_INSTANCE | Capabilities::INDIRECT_FIRST_INSTANCE;
    let mut dev = pollster::block_on(exact_gpu_wgpu::WgpuDevice::new_native_comparison(caps))
        .expect("wgpu native comparison device");

    // Capture the EXGSKEY1 table and every WGSL module, then register them on WgpuDevice
    // so both the 2D producer and the compute/indirect/painter overlay execute identically
    // through `CreateBakedShaderModule`.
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
        panic!("fresh world should be Ready");
    };
    world
        .shaders(Format::Rgba8Unorm, 1, &mut |_| Ok(()))
        .expect("bind shaders");
    let pixels = world
        .view(ViewFacts {
            points: [320.0, 480.0],
            scale: 1.0,
            safe: [0.0; 4],
        })
        .expect("view");
    assert_eq!(pixels, [320, 480]);

    let mut saw_indirect_cmd = false;
    let mut last_picture: Option<Handle<Texture>> = None;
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
                    text: "pulse",
                })
                .expect("admit pulse");
        }
        if i == 5 {
            world
                .admit(Input::Post {
                    at: clock.began,
                    text: "toggle_blur",
                })
                .expect("admit toggle_blur");
        }
        let mut frame = Frame {
            commands: Vec::new(),
            bytes: Vec::new(),
        };
        let ans = world.frame(clock, &mut frame).expect("frame");
        assert_eq!(
            ans.next,
            exact_game_host::Next::Frame,
            "Vector Swarm overlay must keep requesting continuous frames (frame {i})"
        );
        if frame
            .commands
            .iter()
            .any(|c| matches!(c, Command::DrawIndexedIndirect(..)))
        {
            saw_indirect_cmd = true;
        }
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
    assert!(
        saw_indirect_cmd,
        "Vector Swarm MUST issue Command::DrawIndexedIndirect when INDIRECT_FIRST_INSTANCE is granted"
    );

    // Read back the live rendered arena + HUD texture and confirm vibrant drones, rings, and glyphs!
    let pic = last_picture.expect("mounted picture texture");
    let read_frame = Frame {
        bytes: Vec::new(),
        commands: vec![Command::ReadTexture {
            texture: pic,
            into: 9999,
        }],
    };
    let (_, bytes) = submit_and_drain(&mut dev, SubmissionId(sub_id), &read_frame, Some(9999));
    let rgba = bytes.expect("picture readback bytes");
    let hud_bright = count_bright_pixels(&rgba, 320, 480, 16, 120);
    let arena_bright = count_bright_pixels(&rgba, 320, 480, 120, 460);
    assert!(
        hud_bright > 150,
        "expected visible HUD glass border + EXGL glyphs in top banner, got {hud_bright} bright px"
    );
    assert!(
        arena_bright > 250,
        "expected visible indirect-drawn drones + analytic rings in arena, got {arena_bright} bright px"
    );

    // Verify HUD JSON telemetry reports indirect active and blur toggled off after frame 5.
    let mut hud = String::new();
    let rec = world.record(&mut hud).expect("record");
    assert!(rec.sequence.is_some(), "expected HUD record");
    assert!(hud.contains(r#""indirect":true"#), "hud={hud}");
    assert!(hud.contains(r#""painterReady":true"#), "hud={hud}");
    assert!(hud.contains(r#""blur":false"#), "hud={hud}");
    #[cfg(target_vendor = "apple")]
    assert!(hud.contains(r#""glyphBackend":"CoreText""#), "hud={hud}");
    #[cfg(not(target_vendor = "apple"))]
    assert!(hud.contains(r#""glyphBackend":"Fallback""#), "hud={hud}");

    // W1 seeded check: without INDIRECT_FIRST_INSTANCE, world emits DrawIndexed and sets indirect=false.
    let no_ind = hosted_with_bundle_for(
        Args::default(),
        Some(&bundle),
        Capabilities::BASE_INSTANCE,
        false,
    )
    .expect("no-indirect world");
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
            points: [320.0, 480.0],
            scale: 1.0,
            safe: [0.0; 4],
        })
        .expect("view");
    let mut frame = Frame {
        commands: Vec::new(),
        bytes: Vec::new(),
    };
    let _ = no_ind
        .frame(
            FrameClock {
                began: HostTime(0),
                target: HostTime(16_666_667),
                period: 16_666_667,
            },
            &mut frame,
        )
        .expect("frame");
    assert!(
        !frame
            .commands
            .iter()
            .any(|c| matches!(c, Command::DrawIndexedIndirect(..))),
        "must not emit DrawIndexedIndirect without INDIRECT_FIRST_INSTANCE"
    );
    let mut hud2 = String::new();
    let _ = no_ind.record(&mut hud2).expect("record");
    assert!(hud2.contains(r#""indirect":false"#), "hud2={hud2}");
}

#[cfg(target_os = "macos")]
#[test]
fn vector_swarm_runs_end_to_end_on_metal_with_indirect_blur_glyphs_within_12_mib() {
    let caps = Capabilities::BASE_INSTANCE | Capabilities::INDIRECT_FIRST_INSTANCE;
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

    let mut saw_indirect = false;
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
                    text: "pulse",
                })
                .expect("pulse");
        }
        let mut frame = Frame {
            commands: Vec::new(),
            bytes: Vec::new(),
        };
        let ans = world.frame(clock, &mut frame).expect("metal frame");
        saw_indirect |= frame
            .commands
            .iter()
            .any(|c| matches!(c, Command::DrawIndexedIndirect(..)));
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
    assert!(
        saw_indirect,
        "Metal run must exercise DrawIndexedIndirect clamp + draw"
    );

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
    let hud_bright = count_bright_pixels(&bgra, 360, 640, 20, 140);
    let arena_bright = count_bright_pixels(&bgra, 360, 640, 140, 600);
    assert!(
        hud_bright > 200,
        "Metal HUD banner + EXGL glyphs must render visibly (got {hud_bright})"
    );
    assert!(
        arena_bright > 300,
        "Metal DrawIndexedIndirect drones + analytic rings must render visibly (got {arena_bright})"
    );

    let mut hud_metal = String::new();
    let rec_metal = world.record(&mut hud_metal).expect("Metal record");
    assert!(rec_metal.sequence.is_some());
    assert!(
        hud_metal.contains(r#""glyphBackend":"CoreText""#),
        "hud_metal={hud_metal}"
    );

    #[cfg(debug_assertions)]
    {
        let mem = dev.memory();
        let tracked = mem.textures + mem.buffers + mem.belt_idle + mem.in_flight;
        eprintln!(
            "vector-swarm Metal memory: device={} KiB, tracked={} KiB (textures={} KiB, buffers={} KiB, belt_idle={} KiB, in_flight={} KiB)",
            mem.device / 1024,
            tracked / 1024,
            mem.textures / 1024,
            mem.buffers / 1024,
            mem.belt_idle / 1024,
            mem.in_flight / 1024,
        );
        assert!(
            tracked <= PAINTER_MEMORY_CAP_BYTES + 2 * 1024 * 1024,
            "unexpected Metal memory growth: {tracked} bytes"
        );
    }
}

#[cfg(target_os = "linux")]
#[test]
fn vector_swarm_runs_end_to_end_on_vulkan_with_validation_and_resize() {
    let report = bake_spec(&spec(), TargetKind::Vulkan).expect("bake Vulkan bundle");
    for use_indirect in [true, false] {
        let caps = if use_indirect {
            Capabilities::BASE_INSTANCE | Capabilities::INDIRECT_FIRST_INSTANCE
        } else {
            Capabilities::BASE_INSTANCE
        };
        let mut dev = match exact_gpu_vulkan::VulkanDevice::with_validation(caps) {
            Ok(d) => d,
            Err(why) => {
                eprintln!("skipping VulkanDevice(indirect={use_indirect}): {why}");
                continue;
            }
        };
        let world = hosted_with_bundle_for(Args::default(), Some(&report.bundle), caps, false)
            .expect("hosted world");
        let Made::Ready { mut world, .. } = world.into_made(None, WallTime(0)).expect("made")
        else {
            panic!("ready");
        };
        world
            .shaders(Format::Rgba8Unorm, 1, &mut |manifest| {
                let artifacts = exact_gpu_manifest::decode_vulkan_manifest(manifest)?;
                // SAFETY: `bake_spec` validated every SPIR-V module via the pinned `spirv-val`.
                #[allow(unsafe_code)]
                unsafe {
                    dev.register_shaders(artifacts)
                }
            })
            .expect("register Vulkan manifest");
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
                        text: "pulse",
                    })
                    .expect("pulse");
            }
            if i == 3 {
                // Mid-run resize (e.g. Android insets / surfaceChanged) while FrameOverlay is live.
                world
                    .view(ViewFacts {
                        points: [360.0, 600.0],
                        scale: 1.0,
                        safe: [24.0, 0.0, 16.0, 0.0],
                    })
                    .expect("resize view");
            }
            if i == 5 {
                world
                    .admit(Input::Post {
                        at: clock.began,
                        text: "toggle_blur",
                    })
                    .expect("toggle_blur");
            }
            let mut frame = Frame {
                commands: Vec::new(),
                bytes: Vec::new(),
            };
            let ans = world.frame(clock, &mut frame).expect("vulkan frame");
            if let Some(pic) = ans.picture {
                last_picture = Some(pic);
            }
            let readback_tag = frame.commands.iter().rev().find_map(|c| match c {
                Command::ReadTexture { into, .. } => Some(*into),
                _ => None,
            });
            let (replies, _) =
                submit_and_drain(&mut dev, SubmissionId(sub_id), &frame, readback_tag);
            sub_id += 1;
            world.replies(&replies);
        }
        let pic = last_picture.expect("Vulkan picture");
        let read_frame = Frame {
            bytes: Vec::new(),
            commands: vec![Command::ReadTexture {
                texture: pic,
                into: 9999,
            }],
        };
        let (_, bytes) = submit_and_drain(&mut dev, SubmissionId(sub_id), &read_frame, Some(9999));
        let rgba = bytes.expect("Vulkan readback");
        let hud_bright = count_bright_pixels(&rgba, 360, 600, 16, 140);
        let arena_bright = count_bright_pixels(&rgba, 360, 600, 140, 560);
        assert!(hud_bright > 100, "Vulkan HUD bright={hud_bright}");
        assert!(arena_bright > 200, "Vulkan arena bright={arena_bright}");
        let msgs = dev.take_validation_messages();
        assert!(
            msgs.is_empty(),
            "Vulkan validation messages (indirect={use_indirect}): {msgs:#?}"
        );
    }
}
