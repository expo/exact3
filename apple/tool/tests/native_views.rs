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
    let scene_h = temp.path().join("Scene.h");
    let bridge_h = temp.path().join("Bridge.h");
    let scene_swift = temp.path().join("Scene.swift");
    let stub = temp.path().join("Stubs.swift");
    let links = temp.path().join("Links.swift");
    let callers = temp.path().join("Callers.swift");
    let app_mod = temp.path().join("AppModule.swift");

    // Real generated scene C header and Swift enums/readers (`exact_scene`).
    fs::write(&scene_h, exact_scene::NATIVE_C_HEADER).unwrap();
    fs::write(
        &bridge_h,
        "#pragma once\n#define NATIVE_HINTS 1\n#include \"Session.h\"\n",
    )
    .unwrap();
    fs::write(&scene_swift, exact_scene::NATIVE_SWIFT).unwrap();

    // Minimal `SessionView` host shell paired with real `Snapshot.swift` and `NativeInput.swift`.
    fs::write(
        &stub,
        r#"import UIKit

final class SessionView: UIView {
  var session: UnsafeMutableRawPointer?
  var snapshot: Snapshot?
  var views: [UInt32: UIView] = [:]
  func sessionError() -> String { "" }
  func refuse(_ message: String) {}
  func runPosted() {}
}
"#,
    )
    .unwrap();

    // Real generated Links.swift hooks for `native_views == true`.
    fs::write(
        &links,
        format!(
            "import UIKit\n{}",
            exact_apple_tool::build::native_views::NATIVE_VIEW_HOOKS
        ),
    )
    .unwrap();

    // Unqualified `extension SessionView` call sites matching Applier.swift, ApplierApply.swift,
    // RowRecycle.swift, and Style.swift alongside their private generic fallbacks.
    fs::write(
        &callers,
        r#"import UIKit

extension SessionView {
  func verifyNativeViewHooks(_ id: UInt32, _ view: UIView, _ layer: CALayer?) -> Bool {
    _ = nativeViewType(self)
    nativeViewFace(self, id)
    clipNativeViewCornersHook(self, id, layer)
    let isNative = isNativeViewHook(self, view)
    retireNativeView(self, view)
    resetRecycledNativeView(self, view)
    disposeNativeViews(self)
    return isNative
  }
}

@inline(__always) private func nativeViewType<T: UIView>(_: T) -> UIView.Type? { nil }
@inline(__always) private func nativeViewFace<T: UIView>(_: T, _: UInt32) {}
@inline(__always) private func clipNativeViewCornersHook<T: UIView>(_: T, _: UInt32, _: CALayer?) {}
@inline(__always) private func isNativeViewHook<T: UIView>(_: T, _: UIView) -> Bool { false }
@inline(__always) private func retireNativeView<T: UIView>(_: T, _: UIView) {}
@inline(__always) private func resetRecycledNativeView<T: UIView>(_: T, _: UIView) {}
@inline(__always) private func disposeNativeViews<T: UIView>(_: T) {}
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

    let include_dir = repo_root().join("apple/include");
    let snapshot_swift = repo_root().join("apple/swift/Snapshot.swift");
    let native_input_swift = repo_root().join("apple/swift/NativeInput.swift");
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
            "-I",
        ])
        .arg(&include_dir)
        .arg("-I")
        .arg(temp.path())
        .arg("-import-objc-header")
        .arg(&bridge_h)
        .arg(&scene_swift)
        .arg(&snapshot_swift)
        .arg(&native_input_swift)
        .arg(&stub)
        .arg(&links)
        .arg(&callers)
        .arg(&host_swift)
        .arg(&app_mod)
        .output()
        .expect("run swiftc typecheck");
    assert!(
        out.status.success(),
        "NativeViewHost.swift + Links.swift + app module failed to typecheck:\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[cfg(target_os = "macos")]
#[test]
#[ignore = "builds a Core app and opens it on an owned iOS simulator"]
fn standalone_native_view_reaches_contract_and_preserves_its_accessibility_subtree(
) -> exact_apple_tool::Result<()> {
    use exact_apple_tool::{build, simulator::Simulator};
    use std::time::{Duration, Instant};
    let temp = tempfile::tempdir().unwrap();
    let app = temp.path();
    fs::create_dir_all(app.join("modules/apple")).unwrap();
    fs::write(
        app.join("app.json"),
        r#"{"name":"Panel","app":{"id":"dev.exact.panel","name":"Panel"},"modules":["city-panel"]}"#,
    ).unwrap();
    // No links, fields, test identifiers or accessibility roles to select extra input paths.
    let source = app.join("app.contract");
    fs::write(
        &source,
        r#"component App:
  state city = "sf"
  action receive(value: string):
    city = value
  view:
    main:
      city-panel city=city message=receive width=200 height=120
"#,
    )
    .unwrap();
    fs::write(app.join("modules/apple/Panel.swift"), r#"import UIKit
let exactModule: ExactModule.Type = PanelModule.self
final class PanelModule: ExactModule {
  override class var views: [String: ExactNativeFactory] {
    ["city-panel": ExactNativeFactory(for: PanelModule.self) { _, _, events in Panel(events: events) }]
  }
}
final class Panel: ExactNativeInstance {
  let control = UIButton()
  override var view: UIView { control }
  override init(events: ExactNativeEvents) {
    super.init(events: events)
    DispatchQueue.main.async { [weak self] in self?.events.message("tokyo") }
  }
  override func setProps(_ props: [String: String]) throws {
    guard props["city"] == "tokyo" else { return }
    DispatchQueue.main.async { [weak self] in
      guard let box = self?.control.superview else { return }
      var ancestor = box.superview
      while let parent = ancestor {
        if let session = parent as? SessionView {
          let visible = session.accessibleContent(nil).contains { ($0 as? UIView) === box }
          let dir = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
          let result = visible ? "visible" : "missing"
          try? result.write(to: dir.appendingPathComponent("result"), atomically: true, encoding: .utf8)
          return
        }
        ancestor = parent.superview
      }
    }
  }
}
"#).unwrap();
    let name = format!("native-panel-{}", std::process::id());
    let product = build::build_app_core_from(
        build::Options {
            simulator: true,
            development: false,
            reference: false,
        },
        &name,
        &source,
    )?;
    let mut device = Simulator::named(&name)?;
    let result = (|| -> exact_apple_tool::Result<_> {
        device.install(&product)?;
        let report = device.documents(&product)?.join("result");
        device.start(&product, &[])?;
        let deadline = Instant::now() + Duration::from_secs(12);
        while !report.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(100));
        }
        Ok(fs::read_to_string(report).ok())
    })();
    device.delete()?;
    assert_eq!(result?.as_deref(), Some("visible"));
    Ok(())
}
