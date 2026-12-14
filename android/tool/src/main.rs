use exact_android_tool::{
    build, build_game, generate_world_table, preflight, verify_hybrid_apk, HybridVerifyOptions,
    Product, Result,
};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "use exact-android-tool preflight, exact-android-tool build <hello|reference> <build-directory>, exact-android-tool game <build-directory>, exact-android-tool gen-world-table <app-dir> <out-dir>, exact-android-tool gen-launch-exls <plan-file> <out-file>, exact-android-tool bake-vectors <plan-file> <out-file>, or exact-android-tool verify-hybrid <apk> [--app-dir <dir>] [--package <pkg>] [--expect-world <name> | --no-world] [--unstripped-android <so>] [--unstripped-surface <so>] [--allow-cleartext] [--expect-dynamic-colours]";

fn parse_verify_hybrid(rest: &[std::ffi::OsString]) -> Result<HybridVerifyOptions> {
    let Some(apk) = rest.first() else {
        return Err(format!("missing APK path for verify-hybrid; {USAGE}"));
    };
    let mut opts = HybridVerifyOptions {
        apk: PathBuf::from(apk),
        ..Default::default()
    };
    let mut i = 1;
    while i < rest.len() {
        let flag = rest[i].to_str().unwrap_or("");
        match flag {
            "--app-dir" => {
                i += 1;
                opts.app_dir = Some(PathBuf::from(
                    rest.get(i).ok_or("missing path after --app-dir")?,
                ));
            }
            "--package" => {
                i += 1;
                opts.package_override = Some(
                    rest.get(i)
                        .and_then(|s| s.to_str())
                        .ok_or("missing package after --package")?
                        .to_owned(),
                );
            }
            "--expect-world" => {
                i += 1;
                let name = rest
                    .get(i)
                    .and_then(|s| s.to_str())
                    .ok_or("missing world name after --expect-world")?
                    .to_owned();
                opts.world_override = Some(Some(name));
            }
            "--no-world" => {
                opts.world_override = Some(None);
            }
            "--unstripped-android" => {
                i += 1;
                opts.unstripped_android = Some(PathBuf::from(
                    rest.get(i)
                        .ok_or("missing path after --unstripped-android")?,
                ));
            }
            "--unstripped-surface" => {
                i += 1;
                opts.unstripped_surface = Some(PathBuf::from(
                    rest.get(i)
                        .ok_or("missing path after --unstripped-surface")?,
                ));
            }
            "--allow-cleartext" => {
                opts.allow_cleartext = true;
            }
            "--expect-dynamic-colours" => {
                opts.expect_dynamic_colours = true;
            }
            other => return Err(format!("unknown verify-hybrid flag {other:?}; {USAGE}")),
        }
        i += 1;
    }
    Ok(opts)
}

fn run() -> Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match args.as_slice() {
        [command] if command == "preflight" => {
            preflight()?;
            println!("Android preflight passed");
        }
        [command, directory] if command == "game" => {
            let sizes = build_game(Path::new(directory))?;
            println!(
                "{} {sizes:?}",
                Path::new(directory).join("game.apk").display()
            );
        }
        [command, product, directory] if command == "build" => {
            let product = match product.to_str() {
                Some("hello") => Product::Hello,
                Some("reference") => Product::Reference,
                _ => return Err(format!("unsupported Android product {product:?}; {USAGE}")),
            };
            let directory = Path::new(directory);
            let sizes = build(product, directory, &[])?;
            println!("{} {sizes:?}", directory.join(product.apk_name()).display());
        }
        [command, app_dir, out_dir] if command == "gen-world-table" => {
            let workspace = Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../..")
                .canonicalize()
                .map_err(|e| format!("resolve workspace: {e}"))?;
            match generate_world_table(&workspace, Path::new(app_dir), Path::new(out_dir))? {
                Some(gen) => {
                    println!("world_package={}", gen.spec.package);
                    println!("world_stem={}", gen.spec.stem);
                    println!("manifest={}", gen.manifest.display());
                }
                None => {
                    println!("world_none=1");
                }
            }
        }
        [command, plan_file, out_file] if command == "gen-launch-exls" => {
            let plan = std::fs::read(plan_file)
                .map_err(|e| format!("read plan {}: {e}", Path::new(plan_file).display()))?;
            if let Some(exls) = exact_loader::exls::encode_for_plan(&plan) {
                std::fs::write(out_file, &exls)
                    .map_err(|e| format!("write exls {}: {e}", Path::new(out_file).display()))?;
                println!("exls_bytes={}", exls.len());
            } else {
                println!("exls_none=1");
            }
        }
        [command, plan_file, out_file] if command == "bake-vectors" => {
            let bytes = std::fs::read(plan_file)
                .map_err(|e| format!("read plan {}: {e}", Path::new(plan_file).display()))?;
            let plan = exact_plan::Plan::decode(&bytes)
                .map_err(|e| format!("decode plan {}: {e}", Path::new(plan_file).display()))?;
            let baked = exact_vector::bake(&plan)
                .map_err(|e| format!("bake vectors {}: {e}", Path::new(plan_file).display()))?;
            std::fs::write(out_file, &baked)
                .map_err(|e| format!("write vectors {}: {e}", Path::new(out_file).display()))?;
            println!("vectors_bytes={}", baked.len());
        }
        [command, rest @ ..] if command == "verify-hybrid" => {
            let opts = parse_verify_hybrid(rest)?;
            let sizes = verify_hybrid_apk(&opts)?;
            println!("{} {sizes:?}", opts.apk.display());
        }
        _ => return Err(format!("unsupported Android arguments {args:?}; {USAGE}")),
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("exact-android-tool: {error}");
            ExitCode::FAILURE
        }
    }
}
