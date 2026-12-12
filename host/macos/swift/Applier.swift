import AppKit
import QuartzCore

/// Cumulative device-pixel edge snapping (1/64 pt layout units snapped half-up to backing scale)
/// so adjacent boxes never hairline-gap on Retina or 1x displays (`LLP 1252` D1/D4).
struct PixelGrid {
  let scale: CGFloat
  func snap(_ value: CGFloat) -> CGFloat {
    guard scale > 0 else { return value }
    return floor(value * scale + 0.5) / scale
  }
  func snapRect(_ frame: CGRect, origin: CGPoint) -> CGRect {
    let x0 = snap(origin.x + frame.minX) - snap(origin.x)
    let y0 = snap(origin.y + frame.minY) - snap(origin.y)
    let x1 = snap(origin.x + frame.maxX) - snap(origin.x)
    let y1 = snap(origin.y + frame.maxY) - snap(origin.y)
    return CGRect(x: x0, y: y0, width: max(0, x1 - x0), height: max(0, y1 - y0))
  }
}

extension SessionView {
  func apply(_ revision: Revision) throws {
    let whole = revision.header.whole != 0
    let removed =
      revision.removals
      .filter { $0.table == SceneTable.node.rawValue }
      .map { UInt32(truncatingIfNeeded: $0.key) }

    CATransaction.begin()
    CATransaction.setDisableActions(true)
    defer { CATransaction.commit() }

    if snapshot == nil { snapshot = Snapshot() }
    guard let snapshot else { return }
    let recyclePlan = prepareAppRowRecycle(self, snapshot, revision, removed)
    // If a revision is about to remove/recycle the currently hovered node, deliver `hover-leave`
    // against the still-live pre-apply snapshot so app hover state never sticks (`Wave 5d Bug #6`).
    if let hov = hoveredNode, let session, let hNode = snapshot.node(hov),
      (hNode.flags & SceneFlag.nativeHover) != 0,
      (hNode.flags & SceneFlag.disabled) == 0, !snapshot.inert(hov)
    {
      let removedSet = Set(removed)
      let removedInWhole = whole && !revision.nodes.contains(where: { $0.node == hov })
      if removedSet.contains(hov) || appRowRecycleContainsOld(recyclePlan, hov) || removedInWhole {
        hoveredNode = nil
        let hTarget = ExactSceneTarget(
          revision: snapshot.header.revision, node: hov, generation: hNode.generation)
        _ = postAppNativeEvent(session, hTarget, 8, "", snapshot)
      }
    }
    var reorderedParents: [UInt32] = []
    if !whole {
      let children = revision.children
      for row in revision.nodes where row.children_count > 1 {
        let next = children.dropFirst(Int(row.children_offset)).prefix(Int(row.children_count))
        if !snapshot.children(row.node).elementsEqual(next) { reorderedParents.append(row.node) }
      }
    }
    try snapshot.apply(revision)
    refreshShownAuthority(session!, snapshot)

    if let session, macosHasTestIdentifiers {
      collectTestIdentifiers(session, &identifierCursor, &testIdSlots, &testIds)
    }

    var dirtyParentViews: [ObjectIdentifier: NSView] = [:]
    revisitAppScrollOrder(self, &dirtyParentViews)
    let detachedRecycled = detachAppRecycledViews(self, recyclePlan)
    if whole {
      keyListenerIds.removeAll(keepingCapacity: true)
      keyListenerSet.removeAll(keepingCapacity: true)
      for (id, view) in views where snapshot.node(id) == nil {
        if hoveredNode == id { hoveredNode = nil }
        if pendingFocusOutNode == id { pendingFocusOutNode = nil }
        retireAppBoxShadow(self, id)
        view.removeFromSuperview()
        views.removeValue(forKey: id)
      }
    } else {
      for id in removed {
        if hoveredNode == id { hoveredNode = nil }
        if pendingFocusOutNode == id { pendingFocusOutNode = nil }
        retireAppBoxShadow(self, id)
        if keyListenerSet.remove(id) != nil {
          keyListenerIds.removeAll { $0 == id }
        }
        if let view = views.removeValue(forKey: id) {
          view.removeFromSuperview()
        }
      }
    }
    adoptAppRecycledViews(self, detachedRecycled)

    let placementIds: [UInt32]
    let touched: Set<UInt32>
    if whole {
      touched = []
      placementIds = snapshot.all
    } else {
      var set = Set(revision.nodes.map(\.node))
      set.formUnion(revision.presented)
      set.formUnion(revision.raising)
      // Side-table removals (e.g. a field's `Text` row clearing to `""`, or `Paint`/`TextColour`/
      // `TextStyle`/`ClipRect`/`Effect` being removed) must reconfigure the owning node (`B4`).
      for r in revision.removals
      where r.table != SceneTable.node.rawValue && r.table != SceneTable.entry.rawValue {
        set.insert(UInt32(truncatingIfNeeded: r.key))
      }
      addGlyphTextTouched(&set, revision)
      addVectorTouched(&set, revision, snapshot)
      // Also touch enclosing button views when a descendant text node updates (e.g. unstyled
      // button title faces whose child text changed), and mark any enclosing scroll container
      // so `updateAppScrollExtent` refreshes `flippedDoc.frame.size` when descendants grow/shrink.
      var dirtyScrollIds = Set<UInt32>()
      for id in Array(set) {
        var at = snapshot.parent(id)
        var foundButton = false
        while at >= 0 {
          let aid = UInt32(at)
          if let pn = snapshot.node(aid) {
            if !foundButton && pn.kind == SceneKind.button.rawValue {
              set.insert(aid)
              foundButton = true
            }
            if pn.kind == SceneKind.scroll.rawValue || (pn.flags & SceneFlag.scrolls) != 0 {
              dirtyScrollIds.insert(aid)
            }
          }
          at = snapshot.parent(aid)
        }
      }
      // `O(changed)` incremental touched list — never scan `snapshot.all` (`LLP 1253.000` D1).
      touched = set
      // A paint change can add or remove a parent view. The first mounted
      // descendants move with it, even through several layout-only boxes.
      var placementSet = set
      placementSet.formUnion(dirtyScrollIds)
      var parents = Array(set)
      while let id = parents.popLast() {
        for child in snapshot.children(id) where placementSet.insert(child).inserted {
          if views[child] == nil { parents.append(child) }
        }
      }
      placementIds = Array(placementSet)
    }

    var focusTopologyChanged = whole || !removed.isEmpty
    var newlyMountedIds: [UInt32] = []
    let grid = PixelGrid(
      scale: window?.backingScaleFactor ?? NSScreen.main?.backingScaleFactor ?? 2)

    for id in whole ? placementIds : Array(touched) {
      guard let node = snapshot.node(id) else { continue }
      // A layout-only node can own keydown without mounting an AppKit view.
      let listensKey = (node.flags & SceneFlag.fieldKey) != 0
      if listensKey {
        if keyListenerSet.insert(id).inserted {
          keyListenerIds.append(id)
        }
      } else if keyListenerSet.remove(id) != nil {
        keyListenerIds.removeAll { $0 == id }
      }
      let tier = snapshot.tier(node)
      if tier == .nothing {
        if let old = views.removeValue(forKey: id) {
          retireAppBoxShadow(self, id)
          if let oldParent = old.superview {
            dirtyParentViews[ObjectIdentifier(oldParent)] = oldParent
          }
          old.removeFromSuperview()
          focusTopologyChanged = true
        }
        continue
      }
      let existed = views[id] != nil
      let prevZ = views[id]?.layer?.zPosition ?? 0
      let view = ensureView(for: id, node: node, focusChanged: &focusTopologyChanged)
      if !existed {
        newlyMountedIds.append(id)
      }
      configureView(view, id: id, node: node, snapshot: snapshot)
      applyMacTitle(view, snapshot, id)
      let nextZ = view.layer?.zPosition ?? 0
      if prevZ != nextZ, let parent = view.superview {
        dirtyParentViews[ObjectIdentifier(parent)] = parent
      }
    }

    // Mount and frame strictly `placementIds` (`O(changed)` on incremental revisions; `LLP 1253.000` D1).
    var placedCount = 0
    for id in placementIds {
      guard let view = views[id], snapshot.node(id) != nil else { continue }
      placedCount += 1
      if macosHasDialogs && isExternallyHostedAppDialog(self, id) {
        updateAppScrollExtent(view, snapshot.scrollExtent(id))
        continue
      }
      let (targetParent, frame, absOrigin) = placement(id, in: snapshot)
      let snapped = grid.snapRect(frame, origin: absOrigin)
      var attachedOrMoved = false
      if view.superview !== targetParent {
        if let oldParent = view.superview {
          dirtyParentViews[ObjectIdentifier(oldParent)] = oldParent
        }
        targetParent.addSubview(view)
        dirtyParentViews[ObjectIdentifier(targetParent)] = targetParent
        focusTopologyChanged = true
        attachedOrMoved = true
      }
      if view.frame != snapped {
        view.frame = snapped
        attachedOrMoved = true
      }
      if let box = view as? SceneBoxView, attachedOrMoved || whole || touched.contains(id) {
        applyAppBoxShadow(box, id, snapshot, self)
      }
      updateAppScrollExtent(view, snapshot.scrollExtent(id))
    }
    lastApplyPlacementCount = placedCount

    // Keyed siblings can trade places without changing their frames, superview or z-index.
    for id in reorderedParents {
      let parent =
        views[id].map { macScrollDocumentContainer($0) ?? $0 } ?? placement(id, in: snapshot).0
      dirtyParentViews[ObjectIdentifier(parent)] = parent
      focusTopologyChanged = true
    }

    // Preserve z-order / document sibling order: whole revisions reorder all parents; incremental
    // revisions reorder strictly `dirtyParentViews` (`LLP 1253.000` D1).
    if whole {
      lastApplyReorderParentCount = reorderSubviews(in: snapshot, onlyParents: nil)
    } else {
      lastApplyReorderParentCount = reorderSubviews(in: snapshot, onlyParents: dirtyParentViews)
    }
    if macosHasRouter {
      syncEntryVisibility(in: snapshot)
    }
    if macosHasDialogs {
      syncAppDialogs(self, snapshot)
    }
    syncAppMenuCommands(
      self, snapshot, revision, whole: whole, changed: touched, removed: removed,
      reordered: !reorderedParents.isEmpty)
    if macosHasNavChrome {
      syncAppToolbarChrome(
        self, snapshot, revision, whole: whole, changed: touched, removed: removed,
        reordered: !reorderedParents.isEmpty)
    }
    if macosHasSceneAdmission {
      applyAppColourScopes(
        self, snapshot, revision, whole: whole, changed: touched, removed: removed)
    }
    syncMacTabs(self, snapshot, placementIds)
    syncMacWorkspace(self, snapshot, whole, touched, removed, revision)
    drainMacWorldCommands(self)

    // Honor `autofocus` (`SceneFlag.autofocus`, `LLP 1258.001` D3) on freshly mounted eligible
    // nodes without stealing focus from an already-focused descendant on later revisions.
    for id in newlyMountedIds {
      guard let node = snapshot.node(id),
        (node.flags & SceneFlag.autofocus) != 0,
        (node.flags & SceneFlag.disabled) == 0,
        !snapshot.inert(id)
      else { continue }
      focusMacNodeById(id, notifyEngine: true)
      break
    }

    if focusTopologyChanged {
      keyViewLoopDirty = true
    }

    if macosHasSceneAdmission {
      let title = snapshotDocumentTitle(snapshot)
      if !title.isEmpty, let window, window.title != title {
        window.title = title
      }
    }
  }

  private func ensureView(
    for id: UInt32, node: ExactSceneNode, focusChanged: inout Bool
  ) -> NSView {
    if isImageSceneKind(node.kind) {
      if let existing = views[id], isMacImageView(existing) { return existing }
      if let old = views.removeValue(forKey: id) {
        old.removeFromSuperview()
        focusChanged = true
      }
      let created = makeMacImageView(id)
      views[id] = created
      createdViewCount += 1
      focusChanged = true
      return created
    }
    if isSvgSceneKind(node.kind) {
      if let existing = views[id], isMacVectorView(existing) { return existing }
      if let old = views.removeValue(forKey: id) {
        old.removeFromSuperview()
        focusChanged = true
      }
      let created = makeMacVectorView(id)
      views[id] = created
      createdViewCount += 1
      focusChanged = true
      return created
    }
    if let reader = macReaderView(node.kind, views[id]) {
      if views[id] !== reader {
        views[id]?.removeFromSuperview()
        views[id] = reader
        createdViewCount += 1
        focusChanged = true
      }
      return reader
    }
    if isVideoSceneKind(node.kind) {
      if let existing = views[id], isMacVideoView(existing) { return existing }
      if let old = views.removeValue(forKey: id) {
        old.removeFromSuperview()
        focusChanged = true
      }
      let created = makeMacVideoView(id)
      views[id] = created
      createdViewCount += 1
      focusChanged = true
      return created
    }
    if isWorldSceneKind(node.kind) {
      if let existing = views[id], isMacWorldView(existing) { return existing }
      if let old = views.removeValue(forKey: id) {
        old.removeFromSuperview()
        focusChanged = true
      }
      let created = makeMacWorldView()
      views[id] = created
      createdViewCount += 1
      focusChanged = true
      return created
    }
    if isFormControlSceneKind(node.kind) {
      if let existing = views[id], matchesMacFormControlView(existing, kind: node.kind) {
        return existing
      }
      if let old = views.removeValue(forKey: id) {
        old.removeFromSuperview()
        focusChanged = true
      }
      let created = makeMacFormControlView(id, kind: node.kind, host: self)
      views[id] = created
      createdViewCount += 1
      focusChanged = true
      return created
    }
    let kind = SceneKind(rawValue: node.kind) ?? .box
    let wantedType: NSView.Type
    switch kind {
    case .text:
      let isInteractiveText = (node.flags & SceneFlag.pressable) != 0
      if isInteractiveText {
        if let existing = views[id], existing is SceneLinkTextView { return existing }
        if let old = views.removeValue(forKey: id) {
          old.removeFromSuperview()
          focusChanged = true
        }
        let created = SceneLinkTextView(nodeId: id, frame: .zero)
        views[id] = created
        createdViewCount += 1
        focusChanged = true
        return created
      }
      let wantGlyph = snapshot.map { hasGlyphLinesRow($0, id) } ?? false
      if let existing = views[id] {
        if wantGlyph && isMacGlyphTextView(existing) { return existing }
        if !wantGlyph && existing is SceneTextView { return existing }
      }
      if let old = views.removeValue(forKey: id) {
        old.removeFromSuperview()
        focusChanged = true
      }
      let created = wantGlyph ? makeMacGlyphTextView() : SceneTextView(frame: .zero)
      views[id] = created
      createdViewCount += 1
      focusChanged = true
      return created
    case .field:
      let multiline = (node.flags & SceneFlag.fieldMultiline) != 0
      let secure = !multiline && (snapshot.flatMap { snapshotFieldHints($0, id)?.secure } ?? 0) != 0
      if let existing = views[id],
        matchesMacFieldView(existing, multiline: multiline, secure: secure)
      {
        return existing
      }
      if let old = views.removeValue(forKey: id) {
        old.removeFromSuperview()
        focusChanged = true
      }
      let created = makeMacFieldView(id, multiline: multiline, secure: secure, host: self)
      views[id] = created
      createdViewCount += 1
      focusChanged = true
      return created
    case .scroll:
      if let existing = views[id], isMacScrollView(existing) { return existing }
      if let old = views.removeValue(forKey: id) {
        old.removeFromSuperview()
        focusChanged = true
      }
      let created = makeMacScrollView(id, host: self)
      views[id] = created
      createdViewCount += 1
      focusChanged = true
      return created
    case .progress:
      wantedType = SceneProgressView.self
    case .pressable, .button:
      wantedType = SceneControlView.self
    default:
      wantedType =
        (node.flags & SceneFlag.pressable != 0) ? SceneControlView.self : SceneBoxView.self
    }

    if let existing = views[id], type(of: existing) == wantedType {
      return existing
    }
    if let old = views.removeValue(forKey: id) {
      old.removeFromSuperview()
      focusChanged = true
    }
    let created: NSView
    switch kind {
    case .text:
      created = SceneTextView(frame: .zero)
    case .field:
      created = SceneBoxView(nodeId: id, frame: .zero)
    case .scroll:
      created = makeMacScrollView(id, host: self)
    case .progress:
      created = SceneProgressView(nodeId: id, frame: .zero)
    case .pressable, .button:
      created = SceneControlView(nodeId: id, frame: .zero)
    default:
      created =
        (node.flags & SceneFlag.pressable != 0)
        ? SceneControlView(nodeId: id, frame: .zero)
        : SceneBoxView(nodeId: id, frame: .zero)
    }
    views[id] = created
    createdViewCount += 1
    focusChanged = true
    return created
  }

  private func configureView(
    _ view: NSView, id: UInt32, node: ExactSceneNode, snapshot: Snapshot
  ) {
    let disabled = (node.flags & SceneFlag.disabled) != 0
    let inert = snapshot.inert(id)
    let axHidden = snapshot.isAccessibilityHidden(id)
    let pressable = (node.flags & SceneFlag.pressable) != 0
    let focusable = (node.flags & SceneFlag.focusable) != 0

    var opacity: CGFloat = 1
    var pointerNone = false
    if macosHasVisualEffects, let effect = snapshotEffectRow(snapshot, id) {
      opacity = CGFloat(effect.opacity)
      pointerNone = effect.interactive == 0
    }
    if view.alphaValue != opacity { view.alphaValue = opacity }

    // Apply z-index (`PaintOrder.rank`) onto every materialized view layer (`apps/apple-appearance`).
    if let po: ExactScenePaintOrder = snapshot.row(id, .paintorder) {
      let z = CGFloat(po.rank)
      if view.layer?.zPosition != z { view.layer?.zPosition = z }
    } else if view.layer?.zPosition != 0 {
      view.layer?.zPosition = 0
    }

    if configureMacGlyphTextView(view, id, snapshot, self, testIds[id]) {
      return
    }

    if configureMacImageView(view, id, node, snapshot, self, testIds[id]) {
      return
    }

    if configureMacVectorView(view, id, snapshot, self, testIds[id]) {
      return
    }

    if configureMacReader(view, id, node, snapshot, self, testIds[id]) {
      return
    }

    if configureMacVideoView(view, id, snapshot, testIds[id]) {
      return
    }

    if configureMacWorldView(view, id, snapshot, self, testIds[id]) {
      return
    }

    if configureMacFieldView(view, id, node, snapshot, self, disabled, inert, testIds[id]) {
      return
    }

    if configureMacFormControlView(view, id, node, snapshot, self, disabled, inert, testIds[id]) {
      return
    }

    if let linkText = view as? SceneLinkTextView {
      let fontSize = CGFloat(snapshot.font(id) ?? Float(NSFont.systemFontSize))
      let ts: ExactSceneTextStyle? = snapshot.row(id, .textstyle)
      let headingRow: ExactSceneHeading? = snapshot.row(id, .heading)
      let weight = ts?.weight ?? headingRow?.weight ?? 0
      let clampInfo =
        ts.map(snapshotTextStyleExtra)
        ?? MacTextStyleExtra(
          clamp: 0, overflow: 0, decoration: 0, numeric: 0, spacing: 0, lineHeightSet: 0,
          lineHeight: 0, slant: 0, whitespace: 0, family: 0)
      let fontSizePt = headingRow.map { CGFloat($0.size) } ?? fontSize
      let font =
        resolveMacCustomFont(
          self, clampInfo.family, fontSizePt, weight, clampInfo.slant)
        ?? resolveMacFont(
          size: fontSizePt, weight: weight, slant: clampInfo.slant, numeric: clampInfo.numeric,
          family: clampInfo.family)
      let ink: ExactSceneTextColour? = snapshot.row(id, .textcolour)
      let alignRaw = ts?.alignment ?? 0
      let alignment: NSTextAlignment = alignRaw == 0 ? .natural : textAlignment(alignRaw - 1)
      let lh: CGFloat? = clampInfo.lineHeightSet != 0 ? CGFloat(clampInfo.lineHeight) : nil
      let paint: ExactScenePaint? = snapshot.row(id, .paint)
      let effectiveClamp = macWhitespaceIsNowrap(clampInfo.whitespace) ? 1 : Int(clampInfo.clamp)
      let defaultLinkLight: UInt32 = 0x0066_CCFF
      let defaultLinkDark: UInt32 = 0x409C_FFFF
      linkText.textView.axHidden = true
      linkText.textView.configure(
        text: snapshot.text(id), font: font,
        lightInk: ink?.light ?? defaultLinkLight, darkInk: ink?.dark ?? defaultLinkDark,
        hasInk: true, alignment: alignment, decoration: clampInfo.decoration,
        spacing: clampInfo.spacing, lineHeight: lh, clamp: effectiveClamp,
        ellipsis: clampInfo.overflow == 1, whitespace: clampInfo.whitespace, paint: paint)
      linkText.paint = nil
      linkText.hasAuthoredPaint = false
      linkText.pointerEventsNone = pointerNone
      linkText.isDisabled = disabled || inert
      linkText.isPressable = pressable
      linkText.isFocusableNode = focusable || pressable
      linkText.listensHover = (node.flags & SceneFlag.nativeHover) != 0
      linkText.listensKey = (node.flags & SceneFlag.fieldKey) != 0
      if let slop: ExactSceneSlop = snapshot.row(id, .slop) {
        linkText.hitSlop = NSEdgeInsets(
          top: CGFloat(slop.top), left: CGFloat(slop.left),
          bottom: CGFloat(slop.bottom), right: CGFloat(slop.right))
      } else {
        linkText.hitSlop = NSEdgeInsets()
      }
      linkText.applyClip(snapshot.row(id, .cliprect))
      let role = mapAppKitRole(snapshot.role(id), pressable: true)
      let name = snapshot.name(id).isEmpty ? snapshot.text(id) : snapshot.name(id)
      linkText.syncAccessibility(
        role: role, label: name, identifier: testIds[id] ?? "", enabled: !disabled && !inert,
        hidden: axHidden)
      linkText.onPress = { [weak self] in
        _ = self?.performAccessiblePress(id)
      }
      return
    }

    if let textView = view as? SceneTextView {
      let fontSize = CGFloat(snapshot.font(id) ?? Float(NSFont.systemFontSize))
      let ts: ExactSceneTextStyle? = snapshot.row(id, .textstyle)
      let headingRow: ExactSceneHeading? = snapshot.row(id, .heading)
      let weight = ts?.weight ?? headingRow?.weight ?? 0
      let clampInfo =
        ts.map(snapshotTextStyleExtra)
        ?? MacTextStyleExtra(
          clamp: 0, overflow: 0, decoration: 0, numeric: 0, spacing: 0, lineHeightSet: 0,
          lineHeight: 0, slant: 0, whitespace: 0, family: 0)
      let fontSizePt = headingRow.map { CGFloat($0.size) } ?? fontSize
      let font =
        resolveMacCustomFont(
          self, clampInfo.family, fontSizePt, weight, clampInfo.slant)
        ?? resolveMacFont(
          size: fontSizePt, weight: weight, slant: clampInfo.slant, numeric: clampInfo.numeric,
          family: clampInfo.family)
      let ink: ExactSceneTextColour? = snapshot.row(id, .textcolour)
      let alignRaw = ts?.alignment ?? 0
      let alignment: NSTextAlignment = alignRaw == 0 ? .natural : textAlignment(alignRaw - 1)
      let lh: CGFloat? = clampInfo.lineHeightSet != 0 ? CGFloat(clampInfo.lineHeight) : nil
      let paint: ExactScenePaint? = snapshot.row(id, .paint)
      let effectiveClamp = macWhitespaceIsNowrap(clampInfo.whitespace) ? 1 : Int(clampInfo.clamp)
      let rawText = snapshot.text(id)
      // When a multi-run `<text>` paragraph stays on Tier 1 (no `GlyphLines` row), `snapshot.text(id)`
      // is empty because the run strings live on descendant child `text` nodes. Synthesize the
      // joined child text so Tier-1 multi-run paragraphs never render blank (`Wave 5a B4`).
      let resolvedText: String = {
        if !rawText.isEmpty { return rawText }
        let kids = snapshot.children(id)
        guard !kids.isEmpty else { return "" }
        return snapshot.subtree(kids).map { snapshot.text($0) }.filter { !$0.isEmpty }.joined()
      }()
      let isInsideLink: Bool = {
        var at = snapshot.parent(id)
        while at >= 0 {
          if snapshot.role(UInt32(at)) == .link { return true }
          at = snapshot.parent(UInt32(at))
        }
        return false
      }()
      let defaultLinkLight: UInt32 = 0x0066_CCFF
      let defaultLinkDark: UInt32 = 0x409C_FFFF
      textView.axHidden = axHidden
      textView.configure(
        text: resolvedText, font: font,
        lightInk: ink?.light ?? (isInsideLink ? defaultLinkLight : 0),
        darkInk: ink?.dark ?? (isInsideLink ? defaultLinkDark : 0),
        hasInk: ink != nil || isInsideLink,
        alignment: alignment, decoration: clampInfo.decoration, spacing: clampInfo.spacing,
        lineHeight: lh, clamp: effectiveClamp, ellipsis: clampInfo.overflow == 1,
        whitespace: clampInfo.whitespace, paint: paint)
      textView.setAccessibilityIdentifier(testIds[id] ?? "")
      return
    }

    if configureMacScrollView(view, id, snapshot, self, testIds[id]) {
      return
    }

    if let box = view as? SceneBoxView {
      let paint: ExactScenePaint? = snapshot.row(id, .paint)
      box.paint = paint
      box.hasAuthoredPaint = paint != nil
      box.pointerEventsNone = pointerNone
      box.isDisabled = disabled || inert
      box.isPressable = pressable
      box.isFocusableNode = focusable || pressable
      box.listensHover = (node.flags & SceneFlag.nativeHover) != 0
      box.listensKey = (node.flags & SceneFlag.fieldKey) != 0
      // When an authored control is disabled and sets no explicit opacity row, dim slightly to
      // match macOS native disabled affordance (`B11`).
      if disabled && opacity == 1 && (pressable || node.kind == SceneKind.button.rawValue) {
        view.alphaValue = 0.45
      }
      if let slop: ExactSceneSlop = snapshot.row(id, .slop) {
        box.hitSlop = NSEdgeInsets(
          top: CGFloat(slop.top), left: CGFloat(slop.left),
          bottom: CGFloat(slop.bottom), right: CGFloat(slop.right))
      } else {
        box.hitSlop = NSEdgeInsets()
      }
      box.applyClip(snapshot.row(id, .cliprect))
      box.needsDisplay = true

      // Hide closed `<dialog>` subtrees until opened by `MacDialogHost`.
      if macosHasDialogs && isClosedAppDialog(self, id, snapshot) {
        box.isHidden = true
      }

      if macosHasMaterial {
        applyAppMaterialOnBox(box, id, snapshot)
      }
      applyAppBoxShadow(box, id, snapshot, self)

      let role = mapAppKitRole(snapshot.role(id), pressable: pressable)
      let name = snapshot.name(id)
      let tid = testIds[id] ?? ""
      box.syncAccessibility(
        role: role, label: name, identifier: tid, enabled: !disabled && !inert, hidden: axHidden)

      if let progress = box as? SceneProgressView {
        let authored: ExactSceneAuthored? = snapshot.row(id, .authored)
        // `SceneState.valued` is bit 5 (`1 << 5`) in `scene/tables/scene.json`.
        let determinate = ((authored?.state ?? 0) & (1 << 5)) != 0
        let fraction = Double(authored?.value ?? 0) / 1_000_000.0
        progress.configureProgress(determinate: determinate, fraction: fraction)
      }

      if let control = box as? SceneControlView {
        syncMacChoice(control, snapshot)
        control.onPress = { [weak self] in
          _ = self?.performAccessiblePress(id)
        }
        // Native `button`s (`SceneKind.button`, where `LayoutKind::Button` leaves child `text`
        // frames at zero width/height because the platform button draws the title directly) render
        // a native macOS button face directly on `SceneControlView` (`Wave 1 B12`, `Wave 4c B2`).
        let isNativeButton = node.kind == SceneKind.button.rawValue
        let hasRenderedChild = snapshot.children(id).contains { cid in
          guard let cn = snapshot.node(cid) else { return false }
          return snapshot.tier(cn) != .nothing && cn.width > 0.5 && cn.height > 0.5
        }
        if isNativeButton && !hasRenderedChild {
          let ids = snapshot.subtree([id])
          let title = ids.map { snapshot.text($0) }.filter { !$0.isEmpty }.joined(separator: " ")
          let size = CGFloat(
            ids.compactMap { snapshot.font($0) }.first ?? Float(NSFont.systemFontSize))
          let ts: ExactSceneTextStyle? = ids.compactMap { snapshot.row($0, .textstyle) }.first
          let ink: ExactSceneTextColour? = ids.compactMap { snapshot.row($0, .textcolour) }.first
          let font = resolveMacFont(
            size: size, weight: ts?.weight ?? 0, slant: 0, numeric: 0, family: 0)
          control.applyNativeButtonTitle(
            title: title, font: font, lightInk: ink?.light ?? 0, darkInk: ink?.dark ?? 0,
            hasInk: ink != nil, drawBezel: paint == nil)
        } else {
          control.clearNativeButtonTitle()
        }
      }
    }
  }

  private func placement(_ id: UInt32, in snapshot: Snapshot) -> (NSView, CGRect, CGPoint) {
    guard let node = snapshot.node(id) else { return (self, .zero, .zero) }
    var frame = node.frame
    var absOrigin = CGPoint(x: frame.minX, y: frame.minY)
    var at = snapshot.parent(id)
    var parent: NSView?
    while at >= 0 {
      let pid = UInt32(at)
      if parent == nil, let pv = views[pid] {
        parent = macScrollDocumentContainer(pv) ?? pv
      } else if parent == nil, let pn = snapshot.node(pid) {
        frame.origin.x += CGFloat(pn.x)
        frame.origin.y += CGFloat(pn.y)
      }
      if let pn = snapshot.node(pid) {
        absOrigin.x += CGFloat(pn.x)
        absOrigin.y += CGFloat(pn.y)
      }
      at = snapshot.parent(pid)
    }
    return (parent ?? self, frame, absOrigin)
  }

  @discardableResult
  private func reorderSubviews(
    in snapshot: Snapshot, onlyParents: [ObjectIdentifier: NSView]?
  ) -> Int {
    var byParent: [ObjectIdentifier: (NSView, [(UInt32, NSView)])] = [:]
    if let onlyParents {
      byParent = onlyParents.compactMapValues { parent in
        let ordered = orderedDirectChildren(of: parent, in: snapshot)
        return ordered.isEmpty ? nil : (parent, ordered)
      }
    } else {
      for id in snapshot.all {
        guard let view = views[id], let parent = view.superview else { continue }
        byParent[ObjectIdentifier(parent), default: (parent, [])].1.append((id, view))
      }
    }
    var reordered = 0
    // Reorder in place via `sortSubviews` instead of `parent.subviews = desired` so AppKit never
    // resigns `firstResponder` on an active text field during sibling reorder (`Exact2 Trap 23`).
    // Keep non-scene backdrop views (such as `MacMaterialView`) behind all scene children, place
    // each node's outer `box-shadow` carriers immediately behind that node, and sort scene
    // siblings stably by `(zPosition, documentOrder)` so AppKit visual compositing,
    // `cacheDisplay` snapshots, and `hitTest` honor CSS `z-index` (`Wave 4a B1`, `Wave 4b B3`).
    for (_, (parent, rawDesired)) in byParent {
      let orderedNodes: [(UInt32, NSView)]
      if rawDesired.count > 1 && rawDesired.contains(where: { ($0.1.layer?.zPosition ?? 0) != 0 }) {
        orderedNodes = rawDesired.enumerated().sorted { a, b in
          let za = a.element.1.layer?.zPosition ?? 0
          let zb = b.element.1.layer?.zPosition ?? 0
          return za == zb ? a.offset < b.offset : za < zb
        }.map(\.element)
      } else {
        orderedNodes = rawDesired
      }
      var desired: [NSView] = []
      desired.reserveCapacity(orderedNodes.count)
      for (nid, v) in orderedNodes {
        for carrier in appOuterShadowCarriers(self, nid) where carrier.superview === parent {
          desired.append(carrier)
        }
        desired.append(v)
      }
      let existingBackdrop = parent.subviews.filter { isAppBackdropSubview($0) }
      let fullDesired = existingBackdrop + desired
      if parent.subviews.elementsEqual(fullDesired, by: ===) { continue }
      if deferAppScrollOrder(parent, fullDesired) { continue }
      reordered += 1
      Self.sortMacSubviews(parent, fullDesired)
    }
    return reordered
  }

  static func sortMacSubviews(_ parent: NSView, _ fullDesired: [NSView]) {
    var rank: [ObjectIdentifier: Int] = [:]
    rank.reserveCapacity(fullDesired.count)
    for (i, v) in fullDesired.enumerated() { rank[ObjectIdentifier(v)] = i }
    final class RankBox {
      let rank: [ObjectIdentifier: Int]
      init(_ r: [ObjectIdentifier: Int]) { rank = r }
    }
    let box = RankBox(rank)
    let ctx = Unmanaged.passUnretained(box).toOpaque()
    parent.sortSubviews(
      { a, b, raw in
        guard let raw else { return .orderedSame }
        let table = Unmanaged<RankBox>.fromOpaque(raw).takeUnretainedValue().rank
        let ra = table[ObjectIdentifier(a)] ?? Int.max
        let rb = table[ObjectIdentifier(b)] ?? Int.max
        if ra < rb { return .orderedAscending }
        if ra > rb { return .orderedDescending }
        return .orderedSame
      }, context: ctx)
  }

  /// Collect direct mounted scene children of `parent` in deterministic document preorder
  /// without walking `snapshot.all` (`LLP 1253.000` D1).
  private func orderedDirectChildren(of parent: NSView, in snapshot: Snapshot) -> [(UInt32, NSView)]
  {
    if let owner = (parent as? SceneBoxView)?.nodeId ?? macScrollDocumentNode(parent) {
      var out: [(UInt32, NSView)] = []
      func collect(_ pid: UInt32) {
        for cid in snapshot.children(pid) {
          if let v = views[cid], v.superview === parent {
            out.append((cid, v))
          } else if views[cid] == nil {
            collect(cid)
          }
        }
      }
      collect(owner)
      return out
    }
    return snapshot.all.compactMap { id in
      guard let v = views[id], v.superview === parent else { return nil }
      return (id, v)
    }
  }

  func refreshAllAppearances() {
    refreshAppearances(in: views.keys)
  }

  func refreshAppearances<IDs: Sequence>(in ids: IDs) where IDs.Element == UInt32 {
    guard let snapshot else { return }
    let ap = window?.appearance ?? appearance
    for id in ids {
      guard let view = views[id] else { continue }
      if let linkText = view as? SceneLinkTextView, let node = snapshot.node(id) {
        configureView(linkText, id: id, node: node, snapshot: snapshot)
        linkText.textView.needsDisplay = true
        linkText.needsDisplay = true
      } else if let box = view as? SceneBoxView {
        box.needsDisplay = true
        applyAppBoxShadow(box, id, snapshot, self)
        refreshAppMaterialAppearance(box, ap)
      } else if let textView = view as? SceneTextView {
        let fontSize = CGFloat(snapshot.font(id) ?? Float(NSFont.systemFontSize))
        let ts: ExactSceneTextStyle? = snapshot.row(id, .textstyle)
        let headingRow: ExactSceneHeading? = snapshot.row(id, .heading)
        let clampInfo =
          ts.map(snapshotTextStyleExtra)
          ?? MacTextStyleExtra(
            clamp: 0, overflow: 0, decoration: 0, numeric: 0, spacing: 0, lineHeightSet: 0,
            lineHeight: 0, slant: 0, whitespace: 0, family: 0)
        let fontSizePt = headingRow.map { CGFloat($0.size) } ?? fontSize
        let font =
          resolveMacCustomFont(
            self, clampInfo.family, fontSizePt, ts?.weight ?? headingRow?.weight ?? 0,
            clampInfo.slant)
          ?? resolveMacFont(
            size: fontSizePt,
            weight: ts?.weight ?? headingRow?.weight ?? 0,
            slant: clampInfo.slant, numeric: clampInfo.numeric, family: clampInfo.family)
        textView.refreshAppearance(
          font: font, decoration: clampInfo.decoration, spacing: clampInfo.spacing)
      } else if let node = snapshot.node(id) {
        configureView(view, id: id, node: node, snapshot: snapshot)
        view.needsDisplay = true
      }
    }
  }
}

private func mapAppKitRole(_ role: SceneRole, pressable: Bool) -> NSAccessibility.Role {
  switch role {
  case .button: return .button
  case .heading: return .staticText
  case .text: return .staticText
  case .textbox: return .textField
  case .list: return .list
  case .listitem: return .row
  case .checkbox: return .checkBox
  case .radio: return .radioButton
  case .link: return .link
  case .main, .region, .group: return .group
  default: return pressable ? .button : .group
  }
}
