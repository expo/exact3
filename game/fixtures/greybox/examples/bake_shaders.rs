//! Shader bake and verification entry point for the Grey Box world table.
#![forbid(unsafe_code)]

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn main() -> Result<(), String> {
    use exact_game_bake::{
        bake_spec, verify_bundle, write_bundle, write_meta, BakeSpec, RendererKind, TargetKind,
    };
    use exact_game_greybox::{host, hosted_with_bundle_for, Args};
    use exact_game_hosted::exact_game_host::ViewFacts;
    let spec = BakeSpec {
        name: "greybox",
        renderer: RendererKind::ForPost,
        producers: host::producers,
        make_world: |caps, eager| hosted_with_bundle_for(Args::default(), None, caps, eager),
        view: ViewFacts {
            points: [272.0; 2],
            scale: 1.0,
            safe: [0.0; 4],
        },
        frames: 8,
        period_ns: 16_666_667,
        probes: &[],
        compute_shaders: None,
        render_shaders: None,
    };
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [mode, target, file] if mode == "--verify" => {
            let bundle = std::fs::read(file).map_err(|e| format!("read {file} failed: {e}"))?;
            verify_bundle(&spec, &bundle, TargetKind::parse(target)?)?;
        }
        [mode, target, file, rest @ ..] if mode == "--contract" => {
            let report = bake_spec(&spec, TargetKind::parse(target)?)?;
            match rest {
                [] => (),
                [flag, path] if flag == "--meta" => write_meta(path.as_ref(), &report)?,
                _ => return Err("expected --meta <path>".into()),
            }
            write_bundle(file.as_ref(), &report)?;
        }
        _ => {
            return Err(
                "use --contract <target> <file> [--meta <path>] or --verify <target> <file>".into(),
            )
        }
    }
    Ok(())
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn main() {}
