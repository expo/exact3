import UIKit

// UIKit owns the live presentation. The scene owns its words, actions and invoker targets.
enum AlertClose {
  case immediate, afterPostedTurn
}
typealias AlertDelivery = (NativeTarget, @escaping (AlertClose) -> Void) -> Bool
final class DialogHost: NSObject, UIAdaptivePresentationControllerDelegate {
  weak var host: SessionView?
  let storage = UIView()
  var controllers: [UInt32: UIViewController] = [:]
  #if DEVELOPMENT || ACCEPTANCE
    var handlerPresentations: [Bool] = []
  #endif
  var handlers: [UInt32: (AlertDelivery) -> Void] = [:]
  #if TEST_IDENTIFIERS
    private var identifierActions: [UInt32: UIAlertAction] = [:]
    func setTestIdentifier(_ node: UInt32, _ identifier: String?) {
      guard host?.seeded("drops-alert-identifier") != true else { return }
      identifierActions[node]?.accessibilityIdentifier = identifier
    }
  #endif
  var actionShapes: [UInt32: [String]] = [:]
  var pending: (UInt64, UInt32)?
  private var pendingCascaded: UInt64?
  var request: UInt64 = 0
  private var deferredRetirements: [NativeTarget] = []
  private var presented: [UInt32: NativeTarget] = [:]
  private var presentedSeq: [UInt32: UInt64] = [:]
  private var nextSeq: UInt64 = 0
  private var controllerIDs: [ObjectIdentifier: UInt32] = [:]
  private func setController(_ id: UInt32, _ vc: UIViewController?) {
    if let old = controllers[id] { controllerIDs.removeValue(forKey: ObjectIdentifier(old)) }
    controllers[id] = vc
    if let vc { controllerIDs[ObjectIdentifier(vc)] = id }
  }
  @discardableResult private func removeController(_ id: UInt32) -> UIViewController? {
    guard let old = controllers.removeValue(forKey: id) else { return nil }
    controllerIDs.removeValue(forKey: ObjectIdentifier(old))
    return old
  }
  @discardableResult private func takePresented(_ id: UInt32) -> NativeTarget? {
    presentedSeq.removeValue(forKey: id)
    return presented.removeValue(forKey: id)
  }
  private func rawChain() -> [(UInt32, UIViewController)] {
    guard let first = hostController()?.presentedViewController else { return [] }
    return sequence(first: first) { $0.presentedViewController }.compactMap { vc in
      controllerIDs[ObjectIdentifier(vc)].map { ($0, vc) }
    }
  }
  private func presentedChain() -> [UInt32] {
    rawChain().compactMap { id, vc in !vc.isBeingDismissed && presented[id] != nil ? id : nil }
  }
  private func reconcilePresented(report: Bool = false) {
    guard !presented.isEmpty else { return }
    let live = Set(rawChain().map(\.0))
    let detached = presented.keys
      .filter {
        !live.contains($0) && pending?.1 != $0 && controllers[$0]?.isBeingPresented != true
      }
      .sorted { (presentedSeq[$0] ?? 0) > (presentedSeq[$1] ?? 0) }
      .compactMap { id -> NativeTarget? in
        sheetInvokers[id] = nil
        return takePresented(id)
      }
    guard !detached.isEmpty else { return }
    for target in detached { retire(target) }
    if report { reportStack() } else { noteRetiredPresentation() }
  }
  #if DIALOG_COMMANDS
    private var retiredPresentation = false
    #if DEVELOPMENT
      private var commandReadings: [[String: Any]] = []
      private var stackReadings: [[Double]] = []
      private var stackReports: [Int]?
      private var duplicateAfterPresentation: UInt32?

      private func writeReadings(_ readings: [Any], _ witness: String) {
        do {
          let documents = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
          let bytes = try JSONSerialization.data(withJSONObject: readings)
          try bytes.write(to: documents.appendingPathComponent(witness), options: .atomic)
        } catch { host?.refuse("dialog command witness could not write its readings: \(error)") }
      }

      func readCommandWork(
        _ witness: String, _ revision: UInt64, calls: Int, commands: Int = 0,
        checks: Int = 0, reports: [Int] = [], micros: Double = 0
      ) {
        commandReadings.append([
          "applied": host?.snapshot?.header.revision == revision,
          "commands": commands, "acknowledgements": calls, "checks": checks, "reports": reports,
          "micros": micros,
          "back_deliveries": host?.operationWork["back-deliveries"] ?? 0,
          "guard_checks": host?.revisionWork["back-guard-check"]?.count ?? 0,
          "guard_updates": host?.revisionWork["back-guard-update"]?.count ?? 0,
          "guard_rows": host?.operationWork["back-guard-rows"] ?? 0,
          "guard_stack": host?.revisionWork["back-guard-stack"]?.count ?? 0,
          "guard_retained": host?.snapshot?.entries.count ?? 0,
          "guard_micros": Double(host?.operationWork["back-guard-ns"] ?? 0) / 1000,
          "pop_visits": host?.revisionWork["back-pop-visit"]?.count ?? 0,
          "pop_staged": host?.revisionWork["back-pop-staged"]?.count ?? 0,
          "pop_attachments": host?.revisionWork["back-pop-attachment"]?.count ?? 0,
          "pop_removed_attachments": host?.revisionWork["back-pop-removed-attachment"]?.count ?? 0,
          "pop_layer_reads": host?.revisionWork["back-pop-layer-read"]?.count ?? 0,
          "pop_retire_micros": Double(
            host?.revisionWork["back-pop-retire-ns"]?.reduce(0) { $0 + Int($1) } ?? 0) / 1000,
          "guard_pop_ms": host?.revisionWork["back-pop-ms"]?.first ?? 0,
        ])
        writeReadings(commandReadings, witness)
      }

      private func repeatPresentation(_ id: UInt32, _ first: UIViewController) {
        guard duplicateAfterPresentation == id else { return }
        duplicateAfterPresentation = nil
        DispatchQueue.main.async { [weak self, weak first] in
          guard let self, let first, self.controllers[id] === first,
            first.presentingViewController != nil, let duplicate = self.make(id),
            let witness = argument("--dialog-command-witness"),
            let reading = self.commandReadings.indices.last
          else { return }
          self.setController(id, duplicate)
          self.show(id)
          self.commandReadings[reading]["duplicated"] =
            first.presentingViewController != nil && duplicate.presentingViewController != nil
          self.writeReadings(self.commandReadings, witness)
        }
      }
    #endif

    func acknowledge(_ session: UnsafeMutableRawPointer, _ ack: inout ExactSceneAcknowledgement)
      -> Bool
    {
      #if DEVELOPMENT
        let witness = argument("--dialog-command-witness")
        let start = CACurrentMediaTime()
        var checks = 0
        if witness != nil { stackReports = [] }
      #endif
      var commands: [(UInt32, Bool)] = []
      let accepted = withUnsafeMutablePointer(to: &commands) { buffer in
        takeDialogCommands(session, &ack, buffer) { context, node, show in
          context!.assumingMemoryBound(to: [(UInt32, Bool)].self).pointee.append((node, show))
        }
      }
      guard accepted else { return false }
      #if DEVELOPMENT
        defer {
          if let witness, let reports = stackReports {
            readCommandWork(
              witness, ack.revision, calls: 1, commands: commands.count, checks: checks,
              reports: reports, micros: (CACurrentMediaTime() - start) * 1_000_000)
            stackReports = nil
          }
        }
        if host?.seeded("walks-retained-dialog-nodes") == true {
          for id in host?.snapshot?.all ?? [] {
            _ = row(id)
            checks += 1
          }
        }
      #endif
      reconcilePresented()
      publishRetiredStack()
      for (node, opens) in commands {
        #if DEVELOPMENT
          checks += 1
          if host?.seeded("drops-dialog-command") == true { continue }
        #endif
        guard row(node) != nil else {
          #if DEVELOPMENT
            host?.refuse(
              "\(opens ? "ShowModal" : "Close") target \(node) is not a dialog in the applied revision"
            )
          #endif
          continue
        }
        if opens {
          guard presented[node] == nil else { continue }
          #if DEVELOPMENT
            if host?.seeded("presents-dialog-twice") == true { duplicateAfterPresentation = node }
          #endif
          show(node)
        } else if presented[node] != nil {
          #if DEVELOPMENT
            if host?.seeded("ignores-dialog-close") == true { continue }
          #endif
          close(node, timing: .afterPostedTurn)
        }
      }
      return true
    }

    private func noteRetiredPresentation() { retiredPresentation = true }

    func publishRetiredStack() {
      if retiredPresentation {
        retiredPresentation = false
        reportStack()
      }
    }

    private func reportStack() {
      retiredPresentation = false
      guard let session = host?.session else { return }
      #if DEVELOPMENT
        if host?.seeded("keeps-dialog-stack-private") == true { return }
        let witness = argument("--dialog-stack-witness")
        let started = CACurrentMediaTime()
        var comparisons = 0
      #endif
      var open = presentedChain()
      #if DEVELOPMENT
        if host?.seeded("sorts-dialog-stack") == true {
          let positions = Dictionary(uniqueKeysWithValues: open.enumerated().map { ($1, $0) })
          open = open.reversed().sorted {
            comparisons += 1
            return positions[$0]! < positions[$1]!
          }
        }
        if host?.seeded("empties-dialog-stack-at-bridge") == true {
          publishDialogStack(session, nil, 0)
        } else {
          open.withUnsafeBufferPointer { publishDialogStack(session, $0.baseAddress, $0.count) }
        }
        stackReports?.append(open.count)
        if let witness {
          stackReadings.append([
            Double(open.count), Double(open.count + comparisons),
            (CACurrentMediaTime() - started) * 1_000_000,
          ])
          writeReadings(stackReadings, witness)
        }
      #else
        open.withUnsafeBufferPointer { publishDialogStack(session, $0.baseAddress, $0.count) }
      #endif
    }
  #else
    @inline(__always) private func noteRetiredPresentation() {}
    @inline(__always) func publishRetiredStack() {}
    @inline(__always) private func reportStack() {}
  #endif
  private var sheetInvokers: [UInt32: (UInt32, UInt32)] = [:]
  var moving: Bool { controllers.values.contains { $0.isBeingPresented || $0.isBeingDismissed } }
  init(_ host: SessionView) { self.host = host }
  func row(_ id: UInt32) -> ExactSceneDialog? {
    guard let r: ExactSceneDialog = host?.snapshot?.row(id, .dialog),
      r.commanded != 0 || host?.seeded("steals-inline-dialog") == true
    else { return nil }
    return r
  }
  func text(_ id: UInt32) -> String {
    guard let s = host?.snapshot else { return "" }
    return stringBytes {
      exact_snapshot_side_text(s.raw, SceneTable.dialog.rawValue, UInt64(id), $0)
    }
  }
  func parts(_ id: UInt32) -> [ExactSceneDialogPart] {
    guard let s = host?.snapshot else { return [] }
    #if DIALOG_COMMANDS
      let nodes = s.subtree([id])
    #else
      let nodes = s.all
    #endif
    return nodes.compactMap { s.row($0, .dialogpart) as ExactSceneDialogPart? }.filter {
      $0.owner == id
    }
  }
  func parent(_ id: UInt32) -> UIView? {
    guard let r = row(id) else { return nil }
    return r.kind == 1 || r.kind == 3 ? controllers[id]?.view ?? storage : storage
  }
  func hostController() -> UIViewController? {
    guard let host = host else { return nil }
    var responder: UIResponder? = host
    while responder != nil && !(responder is UIViewController) { responder = responder?.next }
    return responder as? UIViewController
  }
  func coversAccessibility(of presenter: UIViewController?) -> Bool {
    guard let presented = presenter?.presentedViewController else { return false }
    if host?.seeded("unscoped-dialog-access") == true { return presenter === hostController() }
    guard !presented.isBeingDismissed, controllerIDs[ObjectIdentifier(presented)] != nil else {
      return false
    }
    return presented is UIAlertController
      || presented.viewIfLoaded?.accessibilityViewIsModal == true
  }
  func owner() -> UIViewController? {
    var owner = hostController()
    while let next = owner?.presentedViewController, !next.isBeingDismissed { owner = next }
    return owner
  }
  func make(_ id: UInt32) -> UIViewController? {
    guard let host = host, let s = host.snapshot, let r = row(id) else { return nil }
    if r.kind == 0 || r.kind == 2 {
      let message = parts(id).filter {
        $0.part == 2 && s.node($0.node)?.kind == SceneKind.text.rawValue
      }.map { s.text($0.node) }.filter { !$0.isEmpty }.joined(separator: "\n")
      let alert = UIAlertController(
        title: host.seeded("alert-title") ? "wrong" : text(id),
        message: host.seeded("alert-message") ? "wrong" : message,
        preferredStyle: r.kind == 0 ? .alert : .actionSheet)
      for part in parts(id) where part.part == 4 {
        let style =
          host.seeded("alert-action-style")
          ? UIAlertAction.Style.default : UIAlertAction.Style(rawValue: Int(part.style))!
        guard let captured = s.nativeTarget(part.node) else {
          host.refuse("alert action disappeared; publish a whole revision")
          return nil
        }
        let target = captured.target
        let handler: (AlertDelivery) -> Void = { [weak self, weak alert] deliver in
          guard let self, let host = self.host else { return }
          let current = host.snapshot
          let validTarget =
            alert != nil && self.controllers[part.owner] === alert
            && current?.node(target.node).map {
              $0.generation == target.generation && $0.flags & SceneFlag.disabled == 0
            } == true && current?.inert(target.node) == false
          #if CAPTURED_SHOWN || CANVAS_FIELD_EVENTS
            let valid =
              validTarget
              && current?.authority.map {
                $0.same(as: captured.authority)
              } == true
          #else
            let valid = validTarget
          #endif
          guard valid || self.allowsRetiredAlertHandler() else { return }
          #if DEVELOPMENT || ACCEPTANCE
            self.handlerPresentations.append(alert?.presentingViewController != nil)
          #endif
          let close = { [weak self, weak alert] (timing: AlertClose) in
            guard let self, let alert, self.controllers[part.owner] === alert else { return }
            self.close(part.owner, timing: timing)
          }
          if host.seeded("alert-loses-action") {
            close(.immediate)
          } else {
            _ = deliver(captured, close)
          }
        }
        handlers[part.node] = handler
        let action = UIAlertAction(title: s.name(part.node), style: style) { [weak self] _ in
          handler { target, close in self?.deliverAlert(target, then: close) == true }
        }
        action.isEnabled = s.node(part.node).map { $0.flags & SceneFlag.disabled == 0 } ?? false
        #if AUTHORED_INERT
          #if RESIDENT && !CANVAS
            let projectsInert = host.authoredInert == true
          #else
            let projectsInert = true
          #endif
          if projectsInert && !host.seeded("alert-allows-inert-action") && s.inert(part.node) {
            action.isEnabled = false
          }
        #endif
        #if TEST_IDENTIFIERS
          identifierActions[part.node] = action
          setTestIdentifier(part.node, host.testIdentifier(part.node))
        #endif
        alert.addAction(action)
      }
      #if FIELD
        if let fieldID = s.subtree([id]).first(where: {
          s.node($0)?.kind == SceneKind.field.rawValue
        }) {
          alert.addTextField { host.adoptPromptField(fieldID, $0) }
        }
      #endif
      alert.popoverPresentationController?.sourceView = host
      alert.popoverPresentationController?.sourceRect = host.bounds
      return alert
    }
    let controller = UIViewController()
    let content = SceneContent()
    content.host = host
    content.tag = Int(id)
    content.backgroundColor = .systemBackground
    content.accessibilityViewIsModal = r.kind == 1
    if r.kind == 1 { content.accessibilityLabel = s.name(id) }
    controller.view = content
    controller.modalPresentationStyle =
      r.kind == 3 ? .popover : host.seeded("sheet-not-sheet") ? .fullScreen : .pageSheet
    if r.kind == 1 {
      controller.sheetPresentationController?.detents = [
        .custom(identifier: .init("exact.dialog")) { [weak self] context in
          let height =
            self?.host?.snapshot?.node(id).map { CGFloat($0.height) } ?? context.maximumDetentValue
          return min(max(1, height.rounded(.up)), context.maximumDetentValue)
        }
      ]
    } else if r.kind == 4 {
      controller.sheetPresentationController?.detents = [.medium(), .large()]
      controller.sheetPresentationController?.prefersGrabberVisible = true
    }
    controller.popoverPresentationController?.sourceView = host
    controller.popoverPresentationController?.sourceRect = host.bounds
    controller.preferredContentSize =
      s.node(id).map { CGSize(width: CGFloat($0.width), height: CGFloat($0.height)) } ?? .zero
    return controller
  }
  func deliverAlert(_ target: NativeTarget, then close: @escaping (AlertClose) -> Void) -> Bool {
    guard let host else { return false }
    let queued = host.nativeInput(target, .activate)
    // UIKit dismisses before it invokes the alert action. Report that dismissal
    // after the activation in the input queue, including when its commit aborts.
    close(.afterPostedTurn)
    return queued
  }
  func refresh(replaced: Set<UInt32>) {
    guard let host = host, let s = host.snapshot else { return }
    #if NAVIGATION
      let ids = s.all.filter {
        row($0) != nil && (host.seeded("keeps-inactive-dialog") || !s.inert($0))
      }
    #else
      let ids = s.all.filter { row($0) != nil }
    #endif
    handlers = handlers.filter { key, _ in
      let part: ExactSceneDialogPart? = s.row(key, .dialogpart)
      let live = part?.part == 4
      #if TEST_IDENTIFIERS
        if !live { identifierActions.removeValue(forKey: key) }
      #endif
      return live
    }
    #if NAVIGATION && DEVELOPMENT
      if host.seeded("dialog-retirement-extra-work") {
        for id in controllers.keys {
          _ = s.inert(id)
          host.worked("dialog-retirement", id)
        }
      }
    #endif
    reconcilePresented()
    let active = Set(ids).subtracting(replaced)
    let retired = Set(controllers.keys.filter { !active.contains($0) })
    let order = retired.isEmpty ? [] : rawChain().map(\.0)
    let cascade =
      order.firstIndex(where: { retired.contains($0) }).map {
        Array(order[$0...].reversed())
      } ?? []
    let closing = Dictionary(
      uniqueKeysWithValues: cascade.compactMap { id -> (UInt32, NativeTarget)? in
        guard let controller = controllers[id], let target = presented[id],
          controller.presentingViewController != nil, !controller.isBeingDismissed
        else { return nil }
        return (id, target)
      })
    let cascadeSet = Set(cascade)
    let lowestDismissed = cascade.reversed().first { retired.contains($0) && closing[$0] != nil }
    let dropPresented: (UInt32) -> Void = { id in
      if self.takePresented(id) != nil { self.noteRetiredPresentation() }
    }
    for id in cascade {
      if !retired.contains(id) {
        if let pending, pending.1 == id {
          pendingCascaded = pending.0
          continue
        }
        dropPresented(id)
        sheetInvokers[id] = nil
        if let target = closing[id] { retire(target) }
        continue
      }
      if pending?.1 == id {
        pending = nil
        pendingCascaded = nil
        flushRetirements()
      }
      let controller = removeController(id)!
      dropPresented(id)
      host.worked("dialog-retirement", id)
      if closing[id] != nil { auditDialogDetached(host) }
      if id == lowestDismissed {
        dismiss(id, controller, throughPresenter: true)
      } else {
        sheetInvokers[id] = nil
      }
      if let target = closing[id] { retire(target) }
      actionShapes[id] = nil
    }
    for id in retired.filter({ !cascadeSet.contains($0) }).sorted(by: {
      (presentedSeq[$0] ?? 0) > (presentedSeq[$1] ?? 0)
    }) {
      if pending?.1 == id {
        pending = nil
        pendingCascaded = nil
        flushRetirements()
      }
      let controller = removeController(id)!
      let target = takePresented(id)
      if target != nil { noteRetiredPresentation() }
      host.worked("dialog-retirement", id)
      dismiss(id, controller, throughPresenter: true)
      if let target { retire(target) }
      actionShapes[id] = nil
    }
    for id in ids {
      let shape = (row(id)?.kind == 0 || row(id)?.kind == 2 ? parts(id) : []).filter {
        $0.part == 4
      }.map {
        "\($0.node):\(s.node($0.node)?.generation ?? 0):\(s.node($0.node)?.flags ?? 0):\($0.style):\(s.name($0.node))"
      }
      if let old = actionShapes[id], old != shape {
        if controllers[id]?.presentingViewController != nil
          && !host.seeded("alert-keeps-action-update")
        {
          host.refuse("open alert action list changed; close the alert before changing its actions")
          return
        }
        removeController(id)
      }
      let fresh = controllers[id] == nil
      if fresh {
        setController(id, make(id))
        actionShapes[id] = shape
      }
      if let held = presented[id], let target = s.nativeTarget(id),
        target.target.generation == held.target.generation
      {
        presented[id] = target
      }
      if let root = host.views[id], let parent = parent(id), root.superview !== parent {
        #if NAVIGATION
          for (outlet, nav) in host.navigation where nav.view.isDescendant(of: root) {
            if let target = nav.view.superview, let owner = controllers[id], nav.parent !== owner {
              host.worked("navigation-insert", outlet)
              host.attachStack(nav, to: target, owner: owner)
            }
          }
        #endif
        root.removeFromSuperview()
        parent.addSubview(root)
        root.frame.origin = .zero
      }
      if let alert = controllers[id] as? UIAlertController {
        alert.title = host.seeded("alert-title") ? "wrong" : text(id)
        alert.message =
          host.seeded("alert-message")
          ? "wrong"
          : parts(id).filter { $0.part == 2 && s.node($0.node)?.kind == SceneKind.text.rawValue }
            .map { s.text($0.node) }.filter { !$0.isEmpty }.joined(separator: "\n")
      } else if row(id)?.kind == 1 {
        controllers[id]?.viewIfLoaded?.accessibilityLabel = s.name(id)
      }
      if fresh && row(id)?.commanded == 0 { show(id) }
    }
  }
  func show(_ id: UInt32, invoker: UInt32? = nil) {
    reconcilePresented()
    guard var controller = controllers[id], controller.presentingViewController == nil,
      let owner = owner(), let presentedTarget = host?.snapshot?.nativeTarget(id)
    else {
      publishRetiredStack()
      return
    }
    if controller is UIAlertController, let replacement = make(id) {
      setController(id, replacement)
      controller = replacement
    }
    controller.view.tag = Int(id)
    if row(id)?.kind == 1 {
      let target = invoker.flatMap { node in
        host?.snapshot?.node(node).map { (node, $0.generation) }
      }
      owner.present(controller, animated: false) { [weak self, weak controller, weak owner] in
        guard let self, let controller, self.controllers[id] === controller,
          controller.presentingViewController != nil, !controller.isBeingDismissed
        else { return }
        self.sheetInvokers[id] = target
        self.focusSheet("show", controller.view)
        #if DIALOG_COMMANDS && DEVELOPMENT
          self.repeatPresentation(id, controller)
        #endif
        if let content = owner?.viewIfLoaded as? SceneContent {
          self.auditDialogInnerCover(content)
        }
      }
    } else {
      owner.present(controller, animated: false)
    }
    if controller.presentingViewController != nil {
      if pending?.1 == id { pendingCascaded = nil }
      nextSeq += 1
      presented[id] = presentedTarget
      presentedSeq[id] = nextSeq
      reportStack()
    }
    if !(controller is UIAlertController) { controller.presentationController?.delegate = self }
  }
  private func focusSheet(_ phase: String, _ target: UIView?) {
    guard host?.seeded("skips-native-sheet-focus") != true else { return }
    UIAccessibility.post(notification: .screenChanged, argument: target)
    auditDialogFocus(phase, target?.accessibilityLabel.map { [$0] } ?? [])
  }
  private func dismiss(
    _ id: UInt32, _ controller: UIViewController, throughPresenter: Bool = false,
    completed: (() -> Void)? = nil
  ) {
    let invoker = sheetInvokers.removeValue(forKey: id)
    guard !controller.isBeingDismissed,
      let dismisser = throughPresenter ? controller.presentingViewController : controller
    else { return }
    if controller.viewIfLoaded is SceneContent,
      controller.viewIfLoaded?.accessibilityViewIsModal == true,
      controller.presentingViewController != nil
    {
      dismisser.dismiss(animated: false) { [weak self] in
        let target = invoker.flatMap { (node, generation) -> UIView? in
          guard let host = self?.host, host.snapshot?.node(node)?.generation == generation,
            let view = host.views[node], view.window != nil
          else { return nil }
          return view
        }
        self?.focusSheet("close", target)
        completed?()
      }
    } else {
      dismisser.dismiss(animated: false, completion: completed)
    }
  }
  func close(_ id: UInt32, timing: AlertClose = .immediate) {
    guard let host = host, let controller = controllers[id] else { return }
    if host.seeded("alert-keeps-open") { return }
    let raw = rawChain()
    let start = raw.last?.0 == id ? raw.count - 1 : raw.firstIndex { $0.0 == id }
    let directSeed = host.seeded("dismisses-covered-dialog-directly")
    if let start, raw.count > 1 || controller.presentedViewController != nil,
      controller.presentingViewController != nil, !controller.isBeingDismissed, !directSeed
    {
      let closing = Array(raw[start...].reversed())
      dismiss(id, controller, throughPresenter: true) { [weak self] in
        guard let self else { return }
        let closed = closing.compactMap { node, controller -> NativeTarget? in
          guard self.controllers[node] === controller,
            controller.presentingViewController == nil
          else { return nil }
          self.sheetInvokers[node] = nil
          return self.takePresented(node)
        }
        if !closed.isEmpty {
          self.reportStack()
          for target in closed { self.postClose(target, timing: timing) }
        }
      }
      return
    }
    let target = takePresented(id)
    dismiss(
      id, controller,
      throughPresenter: !directSeed && controller.presentedViewController != nil)
    if let target {
      reportStack()
      postClose(target, timing: timing)
    }
  }

  private func postClose(_ target: NativeTarget, timing: AlertClose) {
    guard let host else { return }
    let captured =
      host.seeded("dialog-reuses-current-generation")
      ? host.snapshot?.nativeTarget(target.target.node) ?? target : target
    if timing == .afterPostedTurn && !host.seeded("alert-drops-full-close") {
      // The posted turn frees queue room before Close delivers the dismissed dialog's target.
      DispatchQueue.main.async { [weak host] in host?.nativeInput(captured, .close) }
    } else {
      host.nativeInput(captured, .close)
    }
  }
  @discardableResult func activate(_ id: UInt32) -> Bool {
    guard let host = host, let s = host.snapshot else { return false }
    let part: ExactSceneDialogPart? = s.row(id, .dialogpart)
    let invocation: ExactSceneInvocation? = s.row(id, .invocation)
    if let part = part, row(part.owner) == nil, invocation == nil { return false }
    guard part?.part == 4 || invocation != nil else { return false }
    if let part, part.part == 4, let owner = row(part.owner), owner.kind == 0 || owner.kind == 2 {
      handlers[id]? { [weak self] target, close in self?.deliverAlert(target, then: close) == true }
      return true
    }
    guard let captured = s.nativeTarget(id) else { return false }
    if !host.seeded("alert-loses-action") { host.nativeInput(captured, .activate) }
    if let part, part.part == 4 {
      close(part.owner)
      return true
    }
    if let i = invocation {
      switch i.command {
      case 1, 4: show(i.target, invoker: id)
      case 2, 5: close(i.target)
      case 3: requestClose(i.target)
      case 6:
        if controllers[i.target]?.presentingViewController == nil {
          show(i.target, invoker: id)
        } else {
          close(i.target)
        }
      default: host.refuse("unknown invoker command; regenerate scene")
      }
    }
    return true
  }
  func requestClose(_ id: UInt32) {
    reconcilePresented(report: true)
    guard let target = presented[id] else { return }
    requestClose(target)
  }
  func requestClose(_ target: NativeTarget) {
    let id = target.target.node
    guard pending == nil, row(id)?.closedby != 0 else { return }
    let next = request + 1
    if host?.nativeInput(target, .requestclose, request: next) == true {
      request = next
      pending = (next, id)
      pendingCascaded = nil
      DispatchQueue.main.async { [weak self] in self?.completeRequest(next) }
    }
  }
  private func retire(_ target: NativeTarget) {
    if pending != nil {
      host?.worked("dialog-retirement-deferred", target.target.node)
      deferredRetirements.append(target)
    } else {
      postRetirement(target)
    }
  }
  private func postRetirement(_ captured: NativeTarget) {
    guard let host else { return }
    host.worked("dialog-retirement-post", captured.target.node)
    let reportsRefusal = host.seeded("dialog-labels-retirement-refusal")
    #if CAPTURED_SHOWN || CANVAS_FIELD_EVENTS
      // A retained generation can still receive Close after the publication advances.
      let address = captured.target
      guard
        reportsRefusal
          || (host.snapshot?.node(address.node)?.generation == address.generation
            && host.snapshot?.inert(address.node) == false)
      else { return }
    #endif
    host.nativeInput(captured, .close, reportError: reportsRefusal)
  }
  private func flushRetirements() {
    guard pending == nil, !deferredRetirements.isEmpty else { return }
    for target in deferredRetirements
    where presented[target.target.node]?.target.generation != target.target.generation {
      postRetirement(target)
      if host?.seeded("dialog-repeats-retirement-post") == true { postRetirement(target) }
    }
    deferredRetirements.removeAll()
  }
  func resetRequests() {
    pending = nil
    pendingCascaded = nil
    deferredRetirements.removeAll()
    #if DIALOG_COMMANDS
      retiredPresentation = false
      #if DEVELOPMENT
        duplicateAfterPresentation = nil
      #endif
    #endif
  }
  private func completeRequest(_ completed: UInt64) {
    guard let pending, pending.0 == completed else { return }
    let answer = decision(pending.0, pending.1)
    if answer == nil && host?.seeded("dialog-keeps-stale-request") == true { return }
    let cascaded = pendingCascaded == completed
    self.pending = nil
    pendingCascaded = nil
    defer { flushRetirements() }
    guard let host else { return }
    if cascaded
      || controllers[pending.1].map({ $0.presentingViewController == nil && !$0.isBeingDismissed })
        == true
    {
      if let target = takePresented(pending.1) {
        sheetInvokers[pending.1] = nil
        reportStack()
        postClose(target, timing: .immediate)
      }
      return
    }
    guard let answer, answer.generation == presented[pending.1]?.target.generation else { return }
    if answer.allowed != 0 || host.seeded("cancel-request-ignored") { close(pending.1) }
  }
  private func decision(_ request: UInt64, _ node: UInt32) -> ExactSceneNativeDecision? {
    guard let session = host?.session else { return nil }
    var answer = ExactSceneNativeDecision()
    guard exact_session_native_decision(session, &answer), answer.request == request,
      answer.node == node
    else { return nil }
    return answer
  }
  func presentationControllerShouldDismiss(_ presentationController: UIPresentationController)
    -> Bool
  { false }
  func presentationControllerDidDismiss(_ presentationController: UIPresentationController) {
    reconcilePresented(report: true)
  }
  func presentationControllerDidAttemptToDismiss(_ presentationController: UIPresentationController)
  {
    if let id = controllers.first(where: {
      $0.value === presentationController.presentedViewController
    })?.key {
      requestClose(id)
    }
  }
  #if DEVELOPMENT || ACCEPTANCE
    func texts(_ id: UInt32) -> [String]? {
      if let alert = controllers[id] as? UIAlertController {
        guard alert.presentingViewController != nil else { return [] }
        return [alert.title, alert.message].compactMap { $0 }.filter { !$0.isEmpty }
          + alert.actions.compactMap { $0.title }
      }
      if let part: ExactSceneDialogPart = host?.snapshot?.row(id, .dialogpart),
        let alert = controllers[part.owner] as? UIAlertController
      {
        guard alert.presentingViewController != nil else { return [] }
        let actions = parts(part.owner).filter { $0.part == 4 }
        if let index = actions.firstIndex(where: { $0.node == id }), index < alert.actions.count {
          return [alert.actions[index].title ?? ""]
        }
      }
      return nil
    }
    func press(_ id: UInt32, deliver: AlertDelivery? = nil, finished: @escaping () -> Void = {})
      throws -> Bool
    {
      guard let host = host, let part: ExactSceneDialogPart = host.snapshot?.row(id, .dialogpart),
        part.part == 4,
        let controller = controllers[part.owner], controller.presentingViewController != nil,
        owner() === controller
      else { return false }
      guard controller is UIAlertController else {
        if argument("--host-seed") == "sheet-through-alert" {
          throw NSError(
            domain: "alert action is disabled or retired; inspect the presented action", code: 1)
        }
        return false
      }
      guard host.snapshot?.node(id).map({ $0.flags & SceneFlag.disabled == 0 }) == true,
        let handler = handlers[id]
      else {
        throw NSError(
          domain: "alert action is disabled or retired; inspect the presented action", code: 1)
      }
      let action = { [weak self] in
        handler(deliver ?? { target, close in self?.deliverAlert(target, then: close) == true })
        finished()
      }
      if host.seeded("alert-handler-before-dismiss") || host.seeded("alert-keeps-open") {
        action()
      } else {
        controller.dismiss(animated: false, completion: action)
      }
      return true
    }
  #endif
}
