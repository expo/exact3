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

  /// Run an immediate sheet teardown on the main CFRunLoop outside `CATransaction`
  /// without waiting behind the currently-presented sheet's `beginSheet` completion token.
  func performImmediate(_ op: @escaping () -> Void) {
    CFRunLoopPerformBlock(CFRunLoopGetMain(), CFRunLoopMode.commonModes.rawValue) {
      op()
    }
    CFRunLoopWakeUp(CFRunLoopGetMain())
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
  private var openBackgroundOverlays: [UInt32: NSView] = [:]
  private var openAlerts: [UInt32: NSWindow] = [:]
  private var openAlertTargets: [UInt32: ExactSceneTarget] = [:]
  private var openPopovers: Set<UInt32> = []
  private var requestSeq: UInt64 = 0
  private(set) var presentedCount = 0

  var openDialogIds: Set<UInt32> {
    Set(openSheets.keys).union(openAlertTargets.keys).union(openPopovers)
  }

  func requestCloseTopmost() {
    guard let top = openSheets.keys.max() ?? openPopovers.max() ?? openAlertTargets.keys.max()
    else { return }
    requestCloseDialog(top)
  }

  func containsDescendant(_ nodeId: UInt32, in snapshot: Snapshot) -> Bool {
    let open = openDialogIds
    guard !open.isEmpty else { return false }
    var at = Int64(nodeId)
    while at >= 0 {
      if open.contains(UInt32(at)) { return true }
      at = snapshot.parent(UInt32(at))
    }
    return false
  }

  /// Whether `dialogId` is currently hosted in an external modal sheet or popover container
  /// so `Applier.apply()` must preserve its superview instead of reparenting it into `SessionView`.
  func isExternallyHostedDialog(_ dialogId: UInt32) -> Bool {
    if openBackgroundOverlays[dialogId] != nil { return true }
    if ProcessInfo.processInfo.arguments.contains("--exact-background") { return false }
    return openSheets[dialogId] != nil || openPopovers.contains(dialogId)
  }

  /// Resolve the owning `SessionView` when a view lives inside a hosted modal sheet or popover window.
  func ownsWindow(_ window: NSWindow) -> Bool {
    if openSheets.values.contains(where: { $0 === window }) { return true }
    return openPopovers.contains { id in host?.views[id]?.window === window }
  }

  /// Apply imperative `showModal(...)` / `close(...)` dialog commands returned by
  /// `exact_clock_shown_acknowledge_dialogs` (`Wave 4a B7`).
  func applyDialogCommands(_ commands: [(UInt32, Bool)]) {
    for (nodeId, opens) in commands {
      if opens {
        showDialog(nodeId, invoker: nil)
      } else {
        dismissDialog(nodeId, notifyClose: true)
      }
    }
    reportPresentedStack()
  }

  private func reportPresentedStack() {
    guard let session = host?.session else { return }
    publishAppDialogStack(session, Array(openDialogIds).sorted())
  }

  /// Sync dialog visibility when revisions retire a dialog node.
  func syncDialogs(in snapshot: Snapshot) {
    let liveNodes = Set(snapshot.all)
    for id in Array(openSheets.keys) where !liveNodes.contains(id) {
      dismissDialog(id, notifyClose: false)
    }
    for id in Array(openAlertTargets.keys) where !liveNodes.contains(id) {
      dismissDialog(id, notifyClose: false)
    }
    for id in Array(openPopovers) where !liveNodes.contains(id) {
      dismissDialog(id, notifyClose: false)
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
    if openSheets[dialogId] != nil || openAlertTargets[dialogId] != nil
      || openPopovers.contains(dialogId)
    {
      return
    }
    guard let dNode = snapshot.node(dialogId) else { return }
    let dTarget = ExactSceneTarget(
      revision: snapshot.header.revision, node: dialogId, generation: dNode.generation)

    if spec.kind == 0 || spec.kind == 2 {
      // Alert / action sheet -> native `NSAlert` sheet (or immediate non-blocking record in headless probe).
      openAlertTargets[dialogId] = dTarget
      presentedCount += 1
      reportPresentedStack()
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
      openAlerts[dialogId] = alert.window
      transitions.enqueue { [weak self, weak host, weak window] done in
        guard let self, let host, let window else {
          done()
          return
        }
        guard self.openAlertTargets[dialogId] != nil else {
          self.openAlerts.removeValue(forKey: dialogId)
          done()
          return
        }
        alert.beginSheetModal(for: window) { response in
          self.openAlerts.removeValue(forKey: dialogId)
          if self.openAlertTargets[dialogId] != nil {
            let idx =
              response.rawValue - NSApplication.ModalResponse.alertFirstButtonReturn.rawValue
            if idx >= 0 && idx < spec.actions.count {
              _ = host.performAccessiblePress(spec.actions[idx].node)
            } else {
              self.dismissDialog(dialogId, notifyClose: true)
            }
          }
          done()
        }
      }
      return
    }

    if spec.kind == 3, let content = host.views[dialogId] {
      let anchorView = invoker.flatMap { host.views[$0] } ?? host
      let invokerId = invoker ?? 0
      openPopovers.insert(dialogId)
      content.isHidden = false
      presentedCount += 1
      reportPresentedStack()
      if ProcessInfo.processInfo.arguments.contains("--exact-background") {
        let w = max(180, spec.width > 0 ? spec.width : 280)
        let h = max(80, spec.height > 0 ? spec.height : 180)
        let anchorRect =
          anchorView === host
          ? NSRect(
            x: floor(max(0, (host.bounds.width - w) * 0.5)),
            y: floor(max(0, (host.bounds.height - h) * 0.5)), width: 0, height: 0)
          : anchorView.convert(anchorView.bounds, to: host)
        let x = floor(max(8, min(host.bounds.width - w - 8, anchorRect.minX)))
        let y = floor(max(8, min(host.bounds.height - h - 8, anchorRect.maxY + 6)))
        let cardFrame = NSRect(x: x, y: y, width: w, height: h)
        let overlay = NSView(frame: cardFrame)
        overlay.wantsLayer = true
        overlay.layer?.zPosition = 9_998
        overlay.layer?.shadowColor = NSColor.black.cgColor
        overlay.layer?.shadowOpacity = 0.22
        overlay.layer?.shadowRadius = 12
        overlay.layer?.shadowOffset = CGSize(width: 0, height: -4)
        overlay.layer?.shadowPath = CGPath(
          roundedRect: CGRect(origin: .zero, size: cardFrame.size), cornerWidth: 10,
          cornerHeight: 10, transform: nil)
        content.removeFromSuperview()
        content.isHidden = false
        content.frame = NSRect(origin: .zero, size: cardFrame.size)
        content.layer?.cornerRadius = max(content.layer?.cornerRadius ?? 0, 10)
        content.layer?.cornerCurve = .continuous
        content.layer?.masksToBounds = true
        overlay.addSubview(content)
        host.addSubview(overlay)
        openBackgroundOverlays[dialogId] = overlay
      } else {
        showAppPopover(host, dialogId, invokerId, content, anchorView) { [weak self] closedId in
          self?.popoverClosedByPlatform(closedId)
        }
      }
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
    sheetWin.appearance = parentWin.appearance ?? host.appearance ?? parentWin.effectiveAppearance
    sheetWin.isOpaque = true
    sheetWin.backgroundColor = NSColor.windowBackgroundColor
    openSheets[dialogId] = sheetWin
    presentedCount += 1
    reportPresentedStack()
    if ProcessInfo.processInfo.arguments.contains("--exact-background") {
      // Present the modal `<dialog>` centered over a dimmed backdrop scrim inside `SessionView`
      // with an outer shadow container and inner clipped card so rounded corners AND elevation
      // shadow both render cleanly in headless PNG captures (`Wave 4b B4`, `Wave 5c P1`).
      let scrim = NSView(frame: host.bounds)
      scrim.wantsLayer = true
      scrim.autoresizingMask = [.width, .height]
      scrim.layer?.backgroundColor = NSColor(white: 0, alpha: 0.36).cgColor
      scrim.layer?.zPosition = 9_999
      let x = floor(max(0, (host.bounds.width - w) * 0.5))
      let y = floor(max(0, (host.bounds.height - h) * 0.5))
      let cardFrame = NSRect(x: x, y: y, width: w, height: h)
      let shadowHost = NSView(frame: cardFrame)
      shadowHost.wantsLayer = true
      shadowHost.layer?.shadowColor = NSColor.black.cgColor
      shadowHost.layer?.shadowOpacity = 0.28
      shadowHost.layer?.shadowRadius = 18
      shadowHost.layer?.shadowOffset = CGSize(width: 0, height: -8)
      shadowHost.layer?.shadowPath = CGPath(
        roundedRect: CGRect(origin: .zero, size: cardFrame.size), cornerWidth: 12,
        cornerHeight: 12, transform: nil)
      content.removeFromSuperview()
      content.isHidden = false
      content.frame = NSRect(origin: .zero, size: cardFrame.size)
      content.layer?.cornerRadius = max(content.layer?.cornerRadius ?? 0, 12)
      content.layer?.cornerCurve = .continuous
      content.layer?.masksToBounds = true
      shadowHost.addSubview(content)
      scrim.addSubview(shadowHost)
      host.addSubview(scrim)
      openBackgroundOverlays[dialogId] = scrim
      return
    }
    // Host `content` inside a flipped container view rather than assigning the `SceneBoxView`
    // directly as `sheetWin.contentView` so AppKit's sheet chrome never overrides its layer
    // backing, `isFlipped`, or appearance, and force a display refresh once attached (`LLP 1252`).
    let container = MacSheetContainerView(frame: NSRect(x: 0, y: 0, width: w, height: h))
    container.autoresizingMask = [.width, .height]
    content.removeFromSuperview()
    content.isHidden = false
    content.frame = NSRect(x: 0, y: 0, width: w, height: h)
    content.autoresizingMask = [.width, .height]
    container.addSubview(content)
    sheetWin.contentView = container
    refreshSheetSubtreeDisplay(content)
    transitions.enqueue { [weak self, weak parentWin, weak sheetWin, weak content] done in
      guard let self, let parentWin, let sheetWin else {
        done()
        return
      }
      guard self.openSheets[dialogId] === sheetWin else {
        done()
        return
      }
      parentWin.beginSheet(sheetWin) { _ in
        self.openSheets.removeValue(forKey: dialogId)
        done()
      }
      if let content {
        refreshSheetSubtreeDisplay(content)
      }
    }
  }

  /// Called by `MacPopoverHost` when AppKit closes a transient popover externally.
  func popoverClosedByPlatform(_ dialogId: UInt32) {
    guard openPopovers.remove(dialogId) != nil else { return }
    if let content = host?.views[dialogId] {
      content.removeFromSuperview()
      content.isHidden = true
      host?.addSubview(content)
    }
    reportPresentedStack()
    notifyDialogClosed(dialogId)
  }

  /// Dispatch `request-close` (`wire = 2`) with a monotonic request id, then query
  /// `exact_session_native_decision` to honor `cancel=preventDefault()` (`apps/apple-alerts`).
  func requestCloseDialog(_ dialogId: UInt32) {
    guard let host, let session = host.session, let snapshot = host.snapshot,
      let node = snapshot.node(dialogId)
    else { return }
    guard openDialogIds.contains(dialogId) else { return }
    if let spec = snapshotDialogSpec(snapshot, dialogId), spec.closedBy == 0 {
      return
    }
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
    let alertWin = openAlerts.removeValue(forKey: dialogId)
    let sheetWin = openSheets.removeValue(forKey: dialogId)
    let hadPopover = openPopovers.remove(dialogId) != nil
    let background = ProcessInfo.processInfo.arguments.contains("--exact-background")
    if let alertWin, !background {
      if let parentWin = alertWin.sheetParent ?? host?.window {
        transitions.performImmediate {
          if alertWin.sheetParent != nil {
            parentWin.endSheet(alertWin)
          }
        }
      }
    }
    if let sheetWin {
      if let overlay = openBackgroundOverlays.removeValue(forKey: dialogId) {
        if let content = host?.views[dialogId] {
          content.removeFromSuperview()
          content.isHidden = true
          host?.addSubview(content)
        }
        overlay.removeFromSuperview()
      } else {
        if !background, let parentWin = sheetWin.sheetParent ?? host?.window {
          transitions.performImmediate {
            if sheetWin.sheetParent != nil {
              parentWin.endSheet(sheetWin)
            }
          }
        }
        if let content = host?.views[dialogId] {
          content.removeFromSuperview()
          content.isHidden = true
          host?.addSubview(content)
        }
      }
    }
    if hadPopover {
      if let overlay = openBackgroundOverlays.removeValue(forKey: dialogId) {
        if let content = host?.views[dialogId] {
          content.removeFromSuperview()
          content.isHidden = true
          host?.addSubview(content)
        }
        overlay.removeFromSuperview()
      } else {
        if !background, let host {
          closeAppPopover(host, dialogId)
        }
        if let content = host?.views[dialogId] {
          content.removeFromSuperview()
          content.isHidden = true
          host?.addSubview(content)
        }
      }
    }
    if notifyClose && (hadAlert || sheetWin != nil || hadPopover) {
      reportPresentedStack()
      notifyDialogClosed(dialogId)
    } else if hadAlert || sheetWin != nil || hadPopover {
      reportPresentedStack()
    }
  }

  private func notifyDialogClosed(_ dialogId: UInt32) {
    guard let host, let session = host.session, let snapshot = host.snapshot,
      let node = snapshot.node(dialogId)
    else { return }
    let target = ExactSceneTarget(
      revision: snapshot.header.revision, node: dialogId, generation: node.generation)
    // Native event wire: close = 1.
    if postAppNativeEvent(session, target, 1, "", snapshot) {
      host.take()
    }
  }
}

/// Flipped root container for modal sheet `NSWindow`s so hosted `SceneBoxView` subtrees keep
/// flipped geometry and never collide with AppKit's sheet content-view layer management.
private final class MacSheetContainerView: NSView {
  override init(frame: NSRect) {
    super.init(frame: frame)
    wantsLayer = true
  }

  required init?(coder: NSCoder) {
    preconditionFailure("create MacSheetContainerView programmatically")
  }

  override var isFlipped: Bool { true }
}

private func refreshSheetSubtreeDisplay(_ view: NSView) {
  view.needsLayout = true
  view.needsDisplay = true
  if let box = view as? SceneBoxView {
    box.updateLayer()
  } else if let text = view as? SceneTextView {
    text.updateLayer()
  }
  for child in view.subviews {
    refreshSheetSubtreeDisplay(child)
  }
}

extension SessionView {
  /// Programmatic dialog `request-close` helper (used by Escape key and scripted probe tests).
  func requestCloseDialogById(_ dialogId: UInt32) {
    (dialogHostStorage as? MacDialogHost)?.requestCloseDialog(dialogId)
  }
}
