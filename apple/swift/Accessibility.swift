import UIKit

#if AUTHORED_INERT
  extension SessionView {
    func inertGateProjection(_ scene: Snapshot, _ roots: [UInt32]?) -> (
      [UInt32], (UInt32) -> Bool, (UInt32) -> Bool
    ) {
      guard let roots, !roots.isEmpty else { return ([], scene.inert, scene.inert) }
      let extra = seeded("visits-retained-inert-gates")
      let starts = extra ? scene.all : roots
      var pending = starts.reversed().map { ($0, Optional<Bool>.none) }
      var order: [UInt32] = []
      var resolved: [UInt32: Bool] = [:]
      let repeats = seeded("walks-inert-ancestors")
      #if DEVELOPMENT
        let observation = argument("--observe-status")
        var reads = 0
        var ancestorQueries = 0
      #endif
      func readAncestors(_ id: UInt32) -> Bool {
        #if DEVELOPMENT
          ancestorQueries += 1
        #endif
        return scene.inert(id)
      }
      #if NAVIGATION
        let entries = Set(scene.entries.map(\.node))
      #endif
      while let (id, inherited) = pending.popLast() {
        guard resolved[id] == nil else { continue }
        #if DEVELOPMENT
          reads += 1
        #endif
        guard let node = scene.node(id) else { continue }
        let inert: Bool
        if repeats || inherited == nil {
          inert = readAncestors(id)
        } else if inherited == true || node.flags & SceneFlag.authoredInert != 0 {
          inert = true
        } else {
          #if NAVIGATION
            // UIKit admits push entries only. Entry roots can add scene-owned coverage.
            #if DEVELOPMENT
              reads += 1
            #endif
            let covered: ExactSceneCovered? = scene.row(id, .covered)
            inert = covered?.whole == 1 || (entries.contains(id) && readAncestors(id))
          #else
            inert = false
          #endif
        }
        resolved[id] = inert
        order.append(id)
        #if DEVELOPMENT
          reads += 1
        #endif
        pending.append(contentsOf: scene.children(id).reversed().map { ($0, inert) })
      }
      #if DEVELOPMENT
        if let observation {
          NSLog("Exact status %@ gate-reads %ld %ld", observation, reads, ancestorQueries)
        }
      #endif
      if seeded("misses-inert-gates") { return (order, scene.inert, scene.inert) }
      let effective = { (id: UInt32) in resolved[id] ?? scene.inert(id) }
      #if DEVELOPMENT && STATUS_OBSERVATION
        if seeded("keeps-rehold-gates") {
          return (
            order, effective,
            { id in self.views[id] is UIControl && resolved[id] == true ? false : effective(id) }
          )
        }
      #endif
      return (order, effective, effective)
    }
  }
#endif
#if ACCESSIBILITY
  extension SessionView {
    func authored(_ id: UInt32) -> ExactSceneAuthored? { snapshot?.row(id, .authored) }
    func accessState(_ id: UInt32) -> UInt32 { authored(id)?.state ?? 0 }
    private func accessHidden(_ id: UInt32) -> Bool { accessState(id) & SceneState.hidden != 0 }
    private func accessExposed(_ id: UInt32, in scene: Snapshot) -> Bool {
      scene.node(id) != nil && !scene.inert(id)
        && !(accessHidden(id) && !seeded("hidden-reachable"))
    }
    private func accessReachable(_ id: UInt32, in scene: Snapshot) -> Bool {
      guard accessExposed(id, in: scene), !nativeDialogOwnsAccessibility(id) else { return false }
      var parent = scene.parent(id)
      while parent >= 0 {
        let ancestor = UInt32(parent)
        guard accessExposed(ancestor, in: scene), !nativeDialogOwnsAccessibility(ancestor),
          !scene.role(ancestor).control
        else { return false }
        parent = scene.parent(ancestor)
      }
      return true
    }
    private func clearContainerElements(_ object: NSObject) {
      guard containerAccess.remove(ObjectIdentifier(object)) != nil else { return }
      object.accessibilityElements = nil
      #if TEST_IDENTIFIERS
        setContainerElements(object, nil, forAutomation: true)
      #endif
    }
    func resetRecycledAccess(_ id: UInt32, _ view: UIView) {
      accessObjects.removeValue(forKey: id)
      presentedStates.removeValue(forKey: id)
      liveRegionCadence.removeValue(forKey: id)
      view.accessibilityContainerType = .none
      view.accessibilityViewIsModal = false
    }
    /// Debounces rapid streaming live-region announcements so 60 tokens/s updates
    /// announce on sentence boundaries, completion, or >= 350ms settle intervals.
    func shouldAnnounceLiveText(
      _ id: UInt32, _ text: String, settled: Bool, now: TimeInterval
    ) -> Bool {
      guard !text.isEmpty else { return false }
      let previous = liveRegionCadence[id]
      if previous?.1 == text { return false }
      let boundary = text.last.map { ".!?\n".contains($0) } ?? false
      let elapsed = previous.map { now - $0.0 } ?? 1.0
      guard settled || boundary || elapsed >= 0.35 else { return false }
      liveRegionCadence[id] = (now, text)
      return true
    }
    func accessValue(_ id: UInt32) -> Float { Float(authored(id)?.value ?? 0) / 1_000_000 }
    func progressType(_ n: ExactSceneNode) -> UIView.Type? {
      guard n.kind == SceneKind.progress.rawValue else { return nil }
      return accessState(n.node) & SceneState.valued != 0
        ? UIProgressView.self : UIActivityIndicatorView.self
    }
    func recreatesOnState(_ id: UInt32) -> Bool {
      guard seeded("recreates-on-state"), views[id] != nil else { return false }
      return presentedStates[id].map { $0 != accessState(id) } ?? false
    }
    func presentAccess(_ view: UIView, _ id: UInt32, inert: @autoclosure () -> Bool? = nil) {
      guard let snapshot = snapshot, let n = snapshot.node(id) else { return }
      let role = snapshot.role(id)
      let state = accessState(id)
      presentedStates[id] = state
      var traits = role.access?.traits ?? role.traits
      if !seeded("tab-without-selected") { traits.formUnion(stateTraits(state)) }
      if n.flags & SceneFlag.disabled != 0 && !seeded("drops-disabled-trait") {
        traits.insert(.notEnabled)
      }
      var cachedName: String?
      func resolvedName() -> String {
        if let cachedName { return cachedName }
        let value = snapshot.name(id)
        cachedName = value
        return value
      }
      if let bar = view as? UIProgressView {
        if !(seeded("progress-keeps-value") && bar.progress != 0) {
          bar.setProgress(accessValue(id), animated: false)
        }
      } else if let spinner = view as? UIActivityIndicatorView {
        // UIKit's own name, "In progress", where the author gave none; no trait.
        traits = []
        let name = resolvedName()
        spinner.accessibilityLabel = name.isEmpty ? nil : name
        if !spinner.isAnimating { spinner.startAnimating() }
      }
      view.accessibilityTraits = traits
      view.semanticContentAttribute =
        n.flags & SceneFlag.layoutRtl != 0 ? .forceRightToLeft : .unspecified
      #if STATUS_ANNOUNCEMENTS
        if role == .status && resolvedName().isEmpty { view.accessibilityLabel = snapshot.text(id) }
      #endif
      if let access = role.access, !access.element {
        let silent = access.container == .none && access.traits.isEmpty && !access.modal
        let active = !silent && !(access.named && resolvedName().isEmpty)
        view.isAccessibilityElement = active ? seeded("container-swallows") : false
        view.accessibilityContainerType = active ? access.container : .none
        view.accessibilityViewIsModal = active && access.modal && !seeded("dialog-behind-reachable")
        if !active {
          clearContainerElements(view)
        } else {
          containerAccess.insert(ObjectIdentifier(view))
        }
      } else {
        if containerAccess.contains(ObjectIdentifier(view)) {
          view.accessibilityContainerType = .none
          view.accessibilityViewIsModal = false
          clearContainerElements(view)
        }
      }
      #if !ACCESSIBILITY_HIDDEN
        view.accessibilityElementsHidden =
          (inert() ?? snapshot.inert(id))
          || (state & SceneState.hidden != 0 && !seeded("hidden-reachable"))
      #endif
    }
    func accessibleTree(_ root: UInt32?, forAutomation: Bool = false) -> [Any] {
      guard let snapshot = snapshot else { return [] }
      let scoped = !seeded("dialog-behind-reachable")
      var modal: Any?
      func modalScoped(_ elements: [Any]) -> [Any] {
        guard scoped,
          let top = elements.last(where: { ($0 as? NSObject)?.accessibilityViewIsModal == true })
        else { return elements }
        return [top]
      }
      func accessContent(_ ids: [UInt32]) -> [Any] {
        ids.flatMap { id -> [Any] in
          guard accessExposed(id, in: snapshot) else { return [] }
          let role = snapshot.role(id)
          let children = { accessContent(snapshot.children(id)) }
          if role == .status && seeded("omits-released-status") { return [] }
          // UIKit owns the presented subtree. A sheet asks for its own contents.
          if nativeDialogOwnsAccessibility(id) { return id == root ? children() : [] }
          if role == .none {
            #if TEST_IDENTIFIERS
              if let identified = identifiedContainer(
                id, forAutomation: forAutomation, children: children)
              {
                return identified
              }
            #endif
            return children()
          }
          #if LANDMARKS
            // https://developer.apple.com/documentation/uikit/uiaccessibilitycontainertype/landmark
            if role == .region && seeded("region-flattens") { return children() }
          #endif
          if let access = role.access, !access.element {
            let name = snapshot.name(id)
            let silent = access.container == .none && access.traits.isEmpty && !access.modal
            if silent || (access.named && name.isEmpty) {
              #if TEST_IDENTIFIERS
                if let identified = identifiedContainer(
                  id, forAutomation: forAutomation, children: children)
                {
                  return identified
                }
              #endif
              return children()
            }
            if let view = views[id] {
              if view.accessibilityViewIsModal { modal = view }
              let kids = modalScoped(children())
              containerAccess.insert(ObjectIdentifier(view))
              #if TEST_IDENTIFIERS
                setContainerElements(view, kids, forAutomation: forAutomation)
              #else
                view.accessibilityElements = kids
              #endif
              return [view]
            }
            guard let container = accessObject(id) else { return children() }
            container.isAccessibilityElement = seeded("container-swallows")
            container.accessibilityLabel = name
            container.accessibilityTraits = access.traits
            container.accessibilityValue = nil
            container.accessibilityContainerType = access.container
            container.accessibilityViewIsModal = access.modal && !seeded("dialog-behind-reachable")
            if container.accessibilityViewIsModal { modal = container }
            let kids = modalScoped(children())
            #if TEST_IDENTIFIERS
              setContainerElements(container, kids, forAutomation: forAutomation)
            #else
              container.accessibilityElements = kids
            #endif
            return [container]
          }
          let element: NSObject
          if let view = views[id] {
            element = view
          } else {
            guard let synthesized = accessObject(id) else { return [] }
            let state = accessState(id)
            synthesized.isAccessibilityElement = true
            synthesized.accessibilityLabel = snapshot.name(id)
            #if STATUS_ANNOUNCEMENTS
              if role == .status && synthesized.accessibilityLabel == "" {
                synthesized.accessibilityLabel = snapshot.text(id)
              }
            #endif
            synthesized.accessibilityTraits = (role.access?.traits ?? role.traits).union(
              stateTraits(state))
            synthesized.accessibilityValue =
              role.access?.percent == true && state & SceneState.valued != 0
              ? NumberFormatter.localizedString(
                from: NSNumber(value: accessValue(id)), number: .percent)
              : nil
            synthesized.accessibilityContainerType = .none
            synthesized.accessibilityViewIsModal = false
            clearContainerElements(synthesized)
            element = synthesized
          }
          #if TEST_IDENTIFIERS
            if forAutomation && role.control {
              setContainerElements(element, children(), forAutomation: true)
            }
          #endif
          #if STATUS_OBSERVATION
            if role == .status && !forAutomation && seeded("duplicates-voiceover-status") {
              return [element, element]
            }
          #endif
          return [element] + (role.control ? [] : children())
        }
      }
      let content = accessContent(
        root.map { [$0] } ?? snapshot.all.filter { snapshot.parent($0) < 0 })
      if let modal = modal, scoped { return [modal] }
      return content
    }
    private func nativeDialogOwnsAccessibility(_ id: UInt32) -> Bool {
      #if ALERTS
        return dialogues.row(id)?.commanded == 1 && !seeded("closed-dialog-reachable")
      #else
        return false
      #endif
    }
    /// Keep the object that speaks for a viewless node across changes to its state.
    func accessObject(_ id: UInt32) -> UIAccessibilityElement? {
      guard let snapshot = snapshot, let n = snapshot.node(id), let (parent, frame) = placement(id)
      else { return nil }
      let held = accessObjects[id].flatMap { $0.0 == n.generation ? $0.1 : nil }
      let element = held ?? UIAccessibilityElement(accessibilityContainer: parent)
      accessObjects[id] = (n.generation, element)
      element.accessibilityContainer = parent
      element.accessibilityFrameInContainerSpace = frame
      #if TEST_IDENTIFIERS
        element.accessibilityIdentifier = testIdentifier(id) ?? String(id)
      #else
        element.accessibilityIdentifier = String(id)
      #endif
      return element
    }
    func announceModal() {
      guard let snapshot = snapshot, openModal != nil || snapshot.hasModal else { return }
      let open = snapshot.order.last {
        snapshot.role($0).access?.modal == true && accessReachable($0, in: snapshot)
      }
      guard open != openModal else { return }
      openModal = open
      let argument = open.flatMap { id in
        accessibleTree(nil).first { object in
          if let view = object as? UIView { return view === views[id] }
          if let element = object as? UIAccessibilityElement {
            return element === accessObjects[id]?.1
          }
          return false
        }
      }
      let announced = seeded("modal-without-name") ? nil : argument
      UIAccessibility.post(notification: .screenChanged, argument: announced)
      #if DEVELOPMENT
        announcements.append([
          "notification": "screenChanged",
          "label": (announced as? NSObject)?.accessibilityLabel ?? "",
        ])
      #endif
    }
    #if STATUS_ANNOUNCEMENTS
      func statusProjection(
        _ scene: Snapshot, _ revision: Revision, moved: [UInt32], entries: [UInt32], inert: [UInt32]
      ) -> ([UInt32]) -> Void {
        let inputs =
          revision.nodes.map(\.node) + revision.roles.map(\.node) + revision.texts.map(\.node)
        let gates = revision.roles.filter { row in
          (row.state & SceneState.hidden != 0) != accessHidden(row.node)
            || SceneRole(rawValue: row.role)?.control != scene.role(row.node).control
        }.map(\.node)
        let removedGates = revision.removals.compactMap { row -> UInt32? in
          guard let id = UInt32(exactly: row.key) else { return nil }
          return row.table == SceneTable.authored.rawValue
            && (accessHidden(id) || scene.role(id).control) ? id : nil
        }
        #if NAV_CHROME
          let coverage =
            revision.covered.map(\.node)
            + revision.removals.compactMap {
              $0.table == SceneTable.covered.rawValue ? UInt32(exactly: $0.key) : nil
            }
        #else
          let coverage: [UInt32] = []
        #endif
        let roots = moved + entries + gates + removedGates + coverage
        func candidates(_ affected: [UInt32]) -> [UInt32] {
          var seen = Set<UInt32>()
          return (inputs + affected).filter { seen.insert($0).inserted }
        }
        func status(_ id: UInt32) -> (UInt32, String)? {
          guard let node = scene.node(id), scene.role(id) == .status else { return nil }
          if !seeded("status-ignores-exposure") {
            guard accessExposed(id, in: scene) else { return nil }
            var parent = scene.parent(id)
            while parent >= 0 {
              let ancestor = UInt32(parent)
              guard !accessHidden(ancestor) || seeded("hidden-reachable"),
                !scene.role(ancestor).control
              else { return nil }
              #if ALERTS
                if nativeDialogOwnsAccessibility(ancestor)
                  && !seeded("announces-closed-dialog-status")
                {
                  guard let controller = dialogues.controllers[ancestor],
                    !(controller is UIAlertController),
                    controller.presentingViewController != nil, !controller.isBeingDismissed,
                    controller.viewIfLoaded?.window != nil
                  else { return nil }
                }
              #endif
              parent = scene.parent(ancestor)
            }
          }
          return (node.generation, scene.text(id))
        }
        let before = scene.subtree(roots)
        #if AUTHORED_INERT
          let tracksInert = !seeded("misses-inert-status")
          let beforeInert = tracksInert && !inert.isEmpty ? scene.subtree(inert) : []
          let previous = candidates(beforeInert.isEmpty ? before : before + beforeInert)
        #else
          let previous = candidates(before)
        #endif
        let prior = Dictionary(
          uniqueKeysWithValues: previous.compactMap { id in status(id).map { (id, $0) } })
        return { inertNodes in
          let repeatStatus = self.seeded("status-posts-every-revision")
          let after = scene.subtree(roots)
          #if AUTHORED_INERT
            let scope = tracksInert && !inertNodes.isEmpty ? after + inertNodes : after
          #else
            let scope = after
          #endif
          let visits = repeatStatus ? scene.all : candidates(scope)
          #if DEVELOPMENT || STATUS_OBSERVATION
            let observation = argument("--observe-status")
          #endif
          #if STATUS_OBSERVATION
            if let observation { self.observeStatusProjection(observation) }
          #endif
          #if DEVELOPMENT
            if let observation {
              #if AUTHORED_INERT
                NSLog(
                  "Exact status %@ work %ld %ld %ld %ld %ld", observation, inputs.count,
                  before.count + beforeInert.count, previous.count, scope.count, visits.count)
                NSLog(
                  "Exact status %@ inert %ld", observation, beforeInert.count + inertNodes.count)
              #else
                NSLog(
                  "Exact status %@ work %ld %ld %ld %ld %ld", observation, inputs.count,
                  before.count, previous.count, after.count, visits.count)
              #endif
            }
          #endif
          // What changed is read against the scene held before; what is announced goes
          // in the applied scene's order, whichever row named it. An id says which node
          // and never which is announced first.
          let changed = visits.compactMap { id -> (UInt32, String)? in
            guard let (generation, text) = status(id), !text.isEmpty,
              repeatStatus || prior[id]?.0 != generation || prior[id]?.1 != text
            else { return nil }
            return (id, text)
          }
          // One status needs no order; of several, each is placed.
          let placed = changed.map { (changed.count < 2 ? 0 : scene.place($0.0) ?? Int.max, $0.1) }
          for (_, text) in placed.sorted(by: { $0.0 < $1.0 }) {
            let attributes: [NSAttributedString.Key: Any] =
              if #available(iOS 17, *) {
                [.accessibilitySpeechAnnouncementPriority: UIAccessibilityPriority.low]
              } else {
                [.accessibilitySpeechQueueAnnouncement: true]
              }
            #if STATUS_OBSERVATION && !STATUS_POST_OMITTED
              UIAccessibility.post(
                notification: .announcement,
                argument: self.observeStatusArgument(observation, text, attributes))
            #elseif !STATUS_POST_OMITTED
              UIAccessibility.post(
                notification: .announcement,
                argument: NSAttributedString(string: text, attributes: attributes))
              #if DEVELOPMENT
                if let observation { NSLog("Exact status %@ post %@", observation, text) }
              #endif
            #endif
          }
        }
      }
    #endif
    #if ACCESSIBILITY_HIDDEN
      func hiddenProjection(_ scene: Snapshot, _ revision: Revision) -> (
        (UInt32, ((UInt32) -> Bool)?) -> Void, () -> Void
      ) {
        let changed =
          revision.roles.filter { ($0.state & SceneState.hidden != 0) != accessHidden($0.node) }
          .map(\.node)
          + revision.removals.compactMap {
            guard $0.table == SceneTable.authored.rawValue, let id = UInt32(exactly: $0.key) else {
              return nil
            }
            return accessHidden(id) ? id : nil
          }
        var resolved: [Int64: Bool] = [-1: false]
        var projected = Set<UInt32>()
        func concealed(_ id: Int64) -> Bool {
          if let known = resolved[id] { return known }
          worked("hidden-read", UInt32(id))
          let hidden = accessHidden(UInt32(id)) || concealed(scene.parent(id))
          resolved[id] = hidden
          return hidden
        }
        func project(_ id: UInt32, _ inert: ((UInt32) -> Bool)? = nil) -> Bool {
          guard projected.insert(id).inserted else { return false }
          guard let view = views[id] else { return true }
          let hidden =
            (inert?(id) ?? scene.inert(id)) || (!seeded("hidden-reachable") && concealed(Int64(id)))
          if view.accessibilityElementsHidden != hidden {
            view.accessibilityElementsHidden = hidden
          }
          return true
        }
        return (
          { _ = project($0, $1) },
          {
            let revisit = self.seeded("hidden-rewalks-mounted")
            var pending = self.seeded("hidden-visits-retained") ? scene.all : changed
            while let id = pending.popLast() {
              self.worked("hidden-visit", id)
              if project(id) || revisit { pending.append(contentsOf: scene.children(id)) }
            }
          }
        )
      }
    #endif
  }
#endif
