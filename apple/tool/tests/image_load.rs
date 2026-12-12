#![cfg(target_os = "macos")]

//! Automated iOS Simulator regression and P9 tests for `<image load=...>`.
//!
//! Compiles the real production Swift sources (`ImageHost.swift`, `ImageView.swift`,
//! `ImageLoader.swift`, `ImageLoad.swift`, `ImageDecodeScheduler.swift`, `ImageDiskCache.swift`)
//! for `iphonesimulator` and executes them on an iOS Simulator via `xcrun simctl spawn` to verify:
//! 1. Successful image loads dispatch `SceneNativeEvent.load` asynchronously after `imageFace`
//!    and `reportImageSizes` (no re-entrancy inside `apply()`).
//! 2. Repeated `imageFace` with the same `(generation, kind, source)` does not double-fire `load`.
//! 3. Changing `source` to a new image fires `load` once for the new source (including after a
//!    failed intermediate source).
//! 4. Failed loads (`size == nil`, zero size, unknown symbol) never fire `load`.
//! 5. Stale source, generation, and replaced/recycled view fences drop stale `load` completions.
//! 6. Row-raster `reportNaturalImageSize` (without a mounted `SceneImageView`) fires `load` once.
//! 7. W1 seeded mutations (dropping the hook call or the stale-source fence) fail the test.
//! 8. P9: compiling `ImageHost.swift` without `ImageLoad.swift` / `SceneNativeEvent` under
//!    `-Osize -whole-module-optimization` emits zero `ImageLoadHost` or hook symbols.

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

fn sim_sdk() -> String {
    let out = Command::new("xcrun")
        .args(["--sdk", "iphonesimulator", "--show-sdk-path"])
        .output()
        .expect("xcrun iphonesimulator sdk path");
    assert!(out.status.success(), "missing iphonesimulator SDK");
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn sim_target() -> String {
    let arch = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x86_64"
    };
    format!("{arch}-apple-ios16.0-simulator")
}

struct SimulatorLease {
    udid: String,
    booted_by_us: bool,
}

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
    let mut fallback: Option<String> = None;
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
                });
            }
            if fallback.is_none() && name.contains("iPhone") {
                fallback = Some(udid.to_owned());
            }
        }
    }
    let udid = fallback?;
    let boot = Command::new("xcrun")
        .args(["simctl", "boot", &udid])
        .output()
        .ok()?;
    if !boot.status.success() {
        return None;
    }
    let _ = Command::new("xcrun")
        .args(["simctl", "bootstatus", &udid, "-b"])
        .output();
    Some(SimulatorLease {
        udid,
        booted_by_us: true,
    })
}

const COMMON_STUBS_SWIFT: &str = r#"
import Foundation
import UIKit

enum SceneTable: UInt32 { case imagesource = 1, imagestyle = 2 }
enum SceneFlag { static let imageLazy: UInt32 = 1 << 0 }

struct ExactSceneHeader {
  var session: UInt64 = 1
  var revision: UInt64 = 1
  var generation: UInt64 = 1
}

struct ExactSceneNode {
  var node: UInt32
  var generation: UInt32
  var flags: UInt32 = 0
  var frame: CGRect = CGRect(x: 0, y: 0, width: 40, height: 40)
}

struct ExactSceneImageSource {
  var kind: UInt32
}

struct ExactSceneImageStyle {
  var fit: UInt32 = 0
  var tint: UInt32 = 0
  var light: UInt32 = 0
  var dark: UInt32 = 0
}

struct ExactSceneNaturalImageSize {
  var session: UInt64
  var revision: UInt64
  var node: UInt32
  var generation: UInt32
  var width: Float
  var height: Float
  var source_offset: UInt32
  var source_count: UInt32
}

func stringBytes(_ read: (UnsafeMutablePointer<Int>) -> UnsafePointer<UInt8>?) -> String {
  var count = 0
  guard let ptr = read(&count), count > 0 else { return "" }
  return String(decoding: UnsafeBufferPointer(start: ptr, count: count), as: UTF8.self)
}

private final class StubStore {
  var sources: [UInt32: [UInt8]] = [:]
  var sizeBatches: [[(UInt32, Float, Float, String)]] = []
}

func exact_images_snapshot_source(
  _ raw: UnsafeRawPointer?, _ id: UInt32, _ count: UnsafeMutablePointer<Int>?
) -> UnsafePointer<UInt8>? {
  guard let raw else {
    count?.pointee = 0
    return nil
  }
  let snap = Unmanaged<Snapshot>.fromOpaque(raw).takeUnretainedValue()
  guard let bytes = snap.sourceBytes[id], !bytes.isEmpty else {
    count?.pointee = 0
    return nil
  }
  count?.pointee = bytes.count
  return bytes.withUnsafeBufferPointer { $0.baseAddress }
}

func exact_images_sizes(
  _ session: UnsafeMutableRawPointer?,
  _ rows: UnsafePointer<ExactSceneNaturalImageSize>?,
  _ count: Int,
  _ arena: UnsafePointer<UInt8>?,
  _ arenaCount: Int
) -> Bool {
  guard let session, let rows, count > 0 else { return true }
  let host = Unmanaged<SessionView>.fromOpaque(session).takeUnretainedValue()
  var batch: [(UInt32, Float, Float, String)] = []
  for i in 0..<count {
    let r = rows[i]
    let src: String
    if let arena, r.source_count > 0, Int(r.source_offset + r.source_count) <= arenaCount {
      src = String(
        decoding: UnsafeBufferPointer(
          start: arena.advanced(by: Int(r.source_offset)), count: Int(r.source_count)),
        as: UTF8.self)
    } else {
      src = ""
    }
    batch.append((r.node, r.width, r.height, src))
  }
  host.sizeReports.append(batch)
  return true
}

final class Snapshot {
  var raw: UnsafeMutableRawPointer { Unmanaged.passUnretained(self).toOpaque() }
  var header = ExactSceneHeader()
  var nodes: [UInt32: ExactSceneNode] = [:]
  var imageSources: [UInt32: ExactSceneImageSource] = [:]
  var sourceBytes: [UInt32: [UInt8]] = [:]
  var names: [UInt32: String] = [:]

  func setSource(_ id: UInt32, kind: UInt32, source: String) {
    imageSources[id] = ExactSceneImageSource(kind: kind)
    sourceBytes[id] = Array(source.utf8)
  }

  func node(_ id: UInt32) -> ExactSceneNode? { nodes[id] }
  func name(_ id: UInt32) -> String { names[id] ?? "" }
  func row<T>(_ id: UInt32, _ table: SceneTable) -> T? {
    switch table {
    case .imagesource: return imageSources[id] as? T
    case .imagestyle: return nil
    }
  }
}

final class SessionView: UIView {
  var session: UnsafeMutableRawPointer? { Unmanaged.passUnretained(self).toOpaque() }
  var snapshot: Snapshot? = Snapshot()
  var views: [UInt32: UIView] = [:]
  var acknowledgement: CFRunLoopObserver? = nil
  var contentRect = CGRect(x: 0, y: 0, width: 390, height: 844)
  let imageLoader = ImageLoader()
  var pendingImageSizes: [UInt32: (ExactSceneNaturalImageSize, String)] = [:]
  var imageSizePosted = false
  var sizeReports: [[(UInt32, Float, Float, String)]] = []
  var refusals: [String] = []

  func configureImageMountProbe(_ view: SceneImageView) {}
  func sessionError() -> String { "" }
  func refuse(_ msg: String) { refusals.append(msg) }
  func take() {}
}

extension SceneImageView {
  @inline(__always) func notifyImageMountRemoved(cancelled: Bool) {}
  @inline(__always) func notifyImageMountRequested(from: CGSize, to: CGSize, replacing: Bool) {}
  @inline(__always) func clearImageScopeTint() {}
}
"#;

const IMAGE_LOAD_HARNESS_SWIFT: &str = r#"
import Foundation
import UIKit

enum SceneNativeEvent: UInt32 {
  case activate = 0, load = 21
}

struct ExactSceneTarget {
  var revision: UInt64
  var node: UInt32
  var generation: UInt32
}

struct NativeTarget {
  var target: ExactSceneTarget
}

extension Snapshot {
  func nativeTarget(_ id: UInt32) -> NativeTarget? {
    guard let n = node(id) else { return nil }
    return NativeTarget(
      target: ExactSceneTarget(revision: header.revision, node: id, generation: n.generation))
  }
}

private final class EventLog {
  var events: [(UInt32, UInt32, UInt64, SceneNativeEvent, Int)] = []
  var onRunPosted: ((UInt32, UInt64) -> Void)?
}

private final class LogKey { static let token = LogKey() }

extension SessionView {
  private var logBox: EventLog {
    let key = Unmanaged.passUnretained(LogKey.token).toOpaque()
    if let existing = objc_getAssociatedObject(self, key) as? EventLog { return existing }
    let created = EventLog()
    objc_setAssociatedObject(self, key, created, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
    return created
  }

  var eventLog: [(UInt32, UInt32, UInt64, SceneNativeEvent, Int)] { logBox.events }
  var onRunPosted: ((UInt32, UInt64) -> Void)? {
    get { logBox.onRunPosted }
    set { logBox.onRunPosted = newValue }
  }

  @discardableResult func nativeInput(
    _ input: NativeTarget, _ kind: SceneNativeEvent, request: UInt64 = 0, value: String = "",
    reportError: Bool = true
  ) -> Bool {
    logBox.events.append(
      (input.target.node, input.target.generation, input.target.revision, kind, sizeReports.count))
    let node = input.target.node
    let rev = input.target.revision
    DispatchQueue.main.async { [weak self] in
      self?.logBox.onRunPosted?(node, rev)
    }
    return true
  }
}

// Mirror exact generated Links.swift hooks for `image_load = true`.
@MainActor @inline(__always) func syncImageLoadSourceHook(
  _ view: SessionView, _ id: UInt32, _ generation: UInt32, _ kind: UInt32, _ source: String
) {
  ImageLoadHost.syncSource(view, id: id, generation: generation, kind: kind, source: source)
}
@MainActor @inline(__always) func notifyImageLoadedHook(
  _ view: SessionView, _ id: UInt32, _ generation: UInt32, _ kind: UInt32, _ source: String,
  _ imageView: UIView?
) {
  ImageLoadHost.notifyLoaded(
    view, id: id, generation: generation, kind: kind, source: source, view: imageView)
}
@MainActor @inline(__always) func resetImageLoadHook(_ view: SessionView, _ id: UInt32) {
  ImageLoadHost.reset(view, id: id)
}
@MainActor @inline(__always) func resumeImageLoadHost(_ view: SessionView) {
  ImageLoadHost.resume(view)
}
@MainActor @inline(__always) func closeImageLoadHost(_ view: SessionView) {
  ImageLoadHost.detach(from: view)
}

@main
@MainActor
struct ImageLoadMain {
  static func check(_ cond: Bool, _ msg: String) {
    if !cond {
      fputs("FAIL: \(msg)\n", stderr)
      exit(2)
    }
  }

  static func pump() {
    RunLoop.main.run(until: Date().addingTimeInterval(0.05))
  }

  static func main() {
    let host = SessionView(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
    let snap = host.snapshot!

    // 1. Synchronous symbol load: must NOT fire synchronously inside imageFace (no re-entrancy),
    //    must fire once asynchronously AFTER reportImageSizes, and must NOT re-fire on repeat commit.
    let v1 = SceneImageView()
    host.views[1] = v1
    snap.nodes[1] = ExactSceneNode(node: 1, generation: 1)
    snap.setSource(1, kind: 2, source: "star")
    host.imageFace(1)
    check(host.eventLog.isEmpty, "load event must not fire synchronously inside imageFace/apply")
    pump()
    check(host.eventLog.count == 1, "expected 1 load event after star loaded, got \(host.eventLog.count)")
    check(host.eventLog[0].0 == 1 && host.eventLog[0].1 == 1 && host.eventLog[0].3 == .load, "wrong target/kind for star")
    check(host.eventLog[0].4 >= 1, "reportImageSizes should flush before load event")

    // Repeat imageFace with unchanged source -> must NOT re-fire.
    host.imageFace(1)
    pump()
    check(host.eventLog.count == 1, "unchanged source must not re-fire load event")

    // 2. Source change to another valid symbol -> fires once for the new source.
    snap.setSource(1, kind: 2, source: "heart")
    host.imageFace(1)
    pump()
    check(host.eventLog.count == 2, "source change to heart must fire load once, got \(host.eventLog.count)")

    // 3. Failed image (unknown symbol) and empty source -> must NOT fire load.
    snap.setSource(1, kind: 2, source: "exact.nonexistent.symbol.zzzz")
    host.imageFace(1)
    pump()
    check(host.eventLog.count == 2, "unknown symbol must not fire load")

    snap.setSource(1, kind: 0, source: "")
    host.imageFace(1)
    pump()
    check(host.eventLog.count == 2, "empty source (size == nil) must not fire load")

    // Switching back to a valid source after failure/empty -> fires load again.
    snap.setSource(1, kind: 2, source: "heart")
    host.imageFace(1)
    pump()
    check(host.eventLog.count == 3, "reloading heart after failure must fire load, got \(host.eventLog.count)")

    // 4a. Stale source fence: source mutates before async flush -> dropped.
    let v2 = SceneImageView()
    host.views[2] = v2
    snap.nodes[2] = ExactSceneNode(node: 2, generation: 1)
    snap.setSource(2, kind: 2, source: "star")
    host.imageFace(2)
    snap.setSource(2, kind: 2, source: "bolt")
    pump()
    check(!host.eventLog.contains { $0.0 == 2 }, "stale source load must be dropped")

    // 4b. Stale generation fence: generation advances before async flush -> dropped.
    let v3 = SceneImageView()
    host.views[3] = v3
    snap.nodes[3] = ExactSceneNode(node: 3, generation: 1)
    snap.setSource(3, kind: 2, source: "star")
    host.imageFace(3)
    snap.nodes[3] = ExactSceneNode(node: 3, generation: 2)
    pump()
    check(!host.eventLog.contains { $0.0 == 3 }, "stale generation load must be dropped")

    // 4c. Replaced view fence: views[4] replaced before async flush -> dropped.
    let v4 = SceneImageView()
    host.views[4] = v4
    snap.nodes[4] = ExactSceneNode(node: 4, generation: 1)
    snap.setSource(4, kind: 2, source: "star")
    host.imageFace(4)
    host.views[4] = SceneImageView()
    pump()
    check(!host.eventLog.contains { $0.0 == 4 }, "replaced view load must be dropped")

    // 4d. Recycled view reset: resetting node 1 allows the same source to fire again.
    host.resetRecycledImage(1, v1)
    host.imageFace(1)
    pump()
    check(host.eventLog.count == 4, "recycled image reset must allow load to fire again")

    // 5. Row-raster reportNaturalImageSize (no mounted SceneImageView): fires once, ignores nil/zero.
    snap.nodes[5] = ExactSceneNode(node: 5, generation: 7)
    snap.setSource(5, kind: 1, source: "thumb.png")
    host.reportNaturalImageSize(id: 5, generation: 7, kind: 1, source: "thumb.png", size: nil)
    host.reportNaturalImageSize(id: 5, generation: 7, kind: 1, source: "thumb.png", size: .zero)
    pump()
    check(!host.eventLog.contains { $0.0 == 5 }, "nil/zero natural size must not fire load")
    host.reportNaturalImageSize(
      id: 5, generation: 7, kind: 1, source: "thumb.png", size: CGSize(width: 64, height: 64))
    pump()
    check(
      host.eventLog.filter { $0.0 == 5 && $0.1 == 7 && $0.3 == .load }.count == 1,
      "row-raster natural size must fire load once")
    // Duplicate report for same generation/source must not re-fire.
    host.reportNaturalImageSize(
      id: 5, generation: 7, kind: 1, source: "thumb.png", size: CGSize(width: 64, height: 64))
    pump()
    check(
      host.eventLog.filter { $0.0 == 5 }.count == 1,
      "duplicate row-raster report must not re-fire load")

    // Row-raster source cycle: a -> failure (nil on another source) -> a fires again.
    snap.setSource(5, kind: 1, source: "broken.png")
    host.reportNaturalImageSize(id: 5, generation: 7, kind: 1, source: "broken.png", size: nil)
    snap.setSource(5, kind: 1, source: "thumb.png")
    host.reportNaturalImageSize(
      id: 5, generation: 7, kind: 1, source: "thumb.png", size: CGSize(width: 64, height: 64))
    pump()
    check(
      host.eventLog.filter { $0.0 == 5 }.count == 2,
      "row-raster source cycling back to thumb.png after failure must fire load again")

    // 6. Detach on session close clears pending loads.
    let v6 = SceneImageView()
    host.views[6] = v6
    snap.nodes[6] = ExactSceneNode(node: 6, generation: 1)
    snap.setSource(6, kind: 2, source: "star")
    host.imageFace(6)
    closeImageLoadHost(host)
    pump()
    check(!host.eventLog.contains { $0.0 == 6 }, "closeImageLoadHost must cancel pending load")

    // 7a. Two images finishing in the same turn where handler #1 advances snapshot revision:
    //     image #2 MUST be delivered with the updated revision (not the stale initial revision).
    snap.header.revision = 10
    let v7 = SceneImageView()
    let v8 = SceneImageView()
    host.views[7] = v7
    host.views[8] = v8
    snap.nodes[7] = ExactSceneNode(node: 7, generation: 1)
    snap.nodes[8] = ExactSceneNode(node: 8, generation: 1)
    snap.setSource(7, kind: 2, source: "star")
    snap.setSource(8, kind: 2, source: "heart")
    host.onRunPosted = { node, _ in
      if node == 7 { snap.header.revision = 11 }
    }
    host.imageFace(7)
    host.imageFace(8)
    pump()
    let ev7 = host.eventLog.filter { $0.0 == 7 }
    let ev8 = host.eventLog.filter { $0.0 == 8 }
    check(ev7.count == 1 && ev7[0].2 == 10, "image 7 must deliver at revision 10, got \(ev7)")
    check(
      ev8.count == 1 && ev8[0].2 == 11,
      "image 8 must deliver at updated revision 11 after image 7 advanced revision, got \(ev8)")

    // 7b. Two images finishing in the same turn where handler #1 mutates image #2's source:
    //     image #2's stale load MUST be fenced and dropped.
    snap.header.revision = 20
    let v9 = SceneImageView()
    let v10 = SceneImageView()
    host.views[9] = v9
    host.views[10] = v10
    snap.nodes[9] = ExactSceneNode(node: 9, generation: 1)
    snap.nodes[10] = ExactSceneNode(node: 10, generation: 1)
    snap.setSource(9, kind: 2, source: "star")
    snap.setSource(10, kind: 2, source: "heart")
    host.onRunPosted = { node, _ in
      if node == 9 {
        snap.header.revision = 21
        snap.setSource(10, kind: 2, source: "bolt")
      }
    }
    host.imageFace(9)
    host.imageFace(10)
    pump()
    host.onRunPosted = nil
    let ev9 = host.eventLog.filter { $0.0 == 9 }
    let ev10 = host.eventLog.filter { $0.0 == 10 }
    check(ev9.count == 1 && ev9[0].2 == 20, "image 9 must deliver at revision 20, got \(ev9)")
    check(ev10.isEmpty, "image 10 stale load after image 9 mutated its source must be dropped, got \(ev10)")

    // 7c. Pending load parks while acknowledgement != nil and fires at settled revision on resume.
    snap.header.revision = 30
    let v11 = SceneImageView()
    host.views[11] = v11
    snap.nodes[11] = ExactSceneNode(node: 11, generation: 1)
    snap.setSource(11, kind: 2, source: "star")
    host.acknowledgement = CFRunLoopObserverCreateWithHandler(
      nil, CFRunLoopActivity.beforeWaiting.rawValue, false, 0
    ) { _, _ in }
    host.imageFace(11)
    pump()
    check(
      host.eventLog.filter { $0.0 == 11 }.isEmpty,
      "pending load must stay parked while acknowledgement != nil")
    host.acknowledgement = nil
    snap.header.revision = 31
    resumeImageLoadHost(host)
    pump()
    let ev11 = host.eventLog.filter { $0.0 == 11 }
    check(
      ev11.count == 1 && ev11[0].2 == 31,
      "resumeImageLoadHost must deliver parked load at settled revision 31, got \(ev11)")

    print("IMAGE_LOAD_RUNTIME_PASSED")
    exit(0)
  }
}
"#;

#[test]
fn image_load_host_dispatches_once_with_stale_fences_and_zero_bytes_when_unused() {
    let sdk = sim_sdk();
    let triple = sim_target();
    let root = repo_root();
    let image_host_src = fs::read_to_string(root.join("apple/swift/ImageHost.swift")).unwrap();
    let image_load_src = fs::read_to_string(root.join("apple/swift/ImageLoad.swift")).unwrap();
    let image_view = root.join("apple/swift/ImageView.swift");
    let image_loader = root.join("apple/swift/ImageLoader.swift");
    let decode_sched = root.join("apple/image-pipeline/ImageDecodeScheduler.swift");
    let disk_cache = root.join("apple/image-pipeline/ImageDiskCache.swift");

    let tmp = tempfile::tempdir().unwrap();
    let stubs_path = tmp.path().join("Stubs.swift");
    fs::write(&stubs_path, COMMON_STUBS_SWIFT).unwrap();

    // P9 verification: compile ImageHost WITHOUT ImageLoad.swift, WITHOUT SceneNativeEvent,
    // WITHOUT nativeInput, with -Osize -whole-module-optimization, and confirm 0 hook symbols.
    let p9_obj = tmp.path().join("ImageHostP9.o");
    let p9_out = Command::new("xcrun")
        .args([
            "swiftc",
            "-parse-as-library",
            "-Osize",
            "-whole-module-optimization",
            "-swift-version",
            "5",
            "-module-name",
            "ExactImageP9",
            "-sdk",
            &sdk,
            "-target",
            &triple,
            "-emit-object",
            "-o",
            p9_obj.to_str().unwrap(),
            stubs_path.to_str().unwrap(),
            root.join("apple/swift/ImageHost.swift").to_str().unwrap(),
            image_view.to_str().unwrap(),
            image_loader.to_str().unwrap(),
            decode_sched.to_str().unwrap(),
            disk_cache.to_str().unwrap(),
        ])
        .output()
        .expect("compile P9 image object");
    assert!(
        p9_out.status.success(),
        "P9 compile without ImageLoad.swift failed:\n{}",
        String::from_utf8_lossy(&p9_out.stderr)
    );
    let nm_out = Command::new("xcrun")
        .args(["nm", "-g", p9_obj.to_str().unwrap()])
        .output()
        .expect("nm P9 object");
    let nm_all = Command::new("xcrun")
        .args(["nm", p9_obj.to_str().unwrap()])
        .output()
        .expect("nm all P9 object");
    let syms = format!(
        "{}\n{}",
        String::from_utf8_lossy(&nm_out.stdout),
        String::from_utf8_lossy(&nm_all.stdout)
    );
    for forbidden in [
        "ImageLoadHost",
        "notifyImageLoadedHook",
        "syncImageLoadSourceHook",
        "resetImageLoadHook",
    ] {
        assert!(
            !syms.contains(forbidden),
            "P9 violation: unused image-load symbol `{forbidden}` linked into non-load image build"
        );
    }

    // Compile helper for runtime simulator binary.
    let compile = |dir: &Path, host_src: &str, load_src: &str, name: &str| -> PathBuf {
        let host_path = dir.join(format!("{name}_ImageHost.swift"));
        let load_path = dir.join(format!("{name}_ImageLoad.swift"));
        let harness_path = dir.join(format!("{name}_Harness.swift"));
        let bin_path = dir.join(name);
        fs::write(&host_path, host_src).unwrap();
        fs::write(&load_path, load_src).unwrap();
        fs::write(&harness_path, IMAGE_LOAD_HARNESS_SWIFT).unwrap();
        let out = Command::new("xcrun")
            .args([
                "swiftc",
                "-parse-as-library",
                "-swift-version",
                "5",
                "-sdk",
                &sdk,
                "-target",
                &triple,
                stubs_path.to_str().unwrap(),
                host_path.to_str().unwrap(),
                load_path.to_str().unwrap(),
                image_view.to_str().unwrap(),
                image_loader.to_str().unwrap(),
                decode_sched.to_str().unwrap(),
                disk_cache.to_str().unwrap(),
                harness_path.to_str().unwrap(),
                "-o",
                bin_path.to_str().unwrap(),
            ])
            .output()
            .expect("compile image load harness");
        assert!(
            out.status.success(),
            "swiftc failed for {name}:\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        bin_path
    };

    let bin = compile(
        tmp.path(),
        &image_host_src,
        &image_load_src,
        "image_load_fix",
    );

    // W1 seed 1: dropping notifyImageLoadedHook from ImageHost.swift must fail.
    let seeded_no_hook = image_host_src.replacen(
        "notifyImageLoadedHook(self, id, n.generation, view.loadedKind, source, view)",
        "",
        1,
    );
    assert_ne!(seeded_no_hook, image_host_src, "W1 hook anchor must exist");
    let bin_no_hook = compile(
        tmp.path(),
        &seeded_no_hook,
        &image_load_src,
        "image_load_seeded_no_hook",
    );

    // W1 seed 2: dropping the stale source fence in ImageLoad.swift must fail.
    let seeded_stale = image_load_src.replacen(
        "guard sessionView.currentImageSource(applied, id) == entry.identity.source else {",
        "guard true else {",
        1,
    );
    assert_ne!(
        seeded_stale, image_load_src,
        "W1 stale source anchor must exist"
    );
    let bin_stale = compile(
        tmp.path(),
        &image_host_src,
        &seeded_stale,
        "image_load_seeded_stale",
    );

    let Some(sim) = acquire_simulator() else {
        eprintln!("no simulator runtime; verified compilation & P9 symbol check only");
        return;
    };

    let run = |path: &Path| {
        Command::new("xcrun")
            .args(["simctl", "spawn", &sim.udid, path.to_str().unwrap()])
            .output()
            .expect("simctl spawn")
    };

    let res = run(&bin);
    let stdout = String::from_utf8_lossy(&res.stdout);
    let stderr = String::from_utf8_lossy(&res.stderr);
    assert!(
        res.status.success() && stdout.contains("IMAGE_LOAD_RUNTIME_PASSED"),
        "image_load test failed:\nstdout:\n{stdout}\nstderr:\n{stderr}"
    );

    let res_no_hook = run(&bin_no_hook);
    assert!(
        !res_no_hook.status.success(),
        "W1 seeded ImageHost without notifyImageLoadedHook MUST fail"
    );
    assert!(
        String::from_utf8_lossy(&res_no_hook.stderr).contains("expected 1 load event"),
        "unexpected no-hook stderr: {}",
        String::from_utf8_lossy(&res_no_hook.stderr)
    );

    let res_stale = run(&bin_stale);
    assert!(
        !res_stale.status.success(),
        "W1 seeded ImageLoad without stale source fence MUST fail"
    );
    assert!(
        String::from_utf8_lossy(&res_stale.stderr).contains("stale source load must be dropped"),
        "unexpected stale-fence stderr: {}",
        String::from_utf8_lossy(&res_stale.stderr)
    );
}
