import UIKit

extension SessionView: UINavigationControllerDelegate {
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
      for entry in entries where entry.outlet != 0 && (!tabbed || entry.presented_stack != 0) {
        groups[entry.outlet, default: []].append(entry)
      }
      return groups
    #else
      var outlet: UInt32 = 0
      var groups: [UInt32: [ExactSceneEntry]] = [:]
      for entry in snapshot?.entries ?? [] {
        if entry.node != 0 { outlet = entry.outlet }
        groups[outlet, default: []].append(entry)
      }
      return groups
    #endif
  }
  func entriesForPop(_ outlet: UInt32) -> [ExactSceneEntry] {
    entryGroups()[outlet] ?? []
  }
  func entryContent(_ entry: ExactSceneEntry) -> CGRect {
    #if NAV_CHROME
      return chromeRect(entry)
    #else
      return navigation[entry.outlet]?.topViewController?.view.safeAreaLayoutGuide.layoutFrame
        ?? bounds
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
    var stacks: [UInt32: [UIViewController]] = [:]
    for (outlet, group) in entryGroups() {
      for entry in group {
        #if NATIVE_HINTS
          let controller = entryController(entry)
        #else
          let controller = controllers[entry.visit] ?? UIViewController()
          if controllers[entry.visit] == nil {
            let content = SceneContent()
            content.host = self
            content.tag = Int(entry.node)
            controller.view = content
            controller.view.backgroundColor = .systemBackground
          }
          controller.view.tag = Int(entry.node)
          controllers[entry.visit] = controller
        #endif
        stacks[outlet, default: []].append(controller)
      }
    }
    for (outlet, nav) in navigation {
      #if BACK_GUARDS
        if let outgoing = nav.topViewController, outgoing.navigationItem.backAction != nil,
          let layer = outgoing.viewIfLoaded?.layer,
          departingLayers.contains(layer),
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
      #if BACK_GUARDS && RESIDENT
        let nav =
          navigation[outlet]
          ?? (usesBackGuards
            ? GuardedNavigationController(outlet: outlet) : UINavigationController())
      #elseif BACK_GUARDS
        let nav = navigation[outlet] ?? GuardedNavigationController(outlet: outlet)
      #else
        let nav = navigation[outlet] ?? UINavigationController()
      #endif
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
      if nav.viewControllers != stack {
        #if NATIVE_HINTS && DEVELOPMENT
          worked("navigation-stack", outlet)
        #endif
        nav.setViewControllers(stack, animated: false)
      }
      nav.view.layoutIfNeeded()
    }
    layoutEntries()
    for visit in Array(controllers.keys) where !entries.contains(where: { $0.visit == visit }) {
      controllers.removeValue(forKey: visit)
    }
  }
  #if BACK_GUARDS
    func finishGuardedPops() {
      let pops = pendingGuardedPops
      pendingGuardedPops.removeAll()
      for outlet in pops.keys {
        guard let nav = navigation[outlet] else { continue }
        nav.popViewController(animated: true)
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

    func retireNavigationView(_ view: UIView) {
      let departing = keepsDepartingAttachment(view.layer)
      #if IMAGES
        (view as? SceneImageView)?.retireImage(keepingDisplay: departing)
      #endif
      if !departing { view.removeFromSuperview() }
    }

    // Called once for each attachment removed from the session's dictionaries.
    func keepsDepartingAttachment(_ layer: CALayer) -> Bool {
      #if DEVELOPMENT
        if !departingLayers.isEmpty {
          worked("back-pop-removed-attachment", 0)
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
        let index = Int(entry.stackOrder)
        guard rows.indices.contains(index) else { return true }
        let old = rows[index]
        #if NATIVE_HINTS
          if old.presented_stack != entry.presented_stack { return true }
        #endif
        return old.visit != entry.visit || old.node != entry.node || old.outlet != entry.outlet
          || old.presentation != entry.presentation || old.route != entry.route
          || old.stackOrder != entry.stackOrder || old.backGuarded == entry.backGuarded
      }
    }

    func applyBackGuards(_ entries: UnsafeBufferPointer<ExactSceneEntry>) {
      #if DEVELOPMENT
        let started = CACurrentMediaTime()
        operationWork["back-guard-rows"] = entries.count
        defer {
          operationWork["back-guard-ns"] = Int((CACurrentMediaTime() - started) * 1_000_000_000)
        }
      #endif
      entries.forEach(updateBackGuard)
    }

    private func updateBackGuard(_ entry: ExactSceneEntry) {
      #if DEVELOPMENT
        worked("back-guard-check", entry.node)
      #endif
      guard let controller = controllers[entry.visit],
        let nav = navigation[entry.outlet] as? GuardedNavigationController
      else { return }
      let item = controller.navigationItem
      let guarded = entry.backGuarded && nav.viewControllers.first !== controller
      guard (item.backAction != nil) != guarded else { return }
      #if DEVELOPMENT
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
      let placed =
        snapshot?.entries.contains(where: { $0.node == outlet }) == true ? nil : placement(outlet)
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
          #else
            let cover = viewportCover
          #endif
          let chrome =
            cover ? 0 : nav.navigationBar.frame.maxY + nav.view.safeAreaInsets.bottom
          frame.size.height = min(frame.height + chrome, max(0, bounds.maxY - frame.minY))
        #else
          frame.size.height = min(
            frame.height + nav.navigationBar.frame.maxY + nav.view.safeAreaInsets.bottom,
            max(0, bounds.maxY - frame.minY))
        #endif
      }
      #if ROUTED_PAINT
        if installing {
          if let parent = nav.view.superview { nav.view.frame = convert(frame, to: parent) }
          nav.view.layoutIfNeeded()
          continue
        }
        var target = placed?.0 ?? self
        if installing || navigationAncestors[outlet] == nil {
          var backing: UIView?
          #if BACK_GUARDS
            let destination = pendingGuardedPops[outlet] ?? nav.topViewController
          #else
            let destination = nav.topViewController
          #endif
          if !installing, let snapshot = snapshot {
            var ancestors = Set<UInt32>()
            var at = Int64(destination?.view.tag ?? 0)
            while at >= 0 {
              let id = UInt32(at)
              ancestors.insert(id)
              at = navigationParent(snapshot, id)
              guard at >= 0, backing == nil,
                let view = views[UInt32(at)], layers[UInt32(at)] != nil,
                !view.isDescendant(of: nav.view),
                view.convert(view.bounds, to: target).contains(placed?.1 ?? bounds),
                target.isDescendant(of: view) || view.isDescendant(of: target)
              else { continue }
              backing = view
              if view.isDescendant(of: target) {
                target = view
              }
            }
            navigationAncestors[outlet] = ancestors
          }
          let clear = backing.flatMap { layers[UInt32($0.tag)]?.backgroundColor?.alpha } == 1
          let backingEntry = destination
          for entry in nav.viewControllers {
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
        } else {
          target = nav.view.superview ?? target
        }
      #else
        let target = placed?.0 ?? self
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
    if let snapshot = snapshot {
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
        if let view = navigation[id]?.view { view.superview?.bringSubviewToFront(view) }
        if let view = views[id] {
          view.superview?.bringSubviewToFront(view)
          #if APPEARANCE
            if let layer = layers[id] {
              view.layer.superlayer?.insertSublayer(layer, below: view.layer)
            }
          #endif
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
    guard !installing,
      let outlet = navigation.first(where: { $0.value === navigationController })?.key
    else { return }
    let entries = entriesForPop(outlet)
    // Compare the shown platform destination with the entries; the native array is never the stack.
    guard let top = entries.last, controllers[top.visit] !== viewController else { return }
    guard entries.dropLast().last.map({ controllers[$0.visit] === viewController }) == true else {
      refuse("pop destination differs from the previous scene entry; request a whole snapshot")
      return
    }
    #if BACK_GUARDS
      if let guardedNavigation {
        if guardedNavigation.consumeCompletion(viewController) { postBack(outlet) }
        return
      }
    #endif
    postBack(outlet)
  }

  private func postBack(_ outlet: UInt32) {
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
        sink(outlet)
        return
      }
    #endif
    guard let session = session else {
      refuse("pop needs an event sink; attach a session")
      return
    }
    if !exact_session_back(session) { refuse(sessionError()) }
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
