//! Writes and verifies in-tree games' Vulkan shader bundles through
//! `exact-game-bake` (LLP 1183.014 N11, LLP 1225.000 D2/D3).
//!
//! Usage:
//!   bake_shaders <directory>
//!   bake_shaders --game <name> --out <bundle.shaders> [--meta <meta.txt>]
//!   bake_shaders --verify <bundle.shaders>...
#![forbid(unsafe_code)]

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[allow(dead_code)]
#[path = "../tests/hosted/bake.rs"]
mod bake;

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn find_game(name: &str) -> Result<bake::Game, String> {
    [bake::drift(), bake::greybox()]
        .into_iter()
        .find(|game| game.registered.name == name)
        .ok_or_else(|| format!("unknown game `{name}`; use drift or greybox"))
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--verify") {
        if args.len() < 2 {
            eprintln!("usage: bake_shaders --verify <bundle>...");
            std::process::exit(2);
        }
        for raw_path in &args[1..] {
            let path = std::path::Path::new(raw_path);
            let name = match path.file_stem().and_then(|s| s.to_str()) {
                Some(stem) => stem,
                None => {
                    eprintln!("{}: bundle filename must be <game>.shaders", path.display());
                    std::process::exit(1);
                }
            };
            let result = find_game(name).and_then(|game| {
                let bytes = std::fs::read(path)
                    .map_err(|e| format!("read {} failed: {e}", path.display()))?;
                bake::verify_game_bundle(&game, &bytes)
            });
            match result {
                Ok(report) => {
                    println!(
                        "{} verified ({} key rows, {} shaders, {} layouts)",
                        path.display(),
                        report.key_rows,
                        report.shader_count,
                        report.layout_count
                    );
                }
                Err(why) => {
                    eprintln!("{}: {why}", path.display());
                    std::process::exit(1);
                }
            }
        }
        return;
    }

    if args.first().map(String::as_str) == Some("--game") {
        let mut game_name: Option<String> = None;
        let mut out_path: Option<std::path::PathBuf> = None;
        let mut meta_path: Option<std::path::PathBuf> = None;
        let mut i = 0;
        while i < args.len() {
            match args[i].as_str() {
                "--game" => {
                    game_name = args.get(i + 1).cloned();
                    i += 2;
                }
                "--out" => {
                    out_path = args.get(i + 1).map(std::path::PathBuf::from);
                    i += 2;
                }
                "--meta" => {
                    meta_path = args.get(i + 1).map(std::path::PathBuf::from);
                    i += 2;
                }
                other => {
                    eprintln!("unexpected argument `{other}`");
                    std::process::exit(2);
                }
            }
        }
        let Some(name) = game_name else {
            eprintln!("missing --game <name>");
            std::process::exit(2);
        };
        let Some(out) = out_path else {
            eprintln!("missing --out <path>");
            std::process::exit(2);
        };
        let game = match find_game(&name) {
            Ok(g) => g,
            Err(why) => {
                eprintln!("{why}");
                std::process::exit(1);
            }
        };
        let report = match bake::bake_report(&game) {
            Ok(r) => r,
            Err(why) => {
                eprintln!("{why}");
                std::process::exit(1);
            }
        };
        if let Err(why) = exact_game_bake::write_bundle(&out, &report) {
            eprintln!("{why}");
            std::process::exit(1);
        }
        if let Some(meta) = meta_path {
            if let Err(why) = exact_game_bake::write_meta(&meta, &report) {
                eprintln!("{why}");
                std::process::exit(1);
            }
        }
        println!("bundle_sha256={}", report.bundle_sha256_hex());
        println!("manifest_sha256={}", report.manifest_sha256_hex());
        return;
    }

    if args.len() != 1 {
        eprintln!(
            "usage: bake_shaders <directory> | bake_shaders --game <name> --out <path> [--meta <path>] | bake_shaders --verify <bundle>..."
        );
        std::process::exit(2);
    }
    let directory = std::path::PathBuf::from(&args[0]);
    std::fs::create_dir_all(&directory).expect("create the bundle directory");
    for game in [bake::drift(), bake::greybox()] {
        let path = directory.join(format!("{}.shaders", game.registered.name));
        let report = bake::bake_report(&game).expect("bake Vulkan shader bundle");
        exact_game_bake::write_bundle(&path, &report).expect("write the game's bundle");
        println!("{} {}", path.display(), report.bundle.len());
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn main() {
    panic!("the Vulkan bundles are baked on Linux or macOS");
}
