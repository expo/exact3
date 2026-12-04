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
      guard revision.entries.allSatisfy({ $0.presentation == ScenePresentation.push.rawValue })
      else {
        throw NSError(domain: "presentation is not push; add its platform adapter", code: 1)
      }
    #else
      guard revision.entries.isEmpty else {
        throw NSError(
          domain: "entry rows need the router adapter; select navigation at build",
          code: 1
        )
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
      throw NSError(
        domain: "invalid node or child range; republish valid scene records",
        code: 1
      )
    }
    var geometry: [UInt32] = []
    var replaced: [UInt32] = []
    var generations: [UInt32] = []
    var reordered: [UInt32] = []
    var gates = Set<UInt32>()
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
      let old = snapshot.node(n.node)
      let children = Array(
        revision.children[Int(n.children_offset)..<Int(n.children_offset) + Int(n.children_count)]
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
      if let old = old, old.generation != n.generation { generations.append(n.node) }
      for child in children where snapshot.parent(child) != Int64(n.node) {
        geometry.append(child)
        #if STATUS_ANNOUNCEMENTS
          statusMoves.append(child)
        #endif
        #if COLOUR_SCOPES
          reparented?.append(child)
        #endif
      }
      if snapshot.children(n.node) != children {
        reordered += snapshot.children(n.node) + children
      }
    }
    let movedRoots = revision.children.prefix(Int(revision.header.roots)).filter {
      snapshot.parent($0) >= 0
    }
    geometry += movedRoots
    #if CANVAS_DEVELOPMENT
      let oldRoots = snapshot.all.filter {
        canvasRootVisits += 1
        return snapshot.parent($0) < 0
      }
    #else
      let oldRoots = snapshot.all.filter { snapshot.parent($0) < 0 }
    #endif
    let rootsChanged = oldRoots != Array(revision.children.prefix(Int(revision.header.roots)))
    #if NAVIGATION
      let removedEntries = Set(
        revision.removals.filter { $0.table == SceneTable.entry.rawValue }.map { $0.key }
      )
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
      let changedVisits = Set(entryChanges.map { $0.visit }).union(removedEntries)
      let outlets = Set(
        entryChanges.map { $0.outlet }
          + oldEntries.filter { changedVisits.contains($0.visit) }.map { $0.outlet }
      )
      #if NATIVE_HINTS
        let oldStack = oldEntries.first { $0.presented_stack != 0 }?.presented_stack
        let newStack = entryChanges.first { $0.presented_stack != 0 }?.presented_stack
        let switchesTab = !whole && oldStack != nil && newStack != nil && oldStack != newStack
        let relevantEntries = oldEntries.filter {
          oldStack == nil || $0.presented_stack != 0 || changedVisits.contains($0.visit)
        }
        let entryRoots = relevantEntries.filter { e in
          outlets.contains(e.outlet) || removedEntries.contains(e.visit)
        }.map { $0.node }
        let entryNodes = Set(relevantEntries.map { $0.node } + entryChanges.map { $0.node })
        let coveredEntries = Set(entryNodes.filter { snapshot.inert($0) })
        var containers =
          switchesTab
          ? Set<Int64>()
          : Set(
            (entryRoots + entryChanges.map { $0.node })
              .filter { $0 != 0 }
              .compactMap { placement($0)?.0 }
              .map { $0 === self ? -1 : Int64($0.tag) }
          )
      #else
        let entryRoots = oldEntries.filter { e in
          outlets.contains(e.outlet) || removedEntries.contains(e.visit)
        }.map { $0.node }
        let entryNodes = Set(oldEntries.map { $0.node } + entryChanges.map { $0.node })
        let coveredEntries = Set(entryNodes.filter { snapshot.inert($0) })
        var containers = Set(
          (entryRoots + entryChanges.map { $0.node })
            .filter { $0 != 0 }
            .compactMap { placement($0)?.0 }
            .map { $0 === self ? -1 : Int64($0.tag) }
        )
      #endif
      #if ROUTED_PAINT
        let fillChanges =
          revision.paints.compactMap { paint -> UInt32? in
            let old: ExactScenePaint? = snapshot.row(paint.node, .paint)
            return old?.background_light == paint.background_light
              && old?.background_dark == paint.background_dark ? nil : paint.node
          }
          + revision.removals.filter { $0.table == SceneTable.paint.rawValue }.map {
            UInt32(truncatingIfNeeded: $0.key)
          }
      #endif
    #else
      var containers = Set<Int64>()
      let entryNodes = Set<UInt32>()
      let navChanged = false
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
        snapshot.subtree(geometry + removed).compactMap {
          seeded("misses-removed-scroll-ancestor")
            ? (placement($0)?.0 as? UIScrollView).map { UInt32($0.tag) } : scrollAncestor($0)
        }
      )
    #endif
    #if SCROLL && VIEWPORT && NAV_CHROME
      let insetBarChanges =
        revision.chrome.compactMap { row in
          ((chrome(row.node)?.bar ?? 2) == 2) != (row.bar == 2) ? row.node : nil
        }
        + revision.removals.compactMap { removal in
          removal.table == SceneTable.chrome.rawValue
            ? UInt32(truncatingIfNeeded: removal.key) : nil
        }
    #endif
    #if STATUS_ANNOUNCEMENTS
      let postStatus = statusProjection(
        snapshot,
        revision,
        moved: statusMoves + movedRoots,
        entries: navChanged ? Array(entryNodes) : [],
        inert: inertRoots ?? []
      )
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
    if revision.header.whole != 0 {
      for id in objectIDs where snapshot.node(id) == nil { remove(id) }
    }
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
    var touched = Set(revision.nodes.map { $0.node })
    touched.formUnion(revision.presented)
    addVectorTouched(&touched, revision, snapshot)
    #if APPEARANCE
      reordered +=
        revision.stacking.map { $0.node }
        + revision.removals.filter { $0.table == SceneTable.paintorder.rawValue }.map {
          UInt32(truncatingIfNeeded: $0.key)
        }
    #endif
    for removal in revision.removals
    where removal.table != SceneTable.node.rawValue && removal.table != SceneTable.entry.rawValue {
      touched.insert(UInt32(truncatingIfNeeded: removal.key))
    }
    var ancestors = Set<UInt32>()
    for id in Array(touched) {
      var at = snapshot.parent(id)
      while at >= 0 && ancestors.insert(UInt32(at)).inserted {
        if snapshot.role(UInt32(at)) != .none, let v = views[UInt32(at)],
          v.accessibilityLabel != snapshot.name(UInt32(at))
        {
          touched.insert(UInt32(at))
        }
        at = snapshot.parent(at)
      }
      #if BUTTON
        at = snapshot.parent(id)
        while at >= 0 {
          if views[UInt32(at)] is UIButton { touched.insert(UInt32(at)) }
          at = snapshot.parent(at)
        }
      #endif
    }
    #if COLOUR_SCOPES
      var created: [UInt32] = []
      if appliesScopes {
        for id in touched {
          let previous = views[id]
          update(id)
          if let view = views[id], view !== previous { created.append(id) }
        }
      } else {
        for id in touched { update(id) }
      }
    #else
      for id in touched { update(id) }
    #endif
    #if NAVIGATION && NATIVE_HINTS && DEVELOPMENT
      if seeded("tab-visits-all") { for id in snapshot.all { update(id) } }
    #endif
    #if NAVIGATION
      #if NATIVE_HINTS
        var activeEntries = navChanged ? snapshot.entries : []
        if activeEntries.contains(where: { $0.presented_stack != 0 }) {
          activeEntries.removeAll { $0.presented_stack == 0 }
        }
        let entryGeometry =
          navChanged
          ? entryRoots
            + activeEntries.filter { outlets.contains($0.outlet) || whole }.map { $0.node }
          : []
        geometry += entryGeometry
        let entryScope = switchesTab ? [] : entryGeometry
      #else
        let entryScope =
          navChanged
          ? entryRoots
            + snapshot.entries.filter { outlets.contains($0.outlet) || whole }.map { $0.node }
          : []
        geometry += entryScope
      #endif
    #else
      let entryScope: [UInt32] = []
    #endif
    let frames = whole || seeded("remounts-all") ? snapshot.all : snapshot.subtree(geometry)
    containers.formUnion(
      whole
        ? []
        : Set(
          (replaced + reordered + entryScope).compactMap { placement($0)?.0 }.map {
            $0 === self ? -1 : Int64($0.tag)
          }
        )
    )
    let siblings = containers.flatMap {
      $0 >= 0
        ? snapshot.children(UInt32($0))
        : Array(revision.children.prefix(Int(revision.header.roots)))
    }
    var ordered = whole ? frames : []
    if !whole {
      var pending = Array(siblings.reversed())
      while let id = pending.popLast() {
        ordered.append(id)
        if views[id] == nil {
          pending.append(contentsOf: snapshot.children(id).reversed())
        }
      }
    }
    let frameSet = Set(frames)
    let orderSet = Set(ordered)
    for id in mountOrder(ordered + frames) where frameSet.contains(id) || orderSet.contains(id) {
      if seeded("skips-descendants") && !touched.contains(id) { continue }
      #if SCROLL || NOTES
        if views[id] is UIScrollView { scrolls.insert(id) }
        if let scroll = scrollAncestor(id) { scrolls.insert(scroll) }
        if let scroll = views[id]?.superview as? UIScrollView { scrolls.insert(UInt32(scroll.tag)) }
      #endif
      #if NAVIGATION && NATIVE_HINTS
        if !whole && orderSet.contains(id) && !seeded("skips-sibling-outlet-order"),
          let outlet = navigation[id]?.view, let parent = outlet.superview
        {
          worked("ordered", id)
          parent.bringSubviewToFront(outlet)
        }
      #endif
      mount(id, ordering: orderSet.contains(id), framing: frameSet.contains(id))
      #if ACCESSIBILITY_HIDDEN
        worked("hidden-visit", id)
        projectHidden(id, nil)
      #endif
      #if SCROLL || NOTES
        if let scroll = placement(id)?.0 as? UIScrollView { scrolls.insert(UInt32(scroll.tag)) }
      #endif
    }
    #if SCROLL || NOTES
      for id in scrolls { if let scroll = views[id] as? UIScrollView { refresh(scroll) } }
    #endif
    #if ACCESSIBILITY_HIDDEN
      if !whole { projectUnmountedHidden() }
      #if NAVIGATION
        if navChanged {
          gates.formUnion(
            snapshot.subtree(
              entryNodes.filter {
                snapshot.node($0) != nil && coveredEntries.contains($0) != snapshot.inert($0)
              }
            )
          )
        }
      #endif
      gates.formUnion(snapshot.subtree(reordered))
    #else
      #if NAVIGATION
        if navChanged {
          gates.formUnion(
            snapshot.subtree(
              entryNodes.filter {
                snapshot.node($0) != nil && coveredEntries.contains($0) != snapshot.inert($0)
              }
            ).filter { views[$0]?.accessibilityElementsHidden != snapshot.inert($0) }
          )
        }
      #endif
      gates.formUnion(
        snapshot.subtree(reordered).filter {
          views[$0]?.accessibilityElementsHidden != snapshot.inert($0)
        }
      )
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
    #if ROUTED_PAINT
      if !navigation.isEmpty {
        let changed = Set(
          geometry + removed + reordered + (seeded("root-paint-stale") ? [] : fillChanges)
        )
        let affected =
          changed.isEmpty
          ? outlets
          : outlets.union(
            navigationAncestors.compactMap { id, ancestors in
              ancestors.isDisjoint(with: changed) ? nil : id
            }
          )
        if navChanged || !containers.isEmpty || !affected.isEmpty {
          if whole {
            navigationAncestors.removeAll()
          } else {
            for id in affected { navigationAncestors[id] = nil }
          }
          layoutEntries()
        }
      }
    #elseif NAVIGATION
      if !navigation.isEmpty && (navChanged || !containers.isEmpty) { layoutEntries() }
    #endif
    for id in gates {
      guard let view = views[id], let n = snapshot.node(id) else { continue }
      worked("gates", id)
      let enabled = !inputInert(id) && n.flags & SceneFlag.disabled == 0
      #if FIELD_CHANGE && (CAPTURED_SHOWN || CANVAS_FIELD_EVENTS)
        if !enabled { cancelFieldChange(id) }
      #endif
      #if HOVER && !VISUAL_STYLE
        view.isUserInteractionEnabled = enabled && acceptsPointerInput(view, n)
      #elseif !HOVER
        view.isUserInteractionEnabled =
          enabled && (!(view is UILabel) || seeded("touching-labels"))
      #endif
      (view as? UIControl)?.isEnabled = enabled
      #if FIELD && !HOVER
        if view is UITextField {
          view.isUserInteractionEnabled = enabled && n.flags & SceneFlag.editable != 0
        }
      #endif
      #if BUTTON
        if seeded("button-keeps-enabled-face"), view is UIButton {
          (view as? UIControl)?.isEnabled = true
        }
      #endif
      #if ACCESSIBILITY_HIDDEN
        projectHidden(id, effectiveInert)
        view.accessibilityLabel = snapshot.name(id)
      #else
        view.accessibilityElementsHidden = effectiveInert(id)
        view.accessibilityLabel = snapshot.name(id)
      #endif
      view.accessibilityTraits = snapshot.role(id).traits.union(
        n.flags & SceneFlag.disabled != 0 && !seeded("drops-disabled-trait") ? .notEnabled : []
      )
      presentAccess(view, id, inert: effectiveInert(id))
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
          replaced + revision.covered.map { $0.node }
            + revision.removals.filter { $0.table == SceneTable.covered.rawValue }.map {
              UInt32(truncatingIfNeeded: $0.key)
            }
        )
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
      whole: whole,
      rootsChanged: rootsChanged,
      reordered: reordered,
      revision: revision
    )
    #if COLOUR_SCOPES
      if let reparented {
        presentColourScopes(
          revision,
          mounted: created + replaced + reparented + movedRoots + entryScope
        )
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
  }

  func accessibleContent(_ root: UInt32?, forAutomation: Bool = false) -> [Any] {
    #if ACCESSIBILITY
      return accessibleTree(root, forAutomation: forAutomation)
    #else
      return baseAccessibility(root, forAutomation: forAutomation)
    #endif
  }

  func refresh(_ scroll: UIScrollView) {
    if seeded("keeps-scroll-extent") { return }
    guard let snapshot = snapshot else { return }
    func extent(_ ids: [UInt32], _ at: CGPoint) -> CGSize {
      ids.compactMap { snapshot.node($0) }.reduce(CGSize.zero) { size, n in
        let frame = n.frame.offsetBy(dx: at.x, dy: at.y)
        let stop =
          n.flags & SceneFlag.scrolls != 0
          || (seeded("stops-scroll-at-view") && views[n.node] != nil)
        let inner = stop ? .zero : extent(snapshot.children(n.node), frame.origin)
        return CGSize(
          width: max(size.width, frame.maxX, inner.width),
          height: max(size.height, frame.maxY, inner.height)
        )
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
    if views[id] != nil { worked("removed", id) }
    #if SCROLL && VIEWPORT
      scrollInsets.remove(id)
    #endif
    #if NAVIGATION && BACK_GUARDS
      if let view = views.removeValue(forKey: id) { retireNavigationView(view) }
      #if APPEARANCE
        if let layer = layers.removeValue(forKey: id), !keepsDepartingAttachment(layer) {
          layer.removeFromSuperlayer()
        }
      #endif
    #else
      views.removeValue(forKey: id)?.removeFromSuperview()
      #if APPEARANCE
        layers.removeValue(forKey: id)?.removeFromSuperlayer()
      #endif
    #endif
  }

  func platformFont(_ id: UInt32) -> UIFont {
    let body = UIFont.preferredFont(forTextStyle: .body, compatibleWith: traitCollection)
    return styledFont(
      id,
      headingFont(id) ?? body.withSize(CGFloat(snapshot?.font(id) ?? Float(body.pointSize)))
    )
  }

  func update(_ id: UInt32) {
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
        let item = layers[id] ?? CALayer()
        layers[id] = item
        item.frame = n.frame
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
        if n.kind == SceneKind.text.rawValue, let _: ExactSceneHref = snapshot.row(id, .href) {
          type = LinkTextControl.self
        }
      #endif
      if let held = views[id], Swift.type(of: held) != type && !seeded("keeps-class") {
        remove(id)
      }
      #if APPEARANCE
        if layers[id] != nil && views[id] == nil { remove(id) }
      #endif
      let view: UIView
      if let held = views[id] {
        view = held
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
        #endif
        #if REPORTS || SNAP
          (view as? UIScrollView)?.delegate = self
        #endif
        if let label = view as? UILabel {
          label.numberOfLines = 0
          label.textColor = .label
        }
        attachWorldSurface(view)
      }
      if views[id] == nil {
        worked("created", id)
        if let identifier = testIdentifier(id) { view.accessibilityIdentifier = identifier }
      }
      views[id] = view
      view.tag = Int(id)
      updateHover(view, n)
      if let label = view as? UILabel {
        label.font = platformFont(id)
        label.text = snapshot.text(id)
        styleText(label, id)
      }
      #if APPEARANCE
        view.isOpaque = false
        view.contentMode = .redraw
      #endif
      view.accessibilityLabel = snapshot.name(id)
      view.accessibilityTraits = snapshot.role(id).traits.union(
        n.flags & SceneFlag.disabled != 0 && !seeded("drops-disabled-trait") ? .notEnabled : []
      )
      view.isAccessibilityElement = snapshot.role(id) != .none
      presentAccess(view, id)
    }
    style(id)
    controlFace(id)
    vectorFace(id)
    hrefFace(id)
    imageFace(id)
    #if APPEARANCE
      if let layer = layers[id], views[id] == nil && layer.superlayer == nil { mount(id) }
    #endif
  }

  func placement(_ id: UInt32) -> (UIView, CGRect)? {
    guard let snapshot = snapshot, let n = snapshot.node(id) else { return nil }
    var at = snapshot.parent(id)
    var frame = n.frame
    var parent: UIView? = nil
    #if ALERTS
      if let target = dialogues.parent(id) {
        parent = target
        frame.origin = .zero
      }
    #endif
    #if NAVIGATION
      if let entry = snapshot.entries.first(where: { $0.node == id }),
        let c = controllers[entry.visit]
      {
        parent = c.view
        frame.origin.x += entryContent(entry).minX
        frame.origin.y += seeded("under-bar") ? 0 : entryContent(entry).minY
      }
    #endif
    while parent == nil && at >= 0 {
      if let view = views[UInt32(at)], !seeded("skips-entry-view") {
        parent = view
      } else {
        if let node = snapshot.node(at), !seeded("skips-entry-geometry") {
          frame.origin.x += CGFloat(node.x)
          frame.origin.y += CGFloat(node.y)
        }
        #if NAVIGATION
          if let entry = snapshot.entries.first(where: { $0.node == UInt32(at) }),
            let c = controllers[entry.visit]
          {
            parent = c.view
            frame.origin.x += entryContent(entry).minX
            frame.origin.y += seeded("under-bar") ? 0 : entryContent(entry).minY
          }
        #endif
      }
      at = snapshot.parent(at)
    }
    return (parent ?? self, frame)
  }

  func mount(_ id: UInt32, ordering: Bool = true, framing: Bool = true) {
    guard let (target, frame) = placement(id) else { return }
    if let object = views[id] {
      #if ALERTS && FIELD
        if adoptedPromptFields.contains(id) { return }
      #endif
      if (ordering && !seeded("skips-order")) || object.superview !== target {
        worked("parented", id)
        target.addSubview(object)
      }
      if framing {
        worked("framed", id)
        object.frame = frame
      }
      if object is UIScrollView { locateScrollInset(id, under: target) }
      #if BUTTON
        if seeded("button-intrinsic-frame"), let button = object as? UIButton {
          button.sizeToFit()
        }
      #endif
    }
    #if APPEARANCE
      if let layer = layers[id] {
        if let view = views[id] {
          target.layer.insertSublayer(layer, below: view.layer)
        } else if ordering || layer.superlayer !== target.layer {
          target.layer.addSublayer(layer)
        }
        layer.frame = frame
      }
    #endif
  }
}
