//! Bakes Plant Life's native Metal (macOS) or Vulkan (Linux) shader bundle into
//! `target/art/plant-life.shaders` so the native window runs directly on
//! `exact-gpu-metal` / `exact-gpu-vulkan` with zero runtime shader compilation.
#![forbid(unsafe_code)]

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn main() {
    eprintln!("bake_shaders is only supported on macOS (Metal) and Linux (Vulkan)");
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn bake_contract(target_name: &str, out: &std::path::Path) {
    use exact_game_host::{Frame, FrameClock, HostTime, Made, ViewFacts, WallTime};
    use exact_game_plant_life::contract_hud::{contract_producers, hosted_with_bundle};
    use exact_game_plant_life::Args;
    use exact_game_render_core::Renderer;
    use exact_gpu_bake::{bake_game, shader_key, GameShaderLedger, GameTarget, ShaderRequest};
    use exact_gpu_device::{Capabilities, Command as GpuCmd, VertexLayout};
    use exact_gpu_manifest::sha256;
    #[cfg(target_os = "macos")]
    use exact_gpu_manifest::{MetalMathMode, MetalTarget};
    use std::collections::BTreeMap;

    #[cfg(target_os = "macos")]
    let (caps, format, bake_target) = match target_name {
        "ios-sim" => (
            Capabilities(0),
            exact_gpu_metal::WINDOW_FORMAT,
            GameTarget::Metal(MetalTarget::IosSimulator, MetalMathMode::DefaultFast),
        ),
        "ios" => (
            Capabilities::BASE_INSTANCE,
            exact_gpu_metal::WINDOW_FORMAT,
            GameTarget::Metal(MetalTarget::Ios, MetalMathMode::DefaultFast),
        ),
        "macos" => (
            Capabilities::BASE_INSTANCE,
            exact_gpu_metal::WINDOW_FORMAT,
            GameTarget::Metal(MetalTarget::MacOs, MetalMathMode::DefaultFast),
        ),
        other => panic!("unsupported macOS contract bake target: {other}"),
    };
    #[cfg(target_os = "linux")]
    let (caps, format, bake_target) = match target_name {
        "vulkan" => (
            Capabilities::BASE_INSTANCE,
            exact_gpu_device::Format::Rgba8Unorm,
            GameTarget::Vulkan(
                exact_gpu_bake::SpirvValidator::open(
                    std::env::var_os("EXACT_SPIRV_VAL").unwrap_or_else(|| "spirv-val".into()),
                )
                .expect("spirv-val"),
            ),
        ),
        other => panic!("unsupported Linux contract bake target: {other}"),
    };

    let mut renderer = Renderer::for_post(caps, 1, 0);
    renderer
        .record_selections()
        .expect("shader selection recording");
    contract_producers(&mut renderer);
    let table = renderer
        .shader_table(|text| shader_key(text).expect("shader key"))
        .expect("shader table");

    let made = hosted_with_bundle(Args::default(), None)
        .expect("hosted plant-life")
        .into_made(None, WallTime(0))
        .expect("into_made");
    let Made::Ready { mut world, .. } = made else {
        panic!("fresh world unexpectedly set save aside");
    };
    world
        .shaders(format, 1, &mut |_| Ok(()))
        .expect("bind format");
    world
        .view(ViewFacts {
            points: [390.0, 844.0],
            scale: 2.0,
            safe: [0.0; 4],
        })
        .expect("attach view");

    let mut modules: Vec<(String, Vec<Vec<VertexLayout>>)> = Vec::new();
    let mut handles: BTreeMap<u32, usize> = BTreeMap::new();
    for index in 0..8u64 {
        let mut frame = Frame {
            commands: Vec::new(),
            bytes: Vec::new(),
        };
        let clock = FrameClock {
            began: HostTime(index * 16_666_667),
            target: HostTime((index + 1) * 16_666_667),
            period: 16_666_667,
        };
        if index == 1 {
            let _ = world.admit(exact_game_host::Input::Post {
                at: clock.began,
                text: "act",
            });
        } else if index == 2 {
            let _ = world.admit(exact_game_host::Input::Post {
                at: clock.began,
                text: "water",
            });
        } else if index == 3 {
            let _ = world.admit(exact_game_host::Input::Post {
                at: clock.began,
                text: "away 3600",
            });
        } else if index == 4 {
            let _ = world.admit(exact_game_host::Input::Post {
                at: clock.began,
                text: "look 1",
            });
        } else if index == 5 {
            let _ = world.admit(exact_game_host::Input::Post {
                at: clock.began,
                text: "look 2",
            });
        } else if index == 6 {
            let _ = world.admit(exact_game_host::Input::Post {
                at: clock.began,
                text: "look 3",
            });
        }
        let _ = world.frame(clock, &mut frame).expect("frame");
        for cmd in &frame.commands {
            match cmd {
                GpuCmd::CreateShaderModule(handle, code, _) => {
                    let bytes = &frame.bytes[code.offset as usize..][..code.length as usize];
                    let text = String::from_utf8(bytes.to_vec()).expect("utf8 wgsl");
                    handles.insert(handle.index, modules.len());
                    modules.push((text, Vec::new()));
                }
                GpuCmd::CreateRenderPipeline(_, desc) => {
                    if let Some(&idx) = handles.get(&desc.shader.index) {
                        let layouts = &mut modules[idx].1;
                        if !layouts.contains(&desc.vertices) {
                            layouts.push(desc.vertices.clone());
                        }
                    }
                }
                _ => {}
            }
        }
    }

    let mut ledger = Vec::new();
    for (text, layouts) in &modules {
        for vertices in layouts {
            ledger.push(ShaderRequest {
                source_sha256: sha256(text.as_bytes()),
                wgsl: text,
                vertices,
            });
        }
    }
    let game_ledger: GameShaderLedger<'_> = [("plant-life", ledger)].into();
    let manifest = bake_game(&game_ledger, "plant-life", &bake_target).expect("bake_game");
    let mut bundle = table.encode();
    bundle.extend_from_slice(&manifest);
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent).expect("create shader output dir");
    }
    std::fs::write(out, &bundle).expect("write contract shader bundle");
    let digest = sha256(&manifest);
    let mut hex = String::with_capacity(64);
    for byte in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{byte:02x}");
    }
    println!("manifest_sha256={hex}");
    eprintln!(
        "baked contract plant-life ({target_name}): {} modules ({} layouts) -> {} ({} bytes)",
        modules.len(),
        modules.iter().map(|(_, l)| l.len()).sum::<usize>(),
        out.display(),
        bundle.len()
    );
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn verify_contract_vulkan(path: &std::path::Path) {
    use exact_gpu_manifest::decode_vulkan_manifest;
    let bytes = std::fs::read(path).expect("read Vulkan shader bundle");
    let mut at = bytes.as_slice();
    at = at
        .strip_prefix(b"EXGSKEY1")
        .expect("missing EXGSKEY1 shader key table header");
    fn take<'a>(slice: &mut &'a [u8], n: usize) -> &'a [u8] {
        assert!(slice.len() >= n, "truncated shader bundle");
        let (head, rest) = slice.split_at(n);
        *slice = rest;
        head
    }
    let rows = u32::from_le_bytes(take(&mut at, 4).try_into().unwrap()) as usize;
    assert!(rows > 0, "shader key table has zero rows");
    for _ in 0..rows {
        let name_len = u32::from_le_bytes(take(&mut at, 4).try_into().unwrap()) as usize;
        let _ = take(&mut at, name_len);
        let words = u32::from_le_bytes(take(&mut at, 4).try_into().unwrap()) as usize;
        let _ = take(
            &mut at,
            words.checked_mul(4).unwrap().checked_add(40).unwrap(),
        );
    }
    let shaders = decode_vulkan_manifest(at).expect("decode_vulkan_manifest failed");
    assert!(!shaders.is_empty(), "Vulkan manifest contains zero shaders");
    let spirv_val = std::env::var_os("EXACT_SPIRV_VAL").or_else(|| {
        std::process::Command::new("spirv-val")
            .arg("--version")
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|_| std::ffi::OsString::from("spirv-val"))
    });
    let tool = spirv_val
        .expect("spirv-val not found; set EXACT_SPIRV_VAL or install SPIRV-Tools (fail-closed)");
    let scratch = std::env::temp_dir().join(format!("exact-spirv-val-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&scratch);
    for (si, shader) in shaders.iter().enumerate() {
        assert!(
            !shader.modules.is_empty(),
            "shader #{si} has zero SPIR-V modules"
        );
        for (mi, module) in shader.modules.iter().enumerate() {
            let spv_path = scratch.join(format!("s{si}_m{mi}.spv"));
            let mut spv_bytes = Vec::with_capacity(module.len() * 4);
            for &w in module {
                spv_bytes.extend_from_slice(&w.to_le_bytes());
            }
            std::fs::write(&spv_path, &spv_bytes).expect("write spv");
            let out = std::process::Command::new(&tool)
                .arg("--target-env")
                .arg("vulkan1.1")
                .arg(&spv_path)
                .output()
                .expect("run spirv-val");
            let _ = std::fs::remove_file(&spv_path);
            assert!(
                out.status.success(),
                "spirv-val rejected shader #{si} module #{mi}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }
    let _ = std::fs::remove_dir_all(&scratch);
    eprintln!(
        "verified Vulkan shader bundle {}: {} key rows, {} manifest shaders",
        path.display(),
        rows,
        shaders.len()
    );
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--contract") {
        let target_name = args
            .get(2)
            .expect("usage: bake_shaders --contract <target> <out>");
        let out = std::path::PathBuf::from(
            args.get(3)
                .expect("usage: bake_shaders --contract <target> <out>"),
        );
        bake_contract(target_name, &out);
        return;
    }
    if args.get(1).map(String::as_str) == Some("--verify-vulkan") {
        let path = std::path::PathBuf::from(
            args.get(2)
                .expect("usage: bake_shaders --verify-vulkan <bundle.shaders>"),
        );
        verify_contract_vulkan(&path);
        return;
    }
    use exact_game_core::{
        data, Inbound, InputEvent, InputKind, Player, Settings, Sim, Size, View, ViewId,
    };
    use exact_game_plant_life::drawn::{ViewStyle, VisualLook, STYLE};
    use exact_game_plant_life::window::{self, Windowed};
    use exact_game_plant_life::{Args, Command, COMMAND, IDENTITY, SEED};
    use exact_game_render_core::Renderer;
    use exact_gpu_bake::{bake_game, shader_key, GameShaderLedger, GameTarget, ShaderRequest};
    use exact_gpu_device::{
        Capabilities, Command as GpuCmd, Handle, PresentTarget, SurfaceId, VertexLayout,
    };
    use exact_gpu_manifest::sha256;
    #[cfg(target_os = "macos")]
    use exact_gpu_manifest::{MetalMathMode, MetalTarget};
    use std::collections::BTreeMap;

    let art = exact_game_plant_life::art::baked(&window::baked())
        .expect("bake Plant Life art first (`sh game/fixtures/plant-life/scripts/art`)");
    let mut renderer = Renderer::for_post(Capabilities::BASE_INSTANCE, 1, 1);
    renderer
        .record_selections()
        .expect("shader selection recording");
    window::producers(&art, &mut renderer);

    let mut sim = Sim::new::<Windowed>(Args::default(), SEED, IDENTITY).expect("Windowed sim");
    let look_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("looks/picture.scene");
    let look_text = std::fs::read_to_string(&look_path).expect("looks/picture.scene");
    let description = exact_game_core::authoring::describe::<
        exact_game_plant_life::Drawn,
        exact_game_plant_life::tuning::Tuning,
    >()
    .expect("Plant Life's description");
    let digest = description.digest();
    let desc = exact_game_scene_text::Desc::read(&description.export()).expect("the description");
    let verdict = exact_game_scene_text::check(&desc, &[("picture.scene".into(), look_text)]);
    assert!(verdict.diagnostics.is_empty(), "{:?}", verdict.diagnostics);
    let part = exact_game_scene_text::look_part(&desc, &verdict).expect("the look part");
    let rows = exact_game_core::LookPart::decode(&exact_game_core::data::encode(&part))
        .unwrap()
        .read::<exact_game_plant_life::tuning::Tuning>(digest)
        .expect("the saved look rows");
    sim.lend_look_rows(std::rc::Rc::new(rows));

    let size = Size {
        width: 1024.0,
        height: 640.0,
    };
    let mut view = View::new(ViewId(0), size, 1.0).lit();
    let mut modules: Vec<(String, Vec<Vec<VertexLayout>>)> = Vec::new();
    let mut handles: BTreeMap<u32, usize> = BTreeMap::new();
    let mut record_frame = |renderer: &mut Renderer, sim: &mut Sim, view: &mut View| {
        let target = PresentTarget::Surface {
            surface: SurfaceId(0),
            texture: Handle::new(0, 1),
        };
        renderer.advance(sim, &mut [view], 1, &Settings::default());
        let frame = renderer.frame(sim, view, 1.0, target);
        for cmd in &frame.commands {
            match cmd {
                GpuCmd::CreateShaderModule(handle, code, _) => {
                    let bytes = &frame.bytes[code.offset as usize..][..code.length as usize];
                    let text = String::from_utf8(bytes.to_vec()).expect("utf8 wgsl");
                    handles.insert(handle.index, modules.len());
                    modules.push((text, Vec::new()));
                }
                GpuCmd::CreateRenderPipeline(_, desc) => {
                    if let Some(&idx) = handles.get(&desc.shader.index) {
                        let layouts = &mut modules[idx].1;
                        if !layouts.contains(&desc.vertices) {
                            layouts.push(desc.vertices.clone());
                        }
                    }
                }
                _ => {}
            }
        }
    };

    let send_cmd = |sim: &mut Sim, cmd: Command| {
        sim.input(InputEvent {
            at: sim.tick(),
            player: Player(0),
            kind: InputKind::Message(Inbound {
                topic: COMMAND.into(),
                payload: data::encode(&cmd),
            }),
        })
        .unwrap();
    };
    let send_style = |sim: &mut Sim, style: ViewStyle| {
        sim.input(InputEvent {
            at: sim.tick(),
            player: Player(0),
            kind: InputKind::Message(Inbound {
                topic: STYLE.into(),
                payload: data::encode(&style),
            }),
        })
        .unwrap();
    };
    let tap = |sim: &mut Sim, action: &str| {
        sim.input(InputEvent {
            at: sim.tick(),
            player: Player(0),
            kind: InputKind::Pressed(action.into()),
        })
        .unwrap();
    };

    // Frame 1: Daytime ArtPass + planting burst particles (Alpha) + HUD bars
    send_cmd(&mut sim, Command::Act);
    record_frame(&mut renderer, &mut sim, &mut view);

    // Frame 2: Watering particles (Alpha droplet) + HUD Shop overlay open
    send_cmd(&mut sim, Command::Water);
    tap(&mut sim, "shop");
    record_frame(&mut renderer, &mut sim, &mut view);

    // Frame 3: Grow to ripe + Harvest burst particles (Additive sparkle)
    send_cmd(&mut sim, Command::Away(60 * 30));
    record_frame(&mut renderer, &mut sim, &mut view);
    send_cmd(&mut sim, Command::Act);
    record_frame(&mut renderer, &mut sim, &mut view);

    // Frame 4: Nighttime (clustered Lamp point lights + firefly stream) + Storybook (Outline)
    send_cmd(&mut sim, Command::Away(450 * 30));
    send_style(
        &mut sim,
        ViewStyle {
            look: VisualLook::Storybook as u8,
            closeup: false,
        },
    );
    record_frame(&mut renderer, &mut sim, &mut view);

    // Frame 5: Golden hour + Storm rain streaks
    send_cmd(&mut sim, Command::Away(5_400 * 30));
    send_style(
        &mut sim,
        ViewStyle {
            look: VisualLook::GoldenHour as u8,
            closeup: false,
        },
    );
    record_frame(&mut renderer, &mut sim, &mut view);

    let table = renderer
        .shader_table(|text| shader_key(text).expect("shader key"))
        .expect("shader table");
    let mut ledger = Vec::new();
    for (text, layouts) in &modules {
        for vertices in layouts {
            ledger.push(ShaderRequest {
                source_sha256: sha256(text.as_bytes()),
                wgsl: text,
                vertices,
            });
        }
    }
    let game_ledger: GameShaderLedger<'_> = [("plant-life", ledger)].into();

    #[cfg(target_os = "macos")]
    let bake_target = GameTarget::Metal(MetalTarget::MacOs, MetalMathMode::DefaultFast);
    #[cfg(target_os = "linux")]
    let bake_target = GameTarget::Vulkan(
        exact_gpu_bake::SpirvValidator::open(
            std::env::var_os("EXACT_SPIRV_VAL").unwrap_or_else(|| "spirv-val".into()),
        )
        .expect("spirv-val"),
    );

    let manifest = bake_game(&game_ledger, "plant-life", &bake_target).expect("bake_game");
    let mut bundle = table.encode();
    bundle.extend_from_slice(&manifest);

    let out =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/art/plant-life.shaders");
    std::fs::create_dir_all(out.parent().unwrap()).expect("create target/art");
    std::fs::write(&out, &bundle).expect("write plant-life.shaders");
    eprintln!(
        "baked {} shader modules ({} pipeline layouts) -> {} ({} bytes)",
        modules.len(),
        modules.iter().map(|(_, l)| l.len()).sum::<usize>(),
        out.display(),
        bundle.len()
    );
}
