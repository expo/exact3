import UIKit

extension SessionView: UINavigationControllerDelegate, UIAdaptivePresentationControllerDelegate {
  /// The outlet whose top controller sets the viewport: the first in the scene's order
  /// that has a stack. An outlet's id says which node it is and never which outlet comes
  /// first.
  var viewportOutlet: UInt32? {
    if navigation.count < 2 { return navigation.keys.first }
    guard let scene = snapshot else { return nil }
    let placed = navigation.keys.compactMap { id in scene.place(id).map { ($0, id) } }
    return placed.min { $0.0 < $1.0 }?.1
  }
  func entryGroups() -> [UInt32: [ExactSceneEntry]] {
    #if NATIVE_HINTS
      let entries = snapshot?.entries ?? []
      let tabbed = entries.contains { $0.presented_stack != 0 }
      var groups: [UInt32: [ExactSceneEntry]] = [:]
      for entry in entries
      where entry.modal_group == 0 && entry.outlet != 0 && (!tabbed || entry.presented_stack != 0) {
        groups[entry.outlet, default: []].append(entry)
      }
      #if DEVELOPMENT
        if seeded("appends-unbound-tab"),
          let outlet = snapshot?.all.first(where: { groups[$0] != nil })
        {
          groups[outlet]! += (snapshot?.entries ?? []).filter { $0.node == 0 && $0.outlet == 0 }
        }
      #endif
      return groups
    #else
      var outlet: UInt32 = 0
      var groups: [UInt32: [ExactSceneEntry]] = [:]
      for entry in snapshot?.entries ?? [] {
        if entry.node != 0 { outlet = entry.outlet }
        if entry.modal_group == 0 {
          groups[outlet, default: []].append(entry)
        }
      }
      return groups
    #endif
  }
  func modalEntryGroups() -> [(
    group: UInt32, outlet: UInt32, presentation: ScenePresentation, entries: [ExactSceneEntry]
  )] {
    let entries = snapshot?.entries ?? []
    #if NATIVE_HINTS
      let tabbed = entries.contains { $0.presented_stack != 0 }
      let visible = entries.filter { !tabbed || $0.presented_stack != 0 }
    #else
      let visible = entries
    #endif
    var grouped: [UInt32: [ExactSceneEntry]] = [:]
    var order: [UInt32] = []
    var outlet: UInt32 = 0
    for entry in entries where entry.node != 0 { outlet = entry.outlet }
    for entry in visible {
      guard entry.modal_group != 0 else { continue }
      if grouped[entry.modal_group] == nil { order.append(entry.modal_group) }
      grouped[entry.modal_group, default: []].append(entry)
    }
    return order.compactMap { group in
      guard let rows = grouped[group], let root = rows.first else { return nil }
      let pres = ScenePresentation(rawValue: root.presentation) ?? .sheet
      let resolvedOutlet = root.outlet != 0 ? root.outlet : outlet
      return (group: group, outlet: resolvedOutlet, presentation: pres, entries: rows)
    }
  }
  private static let placeholderVisitBit: UInt64 = 1 << 63

  private func makeNavigationController(outlet: UInt32) -> UINavigationController {
    #if BACK_GUARDS && RESIDENT
      return usesBackGuards
        ? GuardedNavigationController(outlet: outlet) : UINavigationController()
    #elseif BACK_GUARDS
      return GuardedNavigationController(outlet: outlet)
    #else
      return UINavigationController()
    #endif
  }

  func entriesForPop(_ outlet: UInt32, column: UInt32? = nil) -> [ExactSceneEntry] {
    #if DEVELOPMENT
      if seed == "mixes-outlets" {
        return snapshot!.entries.filter {
          ($0.outlet == viewportOutlet || $0.node == 0) && $0.visit < Self.placeholderVisitBit
        }
      }
    #endif
    let rows = (entryGroups()[outlet] ?? []).filter { $0.visit < Self.placeholderVisitBit }
    if let column { return rows.filter { $0.column == column } }
    return rows
  }
  func entryContent(_ entry: ExactSceneEntry) -> CGRect {
    #if NAV_CHROME
      return chromeRect(entry)
    #else
      let nav =
        entry.column > 0 ? splitColumnNav(entry.outlet, entry.column) : navigation[entry.outlet]
      return (controllers[entry.visit] ?? nav?.topViewController)?.view.safeAreaLayoutGuide
        .layoutFrame ?? bounds
    #endif
  }
  func presentEntries() throws {
    guard let snapshot = snapshot else { return }
    let entries = snapshot.entries
    #if BACK_GUARDS && DEVELOPMENT
      #if RESIDENT
        if usesBackGuards { worked("back-guard-stack", 0) }
      #else
        worked("back-guard-stack", 0)
      #endif
    #endif
    #if NATIVE_HINTS
      // A realised visit can keep content while its stack is off screen.
      for entry in entries
      where entry.node != 0 && entry.presented_stack == 0 && controllers[entry.visit] == nil {
        _ = entryController(entry)
      }
    #endif
    installing = true
    defer { installing = false }
    let desiredModals = modalEntryGroups()
    dismissRetiredModals(desiredGroups: Set(desiredModals.map(\.group)))
    let groups = entryGroups()
    var stacks: [UInt32: [UIViewController]] = [:]
    for (outlet, group) in groups {
      #if DEVELOPMENT
        let resets =
          seeded("resets-tab-stack") && group.count > 1
          && group.last.flatMap { controllers[$0.visit] }.map { c in
            navigation[outlet]?.viewControllers.contains(c) == false
          } == true
      #endif
      for entry in group {
        stacks[outlet, default: []].append(modalEntryController(entry, forcesBackTitle: true))
      }
      #if DEVELOPMENT
        if resets { stacks[outlet]?.removeLast() }
        if seeded("blank-tab-top") { stacks[outlet, default: []].append(UIViewController()) }
      #endif
    }
    for (outlet, nav) in navigation {
      #if BACK_GUARDS
        if let outgoing = nav.topViewController, outgoing.navigationItem.backAction != nil,
          let layer = outgoing.viewIfLoaded?.layer,
          departingLayers.contains(layer) || seeded("stages-retained-pop"),
          let stack = stacks[outlet], !stack.isEmpty,
          nav.viewControllers.dropLast().elementsEqual(stack), nav.viewIfLoaded?.window != nil
        {
          #if NATIVE_HINTS && DEVELOPMENT
            worked("navigation-stack", outlet)
          #endif
          #if DEVELOPMENT
            worked("back-pop-staged", outlet)
          #endif
          pendingGuardedPops[outlet] = stack.last
          continue
        }
      #endif
      let retained = nav.viewControllers.filter { c in
        stacks[outlet]?.contains(where: { $0 === c }) == true
      }
      if retained != nav.viewControllers {
        #if NATIVE_HINTS && DEVELOPMENT
          worked("navigation-stack", outlet)
        #endif
        nav.setViewControllers(retained, animated: false)
      }
    }
    for outlet in Array(navigation.keys) where stacks[outlet] == nil {
      #if DEVELOPMENT
        if seed == "keeps-outlet" { continue }
      #endif
      teardownSplitColumns(outlet)
      let nav = navigation.removeValue(forKey: outlet)!
      #if ROUTED_PAINT
        navigationAncestors.removeValue(forKey: outlet)
      #endif
      worked("navigation-remove", outlet)
      nav.willMove(toParent: nil)
      nav.view.removeFromSuperview()
      nav.removeFromParent()
    }
    for (outlet, stack) in stacks.sorted(by: {
      (snapshot.all.firstIndex(of: $0.key) ?? 0) < (snapshot.all.firstIndex(of: $1.key) ?? 0)
    }) {
      let nav = navigation[outlet] ?? makeNavigationController(outlet: outlet)
      if navigation[outlet] == nil {
        nav.delegate = self
        #if !BACK_GUARDS
          nav.interactivePopGestureRecognizer?.isEnabled = false
        #endif
        var responder: UIResponder? = self
        while responder != nil && !(responder is UIViewController) { responder = responder?.next }
        if let owner = responder as? UIViewController { owner.addChild(nav) }
        worked("navigation-insert", outlet)
        addSubview(nav.view)
        nav.view.frame = bounds
        nav.didMove(toParent: nav.parent)
        navigation[outlet] = nav
      }
      #if BACK_GUARDS
        if pendingGuardedPops[outlet] != nil { continue }
      #endif
      if let group = groups[outlet],
        syncSplitColumns(
          outlet, group, { self.modalEntryController($0) },
          { self.makeNavigationController(outlet: $0) })
      {
        continue
      }
      if nav.viewControllers != stack {
        #if NATIVE_HINTS && DEVELOPMENT
          worked("navigation-stack", outlet)
        #endif
        nav.setViewControllers(stack, animated: false)
      }
      nav.view.layoutIfNeeded()
    }
    layoutEntries()
    presentModals(desiredModals)
    publishWindowActivity()
    drainWindowIntents()
    for visit in Array(controllers.keys) where !entries.contains(where: { $0.visit == visit }) {
      controllers.removeValue(forKey: visit)
    }
  }
  func hostViewController() -> UIViewController? {
    var responder: UIResponder? = self
    while responder != nil && !(responder is UIViewController) { responder = responder?.next }
    return responder as? UIViewController
  }
  private func modalEntryController(_ entry: ExactSceneEntry, forcesBackTitle: Bool = false)
    -> UIViewController
  {
    #if NATIVE_HINTS
      return entryController(entry)
    #else
      if let existing = controllers[entry.visit] {
        existing.view.tag = Int(entry.node)
        return existing
      }
      let modalController = UIViewController()
      let content = SceneContent()
      content.host = self
      content.tag = Int(entry.node)
      content.backgroundColor = .systemBackground
      modalController.view = content
      if forcesBackTitle && seeded("forces-back-title") {
        modalController.navigationItem.backButtonTitle = "Back"
      }
      controllers[entry.visit] = modalController
      return modalController
    #endif
  }
  private func dismissRetiredModals(desiredGroups: Set<UInt32>) {
    for group in modalOrder.reversed() where !desiredGroups.contains(group) {
      if let nav = modalNavigation.removeValue(forKey: group) {
        nav.setViewControllers([], animated: false)
        if nav.presentingViewController != nil {
          nav.dismiss(animated: false)
        }
      }
      modalGroupOutlet.removeValue(forKey: group)
    }
    modalOrder.removeAll { !desiredGroups.contains($0) }
  }
  private func presentModals(
    _ desired: [(
      group: UInt32, outlet: UInt32, presentation: ScenePresentation, entries: [ExactSceneEntry]
    )]
  ) {
    dismissRetiredModals(desiredGroups: Set(desired.map(\.group)))
    var nextOrder: [UInt32] = []
    var presenter: UIViewController? = hostViewController()
    while let next = presenter?.presentedViewController, !next.isBeingDismissed,
      !modalNavigation.values.contains(where: { $0 === next })
    {
      presenter = next
    }
    for item in desired {
      let stack = item.entries.map { modalEntryController($0) }
      let nav = modalNavigation[item.group] ?? makeNavigationController(outlet: item.outlet)
      nav.delegate = self
      if nav.viewControllers != stack {
        nav.setViewControllers(stack, animated: false)
      }
      let guarded = item.entries.contains { $0.backGuarded }
      nav.isModalInPresentation = guarded
      switch item.presentation {
      case .fullscreen:
        nav.modalPresentationStyle = .fullScreen
      default:
        nav.modalPresentationStyle = .pageSheet
        if let sheet = nav.sheetPresentationController {
          sheet.detents = routeDetents[item.entries.first?.route ?? 0] ?? [.medium(), .large()]
          sheet.prefersGrabberVisible = true
        }
      }
      nav.presentationController?.delegate = self
      if modalNavigation[item.group] == nil {
        modalNavigation[item.group] = nav
      }
      modalGroupOutlet[item.group] = item.outlet
      if nav.presentingViewController == nil, let host = presenter,
        host.viewIfLoaded?.window != nil
      {
        if host.presentedViewController == nil {
          host.present(nav, animated: false)
        } else if host.presentedViewController?.isBeingDismissed == true {
          DispatchQueue.main.async { [weak host, weak nav] in
            guard let host, let nav, nav.presentingViewController == nil,
              host.presentedViewController == nil, host.viewIfLoaded?.window != nil
            else { return }
            host.present(nav, animated: false)
          }
        }
      }
      presenter = nav
      nextOrder.append(item.group)
    }
    modalOrder = nextOrder
  }
  private func modalGroup(for controller: UIPresentationController) -> UInt32? {
    modalNavigation.first { $0.value === controller.presentedViewController }?.key
  }
  func presentationControllerShouldDismiss(_ presentationController: UIPresentationController)
    -> Bool
  {
    guard let group = modalGroup(for: presentationController) else { return true }
    let rows = (snapshot?.entries ?? []).filter { $0.modal_group == group }
    guard rows.contains(where: { $0.backGuarded }) else { return true }
    if let outlet = modalGroupOutlet[group] { postBack(outlet) }
    return false
  }
  func presentationControllerDidDismiss(_ presentationController: UIPresentationController) {
    guard let group = modalGroup(for: presentationController) else { return }
    let rows = (snapshot?.entries ?? []).filter { $0.modal_group == group }
    let rootVisit = rows.first?.visit ?? (group > 0 ? UInt64(group - 1) : 0)
    modalNavigation.removeValue(forKey: group)
    modalOrder.removeAll { $0 == group }
    let outlet = modalGroupOutlet.removeValue(forKey: group) ?? 0
    if !installing { postBack(outlet, dismissModal: (rootVisit, UInt32(max(1, rows.count)))) }
  }
  #if BACK_GUARDS
    func finishGuardedPops() {
      let pops = pendingGuardedPops
      pendingGuardedPops.removeAll()
      for outlet in pops.keys {
        guard let nav = navigation[outlet] else { continue }
        nav.popViewController(animated: !seeded("skips-guarded-pop-animation"))
        #if DEVELOPMENT
          if let transition = nav.transitionCoordinator, transition.isAnimated {
            worked("back-pop-ms", UInt32(transition.transitionDuration * 1000))
          }
        #endif
      }
    }

    func retainDepartingLayers(
      _ removed: Set<UInt64>, replacing old: [ExactSceneEntry], with snapshot: Snapshot
    ) {
      #if RESIDENT
        guard usesBackGuards else { return }
      #endif
      let visits =
        old.isEmpty
        ? removed
        : Set(old.lazy.map(\.visit)).subtracting(snapshot.entries.lazy.map(\.visit))
      guard !visits.isEmpty else { return }
      departingLayers = Set(
        visits.compactMap { visit in
          #if DEVELOPMENT
            worked("back-pop-visit", 0)
          #endif
          guard let controller = controllers[visit], controller.navigationItem.backAction != nil,
            controller.navigationController?.topViewController === controller
          else { return nil }
          return controller.viewIfLoaded?.layer
        })
    }

    func retireNavigationView(_ id: UInt32, _ view: UIView) {
      let departing = keepsDepartingAttachment(view.layer)
      #if IMAGES
        (view as? SceneImageView)?.retireImage(
          keepingDisplay: departing && !seeded("clears-departing-image"))
      #endif
      if !departing && !poolRemovedView(id, view) { view.removeFromSuperview() }
    }

    // Called once for each attachment removed from the session's dictionaries.
    func keepsDepartingAttachment(_ layer: CALayer) -> Bool {
      #if DEVELOPMENT
        if !departingLayers.isEmpty {
          worked("back-pop-removed-attachment", 0)
          if seeded("duplicates-pop-attachment-check") { _ = leavesWithPop(layer) }
        }
      #endif
      return leavesWithPop(layer)
    }

    // UIKit releases the outgoing hierarchy after the pop.
    private func leavesWithPop(_ layer: CALayer) -> Bool {
      guard !departingLayers.isEmpty else { return false }
      #if DEVELOPMENT
        let started = CACurrentMediaTime()
        worked("back-pop-attachment", 0)
        defer {
          worked(
            "back-pop-retire-ns",
            UInt32(clamping: Int((CACurrentMediaTime() - started) * 1_000_000_000)))
        }
      #endif
      func containsDeparture() -> Bool {
        sequence(first: layer, next: \.superlayer).contains { ancestor in
          #if DEVELOPMENT
            worked("back-pop-layer-read", 0)
          #endif
          return departingLayers.contains(ancestor)
        }
      }
      #if DEVELOPMENT
        if seeded("rechecks-pop-content") { for _ in 0..<16 { _ = containsDeparture() } }
      #endif
      return containsDeparture()
    }

    func changesNavigation(_ entries: UnsafeBufferPointer<ExactSceneEntry>, from snapshot: Snapshot)
      -> Bool
    {
      if entries.isEmpty { return false }
      var count = 0
      let rows = UnsafeBufferPointer(
        start: exact_snapshot_entries(snapshot.raw, &count), count: count)
      return entries.contains { entry in
        guard let old = rows.first(where: { $0.visit == entry.visit }) else { return true }
        #if NATIVE_HINTS
          if old.presented_stack != entry.presented_stack { return true }
        #endif
        return old.node != entry.node || old.outlet != entry.outlet
          || old.presentation != entry.presentation || old.route != entry.route
          || old.modal_group != entry.modal_group || old.stackOrder != entry.stackOrder
          || old.backGuarded != entry.backGuarded
      }
    }

    func applyBackGuards(_ entries: UnsafeBufferPointer<ExactSceneEntry>) {
      #if DEVELOPMENT
        let started = CACurrentMediaTime()
        operationWork["back-guard-rows"] = entries.count
        defer {
          operationWork["back-guard-ns"] = Int((CACurrentMediaTime() - started) * 1_000_000_000)
        }
        if seeded("walks-retained-back-guards"), let snapshot {
          snapshot.entries.forEach(updateBackGuard)
          return
        }
      #endif
      entries.forEach(updateBackGuard)
    }

    private func updateBackGuard(_ entry: ExactSceneEntry) {
      #if DEVELOPMENT
        worked("back-guard-check", entry.node)
      #endif
      guard entry.visit < Self.placeholderVisitBit else { return }
      let ownerNav: UINavigationController? =
        entry.modal_group != 0
        ? modalNavigation[entry.modal_group]
        : (entry.column > 0
          ? splitColumnNav(entry.outlet, entry.column) : navigation[entry.outlet])
      guard let controller = controllers[entry.visit],
        let nav = ownerNav as? GuardedNavigationController
      else { return }
      if entry.modal_group != 0 {
        nav.isModalInPresentation = entry.backGuarded
      }
      let item = controller.navigationItem
      let guarded = entry.backGuarded && nav.viewControllers.first !== controller
      guard (item.backAction != nil) != guarded else { return }
      #if DEVELOPMENT
        if !guarded && seeded("keeps-back-action") { return }
        worked("back-guard-update", entry.node)
      #endif
      // backAction preserves UIKit's button appearance and replaces its tap action.
      // https://developer.apple.com/documentation/uikit/uinavigationitem/backaction
      item.backAction =
        guarded
        ? UIAction { [weak self, weak controller] _ in
          guard let controller,
            let nav = controller.navigationController as? GuardedNavigationController,
            nav.topViewController === controller
          else { return }
          #if DEVELOPMENT
            if self?.seeded("pops-before-back-guard") == true
              || self?.seeded("replays-completed-back") == true
            {
              nav.popViewController(animated: true)
              return
            }
          #endif
          self?.postBack(nav.outlet)
        } : nil
      if nav.topViewController === controller { nav.updatePopGuard() }
    }
  #endif
  #if NATIVE_HINTS
    private func entryController(_ entry: ExactSceneEntry) -> UIViewController {
      if let controller = controllers[entry.visit] {
        controller.view.tag = Int(entry.node)
        return controller
      }
      let controller = UIViewController()
      let content = SceneContent()
      content.host = self
      content.tag = Int(entry.node)
      content.backgroundColor = .systemBackground
      controller.view = content
      if seeded("forces-back-title") { controller.navigationItem.backButtonTitle = "Back" }
      controllers[entry.visit] = controller
      return controller
    }
  #endif
  func layoutEntries() {
    #if DEVELOPMENT && OBSERVATION
      let countCoverWork = argument("--viewport-cover-work") != nil
      #if VIEWPORT
        func readCover() -> Bool {
          if countCoverWork { operationWork["cover-flag-reads", default: 0] += 1 }
          return viewportCover
        }
      #endif
    #endif
    #if NATIVE_HINTS
      let tabbedDelta =
        snapshot?.header.whole == 0
        && snapshot?.entries.contains { $0.presented_stack != 0 } == true
      var orderParents: Set<ObjectIdentifier> = []
    #endif
    for (outlet, nav) in navigation {
      if splitColumnCount(outlet) > 1 {
        layoutSplitColumns(outlet)
        continue
      }
      let placed =
        snapshot?.entries.contains(where: { $0.node == outlet }) == true
          && !seeded("stack-in-own-entry") ? nil : placement(outlet)
      var frame = bounds
      if let (parent, rect) = placed {
        frame = parent.convert(rect, to: self)
        frame.size.width = min(frame.width, max(0, bounds.maxX - frame.minX))
        #if DEVELOPMENT && OBSERVATION
          if countCoverWork { operationWork["placed-outlets", default: 0] += 1 }
        #endif
        #if VIEWPORT
          #if DEVELOPMENT && OBSERVATION
            let cover = readCover()
            if countCoverWork && seeded("repeats-cover-read") { _ = readCover() }
          #else
            let cover = viewportCover
          #endif
          let chrome =
            cover && !seeded("measure-caltrain-home-hidden-bar")
            ? 0 : nav.navigationBar.frame.maxY + nav.view.safeAreaInsets.bottom
          frame.size.height = min(frame.height + chrome, max(0, bounds.maxY - frame.minY))
        #else
          frame.size.height = min(
            frame.height + nav.navigationBar.frame.maxY + nav.view.safeAreaInsets.bottom,
            max(0, bounds.maxY - frame.minY))
        #endif
      }
      #if ROUTED_PAINT
        if installing && !seeded("installs-fallback-parent") {
          if let parent = nav.view.superview { nav.view.frame = convert(frame, to: parent) }
          nav.view.layoutIfNeeded()
          continue
        }
        var target = seeded("lifts-stack-outside-wrapper") ? self : placed?.0 ?? self
        if installing || navigationAncestors[outlet] == nil {
          var backing: UIView?
          #if BACK_GUARDS
            let destination = pendingGuardedPops[outlet] ?? nav.topViewController
          #else
            let destination = nav.topViewController
          #endif
          if !installing, let snapshot = snapshot {
            var ancestors = Set<UInt32>()
            for _ in 0..<(seeded("root-paint-excess-work") ? 16 : 1) {
              var at = Int64(destination?.view.tag ?? 0)
              while at >= 0 {
                let id = UInt32(at)
                ancestors.insert(id)
                at = navigationParent(snapshot, id)
                guard at >= 0, backing == nil,
                  !seeded("lifts-stack-outside-wrapper"),
                  let view = views[UInt32(at)], layers[UInt32(at)] != nil,
                  !view.isDescendant(of: nav.view),
                  view.convert(view.bounds, to: target).contains(placed?.1 ?? bounds),
                  target.isDescendant(of: view) || view.isDescendant(of: target)
                else { continue }
                backing = view
                if !seeded("root-paint-in-front")
                  && (view.isDescendant(of: target) || seeded("root-paint-lifts-scroll"))
                {
                  target = view
                }
              }
            }
            navigationAncestors[outlet] = ancestors
          }
          let clear =
            backing.flatMap { layers[UInt32($0.tag)]?.backgroundColor?.alpha } == 1
            || (backing != nil && seeded("root-paint-clears-nonfill"))
          #if BACK_GUARDS
            let backingEntry =
              seeded("keeps-outgoing-backing") ? nav.topViewController : destination
          #else
            let backingEntry = destination
          #endif
          for entry in nav.viewControllers
          where entry === backingEntry || !seeded("keeps-covered-backing") {
            #if BACK_GUARDS
              if pendingGuardedPops[outlet] != nil && entry === nav.topViewController
                && entry !== backingEntry
              {
                continue
              }
            #endif
            let content = entry.view!
            let clear = clear && entry === backingEntry
            let background: UIColor = clear ? .clear : .systemBackground
            if content.backgroundColor != background { content.backgroundColor = background }
            if content.isOpaque == clear { content.isOpaque = !clear }
          }
          if seeded("root-paint-dropped"), let backing = backing {
            layers[UInt32(backing.tag)]?.isHidden = true
          }
        } else {
          target = nav.view.superview ?? target
        }
      #else
        let target = seeded("lifts-stack-outside-wrapper") ? self : placed?.0 ?? self
      #endif
      if nav.view.superview !== target {
        worked("navigation-insert", outlet)
        #if NATIVE_HINTS
          orderParents.insert(ObjectIdentifier(target))
        #endif
        #if ALERTS
          attachStack(nav, to: target)
        #else
          target.addSubview(nav.view)
        #endif
      }
      nav.view.frame = convert(frame, to: target)
      nav.view.layoutIfNeeded()
    }
    #if NATIVE_HINTS
      if tabbedDelta && orderParents.isEmpty { return }
    #endif
    if !seeded("skips-order"), let snapshot = snapshot {
      for id in mountOrder(snapshot.all) {
        #if NATIVE_HINTS
          if tabbedDelta {
            let parents = [navigation[id]?.view.superview, views[id]?.superview]
            guard
              parents.compactMap({ $0.map(ObjectIdentifier.init) }).contains(
                where: orderParents.contains)
            else { continue }
          }
        #endif
        #if DEVELOPMENT
          if navigation[id]?.view.superview != nil { worked("ordered", id) }
          if views[id]?.superview != nil { worked("ordered", id) }
        #endif
        if let view = views[id] {
          view.superview?.bringSubviewToFront(view)
          #if APPEARANCE
            if let layer = layers[id], !seeded("leaves-loose-paint-behind") {
              view.layer.superlayer?.insertSublayer(layer, below: view.layer)
            }
          #endif
        }
        if splitColumnCount(id) > 1 {
          if let primary = navigation[id]?.view {
            primary.superview?.bringSubviewToFront(primary)
          }
          for sec in splitColumnNavs() where splitColumnOwner(sec)?.outlet == id {
            sec.view.superview?.bringSubviewToFront(sec.view)
          }
        } else if let view = navigation[id]?.view {
          view.superview?.bringSubviewToFront(view)
        }
      }
    }
  }
  #if ALERTS
    func attachStack(
      _ nav: UINavigationController, to target: UIView, owner: UIViewController? = nil
    ) {
      let controller =
        owner
        ?? (sequence(first: target as UIResponder, next: { $0.next }).first {
          $0 is UIViewController
        } as? UIViewController)
      guard let controller = controller, nav.parent !== controller else {
        target.addSubview(nav.view)
        return
      }
      nav.willMove(toParent: nil)
      nav.view.removeFromSuperview()
      nav.removeFromParent()
      controller.addChild(nav)
      target.addSubview(nav.view)
      nav.didMove(toParent: controller)
    }
  #endif
  #if ROUTED_PAINT
    private func navigationParent(_ snapshot: Snapshot, _ id: UInt32) -> Int64 {
      #if DEVELOPMENT
        if argument("--navigation-walk") != nil { operationWork["root-ancestors", default: 0] += 1 }
      #endif
      return snapshot.parent(id)
    }
  #endif
  // Standing animations do not postpone publication.
  func barsMoving() -> Bool {
    func moving(_ l: CALayer) -> Bool {
      let keys = l.animationKeys() ?? []
      let standing =
        !keys.isEmpty && keys.allSatisfy { l.animation(forKey: $0)?.duration == .infinity }
      if !standing, let p = l.presentation(),
        p.opacity != l.opacity || p.position != l.position || p.bounds != l.bounds
          || !CATransform3DEqualToTransform(p.transform, l.transform)
      {
        return true
      }
      return l.sublayers?.contains(where: moving) ?? false
    }
    return navigation.values.contains { moving($0.navigationBar.layer) }
      || splitColumnNavs().contains { moving($0.navigationBar.layer) }
  }
  #if BACK_GUARDS
    func navigationController(
      _ navigationController: UINavigationController, willShow viewController: UIViewController,
      animated: Bool
    ) {
      (navigationController as? GuardedNavigationController)?.expectCompletion(viewController)
    }
  #endif
  func navigationController(
    _ navigationController: UINavigationController, didShow viewController: UIViewController,
    animated: Bool
  ) {
    #if BACK_GUARDS
      let guardedNavigation = navigationController as? GuardedNavigationController
      guardedNavigation?.updatePopGuard()
      defer { guardedNavigation?.expectCompletion(nil) }
    #endif
    if !installing,
      let group = modalNavigation.first(where: { $0.value === navigationController })?.key,
      let modalOutlet = modalGroupOutlet[group]
    {
      let modalEntries = (snapshot?.entries ?? []).filter { $0.modal_group == group }
      guard let top = modalEntries.last, controllers[top.visit] !== viewController else { return }
      guard modalEntries.dropLast().last.map({ controllers[$0.visit] === viewController }) == true
      else {
        refuse("pop destination differs from the previous scene entry; request a whole snapshot")
        return
      }
      #if BACK_GUARDS
        if let guardedNavigation {
          if guardedNavigation.consumeCompletion(viewController) { postBack(modalOutlet) }
          return
        }
      #endif
      postBack(modalOutlet)
      return
    }
    guard !installing else { return }
    let matched: (outlet: UInt32, column: UInt32?)? =
      navigation.first(where: {
        $0.value === navigationController || seeded("ignores-pop-outlet")
      }).map { (outlet: $0.key, column: splitColumnCount($0.key) > 1 ? 0 : nil) }
      ?? splitColumnOwner(navigationController).map { (outlet: $0.outlet, column: $0.column) }
    guard let matched else { return }
    let outlet = matched.outlet
    let entries = entriesForPop(outlet, column: matched.column)
    // Compare the shown platform destination with the entries; the native array is never the stack.
    guard let top = entries.last, controllers[top.visit] !== viewController else { return }
    guard entries.dropLast().last.map({ controllers[$0.visit] === viewController }) == true else {
      refuse("pop destination differs from the previous scene entry; request a whole snapshot")
      return
    }
    #if BACK_GUARDS
      if let guardedNavigation {
        func complete() {
          if guardedNavigation.consumeCompletion(viewController) { postBack(outlet) }
        }
        complete()
        #if DEVELOPMENT
          if seeded("replays-completed-back") { complete() }
        #endif
        return
      }
    #endif
    postBack(outlet)
  }

  private func postBack(_ outlet: UInt32, dismissModal: (UInt64, UInt32)? = nil) {
    #if BACK_GUARDS && DEVELOPMENT
      operationWork["back-deliveries", default: 0] += 1
    #endif
    #if RESIDENT
      hostWitness.delivered()
    #endif
    #if DEVELOPMENT
      if let session = session {
        navigationTrace.append([
          "phase": "didShow", "url": stringBytes { exact_session_url(session, $0) },
        ])
      }
      if let sink = backSink {
        let count = Int(dismissModal?.1 ?? 1)
        for _ in 0..<max(1, count) { sink(seed == "wrong-pop-outlet" ? outlet &+ 1 : outlet) }
        return
      }
    #endif
    guard let session = session else {
      refuse("pop needs an event sink; attach a session")
      return
    }
    let ok =
      dismissModal.map { exact_session_dismiss_modal(session, $0.0, $0.1) }
      ?? exact_session_back(session)
    if !ok { refuse(sessionError()) }
    runPosted()
  }
}

#if BACK_GUARDS
  private final class GuardedNavigationController: UINavigationController {
    let outlet: UInt32

    init(outlet: UInt32) {
      self.outlet = outlet
      super.init(nibName: nil, bundle: nil)
    }

    required init?(coder: NSCoder) { return nil }

    private lazy var edge = PopGuard()
    private lazy var content = PopGuard()
    private weak var completing: UIViewController?

    func expectCompletion(_ destination: UIViewController?) { completing = destination }

    func consumeCompletion(_ destination: UIViewController) -> Bool {
      let expected = completing
      completing = nil
      return expected === destination
    }

    func updatePopGuard() {
      let guarded = topViewController?.navigationItem.backAction != nil
      #if DEVELOPMENT
        if argument("--applier-seed") == "allows-guarded-swipe" { return }
      #endif
      if guarded || interactivePopGestureRecognizer?.delegate is PopGuard {
        edge.update(interactivePopGestureRecognizer, guarded: guarded)
      }
      if #available(iOS 26.0, *),
        guarded || interactiveContentPopGestureRecognizer?.delegate is PopGuard
      {
        content.update(interactiveContentPopGestureRecognizer, guarded: guarded)
      }
    }
  }

  private final class PopGuard: NSObject, UIGestureRecognizerDelegate {
    private weak var platform: UIGestureRecognizerDelegate?

    func update(_ recognizer: UIGestureRecognizer?, guarded: Bool) {
      guard let recognizer else { return }
      if guarded && recognizer.delegate !== self {
        platform = recognizer.delegate
        recognizer.delegate = self
      } else if !guarded && recognizer.delegate === self {
        recognizer.delegate = platform
        platform = nil
      }
    }

    func gestureRecognizerShouldBegin(_ gestureRecognizer: UIGestureRecognizer) -> Bool { false }
  }
#endif
