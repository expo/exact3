//! Opt-in macOS link emitters for native form controls (`Select`/`Checkbox`/`Switch`/`Range`),
//! multi-layer `BoxShadow`, `Shortcut`s, `ContextMenu`s, `ExactApp` multi-window, and ordered
//! `HostCommand`s (`LLP 1258.001` D1-D3, `LLP 1258.003` D2, `P9`).

use crate::build::SelectedPlan;

pub(crate) fn emit_desktop_links(selected: &SelectedPlan, header: &mut String, swift: &mut String) {
    emit_video_and_world_links(selected, swift);
    emit_form_control_links(selected, swift);
    emit_box_shadow_links(selected, swift);
    emit_shortcut_and_context_menu_links(selected, swift);
    emit_multi_window_and_host_command_links(selected, header, swift);
}

fn emit_video_and_world_links(selected: &SelectedPlan, swift: &mut String) {
    if selected.video {
        swift.push_str(
            r#"@inline(__always) func isVideoSceneKind(_ kind: UInt32) -> Bool { kind == SceneKind.video.rawValue }
func makeMacVideoView(_ id: UInt32) -> NSView { SceneVideoView(nodeId: id, frame: .zero) }
func isMacVideoView(_ view: NSView) -> Bool { view is SceneVideoView }
func resetRecycledMacVideo(_ view: NSView, newId: UInt32) {
  (view as? SceneVideoView)?.resetForRecycle(newId: newId)
}
func configureMacVideoView(_ view: NSView, _ id: UInt32, _ snapshot: Snapshot, _ testId: String?) -> Bool {
  guard let vid = view as? SceneVideoView else { return false }
  let row: ExactSceneVideoMedia? = snapshot.row(id, .videomedia)
  let src = row == nil ? "" : stringBytes {
    exact_snapshot_side_text(snapshot.raw, SceneTable.videomedia.rawValue, UInt64(id), $0)
  }
  let paint: ExactScenePaint? = snapshot.row(id, .paint)
  vid.axHidden = snapshot.isAccessibilityHidden(id)
  vid.configure(
    source: src, flags: row?.flags ?? 1, fit: row?.fit ?? 0, label: snapshot.name(id), paint: paint)
  vid.setAccessibilityIdentifier(testId ?? "")
  return true
}
func prepareMacVideoSnapshot(_ view: NSView) {
  (view as? SceneVideoView)?.prepareForSnapshot()
}
"#,
        );
    } else {
        swift.push_str(
            r#"@inline(__always) func isVideoSceneKind(_ kind: UInt32) -> Bool { false }
@inline(__always) func makeMacVideoView(_ id: UInt32) -> NSView { SceneBoxView(nodeId: id, frame: .zero) }
@inline(__always) func isMacVideoView(_ view: NSView) -> Bool { false }
@inline(__always) func resetRecycledMacVideo(_ view: NSView, newId: UInt32) {}
@inline(__always) func configureMacVideoView(_ view: NSView, _ id: UInt32, _ snapshot: Snapshot, _ testId: String?) -> Bool { false }
@inline(__always) func prepareMacVideoSnapshot(_ view: NSView) {}
"#,
        );
    }

    if selected.worlds {
        swift.push_str(
            r#"@inline(__always) func isWorldSceneKind(_ kind: UInt32) -> Bool { kind == SceneKind.canvas.rawValue }
@MainActor func makeMacWorldView() -> NSView { MacWorldView(frame: .zero) }
@MainActor func isMacWorldView(_ view: NSView) -> Bool { view is MacWorldView }
@MainActor func configureMacWorldView(_ view: NSView, _ id: UInt32, _ snapshot: Snapshot, _ host: SessionView, _ testId: String?) -> Bool {
  guard let wv = view as? MacWorldView else { return false }
  if wv.onRecord == nil {
    let rawName = snapshot.name(id)
    let surface = rawName.isEmpty ? "world" : rawName
    wv.surfaceName = surface
    wv.onRecord = { [weak host] json in
      guard let host, let s = host.session else { return }
      let nb = Array(surface.utf8)
      let jb = Array(json.utf8)
      let ok = nb.withUnsafeBufferPointer { np in
        jb.withUnsafeBufferPointer { jp in
          exact_session_set_surface_record(s, np.baseAddress, np.count, jp.baseAddress, jp.count)
        }
      }
      if ok { host.take() }
    }
    wv.onRefusal = { msg in fputs("exact-macos world refusal: \(msg)\n", stderr) }
  }
  if wv.window != nil { wv.mountIfNeeded() }
  if let testId { wv.setAccessibilityIdentifier(testId) }
  return true
}
@MainActor func drainMacWorldCommands(_ host: SessionView) {
  guard let s = host.session else { return }
  while true {
    var tPtr: UnsafePointer<UInt8>?
    var mPtr: UnsafePointer<UInt8>?
    var tLen = 0
    var mLen = 0
    if !exact_session_take_surface_message(s, &tPtr, &tLen, &mPtr, &mLen) { break }
    let target = tPtr.map { String(decoding: UnsafeBufferPointer(start: $0, count: tLen), as: UTF8.self) } ?? "world"
    let msg = mPtr.map { String(decoding: UnsafeBufferPointer(start: $0, count: mLen), as: UTF8.self) } ?? ""
    for v in host.views.values {
      if let wv = v as? MacWorldView, wv.surfaceName == target {
        wv.sendCommand(msg)
      }
    }
  }
}
@MainActor func closeMacWorldViews(_ host: SessionView) {
  for v in host.views.values {
    (v as? MacWorldView)?.closeHandle()
  }
}
@MainActor func forwardMacWorldKey(_ host: SessionView, event: NSEvent, down: Bool) -> Bool {
  for v in host.views.values {
    if let wv = v as? MacWorldView, !wv.isHiddenOrHasHiddenAncestor, wv.sendKeyEvent(event, down: down) {
      return true
    }
  }
  return false
}
@MainActor func macWorldsMounted(_ host: SessionView) -> Bool {
  host.views.values.contains { $0 is MacWorldView }
}
"#,
        );
        if selected.archive_plan.development {
            swift.push_str(
                r#"@MainActor func enableMacWorldSnapshot(_ handle: OpaquePointer, offscreenProbe: Bool) {
  exact_world_enable_snapshot(handle, offscreenProbe)
}
@MainActor func readMacWorldSnapshot(_ handle: OpaquePointer, _ outW: UnsafeMutablePointer<UInt32>, _ outH: UnsafeMutablePointer<UInt32>, _ outGen: UnsafeMutablePointer<UInt64>, _ buf: UnsafeMutablePointer<UInt8>?, _ cap: Int) -> Int {
  exact_world_take_snapshot(handle, outW, outH, outGen, buf, cap)
}
@MainActor func macWorldsPendingSnapshot(_ host: SessionView) -> Bool {
  for v in host.views.values {
    if let wv = v as? MacWorldView, !wv.isHiddenOrHasHiddenAncestor, wv.snapshotGeneration() == 0 {
      return true
    }
  }
  return false
}
@MainActor func prepareMacWorldSnapshot(_ view: NSView) -> Bool {
  (view as? MacWorldView)?.installSnapshotStillLayer() ?? false
}
@MainActor func cleanupMacWorldSnapshot(_ view: NSView) {
  (view as? MacWorldView)?.removeSnapshotStillLayer()
}
@inline(__always) func macWorldSnapshotSupported() -> Bool { true }
"#,
            );
        } else {
            swift.push_str(
                r#"@inline(__always) func enableMacWorldSnapshot(_ handle: OpaquePointer, offscreenProbe: Bool) {}
@inline(__always) func readMacWorldSnapshot(_ handle: OpaquePointer, _ outW: UnsafeMutablePointer<UInt32>, _ outH: UnsafeMutablePointer<UInt32>, _ outGen: UnsafeMutablePointer<UInt64>, _ buf: UnsafeMutablePointer<UInt8>?, _ cap: Int) -> Int { 0 }
@inline(__always) func macWorldsPendingSnapshot(_ host: SessionView) -> Bool { false }
@inline(__always) func prepareMacWorldSnapshot(_ view: NSView) -> Bool { false }
@inline(__always) func cleanupMacWorldSnapshot(_ view: NSView) {}
@inline(__always) func macWorldSnapshotSupported() -> Bool { false }
"#,
            );
        }
    } else {
        swift.push_str(
            r#"@inline(__always) func isWorldSceneKind(_ kind: UInt32) -> Bool { false }
@inline(__always) func makeMacWorldView() -> NSView { SceneBoxView(nodeId: 0, frame: .zero) }
@inline(__always) func isMacWorldView(_ view: NSView) -> Bool { false }
@inline(__always) func configureMacWorldView(_ view: NSView, _ id: UInt32, _ snapshot: Snapshot, _ host: SessionView, _ testId: String?) -> Bool { false }
@inline(__always) func drainMacWorldCommands(_ host: SessionView) {}
@inline(__always) func closeMacWorldViews(_ host: SessionView) {}
@inline(__always) func forwardMacWorldKey(_ host: SessionView, event: NSEvent, down: Bool) -> Bool { false }
@inline(__always) func macWorldsMounted(_ host: SessionView) -> Bool { false }
@inline(__always) func macWorldsPendingSnapshot(_ host: SessionView) -> Bool { false }
@inline(__always) func prepareMacWorldSnapshot(_ view: NSView) -> Bool { false }
@inline(__always) func cleanupMacWorldSnapshot(_ view: NSView) {}
@inline(__always) func macWorldSnapshotSupported() -> Bool { false }
"#,
        );
    }
}

fn emit_form_control_links(selected: &SelectedPlan, swift: &mut String) {
    if selected.form_controls && selected.native_hints {
        swift.push_str(
            r#"@inline(__always) func isFormControlSceneKind(_ kind: UInt32) -> Bool {
  kind == SceneKind.select.rawValue
    || kind == SceneKind.checkbox.rawValue
    || kind == SceneKind.switch.rawValue
    || kind == SceneKind.range.rawValue
}
@MainActor func makeMacFormControlView(_ id: UInt32, kind: UInt32, host: SessionView) -> NSView {
  switch kind {
  case SceneKind.select.rawValue:
    let v = SceneSelectView(nodeId: id, frame: .zero)
    v.host = host
    return v
  case SceneKind.checkbox.rawValue:
    let v = SceneCheckboxView(nodeId: id, frame: .zero)
    v.host = host
    return v
  case SceneKind.switch.rawValue:
    let v = SceneSwitchView(nodeId: id, frame: .zero)
    v.host = host
    return v
  case SceneKind.range.rawValue:
    let v = SceneRangeView(nodeId: id, frame: .zero)
    v.host = host
    return v
  default:
    return SceneBoxView(nodeId: id, frame: .zero)
  }
}
@MainActor func matchesMacFormControlView(_ view: NSView, kind: UInt32) -> Bool {
  switch kind {
  case SceneKind.select.rawValue: return view is SceneSelectView
  case SceneKind.checkbox.rawValue: return view is SceneCheckboxView
  case SceneKind.switch.rawValue: return view is SceneSwitchView
  case SceneKind.range.rawValue: return view is SceneRangeView
  default: return false
  }
}
@MainActor func isMacFormControlView(_ view: NSView) -> Bool {
  view is SceneSelectView || view is SceneCheckboxView || view is SceneSwitchView || view is SceneRangeView
}
@MainActor func macFormControlNodeId(_ view: NSView) -> UInt32? {
  if let v = view as? SceneSelectView { return v.nodeId }
  if let v = view as? SceneCheckboxView { return v.nodeId }
  if let v = view as? SceneSwitchView { return v.nodeId }
  if let v = view as? SceneRangeView { return v.nodeId }
  return nil
}
@MainActor func macFocusTargetView(_ view: NSView) -> NSView {
  if let s = view as? SceneSelectView { return s.popup }
  if let c = view as? SceneCheckboxView { return c.button }
  if let t = view as? SceneSwitchView { return t.toggle }
  if let r = view as? SceneRangeView { return r.slider }
  return (view as? NSScrollView)?.documentView ?? view
}
@MainActor func resetRecycledMacFormControl(_ view: NSView, newId: UInt32) {
  if let v = view as? SceneSelectView { v.resetForRecycle(newId: newId) }
  else if let v = view as? SceneCheckboxView { v.resetForRecycle(newId: newId) }
  else if let v = view as? SceneSwitchView { v.resetForRecycle(newId: newId) }
  else if let v = view as? SceneRangeView { v.resetForRecycle(newId: newId) }
}
@MainActor func scriptMacSelectControl(_ view: NSView, _ value: String) -> Bool {
  (view as? SceneSelectView)?.selectValueFromScript(value) ?? false
}
@MainActor func scriptMacToggleControl(_ view: NSView) -> Bool {
  if let v = view as? SceneCheckboxView { v.toggleFromScript(); return true }
  if let v = view as? SceneSwitchView { v.toggleFromScript(); return true }
  return false
}
@MainActor func scriptMacRangeControl(_ view: NSView, _ value: String) -> Bool {
  (view as? SceneRangeView)?.setValueFromScript(value) ?? false
}
@MainActor func configureMacFormControlView(
  _ view: NSView, _ id: UInt32, _ node: ExactSceneNode, _ snapshot: Snapshot, _ host: SessionView,
  _ disabled: Bool, _ inert: Bool, _ testId: String?
) -> Bool {
  let off = disabled || inert
  let label = snapshot.name(id)
  let authored: ExactSceneAuthored? = snapshot.row(id, .authored)
  let fc: ExactSceneFormControl? = snapshot.row(id, .formcontrol)
  if let sel = view as? SceneSelectView {
    sel.host = host
    var options: [(title: String, value: String)] = []
    for cid in snapshot.children(id) {
      guard snapshot.node(cid) != nil else { continue }
      let t = snapshot.text(cid)
      let lbl = snapshot.name(cid)
      let title = t.isEmpty ? lbl : t
      let val = lbl.isEmpty ? title : lbl
      if !title.isEmpty || !val.isEmpty {
        options.append((title: title.isEmpty ? val : title, value: val))
      }
    }
    let selectedVal = snapshot.text(id)
    sel.configure(options: options, selectedValue: selectedVal, disabled: off, label: label, testId: testId)
    return true
  }
  if let cb = view as? SceneCheckboxView {
    cb.host = host
    let state = authored?.state ?? 0
    let flags = fc?.flags ?? 0
    let checked = (flags & 1) != 0 || (state & 1) != 0
    let mixed = (flags & (1 << 1)) != 0 || (state & (1 << 1)) != 0
    cb.configure(checked: checked, indeterminate: mixed, disabled: off, label: label, testId: testId)
    return true
  }
  if let sw = view as? SceneSwitchView {
    sw.host = host
    let state = authored?.state ?? 0
    let flags = fc?.flags ?? 0
    let checked = (flags & 1) != 0 || (state & 1) != 0
    sw.configure(checked: checked, disabled: off, label: label, testId: testId)
    return true
  }
  if let rg = view as? SceneRangeView {
    rg.host = host
    let hasBounds = ((fc?.flags ?? 0) & (1 << 2)) != 0
    let minVal = hasBounds ? Double(fc?.min ?? 0) : 0.0
    let maxVal = hasBounds ? Double(fc?.max ?? 100) : 100.0
    let stepVal = hasBounds ? Double(fc?.step ?? 1) : 1.0
    let val = hasBounds ? Double(fc?.value ?? 50) : ((minVal + maxVal) * 0.5)
    rg.configure(
      value: val, min: minVal, max: maxVal, step: stepVal, disabled: off, label: label, testId: testId)
    return true
  }
  return false
}
"#,
        );
    } else {
        swift.push_str(
            r#"@inline(__always) func isFormControlSceneKind(_ kind: UInt32) -> Bool { false }
@inline(__always) func makeMacFormControlView(_ id: UInt32, kind: UInt32, host: SessionView) -> NSView { SceneBoxView(nodeId: id, frame: .zero) }
@inline(__always) func matchesMacFormControlView(_ view: NSView, kind: UInt32) -> Bool { false }
@inline(__always) func isMacFormControlView(_ view: NSView) -> Bool { false }
@inline(__always) func macFormControlNodeId(_ view: NSView) -> UInt32? { nil }
@inline(__always) func macFocusTargetView(_ view: NSView) -> NSView { (view as? NSScrollView)?.documentView ?? view }
@inline(__always) func resetRecycledMacFormControl(_ view: NSView, newId: UInt32) {}
@inline(__always) func scriptMacSelectControl(_ view: NSView, _ value: String) -> Bool { false }
@inline(__always) func scriptMacToggleControl(_ view: NSView) -> Bool { false }
@inline(__always) func scriptMacRangeControl(_ view: NSView, _ value: String) -> Bool { false }
@inline(__always) func configureMacFormControlView(
  _ view: NSView, _ id: UInt32, _ node: ExactSceneNode, _ snapshot: Snapshot, _ host: SessionView,
  _ disabled: Bool, _ inert: Bool, _ testId: String?
) -> Bool { false }
"#,
        );
    }
}

fn emit_box_shadow_links(selected: &SelectedPlan, swift: &mut String) {
    if selected.box_shadow && selected.native_hints {
        swift.push_str(
            r#"@MainActor private func macBoxShadowHost(_ host: SessionView) -> MacBoxShadowHost {
  if let existing = host.boxShadowHostStorage as? MacBoxShadowHost { return existing }
  let created = MacBoxShadowHost()
  host.boxShadowHostStorage = created
  return created
}
@MainActor func applyAppBoxShadow(_ view: NSView, _ id: UInt32, _ snapshot: Snapshot, _ host: SessionView) {
  macBoxShadowHost(host).sync(view, id, snapshot, host)
}
@MainActor func retireAppBoxShadow(_ host: SessionView, _ id: UInt32) {
  (host.boxShadowHostStorage as? MacBoxShadowHost)?.retire(id)
}
@MainActor func isAppOuterShadowCarrier(_ host: SessionView, _ view: NSView) -> Bool {
  (host.boxShadowHostStorage as? MacBoxShadowHost)?.isShadowCarrier(view) ?? false
}
@MainActor func appOuterShadowCarriers(_ host: SessionView, _ id: UInt32) -> [NSView] {
  (host.boxShadowHostStorage as? MacBoxShadowHost)?.outerCarriers(for: id) ?? []
}
"#,
        );
    } else {
        swift.push_str(
            "@inline(__always) func applyAppBoxShadow(_ view: NSView, _ id: UInt32, _ snapshot: Snapshot, _ host: SessionView) {}\n\
             @inline(__always) func retireAppBoxShadow(_ host: SessionView, _ id: UInt32) {}\n\
             @inline(__always) func isAppOuterShadowCarrier(_ host: SessionView, _ view: NSView) -> Bool { false }\n\
             @inline(__always) func appOuterShadowCarriers(_ host: SessionView, _ id: UInt32) -> [NSView] { [] }\n",
        );
    }
}

fn emit_shortcut_and_context_menu_links(selected: &SelectedPlan, swift: &mut String) {
    let has_menu_host =
        selected.dialogs || selected.menus || selected.shortcuts || selected.context_menus;
    if has_menu_host && selected.native_hints {
        swift.push_str(
            r#"func dispatchAppMenuKeyEquivalent(_ host: SessionView, _ event: NSEvent) -> Bool {
  (host.menuHostStorage as? MacMenuHost)?.dispatchKeyEquivalent(event) ?? false
}
func dispatchAppShortcutSpec(_ host: SessionView, _ spec: String) -> Bool {
  guard let mh = host.menuHostStorage as? MacMenuHost, let chord = MacKeyChord.parse(spec),
    let nodes = mh.shortcutIndex[chord], let snapshot = host.snapshot
  else { return false }
  for id in nodes {
    guard let node = snapshot.node(id), !snapshot.inert(id), (node.flags & SceneFlag.disabled) == 0
    else { continue }
    if host.performAccessiblePress(id) { return true }
  }
  return false
}
func dispatchAppSettingsShortcut(_ host: SessionView) -> Bool {
  dispatchAppShortcutSpec(host, "Meta+,")
}
"#,
        );
    } else {
        swift.push_str(
            "@inline(__always) func dispatchAppMenuKeyEquivalent(_ host: SessionView, _ event: NSEvent) -> Bool { false }\n\
             @inline(__always) func dispatchAppShortcutSpec(_ host: SessionView, _ spec: String) -> Bool { false }\n\
             @inline(__always) func dispatchAppSettingsShortcut(_ host: SessionView) -> Bool { false }\n",
        );
    }

    if selected.shortcuts && selected.native_hints {
        swift.push_str(
            r#"func syncAppShortcuts(_ host: SessionView, _ snapshot: Snapshot, whole: Bool, revision: Revision, topologyChanged: Bool) {
  guard let mh = host.menuHostStorage as? MacMenuHost else { return }
  let touchedShortcuts =
    whole || topologyChanged
    || revision.removals.contains(where: { $0.table == SceneTable.shortcut.rawValue })
    || revision.nodes.contains(where: { snapshot.row($0.node, .shortcut) as ExactSceneShortcut? != nil })
  guard touchedShortcuts else { return }
  var items: [(nodeId: UInt32, chord: MacKeyChord, enabled: Bool)] = []
  for id in snapshot.all {
    guard (snapshot.row(id, .shortcut) as ExactSceneShortcut?) != nil,
      let node = snapshot.node(id)
    else { continue }
    let raw = stringBytes {
      exact_snapshot_side_text(snapshot.raw, SceneTable.shortcut.rawValue, UInt64(id), $0)
    }
    let enabled = !snapshot.inert(id) && (node.flags & SceneFlag.disabled) == 0
    for token in raw.split(whereSeparator: \.isWhitespace) {
      if let chord = MacKeyChord.parse(String(token)) {
        items.append((nodeId: id, chord: chord, enabled: enabled))
      }
    }
  }
  mh.rebuildShortcutIndex(items: items)
}
"#,
        );
    } else {
        swift.push_str(
            "@inline(__always) func syncAppShortcuts(_ host: SessionView, _ snapshot: Snapshot, whole: Bool, revision: Revision, topologyChanged: Bool) {}\n",
        );
    }

    if selected.context_menus && selected.native_hints {
        swift.push_str(
            r#"func snapshotContextMenuTarget(_ snapshot: Snapshot, _ id: UInt32) -> UInt32? {
  let row: ExactSceneContextMenu? = snapshot.row(id, .contextmenu)
  return row.map(\.target)
}
func collectAppContextMenuItems(
  _ snapshot: Snapshot, _ menuId: UInt32
) -> [(title: String, nodeId: UInt32, enabled: Bool, destructive: Bool, checked: Bool)] {
  var items: [(title: String, nodeId: UInt32, enabled: Bool, destructive: Bool, checked: Bool)] = []
  for sub in snapshot.subtree([menuId]) where sub != menuId {
    guard let sn = snapshot.node(sub) else { continue }
    let role = snapshot.role(sub)
    let part: ExactSceneDialogPart? = snapshot.row(sub, .dialogpart)
    if role == .separator {
      items.append((title: "-", nodeId: 0, enabled: false, destructive: false, checked: false))
      continue
    }
    let isMenuAction =
      part?.part == 4
      || role == .menuitem
      || role == .menuitemcheckbox
      || role == .menuitemradio
    guard isMenuAction else { continue }
    let label = snapshot.name(sub).isEmpty ? snapshot.text(sub) : snapshot.name(sub)
    let destructive = (part?.style ?? 0) == 2
    let enabled = (sn.flags & SceneFlag.disabled) == 0 && !snapshot.inert(sub)
    let authored: ExactSceneAuthored? = snapshot.row(sub, .authored)
    let checked = ((authored?.state ?? 0) & 1) != 0
    items.append((
      title: label.isEmpty ? "Action" : label, nodeId: sub, enabled: enabled,
      destructive: destructive, checked: checked))
  }
  return items
}
func showAppContextMenu(
  _ host: SessionView,
  items: [(title: String, nodeId: UInt32, enabled: Bool, destructive: Bool, checked: Bool)],
  at point: NSPoint
) {
  (host.menuHostStorage as? MacMenuHost)?.popUpContextMenu(items: items, at: point, in: host)
}
"#,
        );
    } else {
        swift.push_str(
            "@inline(__always) func snapshotContextMenuTarget(_ snapshot: Snapshot, _ id: UInt32) -> UInt32? { nil }\n\
             @inline(__always) func collectAppContextMenuItems(_ snapshot: Snapshot, _ menuId: UInt32) -> [(title: String, nodeId: UInt32, enabled: Bool, destructive: Bool, checked: Bool)] { [] }\n\
             @inline(__always) func showAppContextMenu(_ host: SessionView, items: [(title: String, nodeId: UInt32, enabled: Bool, destructive: Bool, checked: Bool)], at point: NSPoint) {}\n",
        );
    }
}

fn emit_multi_window_and_host_command_links(
    selected: &SelectedPlan,
    header: &mut String,
    swift: &mut String,
) {
    let has_registry =
        selected.nav_chrome || selected.material || selected.router || selected.multi_window;
    if has_registry {
        swift.push_str(
            r#"func registerAppWindow(_ app: ExactMacAppDelegate, _ win: ExactWindow, sessionId: UInt64 = 1) {
  let reg = (app.windowRegistryStorage as? MacWindowRegistry) ?? MacWindowRegistry()
  reg.appHandle = app.appHandle
  app.windowRegistryStorage = reg
  _ = reg.register(win, sessionId: sessionId)
}
func applyAppSchemeToRegistry(_ app: ExactMacAppDelegate, _ scheme: UInt8) -> Bool {
  guard let reg = app.windowRegistryStorage as? MacWindowRegistry else { return false }
  reg.applyAppSchemeToAllWindows(scheme)
  return true
}
func appLiveWindowCount(_ app: ExactMacAppDelegate?) -> Int {
  (app?.windowRegistryStorage as? MacWindowRegistry)?.liveCount ?? 1
}
"#,
        );
    } else {
        swift.push_str(
            "@inline(__always) func registerAppWindow(_ app: ExactMacAppDelegate, _ win: ExactWindow, sessionId: UInt64 = 1) {}\n\
             @inline(__always) func applyAppSchemeToRegistry(_ app: ExactMacAppDelegate, _ scheme: UInt8) -> Bool { false }\n\
             @inline(__always) func appLiveWindowCount(_ app: ExactMacAppDelegate?) -> Int { 1 }\n",
        );
    }

    if selected.multi_window && !selected.origin {
        swift.push_str(
            r#"func createMacExactApp(_ planData: Data) -> UnsafeMutableRawPointer? {
  planData.withUnsafeBytes { buf in
    exact_app_create(buf.bindMemory(to: UInt8.self).baseAddress, buf.count)
  }
}
func destroyMacExactApp(_ app: UnsafeMutableRawPointer) {
  exact_app_destroy(app)
}
func findAppWindowByTarget(_ app: UnsafeMutableRawPointer?, _ targetId: String) -> UInt64 {
  guard let app else { return 0 }
  let bytes = Array(targetId.utf8)
  return bytes.withUnsafeBufferPointer {
    exact_app_find_window_by_target(app, $0.baseAddress, $0.count)
  }
}
func openAuxiliaryAppWindow(
  _ app: ExactMacAppDelegate, url: String, title: String, size: NSSize,
  targetId: String?, reuse: Bool
) -> ExactWindow? {
  guard let reg = app.windowRegistryStorage as? MacWindowRegistry else { return nil }
  reg.appHandle = app.appHandle
  return reg.openAuxiliaryWindow(
    planData: app.planData, url: url, title: title, size: size, targetId: targetId, reuse: reuse)
}
private final class MacWindowWakeBox {
  weak var view: SessionView?
  init(_ view: SessionView) { self.view = view }
}
func createAppSessionInApp(
  _ host: SessionView, _ app: UnsafeMutableRawPointer, _ id: UInt64,
  _ primary: Bool, _ rooted: Bool, _ w: Float, _ h: Float, _ font: Float, _ url: String
) -> UnsafeMutableRawPointer? {
  let wakeBox = Unmanaged.passRetained(MacWindowWakeBox(host)).toOpaque()
  let wakeFn: @convention(c) (UnsafeMutableRawPointer?) -> Void = { ctx in
    guard let ctx else { return }
    let box = Unmanaged<MacWindowWakeBox>.fromOpaque(ctx).takeUnretainedValue()
    DispatchQueue.main.async { [weak box] in
      box?.view?.take()
    }
  }
  let wakeDrop: @convention(c) (UnsafeMutableRawPointer?) -> Void = { ctx in
    guard let ctx else { return }
    Unmanaged<MacWindowWakeBox>.fromOpaque(ctx).release()
  }
  let bytes = Array(url.utf8)
  return bytes.withUnsafeBufferPointer { buf in
    exact_session_create_styled_in_app(
      app, id, primary, rooted, w, h, font, measureStyledTextMac, appLinks(true),
      buf.baseAddress, buf.count, wakeBox, wakeFn, wakeDrop)
  }
}
func drainAppWindowIntents(_ host: SessionView) {
  guard let session = host.session else { return }
  while true {
    var urlPtr: UnsafePointer<UInt8>?
    var urlLen = 0
    var tgtPtr: UnsafePointer<UInt8>?
    var tgtLen = 0
    var flag = false
    var epoch: UInt64 = 0
    let kind = exact_session_take_window_intent(
      session, &urlPtr, &urlLen, &tgtPtr, &tgtLen, &flag, &epoch)
    if kind == 0 { break }
    if kind == 1 {
      let url = urlPtr.map { String(decoding: UnsafeBufferPointer(start: $0, count: urlLen), as: UTF8.self) } ?? "/"
      let target = tgtPtr.map { String(decoding: UnsafeBufferPointer(start: $0, count: tgtLen), as: UTF8.self) }
      if let appDel = NSApp.delegate as? ExactMacAppDelegate {
        _ = openAuxiliaryAppWindow(
          appDel, url: url, title: host.window?.title ?? "Exact",
          size: host.bounds.size.width > 100 ? host.bounds.size : NSSize(width: 680, height: 500),
          targetId: target?.isEmpty == true ? nil : target, reuse: flag)
      }
    } else if kind == 2 {
      if !host.isPrimaryWindow {
        host.window?.close()
      }
    }
  }
}
"#,
        );
    } else {
        swift.push_str(
            r#"@inline(__always) func createMacExactApp(_ planData: Data) -> UnsafeMutableRawPointer? { nil }
@inline(__always) func destroyMacExactApp(_ app: UnsafeMutableRawPointer) {}
@inline(__always) func findAppWindowByTarget(_ app: UnsafeMutableRawPointer?, _ targetId: String) -> UInt64 { 0 }
@inline(__always) func openAuxiliaryAppWindow(_ app: ExactMacAppDelegate, url: String, title: String, size: NSSize, targetId: String?, reuse: Bool) -> ExactWindow? { nil }
@inline(__always) func createAppSessionInApp(_ host: SessionView, _ app: UnsafeMutableRawPointer, _ id: UInt64, _ primary: Bool, _ rooted: Bool, _ w: Float, _ h: Float, _ font: Float, _ url: String) -> UnsafeMutableRawPointer? { nil }
@inline(__always) func drainAppWindowIntents(_ host: SessionView) {}
"#,
        );
    }

    if selected.host_commands && !selected.origin && !selected.no_std {
        let (take_sym, ack_sym) = if let Some(captured) = selected.captured {
            let prefix = captured.prefix();
            let t = format!("{prefix}take_host_commands");
            let a = format!("{prefix}acknowledge_host_commands");
            header.push_str(&format!(
                "uint32_t {t}(void *, void *, void (*)(void *, uint32_t, uint32_t));\n\
                 uint32_t {a}(void *, const ExactSceneAcknowledgement *, void *, void (*)(void *, uint32_t, uint32_t));\n"
            ));
            (t, a)
        } else {
            (
                "exact_session_take_host_commands".to_owned(),
                "exact_session_acknowledge_host_commands".to_owned(),
            )
        };
        swift.push_str(&format!(
            r#"func drainAppHostCommands(_ host: SessionView, _ session: UnsafeMutableRawPointer) {{
  var cmds: [(UInt32, UInt32)] = []
  _ = withUnsafeMutablePointer(to: &cmds) {{ buf in
    {take_sym}(session, buf) {{ ctx, kind, arg in
      ctx!.assumingMemoryBound(to: [(UInt32, UInt32)].self).pointee.append((kind, arg))
    }}
  }}
  if !cmds.isEmpty {{
    host.applyMacHostCommands(cmds)
  }}
}}
func acknowledgeAppHostCommands(_ host: SessionView, _ session: UnsafeMutableRawPointer, _ ack: inout ExactSceneAcknowledgement) {{
  var cmds: [(UInt32, UInt32)] = []
  _ = withUnsafeMutablePointer(to: &cmds) {{ buf in
    {ack_sym}(session, &ack, buf) {{ ctx, kind, arg in
      ctx!.assumingMemoryBound(to: [(UInt32, UInt32)].self).pointee.append((kind, arg))
    }}
  }}
  if !cmds.isEmpty {{
    host.applyMacHostCommands(cmds)
  }}
}}
"#
        ));
    } else {
        swift.push_str(
            "@inline(__always) func drainAppHostCommands(_ host: SessionView, _ session: UnsafeMutableRawPointer) {}\n\
             @inline(__always) func acknowledgeAppHostCommands(_ host: SessionView, _ session: UnsafeMutableRawPointer, _ ack: inout ExactSceneAcknowledgement) {}\n",
        );
    }
}
