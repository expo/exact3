//! Bakes and validates the Approaching Storm shader bundle for Metal (macOS) or
//! Vulkan + `spirv-val` (Linux) through `exact-game-bake` (LLP 1228.004 D2).
#![forbid(unsafe_code)]

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn main() {
    eprintln!("bake_shaders is only supported on macOS (Metal) and Linux (Vulkan)");
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn main() {
    use exact_game_core::{Settings, Sim, Size, View, ViewId};
    use exact_game_render_core::Renderer;
    use exact_game_storm::{producers, ApproachingStorm, StormArgs, IDENTITY};
    use exact_gpu_bake::{bake_game, shader_key, GameShaderLedger, GameTarget, ShaderRequest};
    use exact_gpu_device::{Capabilities, Command as GpuCmd, Handle, PresentTarget, SurfaceId};
    use exact_gpu_manifest::sha256;
    #[cfg(target_os = "macos")]
    use exact_gpu_manifest::{MetalMathMode, MetalTarget};
    use std::collections::HashMap;

    let mut sim = Sim::new::<ApproachingStorm>(StormArgs, 1228, IDENTITY).unwrap();
    let mut view = View::new(
        ViewId(0),
        Size {
            width: 1280.0,
            height: 720.0,
        },
        1.0,
    )
    .lit();
    let mut renderer = Renderer::for_post(Capabilities::BASE_INSTANCE, 1, 1);
    renderer
        .record_selections()
        .expect("shader selection recording");
    producers(&mut renderer);
    renderer.advance(&mut sim, &mut [&mut view], 2, &Settings::default());
    let frame = renderer.frame(
        &sim,
        &view,
        1.0,
        PresentTarget::Surface {
            surface: SurfaceId(0),
            texture: Handle::new(0, 1),
        },
    );

    let mut handles: HashMap<u32, usize> = HashMap::new();
    let mut modules: Vec<(String, Vec<Vec<exact_gpu_device::VertexLayout>>)> = Vec::new();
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
    let game_ledger: GameShaderLedger<'_> = [("storm", ledger)].into();

    #[cfg(target_os = "macos")]
    let target = GameTarget::Metal(MetalTarget::MacOs, MetalMathMode::DefaultFast);
    #[cfg(target_os = "linux")]
    let target = GameTarget::Vulkan(
        exact_gpu_bake::SpirvValidator::open(
            std::env::var_os("EXACT_SPIRV_VAL").unwrap_or_else(|| "spirv-val".into()),
        )
        .expect("spirv-val"),
    );

    let manifest = bake_game(&game_ledger, "storm", &target).expect("bake_game storm");
    let mut bundle = table.encode();
    bundle.extend_from_slice(&manifest);
    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/storm.shaders");
    std::fs::create_dir_all(out.parent().unwrap()).expect("create target dir");
    std::fs::write(&out, &bundle).expect("write storm.shaders");
    println!(
        "baked {} shader modules ({} pipeline layouts) -> {} ({} bytes)",
        modules.len(),
        modules.iter().map(|(_, l)| l.len()).sum::<usize>(),
        out.display(),
        bundle.len()
    );
}
