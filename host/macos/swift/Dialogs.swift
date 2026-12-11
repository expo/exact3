import AppKit
import Foundation

/// Serialized `NSAlert` and modal `NSWindow.beginSheet` presenter for macOS (`LLP 1252` Slice 2,
/// `Exact2 Trap 27`):
/// - Drives dialogs through real `ExactSceneInvocation` (`show-modal`, `close`, `request-close`,
///   `toggle-popover`) AND `ExactSceneDialogPart` action buttons (`apps/apple-alerts`).
/// - Posts `SceneNativeEvent.activate` (`0`), `close` (`1`), and `request-close` (`2`) with
///   `exact_session_native_decision` checks so `cancel=preventDefault()` genuinely blocks closing!
/// - Runs all `beginSheet` / `endSheet` / `NSAlert.beginSheetModal` transitions through a FIFO
///   `MacSheetTransitions` queue outside `CATransaction` and sets `isReleasedWhenClosed = false`.
final class MacSheetTransitions {
  private var busy = false
  private var queue: [(@escaping () -> Void) -> Void] = []

  func enqueue(_ op: @escaping (@escaping () -> Void) -> Void) {
    queue.append(op)
    drain()
  }

  private func drain() {
    guard !busy, !queue.isEmpty else { return }
    busy = true
    let next = queue.removeFirst()
    CFRunLoopPerformBlock(CFRunLoopGetMain(), CFRunLoopMode.commonModes.rawValue) { [weak self] in
      next {
        self?.busy = false
        self?.drain()
      }
    }
    CFRunLoopWakeUp(CFRunLoopGetMain())
  }
}

struct MacDialogActionSpec {
  let node: UInt32
  let title: String
  let enabled: Bool
  let destructive: Bool
}

struct MacDialogSpec {
  let node: UInt32
  let kind: UInt32  // 0=alert, 1=sheet, 2=actionSheet, 3=popover
  let closedBy: UInt32
  let title: String
  let message: String
  let width: CGFloat
  let height: CGFloat
  let actions: [MacDialogActionSpec]
}

final class MacDialogHost {
  weak var host: SessionView?
  private let transitions = MacSheetTransitions()
  private var openSheets: [UInt32: NSWindow] = [:]
  private var openAlertTargets: [UInt32: ExactSceneTarget] = [:]
  private var requestSeq: UInt64 = 0
  private(set) var presentedCount = 0

  var openDialogIds: Set<UInt32> {
    Set(openSheets.keys).union(openAlertTargets.keys)
  }

  /// Sync dialog visibility when revisions retire a dialog node.
  func syncDialogs(in snapshot: Snapshot) {
    let liveNodes = Set(snapshot.all)
    for id in Array(openSheets.keys) where !liveNodes.contains(id) {
      dismissDialog(id, notifyClose: false)
    }
    for id in Array(openAlertTargets.keys) where !liveNodes.contains(id) {
      openAlertTargets.removeValue(forKey: id)
    }
  }

  /// Handle pressing an invoker (`commandfor` / `command`) or a dialog action part (`part == 4`).
  /// Matches `apple/swift/Dialogs.swift` lines 720-749.
  func handleInvokerOrPart(
    buttonId: UInt32,
    invTarget: UInt32?, invCommand: UInt32?,
    partOwner: UInt32?, partKind: UInt32?,
    snapshot: Snapshot
  ) -> Bool {
    guard let host, let session = host.session, let node = snapshot.node(buttonId) else {
      return false
    }
    let hasPart = partKind == 4 && partOwner != nil
    let hasInv = invTarget != nil && invCommand != nil
    guard hasPart || hasInv else { return false }

    let target = ExactSceneTarget(
      revision: snapshot.header.revision, node: buttonId, generation: node.generation)
    // Native event wire: activate = 0.
    if postAppNativeEvent(session, target, 0, "", snapshot) {
      host.take()
    }
    if hasPart, let owner = partOwner {
      dismissDialog(owner, notifyClose: true)
      return true
    }
    if let tgt = invTarget, let cmd = invCommand {
      switch cmd {
      case 1, 4:  // show-modal / show-popover
        showDialog(tgt, invoker: buttonId)
      case 2, 5:  // close / hide-popover
        dismissDialog(tgt, notifyClose: true)
      case 3:  // request-close (checks `cancel` / `preventDefault()`)
        requestCloseDialog(tgt)
      case 6:  // toggle-popover
        if openDialogIds.contains(tgt) {
          dismissDialog(tgt, notifyClose: true)
        } else {
          showDialog(tgt, invoker: buttonId)
        }
      default:
        break
      }
      return true
    }
    return false
  }

  func showDialog(_ dialogId: UInt32, invoker: UInt32?) {
    guard let host, let snapshot = host.snapshot,
      let spec = snapshotDialogSpec(snapshot, dialogId)
    else { return }
    if openSheets[dialogId] != nil || openAlertTargets[dialogId] != nil { return }
    guard let dNode = snapshot.node(dialogId) else { return }
    let dTarget = ExactSceneTarget(
      revision: snapshot.header.revision, node: dialogId, generation: dNode.generation)

    if spec.kind == 0 || spec.kind == 2 {
      // Alert / action sheet -> native `NSAlert` sheet (or immediate non-blocking record in headless probe).
      openAlertTargets[dialogId] = dTarget
      presentedCount += 1
      if ProcessInfo.processInfo.arguments.contains("--exact-background") {
        // In `--exact-background` probe mode, keep logical alert open so scripted tests can
        // invoke actions or `request-close` without blocking on a modal window sheet.
        return
      }
      guard let window = host.window else { return }
      let alert = NSAlert()
      alert.messageText = spec.title.isEmpty ? "Alert" : spec.title
      alert.informativeText = spec.message
      alert.alertStyle = spec.actions.contains(where: \.destructive) ? .critical : .informational
      for act in spec.actions {
        let btn = alert.addButton(withTitle: act.title)
        btn.isEnabled = act.enabled
        if act.destructive { btn.hasDestructiveAction = true }
      }
      if spec.actions.isEmpty { alert.addButton(withTitle: "OK") }
      transitions.enqueue { [weak self, weak host, weak window] done in
        guard let self, let host, let window else {
          done()
          return
        }
        alert.beginSheetModal(for: window) { response in
          let idx = response.rawValue - NSApplication.ModalResponse.alertFirstButtonReturn.rawValue
          if idx >= 0 && idx < spec.actions.count {
            _ = host.performAccessiblePress(spec.actions[idx].node)
          } else {
            self.dismissDialog(dialogId, notifyClose: true)
          }
          done()
        }
      }
      return
    }

    if spec.kind == 3, let invoker, let invView = host.views[invoker],
      let content = host.views[dialogId]
    {
      content.isHidden = false
      presentedCount += 1
      showAppPopover(host, dialogId, invoker, content, invView)
      return
    }

    // General modal `<dialog>` sheet (`kind == 1`).
    guard let parentWin = host.window, let content = host.views[dialogId] else { return }
    let w = max(240, spec.width > 0 ? spec.width : 360)
    let h = max(120, spec.height > 0 ? spec.height : 240)
    let sheetWin = NSWindow(
      contentRect: NSRect(x: 0, y: 0, width: w, height: h),
      styleMask: [.titled, .closable],
      backing: .buffered,
      defer: false)
    sheetWin.isReleasedWhenClosed = false
    sheetWin.title = spec.title
    openSheets[dialogId] = sheetWin
    presentedCount += 1
    if ProcessInfo.processInfo.arguments.contains("--exact-background") {
      // Keep `content` mounted in `SessionView` during headless probes so it isn't orphaned
      // when dismissed without an active `beginSheet` run-loop transition.
      content.isHidden = false
      return
    }
    content.removeFromSuperview()
    content.isHidden = false
    content.frame = NSRect(x: 0, y: 0, width: w, height: h)
    content.autoresizingMask = [.width, .height]
    sheetWin.contentView = content
    transitions.enqueue { [weak self, weak parentWin, weak sheetWin] done in
      guard let self, let parentWin, let sheetWin else {
        done()
        return
      }
      parentWin.beginSheet(sheetWin) { _ in
        self.openSheets.removeValue(forKey: dialogId)
        done()
      }
    }
  }

  /// Dispatch `request-close` (`wire = 2`) with a monotonic request id, then query
  /// `exact_session_native_decision` to honor `cancel=preventDefault()` (`apps/apple-alerts`).
  func requestCloseDialog(_ dialogId: UInt32) {
    guard let host, let session = host.session, let snapshot = host.snapshot,
      let node = snapshot.node(dialogId)
    else { return }
    guard openSheets[dialogId] != nil || openAlertTargets[dialogId] != nil else { return }
    requestSeq += 1
    let reqId = requestSeq
    let target = ExactSceneTarget(
      revision: snapshot.header.revision, node: dialogId, generation: node.generation)
    // Native event wire: request-close = 2.
    if postAppNativeEventWithRequest(session, target, 2, reqId, "", snapshot) {
      host.take()
      let allowed = queryAppNativeDecisionAllowed(session, reqId, dialogId)
      if allowed {
        dismissDialog(dialogId, notifyClose: true)
      }
    }
  }

  func dismissDialog(_ dialogId: UInt32, notifyClose: Bool) {
    let hadAlert = openAlertTargets.removeValue(forKey: dialogId) != nil
    let sheetWin = openSheets.removeValue(forKey: dialogId)
    if let sheetWin, let parentWin = sheetWin.sheetParent ?? host?.window {
      if !ProcessInfo.processInfo.arguments.contains("--exact-background") {
        transitions.enqueue { done in
          parentWin.endSheet(sheetWin)
          done()
        }
      }
      if let content = host?.views[dialogId] {
        content.isHidden = true
      }
    }
    if notifyClose && (hadAlert || sheetWin != nil),
      let host, let session = host.session, let snapshot = host.snapshot,
      let node = snapshot.node(dialogId)
    {
      let target = ExactSceneTarget(
        revision: snapshot.header.revision, node: dialogId, generation: node.generation)
      // Native event wire: close = 1.
      if postAppNativeEvent(session, target, 1, "", snapshot) {
        host.take()
      }
    }
  }
}

extension SessionView {
  /// Programmatic dialog `request-close` helper (used by Escape key and scripted probe tests).
  func requestCloseDialogById(_ dialogId: UInt32) {
    (dialogHostStorage as? MacDialogHost)?.requestCloseDialog(dialogId)
  }
}
