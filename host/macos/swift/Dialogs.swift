import AppKit
import Foundation

/// Serialized `NSAlert` and modal `NSWindow.beginSheet` presenter for macOS (`LLP 1252` Slice 2,
/// `Exact2 Trap 27`):
/// - Runs all `beginSheet` / `endSheet` / `NSAlert.beginSheetModal` transitions through a FIFO
///   `SheetTransitions` queue scheduled outside `CATransaction` so AppKit never drops or races
///   nested sheets.
/// - Sets `sheetWindow.isReleasedWhenClosed = false` on every programmatic modal window.
/// - Bridges `alertdialog` to native `NSAlert` sheets and general `<dialog>` to modal `NSWindow`
///   sheets with `cancel`/`preventDefault()` support (`apps/apple-alerts`).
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
    // Defer strictly outside any active `CATransaction` (`Exact2 Trap 27`).
    CFRunLoopPerformBlock(CFRunLoopGetMain(), CFRunLoopMode.commonModes.rawValue) { [weak self] in
      next {
        self?.busy = false
        self?.drain()
      }
    }
    CFRunLoopWakeUp(CFRunLoopGetMain())
  }
}

final class MacDialogHost {
  weak var host: SessionView?
  private let transitions = MacSheetTransitions()
  private var openSheets: [UInt32: NSWindow] = [:]
  private var openAlerts: Set<UInt32> = []
  private(set) var presentedCount = 0

  func syncDialogs(in snapshot: Snapshot) {
    guard let host else { return }
    // Collect currently open dialog nodes via `ExactSceneDialog` when native hints are linked.
    let activeDialogs = snapshotOpenDialogs(snapshot)
    let activeSet = Set(activeDialogs.map(\.node))

    // Dismiss any sheets/alerts no longer open in the scene.
    for id in Array(openSheets.keys) where !activeSet.contains(id) {
      dismissSheet(id)
    }

    for dlg in activeDialogs {
      if openSheets[dlg.node] != nil || openAlerts.contains(dlg.node) { continue }
      if dlg.isAlert {
        presentAlert(dlg, host: host, snapshot: snapshot)
      } else {
        presentSheet(dlg, host: host, snapshot: snapshot)
      }
    }
  }

  private func presentAlert(_ dlg: MacDialogSpec, host: SessionView, snapshot: Snapshot) {
    guard let window = host.window else { return }
    openAlerts.insert(dlg.node)
    presentedCount += 1
    let alert = NSAlert()
    alert.messageText = dlg.title.isEmpty ? "Alert" : dlg.title
    alert.informativeText = dlg.message
    alert.alertStyle = dlg.actions.contains(where: \.destructive) ? .critical : .informational
    for act in dlg.actions {
      let btn = alert.addButton(withTitle: act.title)
      btn.isEnabled = act.enabled
      if act.destructive { btn.hasDestructiveAction = true }
    }
    if dlg.actions.isEmpty {
      alert.addButton(withTitle: "OK")
    }
    transitions.enqueue { [weak self, weak host, weak window] done in
      guard let self, let host, let window else {
        done()
        return
      }
      alert.beginSheetModal(for: window) { response in
        self.openAlerts.remove(dlg.node)
        let idx = response.rawValue - NSApplication.ModalResponse.alertFirstButtonReturn.rawValue
        if idx >= 0 && idx < dlg.actions.count {
          _ = host.performAccessiblePress(dlg.actions[idx].node)
        }
        done()
      }
    }
  }

  private func presentSheet(_ dlg: MacDialogSpec, host: SessionView, snapshot _: Snapshot) {
    guard let parentWin = host.window, let content = host.views[dlg.node] else { return }
    let w = max(240, dlg.width > 0 ? dlg.width : 360)
    let h = max(120, dlg.height > 0 ? dlg.height : 240)
    let sheetWin = NSWindow(
      contentRect: NSRect(x: 0, y: 0, width: w, height: h),
      styleMask: [.titled, .closable],
      backing: .buffered,
      defer: false)
    // Mandatory on programmatic AppKit windows to avoid ARC over-release crash (`Trap 27`).
    sheetWin.isReleasedWhenClosed = false
    sheetWin.title = dlg.title
    content.removeFromSuperview()
    content.frame = NSRect(x: 0, y: 0, width: w, height: h)
    content.autoresizingMask = [.width, .height]
    sheetWin.contentView = content
    openSheets[dlg.node] = sheetWin
    presentedCount += 1
    transitions.enqueue { [weak self, weak parentWin, weak sheetWin] done in
      guard let self, let parentWin, let sheetWin else {
        done()
        return
      }
      parentWin.beginSheet(sheetWin) { _ in
        self.openSheets.removeValue(forKey: dlg.node)
        done()
      }
    }
  }

  func dismissSheet(_ nodeId: UInt32) {
    guard let sheetWin = openSheets.removeValue(forKey: nodeId),
      let parentWin = sheetWin.sheetParent ?? host?.window
    else { return }
    transitions.enqueue { done in
      parentWin.endSheet(sheetWin)
      done()
    }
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
  let isAlert: Bool
  let title: String
  let message: String
  let width: CGFloat
  let height: CGFloat
  let actions: [MacDialogActionSpec]
}
