import UIKit

final class AlertChecks {
  weak var host: SessionView?
  var stage = 0, comparisons = 0, failures: [String] = [], ticks = 0
  init(_ host: SessionView) {
    self.host = host
    if let mode = argument("--held-press") {
      #if DIALOG_COMMANDS
        DispatchQueue.main.async {
          HeldPressCheck(host, mode: mode).start()
        }
      #endif
    } else {
      DispatchQueue.main.async { self.next() }
    }
  }
  func check(_ value: Bool, _ name: String) {
    comparisons += 1
    if !value { failures.append("stage \(stage) \(name)") }
  }
  func id(_ label: String) -> UInt32? {
    host?.views.first(where: { $0.value is UIControl && $0.value.accessibilityLabel == label })?.key
  }
  private func enclosingControl(_ view: UIView?) -> UIControl? {
    var cur = view
    while let v = cur {
      if let control = v as? UIControl { return control }
      cur = v.superview
    }
    return nil
  }
  func press(_ label: String) {
    guard let host = host, let id = id(label), let control = host.views[id] as? UIControl,
      let window = control.window
    else {
      check(false, "missing \(label)")
      return
    }
    window.layoutIfNeeded()
    let frame = control.convert(control.bounds, to: window)
    let hit = window.hitTest(CGPoint(x: frame.midX, y: frame.midY), with: nil)
    guard control.isEnabled && enclosingControl(hit) === control else {
      check(false, "hittable \(label)")
      return
    }
    control.sendActions(for: .touchUpInside)
  }
  func update(_ label: String) {
    guard let host = host, let id = id(label), let target = host.snapshot?.nativeTarget(id) else {
      check(false, "update target \(label)")
      return
    }
    host.nativeInput(target, .activate)
  }
  func action(_ label: String) {
    guard let host = host, let id = id(label) else {
      check(false, "action target \(label)")
      return
    }
    do { check(try host.dialogues.press(id), "platform action \(label)") } catch {
      check(false, "platform action \(label): \(error)")
      if let owner = host.snapshot?.all.first(where: { host.dialogues.text($0) == "Remove item?" })
      {
        host.dialogues.close(owner)
      }
    }
  }
  func retiredAction() {
    guard let host, let action = id("Keep"),
      let part: ExactSceneDialogPart = host.snapshot?.row(action, .dialogpart),
      let retired = host.dialogues.handlers[action]
    else {
      check(false, "missing installed alert action")
      return
    }
    host.dialogues.refresh(replaced: [part.owner])
    guard let replacement = host.dialogues.controllers[part.owner] else {
      check(false, "alert controller was not replaced")
      return
    }
    var deliveries = 0
    retired { target, _ in
      deliveries += 1
      return host.nativeInput(target, .activate)
    }
    check(deliveries == 0, "retired alert action dispatched to the replacement")
    check(
      host.dialogues.controllers[part.owner] === replacement,
      "retired alert action changed the controller")
  }
  func state(_ expected: String) {
    let actual = host?.views.values.compactMap { ($0 as? UILabel)?.text }.first(where: {
      $0.contains("|")
    })
    check(actual == expected, "authored state \(actual ?? "missing") expected \(expected)")
  }
  func alert() -> UIAlertController? {
    host?.dialogues.controllers.first(where: {
      host?.dialogues.row($0.key)?.kind == 0 && host?.dialogues.text($0.key) == "Remove item?"
    })?.value as? UIAlertController
  }
  func compareAlert() {
    guard let actual = alert(), let host = host else {
      check(false, "missing alert")
      return
    }
    let reference = UIAlertController(
      title: "Remove item?", message: "This cannot be undone.", preferredStyle: .alert)
    for (name, style) in [
      ("Cancel", UIAlertAction.Style.cancel), ("Keep", .default), ("Remove", .destructive),
    ] { reference.addAction(UIAlertAction(title: name, style: style)) }
    let window = UIWindow(windowScene: host.window!.windowScene!)
    window.rootViewController = UIViewController()
    window.windowLevel = .init(-1)
    window.isHidden = false
    window.rootViewController!.present(reference, animated: false)
    defer { window.isHidden = true }
    check(actual.presentingViewController != nil, "alert presented")
    check(actual.title == reference.title, "title")
    check(actual.message == reference.message, "message")
    check(actual.preferredStyle == reference.preferredStyle, "alert style")
    check(actual.actions.count == reference.actions.count, "action count")
    for (a, b) in zip(actual.actions, reference.actions) {
      check(a.title == b.title, "action title")
      check(a.style == b.style, "action style")
      check(a.isEnabled == b.isEnabled, "action enabled")
    }
  }
  func next() {
    guard let host = host else { return }
    if host.snapshot == nil || host.acknowledgement != nil || host.dialogues.moving {
      ticks += 1
      if ticks > 100 {
        check(false, "presentation did not settle")
        finish()
        return
      }
      DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) { self.next() }
      return
    }
    ticks = 0
    switch stage {
    case 0:
      guard let id = id("Remove"), var target = host.snapshot?.nativeTarget(id) else {
        check(false, "stale target")
        finish()
        return
      }
      target.target.generation += 1
      host.nativeInput(target, .activate)
    case 1:
      state("none|0")
      press("Open alert")
    case 2:
      compareAlert()
      action("Remove")
    case 3:
      state("remove|1")
      check(alert()?.presentingViewController == nil, "action dismissed")
      retiredAction()
      press("Open alert")
    case 4:
      compareAlert()
      action("Cancel")
    case 5:
      state("remove|2")
      press("Open alert")
    case 6:
      compareAlert()
      if let id = host.snapshot?.all.first(where: { host.dialogues.text($0) == "Remove item?" }) {
        host.dialogues.requestClose(id)
      } else {
        check(false, "request close target")
      }
    case 7:
      state("remove|3")
      check(alert()?.presentingViewController == nil, "request dismissed")
      press("Open sheet")
    case 8:
      if let controller = host.dialogues.controllers.first(where: {
        host.dialogues.row($0.key)?.kind == 1
      })?.value {
        let reference = UIViewController()
        reference.modalPresentationStyle = .pageSheet
        reference.sheetPresentationController?.detents = [
          .custom(identifier: .init("reference")) { _ in 240 }
        ]
        check(controller.modalPresentationStyle == reference.modalPresentationStyle, "sheet style")
        check(controller.sheetPresentationController != nil, "sheet controller")
        check(
          controller.sheetPresentationController?.detents.count
            == reference.sheetPresentationController?.detents.count, "sheet detent")
        check(controller.presentingViewController != nil, "sheet presented")
        check(controller.view.bounds.height >= 240, "content height")
      } else {
        check(false, "sheet missing")
      }
      press("Done")
    case 9:
      state("remove|4")
      check(
        host.dialogues.controllers.values.allSatisfy { $0.presentingViewController == nil },
        "sheet dismissed")
      check(
        host.dialogues.handlerPresentations == [false, false],
        "dismissal precedes shared handlers \(host.dialogues.handlerPresentations)")
      press("Open guarded")
    case 10:
      if let id = host.snapshot?.all.first(where: { host.dialogues.text($0) == "Guard close?" }) {
        host.dialogues.requestClose(id)
      } else {
        check(false, "guarded target")
      }
    case 11:
      state("remove|4")
      check(
        host.views.values.contains { ($0 as? UILabel)?.text == "cancels:1" }, "authored cancel ran")
      if let id = host.snapshot?.all.first(where: { host.dialogues.text($0) == "Guard close?" }) {
        check(
          host.dialogues.controllers[id]?.presentingViewController != nil,
          "prevented close stays presented")
        if argument("--applier-seed") == "alert-press-before-dismissal" {
          press("Open alert")
        }
        host.dialogues.close(id)
      }
    case 12:
      // Reenter through the presentation-settled check before pressing through UIKit.
      press("Open alert")
    case 13:
      check(alert()?.presentingViewController != nil, "alert presented before the action update")
      update(
        CommandLine.arguments.contains("--alerts-disabled-update")
          ? "Disable action" : "Widen actions")
    case 14:
      if CommandLine.arguments.contains("--alerts-disabled-update") {
        let remove = alert()?.actions.first { $0.title == "Remove" }
        check(
          host.failure == nil && alert()?.presentingViewController != nil
            && remove?.isEnabled == false,
          "live disabled toggle updates UIAlertAction.isEnabled in place without refusing")
      } else {
        let refusal = host.failure?.text
        check(
          refusal?.contains("open alert action list changed") == true,
          "live action update refused by name, got \(refusal ?? "no refusal")")
      }
      finish()
      return
    default:
      finish()
      return
    }
    stage += 1
    DispatchQueue.main.asyncAfter(deadline: .now() + 0.2) { self.next() }
  }
  func finish() {
    let path = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
      .appendingPathComponent("alerts.json")
    try! JSONSerialization.data(withJSONObject: ["comparisons": comparisons, "failures": failures])
      .write(to: path, options: .atomic)
  }
}

#if DIALOG_COMMANDS
  final class HeldPressCheck {
    let host: SessionView
    let mode: String
    private var reused: Bool { mode == "reused-node" }
    private var stale: Bool { reused || mode.hasPrefix("retired") }
    private var presses: Int { mode == "retired-batch" ? 8 : 1 }
    private var title: String {
      if mode.hasSuffix("action") { return "Done" }
      if mode.hasSuffix("link") { return "Details" }
      return "Original"
    }
    private var runs: [Bool] = []
    private let deadline = CACurrentMediaTime() + 8

    init(_ host: SessionView, mode: String) {
      self.host = host
      self.mode = mode
    }

    private func button(_ title: String) -> UIControl? {
      host.views.values.compactMap { $0 as? UIControl }.first {
        $0.accessibilityLabel == title
      }
    }

    private func text(_ prefix: String) -> String? {
      host.views.values.compactMap { ($0 as? UILabel)?.text }.first {
        $0.hasPrefix(prefix)
      }
    }

    private func post(_ title: String, to session: UnsafeMutableRawPointer) -> Bool {
      guard let control = button(title),
        let shown = host.snapshot?.nativeTarget(UInt32(control.tag))
      else { return false }
      var target = shown.target
      var queued = false
      return exact_session_press(session, &target, shown.authority.raw, &queued) && queued
    }

    private func advance(_ title: String, on session: UnsafeMutableRawPointer) -> Bool {
      var ran = false
      guard post(title, to: session), exact_session_run_shown(session, &ran), ran else {
        return false
      }
      host.take()
      return host.acknowledgement != nil
    }

    private func whenSettled(_ ready: @escaping () -> Bool, _ next: @escaping () -> Void) {
      if let failure = host.failure?.text {
        finish(failure)
      } else if host.acknowledgement == nil, !host.dialogues.moving, ready() {
        next()
      } else if CACurrentMediaTime() < deadline {
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.02) {
          self.whenSettled(ready, next)
        }
      } else {
        finish("publication did not settle")
      }
    }

    func start() {
      whenSettled(
        { self.button("Open editor")?.window != nil },
        {
          self.button("Open editor")?.sendActions(for: .touchUpInside)
          self.whenSettled({ self.button(self.title)?.window != nil }, self.hold)
        })
    }

    private func hold() {
      guard let session = host.session, let original = button(title),
        advance("Arm", on: session), let pending = host.acknowledgement,
        let snapshot = host.snapshot, text("Counts ") == "Counts 1|0|0|0|0",
        let front = host.dialogues.owner()?.viewIfLoaded,
        original.window != nil, original.isDescendant(of: front), button(title) === original
      else { return finish("could not stage a pending dialog acknowledgement") }
      let field = title == "Details" ? "Location " : "Counts "
      let before = text(field)
      if mode.hasPrefix("ordinary") {
        return whenSettled(
          { true },
          {
            original.sendActions(for: .touchUpInside)
            self.readPublication(field, after: before)
          })
      }
      if reused { return holdPriorGeneration(pending, on: session) }
      let node = UInt32(original.tag)
      for _ in 0..<presses { original.sendActions(for: .touchUpInside) }
      guard host.heldDialogPresses.count == presses else {
        return finish("the UIKit press was not held")
      }
      if stale {
        // A pending observer serializes take(). Advance its acknowledgement at
        // the platform boundary so the next real publication can precede release.
        guard acknowledge(pending, on: session), advance("Retire", on: session),
          snapshot.node(node) == nil, let replacement = button("Replacement"),
          let parent = replacement.superview, replacement.window != nil,
          UInt32(replacement.tag) != node
        else { return finish("the next publication did not retire the original node") }
        original.frame = replacement.frame
        original.tag = replacement.tag
        parent.insertSubview(original, aboveSubview: replacement)
        replacement.removeFromSuperview()
        host.views[UInt32(original.tag)] = original
        guard let front = host.dialogues.owner()?.viewIfLoaded,
          original.window != nil, original.isDescendant(of: front)
        else { return finish("the rebound view is outside the presented dialog") }
        return observeStaleRelease(session)
      }
      readPublication(field, after: before)
    }

    private func holdPriorGeneration(
      _ pending: CFRunLoopObserver, on session: UnsafeMutableRawPointer
    ) {
      guard acknowledge(pending, on: session), advance("Vacate", on: session),
        let vacant = host.acknowledgement, acknowledge(vacant, on: session),
        advance("Retire", on: session), let replacement = button("Replacement"),
        let snapshot = host.snapshot, let node = snapshot.node(UInt32(replacement.tag)),
        node.generation > 1, let authority = snapshot.authority,
        let front = host.dialogues.owner()?.viewIfLoaded,
        replacement.window != nil, replacement.isDescendant(of: front)
      else { return finish("could not present the newer action generation") }
      do {
        guard let source = argument("--held-press-scene"),
          var fixture = try JSONSerialization.jsonObject(with: Data(source.utf8)) as? [String: Any]
        else { return finish("missing the generated scene fixture") }
        let header = snapshot.header
        fixture["header"] = [
          "session": header.session, "revision": header.revision, "base": 0,
          "schema": header.schema,
          "generation": header.generation, "whole": 1, "tables": 1 << SceneTable.node.rawValue,
          "roots": 1,
        ]
        fixture["nodes"] = [
          [
            "node": node.node, "generation": node.generation - 1, "kind": node.kind,
            "flags": node.flags, "x": node.x, "y": node.y, "width": node.width,
            "height": node.height,
            "children_offset": 1, "children_count": 0,
          ]
        ]
        fixture["children"] = [node.node]
        let data = try JSONSerialization.data(withJSONObject: fixture)
        guard
          let raw = data.withUnsafeBytes({
            exact_revision_fixture($0.bindMemory(to: UInt8.self).baseAddress, $0.count)
          })
        else { return finish("the prior generation did not decode") }
        let prior = Snapshot()
        try prior.apply(Revision(raw))
        prior.authority = authority
        // The runner allocates fresh view numbers. Stage reuse at the host's input boundary.
        host.snapshot = prior
        replacement.sendActions(for: .touchUpInside)
        host.snapshot = snapshot
      } catch {
        return finish("the prior generation did not apply: \(error)")
      }
      guard host.heldDialogPresses.count == 1 else {
        return finish("the prior generation was not held")
      }
      observeStaleRelease(session)
    }

    private func acknowledge(_ pending: CFRunLoopObserver, on session: UnsafeMutableRawPointer)
      -> Bool
    {
      host.take()
      guard host.acknowledgement === pending, let header = host.snapshot?.header else {
        return false
      }
      CFRunLoopObserverInvalidate(pending)
      host.acknowledgement = nil
      var ack = ExactSceneAcknowledgement(
        session: header.session, revision: header.revision, generation: header.generation)
      return host.dialogues.acknowledge(session, &ack)
    }

    private func readPublication(_ field: String, after before: String?) {
      whenSettled(
        { self.host.heldDialogPresses.isEmpty && self.text(field) != before },
        { self.finish(nil) })
    }

    private func observeStaleRelease(_ session: UnsafeMutableRawPointer) {
      // Run just after the host observer, before its posted turn executes.
      let observer = CFRunLoopObserverCreateWithHandler(
        nil, CFRunLoopActivity.beforeWaiting.rawValue, true, CFIndex.max
      ) { observer, _ in
        guard self.host.acknowledgement == nil else { return }
        CFRunLoopObserverInvalidate(observer)
        guard self.host.heldDialogPresses.isEmpty, self.host.failure == nil else {
          return self.finish("the acknowledgement did not release the queue")
        }
        self.readDispatches(session)
      }
      CFRunLoopAddObserver(CFRunLoopGetMain(), observer, .commonModes)
    }

    private func readDispatches(_ session: UnsafeMutableRawPointer) {
      // A real marker press must follow the held presses in the engine queue.
      guard post("Marker", to: session) else {
        return finish("could not post the marker press")
      }
      for _ in 0...presses {
        var ran = true
        guard exact_session_run_shown(session, &ran) else {
          return finish("the door refused to run: \(host.sessionError())")
        }
        runs.append(ran)
      }
      host.take()
      whenSettled({ true }, { self.finish(nil) })
    }

    private func finish(_ error: String?) {
      let path = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
        .appendingPathComponent("held-press.json")
      let row: [String: Any] = [
        "pid": ProcessInfo.processInfo.processIdentifier,
        "error": error ?? "", "counts": text("Counts ") ?? "", "runs": runs,
        "location": text("Location ") ?? "",
        "dialogOpen": host.dialogues.owner() !== host.dialogues.hostController(),
      ]
      try! JSONSerialization.data(withJSONObject: row).write(to: path, options: .atomic)
    }
  }
#endif
