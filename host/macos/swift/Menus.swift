import AppKit
import Carbon.HIToolbox
import Foundation

/// Keyboard shortcut chord normalization and O(1) root `performKeyEquivalent` table (`LLP 1252`
/// Slice 2, `Exact2 Traps 17, 19, 25, 26`):
/// - Uses the logical key reported by AppKit, including Shift punctuation and
///   the base key for Option combinations.
/// - Builds a flat `[MacKeyChord: [UInt32]]` table at menu-projection time for O(1) root lookup
///   instead of walking the view hierarchy per keystroke.
/// - Opens context menus on `CFRunLoopPerformBlock(CFRunLoopGetMain(), .commonModes, ...)` —
///   NEVER `DispatchQueue.main.async` (which deadlocks the main GCD queue while menu tracking
///   runs; `Exact2 Trap 25`).
/// - Defers `NSMenuItem.isHidden` changes while a menu is actively tracking (`Exact2 Trap 26`).
struct MacKeyChord: Hashable {
  let key: String
  let command: Bool
  let shift: Bool
  let option: Bool
  let control: Bool

  static func from(_ event: NSEvent) -> MacKeyChord? {
    let mods = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
    let cmd = mods.contains(.command)
    let shift = mods.contains(.shift)
    let opt = mods.contains(.option)
    let ctrl = mods.contains(.control)
    // AppKit supplies the logical key with Shift preserved. Translating the physical
    // key again can change it across layouts and initializes keyboard services here.
    let raw =
      event.charactersIgnoringModifiers
      ?? event.characters(byApplyingModifiers: shift ? [.shift] : []) ?? ""
    guard !raw.isEmpty else { return nil }
    return MacKeyChord(
      key: raw.lowercased(), command: cmd, shift: shift, option: opt, control: ctrl)
  }

  /// Parse an authored `aria-keyshortcuts` token such as `"Meta+,"`, `"Meta+Shift+K"`,
  /// `"Control+S"`, `"Alt+Enter"` into a normalized `MacKeyChord` (`LLP 1258.001` D2).
  static func parse(_ spec: String) -> MacKeyChord? {
    let trimmed = spec.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !trimmed.isEmpty else { return nil }
    let parts = trimmed.split(separator: "+", omittingEmptySubsequences: false).map(String.init)
    var cmd = false
    var shift = false
    var opt = false
    var ctrl = false
    var key = ""
    for (idx, raw) in parts.enumerated() {
      let isLast = idx == parts.count - 1
      let lower = raw.lowercased()
      if !isLast {
        switch lower {
        case "meta", "cmd", "command": cmd = true
        case "shift": shift = true
        case "alt", "option": opt = true
        case "control", "ctrl": ctrl = true
        default: key = lower
        }
      } else {
        switch lower {
        case "space", "spacebar": key = " "
        case "enter", "return": key = "\r"
        case "escape", "esc": key = "\u{1B}"
        case "tab": key = "\t"
        case "backspace": key = "\u{7F}"
        case "plus": key = "+"
        case "comma": key = ","
        default: key = lower
        }
      }
    }
    guard !key.isEmpty else { return nil }
    return MacKeyChord(key: key, command: cmd, shift: shift, option: opt, control: ctrl)
  }

  /// Read physical modifier device bits directly (`NX_DEVICE*` via `modifierFlags`) instead of
  /// toggling booleans across missed `flagsChanged` events (`Exact2 Trap 19`).
  static func activeModifiers(from event: NSEvent) -> NSEvent.ModifierFlags {
    event.modifierFlags.intersection([.shift, .control, .option, .command])
  }
}

/// Projected menu-bar item owned by one `SessionView` (`LLP 1253.001` D2, `P12`).
struct MacProjectedMenuItem: Equatable {
  let menuTitle: String
  let title: String
  let nodeId: UInt32
  let keyEquivalent: String
  let modifiers: NSEvent.ModifierFlags
  let enabled: Bool
  let checked: Bool
  let isSeparator: Bool
  let toolTip: String
}

/// Session-owned menu-bar projection that installs onto `NSApp.mainMenu` strictly when its
/// owning `ExactWindow` is key (`LLP 1253.001` D2, `P12`).
@MainActor
final class MacMainMenuController {
  private weak var activeHost: MacMenuHost?

  func activate(_ menuHost: MacMenuHost) {
    if activeHost !== menuHost { activeHost?.removeProjectedMenusFromMainMenu() }
    activeHost = menuHost
    menuHost.installProjectionOnMainMenu()
  }

  func deactivate(_ menuHost: MacMenuHost) {
    guard activeHost === menuHost else { return }
    activeHost = nil
    menuHost.removeProjectedMenusFromMainMenu()
  }
}

final class MacMenuHost: NSObject, NSMenuDelegate {
  weak var host: SessionView?
  private var trackingCount = 0
  private var deferredVisibility: [(NSMenuItem, Bool)] = []
  struct Command: Equatable {
    let nodeId: UInt32
    let item: MacProjectedMenuItem?
    let chords: [MacKeyChord]
  }

  var commands = MacProjectionIndex<Command>()
  private(set) var shortcutIndex: [MacKeyChord: [UInt32]] = [:]
  private(set) var projectedItems: [MacProjectedMenuItem] = []
  private var installedTopLevelItems: [NSMenuItem] = []
  private var insertedCommands: [NSMenuItem] = []
  private var documentCommands: [NSMenuItem] = []
  private var activeContextMenu: NSMenu?

  var isTracking: Bool { trackingCount > 0 }

  /// Update this session's menu-bar projection (`LLP 1253.001` D2). Rebuilds `NSApp.mainMenu`
  /// custom entries strictly when the projection changed and this session's window is key (`P1`).
  @MainActor
  func setProjectedMenuItems(_ items: [MacProjectedMenuItem]) {
    guard items != projectedItems else { return }
    projectedItems = items
    if host?.isWindowKey == true {
      installProjectionOnMainMenu()
    }
  }

  @MainActor
  func installProjectionOnMainMenu() {
    guard let mainMenu = NSApp?.mainMenu else { return }
    removeProjectedMenusFromMainMenu()
    guard !projectedItems.isEmpty else { return }
    var sections: [(String, [MacProjectedMenuItem])] = []
    var indexByTitle: [String: Int] = [:]
    for entry in projectedItems {
      if let idx = indexByTitle[entry.menuTitle] {
        sections[idx].1.append(entry)
      } else {
        indexByTitle[entry.menuTitle] = sections.count
        sections.append((entry.menuTitle, [entry]))
      }
    }
    // Insert custom top-level menus before the trailing Window menu when present.
    let insertBase = max(1, mainMenu.items.count - 1)
    var offset = 0
    for (title, entries) in sections {
      let shared = mainMenu.items.first { $0.identifier?.rawValue == "ExactWorkspace." + title }
      let submenu = shared?.submenu ?? NSMenu(title: title)
      if shared == nil {
        submenu.autoenablesItems = false
        submenu.delegate = self
      } else {
        // While the library owns File, only its authored command owns ⌘S.
        for item in submenu.items
        where item.action == #selector(NSDocument.save(_:))
          || item.action == #selector(NSDocument.saveAs(_:))
        {
          documentCommands.append(item)
          submenu.removeItem(item)
        }
        insertedCommands.append(.separator())
        submenu.addItem(insertedCommands.last!)
      }
      for entry in entries {
        if entry.isSeparator {
          let item = NSMenuItem.separator()
          submenu.addItem(item)
          if shared != nil { insertedCommands.append(item) }
          continue
        }
        let item = NSMenuItem(
          title: entry.title, action: #selector(handleProjectedMenuItem(_:)),
          keyEquivalent: entry.keyEquivalent)
        item.keyEquivalentModifierMask = entry.modifiers
        item.target = self
        item.tag = Int(entry.nodeId)
        item.isEnabled = entry.enabled
        item.state = entry.checked ? .on : .off
        if !entry.toolTip.isEmpty { item.toolTip = entry.toolTip }
        submenu.addItem(item)
        if shared != nil { insertedCommands.append(item) }
      }
      if shared != nil { continue }
      let topItem = NSMenuItem(title: title, action: nil, keyEquivalent: "")
      topItem.submenu = submenu
      mainMenu.insertItem(topItem, at: min(insertBase + offset, mainMenu.items.count))
      installedTopLevelItems.append(topItem)
      offset += 1
    }
  }

  @MainActor
  func removeProjectedMenusFromMainMenu() {
    guard let mainMenu = NSApp?.mainMenu else {
      installedTopLevelItems.removeAll(keepingCapacity: true)
      return
    }
    for item in insertedCommands { item.menu?.removeItem(item) }
    insertedCommands.removeAll(keepingCapacity: true)
    if let file = mainMenu.items.first(where: { $0.identifier?.rawValue == "ExactWorkspace.File" })?
      .submenu
    {
      for item in documentCommands { file.addItem(item) }
    }
    documentCommands.removeAll(keepingCapacity: true)
    for item in installedTopLevelItems where mainMenu.index(of: item) != -1 {
      mainMenu.removeItem(item)
    }
    installedTopLevelItems.removeAll(keepingCapacity: true)
  }

  func menuWillOpen(_ menu: NSMenu) {
    trackingCount += 1
  }

  func menuDidClose(_ menu: NSMenu) {
    trackingCount = max(0, trackingCount - 1)
    if trackingCount == 0 && !deferredVisibility.isEmpty {
      let pending = deferredVisibility
      deferredVisibility.removeAll(keepingCapacity: true)
      for (item, hidden) in pending {
        item.isHidden = hidden
      }
    }
    if activeContextMenu === menu {
      activeContextMenu = nil
    }
  }

  /// Safely toggle `NSMenuItem.isHidden`, deferring while an `NSMenu` is tracking (`Trap 26`).
  func setMenuItemHidden(_ item: NSMenuItem, _ hidden: Bool) {
    if isTracking {
      deferredVisibility.append((item, hidden))
    } else if item.isHidden != hidden {
      item.isHidden = hidden
    }
  }

  /// Each owner contributes at most once to each chord, even if both side tables
  /// describe it. Publish the empty index too when the final command disappears.
  @MainActor
  func publishCommands() {
    let ordered = commands.values
    var next: [MacKeyChord: [UInt32]] = [:]
    for command in ordered {
      for chord in Set(command.chords) {
        next[chord, default: []].append(command.nodeId)
      }
    }
    if next != shortcutIndex { shortcutIndex = next }
    setProjectedMenuItems(ordered.compactMap { $0.item })
  }

  /// O(1) root `performKeyEquivalent` lookup. Returns `false` if no active command owns the chord
  /// so standard AppKit Edit / Window menu equivalents run unimpeded.
  func dispatchKeyEquivalent(_ event: NSEvent) -> Bool {
    guard let chord = MacKeyChord.from(event), let nodes = shortcutIndex[chord],
      let host, let snapshot = host.snapshot
    else { return false }
    guard host.isWindowKey, event.window == nil || event.window === host.window else {
      return false
    }
    if chord.command && !chord.control && !chord.option && chord.key == "z",
      host.window?.firstResponder is NSTextView
    {
      return false
    }
    for id in nodes {
      guard let node = snapshot.node(id), !snapshot.inert(id),
        (node.flags & SceneFlag.disabled) == 0
      else { continue }
      if host.performAccessiblePress(id) { return true }
    }
    return false
  }

  /// Schedule a context menu popup on the main CFRunLoop in `.commonModes` — never via
  /// `DispatchQueue.main.async`, which deadlocks during synchronous AppKit menu tracking (`Trap 25`).
  /// Supports plain items, separators (`title == "-"`), and checkmarked state (`checked == true`).
  func popUpContextMenu(
    items: [(title: String, nodeId: UInt32, enabled: Bool, destructive: Bool, checked: Bool)],
    at point: NSPoint, in view: NSView
  ) {
    guard !items.isEmpty else { return }
    let menu = NSMenu(title: "")
    menu.autoenablesItems = false
    menu.delegate = self
    for entry in items {
      if entry.title == "-" && entry.nodeId == 0 {
        menu.addItem(.separator())
        continue
      }
      let item = NSMenuItem(
        title: entry.title, action: #selector(handleContextMenuItem(_:)), keyEquivalent: "")
      item.target = self
      item.tag = Int(entry.nodeId)
      item.isEnabled = entry.enabled
      if entry.checked {
        item.state = .on
      }
      menu.addItem(item)
    }
    activeContextMenu = menu
    CFRunLoopPerformBlock(CFRunLoopGetMain(), CFRunLoopMode.commonModes.rawValue) { [weak view] in
      guard let view, view.window != nil else { return }
      menu.popUp(positioning: nil, at: point, in: view)
    }
    CFRunLoopWakeUp(CFRunLoopGetMain())
  }

  @objc private func handleProjectedMenuItem(_ sender: NSMenuItem) {
    guard validateMenuItem(sender) else { return }
    handleContextMenuItem(sender)
  }

  @objc func validateMenuItem(_ item: NSMenuItem) -> Bool {
    if item.action == #selector(handleProjectedMenuItem(_:)) {
      guard let main = NSApp.mainMenu, item.menu?.supermenu === main else { return false }
    }
    guard let host, host.isWindowKey, let snapshot = host.snapshot,
      let id = UInt32(exactly: item.tag), let node = snapshot.node(id)
    else { return false }
    return (node.flags & SceneFlag.disabled) == 0 && !snapshot.inert(id)
  }

  @objc private func handleContextMenuItem(_ sender: NSMenuItem) {
    let id = UInt32(clamping: sender.tag)
    _ = host?.performAccessiblePress(id)
  }
}

/// Native macOS `NSPopover` wrapper fixing the toolbar-button dismiss double-click race (`Trap 27`).
final class MacPopoverHost: NSObject, NSPopoverDelegate {
  private var popovers: [UInt32: NSPopover] = [:]
  private var onClose: [UInt32: (UInt32) -> Void] = [:]
  private var lastCloseTime: Double = 0
  private var lastClosedInvoker: UInt32 = 0

  func shouldSuppressReopen(invokerId: UInt32) -> Bool {
    invokerId == lastClosedInvoker && (CFAbsoluteTimeGetCurrent() - lastCloseTime) < 0.25
  }

  func show(
    nodeId: UInt32, invokerId: UInt32, contentView: NSView, relativeTo rect: NSRect,
    of positioningView: NSView, edge: NSRectEdge = .maxY,
    onClose closed: ((UInt32) -> Void)? = nil
  ) {
    guard !shouldSuppressReopen(invokerId: invokerId) else { return }
    close(nodeId)
    contentView.removeFromSuperview()
    let vc = NSViewController()
    vc.view = contentView
    let pop = NSPopover()
    pop.behavior = .transient
    pop.delegate = self
    pop.contentViewController = vc
    pop.contentSize = contentView.frame.size
    popovers[nodeId] = pop
    if let closed { onClose[nodeId] = closed }
    lastClosedInvoker = invokerId
    pop.show(relativeTo: rect, of: positioningView, preferredEdge: edge)
  }

  func close(_ nodeId: UInt32) {
    onClose.removeValue(forKey: nodeId)
    if let pop = popovers.removeValue(forKey: nodeId) {
      pop.performClose(nil)
    }
  }

  func popoverDidClose(_ notification: Notification) {
    lastCloseTime = CFAbsoluteTimeGetCurrent()
    guard let pop = notification.object as? NSPopover else { return }
    let closedIds = popovers.compactMap { $0.value === pop ? $0.key : nil }
    for id in closedIds {
      popovers.removeValue(forKey: id)
      let cb = onClose.removeValue(forKey: id)
      cb?(id)
    }
  }
}
