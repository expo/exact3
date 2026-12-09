import UIKit

extension SessionView {
  func apply(_ revision: Revision) throws {
    #if NAVIGATION && BACK_GUARDS
      defer { finishGuardedPops() }
    #endif
    #if IMAGES && DEVELOPMENT
      let imageStart = CACurrentMediaTime()
      configuredImages = []
      defer {
        imageBatch = [
          "configured": configuredImages,
          "milliseconds": (CACurrentMediaTime() - imageStart) * 1000,
          "requests": imageLoader.requests,
        ]
      }
    #endif
    #if APPEARANCE
      CATransaction.begin()
      CATransaction.setDisableActions(true)
      defer { CATransaction.commit() }
    #endif
    #if NOTES && DEVELOPMENT && !RESIDENT
      let previous = try beginWork()
      defer {
        if snapshot?.header.revision == revision.header.revision { endWork(previous, revision) }
      }
    #endif
    #if DEVELOPMENT
      revisionWork = [:]
    #endif
    guard let snapshot = snapshot else { return }
    #if NAVIGATION
      guard revision.entries.allSatisfy({ ScenePresentation(rawValue: $0.presentation) != nil })
      else {
        throw NSError(
          domain: "unknown scene entry presentation; update the platform adapter", code: 1)
      }
    #else
      guard revision.entries.isEmpty else {
        throw NSError(
          domain: "entry rows need the router adapter; select navigation at build", code: 1)
      }
    #endif
    let whole = revision.header.whole != 0
    #if ACCESSIBILITY_HIDDEN
      let (projectHidden, projectUnmountedHidden) = hiddenProjection(snapshot, revision)
    #endif
    guard
      revision.nodes.allSatisfy({
        SceneKind(rawValue: $0.kind) != nil
          && Int($0.children_offset) + Int($0.children_count) <= revision.children.count
      })
    else {
      throw NSError(domain: "invalid node or child range; republish valid scene records", code: 1)
    }
    var (geometry, replaced, generations, reordered, movedChildren, viewlessReordered) = (
      [UInt32](), [UInt32](), [UInt32](), [UInt32](), [UInt32](), [UInt32]()
    )
    var (oldChildren, gates) = ([UInt32: [UInt32]](), Set<UInt32>())
    #if COLOUR_SCOPES
      let appliesScopes = needsColourScopes(revision)
      var reparented: [UInt32]? = appliesScopes ? [] : nil
      #if DEVELOPMENT
        if appliesScopes {
          scopeTraversals = [0, 0, snapshot.all.count]
          worked("scope-attempt", 0)
        }
      #endif
    #endif
    #if STATUS_ANNOUNCEMENTS
      var statusMoves: [UInt32] = []
    #endif
    #if AUTHORED_INERT && RESIDENT && !CANVAS
      var inertRoots: [UInt32]? = authoredInert == true && !whole ? [] : nil
    #elseif AUTHORED_INERT
      var inertRoots: [UInt32]? = whole ? nil : []
    #elseif STATUS_ANNOUNCEMENTS
      let inertRoots: [UInt32]? = nil
    #endif
    for n in revision.nodes {
      let (old, children) = (
        snapshot.node(n.node),
        Array(revision.children[Int(n.children_offset)..<Int(n.children_offset + n.children_count)])
      )
      #if AUTHORED_INERT
        if inertRoots != nil && ((old?.flags ?? 0) ^ n.flags) & SceneFlag.authoredInert != 0 {
          inertRoots?.append(n.node)
        }
      #endif
      #if HOVER
        let shapeFlags = SceneFlag.pressable | SceneFlag.scrolls | SceneFlag.nativeHover
      #else
        let shapeFlags = SceneFlag.pressable | SceneFlag.scrolls
      #endif
      let shape =
        old == nil || old!.tier != n.tier || old!.kind != n.kind || old!.generation != n.generation
        || ((old!.flags ^ n.flags) & shapeFlags) != 0
      if shape || old!.frame != n.frame { geometry.append(n.node) }
      if old == nil || old!.flags != n.flags || old!.kind != n.kind
        || old!.generation != n.generation
      {
        gates.insert(n.node)
      }
      if shape { replaced.append(n.node) }
      if let old, old.generation != n.generation { generations.append(n.node) }
      for child in children where snapshot.parent(child) != Int64(n.node) {
        geometry.append(child)
        movedChildren.append(child)
        #if STATUS_ANNOUNCEMENTS
          statusMoves.append(child)
        #endif
        #if COLOUR_SCOPES
          reparented?.append(child)
        #endif
      }
      let oldKids = snapshot.children(n.node)
      if oldKids != children {
        if views[n.node] != nil {
          oldChildren[n.node] = oldKids
        } else {
          viewlessReordered.append(n.node)
        }
        reordered += oldKids + children
      }
    }
    let newRoots = Array(revision.children.prefix(Int(revision.header.roots)))
    let movedRoots = newRoots.filter { snapshot.parent($0) >= 0 }
    geometry += movedRoots
    #if CANVAS_DEVELOPMENT
      let oldRoots = snapshot.all.filter {
        canvasRootVisits += 1
        return snapshot.parent($0) < 0
      }
    #else
      let oldRoots = mountedRoots
    #endif
    let rootsChanged = oldRoots != newRoots
    #if NAVIGATION
      let removedEntries = Set(
        revision.removals.filter { $0.table == SceneTable.entry.rawValue }.map(\.key))
      #if BACK_GUARDS
        #if RESIDENT
          let navChanged =
            whole || !removedEntries.isEmpty
            || (usesBackGuards
              ? changesNavigation(revision.entries, from: snapshot) : !revision.entries.isEmpty)
        #else
          let navChanged =
            whole || !removedEntries.isEmpty || changesNavigation(revision.entries, from: snapshot)
        #endif
        let entryChanges = navChanged ? revision.entries : UnsafeBufferPointer(start: nil, count: 0)
      #else
        let entryChanges = revision.entries
        let navChanged = whole || !entryChanges.isEmpty || !removedEntries.isEmpty
      #endif
      let oldEntries = navChanged ? snapshot.entries : []
      let changedVisits = Set(entryChanges.map(\.visit)).union(removedEntries)
      let outlets = Set(
        entryChanges.map(\.outlet)
          + oldEntries.filter { changedVisits.contains($0.visit) }.map(\.outlet))
      #if NATIVE_HINTS
        let (oldStack, newStack) = (
          oldEntries.first { $0.presented_stack != 0 }?.presented_stack,
          entryChanges.first { $0.presented_stack != 0 }?.presented_stack
        )
        let switchesTab = !whole && oldStack != nil && newStack != nil && oldStack != newStack
        let relevantEntries = oldEntries.filter {
          oldStack == nil || $0.presented_stack != 0 || changedVisits.contains($0.visit)
        }
      #else
        let (switchesTab, relevantEntries) = (false, oldEntries)
      #endif
      let entryRoots = relevantEntries.filter {
        outlets.contains($0.outlet) || removedEntries.contains($0.visit)
      }.map(\.node)
      let entryNodes = Set(relevantEntries.map(\.node) + entryChanges.map(\.node))
      let coveredEntries = Set(entryNodes.filter { snapshot.inert($0) })
      var containers =
        switchesTab
        ? Set<Int64>()
        : Set(
          (entryRoots + entryChanges.map(\.node)).filter { $0 != 0 }.compactMap { placement($0)?.0 }
            .map { $0 === self ? -1 : Int64($0.tag) })
      #if ROUTED_PAINT
        let fillChanges =
          revision.paints.compactMap { p -> UInt32? in
            let old: ExactScenePaint? = snapshot.row(p.node, .paint)
            return old?.background_light == p.background_light
              && old?.background_dark == p.background_dark ? nil : p.node
          }
          + revision.removals.filter { $0.table == SceneTable.paint.rawValue }.map {
            UInt32(truncatingIfNeeded: $0.key)
          }
      #endif
    #else
      var containers = Set<Int64>()
      let (entryNodes, navChanged) = (Set<UInt32>(), false)
    #endif
    let removed = revision.removals.filter { $0.table == SceneTable.node.rawValue }.map {
      UInt32(truncatingIfNeeded: $0.key)
    }
    let recycle = prepareRowRecycle(snapshot, revision, removed)
    if rootsChanged { containers.insert(-1) }
    #if SCROLL || NOTES
      func scrollAncestor(_ id: UInt32) -> UInt32? {
        var at = snapshot.parent(id)
        while at >= 0 {
          if views[UInt32(at)] is UIScrollView { return UInt32(at) }
          at = snapshot.parent(at)
        }
        return nil
      }
      var scrolls = Set(
        (geometry + removed).compactMap {
          seeded("misses-removed-scroll-ancestor")
            ? (placement($0)?.0 as? UIScrollView).map { UInt32($0.tag) } : scrollAncestor($0)
        })
    #endif
    #if SCROLL && VIEWPORT && NAV_CHROME
      let insetBarChanges =
        revision.chrome.compactMap {
          ((chrome($0.node)?.bar ?? 2) == 2) != ($0.bar == 2) ? $0.node : nil
        }
        + revision.removals.compactMap {
          $0.table == SceneTable.chrome.rawValue ? UInt32(truncatingIfNeeded: $0.key) : nil
        }
    #endif
    #if STATUS_ANNOUNCEMENTS
      let postStatus = statusProjection(
        snapshot, revision, moved: statusMoves + movedRoots,
        entries: navChanged ? Array(entryNodes) : [],
        inert: inertRoots ?? [])
    #endif
    if seeded("accepts-wrong-base") && revision.header.whole == 0 {
      _ = exact_snapshot_seed_base(snapshot.raw, revision.raw)
    } else {
      #if DEVELOPMENT && COLOUR_SCOPES
        if appliesScopes {
          try snapshot.applyMeasuring(revision, &scopeTraversals)
        } else {
          try snapshot.apply(revision)
        }
      #else
        try snapshot.apply(revision)
      #endif
    }
    mountedRoots = newRoots
    entryByNode.removeAll(keepingCapacity: true)
    for entry in snapshot.entries where entry.node != 0 { entryByNode[entry.node] = entry }
    #if NAVIGATION && BACK_GUARDS
      retainDepartingLayers(removedEntries, replacing: whole ? oldEntries : [], with: snapshot)
      defer { departingLayers.removeAll() }
    #endif
    #if APPEARANCE
      for id in revision.raising
      where (views[id] != nil) != (snapshot.node(id).map(snapshot.tier) == .view)
        && !seeded("keeps-raised-tier")
      {
        replaced.append(id)
        geometry.append(id)
      }
    #endif
    let recycled = detachRecycledViews(recycle)
    generations.forEach { remove($0) }
    if whole { for id in objectIDs where snapshot.node(id) == nil { remove(id) } }
    if !seeded("ignores-removal") { removed.forEach { remove($0) } }
    adoptRecycledViews(recycled)
    #if NAVIGATION
      if navChanged { try presentEntries() }
      #if BACK_GUARDS && RESIDENT
        if usesBackGuards { applyBackGuards(revision.entries) }
      #elseif BACK_GUARDS
        applyBackGuards(revision.entries)
      #endif
    #endif
    #if (CAPTURED_SHOWN && (HREFS || ALERTS || FIELD_KEYS || HOVER)) || CANVAS_FIELD_EVENTS
      if let session { snapshot.publishNativeInputs(session) }
    #endif
    var touched = Set(revision.nodes.map(\.node))
    touched.formUnion(revision.presented)
    addVectorTouched(&touched, revision, snapshot)
    addGlyphTextTouched(&touched, revision)
    #if APPEARANCE
      if whole { paintOrderNodes.removeAll(keepingCapacity: true) }
      for s in revision.stacking { paintOrderNodes.insert(s.node) }
      let droppedStack = revision.removals.compactMap {
        $0.table == SceneTable.paintorder.rawValue ? UInt32(truncatingIfNeeded: $0.key) : nil
      }
      droppedStack.forEach { paintOrderNodes.remove($0) }
      removed.forEach { paintOrderNodes.remove($0) }
      reordered += revision.stacking.map(\.node) + droppedStack
    #endif
    for r in revision.removals
    where r.table != SceneTable.node.rawValue && r.table != SceneTable.entry.rawValue {
      touched.insert(UInt32(truncatingIfNeeded: r.key))
    }
    var ancestors = Set<UInt32>()
    for id in Array(touched) {
      var at = snapshot.parent(id)
      while at >= 0 && ancestors.insert(UInt32(at)).inserted {
        let aid = UInt32(at)
        if !touched.contains(aid), let v = views[aid] {
          let role = snapshot.role(aid)
          #if BUTTON
            if v is UIButton { touched.insert(aid) }
          #endif
          if role != .none && role != .list && role != .listitem,
            v.accessibilityLabel != snapshot.name(aid)
          {
            touched.insert(aid)
          }
        }
        at = snapshot.parent(at)
      }
    }
    #if REPORTS
      resetRenewedViews(touched)
    #endif
    #if COLOUR_SCOPES
      var created: [UInt32] = []
      for id in touched {
        let previous = appliesScopes ? views[id] : nil
        update(id, skipAccess: gates.contains(id))
        if appliesScopes, let view = views[id], view !== previous { created.append(id) }
      }
    #else
      for id in touched { update(id, skipAccess: gates.contains(id)) }
    #endif
    #if NAVIGATION && NATIVE_HINTS && DEVELOPMENT
      if seeded("tab-visits-all") { for id in snapshot.all { update(id) } }
    #endif
    #if NAVIGATION
      var activeEntries = navChanged ? snapshot.entries : []
      #if NATIVE_HINTS
        if activeEntries.contains(where: { $0.presented_stack != 0 }) {
          activeEntries.removeAll { $0.presented_stack == 0 }
        }
      #endif
      let entryGeometry =
        navChanged
        ? entryRoots + activeEntries.filter { outlets.contains($0.outlet) || whole }.map(\.node)
        : []
      geometry += entryGeometry
      let entryScope = switchesTab ? [] : entryGeometry
    #else
      let entryScope: [UInt32] = []
    #endif
    let frames = whole || seeded("remounts-all") ? snapshot.all : snapshot.subtree(geometry)
    if !whole {
      containers.formUnion(
        (replaced + reordered + entryScope).compactMap { placement($0)?.0 }.map {
          $0 === self ? -1 : Int64($0.tag)
        })
    }
    var (ordered, tailOrdered) = (whole ? frames : [UInt32](), [UInt32]())
    let skipOrder = seeded("skips-order")
    if !whole && !containers.isEmpty {
      var (dirtyDirect, stacked) = ([UInt32: Set<UInt32>](), Set<Int64>())
      if !skipOrder {
        for id in replaced + movedChildren + viewlessReordered {
          var (cur, at) = (id, snapshot.parent(id))
          while at >= 0 {
            if views[UInt32(at)] != nil {
              if containers.contains(at) { dirtyDirect[UInt32(at), default: []].insert(cur) }
              break
            }
            (cur, at) = (UInt32(at), snapshot.parent(at))
          }
        }
        for id in paintOrderNodes {
          var at = snapshot.parent(id)
          while at >= 0 && views[UInt32(at)] == nil { at = snapshot.parent(at) }
          stacked.insert(at >= 0 ? at : -1)
        }
      }
      func expand(_ roots: [UInt32], into out: inout [UInt32]) {
        var pending = Array(roots.reversed())
        while let id = pending.popLast() {
          out.append(id)
          if views[id] == nil { pending.append(contentsOf: snapshot.children(id).reversed()) }
        }
      }
      for c in containers {
        guard c >= 0 else {
          expand(Array(revision.children.prefix(Int(revision.header.roots))), into: &ordered)
          continue
        }
        let (cid, kids) = (UInt32(c), snapshot.children(UInt32(c)))
        if !skipOrder && !stacked.contains(c), let old = oldChildren[cid], !kids.isEmpty {
          let dirty = dirtyDirect[cid] ?? []
          let pos = Dictionary(
            uniqueKeysWithValues: old.enumerated().map { ($0.element, $0.offset) })
          var (k, last, m, next) = (0, -1, kids.count, old.count)
          while k < kids.count && !dirty.contains(kids[k]), let p = pos[kids[k]], p > last {
            (k, last) = (k + 1, p)
          }
          if k == kids.count { continue }
          while m > 0 && !dirty.contains(kids[m - 1]), let p = pos[kids[m - 1]], p < next {
            (m, next) = (m - 1, p)
          }
          if k > 0 && kids.count - k <= m {
            expand(Array(kids[k...]), into: &tailOrdered)
            continue
          }
          if m < kids.count {
            expand(Array(kids[0..<m]), into: &ordered)
            continue
          }
        }
        expand(kids, into: &ordered)
      }
    }
    let (frameSet, orderSet, tailSet) = (Set(frames), Set(ordered), Set(tailOrdered))
    var (lastView, lastLayer) = ([ObjectIdentifier: UIView](), [ObjectIdentifier: CALayer]())
    for id in mountOrder(ordered + tailOrdered + frames)
    where frameSet.contains(id) || orderSet.contains(id) || tailSet.contains(id) {
      if seeded("skips-descendants") && !touched.contains(id) { continue }
      #if SCROLL || NOTES
        if views[id] is UIScrollView { scrolls.insert(id) }
        if let scroll = views[id]?.superview as? UIScrollView { scrolls.insert(UInt32(scroll.tag)) }
      #endif
      #if NAVIGATION && NATIVE_HINTS
        if !whole && (orderSet.contains(id) || tailSet.contains(id))
          && !seeded("skips-sibling-outlet-order"),
          let outlet = navigation[id]?.view, let parent = outlet.superview
        {
          worked("ordered", id)
          parent.bringSubviewToFront(outlet)
        }
      #endif
      let mountedTarget = mount(
        id, ordering: orderSet.contains(id), tail: tailSet.contains(id),
        framing: frameSet.contains(id), skipOrder: skipOrder, lastView: &lastView,
        lastLayer: &lastLayer)
      #if ACCESSIBILITY_HIDDEN
        worked("hidden-visit", id)
        projectHidden(id, nil)
      #endif
      #if SCROLL || NOTES
        if let scroll = mountedTarget as? UIScrollView {
          scrolls.insert(UInt32(scroll.tag))
        } else if let scroll = scrollAncestor(id) {
          scrolls.insert(scroll)
        }
      #endif
    }
    #if SCROLL || NOTES
      for id in scrolls { (views[id] as? UIScrollView).map(refresh) }
    #endif
    var gateSubtrees = snapshot.subtree(movedChildren)
    #if NAVIGATION
      if navChanged {
        gateSubtrees += snapshot.subtree(
          entryNodes.filter {
            snapshot.node($0) != nil && coveredEntries.contains($0) != snapshot.inert($0)
          })
      }
    #endif
    #if ACCESSIBILITY_HIDDEN
      if !whole { projectUnmountedHidden() }
      gates.formUnion(gateSubtrees)
    #else
      gates.formUnion(
        gateSubtrees.filter { views[$0]?.accessibilityElementsHidden != snapshot.inert($0) })
    #endif
    #if AUTHORED_INERT
      let (inertNodes, effectiveInert, inputInert) = inertGateProjection(snapshot, inertRoots)
      if !inertNodes.isEmpty && !seeded("misses-inert-gates") { gates.formUnion(inertNodes) }
    #else
      let (inertNodes, effectiveInert, inputInert) = ([UInt32](), snapshot.inert, snapshot.inert)
    #endif
    if whole || seeded("remounts-all") { gates = Set(snapshot.all) }
    #if NAVIGATION
      if seeded("misses-entry-gates") && navChanged && !whole { gates = [] }
    #endif
    if !seeded("keeps-failure") {
      failure?.removeFromSuperview()
      failure = nil
    }
    #if NAVIGATION
      if !navigation.isEmpty {
        let navContainer =
          !containers.isEmpty
          && navigation.values.contains {
            guard let p = $0.view.superview else { return true }
            return containers.contains(p === self ? -1 : Int64(p.tag))
          }
        #if ROUTED_PAINT
          let changed = Set(
            geometry + removed + reordered + (seeded("root-paint-stale") ? [] : fillChanges))
          let affected =
            changed.isEmpty
            ? outlets
            : outlets.union(
              navigationAncestors.compactMap { $0.value.isDisjoint(with: changed) ? nil : $0.key })
          if navChanged || navContainer || !affected.isEmpty {
            if whole {
              navigationAncestors.removeAll()
            } else {
              affected.forEach { navigationAncestors[$0] = nil }
            }
            layoutEntries()
          }
        #else
          if navChanged || navContainer { layoutEntries() }
        #endif
      }
    #endif
    for id in gates {
      guard let view = views[id], let n = snapshot.node(id) else { continue }
      worked("gates", id)
      let enabled = !inputInert(id) && n.flags & SceneFlag.disabled == 0
      #if FIELD_CHANGE && (CAPTURED_SHOWN || CANVAS_FIELD_EVENTS)
        if !enabled { cancelFieldChange(id) }
      #endif
      #if HOVER && !VISUAL_STYLE
        let interactive = enabled && acceptsPointerInput(view, n)
        if view.isUserInteractionEnabled != interactive {
          view.isUserInteractionEnabled = interactive
        }
      #elseif !HOVER
        let interactive = enabled && (!isNonInteractiveTextView(view) || seeded("touching-labels"))
        if view.isUserInteractionEnabled != interactive {
          view.isUserInteractionEnabled = interactive
        }
      #endif
      if let control = view as? UIControl, control.isEnabled != enabled {
        control.isEnabled = enabled
      }
      #if FIELD && !HOVER
        if view is UITextField {
          let fieldOn = enabled && n.flags & SceneFlag.editable != 0
          if view.isUserInteractionEnabled != fieldOn { view.isUserInteractionEnabled = fieldOn }
        }
      #endif
      #if BUTTON
        if seeded("button-keeps-enabled-face"), let c = view as? UIButton { c.isEnabled = true }
      #endif
      let inertValue = effectiveInert(id)
      #if ACCESSIBILITY_HIDDEN
        projectHidden(id, effectiveInert)
      #else
        if inertValue || accessCustom.contains(id) { view.accessibilityElementsHidden = inertValue }
      #endif
      syncAccess(view, id, n, snapshot, inert: inertValue)
      vectorAccessibilitySeed(view)
    }
    #if VIEWPORT
      let cover = viewportCover
      #if SCROLL && NAV_CHROME
        applyScrollInsets(cover: cover, barChanges: insetBarChanges)
      #elseif SCROLL
        applyScrollInsets(cover: cover, barChanges: [])
      #endif
    #endif
    #if NAV_CHROME
      let coverage =
        whole
        ? Set(views.keys)
        : Set(
          replaced + revision.covered.map(\.node)
            + revision.removals.filter { $0.table == SceneTable.covered.rawValue }.map {
              UInt32(truncatingIfNeeded: $0.key)
            })
      let chromeChanged =
        navChanged || !replaced.isEmpty || !revision.chrome.isEmpty
        || revision.removals.contains { $0.table == SceneTable.chrome.rawValue }
      applyNavigationChrome(changed: chromeChanged, coverage: coverage)
    #endif
    #if VIEWPORT
      fitViewport(cover: cover)
    #endif
    applyNativeAppearances(touched, gates)
    updateDocumentTitle(
      whole: whole, rootsChanged: rootsChanged, reordered: reordered, revision: revision)
    #if COLOUR_SCOPES
      if let reparented {
        presentColourScopes(
          revision, mounted: created + replaced + reparented + movedRoots + entryScope)
      }
    #endif
    announceModal()
    #if ALERTS
      dialogues.refresh(replaced: Set(generations))
    #endif
    #if STATUS_ANNOUNCEMENTS
      postStatus(inertNodes)
    #endif
    #if ROUTED_PAINT && OBSERVATION && DEVELOPMENT && !RESIDENT
      observePaintCommit()
    #endif
    syncReorderScene()
  }
  func accessibleContent(_ root: UInt32?, forAutomation: Bool = false) -> [Any] {
    #if ACCESSIBILITY
      return accessibleTree(root, forAutomation: forAutomation)
    #else
      return baseAccessibility(root, forAutomation: forAutomation)
    #endif
  }
  func refresh(_ scroll: UIScrollView) {
    guard !seeded("keeps-scroll-extent"), let snapshot = snapshot else { return }
    if !seeded("stops-scroll-at-view") {
      let size = snapshot.scrollExtent(UInt32(scroll.tag))
      if scroll.contentSize != size { scroll.contentSize = size }
      return
    }
    func extent(_ ids: [UInt32], _ at: CGPoint) -> CGSize {
      ids.compactMap(snapshot.node).reduce(.zero) { size, n in
        let f = n.frame.offsetBy(dx: at.x, dy: at.y)
        let inner =
          n.flags & SceneFlag.scrolls != 0 || views[n.node] != nil
          ? .zero : extent(snapshot.children(n.node), f.origin)
        return CGSize(
          width: max(size.width, f.maxX, inner.width),
          height: max(size.height, f.maxY, inner.height))
      }
    }
    scroll.contentSize = extent(snapshot.children(UInt32(scroll.tag)), .zero)
  }
  func remove(_ id: UInt32) {
    #if IMAGES
      if views[id] is SceneImageView && seeded("image-retired-view") { return }
      #if !(NAVIGATION && BACK_GUARDS)
        (views[id] as? SceneImageView)?.cancelImage()
      #endif
      pendingImageSizes.removeValue(forKey: id)
    #endif
    #if FIELD
      if seeded("field-keeps-destroyed"), let field = views[id] as? UITextField {
        addSubview(field)
        field.becomeFirstResponder()
        return
      }
      #if ALERTS
        adoptedPromptFields.remove(id)
      #endif
      if let field = views[id] as? UITextField { retireField(id, field) }
    #endif
    #if ACCESSIBILITY
      accessObjects.removeValue(forKey: id)
      presentedStates.removeValue(forKey: id)
    #endif
    accessCustom.remove(id)
    if let view = views[id] {
      containerAccess.remove(ObjectIdentifier(view))
      detachGestureBridge(id)
      worked("removed", id)
    }
    #if SCROLL && VIEWPORT
      scrollInsets.remove(id)
    #endif
    #if NAVIGATION && BACK_GUARDS
      if let view = views.removeValue(forKey: id) { retireNavigationView(id, view) }
      #if APPEARANCE
        if let layer = layers.removeValue(forKey: id) {
          paintCache.removeValue(forKey: ObjectIdentifier(layer))
          if !keepsDepartingAttachment(layer) { poolRemovedLayer(layer) }
        }
      #endif
    #else
      if let view = views.removeValue(forKey: id), !poolRemovedView(id, view) {
        view.removeFromSuperview()
      }
      #if APPEARANCE
        if let layer = layers.removeValue(forKey: id) {
          paintCache.removeValue(forKey: ObjectIdentifier(layer))
          poolRemovedLayer(layer)
        }
      #endif
    #endif
  }
  func platformFont(_ id: UInt32) -> UIFont {
    let body = bodyFont ?? .preferredFont(forTextStyle: .body, compatibleWith: traitCollection)
    bodyFont = body
    if let heading = headingFont(id) { return styledFont(id, heading) }
    let size = snapshot?.font(id) ?? Float(body.pointSize)
    return styledFont(id, size == Float(body.pointSize) ? body : body.withSize(CGFloat(size)))
  }
  private func syncAccess(
    _ view: UIView, _ id: UInt32, _ n: ExactSceneNode, _ s: Snapshot, inert: Bool? = nil
  ) {
    let (role, disabled) = (
      s.role(id), n.flags & SceneFlag.disabled != 0 && !seeded("drops-disabled-trait")
    )
    let hasLabel = exact_snapshot_row(s.raw, SceneTable.label.rawValue, UInt64(id)) != nil
    if !accessCustom.contains(id) && !disabled && !(inert ?? s.inert(id)) && !hasLabel
      && exact_snapshot_row(s.raw, SceneTable.authored.rawValue, UInt64(id)) == nil
      && ((role == .text && view is UILabel)
        || (role == .none && !(view is UILabel) && !(view is UIImageView)
          && !(view is UIProgressView) && !(view is UIActivityIndicatorView)))
    {
      return
    }
    accessCustom.insert(id)
    view.accessibilityLabel =
      (role == .none || role == .list || role == .listitem) && !hasLabel ? "" : s.name(id)
    view.accessibilityTraits = role.traits.union(disabled ? .notEnabled : [])
    if !(view is UIImageView) {
      view.isAccessibilityElement = role != .none && role != .list && role != .listitem
    }
    presentAccess(view, id, inert: inert)
  }
  func update(_ id: UInt32, skipAccess: Bool = false) {
    guard let snapshot = snapshot, let n = snapshot.node(id) else { return }
    worked("updated", id)
    #if APPEARANCE && HOVER
      let tier = n.flags & SceneFlag.nativeHover != 0 ? SceneTier.view : snapshot.tier(n)
    #elseif APPEARANCE
      let tier = snapshot.tier(n)
    #else
      let tier = n.tier  // The core packer refuses every table that raises a tier.
    #endif
    #if DOCUMENT_HEAD
      let shownTier =
        n.kind == SceneKind.head.rawValue && seeded("head-mounts-view") ? SceneTier.view : tier
    #else
      let shownTier = tier
    #endif
    switch shownTier {
    case .nothing:
      if seeded("keeps-tier") { return }
      remove(id)
    case .layer:
      #if APPEARANCE
        if views[id] != nil { remove(id) }
        let item = layers[id] ?? takePooledLayer() ?? CALayer()
        (layers[id], item.frame) = (item, n.frame)
      #else
        preconditionFailure("UIKit layer tier needs its generated platform projection")
      #endif
    case .view:
      var type: UIView.Type =
        n.flags & SceneFlag.pressable != 0
        ? PlatformControl.self
        : n.flags & SceneFlag.scrolls != 0
          ? PlatformScroll.self
          : (n.kind == SceneKind.box.rawValue ? PlatformBox.self : PlatformLabel.self)
      #if IMAGES
        if n.kind == SceneKind.image.rawValue { type = SceneImageView.self }
      #endif
      if n.kind == SceneKind.canvas.rawValue, let canvasType = canvasViewType() {
        type = canvasType
      }
      if n.kind == SceneKind.text.rawValue, let glyphType = tier2TextViewType(id) {
        type = glyphType
      }
      #if VECTORS
        if n.kind == SceneKind.svg.rawValue { type = SceneVectorView.self }
      #endif
      #if FIELD
        if n.kind == SceneKind.field.rawValue {
          type = (views[id] as? UITextField).map { Swift.type(of: $0) } ?? UITextField.self
        }
      #endif
      #if BUTTON
        if n.kind == SceneKind.button.rawValue { type = SceneButton.self }
      #endif
      #if ACCESSIBILITY
        if let progress = progressType(n) { type = progress }
        if recreatesOnState(id) { remove(id) }
      #endif
      #if HREFS
        if n.kind == SceneKind.text.rawValue, snapshot.row(id, .href) as ExactSceneHref? != nil {
          type = LinkTextControl.self
        }
      #endif
      #if TYPOGRAPHY
        if n.kind == SceneKind.text.rawValue && type == PlatformLabel.self
          && !needsTypographyDraw(id)
        {
          type = PlainTypographyLabel.self
        }
      #endif
      if let held = views[id], Swift.type(of: held) != type && !seeded("keeps-class") { remove(id) }
      #if APPEARANCE
        if layers[id] != nil && views[id] == nil { remove(id) }
      #endif
      let view: UIView
      if let held = views[id] {
        view = held
      } else if let pooled = takePooledView(type) {
        (view, views[id], pooled.tag) = (pooled, pooled, Int(id))
        worked("created", id)
        if let identifier = testIdentifier(id) { view.accessibilityIdentifier = identifier }
      } else {
        #if BUTTON
          view = type == SceneButton.self ? SceneButton(type: .system) : type.init()
          (view as? SceneButton)?.host = self
        #else
          view = type.init()
        #endif
        if n.flags & SceneFlag.pressable != 0 {
          (view as? UIControl)?.addTarget(self, action: #selector(press(_:)), for: .touchUpInside)
        }
        #if FIELD
          if let field = view as? UITextField { installField(field) }
        #endif
        #if APPEARANCE
          (view as? SceneScroll)?.host = self
          (view as? SceneBox)?.host = self
          view.isOpaque = false
          if !(view is UILabel) && !(view is UIImageView) { view.contentMode = .redraw }
        #endif
        #if REPORTS || SNAP
          (view as? UIScrollView)?.delegate = self
        #endif
        if let label = view as? UILabel { (label.numberOfLines, label.textColor) = (0, .label) }
        worked("created", id)
        if let identifier = testIdentifier(id) { view.accessibilityIdentifier = identifier }
        (views[id], view.tag) = (view, Int(id))
      }
      updateHover(view, n)
      if !skipAccess { syncAccess(view, id, n, snapshot) }
    }
    style(id)
    if let label = views[id] as? UILabel { applyLabel(label, id) }
    controlFace(id)
    vectorFace(id)
    hrefFace(id)
    gestureFace(id)
    imageFace(id)
    worldFace(id)
    glyphTextFace(id)
    #if APPEARANCE
      if let layer = layers[id], views[id] == nil && layer.superlayer == nil { mount(id) }
    #endif
  }
  func placement(_ id: UInt32) -> (UIView, CGRect)? {
    guard let snapshot = snapshot, let n = snapshot.node(id) else { return nil }
    var (at, frame, parent) = (snapshot.parent(id), n.frame, Optional<UIView>.none)
    #if ALERTS
      if let target = dialogues.parent(id) { (parent, frame.origin) = (target, .zero) }
    #endif
    #if NAVIGATION
      func entryPlacement(_ node: UInt32) {
        guard let entry = entryByNode[node], let c = controllers[entry.visit] else { return }
        let rect = entryContent(entry)
        (parent, frame.origin.x) = (c.view, frame.origin.x + rect.minX)
        if !seeded("under-bar") { frame.origin.y += rect.minY }
      }
      if parent == nil { entryPlacement(id) }
    #endif
    while parent == nil && at >= 0 {
      if let view = views[UInt32(at)], !seeded("skips-entry-view") {
        parent = view
      } else {
        if let node = snapshot.node(at), !seeded("skips-entry-geometry") {
          frame.origin = CGPoint(
            x: frame.origin.x + CGFloat(node.x), y: frame.origin.y + CGFloat(node.y))
        }
        #if NAVIGATION
          entryPlacement(UInt32(at))
        #endif
      }
      at = snapshot.parent(at)
    }
    return (parent ?? self, frame)
  }
  func placeLayer(_ layer: CALayer, below upper: CALayer, in parent: CALayer) {
    guard
      layer.superlayer !== parent
        || parent.sublayers.flatMap({ s in
          s.firstIndex(of: upper).map { $0 > 0 && s[$0 - 1] === layer }
        }) != true
    else { return }
    parent.insertSublayer(layer, below: upper)
  }
  func mount(_ id: UInt32, ordering: Bool = true, framing: Bool = true) {
    var (lv, ll) = ([ObjectIdentifier: UIView](), [ObjectIdentifier: CALayer]())
    _ = mount(
      id, ordering: ordering, tail: false, framing: framing, skipOrder: seeded("skips-order"),
      lastView: &lv, lastLayer: &ll)
  }
  @discardableResult private func mount(
    _ id: UInt32, ordering: Bool, tail: Bool, framing: Bool, skipOrder: Bool,
    lastView: inout [ObjectIdentifier: UIView], lastLayer: inout [ObjectIdentifier: CALayer]
  ) -> UIView? {
    guard let (target, frame) = placement(id) else { return nil }
    let key = ObjectIdentifier(target)
    func behind<T: AnyObject>(_ item: T, _ prev: T?, _ list: [T]) -> Bool {
      guard let prev else { return list.first !== item }
      guard let i = list.firstIndex(where: { $0 === item }),
        let p = list.firstIndex(where: { $0 === prev })
      else { return true }
      return i <= p
    }
    if let object = views[id] {
      #if ALERTS && FIELD
        if adoptedPromptFields.contains(id) { return target }
      #endif
      if tail && !skipOrder {
        worked("parented", id)
        target.addSubview(object)
      } else if ordering && !skipOrder {
        let (prev, prevL) = (lastView[key], lastLayer[key])
        if object.superview !== target || behind(object, prev, target.subviews)
          || (prevL != nil && behind(object.layer, prevL, target.layer.sublayers ?? []))
        {
          worked("parented", id)
          if let prev {
            target.insertSubview(object, aboveSubview: prev)
          } else {
            target.insertSubview(object, at: 0)
          }
          if let prevL, prevL !== prev?.layer, prevL.superlayer === target.layer {
            target.layer.insertSublayer(object.layer, above: prevL)
          }
        }
        (lastView[key], lastLayer[key]) = (object, object.layer)
      } else if object.superview !== target {
        worked("parented", id)
        target.addSubview(object)
      }
      if framing {
        worked("framed", id)
        frameView(object, frame)
      }
      if object is UIScrollView { locateScrollInset(id, under: target) }
      #if BUTTON
        if seeded("button-intrinsic-frame"), let button = object as? UIButton { button.sizeToFit() }
      #endif
    }
    #if APPEARANCE
      if let layer = layers[id] {
        if let view = views[id] {
          placeLayer(layer, below: view.layer, in: target.layer)
        } else if tail && !skipOrder {
          target.layer.addSublayer(layer)
        } else if ordering {
          let prevL = lastLayer[key]
          if layer.superlayer !== target.layer || behind(layer, prevL, target.layer.sublayers ?? [])
          {
            if let prevL, prevL.superlayer === target.layer {
              target.layer.insertSublayer(layer, above: prevL)
            } else {
              target.layer.insertSublayer(layer, at: 0)
            }
          }
          lastLayer[key] = layer
        } else if layer.superlayer !== target.layer {
          target.layer.addSublayer(layer)
        }
        frameLayer(layer, frame)
      }
    #endif
    return target
  }
}
