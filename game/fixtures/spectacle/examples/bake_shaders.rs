//! Bakes Exact3 Spectacle's native Metal shader bundle (`ShaderKeys` + `MetalManifest`)
//! for `ios` (device `air64-apple-ios16.0`), `ios-sim` (`air64-apple-ios16.0-simulator`),
//! or `macos` (`macosx13.0`), capturing every shader module and vertex layout across all
//! six showstopper scenes and post-processing configurations.
//!
//! Usage:
//!   cargo run --offline --manifest-path game/Cargo.toml -p exact-game-spectacle \
//!     --example bake_shaders -- <ios|ios-sim|macos> <out-path>
#![forbid(unsafe_code)]

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("bake_shaders requires macOS with Xcode Metal toolchain");
}

#[cfg(target_os = "macos")]
fn main() {
    use exact_game_core::{Settings, Sim, Size, View, ViewId};
    use exact_game_render_core::Renderer;
    use exact_game_spectacle::{hud::SAY, producers, Args, SpectacleGame, IDENTITY, SEED};
    use exact_gpu_bake::{bake_game, shader_key, GameShaderLedger, GameTarget, ShaderRequest};
    use exact_gpu_device::{
        Capabilities, Command as GpuCmd, Handle, PresentTarget, SurfaceId, VertexLayout,
    };
    use exact_gpu_manifest::{sha256, MetalMathMode, MetalTarget};
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    let args: Vec<String> = std::env::args().skip(1).collect();
    let target_name = args.first().map(String::as_str).unwrap_or("ios");
    let metal_target = match target_name {
        "ios" => MetalTarget::Ios,
        "ios-sim" | "ios-simulator" => MetalTarget::IosSimulator,
        "macos" => MetalTarget::MacOs,
        other => panic!("unknown metal target {other:?}; pass ios, ios-sim, or macos"),
    };
    let out = args.get(1).map(PathBuf::from).unwrap_or_else(|| {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join(format!("target/spectacle-{target_name}.shaders"))
    });

    let mut renderer = Renderer::new(Capabilities::default(), 1, IDENTITY.logic);
    renderer
        .record_selections()
        .expect("record shader selections");
    producers(&mut renderer);

    let mut sim = Sim::new::<SpectacleGame>(Args::default(), SEED, IDENTITY).expect("sim");
    let mut view = View::new(
        ViewId(0),
        Size {
            width: 393.0,
            height: 852.0,
        },
        3.0,
    )
    .lit();

    let mut modules: Vec<(String, Vec<Vec<VertexLayout>>)> = Vec::new();
    let mut handles: BTreeMap<u32, usize> = BTreeMap::new();
    let mut capture = |renderer: &mut Renderer, sim: &mut Sim, view: &mut View, ticks: u64| {
        renderer.advance(sim, &mut [view], ticks, &Settings::default());
        let target = PresentTarget::Surface {
            surface: SurfaceId(0),
            texture: Handle::new(0, 1),
        };
        let frame = renderer.frame(sim, view, 0.5, target);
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

    // Scene 0: Lantern Dusk Valley (GI ON + rays ON, GI OFF, rays OFF, Night, + Lantern)
    capture(&mut renderer, &mut sim, &mut view, 6);
    sim.send(SAY, "act".to_string()).unwrap();
    capture(&mut renderer, &mut sim, &mut view, 2);
    sim.send(SAY, "toggle_gi".to_string()).unwrap();
    capture(&mut renderer, &mut sim, &mut view, 2);
    sim.send(SAY, "toggle_gi".to_string()).unwrap();
    sim.send(SAY, "toggle_rays".to_string()).unwrap();
    capture(&mut renderer, &mut sim, &mut view, 2);
    sim.send(SAY, "toggle_rays".to_string()).unwrap();
    sim.send(SAY, "time".to_string()).unwrap();
    capture(&mut renderer, &mut sim, &mut view, 2);

    // Scene 1: Storm Harbor (Calm -> Swell -> Storm + crate drop splashes)
    sim.send(SAY, "scene 1".to_string()).unwrap();
    capture(&mut renderer, &mut sim, &mut view, 30);
    sim.send(SAY, "act".to_string()).unwrap();
    capture(&mut renderer, &mut sim, &mut view, 10);
    sim.send(SAY, "sea".to_string()).unwrap();
    capture(&mut renderer, &mut sim, &mut view, 4);
    sim.send(SAY, "sea".to_string()).unwrap();
    capture(&mut renderer, &mut sim, &mut view, 4);

    // Scene 2: Demolition Yard (intact, early shockwave + active detonation + plumes + scorch, rebuild)
    sim.send(SAY, "scene 2".to_string()).unwrap();
    capture(&mut renderer, &mut sim, &mut view, 2);
    sim.send(SAY, "act".to_string()).unwrap();
    capture(&mut renderer, &mut sim, &mut view, 3);
    capture(&mut renderer, &mut sim, &mut view, 12);
    sim.send(SAY, "reset".to_string()).unwrap();
    capture(&mut renderer, &mut sim, &mut view, 2);

    // Scene 3: Wind Pavilion (XPBD cloth banners + ropes + bouncing jellies + wind gust + drop jelly)
    sim.send(SAY, "scene 3".to_string()).unwrap();
    capture(&mut renderer, &mut sim, &mut view, 36);
    sim.send(SAY, "act".to_string()).unwrap();
    capture(&mut renderer, &mut sim, &mut view, 6);
    sim.send(SAY, "secondary".to_string()).unwrap();
    capture(&mut renderer, &mut sim, &mut view, 6);

    // Scene 4: Cliff Citadel (gothic town, falls Cascade + Masonry effects, cloud deck, fires/smoke)
    sim.send(SAY, "scene 4".to_string()).unwrap();
    capture(&mut renderer, &mut sim, &mut view, 18);
    sim.send(SAY, "act".to_string()).unwrap();
    capture(&mut renderer, &mut sim, &mut view, 10);
    sim.send(SAY, "secondary".to_string()).unwrap();
    capture(&mut renderer, &mut sim, &mut view, 4);

    // Scene 5: Beechwood (the wood under its own cascades, lit mist, and a gust's flurry)
    sim.send(SAY, "scene 5".to_string()).unwrap();
    capture(&mut renderer, &mut sim, &mut view, 4);
    sim.send(SAY, "act".to_string()).unwrap();
    capture(&mut renderer, &mut sim, &mut view, 30);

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
    let game_ledger: GameShaderLedger<'_> = [("spectacle", ledger)].into();
    let manifest = bake_game(
        &game_ledger,
        "spectacle",
        &GameTarget::Metal(metal_target, MetalMathMode::DefaultFast),
    )
    .expect("bake_game metal manifest");

    let mut bundle = table.encode();
    bundle.extend_from_slice(&manifest);
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent).expect("create shader bundle output dir");
    }
    std::fs::write(&out, &bundle).expect("write baked shader bundle");
    eprintln!(
        "baked {} Spectacle Metal shader modules ({} pipeline layouts) for {target_name} -> {} ({} bytes)",
        modules.len(),
        modules.iter().map(|(_, l)| l.len()).sum::<usize>(),
        out.display(),
        bundle.len()
    );
}
