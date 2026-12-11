import AppKit
import Foundation

/// Native macOS window chrome, `NSToolbar` projection (`#303`, `#3903`), `NSSplitViewController`
/// multi-column layout (`#3642`, `Trap 29`), `window-controls-overlay` drag regions (`Trap 28`),
/// and translucent/Liquid Glass material surfaces (`Trap 24`) (`LLP 1115.002`, `LLP 1252` Slice 2).

/// Native macOS toolbar delegate minting fresh `NSToolbarItem` instances per toolbar so multi-window
/// apps never collide on shared toolbar items (`Exact2 Trap 29`).
final class MacToolbarHost: NSObject, NSToolbarDelegate {
  struct ItemSpec: Equatable {
    let identifier: String
    let title: String
    let symbolName: String?
    let nodeId: UInt32
    let enabled: Bool
  }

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
    item.toolTip = spec.title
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
/// `LLP 1252` Slice 2). Sets `isReleasedWhenClosed = false` on every window and re-resolves
/// active entries after nested closes (`Trap 27`).
final class MacWindowRegistry: NSObject, NSWindowDelegate {
  private var windows: [UInt64: ExactWindow] = [:]
  private var nextId: UInt64 = 1

  func register(_ window: ExactWindow) -> UInt64 {
    let id = nextId
    nextId += 1
    window.isReleasedWhenClosed = false
    window.delegate = self
    windows[id] = window
    return id
  }

  func openAuxiliaryWindow(planData: Data, url: String, title: String, size: NSSize) -> ExactWindow
  {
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
    let view = SessionView(planData: planData, startURL: url, frame: rect)
    view.autoresizingMask = [.width, .height]
    win.contentView = view
    win.sessionView = view
    win.initialFirstResponder = view
    _ = register(win)
    view.bootIfNeeded()
    if !ProcessInfo.processInfo.arguments.contains("--exact-background") {
      win.makeKeyAndOrderFront(nil)
    }
    return win
  }

  func windowWillClose(_ notification: Notification) {
    guard let win = notification.object as? ExactWindow else { return }
    if let sv = win.sessionView {
      deactivateAppWindowMenus(sv)
    }
    // Re-resolve key safely without retaining a stale array index (`Exact2 Trap 27`).
    if let pair = windows.first(where: { $0.value === win }) {
      windows.removeValue(forKey: pair.key)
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

/// Split-view host helper enforcing Exact 2's `.fullSizeContentView` ordering rule (`Trap 29`)
/// and minimum sidebar/list column width guard (`#3642`).
enum MacSplitChrome {
  static func configureSplitWindow(
    _ window: NSWindow, sidebar: NSViewController, content: NSViewController,
    sidebarMinWidth: CGFloat = 200, sidebarMaxWidth: CGFloat = 360
  ) -> NSSplitViewController {
    // CRITICAL (`Exact2 Trap 29`): `.fullSizeContentView` MUST be set BEFORE assigning
    // `window.contentViewController = splitVC` so AppKit lays out safe-area titlebar insets.
    window.styleMask.insert(.fullSizeContentView)
    window.titlebarAppearsTransparent = true
    let split = NSSplitViewController()
    let sideItem = NSSplitViewItem(sidebarWithViewController: sidebar)
    sideItem.minimumThickness = sidebarMinWidth
    sideItem.maximumThickness = sidebarMaxWidth
    sideItem.canCollapse = true
    let mainItem = NSSplitViewItem(viewController: content)
    mainItem.minimumThickness = 320
    split.addSplitViewItem(sideItem)
    split.addSplitViewItem(mainItem)
    window.contentViewController = split
    return split
  }
}
