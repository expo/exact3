//! Optional AppKit host-feature link emitters (`Scroll`, `RowRecycle`, `Router`, `Dialogs`,
//! `Menus`, `Chrome`, `Href`, `Material`, `DragDrop`, `ColourScopes`; `LLP 1252`, `P9`).
//!
//! Unselected subsystems emit `@inline(__always)` no-ops so release binaries like `apps/hello`
//! compile and link strictly zero bytes of unused AppKit chrome/dialog/scroll/menu machinery.

use crate::build::SelectedPlan;

pub(crate) fn emit_optional_host_links(selected: &SelectedPlan, swift: &mut String) {
    emit_host_init_and_window_links(selected, swift);
    emit_scroll_and_recycle_links(selected, swift);
    emit_router_and_href_links(selected, swift);
    emit_dialog_and_menu_links(selected, swift);
    emit_chrome_material_and_scope_links(selected, swift);
}

fn emit_host_init_and_window_links(selected: &SelectedPlan, swift: &mut String) {
    let mut init_body = String::new();
    if selected.dialogs || selected.menus {
        init_body.push_str("  let mh = MacMenuHost(); mh.host = host; host.menuHostStorage = mh\n");
    }
    if selected.dialogs {
        init_body.push_str(
            "  let ph = MacPopoverHost(); host.popoverHostStorage = ph\n\
             \x20 let dh = MacDialogHost(); dh.host = host; host.dialogHostStorage = dh\n",
        );
    }
    if selected.field {
        init_body.push_str(
            "  let dd = MacDragDropHost(); dd.host = host; dd.register(on: host); host.dragDropHostStorage = dd\n",
        );
    }
    if init_body.is_empty() {
        swift.push_str("@inline(__always) func initMacOptionalHosts(_ host: SessionView) {}\n");
    } else {
        swift.push_str(&format!(
            "func initMacOptionalHosts(_ host: SessionView) {{\n{init_body}}}\n"
        ));
    }

    if selected.field {
        swift.push_str(
            r#"func validateAppDrag(_ host: SessionView, _ sender: NSDraggingInfo) -> NSDragOperation {
  (host.dragDropHostStorage as? MacDragDropHost)?.validateDrag(sender, in: host) ?? []
}
func performAppDrop(_ host: SessionView, _ sender: NSDraggingInfo) -> Bool {
  (host.dragDropHostStorage as? MacDragDropHost)?.performDrop(sender, in: host) ?? false
}
"#,
        );
    } else {
        swift.push_str(
            r#"@inline(__always) func validateAppDrag(_ host: SessionView, _ sender: NSDraggingInfo) -> NSDragOperation { [] }
@inline(__always) func performAppDrop(_ host: SessionView, _ sender: NSDraggingInfo) -> Bool { false }
"#,
        );
    }

    if selected.nav_chrome || selected.material || selected.router {
        swift.push_str(
            r#"func registerAppWindow(_ app: ExactMacAppDelegate, _ win: ExactWindow) {
  let reg = (app.windowRegistryStorage as? MacWindowRegistry) ?? MacWindowRegistry()
  app.windowRegistryStorage = reg
  _ = reg.register(win)
}
"#,
        );
    } else {
        swift.push_str(
            "@inline(__always) func registerAppWindow(_ app: ExactMacAppDelegate, _ win: ExactWindow) {}\n",
        );
    }
}

fn emit_scroll_and_recycle_links(selected: &SelectedPlan, swift: &mut String) {
    if selected.scroll {
        swift.push_str(
            r#"func isMacScrollView(_ view: NSView) -> Bool { view is SceneScrollView }
func makeMacScrollView(_ id: UInt32, host: SessionView) -> NSView {
  let s = SceneScrollView(nodeId: id, frame: .zero)
  s.host = host
  return s
}
func macScrollDocumentContainer(_ view: NSView) -> NSView? {
  (view as? SceneScrollView)?.flippedDoc
}
func updateAppScrollExtent(_ view: NSView, _ extent: CGSize) {
  (view as? SceneScrollView)?.updateExtent(extent)
}
func configureMacScrollView(_ view: NSView, _ id: UInt32, _ snapshot: Snapshot, _ host: SessionView, _ testId: String?) -> Bool {
  guard let scroll = view as? SceneScrollView else { return false }
  scroll.host = host
  if macosHasSnap, let snap = snapshotSnapPortRow(snapshot, id) {
    scroll.snapAxis = snap.axes
  } else {
    scroll.snapAxis = 0
  }
  if let paint: ExactScenePaint = snapshot.row(id, .paint) {
    let r = CGFloat(paint.top_left_x)
    scroll.applyRoundedClip(
      radius: r,
      border: NSEdgeInsets(
        top: CGFloat(paint.top), left: CGFloat(paint.left),
        bottom: CGFloat(paint.bottom), right: CGFloat(paint.right)))
  } else {
    scroll.applyRoundedClip(radius: 0, border: NSEdgeInsets())
  }
  scroll.setAccessibilityIdentifier(testId ?? "")
  return true
}
func resetRecycledMacScroll(_ view: NSView, oldId: UInt32, newId: UInt32, host: SessionView) {
  (view as? SceneScrollView)?.resetForRecycle(oldId: oldId, newId: newId, host: host)
}
func forwardBoxWheelToScrollOwner(_ box: NSView, _ event: NSEvent) -> Bool {
  var cur: NSView? = box.superview
  while let v = cur {
    if let doc = v as? FlippedDocumentView, let scroller = doc.scrollOwner {
      scroller.scrollWheel(with: event)
      return true
    }
    cur = v.superview
  }
  return false
}
func cancelAppScrollReports(_ host: SessionView) {
  (host.scrollReportsStorage as? MacScrollReports)?.cancel()
}
func appScrollQuietHits(_ host: SessionView) -> Int {
  (host.scrollReportsStorage as? MacScrollReports)?.quietHitCount ?? 0
}
func appScrollPostedCount(_ host: SessionView) -> Int {
  (host.scrollReportsStorage as? MacScrollReports)?.postedCount ?? 0
}
func scriptAppScroll(_ host: SessionView, _ id: UInt32, _ offset: Double) -> Bool {
  guard let scroll = host.views[id] as? SceneScrollView else { return false }
  scroll.isLiveScrolling = true
  let axis = scroll.mainAxis()
  let clamped = max(0, min(axis.maximum, offset))
  let pt = axis.across ? NSPoint(x: clamped, y: 0) : NSPoint(x: 0, y: clamped)
  scroll.contentView.scroll(to: pt)
  scroll.reflectScrolledClipView(scroll.contentView)
  host.enqueueMacScroll(scroll, allowQuiet: true, interactive: true)
  host.flushMacScrollReports()
  return true
}
func scriptAppScrollSettle(_ host: SessionView, _ id: UInt32) -> Bool {
  guard let scroll = host.views[id] as? SceneScrollView else { return false }
  scroll.finishScrollSettle()
  return true
}
func prepareAppRowRecycle(_ host: SessionView, _ snapshot: Snapshot, _ revision: Revision, _ removed: [UInt32]) -> MacRowRecyclePlan {
  host.prepareMacRowRecycle(snapshot, revision, removed)
}
func appRowRecycleContainsOld(_ plan: MacRowRecyclePlan, _ id: UInt32) -> Bool {
  plan.contains { $0.old == id }
}
func detachAppRecycledViews(_ host: SessionView, _ plan: MacRowRecyclePlan) -> MacRecycledViews {
  host.detachMacRecycledViews(plan)
}
func adoptAppRecycledViews(_ host: SessionView, _ detached: MacRecycledViews) {
  host.adoptMacRecycledViews(detached)
}
"#,
        );
    } else {
        swift.push_str(
            r#"@inline(__always) func isMacScrollView(_ view: NSView) -> Bool { false }
@inline(__always) func makeMacScrollView(_ id: UInt32, host: SessionView) -> NSView { SceneBoxView(nodeId: id, frame: .zero) }
@inline(__always) func macScrollDocumentContainer(_ view: NSView) -> NSView? { nil }
@inline(__always) func updateAppScrollExtent(_ view: NSView, _ extent: CGSize) {}
@inline(__always) func configureMacScrollView(_ view: NSView, _ id: UInt32, _ snapshot: Snapshot, _ host: SessionView, _ testId: String?) -> Bool { false }
@inline(__always) func resetRecycledMacScroll(_ view: NSView, oldId: UInt32, newId: UInt32, host: SessionView) {}
@inline(__always) func forwardBoxWheelToScrollOwner(_ box: NSView, _ event: NSEvent) -> Bool { false }
@inline(__always) func cancelAppScrollReports(_ host: SessionView) {}
@inline(__always) func appScrollQuietHits(_ host: SessionView) -> Int { 0 }
@inline(__always) func appScrollPostedCount(_ host: SessionView) -> Int { 0 }
@inline(__always) func scriptAppScroll(_ host: SessionView, _ id: UInt32, _ y: Double) -> Bool { false }
@inline(__always) func scriptAppScrollSettle(_ host: SessionView, _ id: UInt32) -> Bool { false }
@inline(__always) func prepareAppRowRecycle(_ host: SessionView, _ snapshot: Snapshot, _ revision: Revision, _ removed: [UInt32]) -> Int { 0 }
@inline(__always) func appRowRecycleContainsOld(_ plan: Int, _ id: UInt32) -> Bool { false }
@inline(__always) func detachAppRecycledViews(_ host: SessionView, _ plan: Int) -> Int { 0 }
@inline(__always) func adoptAppRecycledViews(_ host: SessionView, _ detached: Int) {}
"#,
        );
    }
}

fn emit_router_and_href_links(selected: &SelectedPlan, swift: &mut String) {
    if !selected.router {
        swift.push_str(
            r#"extension SessionView {
  @inline(__always) func syncEntryVisibility(in snapshot: Snapshot) {}
  @inline(__always) func performNavigationBack() -> Bool { false }
}
"#,
        );
    }

    if selected.hrefs && selected.native_hints {
        swift.push_str(
            r#"func followAppHref(_ host: SessionView, _ id: UInt32, _ snapshot: Snapshot) -> Bool {
  guard let row: ExactSceneHref = snapshot.row(id, .href), let session = host.session,
    let node = snapshot.node(id)
  else { return false }
  let dest = stringBytes {
    exact_snapshot_side_text(snapshot.raw, SceneTable.href.rawValue, UInt64(id), $0)
  }
  if row.external == 0 {
    let target = ExactSceneTarget(
      revision: snapshot.header.revision, node: id, generation: node.generation)
    // Native event wire: navigate = 3.
    if postAppNativeEvent(session, target, 3, dest, snapshot) {
      host.take()
    }
    return true
  }
  if let url = URL(string: dest),
    let scheme = url.scheme?.lowercased(), scheme == "http" || scheme == "https" || scheme == "mailto"
  {
    NSWorkspace.shared.open(url)
  }
  return true
}
"#,
        );
    } else {
        swift.push_str(
            "@inline(__always) func followAppHref(_ host: SessionView, _ id: UInt32, _ snapshot: Snapshot) -> Bool { false }\n",
        );
    }
}

fn emit_dialog_and_menu_links(selected: &SelectedPlan, swift: &mut String) {
    if (selected.dialogs || selected.menus) && selected.native_hints {
        swift.push_str(
            r#"func dispatchAppMenuKeyEquivalent(_ host: SessionView, _ event: NSEvent) -> Bool {
  (host.menuHostStorage as? MacMenuHost)?.dispatchKeyEquivalent(event) ?? false
}
@MainActor func activateAppWindowMenus(_ host: SessionView) {
  guard let menuHost = host.menuHostStorage as? MacMenuHost,
    let delegate = NSApp?.delegate as? ExactMacAppDelegate
  else { return }
  let controller =
    (delegate.mainMenuControllerStorage as? MacMainMenuController)
    ?? {
      let c = MacMainMenuController()
      delegate.mainMenuControllerStorage = c
      return c
    }()
  controller.activate(menuHost)
}
@MainActor func deactivateAppWindowMenus(_ host: SessionView) {
  guard let menuHost = host.menuHostStorage as? MacMenuHost,
    let delegate = NSApp?.delegate as? ExactMacAppDelegate,
    let controller = delegate.mainMenuControllerStorage as? MacMainMenuController
  else { return }
  controller.deactivate(menuHost)
}
private func decodeLenPrefixed3(_ raw: String) -> (String, String, String) {
  let bytes = Array(raw.utf8)
  var pos = 0
  func nextPart() -> String {
    var colon = pos
    while colon < bytes.count && bytes[colon] != 58 { colon += 1 }
    guard colon < bytes.count,
      let len = Int(String(decoding: bytes[pos..<colon], as: UTF8.self)),
      colon + 1 + len <= bytes.count
    else { return "" }
    let start = colon + 1
    pos = start + len
    return String(decoding: bytes[start..<pos], as: UTF8.self)
  }
  return (nextPart(), nextPart(), nextPart())
}
private func parseAriaShortcutChord(_ raw: String) -> (MacKeyChord, String, NSEvent.ModifierFlags)? {
  let first = raw.split(separator: " ").first.map(String.init) ?? ""
  guard !first.isEmpty else { return nil }
  let parts = first.split(separator: "+").map(String.init)
  guard let keyPart = parts.last, !keyPart.isEmpty else { return nil }
  var cmd = false
  var shift = false
  var opt = false
  var ctrl = false
  var mods: NSEvent.ModifierFlags = []
  for mod in parts.dropLast() {
    switch mod.lowercased() {
    case "meta", "cmd", "command":
      cmd = true
      mods.insert(.command)
    case "shift":
      shift = true
      mods.insert(.shift)
    case "alt", "option":
      opt = true
      mods.insert(.option)
    case "control", "ctrl":
      ctrl = true
      mods.insert(.control)
    default:
      break
    }
  }
  let key = keyPart.lowercased()
  let chord = MacKeyChord(key: key, command: cmd, shift: shift, option: opt, control: ctrl)
  return (chord, key, mods)
}
private func macMenuTitleForPlacement(_ raw: String) -> String? {
  let first = raw.split(separator: " ").first.map(String.init) ?? ""
  switch first.lowercased() {
  case "", "none", "dock", "status": return nil
  case "file": return "File"
  case "edit": return "Edit"
  case "view": return "View"
  case "go": return "Go"
  case "window": return "Window"
  case "help": return "Help"
  case "app", "about": return ProcessInfo.processInfo.processName
  default: return first
  }
}
@MainActor func syncAppMenuCommands(
  _ host: SessionView, _ snapshot: Snapshot, _ revision: Revision, whole: Bool
) {
  guard let menuHost = host.menuHostStorage as? MacMenuHost else { return }
  let menuChanged =
    whole || !revision.menu_commands.isEmpty
    || revision.removals.contains(where: { $0.table == SceneTable.menucommand.rawValue })
  guard menuChanged else { return }
  var projected: [MacProjectedMenuItem] = []
  var shortcuts: [(nodeId: UInt32, chord: MacKeyChord, enabled: Bool)] = []
  for id in snapshot.all {
    guard let row: ExactSceneMenuCommand = snapshot.row(id, .menucommand) else { continue }
    let spec = stringBytes {
      exact_snapshot_side_text(snapshot.raw, SceneTable.menucommand.rawValue, UInt64(id), $0)
    }
    let (placement, keyStr, title) = decodeLenPrefixed3(spec)
    let enabled = (row.flags & 1) == 0 && !snapshot.inert(id)
    let checked = (row.flags & 2) != 0
    let parsed = parseAriaShortcutChord(keyStr)
    if let parsed {
      shortcuts.append((nodeId: id, chord: parsed.0, enabled: enabled))
    }
    if let menuTitle = macMenuTitleForPlacement(placement) {
      let label = title.isEmpty ? snapshot.name(id) : title
      projected.append(
        MacProjectedMenuItem(
          menuTitle: menuTitle,
          title: label.isEmpty ? "Command" : label,
          nodeId: id,
          keyEquivalent: parsed?.1 ?? "",
          modifiers: parsed?.2 ?? [],
          enabled: enabled,
          checked: checked,
          isSeparator: false,
          toolTip: ""))
    }
  }
  menuHost.rebuildShortcutIndex(items: shortcuts)
  menuHost.setProjectedMenuItems(projected)
}
"#,
        );
    } else {
        swift.push_str(
            r#"@inline(__always) func dispatchAppMenuKeyEquivalent(_ host: SessionView, _ event: NSEvent) -> Bool { false }
@inline(__always) func activateAppWindowMenus(_ host: SessionView) {}
@inline(__always) func deactivateAppWindowMenus(_ host: SessionView) {}
@inline(__always) func syncAppMenuCommands(_ host: SessionView, _ snapshot: Snapshot, _ revision: Revision, whole: Bool) {}
"#,
        );
    }
    if selected.dialogs && selected.native_hints {
        swift.push_str(
            r#"func showAppPopover(
  _ host: SessionView, _ dialogId: UInt32, _ invokerId: UInt32, _ content: NSView, _ anchor: NSView,
  onClose: @escaping (UInt32) -> Void
) {
  (host.popoverHostStorage as? MacPopoverHost)?.show(
    nodeId: dialogId, invokerId: invokerId, contentView: content,
    relativeTo: anchor.bounds, of: anchor, onClose: onClose)
}
func closeAppPopover(_ host: SessionView, _ dialogId: UInt32) {
  (host.popoverHostStorage as? MacPopoverHost)?.close(dialogId)
}
func isExternallyHostedAppDialog(_ host: SessionView, _ dialogId: UInt32) -> Bool {
  (host.dialogHostStorage as? MacDialogHost)?.isExternallyHostedDialog(dialogId) ?? false
}
func appDialogsPresentedCount(_ host: SessionView) -> Int {
  (host.dialogHostStorage as? MacDialogHost)?.presentedCount ?? 0
}
func appOpenDialogsCount(_ host: SessionView) -> Int {
  (host.dialogHostStorage as? MacDialogHost)?.openDialogIds.count ?? 0
}
func requestCloseAppDialog(_ host: SessionView, _ dialogId: UInt32) {
  (host.dialogHostStorage as? MacDialogHost)?.requestCloseDialog(dialogId)
}
func requestCloseTopmostAppDialog(_ host: SessionView) {
  (host.dialogHostStorage as? MacDialogHost)?.requestCloseTopmost()
}
func isInsideOpenAppDialog(_ host: SessionView, _ nodeId: UInt32, _ snapshot: Snapshot) -> Bool {
  (host.dialogHostStorage as? MacDialogHost)?.containsDescendant(nodeId, in: snapshot) ?? false
}
func syncAppDialogs(_ host: SessionView, _ snapshot: Snapshot) {
  (host.dialogHostStorage as? MacDialogHost)?.syncDialogs(in: snapshot)
}
func applyAppDialogCommands(_ host: SessionView, _ commands: [(UInt32, Bool)]) {
  (host.dialogHostStorage as? MacDialogHost)?.applyDialogCommands(commands)
}
func isClosedAppDialog(_ host: SessionView, _ id: UInt32, _ snapshot: Snapshot) -> Bool {
  guard let row: ExactSceneDialog = snapshot.row(id, .dialog), row.commanded != 0 else { return false }
  let open = (host.dialogHostStorage as? MacDialogHost)?.openDialogIds ?? []
  return !open.contains(id)
}
func handleAppDialogPress(_ host: SessionView, _ id: UInt32, _ snapshot: Snapshot) -> Bool {
  guard let dh = host.dialogHostStorage as? MacDialogHost else { return false }
  let inv: ExactSceneInvocation? = snapshot.row(id, .invocation)
  let part: ExactSceneDialogPart? = snapshot.row(id, .dialogpart)
  return dh.handleInvokerOrPart(
    buttonId: id,
    invTarget: inv?.target, invCommand: inv?.command,
    partOwner: part?.owner, partKind: part?.part,
    snapshot: snapshot)
}
func snapshotDialogSpec(_ snapshot: Snapshot, _ id: UInt32) -> MacDialogSpec? {
  guard let row: ExactSceneDialog = snapshot.row(id, .dialog), row.commanded != 0,
    let node = snapshot.node(id)
  else { return nil }
  let sideTitle = stringBytes {
    exact_snapshot_side_text(snapshot.raw, SceneTable.dialog.rawValue, UInt64(id), $0)
  }
  let title = sideTitle.isEmpty ? snapshot.name(id) : sideTitle
  var msgParts: [String] = []
  var actions: [MacDialogActionSpec] = []
  for sub in snapshot.subtree([id]) where sub != id {
    guard let sn = snapshot.node(sub) else { continue }
    let part: ExactSceneDialogPart? = snapshot.row(sub, .dialogpart)
    let kind = SceneKind(rawValue: sn.kind) ?? .box
    if part?.part == 2 || (kind == .text && snapshot.parent(sub) == Int64(id)) {
      let t = snapshot.text(sub)
      if !t.isEmpty { msgParts.append(t) }
    } else if part?.part == 4 {
      let label = snapshot.name(sub).isEmpty ? snapshot.text(sub) : snapshot.name(sub)
      let destructive = (part?.style ?? 0) == 2
      let enabled = (sn.flags & SceneFlag.disabled) == 0 && !snapshot.inert(sub)
      actions.append(
        MacDialogActionSpec(
          node: sub, title: label.isEmpty ? "OK" : label, enabled: enabled,
          destructive: destructive))
    }
  }
  return MacDialogSpec(
    node: id, kind: row.kind, closedBy: row.closedby, title: title,
    message: msgParts.joined(separator: "\n"),
    width: CGFloat(node.width), height: CGFloat(node.height), actions: actions)
}
func queryAppNativeDecisionAllowed(_ session: UnsafeMutableRawPointer, _ reqId: UInt64, _ nodeId: UInt32) -> Bool {
  var dec = ExactSceneNativeDecision()
  guard exact_session_native_decision(session, &dec), dec.request == reqId, dec.node == nodeId else {
    return true
  }
  return dec.allowed != 0
}
"#,
        );
    } else {
        swift.push_str(
            r#"@inline(__always) func showAppPopover(
  _ host: SessionView, _ dialogId: UInt32, _ invokerId: UInt32, _ content: NSView, _ anchor: NSView,
  onClose: @escaping (UInt32) -> Void
) {}
@inline(__always) func closeAppPopover(_ host: SessionView, _ dialogId: UInt32) {}
@inline(__always) func isExternallyHostedAppDialog(_ host: SessionView, _ dialogId: UInt32) -> Bool { false }
@inline(__always) func appDialogsPresentedCount(_ host: SessionView) -> Int { 0 }
@inline(__always) func appOpenDialogsCount(_ host: SessionView) -> Int { 0 }
@inline(__always) func requestCloseAppDialog(_ host: SessionView, _ dialogId: UInt32) {}
@inline(__always) func requestCloseTopmostAppDialog(_ host: SessionView) {}
@inline(__always) func isInsideOpenAppDialog(_ host: SessionView, _ nodeId: UInt32, _ snapshot: Snapshot) -> Bool { false }
@inline(__always) func syncAppDialogs(_ host: SessionView, _ snapshot: Snapshot) {}
@inline(__always) func applyAppDialogCommands(_ host: SessionView, _ commands: [(UInt32, Bool)]) {}
@inline(__always) func isClosedAppDialog(_ host: SessionView, _ id: UInt32, _ snapshot: Snapshot) -> Bool { false }
@inline(__always) func handleAppDialogPress(_ host: SessionView, _ id: UInt32, _ snapshot: Snapshot) -> Bool { false }
@inline(__always) func queryAppNativeDecisionAllowed(_ session: UnsafeMutableRawPointer, _ reqId: UInt64, _ nodeId: UInt32) -> Bool { true }
"#,
        );
    }
}

fn emit_chrome_material_and_scope_links(selected: &SelectedPlan, swift: &mut String) {
    if selected.nav_chrome && selected.native_hints {
        swift.push_str(
            r#"private func decodeMacChromeSpec(_ raw: String) -> (String, String, String) {
  let bytes = Array(raw.utf8)
  var pos = 0
  func readField() -> String {
    var len = 0
    let start = pos
    while pos < bytes.count, bytes[pos] >= 48, bytes[pos] <= 57 {
      len = len &* 10 &+ Int(bytes[pos] - 48)
      pos += 1
    }
    guard pos > start, pos < bytes.count, bytes[pos] == 58 else { return "" }
    pos += 1
    guard len >= 0, pos + len <= bytes.count else { return "" }
    let slice = bytes[pos..<(pos + len)]
    pos += len
    return String(decoding: slice, as: UTF8.self)
  }
  return (readField(), readField(), readField())
}
func syncAppToolbarChrome(_ host: SessionView, _ snapshot: Snapshot) {
  guard let win = host.window else { return }
  let entries = snapshot.entries
  let tabbed = entries.contains { entryPresentedStack($0) != 0 }
  var primaryEntries: [ExactSceneEntry] = []
  var byOutlet: [UInt32: [ExactSceneEntry]] = [:]
  for e in entries where e.modal_group == 0 {
    if tabbed && entryPresentedStack(e) == 0 { continue }
    primaryEntries.append(e)
    byOutlet[e.outlet, default: []].append(e)
  }
  var activeRoutes = Set<UInt32>()
  for (_, group) in byOutlet {
    if let top = group.last, top.node != 0 { activeRoutes.insert(top.node) }
  }
  for e in entries where e.modal_group != 0 && e.node != 0 {
    if !tabbed || entryPresentedStack(e) != 0 { activeRoutes.insert(e.node) }
  }
  var rawItems: [(UInt32, UInt32, MacToolbarHost.ItemSpec)] = []
  for id in snapshot.all {
    guard let row: ExactSceneChromeItem = snapshot.row(id, .chromeitem),
      let node = snapshot.node(id)
    else { continue }
    if !activeRoutes.isEmpty && row.route != 0 && !activeRoutes.contains(row.route) {
      continue
    }
    let raw = stringBytes {
      exact_snapshot_side_text(snapshot.raw, SceneTable.chromeitem.rawValue, UInt64(id), $0)
    }
    let (title, symbol, label) = decodeMacChromeSpec(raw)
    let display = title.isEmpty ? (label.isEmpty ? "Action" : label) : title
    let enabled = (node.flags & SceneFlag.disabled) == 0 && snapshot.acceptsTarget(id, generation: node.generation) && (row.flags & (1 << 1)) == 0
    let trailing: UInt32 = (row.flags & 1) != 0 ? 1 : 0
    rawItems.append((
      trailing, row.ordinal,
      MacToolbarHost.ItemSpec(
        identifier: "exact.chrome.\(id)", title: display,
        symbolName: symbol.isEmpty ? nil : symbol, nodeId: id, enabled: enabled)))
  }
  rawItems.sort { $0.0 != $1.0 ? $0.0 < $1.0 : $0.1 < $1.1 }
  let items = rawItems.map(\.2)
  let showBack = byOutlet.values.contains { $0.count > 1 }
  if items.isEmpty && !showBack {
    if let existing = host.toolbarHostStorage as? MacToolbarHost {
      existing.sync(items: [], showBack: false)
    }
    if win.toolbar != nil {
      let prevSize = host.bounds.size
      win.toolbar = nil
      if prevSize.width > 0 && prevSize.height > 0 {
        win.setContentSize(prevSize)
      }
    }
    return
  }
  let th: MacToolbarHost
  if let existing = host.toolbarHostStorage as? MacToolbarHost {
    th = existing
  } else {
    th = MacToolbarHost(identifier: "exact.macos.toolbar.\(ObjectIdentifier(host).hashValue)", host: host)
    host.toolbarHostStorage = th
  }
  th.sync(items: items, showBack: showBack)
  if win.toolbar !== th.toolbar {
    // Preserve `SessionView`'s exact content size across `win.toolbar` attachment so AppKit
    // never adds a +32pt dead band below the laid-out scene (`Wave 5a B2`).
    let prevSize = host.bounds.size
    win.toolbar = th.toolbar
    if prevSize.width > 0 && prevSize.height > 0 {
      win.setContentSize(prevSize)
    }
  }
}
func isAppToolbarChromeNode(_ snapshot: Snapshot, _ id: UInt32) -> Bool {
  let row: ExactSceneChromeItem? = snapshot.row(id, .chromeitem)
  return row != nil
}
"#,
        );
    } else {
        swift.push_str(
            "@inline(__always) func syncAppToolbarChrome(_ host: SessionView, _ snapshot: Snapshot) {}\n\
             @inline(__always) func isAppToolbarChromeNode(_ snapshot: Snapshot, _ id: UInt32) -> Bool { false }\n",
        );
    }

    if selected.material && selected.native_hints {
        swift.push_str(
            r#"@inline(__always) func isAppBackdropSubview(_ view: NSView) -> Bool { view is MacMaterialView }
func removeAppMaterialFromBox(_ box: SceneBoxView) {
  for sub in box.subviews where sub is MacMaterialView {
    sub.removeFromSuperview()
  }
}
func applyAppMaterialOnBox(_ box: SceneBoxView, _ id: UInt32, _ snapshot: Snapshot) {
  guard let row: ExactSceneMaterial = snapshot.row(id, .material), row.material != 0 else {
    removeAppMaterialFromBox(box)
    return
  }
  let radius = CGFloat((snapshot.row(id, .paint) as ExactScenePaint?)?.top_left_x ?? 0)
  let ap = box.window?.appearance ?? box.enclosingSessionView()?.appearance
  if let existing = box.subviews.first(where: { $0 is MacMaterialView }) as? MacMaterialView {
    existing.frame = box.bounds
    existing.applyMaterial(row.material, cornerRadius: radius)
    existing.syncAppearance(ap)
  } else {
    let mv = MacMaterialView(frame: box.bounds)
    mv.autoresizingMask = [.width, .height]
    mv.applyMaterial(row.material, cornerRadius: radius)
    mv.syncAppearance(ap)
    box.addSubview(mv, positioned: .below, relativeTo: box.subviews.first)
  }
}
func refreshAppMaterialAppearance(_ box: SceneBoxView, _ ap: NSAppearance?) {
  for sub in box.subviews {
    if let mv = sub as? MacMaterialView {
      mv.syncAppearance(ap)
    }
  }
}
"#,
        );
    } else {
        swift.push_str(
            "@inline(__always) func isAppBackdropSubview(_ view: NSView) -> Bool { false }\n\
             @inline(__always) func removeAppMaterialFromBox(_ box: SceneBoxView) {}\n\
             @inline(__always) func applyAppMaterialOnBox(_ box: SceneBoxView, _ id: UInt32, _ snapshot: Snapshot) {}\n\
             @inline(__always) func refreshAppMaterialAppearance(_ box: SceneBoxView, _ ap: NSAppearance?) {}\n",
        );
    }

    if selected.box_shadow && selected.native_hints {
        swift.push_str(
            r#"func applyAppBoxShadow(_ view: NSView, _ id: UInt32, _ snapshot: Snapshot, _ host: SessionView) {
  guard let layer = view.layer else { return }
  guard let row: ExactSceneBoxShadow = snapshot.row(id, .boxshadow) else {
    layer.shadowOpacity = 0
    layer.shadowPath = nil
    return
  }
  let color = packedNSColor(macViewIsDark(view) ? row.dark : row.light)
  var alpha: CGFloat = 0
  color.getRed(nil, green: nil, blue: nil, alpha: &alpha)
  layer.shadowColor = color.withAlphaComponent(1).cgColor
  layer.shadowOpacity = Float(max(0, min(1, alpha)))
  // AppKit flipped views invert vertical shadowOffset relative to CSS +Y downward.
  layer.shadowOffset = CGSize(width: CGFloat(row.offset_x), height: CGFloat(-row.offset_y))
  layer.shadowRadius = CGFloat(max(0, row.blur)) * 0.5
  let spread = CGFloat(row.spread)
  let rect = view.bounds.insetBy(dx: -spread, dy: -spread)
  let r = CGFloat((snapshot.row(id, .paint) as ExactScenePaint?)?.top_left_x ?? 0)
  let clampedR = min(max(0, r + spread), min(rect.width, rect.height) * 0.5)
  layer.shadowPath = CGPath(roundedRect: rect, cornerWidth: clampedR, cornerHeight: clampedR, transform: nil)
}
"#,
        );
    } else {
        swift.push_str(
            "@inline(__always) func applyAppBoxShadow(_ view: NSView, _ id: UInt32, _ snapshot: Snapshot, _ host: SessionView) {}\n",
        );
    }

    if selected.scene_admission {
        swift.push_str(
            r#"func applyAppColourScopes(_ host: SessionView, _ snapshot: Snapshot) {
  var nextScoped = Set<UInt32>()
  var changed = false
  for id in snapshot.all {
    guard let scope: ExactSceneColourScope = snapshot.row(id, .colourscope),
      let view = host.views[id]
    else { continue }
    let desired: NSAppearance?
    switch scope.scheme {
    case 1: desired = NSAppearance(named: .aqua)
    case 2: desired = NSAppearance(named: .darkAqua)
    default: desired = nil
    }
    if desired != nil { nextScoped.insert(id) }
    if view.appearance?.name != desired?.name {
      view.appearance = desired
      changed = true
    }
  }
  for staleId in host.installedColourScopes where !nextScoped.contains(staleId) {
    if let view = host.views[staleId], view.appearance != nil {
      view.appearance = nil
      changed = true
    }
  }
  host.installedColourScopes = nextScoped
  if changed {
    host.refreshAllAppearances()
  }
}
"#,
        );
    } else {
        swift.push_str(
            "@inline(__always) func applyAppColourScopes(_ host: SessionView, _ snapshot: Snapshot) {}\n",
        );
    }
}
