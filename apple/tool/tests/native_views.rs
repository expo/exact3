//! Compilation, admission, and P9 isolation verification for app-owned Apple native views
//! (`apple/native-views/NativeViewHost.swift` + app `modules/apple/*.swift`, `LLP 1024`).
use std::fs;
use std::path::Path;
use std::process::Command;

fn repo_root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
}

#[test]
fn ios_admission_accepts_native_view_with_swift_module_and_refuses_without() {
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path().join("app");
    fs::create_dir(&app).unwrap();
    fs::write(
        app.join("app.json"),
        r#"{"name":"MapApp","app":{"id":"dev.exact.map","name":"MapApp"},"modules":["map-view"]}"#,
    )
    .unwrap();
    fs::write(
        app.join("app.contract"),
        r#"component App
  state last = ""
  action onMsg(msg: string)
    last = msg
  view
    column
      map-view city="sf" message=onMsg width=200 height=120 testId="map"
      text last testId="last"
"#,
    )
    .unwrap();
    let plan = contract::compile_path(&app.join("app.contract")).unwrap();

    // W1 negative control: missing modules/apple/*.swift must refuse iOS admission.
    let missing = exact_apple_tool::admit_ios_plan(&plan, &app, false);
    assert!(
        missing.is_err(),
        "iOS admission must refuse NativeView without modules/apple/*.swift"
    );
    let err_msgs: Vec<_> = missing
        .unwrap_err()
        .into_iter()
        .map(|r| r.message)
        .collect();
    assert!(
        err_msgs.iter().any(|m| m.contains("modules/apple/*.swift")),
        "unexpected refusal: {err_msgs:?}"
    );

    // Adding a Swift module under modules/apple/ admits the plan.
    fs::create_dir_all(app.join("modules/apple")).unwrap();
    fs::write(
        app.join("modules/apple/MapModule.swift"),
        r#"import UIKit
final class MapModule: ExactModule {
  override class var views: [String: ExactNativeFactory] {
    ["map-view": ExactNativeFactory(for: MapModule.self) { _, props, events in MapInstance(props, events) }]
  }
}
let exactModule: ExactModule.Type = MapModule.self
final class MapInstance: ExactNativeInstance {
  private let box = UIView()
  init(_ props: [String: String], _ events: ExactNativeEvents) {
    super.init(events: events)
    try? setProps(props)
  }
  override var view: ExactNativeView { box }
  override func setProps(_ props: [String: String]) throws {}
}
"#,
    )
    .unwrap();
    let admitted = exact_apple_tool::admit_ios_plan(&plan, &app, false);
    assert!(admitted.is_ok(), "expected iOS admission: {admitted:?}");
}

#[cfg(target_os = "macos")]
#[test]
fn native_view_host_and_app_swift_module_typecheck_for_ios_simulator() {
    let temp = tempfile::tempdir().unwrap();
    let stub = temp.path().join("Stubs.swift");
    let app_mod = temp.path().join("AppModule.swift");

    // Minimal host surface mirroring generated Scene.swift + SessionView hooks.
    fs::write(
        &stub,
        r#"import UIKit

enum SceneTable: UInt32 { case cliprect = 1, nativeviewdata = 2 }
enum SceneNativeEvent: UInt32 {
  case activate = 0, focus = 4, blur = 5, key = 6, hoverenter = 7, hoverleave = 8,
       controlchange = 20, load = 21, message = 22, submit = 23
}
struct ExactSceneClipRect { var x: Float = 0; var y: Float = 0; var width: Float = 0; var height: Float = 0 }
struct ExactSceneTarget { var revision: UInt64; var node: UInt32; var generation: UInt32 }
struct NativeTarget { var target: ExactSceneTarget }
func stringBytes(_ read: (UnsafeMutablePointer<Int>) -> UnsafePointer<UInt8>?) -> String {
  var count = 0
  return String(decoding: UnsafeBufferPointer(start: read(&count), count: count), as: UTF8.self)
}
func exact_snapshot_side_text(
  _ raw: UnsafeRawPointer?, _ table: UInt32, _ id: UInt64, _ count: UnsafeMutablePointer<Int>?
) -> UnsafePointer<UInt8>? {
  count?.pointee = 0
  return nil
}
final class Snapshot {
  let raw = UnsafeMutableRawPointer.allocate(byteCount: 1, alignment: 1)
  deinit { raw.deallocate() }
  func name(_ id: UInt32) -> String { "" }
  func nativeTarget(_ id: UInt32) -> NativeTarget? {
    NativeTarget(target: ExactSceneTarget(revision: 1, node: id, generation: 1))
  }
  func row<T>(_ id: UInt32, _ table: SceneTable) -> T? { nil }
}
final class SessionView: UIView {
  var snapshot: Snapshot? = Snapshot()
  var views: [UInt32: UIView] = [:]
  @discardableResult func nativeInput(
    _ input: NativeTarget, _ kind: SceneNativeEvent, request: UInt64 = 0,
    value: String = "", reportError: Bool = true
  ) -> Bool { true }
}
"#,
    )
    .unwrap();

    // App-owned Swift module matching `contract/reference/docs/recipes/native-views.md` verbatim style.
    fs::write(
        &app_mod,
        r#"import UIKit

final class DemoMapModule: ExactModule {
  override class var views: [String: ExactNativeFactory] {
    [
      "map-view": ExactNativeFactory(for: DemoMapModule.self) { mod, props, events in
        DemoMapInstance(mod, props, events)
      }
    ]
  }
  override func call(_ request: [String: Any]) throws -> [String: Any] {
    ["ok": true]
  }
}
let exactModule: ExactModule.Type = DemoMapModule.self

final class DemoMapInstance: ExactNativeInstance {
  private let surface = UIView()
  private let owner: DemoMapModule
  private var ticket: ExactTicket?
  init(_ owner: DemoMapModule, _ props: [String: String], _ events: ExactNativeEvents) {
    self.owner = owner
    super.init(events: events)
    try? setProps(props)
    events.intrinsicSize(CGSize(width: 320, height: 180))
    events.load()
    ticket = owner.context.frames { _ in }
  }
  override var view: ExactNativeView { surface }
  override var containerAutoresizingMask: UIView.AutoresizingMask { .flexibleHeight }
  override func setProps(_ props: [String: String]) throws {
    surface.accessibilityValue = props["city"]
  }
  override func destroy() {
    ticket?.stop()
    ticket = nil
  }
}
"#,
    )
    .unwrap();

    let sdk = Command::new("xcrun")
        .args(["--sdk", "iphonesimulator", "--show-sdk-path"])
        .output()
        .expect("xcrun iphonesimulator sdk path");
    assert!(sdk.status.success(), "missing iphonesimulator SDK");
    let sdk_path = String::from_utf8_lossy(&sdk.stdout).trim().to_owned();

    let host_swift = repo_root().join("apple/native-views/NativeViewHost.swift");
    let out = Command::new("xcrun")
        .args([
            "--sdk",
            "iphonesimulator",
            "swiftc",
            "-typecheck",
            "-parse-as-library",
            "-swift-version",
            "5",
            "-sdk",
            &sdk_path,
            "-target",
            "arm64-apple-ios16.0-simulator",
        ])
        .arg(&stub)
        .arg(&host_swift)
        .arg(&app_mod)
        .output()
        .expect("run swiftc typecheck");
    assert!(
        out.status.success(),
        "NativeViewHost.swift + app module failed to typecheck:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
}
