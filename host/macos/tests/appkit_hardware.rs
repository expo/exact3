//! Real macOS hardware qualification & AppKit floor measurement suite (`LLP 1252` D4/D5, `P16`).
//!
//! Marked `#[ignore]` so `cargo test -p exact-macos` stays a fast cross-platform blocking gate unit.
//! Run on macOS via:
//! `cargo test --locked -p exact-macos --test appkit_hardware -- --ignored --nocapture --test-threads=1`
#![cfg(target_os = "macos")]

use exact_macos::{build_app, MacosBuildOptions};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn run_with_probe_and_script(
    exec: &Path,
    probe_path: &Path,
    script: Option<&str>,
) -> serde_json::Value {
    let _ = fs::remove_file(probe_path);
    let mut cmd = Command::new(exec);
    cmd.args([
        "--exact-background",
        "--exact-probe",
        probe_path.to_str().unwrap(),
        "--exact-exit-after-probe",
    ]);
    if let Some(s) = script {
        cmd.args(["--exact-script", s]);
    }
    let mut child = cmd
        .spawn()
        .unwrap_or_else(|e| panic!("spawn {}: {e}", exec.display()));
    let deadline = Instant::now() + Duration::from_secs(20);
    let status = loop {
        if let Some(st) = child.try_wait().unwrap() {
            break st;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("timed out waiting for {}", exec.display());
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    assert!(status.success(), "{} exited with {status}", exec.display());
    let text = fs::read_to_string(probe_path)
        .unwrap_or_else(|e| panic!("read probe {}: {e}", probe_path.display()));
    serde_json::from_str(&text).unwrap()
}

fn run_with_probe(exec: &Path, probe_path: &Path) -> serde_json::Value {
    run_with_probe_and_script(exec, probe_path, None)
}

fn measure_memory_at_rest(exec: &Path, probe_path: &Path, settle_secs: u64) -> (u64, f64) {
    let _ = fs::remove_file(probe_path);
    let mut child = Command::new(exec)
        .args([
            "--exact-background",
            "--exact-probe",
            probe_path.to_str().unwrap(),
        ])
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !probe_path.is_file() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(
        probe_path.is_file(),
        "probe did not appear for {}",
        exec.display()
    );
    std::thread::sleep(Duration::from_secs(settle_secs));
    let pid = child.id().to_string();
    let ps = Command::new("/bin/ps")
        .args(["-o", "rss=", "-p", &pid])
        .output()
        .unwrap();
    let rss_kb: u64 = String::from_utf8_lossy(&ps.stdout)
        .trim()
        .parse()
        .unwrap_or(0);
    let foot = Command::new("/usr/bin/footprint")
        .args(["-p", &pid])
        .output()
        .ok();
    let mut footprint_mb = rss_kb as f64 / 1024.0;
    if let Some(out) = foot.filter(|o| o.status.success()) {
        let s = String::from_utf8_lossy(&out.stdout);
        for line in s.lines() {
            if let Some(idx) = line.find("phys_footprint:") {
                let rest = line[idx + "phys_footprint:".len()..].trim();
                let parts: Vec<_> = rest.split_whitespace().collect();
                if parts.len() >= 2 {
                    if let Ok(val) = parts[0].parse::<f64>() {
                        footprint_mb = match parts[1] {
                            "KB" => val / 1024.0,
                            "MB" => val,
                            "GB" => val * 1024.0,
                            _ => footprint_mb,
                        };
                    }
                }
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    (rss_kb, footprint_mb)
}

fn build_floor_app(out_dir: &Path) -> (PathBuf, PathBuf) {
    let ws = workspace_root();
    let sdk = exact_apple_tool::sdk_tool(
        "xcrun",
        &exact_apple_tool::strings(&["--sdk", "macosx", "--show-sdk-path"]),
    )
    .unwrap();
    let work = out_dir.join("floor-work");
    fs::create_dir_all(&work).unwrap();
    let clock_o = work.join("Clock.o");
    let st = Command::new("xcrun")
        .args([
            "--sdk",
            "macosx",
            "clang",
            "-target",
            "arm64-apple-macos14.0",
            "-isysroot",
            &sdk,
            "-O2",
            "-I",
            ws.join("apple/include").to_str().unwrap(),
            "-c",
            ws.join("apple/swift/Clock.c").to_str().unwrap(),
            "-o",
            clock_o.to_str().unwrap(),
        ])
        .status()
        .unwrap();
    assert!(st.success());

    let bundle = out_dir.join("Floor.app");
    let _ = fs::remove_dir_all(&bundle);
    let macos = bundle.join("Contents/MacOS");
    fs::create_dir_all(&macos).unwrap();
    let exec = macos.join("Floor");
    let bridge = work.join("FloorBridge.h");
    fs::write(&bridge, "#include \"Clock.h\"\n").unwrap();
    let st = Command::new("xcrun")
        .args([
            "--sdk",
            "macosx",
            "swiftc",
            "-parse-as-library",
            "-swift-version",
            "5",
            "-Osize",
            "-whole-module-optimization",
            "-target",
            "arm64-apple-macos14.0",
            "-sdk",
            &sdk,
            "-import-objc-header",
            bridge.to_str().unwrap(),
            "-I",
            ws.join("apple/include").to_str().unwrap(),
            "-framework",
            "AppKit",
            ws.join("host/macos/bench/floor.swift").to_str().unwrap(),
            clock_o.to_str().unwrap(),
            "-o",
            exec.to_str().unwrap(),
        ])
        .status()
        .unwrap();
    assert!(st.success());
    let _ = Command::new("/usr/bin/strip")
        .args(["-x", exec.to_str().unwrap()])
        .status();
    fs::write(
        bundle.join("Contents/Info.plist"),
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleExecutable</key><string>Floor</string>
  <key>CFBundleIdentifier</key><string>com.exact.floor</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>LSMinimumSystemVersion</key><string>14.0</string>
  <key>NSHighResolutionCapable</key><true/>
</dict></plist>"#,
    )
    .unwrap();
    let _ = Command::new("/usr/bin/codesign")
        .args(["--force", "--sign", "-"])
        .arg(&bundle)
        .status();
    (bundle, exec)
}

fn zip_bytes(bundle: &Path, out_zip: &Path) -> u64 {
    let _ = fs::remove_file(out_zip);
    let st = Command::new("/usr/bin/ditto")
        .args(["-c", "-k", "--keepParent"])
        .arg(bundle)
        .arg(out_zip)
        .status()
        .unwrap();
    assert!(st.success());
    fs::metadata(out_zip).unwrap().len()
}

#[test]
#[ignore = "compiles, signs, launches, and measures real macOS .app bundles on Apple hardware (P16)"]
fn slice1a_builds_launches_and_measures_hello_appearance_and_text_against_appkit_floor() {
    let ws = workspace_root();
    let out_root = ws.join("target/macos-slice1a-qual");
    fs::create_dir_all(&out_root).unwrap();

    // 1. Build & measure AppKit floor baseline (`LLP 1158.003`).
    let (floor_bundle, floor_exec) = build_floor_app(&out_root);
    let floor_exec_bytes = fs::metadata(&floor_exec).unwrap().len();
    let floor_zip_bytes = zip_bytes(&floor_bundle, &out_root.join("Floor.zip"));
    let floor_cold = run_with_probe(&floor_exec, &out_root.join("floor-cold.json"));
    let floor_warm = run_with_probe(&floor_exec, &out_root.join("floor-warm.json"));
    let (floor_rss_3s, floor_fp_3s) =
        measure_memory_at_rest(&floor_exec, &out_root.join("floor-mem.json"), 3);

    // 2. Build & verify release `no_std` `apps/hello`.
    let hello = build_app(
        &ws.join("apps/hello"),
        &MacosBuildOptions {
            release: true,
            out_dir: Some(out_root.join("hello-release")),
            ..Default::default()
        },
    )
    .expect("build release apps/hello");
    assert!(hello.no_std, "release apps/hello must compile as no_std");
    assert!(hello.signed, "release apps/hello must be ad-hoc signed");
    let hello_zip_bytes = zip_bytes(&hello.bundle, &out_root.join("Hello.zip"));

    // Verify P9 symbol isolation on `apps/hello`.
    let nm = Command::new("/usr/bin/nm")
        .arg(&hello.executable)
        .output()
        .unwrap();
    let syms = String::from_utf8_lossy(&nm.stdout);
    for forbidden in [
        "URLCarrier",
        "GlyphTextView",
        "row_pairs",
        "collect_from_revision",
    ] {
        assert!(
            !syms.contains(forbidden),
            "apps/hello macOS binary unexpectedly links `{forbidden}` (P9)"
        );
    }

    let hello_cold = run_with_probe(&hello.executable, &out_root.join("hello-cold.json"));
    let hello_warm = run_with_probe(&hello.executable, &out_root.join("hello-warm.json"));
    assert_eq!(hello_warm["tracking_areas"].as_u64(), Some(1));
    assert_eq!(hello_warm["key_loop_rebuilds"].as_u64(), Some(0));
    let texts: Vec<_> = hello_warm["texts"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(
        texts.iter().any(|t| t.contains("Hello world")),
        "apps/hello did not present Hello world: {texts:?}"
    );
    let (hello_rss_3s, hello_fp_3s) =
        measure_memory_at_rest(&hello.executable, &out_root.join("hello-mem3.json"), 3);

    // 3. Build & verify interactive `apps/apple-appearance` (buttons, opacity, pointer-events, scroll).
    let appearance = build_app(
        &ws.join("apps/apple-appearance"),
        &MacosBuildOptions {
            release: true,
            out_dir: Some(out_root.join("apple-appearance")),
            ..Default::default()
        },
    )
    .expect("build release apps/apple-appearance");
    let app_probe = run_with_probe(&appearance.executable, &out_root.join("appearance.json"));
    assert_eq!(app_probe["tracking_areas"].as_u64(), Some(1));
    assert_eq!(app_probe["key_loop_rebuilds"].as_u64(), Some(0));
    assert!(app_probe["view_count"].as_u64().unwrap_or(0) >= 8);

    // 4. Build & verify `apps/apple-text` (styled typography + horizontal scroll strip).
    let text_app = build_app(
        &ws.join("apps/apple-text"),
        &MacosBuildOptions {
            release: true,
            out_dir: Some(out_root.join("apple-text")),
            ..Default::default()
        },
    )
    .expect("build release apps/apple-text");
    let text_probe = run_with_probe(&text_app.executable, &out_root.join("apple-text.json"));
    assert_eq!(text_probe["tracking_areas"].as_u64(), Some(1));
    assert_eq!(text_probe["key_loop_rebuilds"].as_u64(), Some(0));
    assert!(text_probe["view_count"].as_u64().unwrap_or(0) >= 6);

    eprintln!(
        "\n=== LLP 1252 Slice 1a macOS Hardware Measurements ===\n\
         AppKit Floor: exec={floor_exec_bytes} B, zip={floor_zip_bytes} B, cold={:.1} ms, warm={:.1} ms, rss@3s={} KB, footprint@3s={floor_fp_3s:.1} MB\n\
         apps/hello  : exec={} B, zip={hello_zip_bytes} B, cold={:.1} ms, warm={:.1} ms, rss@3s={} KB, footprint@3s={hello_fp_3s:.1} MB (no_std={}, piece={}, tracking_areas={}, key_loop_rebuilds={})\n\
         apple-appear: exec={} B, views={}, tracking_areas={}, key_loop_rebuilds={}, warm={:.1} ms (piece={}, cat={})\n\
         apple-text  : exec={} B, views={}, tracking_areas={}, key_loop_rebuilds={}, warm={:.1} ms (piece={}, cat={})\n",
        floor_cold["launch_ms"].as_f64().unwrap_or(-1.0),
        floor_warm["launch_ms"].as_f64().unwrap_or(-1.0),
        floor_rss_3s,
        hello.executable_bytes,
        hello_cold["launch_ms"].as_f64().unwrap_or(-1.0),
        hello_warm["launch_ms"].as_f64().unwrap_or(-1.0),
        hello_rss_3s,
        hello.no_std,
        hello.piece,
        hello_warm["tracking_areas"],
        hello_warm["key_loop_rebuilds"],
        appearance.executable_bytes,
        app_probe["view_count"],
        app_probe["tracking_areas"],
        app_probe["key_loop_rebuilds"],
        app_probe["launch_ms"].as_f64().unwrap_or(-1.0),
        appearance.piece,
        appearance.catalogue,
        text_app.executable_bytes,
        text_probe["view_count"],
        text_probe["tracking_areas"],
        text_probe["key_loop_rebuilds"],
        text_probe["launch_ms"].as_f64().unwrap_or(-1.0),
        text_app.piece,
        text_app.catalogue,
    );
}

#[test]
#[ignore = "compiles, signs, launches, and benchmarks Slice 1b apps (tier2-text, apple-fields, virtualized list) on Apple hardware (P16)"]
fn slice1b_verifies_tier2_exgl_fields_and_virtualized_list_work_laws() {
    let ws = workspace_root();
    let out_root = ws.join("target/macos-slice1b-qual");
    fs::create_dir_all(&out_root).unwrap();

    // 1. Tier-2 inline text (9 scripts + EXGL v3 + auto-promotion).
    let tier2 = build_app(
        &ws.join("apps/tier2-text"),
        &MacosBuildOptions {
            release: true,
            out_dir: Some(out_root.join("tier2-text")),
            ..Default::default()
        },
    )
    .expect("build release apps/tier2-text");
    let tier2_probe =
        run_with_probe_and_script(&tier2.executable, &out_root.join("tier2.json"), Some("tab"));
    assert_eq!(tier2_probe["tracking_areas"].as_u64(), Some(1));
    assert_eq!(tier2_probe["key_loop_rebuilds"].as_u64(), Some(1));
    let glyph_views = tier2_probe["script"]["glyph_views"].as_u64().unwrap_or(0);
    assert!(
        glyph_views >= 10,
        "expected >= 10 MacGlyphTextView instances in apps/tier2-text, got {glyph_views}"
    );

    // 2. Fields & placeholder hints (`apps/apple-fields`).
    let fields = build_app(
        &ws.join("apps/apple-fields"),
        &MacosBuildOptions {
            release: true,
            out_dir: Some(out_root.join("apple-fields")),
            ..Default::default()
        },
    )
    .expect("build release apps/apple-fields");
    let fields_probe = run_with_probe_and_script(
        &fields.executable,
        &out_root.join("fields.json"),
        Some("press:advance;press:advance"),
    );
    assert_eq!(fields_probe["tracking_areas"].as_u64(), Some(1));
    assert_eq!(fields_probe["key_loop_rebuilds"].as_u64(), Some(0));
    assert_eq!(fields_probe["script"]["field_views"].as_u64(), Some(2));
    assert_eq!(fields_probe["script"]["steps"].as_u64(), Some(2));

    // 3. 1,000-row virtualized list benchmark app exercising cursor moves (`press`),
    //    scroll quiet-band skips, and `RowRecycle` adoption (`LLP 1251`, `LLP 1252` D3/W10).
    let bench_dir = out_root.join("list-bench-app");
    fs::create_dir_all(&bench_dir).unwrap();
    fs::write(
        bench_dir.join("app.contract"),
        r##"component ListBench:
  state cursor = 0
  state batch = 0
  action nextRow:
    cursor = cursor + 1
  action swapDataset:
    batch = batch + 1
  view:
    column width="100%" height="100%" gap=4:
      row gap=8:
        button press=nextRow testId="next":
          text `Cursor ${cursor}`
        button press=swapDataset testId="swap":
          text `Batch ${batch}`
      list virtualized=true flex=1 min-height=0 width="100%" estimated-item-height=36 testId="rows":
        for i in range(1000) key=(batch * 10000 + i):
          row height=36 padding=6 background-color=(i == cursor ? "#dceaff" : "#ffffff"):
            text `Batch ${batch} Row ${i} — subject line` font-size=13 color="#111111"
"##,
    )
    .unwrap();
    let bench = build_app(
        &bench_dir,
        &MacosBuildOptions {
            release: true,
            out_dir: Some(out_root.join("list-bench-build")),
            ..Default::default()
        },
    )
    .expect("build 1000-row virtualized list benchmark");

    // 40 cursor moves (non-Tab!) + incremental scrolls + dataset swap.
    let script = "bench-press:next:40;scroll:rows:2;scroll:rows:6;scroll:rows:12;scroll:rows:900;scroll:rows:1800;scroll-settle:rows;press:swap";
    let bench_probe = run_with_probe_and_script(
        &bench.executable,
        &out_root.join("list-bench.json"),
        Some(script),
    );
    assert_eq!(bench_probe["tracking_areas"].as_u64(), Some(1));
    assert_eq!(
        bench_probe["key_loop_rebuilds"].as_u64(),
        Some(0),
        "40 cursor moves + scrolling + dataset swap must perform 0 key-view-loop rebuilds (W10)"
    );
    let median_ms = bench_probe["script"]["median_ms"].as_f64().unwrap_or(999.0);
    let p95_ms = bench_probe["script"]["p95_ms"].as_f64().unwrap_or(999.0);
    let quiet_hits = bench_probe["scroll_quiet_hits"].as_u64().unwrap_or(0);
    let recycled = bench_probe["recycled_views"].as_u64().unwrap_or(0);
    assert!(
        median_ms < 16.0,
        "1000-row list turn median {median_ms:.3} ms exceeded 16 ms budget"
    );
    assert!(
        quiet_hits >= 1,
        "expected >= 1 quiet-band scroll skip, got {quiet_hits}"
    );
    assert!(
        recycled >= 1,
        "expected RowRecycle to adopt views on scroll/dataset swap, got {recycled}"
    );

    eprintln!(
        "\n=== LLP 1252 Slice 1b macOS Hardware Measurements ===\n\
         tier2-text  : exec={} B, glyph_views={glyph_views}, tracking_areas={}, key_loop_rebuilds={} (after 1 Tab), warm={:.1} ms\n\
         apple-fields: exec={} B, field_views={}, tracking_areas={}, key_loop_rebuilds={}, warm={:.1} ms\n\
         list-1000   : exec={} B, median={median_ms:.3} ms, p95={p95_ms:.3} ms, quiet_hits={quiet_hits}, recycled_views={recycled}, created_views={}, tracking_areas={}, key_loop_rebuilds={}\n",
        tier2.executable_bytes,
        tier2_probe["tracking_areas"],
        tier2_probe["key_loop_rebuilds"],
        tier2_probe["launch_ms"].as_f64().unwrap_or(-1.0),
        fields.executable_bytes,
        fields_probe["script"]["field_views"],
        fields_probe["tracking_areas"],
        fields_probe["key_loop_rebuilds"],
        fields_probe["launch_ms"].as_f64().unwrap_or(-1.0),
        bench.executable_bytes,
        bench_probe["created_views"],
        bench_probe["tracking_areas"],
        bench_probe["key_loop_rebuilds"],
    );
}
