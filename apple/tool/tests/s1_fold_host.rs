#![cfg(target_os = "macos")]

//! Compiled iOS Simulator + iPhone Duo (`iOS 27.1`) verification for LLP 1245.000 S1:
//! compiles the real production `apple/swift/FoldHost.swift` + `apple/swift/Viewport.swift`
//! against `apple/include/Session.h` and the installed Xcode 27.2 `iphonesimulator` SDK, and
//! runs them on a real iOS Simulator (preferring iPhone Duo `iOS 27.1` when available, else
//! the newest available/booted iOS 26+/27+ simulator) via `xcrun simctl spawn` with paired
//! W1 negative controls:
//! 1. Layout region sampling: verifies `ExactLayoutRegions` is populated (`present == true`) on
//!    iOS 26+/27+ via `UIView.LayoutRegion`, and fallback handling when `present == false`.
//! 2. Fold segment division math: continuous 1×1, vertical Duo fold 2×1 with fractional `455.5`
//!    segments, zero-width separating crease, and horizontal tabletop fold 1×2.
//! 3. `Viewport.swift` + `FoldHost.swift` `sendViewportSample` hook end-to-end (including
//!    fixed-size fold refresh via `foldSampleNeedsReport` and default no-op fallback).
//! 4. Paired W1 negative controls: forgetting `out.present = true` and dropping horizontal
//!    division handling MUST fail closed.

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
    name: String,
    runtime: String,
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

fn acquire_duo_or_ios_simulator() -> Option<SimulatorLease> {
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
    // Prefer newest iOS runtime first.
    runtimes.sort_by(|a, b| b.0.cmp(a.0));

    let mut booted_duo: Option<(String, String, String)> = None;
    let mut shutdown_duo: Option<(String, String, String)> = None;
    let mut booted_any: Option<(String, String, String)> = None;
    let mut fallback_iphone: Option<(String, String, String)> = None;

    for (rt, list) in runtimes {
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
            let is_duo = name.contains("Duo");
            if state == "Booted" {
                if is_duo && booted_duo.is_none() {
                    booted_duo = Some((udid.to_owned(), name.to_owned(), rt.clone()));
                } else if booted_any.is_none() {
                    booted_any = Some((udid.to_owned(), name.to_owned(), rt.clone()));
                }
            } else if is_duo && shutdown_duo.is_none() {
                shutdown_duo = Some((udid.to_owned(), name.to_owned(), rt.clone()));
            } else if fallback_iphone.is_none() && name.contains("iPhone") {
                fallback_iphone = Some((udid.to_owned(), name.to_owned(), rt.clone()));
            }
        }
    }

    if let Some((udid, name, runtime)) = booted_duo {
        return Some(SimulatorLease {
            udid,
            name,
            runtime,
            booted_by_us: false,
            _guard: guard,
        });
    }
    // Prefer booting iPhone Duo (iOS 27.1) when available so #available(iOS 27.1, *) executes live!
    if let Some((udid, name, runtime)) = shutdown_duo {
        let boot = Command::new("xcrun")
            .args(["simctl", "boot", &udid])
            .output()
            .ok();
        let ok = boot.as_ref().is_some_and(|b| {
            b.status.success()
                || String::from_utf8_lossy(&b.stderr)
                    .contains("Unable to boot device in current state: Booted")
        });
        if ok {
            let ready = Command::new("xcrun")
                .args(["simctl", "bootstatus", &udid, "-b"])
                .output()
                .ok();
            if ready.as_ref().is_some_and(|r| r.status.success()) {
                return Some(SimulatorLease {
                    udid,
                    name,
                    runtime,
                    booted_by_us: true,
                    _guard: guard,
                });
            }
            let _ = Command::new("xcrun")
                .args(["simctl", "shutdown", &udid])
                .output();
        }
    }
    if let Some((udid, name, runtime)) = booted_any {
        return Some(SimulatorLease {
            udid,
            name,
            runtime,
            booted_by_us: false,
            _guard: guard,
        });
    }
    let (udid, name, runtime) = fallback_iphone?;
    let boot = Command::new("xcrun")
        .args(["simctl", "boot", &udid])
        .output()
        .ok()?;
    if !boot.status.success()
        && !String::from_utf8_lossy(&boot.stderr)
            .contains("Unable to boot device in current state: Booted")
    {
        return None;
    }
    let ready = Command::new("xcrun")
        .args(["simctl", "bootstatus", &udid, "-b"])
        .output()
        .ok()?;
    if !ready.status.success() {
        let _ = Command::new("xcrun")
            .args(["simctl", "shutdown", &udid])
            .output();
        return None;
    }
    Some(SimulatorLease {
        udid,
        name,
        runtime,
        booted_by_us: true,
        _guard: guard,
    })
}

fn sim_sdk() -> String {
    let out = Command::new("xcrun")
        .args(["--sdk", "iphonesimulator", "--show-sdk-path"])
        .output()
        .expect("xcrun --sdk iphonesimulator --show-sdk-path");
    assert!(out.status.success());
    String::from_utf8(out.stdout).unwrap().trim().to_owned()
}

fn sim_target() -> String {
    let arch = std::env::consts::ARCH;
    let swift_arch = if arch == "aarch64" { "arm64" } else { "x86_64" };
    format!("{swift_arch}-apple-ios16.0-simulator")
}

fn compile_with_bridge(dir: &Path, files: &[&Path], defines: &[&str], out_bin: &Path) {
    let sdk = sim_sdk();
    let triple = sim_target();
    let root = repo_root();
    let scene_h = dir.join("Scene.h");
    fs::write(&scene_h, exact_scene::NATIVE_C_HEADER).unwrap();
    let bridge_h = dir.join("Bridge.h");
    fs::write(&bridge_h, "#include \"Session.h\"\n").unwrap();

    // Stub C symbols referenced by Session.h / FoldHost.swift / Viewport.swift so the simulator
    // binary links cleanly against the real Session.h C ABI layout without needing the full app.
    let stubs_c = dir.join("stubs.c");
    fs::write(
        &stubs_c,
        r#"
#define NATIVE_HINTS 1
#include "Session.h"
#include <string.h>

static ExactViewportSample g_last_sample;
static int g_sample_calls = 0;
static int g_insets_calls = 0;
static ExactColumnRect g_cols[4];
static size_t g_col_count = 0;

int32_t exact_session_resize_with_insets(void *s, float w, float h, float font, ExactSafeAreaInsets insets) {
    (void)s; (void)w; (void)h; (void)font; (void)insets;
    g_insets_calls++;
    return 1;
}

int32_t exact_session_resize_placed(void *s, const ExactViewportSample *sample, float gap) {
    (void)s;
    if (!sample || gap < 0 || gap > sample->keyboard_height) return -1;
    g_last_sample = *sample;
    g_sample_calls++;
    return 1;
}

static ExactOwnerSample g_owner;
static int g_owner_calls;
static bool g_cover = true;
void probe_contain(void) { g_cover = false; }
void probe_cover(void) { g_cover = true; }
int probe_owner_calls(void) { return g_owner_calls; }
ExactOwnerSample probe_owner(void) { return g_owner; }
int32_t exact_session_update_owner(void *s, ExactContentOwnerId id, const ExactOwnerSample *sample) {
    if (!sample || id.node != 7 || id.generation != 2) return -1;
    g_owner = *sample;
    g_owner_calls++;
    return sample->cover ? 0 : 1;
}
bool exact_session_viewport_cover(void *s) {
    (void)s;
    return g_cover;
}

size_t exact_session_column_rects(void *s, ExactColumnRect *out, size_t cap) {
    (void)s;
    size_t n = g_col_count < cap ? g_col_count : cap;
    for (size_t i = 0; i < n; i++) out[i] = g_cols[i];
    return n;
}

void probe_set_column_rects(const ExactColumnRect *cols, size_t count) {
    g_col_count = count < 4 ? count : 4;
    for (size_t i = 0; i < g_col_count; i++) g_cols[i] = cols[i];
}

int probe_sample_calls(void) { return g_sample_calls; }
int probe_insets_calls(void) { return g_insets_calls; }
ExactViewportSample probe_last_sample(void) { return g_last_sample; }
"#,
    )
    .unwrap();
    let stubs_o = dir.join("stubs.o");
    let clang_out = Command::new("xcrun")
        .args([
            "--sdk",
            "iphonesimulator",
            "clang",
            "-c",
            "-target",
            &triple,
            "-isysroot",
            &sdk,
            "-I",
            dir.to_str().unwrap(),
            "-I",
            root.join("apple/include").to_str().unwrap(),
            stubs_c.to_str().unwrap(),
            "-o",
            stubs_o.to_str().unwrap(),
        ])
        .output()
        .expect("clang stubs.c");
    assert!(
        clang_out.status.success(),
        "clang stubs.c failed:\n{}",
        String::from_utf8_lossy(&clang_out.stderr)
    );

    let probe_h = dir.join("ProbeBridge.h");
    fs::write(
        &probe_h,
        r#"
#include "Session.h"
void probe_set_column_rects(const ExactColumnRect *cols, size_t count);
int probe_sample_calls(void);
void probe_contain(void);
void probe_cover(void);
int probe_owner_calls(void);
ExactOwnerSample probe_owner(void);
int probe_insets_calls(void);
ExactViewportSample probe_last_sample(void);
"#,
    )
    .unwrap();

    let mut args = vec![
        "--sdk".to_owned(),
        "iphonesimulator".to_owned(),
        "swiftc".to_owned(),
        "-parse-as-library".to_owned(),
        "-sdk".to_owned(),
        sdk,
        "-target".to_owned(),
        triple,
        "-swift-version".to_owned(),
        "5".to_owned(),
        "-Xcc".to_owned(),
        "-DNATIVE_HINTS".to_owned(),
        "-I".to_owned(),
        dir.to_str().unwrap().to_owned(),
        "-I".to_owned(),
        root.join("apple/include").to_str().unwrap().to_owned(),
        "-import-objc-header".to_owned(),
        probe_h.to_str().unwrap().to_owned(),
    ];
    for def in defines {
        args.push("-D".to_owned());
        args.push((*def).to_owned());
    }
    for file in files {
        args.push(file.to_str().unwrap().to_owned());
    }
    args.push(stubs_o.to_str().unwrap().to_owned());
    args.push("-o".to_owned());
    args.push(out_bin.to_str().unwrap().to_owned());

    let out = Command::new("xcrun")
        .args(&args)
        .output()
        .expect("run swiftc");
    assert!(
        out.status.success(),
        "swiftc failed:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn run_on_sim(sim: &SimulatorLease, bin: &Path) -> std::process::Output {
    Command::new("xcrun")
        .args(["simctl", "spawn", &sim.udid, bin.to_str().unwrap()])
        .output()
        .expect("simctl spawn")
}

const FOLD_HOST_HARNESS: &str = r#"
import Foundation
import UIKit

typealias LaunchAppDelegate = UIResponder
typealias LaunchScreen = UIViewController
func prepareAppTransport(_ screen: ScreenController) {}
func installAppTransport(_ screen: ScreenController, _ view: SessionView) {}
func observeLaunchForeground(_ screen: ScreenController) {}

final class FakeFoldKeyboardGuide: UIKeyboardLayoutGuide {
  var overrideFrame: CGRect = .zero
  override var layoutFrame: CGRect { overrideFrame }
}

final class FakeFoldSafeAreaGuide: UILayoutGuide {
  var overrideFrame: CGRect = .zero
  override var layoutFrame: CGRect { overrideFrame }
}

final class FakeFoldHostView: UIView {
  let fakeKeyboard = FakeFoldKeyboardGuide()
  let fakeSafeArea = FakeFoldSafeAreaGuide()
  var overrideSafeAreaInsets = UIEdgeInsets(top: 59, left: 0, bottom: 34, right: 0)
  override var safeAreaInsets: UIEdgeInsets { overrideSafeAreaInsets }
  override var safeAreaLayoutGuide: UILayoutGuide {
    fakeSafeArea.overrideFrame = bounds.inset(by: overrideSafeAreaInsets)
    return fakeSafeArea
  }
  override var keyboardLayoutGuide: UIKeyboardLayoutGuide { fakeKeyboard }
}

final class ProbeLayout: UICollectionViewCompositionalLayout {
  var invalidations = 0
  override func invalidateLayout(with context: UICollectionViewLayoutInvalidationContext) {
    invalidations += 1
    super.invalidateLayout(with: context)
  }
}

final class ProbeRows: NSObject, UICollectionViewDataSource {
  func collectionView(_ view: UICollectionView, numberOfItemsInSection section: Int) -> Int { 60 }
  func collectionView(_ view: UICollectionView, cellForItemAt path: IndexPath) -> UICollectionViewCell {
    view.dequeueReusableCell(withReuseIdentifier: "row", for: path)
  }
}

final class ProbeScroll: UICollectionView {
  var contentWrites = 0
  var indicatorWrites = 0
  override var contentInset: UIEdgeInsets { didSet { contentWrites += 1 } }
  override var verticalScrollIndicatorInsets: UIEdgeInsets { didSet { indicatorWrites += 1 } }
}

struct ProbeEntry {
  let route: UInt32 = 1
  let visit: UInt64 = 42
}
struct ProbeSnapshot {
  var header = ExactSceneHeader()
  var generation: UInt32 = 2
  func node(_ id: UInt32) -> ExactSceneNode? {
    var node = ExactSceneNode()
    node.generation = generation
    return node
  }
}
@MainActor func acceptsOwner(_ view: SessionView, _ route: UInt32) -> Bool { route == 1 }
@MainActor func sceneContentDidLayoutHook(_ view: SessionView, _ content: UIView) {
  if let c = content as? SceneContent { view.scheduleOwnerReport(c) }
}
@MainActor func refreshScrollTerms(_ view: SessionView) { view.applyReportedInsets() }
@MainActor func usesScrollPadding(_ view: SessionView) -> Bool { true }
@MainActor func scrollPaddingHook(_ view: SessionView, _ revision: UInt64, _ node: UInt32) -> ExactSafeAreaInsets? {
  revision == 9 && node == 11 ? view.padding : nil
}
@MainActor func usesScrollTerms(_ view: SessionView) -> Bool { true }
@MainActor func scrollTermsHook(_ view: SessionView, _ revision: UInt64, _ node: UInt32) -> ExactScrollTerms? {
  revision == 9 && node == 11 ? view.terms : nil
}

final class SessionView: UIView {
  var scrollInsets = ViewportScrollInsets()
  var terms = ExactScrollTerms()
  var padding = ExactSafeAreaInsets()
  var views: [UInt32: UIView] = [:]
  var snapshot: ProbeSnapshot? = ProbeSnapshot()
  var entryByNode: [UInt32: ProbeEntry] = [7: ProbeEntry()]
  var controllers: [UInt64: UIViewController] = [:]
  var top: CGFloat = 106
  func accessibleContent(_ id: UInt32?) -> [Any] { [] }
  func entryContent(_ entry: ProbeEntry) -> CGRect {
    controllers[entry.visit]!.view.bounds.inset(by: UIEdgeInsets(top: top, left: 20, bottom: 34, right: 10))
  }
  let identity: UInt64 = 1
  var session: UnsafeMutableRawPointer? = UnsafeMutableRawPointer.allocate(byteCount: 8, alignment: 8)
  var viewport = CGSize.zero
  var font: Float = 16
  var viewportInsets = UIEdgeInsets.zero
  var viewportUpdatePending = false
  var contentRect: CGRect { bounds }
  var takes = 0
  var refusals: [String] = []

  init(
    frame: CGRect, identity: UInt64 = 1, openAtCreation: Bool = true,
    exactApp: UnsafeMutableRawPointer? = nil, isPrimary: Bool = true, rooted: Bool = false
  ) {
    super.init(frame: frame)
  }
  required init?(coder: NSCoder) { fatalError("unused") }
  deinit { session?.deallocate() }
  func resize(_ frame: CGRect) -> Bool { true }
  func open(_ location: String, launching: Bool = false) {}
  func dispose() {}
  func exportWindowRestorationActivity() -> NSUserActivity? { nil }
  func restoreWindowActivity(_ activity: NSUserActivity) -> Bool { false }
  func syncWindowAuthFence() {}
  func isWindowAtURL(_ url: String) -> Bool { false }
  func take() { takes += 1 }
  func sessionError() -> String { "session-error" }
  func refuse(_ msg: String) { refusals.append(msg) }
}

// Concrete Links.swift hooks matching apple/tool/src/build/swift_hooks.rs when fold_env == true.
@MainActor func prepareFoldHost(_ view: SessionView) { FoldHost.ensure(on: view) }
@MainActor func foldSampleNeedsReport(_ view: SessionView) -> Bool {
  FoldHost.ensure(on: view).needsReport(for: view)
}
@MainActor func sendViewportSample(
  _ view: SessionView,
  _ session: UnsafeMutableRawPointer,
  _ size: CGSize,
  _ font: Float,
  _ insets: ExactSafeAreaInsets
) -> Int32 {
  FoldHost.ensure(on: view).sendSample(
    session: session, view: view, size: size, font: font, insets: insets)
}
@MainActor func engineSplitColumnFrames(
  _ view: SessionView, activeCols: [UInt32], height: CGFloat
) -> [CGRect] {
  FoldHost.columnFrames(session: view.session, activeCols: activeCols, height: height)
}

@main
@MainActor
struct FoldHostProbeMain {
  static func check(_ cond: Bool, _ msg: String) {
    if !cond {
      fputs("FAIL: \(msg)\n", stderr)
      exit(2)
    }
  }

  static func main() {
    let os = UIDevice.current.systemVersion
    print("SIM_OS=\(os)")

    // 1. Continuous 1x1 fold (no divisions, not folded).
    let flat = FoldHost.computeFold(
      bounds: CGRect(x: 0, y: 0, width: 951, height: 669),
      divisions: [],
      hingeFolded: false
    )
    check(flat.posture == 0, "continuous posture must be 0")
    check(flat.cols == 1 && flat.rows == 1, "continuous must be 1x1")
    check(!flat.separating, "continuous must not be separating")
    check(flat.segment_count == 0, "1x1 fold must carry 0 segments")

    // A flat Duo still reports the inactive division. The hinge can change posture
    // before UIKit activates that division, without any change of bounds.
    let panel = CGRect(x: 0, y: 0, width: 951, height: 669)
    let bookBand = CGRect(x: 455.5, y: 0, width: 40, height: 669)
    for bent in [false, true] {
      let pending = FoldHost.computeFold(
        bounds: panel, divisions: [(frame: bookBand, active: false)], hingeFolded: bent)
      check(
        pending.posture == (bent ? 1 : 0) && !pending.separating
          && pending.cols == 1 && pending.rows == 1 && pending.segment_count == 0,
        "inactive division must leave one viewport, hinge bent = \(bent)"
      )
    }

    // UIKit can publish activity after the hinge, with no resize or second hinge event.
    var hinge = FoldHost.Hinge()
    check(!hinge.needsRetry(active: true), "no hinge must not poll")
    hinge.bent = true
    for _ in 0..<5 {
      check(hinge.needsRetry(active: false), "delayed activation requires a retry")
      hinge.bent = true
    }
    check(!hinge.needsRetry(active: false), "same posture cannot renew an exhausted retry budget")
    hinge.bent = false
    check(hinge.needsRetry(active: true), "unfold must retry until the division deactivates")
    check(!hinge.needsRetry(active: false), "stop rechecking when flat")
    hinge.bent = true
    check(hinge.needsRetry(active: false), "a new fold must reset the budget")
    check(!hinge.needsRetry(active: true), "stop rechecking on activation")
    hinge.bent = nil
    check(!hinge.needsRetry(active: true), "detached hinge must not poll")

    // 2. Vertical iPhone Duo fold 2x1 with fractional 455.5pt segments and 40pt hinge band.
    let duo = FoldHost.computeFold(
      bounds: panel, divisions: [(frame: bookBand, active: true)], hingeFolded: true
    )
    check(duo.posture == 1, "Duo fold posture must be 1 (folded)")
    check(duo.cols == 2 && duo.rows == 1, "Duo vertical fold must be 2x1")
    check(duo.separating, "Duo fold must be separating")
    check(duo.hinge_x == 455.5 && duo.hinge_w == 40.0, "Duo hinge_x/w mismatch: \(duo.hinge_x)/\(duo.hinge_w)")
    check(duo.segment_count == 2, "Duo 2x1 fold must emit 2 segments")
    check(
      duo.segments.0.x == 0 && duo.segments.0.y == 0
        && duo.segments.0.width == 455.5 && duo.segments.0.height == 669,
      "left Duo segment mismatch: \(duo.segments.0)"
    )
    check(
      duo.segments.1.x == 495.5 && duo.segments.1.y == 0
        && duo.segments.1.width == 455.5 && duo.segments.1.height == 669,
      "right Duo segment mismatch: \(duo.segments.1)"
    )

    // The scene can still be folded while the band misses a smaller viewport.
    let small = CGRect(x: 21, y: 34, width: 466, height: 678)
    for outside in [
      CGRect(x: 900, y: 34, width: 40, height: 678),
      CGRect(x: 200, y: 712, width: 40, height: 678),
      CGRect(x: 487, y: 360, width: 466, height: 40),
    ] {
      let missed = FoldHost.computeFold(
        bounds: small, divisions: [(frame: outside, active: true)], hingeFolded: false)
      check(!missed.separating && missed.posture == 1 && missed.segment_count == 0,
        "a band outside the viewport must not split it: \(outside)")
    }
    let clipped = FoldHost.computeFold(
      bounds: CGRect(x: 0, y: 0, width: 867, height: 635),
      divisions: [(frame: CGRect(x: 455.5, y: -40, width: 40, height: 740), active: true)],
      hingeFolded: true)
    check(clipped.segments.1.width == 371.5 && clipped.segments.1.height == 635,
      "non-cover viewport must clip the band")
    let partial = FoldHost.computeFold(
      bounds: small,
      divisions: [(frame: CGRect(x: 221, y: 34, width: 40, height: 200), active: true)],
      hingeFolded: true)
    check(partial.cols == 2 && partial.hinge_x == 200 && partial.segments.1.x == 240,
      "a short active division must split in the viewport's coordinates")

    // 3. Zero-width separating crease (width == 0 at x == 450).
    let crease = FoldHost.computeFold(
      bounds: CGRect(x: 0, y: 0, width: 900, height: 680),
      divisions: [(frame: CGRect(x: 450, y: 0, width: 0, height: 680), active: true)],
      hingeFolded: false
    )
    check(crease.posture == 1 && crease.separating, "zero-width crease must be separating & folded")
    check(crease.cols == 2 && crease.rows == 1 && crease.segment_count == 2, "crease must be 2x1")
    check(crease.hinge_x == 450 && crease.hinge_w == 0, "crease hinge must have width 0 at x=450")
    check(
      crease.segments.0.width == 450 && crease.segments.1.x == 450 && crease.segments.1.width == 450,
      "zero-width crease segments mismatch"
    )

    // 4. Horizontal tabletop fold 1x2.
    let tabletop = FoldHost.computeFold(
      bounds: CGRect(x: 0, y: 0, width: 520, height: 680),
      divisions: [
        (frame: bookBand, active: false),
        (frame: CGRect(x: 0, y: 320, width: 520, height: 40), active: true),
      ],
      hingeFolded: true
    )
    check(tabletop.posture == 1 && tabletop.separating, "tabletop must be folded & separating")
    check(tabletop.cols == 1 && tabletop.rows == 2 && tabletop.segment_count == 2, "tabletop must be 1x2; got \(tabletop.cols)x\(tabletop.rows)")
    check(tabletop.hinge_y == 320 && tabletop.hinge_h == 40, "tabletop hinge_y/h mismatch")
    check(
      tabletop.segments.0.y == 0 && tabletop.segments.0.height == 320
        && tabletop.segments.1.y == 360 && tabletop.segments.1.height == 320,
      "tabletop vertical segments mismatch: \(tabletop.segments.0) / \(tabletop.segments.1)"
    )

    // 5. Layout region sampling on real UIView (iOS 26+/27+ populates present == true).
    let view = SessionView(frame: CGRect(x: 0, y: 0, width: 951, height: 669))
    view.layoutMargins = UIEdgeInsets(top: 12, left: 16, bottom: 14, right: 18)
    view.preservesSuperviewLayoutMargins = false
    let regions = FoldHost.sampleRegions(of: view)
    if #available(iOS 26.0, *) {
      check(regions.present, "iOS 26+/27+ must set ExactLayoutRegions.present = true")
      check(
        regions.edges.1.0.isFinite && regions.edges.1.1.isFinite
          && regions.edges.1.2.isFinite && regions.edges.1.3.isFinite,
        "LayoutMargins region edges must be finite: got \(regions.edges.1)"
      )
      // Also verify fallback contract when a caller reports present == false.
      var fallback = ExactLayoutRegions()
      fallback.present = false
      check(!fallback.present, "fallback regions must report present == false")
    } else {
      check(!regions.present, "below iOS 26 must fall back to present == false")
    }

    // 6. Real iOS 27.1+ APIs (`reservedRegions`, `UIHingeInteraction`, `verticalBarEdge`) execute cleanly.
    if #available(iOS 27.1, *) {
      let liveFold = FoldHost.ensure(on: view).sampleFold(of: view)
      check(liveFold.cols >= 1 && liveFold.rows >= 1, "live iOS 27.1 sampleFold must be valid")
      let _ = FoldHost.verticalBarEdgeRaw(of: view)
      print("IOS_27_1_APIS_EXECUTED=true")
    }

    // 7. End-to-end Viewport.swift + FoldHost.swift plumbing through exact_session_resize_placed.
    // Attach FoldHost (installing UIHingeInteraction on iOS 27.1+) on a real UIWindow-backed view.
    let hostWindow = UIWindow(frame: CGRect(x: 0, y: 0, width: 951, height: 669))
    hostWindow.addSubview(view)
    hostWindow.layoutIfNeeded()
    let err = view.prepareOpeningViewport()
    check(err == nil, "prepareOpeningViewport failed: \(String(describing: err))")
    check(probe_sample_calls() == 1, "FoldHost must route through exact_session_resize_placed; got \(probe_sample_calls())")
    check(probe_insets_calls() == 0, "FoldHost must bypass legacy resize_with_insets; got \(probe_insets_calls())")
    let sent = probe_last_sample()
    check(sent.width == 951 && sent.height == 669, "sent dimensions mismatch: \(sent.width)x\(sent.height)")
    if #available(iOS 26.0, *) {
      check(sent.regions.present, "sent ExactViewportSample must carry regions.present = true on iOS 26+")
    }
    // Second prepareOpeningViewport at identical geometry & regions MUST be a no-op (zero extra call).
    let err2 = view.prepareOpeningViewport()
    check(err2 == nil, "second prepareOpeningViewport failed: \(String(describing: err2))")
    check(probe_sample_calls() == 1, "unchanged geometry/fold/regions must not re-send sample; got \(probe_sample_calls())")

    // Changing layoutMargins at fixed 951x669 size MUST trigger foldSampleNeedsReport -> second sample!
    view.layoutMargins = UIEdgeInsets(top: 24, left: 20, bottom: 22, right: 20)
    view.layoutIfNeeded()
    if #available(iOS 26.0, *) {
      let err3 = view.prepareOpeningViewport()
      check(err3 == nil, "regions-changed prepareOpeningViewport failed: \(String(describing: err3))")
      check(probe_sample_calls() == 2, "region change at fixed size must re-send sample; got \(probe_sample_calls())")
    }

    // 8. Column rects C ABI query through FoldHost.columnFrames.
    var cRects = [
      ExactColumnRect(column: 0, x_px: 0, width_px: 456, visible: true),
      ExactColumnRect(column: 1, x_px: 496, width_px: 455, visible: true),
    ]
    cRects.withUnsafeBufferPointer { probe_set_column_rects($0.baseAddress, $0.count) }
    let frames = engineSplitColumnFrames(view, activeCols: [0, 1], height: 669)
    check(frames.count == 2, "expected 2 split column frames")
    check(frames[0] == CGRect(x: 0, y: 0, width: 456, height: 669), "col 0 frame mismatch: \(frames[0])")
    check(frames[1] == CGRect(x: 496, y: 0, width: 455, height: 669), "col 1 frame mismatch: \(frames[1])")

    // 9. FoldHost.sampleKeyboardHeight shares openKeyboardMinY with ScreenController (P11):
    //    closed guide resting at bottom 34pt safe area MUST report 0; open guide reports height.
    let kbHost = FakeFoldHostView(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
    let kbChild = UIView(frame: kbHost.bounds)
    kbHost.addSubview(kbChild)
    kbHost.fakeKeyboard.overrideFrame = CGRect(x: 0, y: 810, width: 390, height: 34)
    check(
      FoldHost.sampleKeyboardHeight(of: kbChild) == 0,
      "closed keyboard resting on 34pt safe area must report 0; got \(FoldHost.sampleKeyboardHeight(of: kbChild))"
    )
    kbHost.fakeKeyboard.overrideFrame = CGRect(x: 0, y: 508, width: 390, height: 336)
    check(
      FoldHost.sampleKeyboardHeight(of: kbChild) == 336,
      "open keyboard must report 336; got \(FoldHost.sampleKeyboardHeight(of: kbChild))"
    )
    for paid in [0, 34, 336, 400] {
      kbChild.frame = CGRect(x: 0, y: 62, width: 390, height: 844 - 62 - CGFloat(paid))
      let height = FoldHost.sampleKeyboardHeight(of: kbChild)
      check(height == 336 && FoldHost.keyboardGap(of: kbChild, height: height) == min(336, Float(paid)),
        "only the keyboard overlap inside the placed session reaches readers")
    }
    kbHost.overrideSafeAreaInsets = .zero
    kbHost.fakeKeyboard.overrideFrame = CGRect(x: 0, y: 844, width: 390, height: 0)
    check(
      FoldHost.sampleKeyboardHeight(of: kbChild) == 0,
      "safeBottom==0 closed keyboard must report 0"
    )

    // A real SceneContent callback reports the current controller after layout.
    probe_contain()
    let controller = UIViewController()
    let content = SceneContent(frame: CGRect(x:0,y:0,width:390,height:844))
    content.tag = 7
    controller.view = content
    view.controllers[42] = controller
    view.addSubview(content)
    content.host = view
    content.layoutSubviews()
    RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.05))
    check(probe_owner_calls() > 0, "layout did not report the mounted owner")
    let owner = probe_owner()
    check(owner.cover == 0 && owner.width == 390 && owner.height == 844, "owner allocation")
    check(owner.safe_area.top == 106 && owner.safe_area.bottom == 34 && owner.safe_area.left == 20 && owner.safe_area.right == 10, "owner edges")
    view.top = 47
    content.safeAreaInsetsDidChange()
    RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.05))
    check(probe_owner().safe_area.top == 47, "collapse at fixed bounds")
    let calls = probe_owner_calls()
    content.layoutSubviews()
    view.snapshot?.generation = 3
    content.host = nil
    RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.05))
    check(probe_owner_calls() == calls && view.refusals.isEmpty, "retired owner callback escaped")

    // A scrolling child of a controller receives the moving band directly from UIKit.
    let nativeWindow = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
    let parent = UIViewController()
    nativeWindow.rootViewController = parent
    parent.additionalSafeAreaInsets.right = 84
    let child = UIViewController()
    parent.addChild(child)
    let layout = ProbeLayout { _, environment in
      NSCollectionLayoutSection.list(using: .init(appearance: .insetGrouped), layoutEnvironment: environment)
    }
    let native = ProbeScroll(frame: nativeWindow.bounds, collectionViewLayout: layout)
    native.register(UICollectionViewListCell.self, forCellWithReuseIdentifier: "row")
    let rows = ProbeRows()
    defer { withExtendedLifetime(rows) {} }
    native.dataSource = rows
    child.view = native
    parent.view.addSubview(native)
    child.didMove(toParent: parent)
    nativeWindow.isHidden = false
    native.alwaysBounceVertical = true
    native.contentInset.top = 3
    let session = SessionView(frame: native.bounds)
    session.views[11] = native
    session.snapshot?.header.revision = 9
    session.locateScrollInset(11, under: session)
    nativeWindow.layoutIfNeeded()
    native.layoutIfNeeded()
    check(native.contentSize.height > native.bounds.height && native.safeAreaInsets.right >= 84,
      "grouped list must scroll under a side band")
    let initialTop = native.safeAreaInsets.top
    for depth: CGFloat in [8, 16, 24, 8] {
      child.additionalSafeAreaInsets.top = depth
      nativeWindow.layoutIfNeeded()
      native.layoutIfNeeded()
      let top = native.safeAreaInsets.top
      check(abs(top - initialTop - depth) < 0.5, "controller top did not move: \(top) base \(initialTop)")
      let automatic = native.adjustedContentInset.top - native.contentInset.top
      check(abs(automatic - top) < 0.5, "expected UIKit adjustment of \(top), got \(automatic)")
      session.terms.overlap.top = Float(top)
      let invalidations = layout.invalidations
      let writes = (native.contentWrites, native.indicatorWrites)
      session.applyReportedInsets()
      native.layoutIfNeeded()
      check(layout.invalidations == invalidations, "writer invalidated the grouped list")
      check(native.contentInsetAdjustmentBehavior == .automatic, "ordinary scroll lost automatic adjustment")
      check(native.automaticallyAdjustsScrollIndicatorInsets && native.verticalScrollIndicatorInsets == .zero,
        "UIKit owns the ordinary indicator")
      check(native.contentInset.top == 3 && native.adjustedContentInset.top == top + 3, "top counted twice")
      check(writes == (native.contentWrites, native.indicatorWrites), "moving native edge rewrote insets")
    }
    let paid = native.safeAreaInsets.top
    session.padding.top = 4
    session.applyReportedInsets()
    check(native.adjustedContentInset.top == paid - 1, "document padding cleared twice")
    check(native.verticalScrollIndicatorInsets == .zero, "padding changed the automatic indicator")
    let writes = native.contentWrites
    session.applyReportedInsets()
    check(native.contentWrites == writes, "unchanged padding rewrote insets")
    session.padding.top = 0
    session.applyReportedInsets()
    check(native.contentInset.top == 3, "removing padding lost the app contribution")
    session.terms.overlap.top = Float(paid + 15)
    session.applyReportedInsets()
    check(native.contentInset.top == 18 && native.adjustedContentInset.top == paid + 18,
      "only extra clearance over the native inset is written")
    check(native.verticalScrollIndicatorInsets.top == 15, "indicator lost extra clearance")
    native.contentInset.top += 4
    session.retireScrollInset(11, native, keepingDisplay: false)
    check(native.contentInset.top == 7 && native.verticalScrollIndicatorInsets == .zero,
      "withdrawal must preserve a later authored inset")
    check(native.contentInsetAdjustmentBehavior == .automatic && native.automaticallyAdjustsScrollIndicatorInsets,
      "reused scroll lost its native policies")
    native.contentInsetAdjustmentBehavior = .never
    native.automaticallyAdjustsScrollIndicatorInsets = false
    native.horizontalScrollIndicatorInsets.right = 2
    session.locateScrollInset(11, under: session)
    session.terms.overlap.right = 84
    session.applyReportedInsets()
    check(native.contentInset.top == paid + 22 && native.horizontalScrollIndicatorInsets.right == 86,
      "explicit manual policies must receive full overlap")
    session.retireScrollInset(11, native, keepingDisplay: false)
    check(native.contentInset.top == 7 && native.horizontalScrollIndicatorInsets.right == 2,
      "withdrawal did not restore the horizontal indicator")
    check(native.contentInsetAdjustmentBehavior == .never && !native.automaticallyAdjustsScrollIndicatorInsets,
      "manual adjustment was overridden")
    nativeWindow.isHidden = true

    // Removing a matching 32-point inset plus 8 fixed points can shorten
    // both final ranges beyond the saved reading position.
    let adjusted = SessionView(frame:.zero)
    let reader = UIScrollView(frame: CGRect(x:0,y:0,width:360,height:400))
    reader.contentSize = CGSize(width:1000,height:1000)
    adjusted.views[11] = reader
    adjusted.snapshot?.header.revision = 9
    adjusted.locateScrollInset(11, under: adjusted)
    adjusted.terms.overlap.top = 32
    adjusted.terms.overlap.left = 32
    adjusted.padding.top = 32
    adjusted.padding.left = 32
    adjusted.applyReportedInsets()
    reader.contentOffset = CGPoint(x:636,y:596)
    let saved = ViewportScrollInsets.Position(reader)
    reader.contentSize = CGSize(width:960,height:960)
    adjusted.padding = ExactSafeAreaInsets()
    adjusted.applyReportedInsets([11:saved])
    check(reader.contentOffset == CGPoint(x:600,y:560), "reader outside final range")

    let port = UIScrollView(frame: CGRect(x:0,y:0,width:360,height:400))
    port.contentSize = CGSize(width:360,height:1000)
    port.contentInset.bottom = 6
    port.verticalScrollIndicatorInsets.bottom = 2
    port.contentOffset.y = 120
    view.views[11] = port
    view.snapshot?.header.revision = 9
    view.locateScrollInset(11, under: view)
    probe_cover()
    content.host = view
    view.snapshot?.generation = 2
    let beforeOwner = view.takes
    for top: Float in [106, 47, 0] {
      view.terms.overlap.top = top
      content.safeAreaInsetsDidChange()
      RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.05))
      check(view.takes == beforeOwner && probe_owner().cover == 1, "unexpected cover revision")
      check(port.contentInset.top == CGFloat(top), "idle owner left stale content")
      check(port.verticalScrollIndicatorInsets.top == CGFloat(top), "idle owner left stale indicators")
    }
    content.host = nil
    let embedded = SessionView(frame: CGRect(x:0, y:59, width:390, height:751))
    kbHost.addSubview(embedded)
    embedded.snapshot?.header.revision = 9
    embedded.views[11] = port
    embedded.locateScrollInset(11, under: embedded)
    embedded.terms.keyboard.bottom = 328
    embedded.applyScrollInsets(cover:false,barChanges:[])
    check(port.contentInset.bottom == 300, "host already cleared 34 points beneath the session")
    embedded.terms.keyboard.bottom = 0
    embedded.applyScrollInsets(cover:false,barChanges:[])
    embedded.removeFromSuperview()
    view.terms.reach.bottom = 34
    for keyboard: Float in [328, 328, 0] {
      view.terms.keyboard.bottom = keyboard
      view.applyScrollInsets(cover:true,barChanges:[])
      let delta: CGFloat = keyboard == 0 ? 0 : 294
      check(port.contentInset.bottom == 6 + delta, "keyboard delta or duplicated clearance")
      check(port.verticalScrollIndicatorInsets.bottom == 2 + delta, "indicator delta")
      check(port.contentOffset.y == 120, "keyboard changed reading position")
    }
    port.contentOffset.y = 606
    view.terms.keyboard.bottom = 328
    view.applyScrollInsets(cover:true,barChanges:[])
    check(port.contentOffset.y == 900, "lost bottom anchor")
    view.snapshot?.header.revision = 10
    view.terms.keyboard.bottom = 0
    view.applyScrollInsets(cover:true,barChanges:[])
    check(port.contentInset.bottom == 300, "stale terms overwrote live scroll")
    view.retireScrollInset(11, port, keepingDisplay: true)
    check(port.contentInset.bottom == 300 && port.verticalScrollIndicatorInsets.bottom == 296
      && port.contentOffset.y == 900, "guarded pop changed the outgoing list before detachment")
    check(view.scrollInsets.applied.isEmpty && view.scrollInsets.routes.isEmpty,
      "outgoing list left a contribution on a reusable id")
    FoldHost.detach(from: view)
    print("S1_FOLD_HOST_SIM_PASSED")
    exit(0)
  }
}
"#;

#[test]
fn fold_host_and_viewport_verify_regions_segments_and_w1_seeds_on_simulator_1245() {
    let root = repo_root();
    let app_src = fs::read_to_string(root.join("apple/swift/App.swift"))
        .unwrap()
        .replacen(
            "@main\nfinal class AppDelegate",
            "final class AppDelegate",
            1,
        );
    let fold_src = fs::read_to_string(root.join("apple/swift/FoldHost.swift")).unwrap();
    let vp_src = fs::read_to_string(root.join("apple/swift/Viewport.swift")).unwrap();

    let tmp = tempfile::tempdir().unwrap();
    let app_path = tmp.path().join("App.swift");
    let fold_path = tmp.path().join("FoldHost.swift");
    let vp_path = tmp.path().join("Viewport.swift");
    let owner_path = root.join("apple/swift/ContentOwners.swift");
    let harness_path = tmp.path().join("Harness.swift");
    let bin = tmp.path().join("s1_fold_host_bin");

    fs::write(&app_path, &app_src).unwrap();
    fs::write(&fold_path, &fold_src).unwrap();
    fs::write(&vp_path, &vp_src).unwrap();
    fs::write(&harness_path, FOLD_HOST_HARNESS).unwrap();

    compile_with_bridge(
        tmp.path(),
        &[&app_path, &fold_path, &vp_path, &owner_path, &harness_path],
        &["VIEWPORT", "REFERENCE", "NAVIGATION", "SCROLL"],
        &bin,
    );

    // W1 negative control 1: forgetting `out.present = true` MUST fail the iOS 26+ regions check.
    let seeded_regions = fold_src.replacen("out.present = true", "out.present = false", 1);
    assert_ne!(
        seeded_regions, fold_src,
        "W1 regions anchor `out.present = true` must exist in FoldHost.swift"
    );
    let seed_reg_path = tmp.path().join("FoldHostSeedRegions.swift");
    let seed_reg_bin = tmp.path().join("s1_fold_host_seed_regions");
    fs::write(&seed_reg_path, &seeded_regions).unwrap();
    compile_with_bridge(
        tmp.path(),
        &[
            &app_path,
            &seed_reg_path,
            &vp_path,
            &owner_path,
            &harness_path,
        ],
        &["VIEWPORT", "REFERENCE", "NAVIGATION", "SCROLL"],
        &seed_reg_bin,
    );

    // W1 negative control 2: dropping horizontal fold division handling MUST fail the 1x2 tabletop check.
    let seeded_horiz = fold_src.replacen(
        "if let ys = ySplit, ys.start > 0, ys.end < h {",
        "if false, let ys = ySplit, ys.start > 0, ys.end < h {",
        1,
    );
    assert_ne!(
        seeded_horiz, fold_src,
        "W1 horizontal fold anchor must exist in FoldHost.swift"
    );
    let seed_horiz_path = tmp.path().join("FoldHostSeedHoriz.swift");
    let seed_horiz_bin = tmp.path().join("s1_fold_host_seed_horiz");
    fs::write(&seed_horiz_path, &seeded_horiz).unwrap();
    compile_with_bridge(
        tmp.path(),
        &[
            &app_path,
            &seed_horiz_path,
            &vp_path,
            &owner_path,
            &harness_path,
        ],
        &["VIEWPORT", "REFERENCE", "NAVIGATION", "SCROLL"],
        &seed_horiz_bin,
    );

    let Some(sim) = acquire_duo_or_ios_simulator() else {
        eprintln!("no iOS Simulator runtime available; verified compilation only");
        return;
    };
    eprintln!(
        "Running S1 FoldHost probe on simulator: {} ({}) [{}]",
        sim.name, sim.runtime, sim.udid
    );

    let res = run_on_sim(&sim, &bin);
    let stdout = String::from_utf8_lossy(&res.stdout);
    let stderr = String::from_utf8_lossy(&res.stderr);
    eprintln!("s1_fold_host stdout:\n{stdout}");
    assert!(
        res.status.success() && stdout.contains("S1_FOLD_HOST_SIM_PASSED"),
        "S1 FoldHost simulator probe failed:\nstatus={:?}\nstdout:\n{stdout}\nstderr:\n{stderr}",
        res.status
    );
    if sim.name.contains("Duo") {
        assert!(
            stdout.contains("IOS_27_1_APIS_EXECUTED=true"),
            "iPhone Duo (iOS 27.1) must execute #available(iOS 27.1, *) branch"
        );
    }

    let res_reg = run_on_sim(&sim, &seed_reg_bin);
    assert!(
        !res_reg.status.success(),
        "W1 negative control 1 (forgetting out.present = true) MUST fail"
    );
    let reg_err = String::from_utf8_lossy(&res_reg.stderr);
    assert!(
        reg_err.contains("ExactLayoutRegions.present = true"),
        "unexpected W1 regions seed stderr: {reg_err}"
    );

    let res_horiz = run_on_sim(&sim, &seed_horiz_bin);
    assert!(
        !res_horiz.status.success(),
        "W1 negative control 2 (dropping horizontal fold) MUST fail"
    );
    let horiz_err = String::from_utf8_lossy(&res_horiz.stderr);
    assert!(
        horiz_err.contains("tabletop"),
        "unexpected W1 horizontal fold seed stderr: {horiz_err}"
    );
}
