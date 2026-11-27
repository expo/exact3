import UIKit

@MainActor
func capturedInputChecks(_ container: UIView, frame: CGRect) async {
  var failures: [String] = []
  var observations: [String: Any] = [:]
  do {
    try await checkShown(
      "press", in: container, frame: frame, failures: &failures, observations: &observations)
    #if FIELD
      try await checkShown(
        "text", in: container, frame: frame, failures: &failures, observations: &observations)
    #endif
    #if CLOCK
      try await checkClock(
        in: container, frame: frame, failures: &failures, observations: &observations)
      try await checkLiveClock(
        in: container, frame: frame, failures: &failures, observations: &observations)
    #endif
  } catch {
    failures.append((error as NSError).domain)
  }
  let directory = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
  let path = directory.appendingPathComponent("captured-inputs.json")
  try! JSONSerialization.data(withJSONObject: [
    "failures": failures, "observations": observations,
  ]).write(to: path, options: .atomic)
}

private struct ShownCallback {
  var target: ExactSceneTarget
  let send: (SessionView, inout ExactSceneTarget) -> Void

  func deliver(to host: SessionView) {
    var target = target
    send(host, &target)
  }
}

@MainActor
private func testHost(in container: UIView, frame: CGRect) -> SessionView {
  let host = SessionView(frame: frame, identity: 2)
  container.addSubview(host)
  return host
}

@MainActor
private func settle(_ host: SessionView) async throws {
  let until = DispatchTime.now() + .seconds(2)
  repeat {
    try await Task.sleep(nanoseconds: 20_000_000)
    #if FIELD
      if host.postedRuns != 0 { continue }
    #endif
    if let snapshot = host.snapshot, snapshot.header.revision != 0,
      host.acknowledgement == nil
    {
      return
    }
  } while DispatchTime.now() < until
  throw NSError(domain: "UIKit did not acknowledge the fixture", code: 1)
}

private func state(_ view: SessionView) throws -> (turns: Int, revision: UInt64) {
  guard let raw = view.session, let snapshot = view.snapshot else {
    throw NSError(domain: "missing fixture session or snapshot", code: 1)
  }
  let bytes = Array(#"{"inspect":true}"#.utf8)
  let text = bytes.withUnsafeBufferPointer { b in
    stringBytes { exact_session_drive(raw, b.baseAddress, b.count, $0) }
  }
  let value = try JSONSerialization.jsonObject(with: Data(text.utf8)) as? [String: Any]
  guard let turns = value?["turns"] as? [[String: Any]] else {
    throw NSError(domain: "missing fixture turns", code: 1)
  }
  return (turns.count, snapshot.header.revision)
}

private func target(_ host: SessionView, kind: String) throws -> ExactSceneTarget {
  guard let shown = host.snapshot,
    let node = shown.nodes.first(where: {
      $0.flags & (kind == "press" ? SceneFlag.pressable : SceneFlag.editable) != 0
    })
  else {
    throw NSError(domain: "the presented fixture has no \(kind) target", code: 1)
  }
  return ExactSceneTarget(
    revision: shown.header.revision, node: node.node, generation: node.generation)
}

private func hold(_ host: SessionView, kind: String) throws -> ShownCallback {
  let target = try target(host, kind: kind)
  guard let shown = host.snapshot?.shown(target) else {
    throw NSError(domain: "the publication did not retain its shown identity", code: 1)
  }
  return ShownCallback(target: target) { destination, _ in
    let relabelled =
      CommandLine.arguments.contains("--relabel-shown")
      ? destination.snapshot?.shown(target) : nil
    let input = relabelled ?? shown
    if kind == "press" {
      destination.deliverPress(input)
      return
    }
    #if FIELD
      destination.deliverText(input, "old callback", capture: FieldCapture())
    #endif
  }
}

@MainActor
private func checkShown(
  _ kind: String, in container: UIView, frame: CGRect,
  failures: inout [String], observations: inout [String: Any]
) async throws {
  let first = testHost(in: container, frame: frame)
  try await settle(first)
  #if CLOCK
    _ = try await arm(first)
  #endif
  let old = try hold(first, kind: kind)
  first.dispose()
  first.removeFromSuperview()
  let current = testHost(in: container, frame: frame)
  defer {
    current.dispose()
    current.removeFromSuperview()
  }
  try await settle(current)
  #if CLOCK
    let held = try await arm(current)
  #endif
  let now = try target(current, kind: kind)
  guard old.target.revision == now.revision, old.target.node == now.node,
    old.target.generation == now.generation
  else {
    throw NSError(
      domain: "the reopened \(kind) fixture did not alias its displayed target", code: 1)
  }
  let before = try state(current)
  old.deliver(to: current)
  try await settle(current)
  let after = try state(current)
  if before.turns != after.turns || before.revision != after.revision {
    failures.append("reopened \(kind) delivered the old callback")
  }
  if current.failure?.superview != nil { failures.append("reopened \(kind) displayed a refusal") }
  #if CLOCK
    if current.wake.arm !== held { failures.append("reopened \(kind) replaced the current arm") }
  #endif
  observations["stale-\(kind)"] = [
    after.turns - before.turns, Int(after.revision) - Int(before.revision),
  ]

  // A seeded admission can remove the field. The stale-effect check above has already refused it.
  guard before.turns == after.turns, before.revision == after.revision else { return }
  let admitted = try target(current, kind: kind)
  guard let control = current.views[admitted.node] as? UIControl else {
    throw NSError(domain: "the presented \(kind) target has no UIKit control", code: 1)
  }
  if kind == "press" {
    control.sendActions(for: .touchUpInside)
  } else if let field = control as? UITextField {
    field.text = "current callback"
    field.sendActions(for: .editingChanged)
  }
  try await settle(current)
  let recovered = try state(current)
  observations["current-\(kind)"] = [
    recovered.turns - after.turns, Int(recovered.revision) - Int(after.revision),
  ]
  if recovered.turns != after.turns + 1 || recovered.revision != after.revision + 1
    || current.failure?.superview != nil
  {
    failures.append(
      "current \(kind) did not publish exactly once in the session that refused the stale callback")
  }
  #if IMAGES
    if !current.snapshot!.nodes.contains(where: {
      current.snapshot?.text($0.node) == "Opened: true"
    }) {
      failures.append("current image press did not show its accepted state")
    }
  #else
    if kind == "press", current.views.values.contains(where: { $0 is UITextField }) {
      failures.append("current press kept the search field visible")
    }
    if kind == "text",
      current.snapshot?.text(admitted.node) != "current callback"
        || (control as? UITextField)?.text != "current callback"
    {
      failures.append("current text did not reach the shown field")
    }
  #endif
}

#if CLOCK
  @MainActor
  private func arm(_ host: SessionView) async throws -> WakeArm {
    let fieldTarget = try target(host, kind: "text")
    guard let session = host.session, let field = host.views[fieldTarget.node] as? UITextField,
      exact_session_live_clock(session, { 1_000_000_000_000 })
    else {
      throw NSError(domain: "the clock fixture needs a live search field", code: 1)
    }
    field.text = "arm"
    field.sendActions(for: .editingChanged)
    try await settle(host)
    guard let arm = host.wake.arm else {
      throw NSError(domain: "the first native source was not armed", code: 1)
    }
    return arm
  }

  @MainActor
  private func checkClock(
    in container: UIView, frame: CGRect,
    failures: inout [String], observations: inout [String: Any]
  ) async throws {
    let host = testHost(in: container, frame: frame)
    defer {
      host.dispose()
      host.removeFromSuperview()
    }
    try await settle(host)
    let old = try await arm(host)
    guard let session = host.session, let oldSource = host.wake.timer,
      let oldHandler = host.wake.installedHandler,
      exact_session_live_clock(session, { 1_000_000_000_000 })
    else {
      throw NSError(domain: "the clock fixture could not retire the first source", code: 1)
    }
    host.wake.rearm(host)
    guard let replacement = host.wake.arm, let source = host.wake.timer,
      replacement.due == old.due, oldSource !== source,
      !exact_armed_deadline_same(old.raw, replacement.raw)
    else {
      throw NSError(domain: "equal-time re-arm did not install a new source", code: 1)
    }
    let edit = try target(host, kind: "text")
    guard let shown = host.snapshot?.shown(edit) else {
      throw NSError(domain: "the queued edit has no shown authority", code: 1)
    }
    var aimed = edit
    var queued = false
    let accepted = Array("arm".utf8).withUnsafeBufferPointer {
      exact_session_text(session, &aimed, shown.authority.raw, $0.baseAddress, $0.count, &queued)
    }
    guard accepted, queued else { throw NSError(domain: "the edit was not queued", code: 1) }
    let before = try state(host)
    let wakes = host.wake.wakes
    oldHandler()
    let stale = try state(host)
    observations["stale-wake"] = [
      stale.turns - before.turns, Int(stale.revision) - Int(before.revision),
    ]
    if stale.turns != before.turns || stale.revision != before.revision
      || host.wake.wakes != wakes || host.wake.arm !== replacement || host.wake.timer !== source
    {
      failures.append("equal-time re-arm delivered the old wake")
      return
    }
    if host.failure?.superview != nil { failures.append("the stale wake displayed a refusal") }

    var ran = false
    guard exact_session_run_shown(session, &ran), ran,
      try state(host).turns == stale.turns + 1
    else {
      throw NSError(
        domain: "the edit did not remain in the queue after the retired callback", code: 1)
    }
    // A recorded edit can retire its engine arm. Read the new authority before firing.
    host.take()
    guard let currentArm = host.wake.arm else {
      throw NSError(domain: "the pending deadline disappeared after the edit", code: 1)
    }
    let beforeWake = try state(host)
    host.wake.fire(host, currentArm, now: currentArm.due)
    host.wake.fire(host, currentArm, now: currentArm.due)
    let current = try state(host)
    observations["current-wake"] = host.wake.wakes - wakes
    if current.turns != beforeWake.turns + 1 || host.wake.wakes != wakes + 1 {
      failures.append("the current arm did not fire exactly once")
    }
  }

  @MainActor
  private func checkLiveClock(
    in container: UIView, frame: CGRect,
    failures: inout [String], observations: inout [String: Any]
  ) async throws {
    let host = testHost(in: container, frame: frame)
    defer {
      host.dispose()
      host.removeFromSuperview()
    }
    try await settle(host)
    let fieldTarget = try target(host, kind: "text")
    guard let field = host.views[fieldTarget.node] as? UITextField else {
      throw NSError(domain: "the live clock fixture requires a presented field", code: 1)
    }
    let before = try state(host)
    let wakes = host.wake.wakes
    field.text = "live callback"
    field.sendActions(for: .editingChanged)
    let until = DispatchTime.now() + .seconds(2)
    while host.wake.wakes == wakes && DispatchTime.now() < until {
      try await Task.sleep(nanoseconds: 20_000_000)
    }
    try await settle(host)
    let after = try state(host)
    observations["live-wake"] = host.wake.wakes - wakes
    if host.wake.wakes != wakes + 1 || after.turns != before.turns + 2
      || host.wake.timer != nil || host.failure?.superview != nil
    {
      failures.append("the platform clock did not run a single wake after the edit")
    }
  }
#endif
