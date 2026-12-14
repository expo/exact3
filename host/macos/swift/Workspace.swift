import AppKit

/// The scene owns pane widths. The split view projects the dividers over those exact frames,
/// leaving text editors and scrolling views attached to their original superviews during a drag.
@MainActor
final class MacWorkspace: NSObject, NSSplitViewDelegate {
  struct Options: Decodable {
    let panes: [String]
    let dividers: [String]
    let rows: String
    let unsavedIndicator: String?
    let documentField: String
    let documentTitle: String
  }

  let options: Options
  weak var host: SessionView?
  private let names: Set<String>
  private var bindings: [String: UInt32] = [:]
  private let split = MacDividers()
  private var table: MacDataTable?
  private let preferences: UserDefaults?
  private var layout: MacWorkspaceLayout
  private var lastWidths: [CGFloat] = []
  private var initialWidths: [String: CGFloat] = [:]
  var showingTable: Bool { layout.table }
  var tableWork: MacTableWork { table?.work ?? MacTableWork() }
  private var paneFrames: [NSRect] = []
  private var pendingResize: (index: Int, value: CGFloat)?
  private var projecting = false
  var waitingForReview = false

  init?(host: SessionView, preferences: UserDefaults? = .standard) {
    guard let json = Bundle.main.object(forInfoDictionaryKey: "ExactWorkspace") as? String,
      let options = try? JSONDecoder().decode(Options.self, from: Data(json.utf8))
    else { return nil }
    self.host = host
    self.preferences = host.isPrimaryWindow ? preferences : nil
    self.layout = MacWorkspaceLayout.load(from: preferences)
    self.options = options
    var names = Set(
      options.panes + options.dividers + [
        options.rows, options.documentTitle, options.documentField,
      ])
    if let name = options.unsavedIndicator { names.insert(name) }
    self.names = names
    super.init()
    split.isVertical = true
    split.dividerStyle = .thin
    split.setAccessibilityLabel("Workspace panes")
    for _ in options.panes {
      split.addArrangedSubview(NSView())
    }
    split.delegate = self
  }

  private func resolve(_ name: String, in host: SessionView) -> UInt32? {
    guard let id = bindings[name], host.testIds[id] == name else { return nil }
    return id
  }

  var hasEditor: Bool {
    guard let host, let id = resolve(options.documentField, in: host),
      let view = host.views[id]
    else { return false }
    return !view.isHiddenOrHasHiddenAncestor && host.snapshot?.inert(id) == false
  }

  func text(_ name: String) -> String? {
    guard let host, let snapshot = host.snapshot, let id = resolve(name, in: host),
      let node = snapshot.node(id), node.kind == SceneKind.field.rawValue,
      !snapshot.inert(id), let view = host.views[id], !view.isHiddenOrHasHiddenAncestor,
      !(view is NSSecureTextField)
    else { return nil }
    return snapshot.text(id)
  }

  func sync(
    _ snapshot: Snapshot, whole: Bool, changed: Set<UInt32>, removed: [UInt32],
    revision: Revision? = nil
  ) {
    guard let host else { return }
    if whole {
      bindings.removeAll(keepingCapacity: true)
      for (id, name) in host.testIds where names.contains(name) { bindings[name] = id }
    } else {
      for id in changed {
        if let name = host.testIds[id], names.contains(name) { bindings[name] = id }
      }
    }
    if let indicator = options.unsavedIndicator, let window = host.window {
      let dirty = resolve(indicator, in: host).flatMap { snapshot.node($0) } != nil
      if window.isDocumentEdited != dirty { window.isDocumentEdited = dirty }
    }
    let panes = options.panes.compactMap { resolve($0, in: host) }.compactMap { host.views[$0] }
    if panes.count == options.panes.count, let first = panes.first, let last = panes.last,
      first.window != nil, first.window === last.window
    {
      let frames = panes.map { host.convert($0.bounds, from: $0) }
      let area = frames.reduce(NSRect.null) { $0.union($1) }
      split.isHidden = area.isEmpty || appOpenDialogsCount(host) > 0
      if split.superview == nil { host.addSubview(split, positioned: .above, relativeTo: nil) }
      if paneFrames != frames && !split.dragging {
        projecting = true
        paneFrames = frames
        split.frame = area
        for (index, frame) in frames.enumerated() {
          let gutter = index == frames.count - 1 ? 0 : split.dividerThickness
          split.arrangedSubviews[index].frame = NSRect(
            x: frame.minX - area.minX, y: 0, width: max(0, frame.width - gutter),
            height: area.height)
        }
        projecting = false
      }
      if !split.dragging && !split.isHidden {
        fitPanes(in: host, total: host.bounds.width)
      }
    } else {
      split.isHidden = true
    }
    guard showingTable else { return }
    guard let root = resolve(options.rows, in: host), let scroll = host.views[root],
      let parent = scroll.superview
    else {
      table?.detach()
      return
    }
    if table == nil {
      table = MacDataTable(host: host, autosaveName: preferences == nil ? nil : options.rows)
    }
    table?.sync(
      scroll: scroll, parent: parent, snapshot: snapshot, root: root,
      force: whole, changed: changed, removed: removed, revision: revision)
  }

  private func fitPanes(in host: SessionView, total: CGFloat) {
    guard total > 0 else { return }
    let ranges = options.dividers.compactMap { resolve($0, in: host) }
      .compactMap { host.views[$0] as? SceneRangeView }
    guard ranges.count == options.dividers.count else { return }
    for range in ranges where range.bounds.width <= 1 && range.bounds.height <= 1 {
      // A binding-only slider has an intrinsic AppKit thumb wider than its authored box.
      if !range.isHidden { range.isHidden = true }
    }
    let current = ranges.map { CGFloat($0.slider.doubleValue) }
    if lastWidths.isEmpty {
      initialWidths = Dictionary(uniqueKeysWithValues: zip(options.dividers, current))
      for (index, name) in options.dividers.enumerated() where layout.widths[name] == nil {
        layout.widths[name] = current[index]
      }
    } else if current != lastWidths {
      // An authored slider or keyboard change also updates the preference.
      for (index, name) in options.dividers.enumerated() where current[index] != lastWidths[index] {
        layout.widths[name] = current[index]
      }
      layout.persist(to: preferences)
    }
    lastWidths = current
    let limits = ranges.map { CGFloat($0.slider.minValue)...CGFloat($0.slider.maxValue) }
    let fitted = layout.fitted(
      names: options.dividers, defaults: current, limits: limits, total: total)
    let changed = current.indices.filter {
      current[$0] != fitted[$0] && ranges[$0].slider.isEnabled
    }
    if let index = changed.first(where: { current[$0] > fitted[$0] }) ?? changed.first {
      scheduleResize(index, fitted[index])
    }
  }

  func keyView(_ id: UInt32) -> NSView? {
    if let scroll = host?.views[id] as? SceneTextAreaScroll { return scroll.textArea }
    guard showingTable, let table, table.container.window != nil, bindings[options.rows] == id
    else { return nil }
    return table.table
  }

  func focus(_ name: String) -> Bool {
    guard let host, let window = host.window, let id = resolve(name, in: host),
      let view = keyView(id) ?? host.views[id], !view.isHiddenOrHasHiddenAncestor,
      host.snapshot?.inert(id) == false, window.makeFirstResponder(view)
    else { return false }
    view.scrollToVisible(view.visibleRect)
    return true
  }

  func resetPanes() {
    guard let host else { return }
    layout.widths = initialWidths
    layout.persist(to: preferences)
    fitPanes(in: host, total: host.bounds.width)
  }

  func toggleTable() {
    guard let host, let snapshot = host.snapshot else { return }
    layout.table.toggle()
    layout.persist(to: preferences)
    if showingTable {
      sync(snapshot, whole: true, changed: [], removed: [])
      if let table, table.container.window != nil {
        host.window?.makeFirstResponder(table.table)
      }
    } else {
      table?.detach()
      table = nil
      host.window?.makeFirstResponder(host)
    }
    host.keyViewLoopDirty = true
  }

  func splitView(
    _ splitView: NSSplitView, constrainSplitPosition proposed: CGFloat, ofSubviewAt index: Int
  ) -> CGFloat {
    guard !projecting, paneFrames.indices.contains(index), options.dividers.indices.contains(index),
      let host, let id = resolve(options.dividers[index], in: host),
      let control = host.views[id] as? SceneRangeView, control.slider.isEnabled
    else { return proposed }
    let frame = paneFrames[index]
    let other = paneFrames.dropLast().reduce(CGFloat(0)) { $0 + $1.width } - frame.width
    let start = frame.minX - splitView.frame.minX
    let width = MacPaneResize.width(
      proposal: proposed - start + splitView.dividerThickness, total: splitView.bounds.width,
      other: other, min: control.slider.minValue, max: control.slider.maxValue)
    if split.dragging {
      layout.widths[options.dividers[index]] = width
      scheduleResize(index, width)
    }
    return start + width - splitView.dividerThickness
  }

  private func scheduleResize(_ index: Int, _ width: CGFloat) {
    // AppKit tracks the mouse in a nested run loop. Deliver at most one value per pass.
    if pendingResize == nil {
      RunLoop.main.perform(inModes: [.common]) { [weak self] in
        MainActor.assumeIsolated { self?.commitResize() }
      }
    }
    pendingResize = (index, width)
  }

  func commitResize() {
    guard let (index, value) = pendingResize, let host else { return }
    pendingResize = nil
    guard let id = resolve(options.dividers[index], in: host),
      let control = host.views[id] as? SceneRangeView, control.slider.isEnabled,
      control.slider.doubleValue != value
    else { return }
    if lastWidths.indices.contains(index) { lastWidths[index] = value }
    _ = control.setValueFromScript(String(Int(value)))
  }

  func finishResize() {
    layout.persist(to: preferences)
    commitResize()
    paneFrames = []
    if let snapshot = host?.snapshot { sync(snapshot, whole: false, changed: [], removed: []) }
  }
}

private final class MacDividers: NSSplitView {
  private(set) var dragging = false

  override func hitTest(_ point: NSPoint) -> NSView? {
    guard !isHidden, frame.contains(point), let superview else { return nil }
    let local = convert(point, from: superview)
    return arrangedSubviews.dropLast().contains { abs($0.frame.maxX - local.x) <= 3 } ? self : nil
  }

  override func mouseDown(with event: NSEvent) {
    dragging = true
    super.mouseDown(with: event)
    dragging = false
    (delegate as? MacWorkspace)?.finishResize()
  }
}

/// A vibrant header may be composited over a dark sidebar or a plain scroll background.
/// Resolve both surfaces using the view's current appearance on each AppKit draw.
private final class MacTableHeading: NSTableHeaderCell {
  override func draw(withFrame frame: NSRect, in controlView: NSView) {
    controlView.effectiveAppearance.performAsCurrentDrawingAppearance {
      NSColor.windowBackgroundColor.setFill()
      frame.fill()
      NSColor.separatorColor.setFill()
      NSRect(x: frame.maxX - 1, y: frame.minY, width: 1, height: frame.height).fill()
      NSRect(x: frame.minX, y: frame.maxY - 1, width: frame.width, height: 1).fill()
      let label = NSAttributedString(
        string: stringValue,
        attributes: [
          .foregroundColor: NSColor.labelColor,
          .font: NSFont.systemFont(ofSize: NSFont.smallSystemFontSize, weight: .medium),
        ])
      label.draw(at: NSPoint(x: frame.minX + 9, y: frame.midY - label.size().height / 2))
    }
  }
}

struct MacTableWork {
  var pageReads = 0
  var rowReads = 0
  var reloads = 0
  var patches = 0
  var selections = 0
}

/// Only the current page is projected. AppKit owns column geometry and keyboard selection.
/// The row action is always sent to its current scene identity.
@MainActor
private final class MacDataTable: NSObject, NSTableViewDataSource, NSTableViewDelegate {
  struct Row: Equatable {
    let id: UInt32
    let generation: UInt32
    let title: String
    let detail: String
    var selected: Bool
  }

  let container = NSScrollView()
  let table = NSTableView()
  private weak var host: SessionView?
  private weak var replaced: NSView?
  private(set) var work = MacTableWork()
  private var childLists: [UInt32: [UInt32]] = [:]
  private var indices: [UInt32: Int] = [:]
  private var selected = IndexSet()
  private var rows: [Row] = []
  private var applying = false

  init(host: SessionView, autosaveName: String?) {
    self.host = host
    super.init()
    for title in ["Title", "Details"] {
      let column = NSTableColumn(identifier: NSUserInterfaceItemIdentifier(title))
      column.headerCell = MacTableHeading(textCell: title)
      column.width = title == "Title" ? 148 : 112
      column.minWidth = 70
      column.resizingMask = [.autoresizingMask, .userResizingMask]
      table.addTableColumn(column)
    }
    table.style = .fullWidth
    table.rowSizeStyle = .medium
    table.columnAutoresizingStyle = .uniformColumnAutoresizingStyle
    table.autoresizingMask = [.width]
    table.allowsColumnReordering = true
    table.allowsColumnResizing = true
    table.usesAlternatingRowBackgroundColors = true
    table.allowsMultipleSelection = false
    table.dataSource = self
    table.delegate = self
    table.setAccessibilityLabel("Items")
    if let autosaveName {
      table.autosaveName = "ExactWorkspace.Columns." + autosaveName
      table.autosaveTableColumns = true
    }
    container.autohidesScrollers = true
    container.hasVerticalScroller = true
    container.hasHorizontalScroller = true
    container.documentView = table
  }

  func detach() {
    container.removeFromSuperview()
    replaced?.isHidden = false
    replaced = nil
    childLists.removeAll()
  }

  func sync(
    scroll: NSView, parent: NSView, snapshot: Snapshot, root: UInt32, force: Bool,
    changed: Set<UInt32>, removed: [UInt32], revision: Revision?
  ) {
    if replaced !== scroll || container.superview !== parent {
      detach()
      replaced = scroll
      parent.addSubview(container, positioned: .above, relativeTo: scroll)
      host?.keyViewLoopDirty = true
      table.setAccessibilityIdentifier(host?.testIds[root] ?? "")
      let name = snapshot.name(root)
      table.setAccessibilityLabel(name.isEmpty ? "Items" : name)
    }
    scroll.isHidden = true
    if container.frame != scroll.frame {
      container.frame = scroll.frame
      table.sizeToFit()
    }
    if force || childLists.isEmpty || removed.contains(where: { childLists[$0] != nil }) {
      rebuild(snapshot, root: root)
      return
    }
    guard let revision else { return }
    if revision.nodes.contains(where: { structureChanged($0, snapshot) }) {
      rebuild(snapshot, root: root)
      return
    }
    guard changed.contains(where: { childLists[$0] != nil }) else { return }
    patch(snapshot, revision)
  }

  private func visibleRow(_ node: ExactSceneNode) -> Bool {
    node.flags & SceneFlag.pressable != 0 && node.width > 0 && node.height > 0
  }

  private func structureChanged(_ node: ExactSceneNode, _ snapshot: Snapshot) -> Bool {
    let id = node.node
    guard let previous = childLists[id] else {
      let parent = snapshot.parent(id)
      return parent >= 0 && childLists[UInt32(parent)] != nil
    }
    if let index = indices[id] {
      if !visibleRow(node) || rows[index].generation != node.generation { return true }
    } else if visibleRow(node) {
      return true
    }
    return previous.count != Int(node.children_count)
      || (!previous.isEmpty && previous != snapshot.children(id))
  }

  private func isSelected(_ id: UInt32, _ snapshot: Snapshot) -> Bool {
    let authored: ExactSceneAuthored? = snapshot.row(id, .authored)
    return (authored?.state ?? 0) & macTableSelectionMask != 0
  }

  private func content(_ id: UInt32, _ generation: UInt32, _ snapshot: Snapshot) -> Row {
    work.rowReads += 1
    let parts = snapshot.subtree([id]).map { snapshot.text($0) }.filter { !$0.isEmpty }
    let name = snapshot.name(id)
    let title = name.isEmpty ? parts.first ?? "" : name
    return Row(
      id: id, generation: generation, title: title,
      detail: parts.filter { $0 != title }.joined(separator: "  "),
      selected: isSelected(id, snapshot))
  }

  private func rebuild(_ snapshot: Snapshot, root: UInt32) {
    work.pageReads += 1
    childLists.removeAll(keepingCapacity: true)
    indices.removeAll(keepingCapacity: true)
    selected.removeAll()
    var next: [Row] = []
    for id in snapshot.subtree([root]) {
      childLists[id] = snapshot.children(id)
      guard let node = snapshot.node(id), visibleRow(node) else { continue }
      let row = content(id, node.generation, snapshot)
      indices[id] = next.count
      if row.selected { selected.insert(next.count) }
      next.append(row)
    }
    guard next != rows else { return }
    applying = true
    defer { applying = false }
    rows = next
    work.reloads += 1
    table.reloadData()
    applySelection()
  }

  private func patch(_ snapshot: Snapshot, _ revision: Revision) {
    var contentIndices = IndexSet()
    var stateIndices = IndexSet()
    func markText(_ id: UInt32) {
      guard childLists[id] != nil else { return }
      var current = Int64(id)
      while current >= 0 && childLists[UInt32(current)] != nil {
        if let index = indices[UInt32(current)] { contentIndices.insert(index) }
        current = snapshot.parent(current)
      }
    }
    for row in revision.texts { markText(row.node) }
    for row in revision.labels { markText(row.node) }
    for row in revision.roles {
      if let index = indices[row.node] { stateIndices.insert(index) }
    }
    for removal in revision.removals {
      let id = UInt32(truncatingIfNeeded: removal.key)
      switch removal.table {
      case SceneTable.text.rawValue, SceneTable.label.rawValue: markText(id)
      case SceneTable.authored.rawValue:
        if let index = indices[id] { stateIndices.insert(index) }
      default: break
      }
    }
    let previous = selected.first
    for index in stateIndices {
      let active = isSelected(rows[index].id, snapshot)
      rows[index].selected = active
      if active { selected.insert(index) } else { selected.remove(index) }
    }
    var patches = IndexSet()
    for index in contentIndices {
      let old = rows[index]
      let new = content(old.id, old.generation, snapshot)
      if old != new {
        rows[index] = new
        patches.insert(index)
      }
    }
    guard previous != selected.first || !patches.isEmpty else { return }
    applying = true
    defer { applying = false }
    if !patches.isEmpty {
      work.patches += patches.count
      table.reloadData(
        forRowIndexes: patches, columnIndexes: IndexSet(integersIn: 0..<table.numberOfColumns))
    }
    if previous != selected.first { applySelection() }
  }

  private func applySelection() {
    work.selections += 1
    if let index = selected.first {
      table.selectRowIndexes(IndexSet(integer: index), byExtendingSelection: false)
      table.scrollRowToVisible(index)
    } else {
      table.deselectAll(nil)
    }
  }

  func numberOfRows(in tableView: NSTableView) -> Int { rows.count }

  func tableView(_ tableView: NSTableView, objectValueFor column: NSTableColumn?, row index: Int)
    -> Any?
  {
    guard rows.indices.contains(index) else { return nil }
    return column?.identifier.rawValue == "Title" ? rows[index].title : rows[index].detail
  }

  func tableView(_ tableView: NSTableView, shouldSelectRow index: Int) -> Bool {
    guard rows.indices.contains(index), let snapshot = host?.snapshot else { return false }
    let row = rows[index]
    if applying { return row.selected }
    return snapshot.acceptsTarget(row.id, generation: row.generation) && !snapshot.inert(row.id)
      && snapshot.node(row.id).map { $0.flags & SceneFlag.disabled == 0 } == true
  }

  func tableViewSelectionDidChange(_ notification: Notification) {
    let index = table.selectedRow
    guard !applying, tableView(table, shouldSelectRow: index) else { return }
    _ = host?.performAccessiblePress(rows[index].id)
  }
}
