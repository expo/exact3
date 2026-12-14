#[path = "../navigation_forms/observer.rs"]
mod observer;

use exact_apple_tool::{
    build::{self, Options},
    root, run, run_swift, sdk_tool,
    simulator::Simulator,
    strings, Result,
};
use std::{fs, path::Path};

const DEDUP_SEED_ANCHOR: &str =
    "  @available(iOS 17.0, *)\n  static func deduplicateAlertActionViews(_ alert: UIAlertController) {\n    guard let root = alert.viewIfLoaded else { return }\n";

const DEDUP_SEED_REPLACEMENT: &str =
    "  @available(iOS 17.0, *)\n  static func deduplicateAlertActionViews(_ alert: UIAlertController) {\n    return\n    guard let root = alert.viewIfLoaded else { return }\n";

fn mutated_dialogs_seed(dialogs_src: &str) -> String {
    assert_eq!(
        dialogs_src.matches(DEDUP_SEED_ANCHOR).count(),
        1,
        "W1 seed anchor in Dialogs.swift must match uniquely"
    );
    let seed_src = dialogs_src.replacen(DEDUP_SEED_ANCHOR, DEDUP_SEED_REPLACEMENT, 1);
    assert_ne!(
        seed_src, dialogs_src,
        "W1 seed mutation must alter Dialogs.swift"
    );
    seed_src
}

const DIRECT_APP_HARNESS: &str = r##"import Foundation
import UIKit

enum SceneTable: UInt32 { case dialog = 1, dialogpart = 2, invocation = 3 }
enum SceneKind: UInt32 { case box = 1, text = 2, button = 3, field = 4 }
enum SceneFlag { static let disabled: UInt32 = 1 << 0 }
enum SceneNativeEvent: UInt32 { case activate = 1, close = 2, requestclose = 3 }
struct ExactSceneHeader { var session: UInt64 = 1; var revision: UInt64 = 1; var generation: UInt64 = 1 }
struct ExactSceneTarget: Sendable { var revision: UInt64 = 1; var node: UInt32 = 1; var generation: UInt32 = 1 }
struct NativeTarget: Sendable { var target: ExactSceneTarget }
struct ExactSceneNode {
  var node: UInt32 = 0; var generation: UInt32 = 1; var kind: UInt32 = 1; var flags: UInt32 = 0
  var width: Float = 200; var height: Float = 160
}
struct ExactSceneDialog { var node: UInt32 = 0; var kind: UInt32 = 0; var commanded: UInt32 = 1; var closedby: UInt32 = 1 }
struct ExactSceneDialogPart { var node: UInt32 = 0; var owner: UInt32 = 0; var part: UInt32 = 0; var style: UInt32 = 0 }
struct ExactSceneInvocation { var target: UInt32 = 0; var command: UInt32 = 0 }
struct ExactSceneNativeDecision { var request: UInt64 = 0; var node: UInt32 = 0; var generation: UInt32 = 0; var allowed: UInt32 = 0 }
struct ExactSceneAcknowledgement { var session: UInt64 = 0; var revision: UInt64 = 0; var generation: UInt64 = 0 }
final class SceneContent: UIView { weak var host: SessionView? }

func argument(_ name: String) -> String? { nil }
func exact_snapshot_side_text(
  _ r: UnsafeRawPointer?, _ t: UInt32, _ k: UInt64, _ n: UnsafeMutablePointer<Int>?
) -> UnsafePointer<UInt8>? {
  n?.pointee = Int(k)
  return nil
}
func exact_session_native_decision(
  _ s: UnsafeMutableRawPointer?, _ o: UnsafeMutablePointer<ExactSceneNativeDecision>?
) -> Bool { false }
func stringBytes(_ read: (UnsafeMutablePointer<Int>) -> UnsafePointer<UInt8>?) -> String {
  var key = 0
  _ = read(&key)
  return key == 2 ? "Sheet options" : "Confirm action?"
}
func takeDialogCommands(
  _ s: UnsafeMutableRawPointer, _ ack: UnsafeMutablePointer<ExactSceneAcknowledgement>,
  _ ctx: UnsafeMutableRawPointer?, _ cb: @convention(c) (UnsafeMutableRawPointer?, UInt32, Bool) -> Void
) -> Bool { true }
func publishDialogStack(_ s: UnsafeMutableRawPointer, _ p: UnsafePointer<UInt32>?, _ n: Int) {}

final class Snapshot {
  let raw = UnsafeMutableRawPointer.allocate(byteCount: 1, alignment: 1)
  deinit { raw.deallocate() }
  var header = ExactSceneHeader()
  var all: [UInt32] = [1, 10, 11, 12, 13, 14, 15, 2, 21, 22]
  var entries: [UInt32] = []
  var dialogs: [UInt32: ExactSceneDialog] = [
    1: ExactSceneDialog(node: 1, kind: 0, commanded: 1, closedby: 1),
    2: ExactSceneDialog(node: 2, kind: 2, commanded: 1, closedby: 1),
  ]
  var parts: [UInt32: ExactSceneDialogPart] = [
    10: ExactSceneDialogPart(node: 10, owner: 1, part: 2, style: 0),
    11: ExactSceneDialogPart(node: 11, owner: 1, part: 4, style: 1),
    12: ExactSceneDialogPart(node: 12, owner: 1, part: 4, style: 2),
    13: ExactSceneDialogPart(node: 13, owner: 1, part: 4, style: 0),
    14: ExactSceneDialogPart(node: 14, owner: 1, part: 4, style: 0),
    21: ExactSceneDialogPart(node: 21, owner: 2, part: 4, style: 0),
    22: ExactSceneDialogPart(node: 22, owner: 2, part: 4, style: 2),
  ]
  var names: [UInt32: String] = [
    11: "Cancel",
    12: "Confirm",
    13: "More",
    14: "Disabled",
    21: "Archive",
    22: "Delete",
  ]
  var texts: [UInt32: String] = [
    10: "This action cannot be undone.",
  ]
  var disabledNodes: Set<UInt32> = [14]
  func subtree(_ roots: [UInt32]) -> [UInt32] {
    if roots == [1] { return [1, 10, 11, 12, 13, 14, 15] }
    if roots == [2] { return [2, 21, 22] }
    return roots
  }
  func parent(_ id: UInt32) -> Int64 { -1 }
  func node(_ id: UInt32) -> ExactSceneNode? {
    let kind: UInt32 = id == 10 ? SceneKind.text.rawValue : (id == 15 ? SceneKind.field.rawValue : SceneKind.button.rawValue)
    let flags: UInt32 = disabledNodes.contains(id) ? SceneFlag.disabled : 0
    return ExactSceneNode(node: id, generation: 1, kind: kind, flags: flags)
  }
  func name(_ id: UInt32) -> String { names[id] ?? "" }
  func text(_ id: UInt32) -> String { texts[id] ?? "" }
  func inert(_ id: UInt32) -> Bool { false }
  func nativeTarget(_ id: UInt32) -> NativeTarget? {
    NativeTarget(target: ExactSceneTarget(revision: 1, node: id, generation: 1))
  }
  func row<T>(_ id: UInt32, _ table: SceneTable) -> T? {
    switch table {
    case .dialog: return dialogs[id] as? T
    case .dialogpart: return parts[id] as? T
    case .invocation: return nil
    }
  }
}

final class SessionView: UIView {
  var session: UnsafeMutableRawPointer? = nil
  var snapshot: Snapshot? = Snapshot()
  var views: [UInt32: UIView] = [:]
  var navigation: [UInt32: UINavigationController] = [:]
  var departingLayers = Set<CALayer>()
  lazy var dialogues = DialogHost(self)
  var modals: SessionView { self }
  func isRetiring(_ view: UIViewController) -> Bool { false }
  func presentWaitingModals() {}
  var operationWork: [String: Int] = [:]
  var revisionWork: [String: [UInt32]] = [:]
  var ids: [UInt32: String] = [
    11: "alert-cancel",
    12: "alert-confirm",
    14: "alert-disabled",
    21: "sheet-archive",
    22: "sheet-delete",
  ]
  var onActivate: ((UInt32) -> Void)?
  var onPromptChange: ((String) -> Void)?
  weak var promptField: UITextField?
  func worked(_ name: String, _ id: UInt32) {}
  func refuse(_ msg: String) {}
  func testIdentifier(_ id: UInt32) -> String? { ids[id] }
  func adoptPromptField(_ id: UInt32, _ field: UITextField) {
    field.placeholder = "Reason"
    field.accessibilityIdentifier = "alert-reason"
    field.autocapitalizationType = .none
    field.autocorrectionType = .no
    field.spellCheckingType = .no
    field.addTarget(self, action: #selector(promptChanged(_:)), for: .editingChanged)
    promptField = field
  }
  @objc private func promptChanged(_ sender: UITextField) {
    onPromptChange?(sender.text ?? "")
  }
  func attachStack(_ nav: UINavigationController, to view: UIView, owner: UIViewController) {}
  @discardableResult func nativeInput(
    _ t: NativeTarget, _ k: SceneNativeEvent, request: UInt64 = 0, value: String = "",
    reportError: Bool = true
  ) -> Bool {
    if k == .activate { onActivate?(t.target.node) }
    return true
  }
}

extension DialogHost {
  func allowsRetiredAlertHandler() -> Bool { false }
  func auditDialogDetached(_ host: SessionView) {}
  func auditDialogInnerCover(_ content: SceneContent) {}
  func auditDialogFocus(_ phase: String, _ labels: [String]) {}
}

#if DIRECT_APP_MAIN
final class ProbeController: UIViewController {
  private let host = SessionView()
  private var dialogues: DialogHost { host.dialogues }
  private let statusLabel = UILabel()
  private let promptLabel = UILabel()
  private let voLabel = UILabel()
  private let syntheticLabel = UILabel()

  override func loadView() {
    view = host
  }

  override func viewDidLoad() {
    super.viewDidLoad()
    host.backgroundColor = .systemBackground
    host.onActivate = { [weak self] node in
      self?.promptLabel.text = "prompt:\(self?.host.promptField?.text ?? "")"
      switch node {
      case 11: self?.statusLabel.text = "choice:cancel"
      case 12: self?.statusLabel.text = "choice:confirm"
      case 13: self?.statusLabel.text = "choice:more"
      case 14: self?.statusLabel.text = "choice:disabled"
      case 21: self?.statusLabel.text = "choice:sheet-archive"
      case 22: self?.statusLabel.text = "choice:sheet-delete"
      default: break
      }
    }
    host.onPromptChange = { [weak self] value in
      guard let self, let snapshot = self.host.snapshot else { return }
      switch value.lowercased() {
      case "enable":
        snapshot.disabledNodes = [12]
        snapshot.texts[10] = "Updated while open."
        self.dialogues.refresh(replaced: [])
      case "enablex":
        snapshot.disabledNodes = [14]
        snapshot.texts[10] = "This action cannot be undone."
        self.dialogues.refresh(replaced: [])
      case "clear":
        self.host.ids[12] = nil
        self.dialogues.setTestIdentifier(12, nil)
      default:
        break
      }
    }

    let openBtn = makeButton("Open Alert", id: "open-alert", y: 100, action: #selector(openAlert))
    let renameBtn = makeButton("Open Rename Alert", id: "open-rename-alert", y: 156, action: #selector(openRenameAlert))
    let sheetBtn = makeButton("Open Sheet", id: "open-sheet", y: 212, action: #selector(openSheet))
    host.addSubview(openBtn)
    host.addSubview(renameBtn)
    host.addSubview(sheetBtn)
    host.views[99] = sheetBtn

    statusLabel.text = "choice:none"
    statusLabel.accessibilityIdentifier = "status-label"
    statusLabel.frame = CGRect(x: 40, y: 270, width: 300, height: 32)
    host.addSubview(statusLabel)

    promptLabel.text = "prompt:none"
    promptLabel.accessibilityIdentifier = "prompt-label"
    promptLabel.frame = CGRect(x: 40, y: 306, width: 300, height: 32)
    host.addSubview(promptLabel)

    voLabel.text = "vo-buttons:none"
    voLabel.accessibilityIdentifier = "vo-label"
    voLabel.frame = CGRect(x: 40, y: 342, width: 320, height: 32)
    host.addSubview(voLabel)

    dialogues.refresh(replaced: [])

    syntheticLabel.text = runSyntheticCheck() ? "synthetic:pass" : "synthetic:fail"
    syntheticLabel.accessibilityIdentifier = "synthetic-label"
    syntheticLabel.frame = CGRect(x: 40, y: 378, width: 300, height: 32)
    host.addSubview(syntheticLabel)
  }

  private func makeButton(_ title: String, id: String, y: CGFloat, action: Selector) -> UIButton {
    let btn = UIButton(type: .system)
    btn.setTitle(title, for: .normal)
    btn.accessibilityIdentifier = id
    btn.frame = CGRect(x: 40, y: y, width: 240, height: 44)
    btn.addTarget(self, action: action, for: .touchUpInside)
    return btn
  }

  private func accessibleElements(in view: UIView) -> [UIView] {
    if view.isHidden || view.alpha <= 0.01 || view.accessibilityElementsHidden { return [] }
    if view.isAccessibilityElement { return [view] }
    return view.subviews.flatMap { accessibleElements(in: $0) }
  }

  private func recordAccessibleAlertButtons() {
    guard let alert = presentedViewController as? UIAlertController,
      let root = alert.viewIfLoaded
    else { return }
    let labels = accessibleElements(in: root)
      .filter { $0.accessibilityTraits.contains(.button) }
      .compactMap(\.accessibilityLabel)
      .sorted()
    voLabel.text = "vo-buttons:\(labels.joined(separator: ","))"
  }

  @objc private func openAlert() {
    host.ids[12] = "alert-confirm"
    host.snapshot?.disabledNodes = [14]
    host.snapshot?.texts[10] = "This action cannot be undone."
    dialogues.show(1)
    DispatchQueue.main.async { [weak self] in
      self?.recordAccessibleAlertButtons()
    }
  }

  @objc private func openRenameAlert() {
    host.ids[12] = "alert-confirm"
    host.snapshot?.disabledNodes = [14]
    host.snapshot?.texts[10] = "This action cannot be undone."
    dialogues.show(1)
    DispatchQueue.main.async { [weak self] in
      guard let self else { return }
      self.host.ids[12] = "alert-confirm-renamed"
      self.dialogues.setTestIdentifier(12, "alert-confirm-renamed")
    }
  }

  @objc private func openSheet() {
    dialogues.show(2, invoker: 99)
  }

  private func runSyntheticCheck() -> Bool {
    let alert = UIAlertController(title: "Synthetic", message: nil, preferredStyle: .alert)
    let outer = UIView(frame: CGRect(x: 0, y: 0, width: 200, height: 48))
    outer.accessibilityIdentifier = "synth-cancel"
    outer.accessibilityLabel = "Cancel"
    outer.accessibilityTraits = .button
    outer.isAccessibilityElement = true
    let dup = UIView(frame: outer.bounds)
    dup.accessibilityIdentifier = "synth-cancel"
    dup.accessibilityLabel = "Cancel"
    dup.accessibilityTraits = .button
    dup.isAccessibilityElement = true
    outer.addSubview(dup)
    alert.view.addSubview(outer)

    let nonButtonOuter = UIView(frame: CGRect(x: 0, y: 56, width: 200, height: 48))
    nonButtonOuter.accessibilityIdentifier = "synth-wrap"
    nonButtonOuter.isAccessibilityElement = true
    let nestedButton = UIView(frame: nonButtonOuter.bounds)
    nestedButton.accessibilityIdentifier = "synth-wrap"
    nestedButton.accessibilityTraits = .button
    nonButtonOuter.addSubview(nestedButton)
    alert.view.addSubview(nonButtonOuter)

    let buttonWithField = UIView(frame: CGRect(x: 0, y: 112, width: 200, height: 48))
    buttonWithField.accessibilityIdentifier = "synth-field"
    buttonWithField.accessibilityTraits = .button
    buttonWithField.isAccessibilityElement = true
    let field = UITextField(frame: buttonWithField.bounds)
    field.accessibilityIdentifier = "synth-field"
    buttonWithField.addSubview(field)
    alert.view.addSubview(buttonWithField)

    let group = UIView()
    group.accessibilityIdentifier = "group"
    group.accessibilityLabel = "Same title"
    group.isAccessibilityElement = true
    group.accessibilityTraits = .button
    for id in ["group", "different"] {
      let child = UIButton()
      child.accessibilityIdentifier = id
      child.accessibilityLabel = "Same title"
      group.addSubview(child)
    }
    alert.view.addSubview(group)
    var autoEmpty = true
    var nonButtonUntouched = true
    var fieldParentUntouched = true
    if #available(iOS 17.0, *) {
      // Explicit starting lists avoid UIKit's version-dependent default for an unset list.
      outer.automationElements = [dup]
      group.automationElements = group.subviews
      nonButtonOuter.automationElements = [nestedButton]
      buttonWithField.automationElements = [field]
      DialogHost.deduplicateAlertActionViews(alert)
      autoEmpty = outer.automationElements?.isEmpty == true
        && (group.automationElements as? [UIView]) == group.subviews
      nonButtonUntouched = (nonButtonOuter.automationElements?.first as? UIView) === nestedButton
      fieldParentUntouched = (buttonWithField.automationElements?.first as? UIView) === field
    }
    dialogues.setTestIdentifier(10, "non-action")
    dialogues.setTestIdentifier(12, "unpresented-id")
    host.ids[12] = "alert-confirm"
    return outer.isAccessibilityElement
      && outer.accessibilityIdentifier == "synth-cancel"
      && outer.accessibilityLabel == "Cancel"
      && outer.accessibilityTraits.contains(.button)
      && autoEmpty
      && nonButtonUntouched
      && fieldParentUntouched
      && dup.isAccessibilityElement
      && !dup.accessibilityElementsHidden
      && dup.accessibilityIdentifier == "synth-cancel"
  }
}

@main final class AppDelegate: UIResponder, UIApplicationDelegate {
  func application(
    _ app: UIApplication, configurationForConnecting s: UISceneSession,
    options: UIScene.ConnectionOptions
  ) -> UISceneConfiguration {
    let cfg = UISceneConfiguration(name: "Probe", sessionRole: s.role)
    cfg.delegateClass = SceneDelegate.self
    return cfg
  }
}

final class SceneDelegate: UIResponder, UIWindowSceneDelegate {
  var window: UIWindow?
  func scene(
    _ scene: UIScene, willConnectTo session: UISceneSession,
    options: UIScene.ConnectionOptions
  ) {
    guard let ws = scene as? UIWindowScene else { return }
    let w = UIWindow(windowScene: ws)
    w.rootViewController = ProbeController()
    self.window = w
    w.makeKeyAndVisible()
  }
}
#endif
"##;

fn compile_direct_alert_app(
    dir: &Path,
    sdk: &str,
    variant: &str,
    dialogs_swift: &Path,
    harness_swift: &Path,
) -> Result<std::path::PathBuf> {
    let bundle = dir.join(format!("AlertDup-{variant}.app"));
    fs::create_dir_all(&bundle).map_err(|e| e.to_string())?;
    let id = format!("org.exact.alert-action-dup.{variant}");
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>AlertDup</string>
<key>CFBundleIdentifier</key><string>{id}</string>
<key>CFBundleName</key><string>AlertDup</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>1.0</string>
<key>CFBundleVersion</key><string>1</string>
<key>MinimumOSVersion</key><string>16.0</string>
<key>UIDeviceFamily</key><array><integer>1</integer></array>
<key>UILaunchScreen</key><dict/>
<key>UIApplicationSceneManifest</key><dict>
  <key>UIApplicationSupportsMultipleScenes</key><false/>
  <key>UISceneConfigurations</key><dict>
    <key>UIWindowSceneSessionRoleApplication</key><array><dict>
      <key>UISceneConfigurationName</key><string>Probe</string>
      <key>UISceneClassName</key><string>UIWindowScene</string>
      <key>UISceneDelegateClassName</key><string>AlertDup.SceneDelegate</string>
    </dict></array>
  </dict>
</dict>
</dict></plist>"#
    );
    fs::write(bundle.join("Info.plist"), plist).map_err(|e| e.to_string())?;
    let executable = bundle.join("AlertDup");
    let args = vec![
        "swiftc".into(),
        "-parse-as-library".into(),
        "-sdk".into(),
        sdk.to_owned(),
        "-target".into(),
        "arm64-apple-ios16.0-simulator".into(),
        "-swift-version".into(),
        "6".into(),
        "-module-name".into(),
        "AlertDup".into(),
        "-D".into(),
        "ALERTS".into(),
        "-D".into(),
        "TEST_IDENTIFIERS".into(),
        "-D".into(),
        "FIELD".into(),
        "-D".into(),
        "DIRECT_APP_MAIN".into(),
        dialogs_swift.display().to_string(),
        harness_swift.display().to_string(),
        "-o".into(),
        executable.display().to_string(),
    ];
    run_swift(&args, dir)?;
    run(
        "/usr/bin/codesign",
        &[
            "--force".into(),
            "--sign".into(),
            "-".into(),
            bundle.display().to_string(),
        ],
    )?;
    Ok(bundle)
}

fn direct_app_harness() -> String {
    let applier = include_str!("../../../swift/Applier.swift");
    let helpers = super::applier_helpers::extract_applier_animation_helpers(applier);
    format!("{helpers}\n{DIRECT_APP_HARNESS}")
}

#[test]
fn alert_action_deduplication_contract_seed_and_swift6_matrix() -> Result<()> {
    let contract_path = root().join("apple/tool/tests/alerts/alert_action_duplicates.contract");
    let plan = contract::compile_path(&contract_path).map_err(|e| format!("{e:?}"))?;
    assert!(exact_apple_tool::selection::alerts(&plan));
    assert!(exact_apple_tool::selection::test_identifiers(&plan));

    let dialogs_path = root().join("apple/swift/Dialogs.swift");
    let dialogs_src = fs::read_to_string(&dialogs_path).map_err(|e| e.to_string())?;
    let _ = mutated_dialogs_seed(&dialogs_src);

    #[cfg(target_os = "macos")]
    {
        let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
        let harness = dir.path().join("Harness.swift");
        fs::write(&harness, direct_app_harness()).map_err(|e| e.to_string())?;
        let sdk = sdk_tool(
            "xcrun",
            &strings(&["--sdk", "iphonesimulator", "--show-sdk-path"]),
        )?;
        for defines in [
            &[][..],
            &["ALERTS"][..],
            &["ALERTS", "DEVELOPMENT"][..],
            &["ALERTS", "TEST_IDENTIFIERS"][..],
            &["ALERTS", "TEST_IDENTIFIERS", "DEVELOPMENT"][..],
            &["ALERTS", "NAVIGATION"][..],
            &["ALERTS", "TEST_IDENTIFIERS", "NAVIGATION"][..],
            &[
                "ALERTS",
                "TEST_IDENTIFIERS",
                "NAVIGATION",
                "DIALOG_COMMANDS",
                "FIELD",
                "DEVELOPMENT",
            ][..],
        ] {
            let mut args = vec![
                "swiftc".into(),
                "-typecheck".into(),
                "-parse-as-library".into(),
                "-swift-version".into(),
                "6".into(),
                "-sdk".into(),
                sdk.clone(),
                "-target".into(),
                "arm64-apple-ios16.0-simulator".into(),
            ];
            for flag in defines {
                args.push("-D".into());
                args.push((*flag).into());
            }
            args.push(dialogs_path.display().to_string());
            args.push(harness.display().to_string());
            run_swift(&args, dir.path())?;
        }
    }
    Ok(())
}

#[test]
#[ignore = "verifies UIAlertController action deduplication and paired W1 negative seed on a live iOS Simulator via XCTest"]
fn alert_actions_expose_one_automation_button_each_with_w1_seed() -> Result<()> {
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let contract_path = root().join("apple/tool/tests/alerts/alert_action_duplicates.contract");
    let contract_product = build::build_app_core_from(
        Options {
            simulator: true,
            development: false,
            reference: false,
        },
        "alert-action-duplicates",
        &contract_path,
    )?;

    let dialogs_path = root().join("apple/swift/Dialogs.swift");
    let dialogs_src = fs::read_to_string(&dialogs_path).map_err(|e| e.to_string())?;
    let seed_dialogs = dir.path().join("DialogsSeed.swift");
    fs::write(&seed_dialogs, mutated_dialogs_seed(&dialogs_src)).map_err(|e| e.to_string())?;

    let harness_path = dir.path().join("Harness.swift");
    fs::write(&harness_path, direct_app_harness()).map_err(|e| e.to_string())?;
    let sdk = sdk_tool(
        "xcrun",
        &strings(&["--sdk", "iphonesimulator", "--show-sdk-path"]),
    )?;

    let control_bundle =
        compile_direct_alert_app(dir.path(), &sdk, "control", &dialogs_path, &harness_path)?;
    let seed_bundle =
        compile_direct_alert_app(dir.path(), &sdk, "seed", &seed_dialogs, &harness_path)?;

    let mut device = Simulator::named(&format!("alert-action-dup-{}", std::process::id()))?;
    let result = (|| -> Result<()> {
        observer::install(&device.id, &contract_product.bundle)?;
        observer::install(&device.id, &control_bundle)?;
        observer::install(&device.id, &seed_bundle)?;
        observer::observe(
            &device.id,
            &dir.path().join("observe"),
            include_str!("AlertActionSnapshot.swift"),
            "AX ",
        )?;
        Ok(())
    })();
    let deleted = device.delete();
    result?;
    deleted
}
