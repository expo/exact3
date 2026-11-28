//! What a product weighs and costs to launch on arm64 macOS: Hello as a release executable
//! on each engine by one recipe, its stripped bytes, its bytes by crate from the link map,
//! and launch to the first acknowledged frame in retired instructions, microseconds and
//! peak footprint; and the text-free container products' bytes.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

const WARMUPS: usize = 2;
const READINGS: usize = 5;

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Relink one release example with an ld64 link map and return the map's path.
fn linked(package: &str, example: &str, dir: &Path) -> PathBuf {
    let map = dir.join(format!("{example}.map"));
    let status = Command::new(env!("CARGO"))
        .current_dir(workspace())
        .args([
            "rustc",
            "--release",
            "--quiet",
            "-p",
            package,
            "--example",
            example,
        ])
        .args(["--", "-C"])
        .arg(format!("link-arg=-Wl,-map,{}", map.display()))
        .status()
        .unwrap();
    assert!(status.success(), "building {example} failed");
    map
}

/// The crate a symbol belongs to: the first crate root of a v0 or legacy mangled name.
fn crate_of(symbol: &str) -> Option<String> {
    let s = symbol.strip_prefix('_').unwrap_or(symbol);
    let digits = |t: &str| t.bytes().take_while(u8::is_ascii_digit).count();
    if let Some(rest) = s.strip_prefix("_ZN") {
        let n = digits(rest);
        let len: usize = rest[..n].parse().ok()?;
        return rest.get(n..n + len).map(str::to_owned);
    }
    let rest = s.strip_prefix("_R")?;
    let at = rest.find('C')?;
    let mut t = &rest[at + 1..];
    if let Some(after) = t.strip_prefix('s') {
        t = &after[after.find('_')? + 1..];
    }
    let n = digits(t);
    let len: usize = t[..n].parse().ok()?;
    let t = t[n..].strip_prefix('_').unwrap_or(&t[n..]);
    t.get(..len).map(str::to_owned)
}

/// Symbol bytes by crate: by the crate of the object that holds the symbol, which for a
/// generic is the crate that instantiated it; in the example's own object, by the symbol's
/// mangled crate root; outside Rust, by the library's file.
fn families(map: &str) -> BTreeMap<String, u64> {
    let mut objects = BTreeMap::new();
    let mut out = BTreeMap::new();
    let mut section = "";
    for line in map.lines() {
        if let Some(name) = line.strip_prefix("# ").filter(|n| n.ends_with(':')) {
            section = name;
            continue;
        }
        let Some(rest) = line
            .strip_prefix('[')
            .or_else(|| line.split_once('[').map(|p| p.1))
        else {
            continue;
        };
        let Some((index, name)) = rest.split_once(']') else {
            continue;
        };
        let Ok(index) = index.trim().parse::<u32>() else {
            continue;
        };
        if section.starts_with("Object files") {
            objects.insert(index, object_crate(name.trim()));
        } else if section.starts_with("Symbols") {
            let size = line.split_whitespace().nth(1).unwrap_or("0x0");
            let size = u64::from_str_radix(size.trim_start_matches("0x"), 16).unwrap_or(0);
            let family = match objects.get(&index) {
                Some(Some(c)) => c.clone(),
                _ => crate_of(name.trim()).unwrap_or_else(|| "(example)".into()),
            };
            *out.entry(family).or_default() += size;
        }
    }
    out
}

/// The crate an object belongs to, from `<example>-<hash>.<crate>-<hash>.…` or a library
/// file; `None` for the example's own object.
fn object_crate(path: &str) -> Option<String> {
    let file = path.rsplit('/').next().unwrap_or(path);
    if path == "linker synthesized" {
        return Some("(linker)".into());
    }
    if file.contains("compiler_builtins") {
        return Some("compiler_builtins".into());
    }
    if let Some(lib) = file.strip_suffix(".tbd") {
        return Some(lib.to_owned());
    }
    let (_, rest) = file.split_once('.')?;
    let (name, after) = rest.split_once('-')?;
    (!name.contains('.') && after.contains(".rcgu.o")).then(|| name.to_owned())
}

/// The platform's `time -l` report of one run: instructions retired by the whole process
/// and its peak footprint, with what the launcher printed.
fn timed(exe: &Path, args: &[&str]) -> (u64, u64, String) {
    let out = Command::new("/usr/bin/time")
        .arg("-l")
        .arg(exe)
        .args(args)
        .output()
        .unwrap();
    assert!(out.status.success(), "{} failed", exe.display());
    let report = String::from_utf8_lossy(&out.stderr);
    let field = |name: &str| -> u64 {
        let line = report.lines().find(|l| l.trim_end().ends_with(name));
        let line = line.unwrap_or_else(|| panic!("no {name} in {report}"));
        line.split_whitespace().next().unwrap().parse().unwrap()
    };
    let printed = String::from_utf8(out.stdout).unwrap();
    (
        field("instructions retired"),
        field("peak memory footprint"),
        printed,
    )
}

/// Launch readings after warm-ups: `main` to the acknowledged first frame with the engine
/// alive, and the whole process (which destroys nothing) above a run that returns at
/// once, in instructions and peak footprint.
fn launch(exe: &Path) -> serde_json::Value {
    let mut main = vec![];
    let mut ns = vec![];
    let mut whole = vec![];
    let mut peak = vec![];
    let mut base = vec![];
    let mut base_peak = vec![];
    for i in 0..WARMUPS + READINGS {
        let (instructions, footprint, printed) = timed(exe, &[]);
        let (empty, empty_peak, _) = timed(exe, &["baseline"]);
        if i < WARMUPS {
            continue;
        }
        let r: serde_json::Value = serde_json::from_str(printed.trim()).unwrap();
        main.push(r["engine_instructions"].as_u64().unwrap());
        ns.push(r["main_to_frame_ns"].as_u64().unwrap());
        whole.push(instructions);
        peak.push(footprint);
        base.push(empty);
        base_peak.push(empty_peak);
    }
    let range = |mut v: Vec<u64>| {
        v.sort_unstable();
        serde_json::json!({"min": v[0], "median": v[v.len() / 2], "max": v[v.len() - 1]})
    };
    let above: Vec<u64> = whole.iter().zip(&base).map(|(a, b)| a - b).collect();
    let peak_above: Vec<u64> = peak.iter().zip(&base_peak).map(|(a, b)| a - b).collect();
    serde_json::json!({
        "main_to_frame_instructions": range(main),
        "main_to_frame_ns": range(ns),
        "process_instructions": range(whole),
        "process_instructions_above_baseline": range(above),
        "peak_footprint": range(peak),
        "peak_footprint_above_baseline": range(peak_above),
    })
}

#[test]
#[ignore = "builds and runs release products on arm64 macOS"]
fn hello_and_text_free_products_on_both_engines() {
    assert!(
        cfg!(all(target_os = "macos", target_arch = "aarch64")),
        "the product readings are arm64 macOS executables; run on that host"
    );
    let dir = workspace().join("target/core-cost");
    std::fs::create_dir_all(&dir).unwrap();
    let status = Command::new(env!("CARGO"))
        .current_dir(workspace())
        .args([
            "build",
            "--release",
            "--quiet",
            "-p",
            "exact-core-cost",
            "--examples",
        ])
        .status()
        .unwrap();
    assert!(status.success());
    let examples = workspace().join("target/release/examples");
    for (package, example, launcher) in [
        ("exact-core-cost", "hello_core", Some("launch_core")),
        ("exact-core-cost", "hello_interim", Some("launch_interim")),
        ("exact-core-link", "product_flex", None),
        ("exact-core-link", "product_scroll", None),
    ] {
        let map = std::fs::read(linked(package, example, &dir)).unwrap();
        // A map can hold symbol names that are not UTF-8; their bytes still count.
        let map = String::from_utf8_lossy(&map);
        let bytes = examples.join(example).metadata().unwrap().len();
        let mut by: Vec<_> = families(&map).into_iter().collect();
        by.sort_by_key(|f| std::cmp::Reverse(f.1));
        let launch = launcher.map(|l| launch(&examples.join(l)));
        let line = serde_json::json!({"product": example, "stripped_bytes": bytes,
            "families": by, "launch": launch});
        println!("PRODUCT {line}");
        if example == "hello_core" {
            assert!(
                bytes <= 2_000_000,
                "hello on the core is {bytes} B, over 2,000,000 B"
            );
        }
    }
}

#[test]
fn a_mangled_name_names_its_crate() {
    let v0 = "__RNvMs_Cs806MvEgis8r_10exact_coreNtB5_11CoreSession3run";
    assert_eq!(crate_of(v0).as_deref(), Some("exact_core"));
    let legacy = "__ZN12exact_kernel5style4test17h0123456789abcdefE";
    assert_eq!(crate_of(legacy).as_deref(), Some("exact_kernel"));
    assert_eq!(crate_of("_memcpy"), None);
    let object = "/t/hello-0a.exact_core-1b2c3d4e5f607182.exact_core.4f-cgu.0.rcgu.o.rcgu.o";
    assert_eq!(object_crate(object).as_deref(), Some("exact_core"));
    assert_eq!(object_crate("/t/hello-0a.hello.4f-cgu.0.rcgu.o"), None);
}
