//! Optional AppKit host-feature link emitters (`Scroll`, `RowRecycle`, `Router`, `Dialogs`,
//! `Menus`, `Chrome`, `Href`, `Material`, `DragDrop`, `ColourScopes`; `LLP 1252`, `P9`).
//!
//! Unselected subsystems emit `@inline(__always)` no-ops so release binaries like `apps/hello`
//! compile and link strictly zero bytes of unused AppKit chrome/dialog/scroll/menu machinery.

use crate::build::SelectedPlan;

pub(crate) fn emit_optional_host_links(selected: &SelectedPlan, swift: &mut String) {
    if selected.viewport && !selected.origin {
        swift.push_str(include_str!("../swift/Viewport.swift"));
    } else {
        swift.push_str(
            r#"
@MainActor struct AppViewport {
  let opening = false
  private var lastSize: CGSize = .zero

  mutating func start(_ view: SessionView, _ session: UnsafeMutableRawPointer) {
    lastSize = view.bounds.size
  }

  @inline(__always) func applied(_ view: SessionView, _ session: UnsafeMutableRawPointer, _ revision: Revision) {}

  mutating func resize(_ view: SessionView, _ session: UnsafeMutableRawPointer) -> Int32 {
    let size = view.bounds.size
    guard size.width > 0, size.height > 0, size != lastSize else { return 0 }
    guard exact_session_resize(session, Float(size.width), Float(size.height), Float(NSFont.systemFontSize)) else { return -1 }
    lastSize = size
    return 1
  }
}
"#,
        );
    }
    emit_host_init_and_window_links(selected, swift);
    if selected.choice_states || (selected.context_menus && selected.native_hints) {
        swift.push_str(&format!(
            "let macChoiceMask: UInt32 = {}\n",
            exact_scene::state::CHECKED
                | exact_scene::state::PRESSED
                | exact_scene::state::SELECTED
        ));
    }
    if selected.choice_states {
        swift.push_str(include_str!("../swift/Choices.swift"));
    } else {
        swift.push_str(r#"@inline(__always) func syncMacChoice(_ view: SceneControlView, _ snapshot: Snapshot) {}
@inline(__always) func paintMacChoice(_ view: SceneControlView, _ layer: CALayer, _ pressed: Bool) {}
"#);
    }
    if selected.tooltips {
        swift.push_str(
            r#"func macHasTitle(_ snapshot: Snapshot, _ id: UInt32) -> Bool {
  exact_snapshot_row(snapshot.raw, SceneTable.advisorytitle.rawValue, UInt64(id)) != nil
}
func macAdvisoryTitle(_ snapshot: Snapshot, _ id: UInt32) -> String? {
  let text = stringBytes {
    exact_snapshot_side_text(snapshot.raw, SceneTable.advisorytitle.rawValue, UInt64(id), $0)
  }
  return text.isEmpty ? nil : text
}
@MainActor func applyMacTitle(_ view: NSView, _ snapshot: Snapshot, _ id: UInt32) {
  let help = macAdvisoryTitle(snapshot, id)
  if view.toolTip != help {
    view.toolTip = help
    view.setAccessibilityHelp(help)
  }
}
"#,
        );
    } else {
        swift.push_str(
            r#"@inline(__always) func macHasTitle(_ snapshot: Snapshot, _ id: UInt32) -> Bool { false }
@inline(__always) func macAdvisoryTitle(_ snapshot: Snapshot, _ id: UInt32) -> String? { nil }
@inline(__always) func applyMacTitle(_ view: NSView, _ snapshot: Snapshot, _ id: UInt32) {}
"#,
        );
    }
    if selected.tab_strips {
        swift.push_str(&format!(
            "let macSelectedMask: UInt32 = {}\n",
            exact_scene::state::SELECTED
        ));
        swift.push_str(
            r#"func macTabContainer(_ snapshot: Snapshot, _ id: UInt32) -> Bool {
  snapshot.role(id) == .tablist
}
@MainActor func syncMacTabs(_ host: SessionView, _ snapshot: Snapshot, _ ids: [UInt32]) {
  MacTabStrip.sync(host, snapshot, ids)
}
@MainActor func macTabKeyView(_ view: NSView?) -> NSView? {
  MacTabStrip.inGroup(view)
}
@MainActor func macTabFocusNode(_ view: NSView) -> UInt32? {
  (view as? MacTabStrip)?.selectedNode
}
"#,
        );
    } else {
        swift.push_str(r#"@inline(__always) func macTabContainer(_ snapshot: Snapshot, _ id: UInt32) -> Bool { false }
@inline(__always) func syncMacTabs(_ host: SessionView, _ snapshot: Snapshot, _ ids: [UInt32]) {}
@inline(__always) func macTabKeyView(_ view: NSView?) -> NSView? { nil }
@inline(__always) func macTabFocusNode(_ view: NSView) -> UInt32? { nil }
"#);
    }
    emit_scroll_and_recycle_links(selected, swift);
    emit_router_and_href_links(selected, swift);
    emit_dialog_and_menu_links(selected, swift);
    emit_chrome_material_and_scope_links(selected, swift);
}

fn emit_host_init_and_window_links(selected: &SelectedPlan, swift: &mut String) {
    let mut init_body = String::new();
    if selected.workspace {
        swift.push_str(&format!(
            "let macTableSelectionMask: UInt32 = {}\n",
            exact_scene::state::SELECTED | exact_scene::state::PRESSED
        ));
        init_body.push_str("  host.workspaceStorage = MacWorkspace(host: host)\n");
        swift.push_str(
            r#"@MainActor func installMacDocumentCommands() { ExactTextDocument.installCommands() }
@MainActor func installMacWorkspace(_ window: ExactWindow, _ host: SessionView) {
  (host.workspaceStorage as? MacWorkspace)?.install(in: window)
}
@MainActor func syncMacWorkspace(_ host: SessionView, _ snapshot: Snapshot, _ whole: Bool, _ changed: Set<UInt32>, _ removed: [UInt32], _ revision: Revision) {
  (host.workspaceStorage as? MacWorkspace)?.sync(snapshot, whole: whole, changed: changed, removed: removed, revision: revision)
}
@MainActor func workspaceKeyView(_ host: SessionView, _ id: UInt32) -> NSView? {
  (host.workspaceStorage as? MacWorkspace)?.keyView(id) ?? (host.views[id] as? SceneTextAreaScroll)?.textArea
}
@MainActor func canCloseMacWorkspace(_ window: ExactWindow) -> Bool {
  (window.sessionView?.workspaceStorage as? MacWorkspace)?.windowShouldClose(window) ?? true
}
@MainActor func reviewMacQuit() -> NSApplication.TerminateReply {
  MacWorkspace.review(windows: NSApp.windows.compactMap { $0 as? ExactWindow }) {
    NSApp.reply(toApplicationShouldTerminate: $0)
  }
}
"#,
        );
    } else {
        let body = if selected.field {
            "(host.views[id] as? SceneTextAreaScroll)?.textArea"
        } else {
            "nil"
        };
        swift.push_str(&format!("@inline(__always) func workspaceKeyView(_ host: SessionView, _ id: UInt32) -> NSView? {{ {body} }}\n"));
        swift.push_str(
            r#"@inline(__always) func installMacDocumentCommands() {}
@inline(__always) func installMacWorkspace(_ window: ExactWindow, _ host: SessionView) {}
@inline(__always) func syncMacWorkspace(_ host: SessionView, _ snapshot: Snapshot, _ whole: Bool, _ changed: Set<UInt32>, _ removed: [UInt32], _ revision: Revision) {}
@inline(__always) func canCloseMacWorkspace(_ window: ExactWindow) -> Bool { true }
@inline(__always) func reviewMacQuit() -> NSApplication.TerminateReply { .terminateNow }
"#,
        );
    }
    if selected.dialogs || selected.menus || selected.shortcuts || selected.context_menus {
        init_body.push_str("  let mh = MacMenuHost(); mh.host = host; host.menuHostStorage = mh\n");
    }
    if selected.dialogs {
        init_body.push_str(
            "  let ph = MacPopoverHost(); host.popoverHostStorage = ph\n\
             \x20 let dh = MacDialogHost(); dh.host = host; host.dialogHostStorage = dh\n",
        );
    }
    if !selected.field {
        swift.push_str(
            "@inline(__always) func macWorkspaceComposing(_ host: SessionView) -> Bool { false }\n",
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
            "@MainActor func initMacOptionalHosts(_ host: SessionView) {{\n{init_body}}}\n"
        ));
    }

    if selected.field {
        swift.push_str(
            r#"@MainActor func validateAppDrag(_ host: SessionView, _ sender: NSDraggingInfo) -> NSDragOperation {
  (host.dragDropHostStorage as? MacDragDropHost)?.validateDrag(sender, in: host) ?? []
}
@MainActor func performAppDrop(_ host: SessionView, _ sender: NSDraggingInfo) -> Bool {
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
}

fn emit_scroll_and_recycle_links(selected: &SelectedPlan, swift: &mut String) {
    if selected.worker_engine {
        swift.push_str(
            r#"@MainActor func appRowImage(_ view: NSView, _ label: MacLabel, _ ink: CGColor, _ scale: CGFloat, _ draw: () -> CGImage?) -> CGImage? {
  guard label.text.utf8.count <= 32, let list = view.enclosingScrollView as? SceneScrollView else { return draw() }
  let images = list.rowImages ?? MacRowImages()
  if list.rowImages == nil { list.rowImages = images }
  return images.image(label, ink, view.bounds.size, scale, draw)
}
"#,
        );
    } else {
        swift.push_str(
            "@inline(__always) func appRowImage(_ view: NSView, _ label: MacLabel, _ ink: CGColor, _ scale: CGFloat, _ draw: () -> CGImage?) -> CGImage? { draw() }\n",
        );
    }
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
func macScrollDocumentNode(_ view: NSView) -> UInt32? {
  (view as? FlippedDocumentView)?.scrollOwner?.nodeId
}
@MainActor func deferAppScrollOrder(_ parent: NSView, _ desired: [NSView]) -> Bool {
  macCoreOffMain && (parent as? FlippedDocumentView)?.deferOrder(desired) == true
}
@MainActor func revisitAppScrollOrder(_ host: SessionView, _ parents: inout [ObjectIdentifier: NSView]) {
  (host.scrollReportsStorage as? MacScrollReports)?.revisitOrder(&parents)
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
func flushAppViewports(_ host: SessionView) {
  guard let reports = host.scrollReportsStorage as? MacScrollReports,
    reports.viewportPending, !reports.measuringViewport else { return }
  reports.measuringViewport = true
  defer { reports.measuringViewport = false }
  host.flushMacScrollReports()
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
  scroll.contentView.scrollToPosition(pt)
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
@inline(__always) func macScrollDocumentNode(_ view: NSView) -> UInt32? { nil }
@inline(__always) func deferAppScrollOrder(_ parent: NSView, _ desired: [NSView]) -> Bool { false }
@inline(__always) func revisitAppScrollOrder(_ host: SessionView, _ parents: inout [ObjectIdentifier: NSView]) {}
@inline(__always) func updateAppScrollExtent(_ view: NSView, _ extent: CGSize) {}
@inline(__always) func configureMacScrollView(_ view: NSView, _ id: UInt32, _ snapshot: Snapshot, _ host: SessionView, _ testId: String?) -> Bool { false }
@inline(__always) func resetRecycledMacScroll(_ view: NSView, oldId: UInt32, newId: UInt32, host: SessionView) {}
@inline(__always) func forwardBoxWheelToScrollOwner(_ box: NSView, _ event: NSEvent) -> Bool { false }
@inline(__always) func flushAppViewports(_ host: SessionView) {}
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
    if (selected.dialogs || selected.menus || selected.shortcuts || selected.context_menus)
        && selected.native_hints
    {
        swift.push_str(
            r#"@MainActor func activateAppWindowMenus(_ host: SessionView) {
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
@MainActor func syncAppMenuCommands(
  _ host: SessionView, _ snapshot: Snapshot, _ revision: Revision, whole: Bool,
  changed: Set<UInt32>, removed: [UInt32], reordered: Bool
) {
  guard let menuHost = host.menuHostStorage as? MacMenuHost else { return }
  var candidates = Set(revision.menu_commands.map(\.node))
  candidates.formUnion(revision.shortcuts.map(\.node))
  var refresh = !revision.entries.isEmpty || !revision.dialogs.isEmpty
  for removal in revision.removals {
    switch removal.table {
    case SceneTable.menucommand.rawValue, SceneTable.shortcut.rawValue:
      candidates.insert(UInt32(truncatingIfNeeded: removal.key))
    case SceneTable.entry.rawValue, SceneTable.dialog.rawValue: refresh = true
    default: break
    }
  }
  let updated = menuHost.commands.update(
    whole: whole, candidates: candidates, changed: changed, removed: removed, reordered: reordered,
    refreshAll: refresh, roots: Array(revision.children.prefix(Int(revision.header.roots))),
    parent: { snapshot.parent($0) }, children: snapshot.children
  ) { id in
    let menu: ExactSceneMenuCommand? = snapshot.row(id, .menucommand)
    let shortcut: ExactSceneShortcut? = snapshot.row(id, .shortcut)
    guard menu != nil || shortcut != nil, let node = snapshot.node(id) else { return nil }
    let enabled = (node.flags & SceneFlag.disabled) == 0 && !snapshot.inert(id)
      && ((menu?.flags ?? 0) & 1) == 0
    let spec = menu.map { _ in
      decodeLenPrefixed3(stringBytes {
        exact_snapshot_side_text(snapshot.raw, SceneTable.menucommand.rawValue, UInt64(id), $0)
      })
    }
    let keys = shortcut.map { _ in
      stringBytes {
        exact_snapshot_side_text(snapshot.raw, SceneTable.shortcut.rawValue, UInt64(id), $0)
      }
    } ?? spec?.1 ?? ""
    let chords = keys.split(whereSeparator: \.isWhitespace).compactMap { MacKeyChord.parse(String($0)) }
    var item: MacProjectedMenuItem?
    if let menu, let (placement, _, title) = spec, let destination = macMenuPlacement(placement) {
      let label = title.isEmpty ? snapshot.name(id) : title
      item = MacProjectedMenuItem(
        menuTitle: destination.title, title: label.isEmpty ? "Command" : label, nodeId: id,
        keyEquivalent: chords.first?.key ?? "", modifiers: chords.first?.modifiers ?? [], enabled: enabled,
        checked: (menu.flags & 2) != 0, startsSection: destination.startsSection,
        toolTip: macAdvisoryTitle(snapshot, id))
    }
    return MacMenuHost.Command(nodeId: id, item: item, chords: enabled ? chords : [])
  }
  if updated { menuHost.publishCommands() }
}
"#,
        );
    } else {
        swift.push_str(
            r#"@inline(__always) func activateAppWindowMenus(_ host: SessionView) {}
@inline(__always) func deactivateAppWindowMenus(_ host: SessionView) {}
@inline(__always) func syncAppMenuCommands(_ host: SessionView, _ snapshot: Snapshot, _ revision: Revision, whole: Bool, changed: Set<UInt32>, removed: [UInt32], reordered: Bool) {}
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
        if selected.scroll && selected.viewport && !selected.origin {
            swift.push_str(
                r#"private func syncNavigationScroll(_ host: SessionView, _ snapshot: Snapshot, _ revision: Revision, _ th: MacToolbarHost, whole: Bool) {
  guard let session = host.session else { return }
  let previous = th.primaryScrolls
  if whole {
    th.primaryScrolls.removeAll(keepingCapacity: true)
  } else {
    for removal in revision.removals where removal.table == SceneTable.chrome.rawValue {
      th.primaryScrolls.removeValue(forKey: UInt32(truncatingIfNeeded: removal.key))
    }
  }
  for row in revision.chrome {
    th.primaryScrolls[row.node] = row.scroll != 0 ? row.scroll : nil
  }
  for (route, id) in previous where th.primaryScrolls[route] != id {
    (host.views[id] as? SceneScrollView)?.setNavigationInsets(primary: false, padding: NSEdgeInsets())
  }
  for id in th.primaryScrolls.values {
    guard let scroll = host.views[id] as? SceneScrollView else { continue }
    var credit = ExactSafeAreaInsets()
    guard exact_session_scroll_padding(session, snapshot.header.revision, id, &credit) else { continue }
    scroll.setNavigationInsets(primary: true, padding: NSEdgeInsets(
      top: CGFloat(credit.top), left: CGFloat(credit.left),
      bottom: CGFloat(credit.bottom), right: CGFloat(credit.right)))
  }
}
"#,
            );
        } else {
            swift.push_str("@inline(__always) private func syncNavigationScroll(_ host: SessionView, _ snapshot: Snapshot, _ revision: Revision, _ th: MacToolbarHost, whole: Bool) {}\n");
        }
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
func syncAppToolbarChrome(
  _ host: SessionView, _ snapshot: Snapshot, _ revision: Revision, whole: Bool,
  changed: Set<UInt32>, removed: [UInt32], reordered: Bool
) {
  guard let win = host.window else { return }
  let th: MacToolbarHost
  if let existing = host.toolbarHostStorage as? MacToolbarHost {
    th = existing
  } else {
    th = MacToolbarHost(identifier: "exact.macos.toolbar.\(ObjectIdentifier(host).hashValue)", host: host)
    host.toolbarHostStorage = th
  }
  syncNavigationScroll(host, snapshot, revision, th, whole: whole)
  var candidates = Set(revision.chrome_items.map(\.node))
  var routesChanged = !revision.entries.isEmpty
  var modalChanged = !revision.dialogs.isEmpty
  for removal in revision.removals {
    switch removal.table {
    case SceneTable.chromeitem.rawValue: candidates.insert(UInt32(truncatingIfNeeded: removal.key))
    case SceneTable.entry.rawValue: routesChanged = true
    case SceneTable.dialog.rawValue: modalChanged = true
    default: break
    }
  }
  let updated = th.actions.update(
    whole: whole, candidates: candidates, changed: changed, removed: removed, reordered: reordered,
    refreshAll: routesChanged || modalChanged,
    roots: Array(revision.children.prefix(Int(revision.header.roots))),
    parent: { snapshot.parent($0) }, children: snapshot.children
  ) { id in
    guard let row: ExactSceneChromeItem = snapshot.row(id, .chromeitem),
      let node = snapshot.node(id) else { return nil }
    let raw = stringBytes {
      exact_snapshot_side_text(snapshot.raw, SceneTable.chromeitem.rawValue, UInt64(id), $0)
    }
    let (title, symbol, label) = decodeMacChromeSpec(raw)
    let display = title.isEmpty ? (label.isEmpty ? "Action" : label) : title
    let enabled = (node.flags & SceneFlag.disabled) == 0 && !snapshot.inert(id)
      && snapshot.acceptsTarget(id, generation: node.generation) && (row.flags & (1 << 1)) == 0
    let item = MacToolbarHost.ItemSpec(identifier: "exact.chrome.\(id)", title: display,
      toolTip: macAdvisoryTitle(snapshot, id), symbolName: symbol.isEmpty ? nil : symbol,
      nodeId: id, enabled: enabled)
    return MacToolbarHost.Action(route: row.route, ordinal: row.ordinal, trailing: (row.flags & 1) != 0, item: item)
  }
  guard updated || whole || routesChanged else { return }
  let entries = snapshot.entries
  let tabbed = entries.contains { entryPresentedStack($0) != 0 }
  var byOutlet: [UInt32: [ExactSceneEntry]] = [:]
  var activeRoutes = Set<UInt32>()
  for entry in entries where !tabbed || entryPresentedStack(entry) != 0 {
    if entry.modal_group == 0 {
      byOutlet[entry.outlet, default: []].append(entry)
    } else if entry.node != 0 {
      activeRoutes.insert(entry.node)
    }
  }
  for group in byOutlet.values {
    if let top = group.last, top.node != 0 { activeRoutes.insert(top.node) }
  }
  let items = th.actions.values.filter { action in
    activeRoutes.isEmpty || action.route == 0 || activeRoutes.contains(action.route)
  }.sorted {
    $0.trailing != $1.trailing ? !$0.trailing : $0.ordinal < $1.ordinal
  }.map(\.item)
  let showBack = byOutlet.values.contains { $0.count > 1 }
  if items.isEmpty && !showBack {
    th.sync(items: [], showBack: false)
    if win.toolbar === th.toolbar {
      let prevSize = host.bounds.size
      win.toolbar = nil
      if prevSize.width > 0 && prevSize.height > 0 {
        win.setContentSize(prevSize)
      }
    }
    return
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
            "@inline(__always) func syncAppToolbarChrome(_ host: SessionView, _ snapshot: Snapshot, _ revision: Revision, whole: Bool, changed: Set<UInt32>, removed: [UInt32], reordered: Bool) {}\n\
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

    if selected.scene_admission {
        swift.push_str(
            r#"func applyAppColourScopes(
  _ host: SessionView, _ snapshot: Snapshot, _ revision: Revision, whole: Bool,
  changed: Set<UInt32>, removed: [UInt32]
) {
  // A whole publication can retire scopes without explicit removal rows.
  var candidates = whole ? host.installedColourScopes : changed.intersection(host.installedColourScopes)
  candidates.formUnion(revision.scopes.map(\.node))
  for id in removed where host.installedColourScopes.contains(id) { candidates.insert(id) }
  guard !candidates.isEmpty else { return }
  var roots: [UInt32] = []
  for id in candidates {
    guard let view = host.views[id] else {
      host.installedColourScopes.remove(id)
      continue
    }
    let scope: ExactSceneColourScope? = snapshot.row(id, .colourscope)
    let desired: NSAppearance?
    switch scope?.scheme {
    case 1: desired = NSAppearance(named: .aqua)
    case 2: desired = NSAppearance(named: .darkAqua)
    default: desired = nil
    }
    if desired != nil { host.installedColourScopes.insert(id) }
    else { host.installedColourScopes.remove(id) }
    if view.appearance?.name != desired?.name {
      view.appearance = desired
      roots.append(id)
    }
  }
  if !roots.isEmpty {
    host.refreshAppearances(in: snapshot.subtree(roots))
  }
}
"#,
        );
    } else {
        swift.push_str(
            "@inline(__always) func applyAppColourScopes(_ host: SessionView, _ snapshot: Snapshot, _ revision: Revision, whole: Bool, changed: Set<UInt32>, removed: [UInt32]) {}\n",
        );
    }
}
