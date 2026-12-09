//! Compiling Swift for the iOS Simulator, the Simulator device the probes run on, and the
//! probe runner.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

pub const SIM_TARGET: &str = "arm64-apple-ios17.0-simulator";
const RUST_SIM_TARGET: &str = "aarch64-apple-ios-sim";
/// The runtime and device type the repository's Simulator runs use.
const SIM_RUNTIME: &str = "com.apple.CoreSimulator.SimRuntime.iOS-26-5";
const SIM_DEVICE_TYPE: &str = "com.apple.CoreSimulator.SimDeviceType.iPhone-17-Pro";
const PROBE_DEADLINE: Duration = Duration::from_secs(120);

/// One behavioural probe: the package slices it links, its Swift file under
/// `betapkg_s2_apple/`, any boundary doubles beside it, the Rust core it links, and how many
/// checks it passes.
pub struct Probe {
    pub name: &'static str,
    pub dir: &'static str,
    pub slices: &'static [&'static str],
    pub swift: &'static str,
    pub support: &'static [&'static str],
    pub rust_core: Option<&'static str>,
    pub checks: usize,
}

/// One guard removed from an adapter: the edits that remove it, the probe that refuses it and
/// the message of the check that fails.
pub struct Seed {
    pub tag: &'static str,
    pub probe: &'static str,
    pub dir: &'static str,
    pub file: &'static str,
    pub edits: &'static [(&'static str, &'static str)],
    pub message: &'static str,
}

pub fn modules_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("modules/")
        .to_path_buf()
}

fn probes_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/betapkg_s2_apple")
}

pub fn name_of(path: &Path) -> String {
    path.file_name().unwrap().to_string_lossy().into_owned()
}

pub fn path_str(path: &Path) -> String {
    path.to_str().unwrap().to_string()
}

pub fn scratch(tag: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("betapkg-s2-apple-{}", std::process::id()))
        .join(tag);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

pub fn swiftc(args: &[String]) -> Result<(), String> {
    let out = Command::new("xcrun")
        .args(["--sdk", "iphonesimulator", "swiftc"])
        .args(args)
        .output()
        .map_err(|e| format!("xcrun: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).into_owned())
    }
}

pub fn swift6_args() -> Vec<String> {
    [
        "-parse-as-library",
        "-swift-version",
        "6",
        "-warnings-as-errors",
        "-target",
        SIM_TARGET,
    ]
    .map(String::from)
    .to_vec()
}

/// `-I` for a package's C headers and module map, when it has them.
pub fn include_args(dir: &str) -> Vec<String> {
    let include = modules_root()
        .join("packages")
        .join(dir)
        .join("swift/include");
    if include.is_dir() {
        vec!["-I".into(), path_str(&include)]
    } else {
        Vec::new()
    }
}

/// The directory holding the `ExactModules` module and static library, built once.
pub fn runtime_module() -> PathBuf {
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT
        .get_or_init(|| {
            let out = scratch("runtime");
            let mut args = swift6_args();
            args.extend(
                [
                    "-emit-library",
                    "-static",
                    "-emit-module",
                    "-module-name",
                    "ExactModules",
                    "-o",
                ]
                .map(String::from),
            );
            args.push(path_str(&out.join("libExactModules.a")));
            args.push(path_str(
                &modules_root().join("apple-runtime/ExactModules.swift"),
            ));
            swiftc(&args).unwrap_or_else(|e| panic!("building ExactModules failed:\n{e}"));
            out
        })
        .clone()
}

/// The package's Rust core as a static library for the Simulator, built once per crate in
/// this workspace's target directory.
fn rust_core(krate: &str) -> PathBuf {
    static BUILT: OnceLock<Mutex<HashMap<String, PathBuf>>> = OnceLock::new();
    let built = BUILT.get_or_init(Default::default);
    let mut built = built.lock().unwrap();
    if let Some(lib) = built.get(krate) {
        return lib.clone();
    }
    let target_dir = Path::new(env!("CARGO_TARGET_TMPDIR")).parent().unwrap();
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let out = Command::new(cargo)
        .args(["rustc", "--locked", "--lib", "-p", krate])
        .args(["--crate-type", "staticlib", "--target", RUST_SIM_TARGET])
        .args([
            "--message-format",
            "json-render-diagnostics",
            "--target-dir",
        ])
        .arg(target_dir)
        .env("CARGO_INCREMENTAL", "0")
        .output()
        .expect("cargo");
    assert!(
        out.status.success(),
        "building {krate} for the Simulator failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // The library is the artifact Cargo reports for the crate, wherever it wrote it.
    let name = krate.replace('-', "_");
    let lib = String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter(|m| m["reason"] == "compiler-artifact" && m["target"]["name"] == name.as_str())
        .flat_map(|m| m["filenames"].as_array().cloned().unwrap_or_default())
        .filter_map(|f| f.as_str().map(PathBuf::from))
        .find(|f| f.extension().is_some_and(|e| e == "a"))
        .unwrap_or_else(|| panic!("cargo reported no static library for {krate}"));
    built.insert(krate.to_string(), lib.clone());
    lib
}

fn simctl(args: &[&str]) -> Result<String, String> {
    let out = Command::new("xcrun")
        .arg("simctl")
        .args(args)
        .output()
        .map_err(|e| format!("simctl: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    } else {
        Err(format!(
            "simctl {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        ))
    }
}

/// A Simulator device this test created and booted; dropping it deletes it.
pub struct Device {
    id: String,
    owned: bool,
}

impl Device {
    /// A new device, or the booted one `EXACT_BETAPKG_APPLE_DEVICE` names while a probe is
    /// being written (left as it was).
    pub fn create() -> Device {
        if let Ok(id) = std::env::var("EXACT_BETAPKG_APPLE_DEVICE") {
            return Device { id, owned: false };
        }
        let name = format!("exact3-betapkg-s2-apple-{}", std::process::id());
        let id = simctl(&["create", &name, SIM_DEVICE_TYPE, SIM_RUNTIME])
            .unwrap_or_else(|e| panic!("{e}; install the iOS 26.5 runtime in Xcode Settings"));
        let device = Device { id, owned: true };
        simctl(&["boot", &device.id]).unwrap();
        simctl(&["bootstatus", &device.id, "-b"]).unwrap();
        println!("Simulator {name} ({}) on {SIM_RUNTIME}", device.id);
        device
    }

    /// Runs `exe` on the device, killed at the probe deadline.
    pub fn spawn(&self, exe: &Path) -> Result<Output, String> {
        let mut child = Command::new("xcrun")
            .args(["simctl", "spawn", &self.id])
            .arg(exe)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("simctl spawn: {e}"))?;
        let started = Instant::now();
        while child.try_wait().map_err(|e| e.to_string())?.is_none() {
            if started.elapsed() > PROBE_DEADLINE {
                let _ = child.kill();
                let out = child.wait_with_output().map_err(|e| e.to_string())?;
                return Err(format!(
                    "{} did not finish in {PROBE_DEADLINE:?}:\n{}",
                    exe.display(),
                    String::from_utf8_lossy(&out.stdout)
                ));
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        child.wait_with_output().map_err(|e| e.to_string())
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        if !self.owned {
            return;
        }
        let _ = simctl(&["shutdown", &self.id]);
        let _ = simctl(&["delete", &self.id]);
    }
}

pub fn probe_tag(probe: &Probe, what: &str) -> String {
    format!("{what}-{}", probe.name)
}

/// Compiles `probe` with its adapters (each passed through `edit` with the package directory
/// and the source's relative path), runs it on `device`, and returns the number of checks it
/// passed, or its output when it fails.
pub fn run_probe(
    device: &Device,
    probe: &Probe,
    tag: &str,
    edit: &dyn Fn(&str, &str, String) -> String,
) -> Result<usize, String> {
    let runtime = runtime_module();
    let out = scratch(&format!("probe-{tag}"));
    let slices: Vec<&crate::Slice> = probe
        .slices
        .iter()
        .map(|name| {
            crate::SLICES
                .iter()
                .find(|s| s.dir == probe.dir && s.slice == *name)
                .unwrap_or_else(|| panic!("{}: no slice {name}", probe.name))
        })
        .collect();
    let mut files =
        crate::module_sources(&slices, &out.join("src"), &|rel, s| edit(probe.dir, rel, s));
    files.push(probes_dir().join("Checks.swift"));
    files.extend(probe.support.iter().map(|s| probes_dir().join(s)));
    files.push(probes_dir().join(probe.swift));
    // Inside an app bundle the probe has a bundle identifier, which WebKit's persistent
    // data stores need; a bare executable has none.
    let bundle = out.join("Probe.app");
    std::fs::create_dir_all(&bundle).unwrap();
    std::fs::write(bundle.join("Info.plist"), PROBE_INFO_PLIST).unwrap();
    let exe = bundle.join("Probe");
    let mut args = swift6_args();
    args.extend([
        "-I".into(),
        path_str(&runtime),
        "-L".into(),
        path_str(&runtime),
    ]);
    args.push("-lExactModules".into());
    args.extend(include_args(probe.dir));
    args.extend(files.iter().map(|f| path_str(f)));
    if let Some(krate) = probe.rust_core {
        args.push(path_str(&rust_core(krate)));
    }
    args.extend(["-o".into(), path_str(&exe)]);
    swiftc(&args).map_err(|e| format!("compiling {}:\n{e}", probe.swift))?;
    let ran = device.spawn(&exe)?;
    let stdout = String::from_utf8_lossy(&ran.stdout).into_owned();
    let report = format!("{stdout}{}", String::from_utf8_lossy(&ran.stderr));
    let _ = std::fs::remove_dir_all(&out);
    if !ran.status.success() {
        // A run that ended without a failed check crashed in the last step it named.
        let failed = stdout.lines().any(|l| l.starts_with("FAIL "));
        let step = stdout
            .lines()
            .filter_map(|l| l.strip_prefix("step"))
            .last()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        return Err(match step {
            Some(step) if !failed => format!("FAIL crashed during: {step}\n{report}"),
            _ => report,
        });
    }
    stdout
        .lines()
        .find_map(|l| l.strip_prefix("passed "))
        .and_then(|n| n.trim().parse().ok())
        .ok_or(report)
}

const PROBE_INFO_PLIST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>dev.exact.betapkg.probe</string>
<key>CFBundleExecutable</key><string>Probe</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleVersion</key><string>1</string>
</dict></plist>
"#;

/// `source` with each anchor, present exactly once, replaced.
pub fn mutated(mut source: String, edits: &[(&str, &str)]) -> String {
    for (anchor, replacement) in edits {
        assert_eq!(source.matches(anchor).count(), 1, "anchor: {anchor}");
        source = source.replace(anchor, replacement);
    }
    source
}
