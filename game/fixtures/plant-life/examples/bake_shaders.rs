//! Bakes and verifies Plant Life's native Metal (macOS/iOS) or Vulkan (Linux/Android)
//! shader bundle through `exact-game-bake` (LLP 1225.000 D2/D3).
#![forbid(unsafe_code)]

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn main() {
    eprintln!("bake_shaders is only supported on macOS (Metal) and Linux (Vulkan)");
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn plant_life_spec() -> exact_game_bake::BakeSpec {
    use exact_game_bake::{BakeSpec, ProbeStep, RendererKind};
    use exact_game_host::ViewFacts;
    use exact_game_plant_life::contract_hud::{contract_producers, hosted_with_bundle_for};
    use exact_game_plant_life::Args;

    const PROBES: &[ProbeStep] = &[
        ProbeStep {
            frame: 1,
            post: "act",
        },
        ProbeStep {
            frame: 2,
            post: "water",
        },
        ProbeStep {
            frame: 3,
            post: "away 3600",
        },
        ProbeStep {
            frame: 4,
            post: "look 1",
        },
        ProbeStep {
            frame: 5,
            post: "look 2",
        },
        ProbeStep {
            frame: 6,
            post: "look 3",
        },
    ];

    BakeSpec {
        name: "plant-life",
        renderer: RendererKind::ForPost,
        producers: contract_producers,
        make_world: |caps, eager| hosted_with_bundle_for(Args::default(), None, caps, eager),
        view: ViewFacts {
            points: [390.0, 844.0],
            scale: 2.0,
            safe: [0.0; 4],
        },
        frames: 8,
        period_ns: 16_666_667,
        probes: PROBES,
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn bake_contract(target_name: &str, out: &std::path::Path, meta: Option<&std::path::Path>) {
    let target = exact_game_bake::TargetKind::parse(target_name).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(1);
    });
    let report = exact_game_bake::bake_spec(&plant_life_spec(), target).unwrap_or_else(|e| {
        eprintln!("plant-life shader bake failed: {e}");
        std::process::exit(1);
    });
    exact_game_bake::write_bundle(out, &report).unwrap_or_else(|e| {
        eprintln!("write shader bundle failed: {e}");
        std::process::exit(1);
    });
    if let Some(meta_path) = meta {
        exact_game_bake::write_meta(meta_path, &report).unwrap_or_else(|e| {
            eprintln!("write shader metadata failed: {e}");
            std::process::exit(1);
        });
    }
    println!("bundle_sha256={}", report.bundle_sha256_hex());
    println!("manifest_sha256={}", report.manifest_sha256_hex());
    eprintln!(
        "baked plant-life contract shaders ({}): {} key rows, {} modules ({} layouts) -> {} ({} bytes)",
        target.name(),
        report.key_rows,
        report.shader_count,
        report.layout_count,
        out.display(),
        report.bundle.len()
    );
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn verify_contract(target_name: &str, path: &std::path::Path) {
    let target = exact_game_bake::TargetKind::parse(target_name).unwrap_or_else(|e| {
        eprintln!("{e}");
        std::process::exit(1);
    });
    let bytes = std::fs::read(path).unwrap_or_else(|e| {
        eprintln!("read shader bundle {} failed: {e}", path.display());
        std::process::exit(1);
    });
    let report =
        exact_game_bake::verify_bundle(&plant_life_spec(), &bytes, target).unwrap_or_else(|e| {
            eprintln!("verify shader bundle {} failed: {e}", path.display());
            std::process::exit(1);
        });
    eprintln!(
        "verified {} shader bundle {} ({}): {} key rows, {} shaders, {} layouts",
        report.world,
        path.display(),
        report.target.name(),
        report.key_rows,
        report.shader_count,
        report.layout_count
    );
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("--contract") {
        let Some(target_name) = args.get(2) else {
            eprintln!("usage: bake_shaders --contract <target> <out> [--meta <path>]");
            std::process::exit(2);
        };
        let Some(out_raw) = args.get(3) else {
            eprintln!("usage: bake_shaders --contract <target> <out> [--meta <path>]");
            std::process::exit(2);
        };
        let mut meta: Option<std::path::PathBuf> = None;
        if let Some(flag) = args.get(4).map(String::as_str) {
            if flag == "--meta" {
                meta = Some(std::path::PathBuf::from(args.get(5).expect(
                    "usage: bake_shaders --contract <target> <out> [--meta <path>]",
                )));
            } else {
                eprintln!("unexpected argument `{flag}`");
                std::process::exit(2);
            }
        }
        bake_contract(target_name, std::path::Path::new(out_raw), meta.as_deref());
        return;
    }
    if args.get(1).map(String::as_str) == Some("--verify-vulkan") {
        let Some(path) = args.get(2) else {
            eprintln!("usage: bake_shaders --verify-vulkan <bundle.shaders>");
            std::process::exit(2);
        };
        verify_contract("vulkan", std::path::Path::new(path));
        return;
    }
    if args.get(1).map(String::as_str) == Some("--verify") {
        let Some(target_name) = args.get(2) else {
            eprintln!("usage: bake_shaders --verify <target> <bundle.shaders>");
            std::process::exit(2);
        };
        let Some(path) = args.get(3) else {
            eprintln!("usage: bake_shaders --verify <target> <bundle.shaders>");
            std::process::exit(2);
        };
        verify_contract(target_name, std::path::Path::new(path));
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
