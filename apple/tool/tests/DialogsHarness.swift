import Foundation
import UIKit

func argument(_ name: String) -> String? { nil }
func stringBytes(_ read: (UnsafeMutablePointer<Int>) -> UnsafePointer<UInt8>?) -> String {
  var count = 0
  return String(decoding: UnsafeBufferPointer(start: read(&count), count: count), as: UTF8.self)
}

enum SceneTable: UInt32 {
  case dialog = 1
  case dialogpart = 2
  case invocation = 3
}
enum SceneKind: UInt32 {
  case box = 1
  case text = 2
  case button = 3
  case field = 4
}
enum SceneFlag { static let disabled: UInt32 = 1 << 0 }
enum SceneNativeEvent: UInt32 {
  case activate = 1
  case close = 2
  case requestclose = 3
}
struct ExactSceneHeader {
  var session: UInt64 = 1
  var revision: UInt64 = 1
  var generation: UInt64 = 1
}
struct ExactSceneTarget {
  var revision: UInt64
  var node: UInt32
  var generation: UInt32
}
struct NativeTarget { var target: ExactSceneTarget }
struct ExactSceneNode {
  var node: UInt32
  var generation: UInt32
  var kind: UInt32
  var flags: UInt32
  var width: Float
  var height: Float
}
struct ExactSceneDialog {
  var node: UInt32
  var kind: UInt32
  var commanded: UInt32
  var closedby: UInt32
}
struct ExactSceneDialogPart {
  var node: UInt32
  var owner: UInt32
  var part: UInt32
  var style: UInt32
}
struct ExactSceneInvocation {
  var target: UInt32
  var command: UInt32
}
struct ExactSceneNativeDecision {
  var request: UInt64 = 0
  var node: UInt32 = 0
  var generation: UInt32 = 0
  var allowed: UInt32 = 0
}
func exact_snapshot_side_text(
  _ raw: UnsafeRawPointer?, _ table: UInt32, _ id: UInt64, _ count: UnsafeMutablePointer<Int>?
) -> UnsafePointer<UInt8>? {
  count?.pointee = 0
  return nil
}
func exact_session_native_decision(
  _ session: UnsafeMutableRawPointer?, _ out: UnsafeMutablePointer<ExactSceneNativeDecision>?
) -> Bool { false }

final class SceneContent: UIView { weak var host: SessionView? }

final class Snapshot {
  let raw = UnsafeMutableRawPointer.allocate(byteCount: 1, alignment: 1)
  deinit { raw.deallocate() }
  var header = ExactSceneHeader()
  var all: [UInt32] = [1, 2, 3, 4]
  var dialogs: [UInt32: ExactSceneDialog] = [:]
  var parts: [UInt32: ExactSceneDialogPart] = [:]
  var nodes: [UInt32: ExactSceneNode] = [:]
  var names: [UInt32: String] = [:]
  var texts: [UInt32: String] = [:]
  var inertNodes: Set<UInt32> = []
  func subtree(_ roots: [UInt32]) -> [UInt32] { all }
  func node(_ id: UInt32) -> ExactSceneNode? { nodes[id] }
  func name(_ id: UInt32) -> String { names[id] ?? "" }
  func text(_ id: UInt32) -> String { texts[id] ?? "" }
  func inert(_ id: UInt32) -> Bool { inertNodes.contains(id) }
  func nativeTarget(_ id: UInt32) -> NativeTarget? {
    nodes[id].map {
      NativeTarget(
        target: ExactSceneTarget(revision: header.revision, node: id, generation: $0.generation))
    }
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
  var session: UnsafeMutableRawPointer? = UnsafeMutableRawPointer.allocate(
    byteCount: 1, alignment: 1)
  var snapshot: Snapshot? = Snapshot()
  var views: [UInt32: UIView] = [:]
  var departingLayers = Set<CALayer>()
  var refusals: [String] = []
  var events: [(UInt32, SceneNativeEvent)] = []
  lazy var dialogues = DialogHost(self)
  func worked(_ kind: String, _ id: UInt32) {}
  func refuse(_ msg: String) { refusals.append(msg) }
  @discardableResult func nativeInput(
    _ input: NativeTarget, _ kind: SceneNativeEvent, request: UInt64 = 0, value: String = "",
    reportError: Bool = true
  ) -> Bool {
    events.append((input.target.node, kind))
    return true
  }
}

extension DialogHost {
  func allowsRetiredAlertHandler() -> Bool { false }
  func auditDialogDetached(_ host: SessionView) {}
  func auditDialogInnerCover(_ content: SceneContent) {}
  func auditDialogFocus(_ phase: String, _ labels: [String]) {}
}

final class TransitioningOwner: UIViewController {
  var fakeMoving = false
  override var isBeingPresented: Bool { fakeMoving }
}

@main
@MainActor
struct DialogsMain {
  static func check(_ cond: Bool, _ msg: String) {
    if !cond {
      fputs("FAIL: \(msg)\n", stderr)
      exit(2)
    }
  }

  static func main() {
    let owner = TransitioningOwner()
    owner.view.backgroundColor = .systemBackground
    let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
    window.rootViewController = owner
    window.isHidden = false
    window.layoutIfNeeded()

    let host = SessionView(frame: owner.view.bounds)
    owner.view.addSubview(host)
    let s = host.snapshot!
    // Alert dialog id=1 with message node=2 and two actions: Cancel (id=3) and Save (id=4, initially disabled).
    s.dialogs[1] = ExactSceneDialog(node: 1, kind: 0, commanded: 1, closedby: 1)
    s.nodes[1] = ExactSceneNode(
      node: 1, generation: 1, kind: SceneKind.box.rawValue, flags: 0, width: 300, height: 180)
    s.nodes[2] = ExactSceneNode(
      node: 2, generation: 1, kind: SceneKind.text.rawValue, flags: 0, width: 280, height: 20)
    s.parts[2] = ExactSceneDialogPart(node: 2, owner: 1, part: 2, style: 0)
    s.texts[2] = "Enter a name"
    s.nodes[3] = ExactSceneNode(
      node: 3, generation: 1, kind: SceneKind.button.rawValue, flags: 0, width: 80, height: 40)
    s.parts[3] = ExactSceneDialogPart(
      node: 3, owner: 1, part: 4, style: UInt32(UIAlertAction.Style.cancel.rawValue))
    s.names[3] = "Cancel"
    s.nodes[4] = ExactSceneNode(
      node: 4, generation: 1, kind: SceneKind.button.rawValue, flags: SceneFlag.disabled, width: 80,
      height: 40)
    s.parts[4] = ExactSceneDialogPart(
      node: 4, owner: 1, part: 4, style: UInt32(UIAlertAction.Style.default.rawValue))
    s.names[4] = "Save"

    host.dialogues.refresh(replaced: [])
    // 1. Mid-transition show() retry: owner reports isBeingPresented == true on first show().
    owner.fakeMoving = true
    host.dialogues.show(1)
    check(
      host.dialogues.controllers[1]?.presentingViewController == nil,
      "should not present while owner is mid-transition")
    // Transition ends -> scheduled retry presents dialog 1 automatically.
    owner.fakeMoving = false
    RunLoop.main.run(until: Date().addingTimeInterval(0.15))
    guard let alert = host.dialogues.controllers[1] as? UIAlertController,
      alert.presentingViewController != nil
    else {
      check(false, "DialogHost.show() retry did not present alert after transition ended")
      return
    }
    check(alert.actions.count == 2, "expected 2 alert actions")
    check(alert.actions[1].isEnabled == false, "Save action must start disabled")

    // 2. Dynamic toggle of disabled bit on open alert MUST update isEnabled in place without refusing!
    s.nodes[4]!.flags = 0
    host.dialogues.refresh(replaced: [])
    check(
      host.refusals.isEmpty, "toggling disabled on open alert MUST NOT refuse: \(host.refusals)")
    check(
      host.dialogues.controllers[1] === alert,
      "open alert controller must stay intact on disabled toggle")
    check(alert.actions[1].isEnabled == true, "Save action.isEnabled must update to true in place")

    // Toggle back to disabled -> updates to false in place without refusing.
    s.nodes[4]!.flags = SceneFlag.disabled
    host.dialogues.refresh(replaced: [])
    check(
      host.refusals.isEmpty, "re-disabling action on open alert MUST NOT refuse: \(host.refusals)")
    check(alert.actions[1].isEnabled == false, "Save action.isEnabled must update back to false")

    // 3. Structural change (renaming action title) on open alert MUST still refuse.
    s.names[4] = "Commit"
    host.dialogues.refresh(replaced: [])
    check(
      host.refusals.last?.contains("open alert action list changed") == true,
      "structural action title change on open alert MUST still refuse; got \(host.refusals)"
    )

    _ = window
    print("DIALOGS_DYNAMIC_DISABLED_AND_RETRY_PASSED")
    exit(0)
  }
}
