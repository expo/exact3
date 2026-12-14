//! `LLP 1221.000` D3.1 (`P18`, `1187/no-translator-shipped`): a native release
//! binary linking `exact-game-post` ships zero `naga` symbols in its pre-strip
//! link map and zero WGSL source strings when built with `--cfg exact_baked_shaders`.
#![cfg(not(target_arch = "wasm32"))]

const WGSL_MARKERS: &[&str] = &[
    "struct PostPayload",
    "var scene_filter: sampler",
    "post_srgb_to_linear",
    "post_linear_to_srgb",
    "fn effect(colour: vec4f",
    "@group(1) @binding(0) var<storage, read> post_payloads",
];

fn check_link_map(map: &str) -> Result<(), String> {
    for line in map.lines() {
        if line.contains("libnaga") || line.contains("4naga") || line.contains("naga::") {
            return Err(format!(
                "found naga symbol/object in release link map: {line}"
            ));
        }
    }
    Ok(())
}

fn check_binary_wgsl(bytes: &[u8]) -> Result<(), String> {
    for marker in WGSL_MARKERS {
        if bytes.windows(marker.len()).any(|w| w == marker.as_bytes()) {
            return Err(format!(
                "found WGSL source string `{marker}` in release binary"
            ));
        }
    }
    Ok(())
}

#[test]
fn seeded_link_map_with_naga_is_refused() {
    assert!(check_link_map("0x1000 0x20 libexact_game_post.rlib(post.o)").is_ok());
    for bad in [
        "0x1000 0x20 /t/deps/libnaga-abc.rlib(naga.o):(.text)",
        "0x1000 0x20 _ZN4naga5front4wgsl9parse_str17h1234E",
    ] {
        assert!(
            check_link_map(bad).is_err(),
            "accepted seeded naga line: {bad}"
        );
    }
}

#[test]
fn seeded_binary_with_wgsl_source_is_refused() {
    assert!(check_binary_wgsl(b"plain binary bytes with no shader text").is_ok());
    for marker in WGSL_MARKERS {
        let seeded = format!("prefix {marker} suffix");
        assert!(
            check_binary_wgsl(seeded.as_bytes()).is_err(),
            "accepted seeded WGSL marker: {marker}"
        );
    }
}

#[test]
fn release_post_binary_links_zero_naga_and_zero_wgsl() {
    let post_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let game_dir = post_dir.parent().unwrap();
    let render_core_dir = game_dir.join("render-core");
    let target_dir = game_dir.join("target/post-baked-probe");
    // Keep the probe manifest and link map at stable paths inside the target dir so
    // `CARGO_ENCODED_RUSTFLAGS` stays constant across runs instead of busting Cargo's
    // dependency fingerprint on every process id.
    let scratch = target_dir.join("probe-src");
    let src_dir = scratch.join("src");
    std::fs::create_dir_all(&src_dir).unwrap();
    let write_if_changed = |path: std::path::PathBuf, content: &[u8]| {
        if std::fs::read(&path).ok().as_deref() != Some(content) {
            std::fs::write(&path, content).unwrap();
        }
    };
    let probe_toml = format!(
        "[workspace]\n\n[package]\nname = \"post-baked-probe\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[dependencies]\nexact-game-post = {{ path = {:?} }}\nexact-game-render-core = {{ path = {:?} }}\n\n[profile.release]\noverflow-checks = true\ncodegen-units = 1\n",
        post_dir.display().to_string(),
        render_core_dir.display().to_string(),
    );
    write_if_changed(scratch.join("Cargo.toml"), probe_toml.as_bytes());
    let lock_bytes = std::fs::read(game_dir.join("Cargo.lock")).unwrap();
    write_if_changed(scratch.join("Cargo.lock"), &lock_bytes);
    write_if_changed(
        src_dir.join("main.rs"),
        br#"use exact_game_post::{post, AmbientOcclusion, Bloom, ScaledScene};
use exact_game_render_core::Renderer;

fn main() {
    let mut lit = Renderer::new(Default::default(), 1, 1);
    lit.record_selections().unwrap();
    lit.add(post!(lit; builtins, AmbientOcclusion, Bloom));
    std::hint::black_box(lit.selections());
    let mut scaled = Renderer::new(Default::default(), 1, 1);
    scaled.record_selections().unwrap();
    scaled.add(ScaledScene::default());
    std::hint::black_box(scaled.selections());
}
"#,
    );
    let map_path = target_dir.join("probe.map");
    #[cfg(target_os = "macos")]
    let map_flag = format!("-Clink-arg=-Wl,-map,{}", map_path.display());
    #[cfg(not(target_os = "macos"))]
    let map_flag = format!("-Clink-arg=-Wl,-Map={}", map_path.display());
    // Pass `--cfg=exact_baked_shaders` across the graph via constant RUSTFLAGS so
    // dependencies stay cached across runs, and pass the per-PID link-map flag only
    // to the final probe binary via `cargo rustc`.
    let output = std::process::Command::new("cargo")
        .env("CARGO_ENCODED_RUSTFLAGS", "--cfg=exact_baked_shaders")
        .env("CARGO_TARGET_DIR", &target_dir)
        .args([
            "rustc",
            "--offline",
            "--release",
            "--message-format=json-render-diagnostics",
            "--manifest-path",
            scratch.join("Cargo.toml").to_str().unwrap(),
            "--",
            &map_flag,
        ])
        .output()
        .expect("spawn cargo rustc for post-baked-probe");
    assert!(
        output.status.success(),
        "post-baked-probe release build failed:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let map_bytes = std::fs::read(&map_path).expect("read pre-strip link map");
    let map = String::from_utf8_lossy(&map_bytes);
    assert!(!map.is_empty(), "empty link map");
    check_link_map(&map).unwrap();
    let bin_path = String::from_utf8(output.stdout)
        .expect("utf8 cargo output")
        .lines()
        .filter_map(|line| line.split_once("\"executable\":\""))
        .filter_map(|(_, rest)| rest.split_once('"').map(|(path, _)| path.to_string()))
        .next_back()
        .expect("post-baked-probe executable from cargo json");
    let bin = std::fs::read(&bin_path).expect("read post-baked-probe binary");
    check_binary_wgsl(&bin).unwrap();
}
