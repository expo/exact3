//! Compile-matrix invariant, expanded WGSL/naga scanner, linked no-`wgpu` release
//! probe, `.o` archive scan, and golden selection parity check for
//! `--cfg exact_baked_shaders` (`LLP 1224.000` D1, `LLP 1233.000` D1).
#![cfg(not(target_arch = "wasm32"))]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const FORBIDDEN_LINK_MAP_TOKENS: &[&str] = &["libnaga", "4naga", "naga::", "exact_gpu_wgpu"];

const FORBIDDEN_WGSL_MARKERS: &[&str] = &[
    "@vertex",
    "@fragment",
    "@compute",
    "@workgroup_size",
    "fn vs_main",
    "fn fs_main",
    "@group(",
    "@binding(",
    "var<uniform>",
    "var<storage",
    "fn exact_cloud_transmittance",
    "fn fx_translucency",
    "fn exact_road_elevation",
    "fn particle_picture",
    "fn sdf_box",
    "lit_payloads[",
    "exact_globals",
    "textureSampleLevel(",
    "-> vec4f",
    "-> vec3f",
    "naga::",
];

const NINE_CRATE_RLIB_PREFIXES: &[&str] = &[
    "libexact_game_render_core-",
    "libexact_game_2d-",
    "libexact_game_3d-",
    "libexact_game_mesh-",
    "libexact_game_post-",
    "libexact_game_sky-",
    "libexact_game_terrain-",
    "libexact_game_foliage-",
    "libexact_game_id_pass-",
];

fn game_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("render-core sits under game/")
        .to_path_buf()
}

fn check_link_map(map: &str) -> Result<(), String> {
    for line in map.lines() {
        for token in FORBIDDEN_LINK_MAP_TOKENS {
            if line.contains(token) {
                return Err(format!(
                    "found forbidden `{token}` symbol/object in pre-strip release link map: {line}"
                ));
            }
        }
    }
    Ok(())
}

fn check_bytes_wgsl(label: &str, bytes: &[u8]) -> Result<(), String> {
    for marker in FORBIDDEN_WGSL_MARKERS {
        if bytes.windows(marker.len()).any(|w| w == marker.as_bytes()) {
            return Err(format!("found forbidden WGSL marker `{marker}` in {label}"));
        }
    }
    Ok(())
}

/// Scans every `.o` member inside a Unix `ar` `.rlib` archive (supports both
/// GNU SVR4 and BSD `#1/<len>` extended member names).
fn scan_rlib_objects(path: &Path) -> Result<usize, String> {
    let data = fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    const MAGIC: &[u8] = b"!<arch>\n";
    if data.len() < MAGIC.len() || &data[..MAGIC.len()] != MAGIC {
        return Err(format!("{}: not a Unix ar archive", path.display()));
    }
    let mut pos = MAGIC.len();
    let mut gnu_strtab: Option<&[u8]> = None;
    let mut scanned_objects = 0usize;
    while pos + 60 <= data.len() {
        let hdr = &data[pos..pos + 60];
        if &hdr[58..60] != b"`\n" {
            return Err(format!(
                "{}: corrupt ar header at offset {pos}",
                path.display()
            ));
        }
        let raw_name = std::str::from_utf8(&hdr[0..16])
            .map_err(|e| format!("{}: invalid utf8 member name: {e}", path.display()))?
            .trim_end();
        let size_str = std::str::from_utf8(&hdr[48..58])
            .map_err(|e| format!("{}: invalid utf8 member size: {e}", path.display()))?
            .trim();
        let size: usize = size_str
            .parse()
            .map_err(|e| format!("{}: invalid member size `{size_str}`: {e}", path.display()))?;
        let body_start = pos + 60;
        let body_end = body_start
            .checked_add(size)
            .filter(|&e| e <= data.len())
            .ok_or_else(|| format!("{}: member size out of bounds at {pos}", path.display()))?;
        let body = &data[body_start..body_end];

        let (member_name, payload) = if raw_name == "//" {
            gnu_strtab = Some(body);
            (String::from("//"), &body[..0])
        } else if let Some(len_str) = raw_name.strip_prefix("#1/") {
            let name_len: usize = len_str
                .parse()
                .map_err(|e| format!("{}: bad BSD name len `{raw_name}`: {e}", path.display()))?;
            let end = name_len.min(body.len());
            let name = String::from_utf8_lossy(&body[..end])
                .trim_end_matches('\0')
                .to_string();
            (name, &body[end..])
        } else if let Some(off_str) = raw_name.strip_prefix('/') {
            if let (Ok(off), Some(tab)) = (off_str.parse::<usize>(), gnu_strtab) {
                let tail = &tab[off.min(tab.len())..];
                let end = tail
                    .iter()
                    .position(|&b| b == b'/' || b == b'\n')
                    .unwrap_or(tail.len());
                (String::from_utf8_lossy(&tail[..end]).to_string(), body)
            } else {
                (raw_name.to_string(), body)
            }
        } else {
            (raw_name.trim_end_matches('/').to_string(), body)
        };

        if member_name.ends_with(".o") {
            scanned_objects += 1;
            let label = format!(
                "{}({member_name})",
                path.file_name().unwrap_or_default().to_string_lossy()
            );
            check_bytes_wgsl(&label, payload)?;
        }

        pos = body_end + (size & 1);
    }
    if scanned_objects == 0 {
        return Err(format!(
            "{}: archive contained zero .o members",
            path.display()
        ));
    }
    Ok(scanned_objects)
}

#[test]
fn seeded_expanded_wgsl_markers_and_naga_symbols_are_refused() {
    assert!(check_link_map("0x1000 0x20 libexact_game_3d.rlib(solids.o)").is_ok());
    for token in FORBIDDEN_LINK_MAP_TOKENS {
        let line = format!("0x1000 0x20 /deps/{token}_entry.o");
        assert!(
            check_link_map(&line).is_err(),
            "accepted seeded link map token `{token}`"
        );
    }
    assert!(check_bytes_wgsl("clean.o", b"clean object payload with no shader text").is_ok());
    for marker in FORBIDDEN_WGSL_MARKERS {
        let seeded = format!("prefix {marker} suffix");
        assert!(
            check_bytes_wgsl("seeded.o", seeded.as_bytes()).is_err(),
            "accepted seeded WGSL marker `{marker}`"
        );
    }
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
        "fn wgsl_only_helper() -> &'static str { \"@vertex fn main() {}\" }\npub fn entry() -> u32 { 1 }\n",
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

/// W1 seed: raw WGSL reachable solely through a `dyn` trait-object vtable passes
/// `-D warnings` cleanly, proving why `.o`/binary scanning is mandatory alongside
/// compile-time gating (`LLP 1233.000` D1.6).
#[test]
fn seeded_dyn_vtable_wgsl_passes_warnings_but_is_refused_by_object_scan() {
    let pid = std::process::id();
    let seed_src = std::env::temp_dir().join(format!("exact-llp1233-vtable-seed-{pid}.rs"));
    let seed_bin = std::env::temp_dir().join(format!("exact-llp1233-vtable-seed-{pid}.bin"));
    fs::write(
        &seed_src,
        r#"
trait Patch {
    fn tag(&self) -> u32;
    fn wgsl(&self) -> &'static str;
}
struct Leaker;
impl Patch for Leaker {
    fn tag(&self) -> u32 { 7 }
    fn wgsl(&self) -> &'static str { "@group(0) @binding(0) var<uniform> leaked: vec4f;" }
}
#[inline(never)]
fn use_trait(p: &dyn Patch) -> u32 {
    if p.tag() == 999_999 { p.wgsl().len() as u32 } else { p.tag() }
}
fn main() {
    let leaker = Leaker;
    let obj: &dyn Patch = std::hint::black_box(&leaker);
    std::hint::black_box(use_trait(obj));
}
"#,
    )
    .expect("write vtable seed");
    let out = Command::new("rustc")
        .args([
            "--edition=2024",
            "-O",
            "--cfg",
            "exact_baked_shaders",
            "-D",
            "warnings",
            "-o",
        ])
        .arg(&seed_bin)
        .arg(&seed_src)
        .output()
        .expect("spawn rustc for vtable seed");
    assert!(
        out.status.success(),
        "vtable seed must compile cleanly under -D warnings (proving warnings alone miss it):\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let bytes = fs::read(&seed_bin).expect("read compiled vtable seed binary");
    let _ = fs::remove_file(&seed_src);
    let _ = fs::remove_file(&seed_bin);
    let err = check_bytes_wgsl("vtable-seed.bin", &bytes)
        .expect_err("object/binary scanner must refuse dyn-vtable leaked WGSL");
    assert!(err.contains("@group("), "{err}");
}

#[test]
#[ignore = "hourly multi-crate release baked-shader probe & object scan; run via game-baked-shaders-check"]
fn baked_shaders_compile_clean_and_probe_links_zero_wgsl_or_naga() {
    let root = game_root();
    let repo_root = root.parent().expect("game sits under repo root");

    // 1. All 9 render/env crates + Storm & Plant Life compile cleanly under
    //    `--cfg exact_baked_shaders -D warnings`.
    let check = Command::new("cargo")
        .current_dir(&root)
        .args([
            "check",
            "--offline",
            "--lib",
            "-p",
            "exact-game-render-core",
            "-p",
            "exact-game-2d",
            "-p",
            "exact-game-3d",
            "-p",
            "exact-game-mesh",
            "-p",
            "exact-game-post",
            "-p",
            "exact-game-sky",
            "-p",
            "exact-game-terrain",
            "-p",
            "exact-game-foliage",
            "-p",
            "exact-game-id-pass",
            "-p",
            "exact-game-storm",
            "-p",
            "exact-game-plant-life",
            "--target-dir",
        ])
        .arg(root.join("target").join("baked-warnings-check"))
        .env("RUSTFLAGS", "--cfg exact_baked_shaders -D warnings")
        .output()
        .expect("spawn cargo check across 11 crates");
    assert!(
        check.status.success(),
        "11 game crates under --cfg exact_baked_shaders -D warnings failed:\n{}",
        String::from_utf8_lossy(&check.stderr)
    );

    // 2. Build a no-wgpu release consumer probe binary linking all 9 render/env crates.
    let target_dir = root.join("target").join("baked-shader-probe");
    let scratch = target_dir.join("probe-src");
    let src_dir = scratch.join("src");
    fs::create_dir_all(&src_dir).expect("create probe src dir");
    let write_if_changed = |path: PathBuf, content: &[u8]| {
        if fs::read(&path).ok().as_deref() != Some(content) {
            fs::write(&path, content).expect("write probe file");
        }
    };

    let probe_toml = format!(
        r#"[workspace]

[package]
name = "baked-shader-probe"
version = "0.1.0"
edition = "2024"

[dependencies]
exact-game-core = {{ path = {:?} }}
exact-gpu-device = {{ path = {:?} }}
exact-game-fx = {{ path = {:?} }}
exact-game-asset = {{ path = {:?} }}
exact-game-render-core = {{ path = {:?} }}
exact-game-2d = {{ path = {:?} }}
exact-game-3d = {{ path = {:?} }}
exact-game-mesh = {{ path = {:?} }}
exact-game-post = {{ path = {:?} }}
exact-game-sky = {{ path = {:?} }}
exact-game-terrain = {{ path = {:?} }}
exact-game-foliage = {{ path = {:?} }}
exact-game-id-pass = {{ path = {:?} }}

[profile.release]
overflow-checks = true
codegen-units = 1
"#,
        root.join("core").display().to_string(),
        repo_root.join("gpu/device").display().to_string(),
        root.join("fx").display().to_string(),
        root.join("asset").display().to_string(),
        root.join("render-core").display().to_string(),
        root.join("2d").display().to_string(),
        root.join("3d").display().to_string(),
        root.join("mesh").display().to_string(),
        root.join("post").display().to_string(),
        root.join("sky").display().to_string(),
        root.join("terrain").display().to_string(),
        root.join("foliage").display().to_string(),
        root.join("id-pass").display().to_string(),
    );
    write_if_changed(scratch.join("Cargo.toml"), probe_toml.as_bytes());
    let lock_bytes = fs::read(root.join("Cargo.lock")).expect("read game/Cargo.lock");
    write_if_changed(scratch.join("Cargo.lock"), &lock_bytes);

    let shared_selections_path = root.join("render-core/tests/support/selections.rs");
    let probe_main = format!(
        r#"#[path = {:?}]
mod shared_selections;

use exact_game_core::{{
    Camera, Game, Identity, Input, Lens, Present, Read, Registration, Settings, Sim, Size, View,
    ViewId, ViewTick, World, math::Pose,
}};
use exact_game_render_core::{{
    Changes, Pass, Pipeline, Producer, Records, Registrar, Renderer, Reported, Role, Row,
    ShaderKeys, ViewMath, shader_baked_or,
}};
use exact_gpu_device::{{Capabilities, Command, Handle, PresentTarget, ShaderKey, SurfaceId}};

struct EmptyGame;
impl Game for EmptyGame {{
    type Args = ();
    fn registration() -> Registration {{
        Registration::new().list(exact_game_render_core::list())
    }}
    fn setup(_w: &mut World, _args: &()) {{}}
    fn tick(_w: &mut World, _input: &Input, _args: &()) {{}}
    fn present(_w: &Read<'_>, _p: &mut Present<'_>, _settings: &Settings) {{}}
    fn view(_w: &Read<'_>, v: &mut ViewTick<'_>) {{
        v.camera(Camera::new(Pose::IDENTITY, Lens::orthographic(10.0)));
    }}
}}

struct TimeProbe;
impl Producer for TimeProbe {{
    fn register(&mut self, r: &mut Registrar<'_>) {{
        r.name("baked-time-probe");
        r.shader_part(1, &[1]);
        r.displayed_tick();
        shader_baked_or!(r, "");
        r.pipeline(Pipeline::new(Role::DepthOnly, "vertex", &[]));
    }}
    fn sync(&mut self, _: &Changes<'_>, _: &mut Records<'_>) {{}}
    fn draw(&self, _: Role, _: &mut Pass<'_>) {{}}
    fn report(&self, _: &ViewMath, _: &mut Reported<'_>) {{}}
}}

fn check_displayed_tick_baked() {{
    let mut sim = Sim::new::<EmptyGame>((), 1, Identity::default()).expect("EmptyGame sim");
    let mut view = View::new(
        ViewId(0),
        Size {{
            width: 32.0,
            height: 32.0,
        }},
        1.0,
    );
    let mut renderer = Renderer::new(Capabilities::default(), 1, 1);
    renderer.record_selections().expect("record_selections");
    renderer.add(TimeProbe);
    let sel = renderer
        .selections()
        .into_iter()
        .next()
        .flatten()
        .expect("TimeProbe selection");
    let mut table = ShaderKeys::default();
    table.0.insert(sel, Row::new(ShaderKey([0x77; 32]), ""));
    renderer
        .install_shader_keys(table)
        .expect("install_shader_keys");
    renderer.advance(&mut sim, &mut [&mut view], 4, &Settings::default());
    let target = PresentTarget::Surface {{
        surface: SurfaceId(0),
        texture: Handle::new(0, 1),
    }};
    let frame = renderer.frame(&sim, &view, 0.5, target);
    let found = frame.commands.iter().find_map(|c| match c {{
        Command::WriteBuffer {{ bytes, .. }} if bytes.length == 352 => {{
            let at = bytes.offset as usize + 336;
            Some(std::array::from_fn::<_, 4, _>(|i| {{
                u32::from_le_bytes(frame.bytes[at + i * 4..at + i * 4 + 4].try_into().unwrap())
            }}))
        }}
        _ => None,
    }});
    assert_eq!(
        found,
        Some([3, 0, 128, 0]),
        "displayed_tick uniform under baked cfg"
    );
}}

fn main() {{
    check_displayed_tick_baked();
    let arm_path = std::env::args().nth(1).expect("arm.hex path arg");
    let arm_hex = std::fs::read_to_string(&arm_path).expect("read arm.hex");
    let rows = shared_selections::collect_golden_selections(&arm_hex);
    print!("{{}}", shared_selections::format_golden_selections(&rows));
}}
"#,
        shared_selections_path.display().to_string(),
    );
    write_if_changed(src_dir.join("main.rs"), probe_main.as_bytes());

    let map_path = target_dir.join("probe.map");
    #[cfg(target_os = "macos")]
    let map_flag = format!("-Clink-arg=-Wl,-map,{}", map_path.display());
    #[cfg(not(target_os = "macos"))]
    let map_flag = format!("-Clink-arg=-Wl,-Map={}", map_path.display());

    let build = Command::new("cargo")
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
        .expect("spawn cargo rustc for baked-shader-probe");
    assert!(
        build.status.success(),
        "baked-shader-probe release build failed:\n{}",
        String::from_utf8_lossy(&build.stderr)
    );

    // 3. Assert zero naga / exact_gpu_wgpu in pre-strip link map.
    let map_bytes = fs::read(&map_path).expect("read pre-strip link map");
    let map = String::from_utf8_lossy(&map_bytes);
    assert!(!map.is_empty(), "empty link map");
    check_link_map(&map).expect("link map clean of naga and wgpu");

    // 4. Scan all .o members inside all 9 library .rlib archives AND linked probe binary.
    let release_dir = target_dir.join("release");
    let deps_dir = release_dir.join("deps");
    let mut entries: Vec<PathBuf> = fs::read_dir(&deps_dir)
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    if let Ok(pkgs) = fs::read_dir(release_dir.join("build")) {
        for pkg in pkgs.flatten() {
            for unit in fs::read_dir(pkg.path()).into_iter().flatten().flatten() {
                for entry in fs::read_dir(unit.path().join("out"))
                    .into_iter()
                    .flatten()
                    .flatten()
                {
                    entries.push(entry.path());
                }
            }
        }
    }
    for prefix in NINE_CRATE_RLIB_PREFIXES {
        let mut matched: Vec<&PathBuf> = entries
            .iter()
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with(prefix) && n.ends_with(".rlib"))
            })
            .collect();
        matched.sort();
        assert!(
            !matched.is_empty(),
            "missing .rlib matching `{prefix}*.rlib` in {}",
            deps_dir.display()
        );
        for rlib in matched {
            let count = scan_rlib_objects(rlib).unwrap_or_else(|e| panic!("{e}"));
            assert!(count > 0);
        }
    }

    let bin_path = String::from_utf8(build.stdout)
        .expect("utf8 cargo json stdout")
        .lines()
        .filter_map(|line| line.split_once("\"executable\":\""))
        .filter_map(|(_, rest)| rest.split_once('"').map(|(path, _)| path.to_string()))
        .next_back()
        .expect("baked-shader-probe executable path from cargo json");
    let bin_bytes = fs::read(&bin_path).expect("read baked-shader-probe binary");
    check_bytes_wgsl("baked-shader-probe", &bin_bytes).expect("probe binary clean of WGSL markers");

    // 5. Execute the compiled release probe binary and verify golden Selection parity bit-for-bit.
    let run = Command::new(&bin_path)
        .arg(root.join("3d/tests/arm.hex"))
        .output()
        .expect("run baked-shader-probe");
    assert!(
        run.status.success(),
        "baked-shader-probe execution failed:\n{}",
        String::from_utf8_lossy(&run.stderr)
    );
    let actual = String::from_utf8(run.stdout).expect("utf8 probe selections");
    let golden = fs::read_to_string(root.join("render-core/tests/golden_selections.txt"))
        .expect("read golden_selections.txt");
    assert_eq!(
        actual, golden,
        "baked --release probe selections drifted from golden_selections.txt"
    );
}
