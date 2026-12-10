//! Bakes and verifies Vector Swarm's native Metal (macOS/iOS) or Vulkan (Linux/Android)
//! shader bundle through `exact-game-bake` (LLP 1239, LLP 1225.000 D2/D3).
//!
//! Captures:
//! - `exact-game-2d` backdrop producer shader
//! - `cull_swarm.wgsl` compute shader (`ComputeShaderDecl`)
//! - `swarm_mesh.wgsl` indirect drone render shader (`RenderShaderDecl`)
//! - `exact-gpu-painter` `PAINTER_WGSL`, `GLYPH_WGSL`, and `BLUR_WGSL` (`RenderShaderDecl`)
#![forbid(unsafe_code)]

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn main() {
    eprintln!("bake_shaders is only supported on macOS (Metal) and Linux (Vulkan)");
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
const PROBES: &[exact_game_bake::ProbeStep] = &[
    exact_game_bake::ProbeStep {
        frame: 1,
        post: "pulse",
    },
    exact_game_bake::ProbeStep {
        frame: 2,
        post: "toggle_blur",
    },
    exact_game_bake::ProbeStep {
        frame: 3,
        post: "toggle_blur",
    },
];

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn compute_decls(_caps: exact_gpu_device::Capabilities) -> Vec<exact_game_bake::ComputeShaderDecl> {
    let sel = exact_game_vector_swarm::cull_selection();
    vec![exact_game_bake::ComputeShaderDecl {
        name: sel.name,
        words: sel.words,
        wgsl: exact_game_vector_swarm::CULL_SWARM_WGSL.into(),
    }]
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn render_decls(_caps: exact_gpu_device::Capabilities) -> Vec<exact_game_bake::RenderShaderDecl> {
    let mesh = exact_game_vector_swarm::mesh_selection();
    let painter = exact_game_vector_swarm::painter_selection();
    let glyph = exact_game_vector_swarm::glyph_selection();
    let blur = exact_game_vector_swarm::blur_selection();
    vec![
        exact_game_bake::RenderShaderDecl {
            name: mesh.name,
            words: mesh.words,
            wgsl: exact_game_vector_swarm::SWARM_MESH_WGSL.into(),
            layouts: vec![vec![exact_game_vector_swarm::drone_vertex_layout()]],
        },
        exact_game_bake::RenderShaderDecl {
            name: painter.name,
            words: painter.words,
            wgsl: exact_gpu_painter::PAINTER_WGSL.into(),
            layouts: vec![vec![exact_game_vector_swarm::painter_layout()]],
        },
        exact_game_bake::RenderShaderDecl {
            name: glyph.name,
            words: glyph.words,
            wgsl: exact_gpu_painter::GLYPH_WGSL.into(),
            layouts: vec![vec![exact_game_vector_swarm::painter_layout()]],
        },
        exact_game_bake::RenderShaderDecl {
            name: blur.name,
            words: blur.words,
            wgsl: exact_gpu_painter::BLUR_WGSL.into(),
            layouts: vec![vec![]],
        },
    ]
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn bake_spec() -> exact_game_bake::BakeSpec {
    exact_game_bake::BakeSpec {
        name: "vector-swarm",
        renderer: exact_game_bake::RendererKind::Standard,
        producers: exact_game_vector_swarm::producers,
        make_world: |caps, eager| {
            exact_game_vector_swarm::hosted_with_bundle_for(
                exact_game_vector_swarm::Args::default(),
                None,
                caps,
                eager,
            )
        },
        view: exact_game_host::ViewFacts {
            points: [390.0, 844.0],
            scale: 2.0,
            safe: [0.0; 4],
        },
        frames: 4,
        period_ns: 16_666_667,
        probes: PROBES,
        compute_shaders: Some(compute_decls),
        render_shaders: Some(render_decls),
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn main() {
    let args: Vec<String> = std::env::args().collect();
    match args.get(1).map(String::as_str) {
        Some("--contract") => {
            let target_name = args.get(2).unwrap_or_else(|| {
                eprintln!("usage: bake_shaders --contract <target> <out> [--meta <path>]");
                std::process::exit(2);
            });
            let out_raw = args.get(3).unwrap_or_else(|| {
                eprintln!("usage: bake_shaders --contract <target> <out> [--meta <path>]");
                std::process::exit(2);
            });
            let mut meta: Option<std::path::PathBuf> = None;
            let mut idx = 4;
            while idx < args.len() {
                match args[idx].as_str() {
                    "--meta" => {
                        meta = Some(std::path::PathBuf::from(
                            args.get(idx + 1).expect("missing --meta <path>"),
                        ));
                        idx += 2;
                    }
                    flag => {
                        eprintln!("unexpected argument `{flag}`");
                        std::process::exit(2);
                    }
                }
            }
            let target = exact_game_bake::TargetKind::parse(target_name).unwrap_or_else(|e| {
                eprintln!("{e}");
                std::process::exit(1);
            });
            let spec = bake_spec();
            let report = exact_game_bake::bake_spec(&spec, target).unwrap_or_else(|e| {
                eprintln!("bake vector-swarm ({target_name}) failed: {e}");
                std::process::exit(1);
            });
            let out = std::path::Path::new(out_raw);
            exact_game_bake::write_bundle(out, &report).unwrap_or_else(|e| {
                eprintln!("write {} failed: {e}", out.display());
                std::process::exit(1);
            });
            if let Some(meta_path) = meta.as_deref() {
                exact_game_bake::write_meta(meta_path, &report).unwrap_or_else(|e| {
                    eprintln!("write meta {} failed: {e}", meta_path.display());
                    std::process::exit(1);
                });
            }
            eprintln!(
                "baked {} ({}) -> {} ({} bytes; {} key rows, {} shaders, {} layouts; sha256={})",
                report.world,
                report.target.name(),
                out.display(),
                report.bundle.len(),
                report.key_rows,
                report.shader_count,
                report.layout_count,
                report.bundle_sha256_hex(),
            );
        }
        Some("--verify") => {
            let target_name = args.get(2).unwrap_or_else(|| {
                eprintln!("usage: bake_shaders --verify <target> <bundle.shaders>");
                std::process::exit(2);
            });
            let path = std::path::Path::new(args.get(3).unwrap_or_else(|| {
                eprintln!("usage: bake_shaders --verify <target> <bundle.shaders>");
                std::process::exit(2);
            }));
            let target = exact_game_bake::TargetKind::parse(target_name).unwrap_or_else(|e| {
                eprintln!("{e}");
                std::process::exit(1);
            });
            let bytes = std::fs::read(path).unwrap_or_else(|e| {
                eprintln!("read {} failed: {e}", path.display());
                std::process::exit(1);
            });
            let spec = bake_spec();
            let report =
                exact_game_bake::verify_bundle(&spec, &bytes, target).unwrap_or_else(|e| {
                    eprintln!("verify {} failed: {e}", path.display());
                    std::process::exit(1);
                });
            eprintln!(
                "verified {} ({}) {}: {} key rows, {} shaders, {} layouts",
                report.world,
                report.target.name(),
                path.display(),
                report.key_rows,
                report.shader_count,
                report.layout_count,
            );
        }
        _ => {
            eprintln!("usage: bake_shaders --contract <target> <out> [--meta <path>] | --verify <target> <bundle>");
            std::process::exit(2);
        }
    }
}
