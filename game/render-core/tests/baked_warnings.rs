//! Compile-matrix invariant and W1 seed for `--cfg exact_baked_shaders -D warnings` (`LLP 1224.000` D1).

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn game_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("render-core sits under game/")
        .to_path_buf()
}

#[test]
fn baked_shader_crates_compile_with_zero_warnings() {
    let root = game_root();
    let out = Command::new("cargo")
        .current_dir(&root)
        .args([
            "check",
            "--offline",
            "--lib",
            "-p",
            "exact-game-2d",
            "-p",
            "exact-game-3d",
            "-p",
            "exact-game-render-core",
            "-p",
            "exact-game-post",
            "--target-dir",
        ])
        .arg(root.join("target").join("baked-warnings-check"))
        .env("RUSTFLAGS", "--cfg exact_baked_shaders -D warnings")
        .output()
        .expect("spawn cargo check in game/");
    assert!(
        out.status.success(),
        "game crates under --cfg exact_baked_shaders -D warnings failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn seeded_unguarded_wgsl_helper_is_refused_under_baked_shaders() {
    let seed_src = std::env::temp_dir().join(format!(
        "exact-llp1224-baked-seed-{}.rs",
        std::process::id()
    ));
    let seed_out = std::env::temp_dir().join(format!(
        "exact-llp1224-baked-seed-{}.rlib",
        std::process::id()
    ));
    fs::write(
        &seed_src,
        "fn wgsl_only_helper() -> &\x27static str { \"@vertex fn main() {}\" }\npub fn entry() -> u32 { 1 }\n",
    )
    .expect("write seed");
    let out = Command::new("rustc")
        .args([
            "--edition=2024",
            "--crate-type=lib",
            "--cfg",
            "exact_baked_shaders",
            "-D",
            "warnings",
            "-o",
        ])
        .arg(&seed_out)
        .arg(&seed_src)
        .output()
        .expect("spawn rustc");
    let _ = fs::remove_file(&seed_src);
    let _ = fs::remove_file(&seed_out);
    assert!(
        !out.status.success(),
        "seeded unguarded WGSL helper must fail -D warnings"
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains("dead_code") || stderr.contains("never used"),
        "expected dead_code error, got:\n{stderr}"
    );
}
