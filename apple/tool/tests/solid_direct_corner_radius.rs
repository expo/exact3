#![cfg(target_os = "macos")]

//! Regression test for borderless `solidDirect` `SceneBox` corner radius in `Style.swift`.
//!
//! Compiles the production `apple/swift/Style.swift` for `iphonesimulator` and verifies that a
//! borderless `SceneBox` with uniform `border-radius` and no `ClipRect` retains its layer
//! `cornerRadius` and clears it when paint is removed or replaced by a bordered painted layer,
//! paired with a W1 negative-control seed.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

struct SimulatorLease {
    udid: String,
    booted_by_us: bool,
    _guard: std::sync::MutexGuard<'static, ()>,
}

static SIM_MUTEX: std::sync::Mutex<()> = std::sync::Mutex::new(());

impl Drop for SimulatorLease {
    fn drop(&mut self) {
        if self.booted_by_us {
            let _ = Command::new("xcrun")
                .args(["simctl", "shutdown", &self.udid])
                .output();
        }
    }
}

fn acquire_simulator() -> Option<SimulatorLease> {
    let guard = SIM_MUTEX.lock().unwrap_or_else(|e| e.into_inner());
    let out = Command::new("xcrun")
        .args(["simctl", "list", "devices", "available", "-j"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    let devices = json.get("devices")?.as_object()?;
    let mut runtimes: Vec<(&String, &serde_json::Value)> = devices
        .iter()
        .filter(|(rt, _)| rt.contains("iOS"))
        .collect();
    runtimes.sort_by(|a, b| b.0.cmp(a.0));
    let mut fallback_iphone: Option<String> = None;
    for (_, list) in runtimes {
        let Some(arr) = list.as_array() else {
            continue;
        };
        for dev in arr {
            if !dev
                .get("isAvailable")
                .and_then(|v| v.as_bool())
                .unwrap_or(false)
            {
                continue;
            }
            let Some(udid) = dev.get("udid").and_then(|v| v.as_str()) else {
                continue;
            };
            let state = dev.get("state").and_then(|v| v.as_str()).unwrap_or("");
            let name = dev.get("name").and_then(|v| v.as_str()).unwrap_or("");
            if state == "Booted" {
                return Some(SimulatorLease {
                    udid: udid.to_owned(),
                    booted_by_us: false,
                    _guard: guard,
                });
            }
            if fallback_iphone.is_none() && name.contains("iPhone") {
                fallback_iphone = Some(udid.to_owned());
            }
        }
    }
    let udid = fallback_iphone?;
    let boot = Command::new("xcrun")
        .args(["simctl", "boot", &udid])
        .output()
        .ok()?;
    let already_booted = !boot.status.success()
        && String::from_utf8_lossy(&boot.stderr)
            .contains("Unable to boot device in current state: Booted");
    if !boot.status.success() && !already_booted {
        return None;
    }
    let ready = Command::new("xcrun")
        .args(["simctl", "bootstatus", &udid, "-b"])
        .output()
        .ok()?;
    if !ready.status.success() {
        if !already_booted {
            let _ = Command::new("xcrun")
                .args(["simctl", "shutdown", &udid])
                .output();
        }
        return None;
    }
    Some(SimulatorLease {
        udid,
        booted_by_us: !already_booted,
        _guard: guard,
    })
}

fn sim_target() -> String {
    let swift_arch = if std::env::consts::ARCH == "aarch64" {
        "arm64"
    } else {
        "x86_64"
    };
    format!("{swift_arch}-apple-ios16.0-simulator")
}

fn compile_swift(files: &[&Path], defines: &[&str], out: &Path) {
    let sdk = String::from_utf8(
        Command::new("xcrun")
            .args(["--sdk", "iphonesimulator", "--show-sdk-path"])
            .output()
            .expect("xcrun --show-sdk-path")
            .stdout,
    )
    .unwrap();
    let target = sim_target();
    let mut cmd = Command::new("xcrun");
    cmd.args([
        "swiftc",
        "-sdk",
        sdk.trim(),
        "-target",
        &target,
        "-parse-as-library",
        "-o",
        out.to_str().unwrap(),
    ]);
    for d in defines {
        cmd.arg(format!("-D{d}"));
    }
    for f in files {
        cmd.arg(f);
    }
    let res = cmd.output().expect("swiftc");
    assert!(
        res.status.success(),
        "swiftc failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&res.stdout),
        String::from_utf8_lossy(&res.stderr)
    );
}

const SOLID_DIRECT_HARNESS: &str = r#"
import Foundation
import UIKit

typealias SceneScrollBase = UIScrollView
func isSceneScrollSurface(_ view: UIView) -> Bool { view is SceneScroll }
func hasGestureBridge(_ view: UIView) -> Bool { false }

struct ExactScenePaintOrder { var node: UInt32 = 0; var rank: Int32 = 0 }
struct ExactSceneClipRect { var x: Float = 0; var y: Float = 0; var width: Float = 0; var height: Float = 0 }
struct ExactSceneSlop { var top: Float = 0; var left: Float = 0; var bottom: Float = 0; var right: Float = 0 }
struct ExactSceneTextColour { var light: UInt32 = 0; var dark: UInt32 = 0 }
struct ExactScenePaint {
  var background_light: UInt32 = 0; var background_dark: UInt32 = 0
  var top: Float = 0; var right: Float = 0; var bottom: Float = 0; var left: Float = 0
  var top_light: UInt32 = 0; var top_dark: UInt32 = 0
  var right_light: UInt32 = 0; var right_dark: UInt32 = 0
  var bottom_light: UInt32 = 0; var bottom_dark: UInt32 = 0
  var left_light: UInt32 = 0; var left_dark: UInt32 = 0
  var top_left_x: Float = 0; var top_left_y: Float = 0
  var top_right_x: Float = 0; var top_right_y: Float = 0
  var bottom_right_x: Float = 0; var bottom_right_y: Float = 0
  var bottom_left_x: Float = 0; var bottom_left_y: Float = 0
}
enum SceneTable { case paintorder, cliprect, slop, textcolour, paint }
enum SceneFlag {
  static let pressable: UInt32 = 1 << 0
  static let editable: UInt32 = 1 << 1
}
struct ExactSceneNode {
  var node: UInt32
  var flags: UInt32
  var frame: CGRect
}
final class Snapshot {
  var nodes: [UInt32: ExactSceneNode] = [:]
  var clips: [UInt32: ExactSceneClipRect] = [:]
  var paints: [UInt32: ExactScenePaint] = [:]
  func node(_ id: UInt32) -> ExactSceneNode? { nodes[id] }
  func row<T>(_ id: UInt32, _ table: SceneTable) -> T? {
    switch table {
    case .cliprect: return clips[id] as? T
    case .paint: return paints[id] as? T
    default: return nil
    }
  }
  func parent(_ id: UInt32) -> Int64 { -1 }
  func children(_ id: UInt32) -> [UInt32] { [] }
}
final class SessionView: UIView {
  var snapshot: Snapshot? = Snapshot()
  var views: [UInt32: UIView] = [:]
  var layers: [UInt32: CALayer] = [:]
  var paintCache: [ObjectIdentifier: (ExactScenePaint, CGSize, Int)] = [:]
  var inkCache: [UInt64: UIColor] = [:]
  var paintOrderNodes = Set<UInt32>()
  func placement(_ id: UInt32) -> (UIView, CGRect)? {
    snapshot?.node(id).map { (self, $0.frame) }
  }
  func takePooledLayer() -> CALayer? { nil }
  func poolRemovedLayer(_ layer: CALayer) { layer.removeFromSuperlayer() }
  func frameLayer(_ layer: CALayer, _ rect: CGRect) { layer.frame = rect }
  func placeLayer(_ layer: CALayer, below: CALayer, in parent: CALayer) {
    parent.insertSublayer(layer, below: below)
  }
}

@main
@MainActor
struct SolidDirectCornerMain {
  static func check(_ cond: Bool, _ msg: String) {
    if !cond {
      fputs("FAIL: \(msg)\n", stderr)
      exit(2)
    }
  }

  static func main() {
    let host = SessionView(frame: CGRect(x: 0, y: 0, width: 300, height: 300))
    let s = host.snapshot!

    let box = SceneBox(frame: CGRect(x: 0, y: 0, width: 120, height: 80))
    box.host = host
    box.tag = 1
    host.views[1] = box
    host.addSubview(box)
    s.nodes[1] = ExactSceneNode(node: 1, flags: 0, frame: box.frame)

    var rounded = ExactScenePaint()
    rounded.background_light = 0x153f6aff
    rounded.background_dark = 0x153f6aff
    rounded.top_left_x = 16; rounded.top_left_y = 16
    rounded.top_right_x = 16; rounded.top_right_y = 16
    rounded.bottom_right_x = 16; rounded.bottom_right_y = 16
    rounded.bottom_left_x = 16; rounded.bottom_left_y = 16
    s.paints[1] = rounded
    host.style(1)

    check(
      box.layer.cornerRadius == 16 && box.layer.cornerCurve == .circular,
      "unclipped solidDirect SceneBox must preserve cornerRadius=16; got \(box.layer.cornerRadius)"
    )

    // Transitioning from solidDirect to a bordered painted CALayer clears view.layer.cornerRadius.
    var bordered = rounded
    bordered.top = 1; bordered.right = 1; bordered.bottom = 1; bordered.left = 1
    bordered.top_light = 0x000000ff; bordered.top_dark = 0x000000ff
    bordered.right_light = 0x000000ff; bordered.right_dark = 0x000000ff
    bordered.bottom_light = 0x000000ff; bordered.bottom_dark = 0x000000ff
    bordered.left_light = 0x000000ff; bordered.left_dark = 0x000000ff
    s.paints[1] = bordered
    host.style(1)
    check(
      box.layer.cornerRadius == 0,
      "bordered painted SceneBox without ClipRect must clear view.layer.cornerRadius; got \(box.layer.cornerRadius)"
    )

    // Restoring solidDirect reapplies cornerRadius=16, and removing paint clears it back to 0.
    s.paints[1] = rounded
    host.style(1)
    check(box.layer.cornerRadius == 16, "restored solidDirect SceneBox must have cornerRadius=16")
    s.paints[1] = nil
    host.style(1)
    check(box.layer.cornerRadius == 0, "removing paint must clear SceneBox cornerRadius")

    print("SOLID_DIRECT_CORNER_RADIUS_PASSED")
    exit(0)
  }
}
"#;

#[test]
fn solid_direct_borderless_scene_box_preserves_corner_radius_with_w1_seed() {
    let style_src = fs::read_to_string(repo_root().join("apple/swift/Style.swift")).unwrap();
    let tmp = tempfile::tempdir().unwrap();
    let style_path = tmp.path().join("Style.swift");
    let harness_path = tmp.path().join("Harness.swift");
    let bin = tmp.path().join("solid_direct_corner_radius");

    fs::write(&style_path, &style_src).unwrap();
    fs::write(&harness_path, SOLID_DIRECT_HARNESS).unwrap();
    compile_swift(&[&style_path, &harness_path], &["BOX_PAINT"], &bin);

    let seeded_style = style_src.replacen(
        "clipBoxCorners(id, nil, fallbackRadius: r)",
        "clipBoxCorners(id, nil)",
        1,
    );
    assert_ne!(
        seeded_style, style_src,
        "W1 solidDirect cornerRadius anchor must exist"
    );
    let seeded_path = tmp.path().join("StyleSeed.swift");
    let seeded_bin = tmp.path().join("solid_direct_corner_radius_seed");
    fs::write(&seeded_path, &seeded_style).unwrap();
    compile_swift(&[&seeded_path, &harness_path], &["BOX_PAINT"], &seeded_bin);

    let Some(sim) = acquire_simulator() else {
        eprintln!("no available iOS simulator; verified Swift compilation only");
        return;
    };
    let res = Command::new("xcrun")
        .args(["simctl", "spawn", &sim.udid, bin.to_str().unwrap()])
        .output()
        .expect("simctl spawn");
    let stdout = String::from_utf8_lossy(&res.stdout);
    let stderr = String::from_utf8_lossy(&res.stderr);
    assert!(
        res.status.success() && stdout.contains("SOLID_DIRECT_CORNER_RADIUS_PASSED"),
        "solidDirect cornerRadius test failed:\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );

    let seeded_res = Command::new("xcrun")
        .args(["simctl", "spawn", &sim.udid, seeded_bin.to_str().unwrap()])
        .output()
        .expect("simctl spawn seed");
    let seeded_stderr = String::from_utf8_lossy(&seeded_res.stderr);
    assert_eq!(
        seeded_res.status.code(),
        Some(2),
        "W1 seeded Style.swift wiping solidDirect cornerRadius MUST fail with exit code 2; got {:?}\nstderr:\n{seeded_stderr}",
        seeded_res.status.code()
    );
    assert!(
        seeded_stderr.contains("unclipped solidDirect SceneBox must preserve cornerRadius=16"),
        "W1 seeded failure must hit the cornerRadius assertion; stderr:\n{seeded_stderr}"
    );
}
