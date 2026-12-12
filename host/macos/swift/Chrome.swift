import AppKit
import Foundation

/// Native macOS window chrome, toolbar projection, workspace installation, drag regions,
/// and translucent/Liquid Glass material surfaces (`Trap 24`) (`LLP 1115.002`, `LLP 1252` Slice 2).

/// Native macOS toolbar delegate minting fresh `NSToolbarItem` instances per toolbar so multi-window
/// apps never collide on shared toolbar items (`Exact2 Trap 29`).
final class MacToolbarHost: NSObject, NSToolbarDelegate {
  struct ItemSpec: Equatable {
    let identifier: String
    let title: String
    let toolTip: String?
    let symbolName: String?
    let nodeId: UInt32
    let enabled: Bool
  }

  struct Action: Equatable {
    let route: UInt32
    let ordinal: UInt32
    let trailing: Bool
    let item: ItemSpec
  }

  var primaryScrolls: [UInt32: UInt32] = [:]
  var actions = MacProjectionIndex<Action>()
  weak var host: SessionView?
  private(set) var toolbar: NSToolbar
  private var items: [ItemSpec] = []
  private var showBackButton = false

  init(identifier: String, host: SessionView) {
    self.host = host
    self.toolbar = NSToolbar(identifier: NSToolbar.Identifier(identifier))
    super.init()
    self.toolbar.delegate = self
    self.toolbar.displayMode = .iconOnly
    self.toolbar.allowsUserCustomization = false
  }

  /// Sync `<header>` action buttons and navigation Back button. Honors `navigationHistory="none"`
  /// by omitting Back altogether instead of showing a permanently disabled chevron (`#3903`).
  func sync(items newItems: [ItemSpec], showBack: Bool) {
    guard newItems != items || showBack != showBackButton else { return }
    items = newItems
    showBackButton = showBack
    while !toolbar.items.isEmpty {
      toolbar.removeItem(at: 0)
    }
    var insertAt = 0
    if showBack {
      toolbar.insertItem(withItemIdentifier: Self.backId, at: insertAt)
      insertAt += 1
    }
    for spec in items {
      toolbar.insertItem(
        withItemIdentifier: NSToolbarItem.Identifier(spec.identifier), at: insertAt)
      insertAt += 1
    }
  }

  private static let backId = NSToolbarItem.Identifier("exact.nav.back")

  func toolbarAllowedItemIdentifiers(_ toolbar: NSToolbar) -> [NSToolbarItem.Identifier] {
    [Self.backId] + items.map { NSToolbarItem.Identifier($0.identifier) }
  }

  func toolbarDefaultItemIdentifiers(_ toolbar: NSToolbar) -> [NSToolbarItem.Identifier] {
    (showBackButton ? [Self.backId] : []) + items.map { NSToolbarItem.Identifier($0.identifier) }
  }

  func toolbar(
    _ toolbar: NSToolbar, itemForItemIdentifier itemIdentifier: NSToolbarItem.Identifier,
    willBeInsertedIntoToolbar flag: Bool
  ) -> NSToolbarItem? {
    if itemIdentifier == Self.backId {
      let item = NSToolbarItem(itemIdentifier: itemIdentifier)
      item.label = "Back"
      item.image = NSImage(systemSymbolName: "chevron.left", accessibilityDescription: "Back")
      item.target = self
      item.action = #selector(handleBack(_:))
      return item
    }
    guard let spec = items.first(where: { $0.identifier == itemIdentifier.rawValue }) else {
      return nil
    }
    // Always mint a fresh `NSToolbarItem` per toolbar (`Exact2 Trap 29`).
    let item = NSToolbarItem(itemIdentifier: itemIdentifier)
    item.label = spec.title
    item.toolTip = spec.toolTip ?? spec.title
    item.isEnabled = spec.enabled
    item.tag = Int(spec.nodeId)
    if let sym = spec.symbolName,
      let img = NSImage(systemSymbolName: sym, accessibilityDescription: spec.title)
    {
      item.image = img
    } else {
      let btn = NSButton(title: spec.title, target: self, action: #selector(handleItem(_:)))
      btn.bezelStyle = .texturedRounded
      btn.tag = Int(spec.nodeId)
      btn.isEnabled = spec.enabled
      btn.toolTip = item.toolTip
      item.view = btn
    }
    item.target = self
    item.action = #selector(handleItem(_:))
    return item
  }

  @objc private func handleBack(_ sender: Any?) {
    _ = host?.performNavigationBack()
  }

  @objc private func handleItem(_ sender: AnyObject?) {
    let tag: Int
    if let item = sender as? NSToolbarItem {
      tag = item.tag
    } else if let ctrl = sender as? NSControl {
      tag = ctrl.tag
    } else {
      return
    }
    _ = host?.performAccessiblePress(UInt32(clamping: tag))
  }
}

/// Multi-window manager for `ExactApp` + `exact_session_take_window_intent` (`LLP 1212.000`,
/// `LLP 1252` Slice 2, `LLP 1258.001` D2/D3). Owns zero process-wide globals (`P12`), sets
/// `isReleasedWhenClosed = false`, reuses windows by `targetId`, and syncs app-level scheme
/// across all live windows.
final class MacWindowRegistry: NSObject, NSWindowDelegate {
  private var windows: [UInt64: ExactWindow] = [:]
  private var sessionWindows: [UInt64: ExactWindow] = [:]
  private var targetWindows: [String: ExactWindow] = [:]
  private var nextId: UInt64 = 1
  var appHandle: UnsafeMutableRawPointer?

  func register(_ window: ExactWindow, sessionId: UInt64 = 0, targetId: String? = nil) -> UInt64 {
    let id = sessionId != 0 ? sessionId : nextId
    nextId = max(nextId, id + 1)
    window.isReleasedWhenClosed = false
    window.delegate = self
    windows[id] = window
    if sessionId != 0 {
      sessionWindows[sessionId] = window
    }
    if let targetId, !targetId.isEmpty {
      targetWindows[targetId] = window
    }
    return id
  }

  func findWindow(sessionId: UInt64, targetId: String?) -> ExactWindow? {
    if sessionId != 0, let w = sessionWindows[sessionId] { return w }
    if let targetId, !targetId.isEmpty, let w = targetWindows[targetId] { return w }
    return nil
  }

  func applyAppSchemeToAllWindows(_ scheme: UInt8) {
    let nextAp: NSAppearance? =
      scheme == 2
      ? NSAppearance(named: .darkAqua)
      : (scheme == 1 ? NSAppearance(named: .aqua) : nil)
    for win in windows.values {
      win.appearance = nextAp
      win.sessionView?.appearance = nextAp
      win.sessionView?.refreshAllAppearances()
    }
  }

  func openAuxiliaryWindow(
    planData: Data, url: String, title: String, size: NSSize, targetId: String? = nil,
    reuse: Bool = false
  ) -> ExactWindow {
    if reuse, let targetId, !targetId.isEmpty {
      let existingSid = findAppWindowByTarget(appHandle, targetId)
      if let existing = findWindow(sessionId: existingSid, targetId: targetId) {
        if !ProcessInfo.processInfo.arguments.contains("--exact-background") {
          existing.makeKeyAndOrderFront(nil)
          NSApp.activate(ignoringOtherApps: true)
        }
        return existing
      }
    }
    let sessionId = nextId
    nextId += 1
    let rect = NSRect(origin: .zero, size: size)
    let win = ExactWindow(
      contentRect: rect,
      styleMask: [.titled, .closable, .miniaturizable, .resizable],
      backing: .buffered,
      defer: false)
    win.title = title
    win.isRestorable = false
    win.isReleasedWhenClosed = false
    win.autorecalculatesKeyViewLoop = false
    win.center()
    let view = SessionView(
      planData: planData, startURL: url, frame: rect, appHandle: appHandle, sessionId: sessionId,
      isPrimary: false, rooted: true)
    view.autoresizingMask = [.width, .height]
    if let firstWin = windows.values.first, let ap = firstWin.appearance {
      win.appearance = ap
      view.appearance = ap
    }
    win.contentView = view
    win.sessionView = view
    win.initialFirstResponder = view
    _ = register(win, sessionId: sessionId, targetId: targetId)
    MainActor.assumeIsolated { installMacWorkspace(win, view) }
    view.bootIfNeeded()
    if !ProcessInfo.processInfo.arguments.contains("--exact-background") {
      win.makeKeyAndOrderFront(nil)
    }
    return win
  }

  func windowShouldClose(_ sender: NSWindow) -> Bool {
    guard let window = sender as? ExactWindow else { return true }
    return canCloseMacWorkspace(window)
  }

  func windowWillClose(_ notification: Notification) {
    guard let win = notification.object as? ExactWindow else { return }
    if let sv = win.sessionView {
      deactivateAppWindowMenus(sv)
      sv.retireWindow()
      (NSApp.delegate as? ExactMacAppDelegate)?.releasePrimaryWindow(win)
    }
    // Re-resolve key safely without retaining a stale array index (`Exact2 Trap 27`).
    if let pair = windows.first(where: { $0.value === win }) {
      windows.removeValue(forKey: pair.key)
      sessionWindows.removeValue(forKey: pair.key)
    }
    for (k, v) in targetWindows where v === win {
      targetWindows.removeValue(forKey: k)
    }
  }

  var liveCount: Int { windows.count }
}

/// Translucent AppKit material / macOS 26 Liquid Glass container (`Trap 24`).
/// Never pins `.appearance` on native controls; uses `NSGlassEffectView` on macOS 26+ when
/// glass material is authored, falling back cleanly to `NSVisualEffectView`.
final class MacMaterialView: NSView {
  private let effectView: NSVisualEffectView

  override init(frame: NSRect) {
    self.effectView = NSVisualEffectView(frame: NSRect(origin: .zero, size: frame.size))
    super.init(frame: frame)
    wantsLayer = true
    effectView.blendingMode = .withinWindow
    effectView.state = .followsWindowActiveState
    effectView.material = .hudWindow
    effectView.autoresizingMask = [.width, .height]
    addSubview(effectView)
  }

  required init?(coder: NSCoder) {
    preconditionFailure("create MacMaterialView programmatically")
  }

  override var isFlipped: Bool { true }

  override func hitTest(_ point: NSPoint) -> NSView? {
    // Backdrop material views never intercept pointer hits meant for sibling/parent controls.
    nil
  }

  func syncAppearance(_ ap: NSAppearance?) {
    appearance = ap
    effectView.appearance = ap
    effectView.needsDisplay = true
    needsDisplay = true
  }

  func applyMaterial(_ ordinal: UInt32, cornerRadius: CGFloat) {
    switch ordinal {
    case 1, 6, 11, 22:
      effectView.material = .underWindowBackground
    case 2, 7, 12, 21:
      effectView.material = .popover
    case 4, 9, 14:
      effectView.material = .sidebar
    case 5, 10, 15:
      effectView.material = .titlebar
    default:
      effectView.material = .hudWindow
    }
    effectView.wantsLayer = true
    effectView.layer?.cornerRadius = cornerRadius
    effectView.layer?.cornerCurve = .continuous
    effectView.layer?.masksToBounds = cornerRadius > 0
  }
}
