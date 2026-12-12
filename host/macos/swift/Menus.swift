import AppKit
import Foundation

/// Menu key equivalents and event dispatch use the same logical key and modifiers (LLP 1253.001).
struct MacKeyChord: Hashable {
  let key: String
  let modifiers: NSEvent.ModifierFlags

  func hash(into hasher: inout Hasher) {
    hasher.combine(key)
    hasher.combine(modifiers.rawValue)
  }

  static func from(_ event: NSEvent) -> MacKeyChord? {
    let modifiers = event.modifierFlags.intersection([.shift, .control, .option, .command])
    // AppKit supplies the logical key with Shift preserved. Translating the physical
    // key again can change it across layouts and initializes keyboard services here.
    let raw =
      event.charactersIgnoringModifiers
      ?? event.characters(byApplyingModifiers: modifiers.contains(.shift) ? [.shift] : []) ?? ""
    guard !raw.isEmpty else { return nil }
    return MacKeyChord(key: raw.lowercased(), modifiers: modifiers)
  }

  /// Parse an authored `aria-keyshortcuts` token such as `"Meta+,"`, `"Meta+Shift+K"`,
  /// `"Control+S"`, `"Alt+Enter"` into a normalized `MacKeyChord` (`LLP 1258.001` D2).
  static func parse(_ spec: String) -> MacKeyChord? {
    var token = spec.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
    if token == "+" { token = "plus" }
    if token.hasSuffix("++") { token = String(token.dropLast()) + "plus" }
    let parts = token.split(separator: "+", omittingEmptySubsequences: false)
    guard let last = parts.last, let key = logicalKey(last) else { return nil }
    var modifiers: NSEvent.ModifierFlags = []
    for part in parts.dropLast() {
      switch part {
      case "meta", "cmd", "command": modifiers.insert(.command)
      case "shift": modifiers.insert(.shift)
      case "alt", "option": modifiers.insert(.option)
      case "control", "ctrl": modifiers.insert(.control)
      default: return nil
      }
    }
    return MacKeyChord(key: key, modifiers: modifiers)
  }

  private static func logicalKey(_ name: Substring) -> String? {
    if name.count == 1 { return String(name) }
    let code: Int
    switch name {
    case "space", "spacebar": return " "
    case "enter", "return": return "\r"
    case "escape", "esc": return "\u{1B}"
    case "tab": return "\t"
    case "backspace": return "\u{7F}"
    case "plus": return "+"
    case "comma": return ","
    case "delete": code = NSDeleteFunctionKey
    case "insert": code = NSInsertFunctionKey
    case "arrowup": code = NSUpArrowFunctionKey
    case "arrowdown": code = NSDownArrowFunctionKey
    case "arrowleft": code = NSLeftArrowFunctionKey
    case "arrowright": code = NSRightArrowFunctionKey
    case "home": code = NSHomeFunctionKey
    case "end": code = NSEndFunctionKey
    case "pageup": code = NSPageUpFunctionKey
    case "pagedown": code = NSPageDownFunctionKey
    default:
      guard name.first == "f", let n = Int(name.dropFirst()), (1...35).contains(n),
        name == "f\(n)"
      else { return nil }
      code = NSF1FunctionKey + n - 1
    }
    return UnicodeScalar(code).map(String.init)
  }

}

/// Contract validates the placement. Keep the title literal, including spaces and case.
func macMenuPlacement(_ raw: String) -> (title: String, startsSection: Bool)? {
  var tokens = raw
  var custom: String?
  if let open = raw.range(of: "menu("), let close = raw.firstIndex(of: ")"), close > open.upperBound
  {
    custom = String(raw[open.upperBound..<close])
    tokens.removeSubrange(open.lowerBound...close)
  }
  let parts = tokens.split(whereSeparator: \.isWhitespace)
  let separator = parts.contains("separator")
  if let custom { return (custom, separator) }
  guard let id = parts.first(where: { $0 != "dock" && $0 != "separator" }) else { return nil }
  switch id {
  case "app", "about": return ("", separator)
  case "file", "edit", "view", "go", "window", "help": return (id.capitalized, separator)
  default: return nil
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
  let startsSection: Bool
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
    func position(_ title: String) -> Int {
      switch title {
      case "File": return 1
      case "Edit": return 2
      case "View": return 3
      case "Go": return 4
      case "Window": return 6
      case "Help": return 7
      default: return 5
      }
    }
    for (title, entries) in sections {
      // The application menu occupies the first slot regardless of the process name.
      let shared =
        title.isEmpty
        ? mainMenu.items.first?.submenu
        : mainMenu.items.dropFirst().first { $0.submenu?.title == title }?.submenu
      let submenu = shared ?? NSMenu(title: title)
      var index = 0
      func insert(_ item: NSMenuItem) {
        submenu.insertItem(item, at: index)
        index += 1
        if shared != nil { insertedCommands.append(item) }
      }
      if shared == nil {
        submenu.autoenablesItems = false
        submenu.delegate = self
      } else {
        // While the library owns File, only its authored command owns ⌘S.
        if title == "File" {
          for item in submenu.items
          where item.action == #selector(NSDocument.save(_:))
            || item.action == #selector(NSDocument.saveAs(_:))
          {
            documentCommands.append(item)
            submenu.removeItem(item)
          }
        }
        if !title.isEmpty {
          index = submenu.numberOfItems
          if index > 0 { insert(.separator()) }
        }
      }
      for (offset, entry) in entries.enumerated() {
        if offset > 0 && entry.startsSection { insert(.separator()) }
        let item = NSMenuItem(
          title: entry.title, action: #selector(handleProjectedMenuItem(_:)),
          keyEquivalent: entry.keyEquivalent)
        item.keyEquivalentModifierMask = entry.modifiers
        item.target = self
        item.tag = Int(entry.nodeId)
        item.isEnabled = entry.enabled
        item.state = entry.checked ? .on : .off
        if !entry.toolTip.isEmpty { item.toolTip = entry.toolTip }
        insert(item)
      }
      if title.isEmpty && index < submenu.numberOfItems { insert(.separator()) }
      if shared != nil { continue }
      let topItem = NSMenuItem(title: title, action: nil, keyEquivalent: "")
      topItem.submenu = submenu
      let slot = mainMenu.items.dropFirst().firstIndex {
        position($0.submenu?.title ?? "") > position(title)
      }
      mainMenu.insertItem(topItem, at: slot ?? mainMenu.numberOfItems)
      installedTopLevelItems.append(topItem)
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
    if host.window?.firstResponder is NSTextView {
      // Text input, Option characters and undo/redo belong to the editor.
      if chord.modifiers.intersection([.command, .control]).isEmpty { return false }
      if chord.modifiers.subtracting(.shift) == .command && chord.key == "z" { return false }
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
