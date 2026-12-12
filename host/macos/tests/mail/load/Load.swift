import AppKit

private final class MemoryLoad: @unchecked Sendable {
  private let lock = NSLock()
  private let group = DispatchGroup()
  private var done = false
  private var laps = 0

  func start() {
    DispatchQueue.global(qos: .userInitiated).async(group: group) { [self] in
      let bytes = UnsafeMutableBufferPointer<UInt8>.allocate(capacity: 48 * 1024 * 1024)
      bytes.initialize(repeating: 1)
      defer { bytes.deallocate() }
      while !lock.withLock({ done }) {
        for i in stride(from: 0, to: bytes.count, by: 64) { bytes[i] &+= 1 }
        lock.withLock { laps += 1 }
        Thread.sleep(forTimeInterval: 0.001)
      }
    }
  }

  var passes: Int { lock.withLock { laps } }

  func stop() {
    lock.withLock { done = true }
    group.wait()
  }
}

@MainActor
func inboxWait(_ label: String, until ready: () -> Bool) {
  let limit = ProcessInfo.processInfo.systemUptime + 5
  while !ready() {
    precondition(ProcessInfo.processInfo.systemUptime < limit, label)
    _ = RunLoop.main.run(mode: .default, before: Date().addingTimeInterval(0.001))
  }
}

// An applied label and a mounted row are separate checkpoints. Dispatch
// alone does not include publication by a worker or the follow scroll.
@MainActor
func runInboxLoad(
  window: NSWindow, worker: Bool, send: (NSEvent) -> Void, status: () -> String,
  follow: (Int) -> Void, covered: (Int) -> Bool
) {
  let scenario = CommandLine.arguments.last!
  precondition(["repeat", "busy", "pressure", "resize"].contains(scenario))
  let pressure = MemoryLoad()
  if scenario == "pressure" {
    pressure.start()
    inboxWait("start background work") { pressure.passes > 0 }
  }
  let first = pressure.passes
  defer { pressure.stop() }
  func now() -> Double { ProcessInfo.processInfo.systemUptime }
  func expected(_ id: Int, _ arrivals: Int) -> String {
    "Thread \(id) / \(100 + arrivals) unread / 200"
  }
  func key(_ name: String, _ repeated: Bool) {
    send(
      NSEvent.keyEvent(
        with: .keyDown, location: .zero, modifierFlags: [], timestamp: now(),
        windowNumber: window.windowNumber, context: nil, characters: name,
        charactersIgnoringModifiers: name, isARepeat: repeated, keyCode: name == "n" ? 45 : 38)!)
  }
  inboxWait("initial inbox") { status() == expected(0, 0) && covered(0) }
  var arrivals = 0
  var samples = [[String: Any]]()
  let startCPU = clock()
  let start = now()
  for i in 0..<120 {
    let due = start + Double(i) / 60
    let delay = due - now()
    if delay > 0 { RunLoop.main.run(until: Date().addingTimeInterval(delay)) }
    autoreleasepool {
      let tick = now()
      if scenario == "resize" {
        window.setContentSize(NSSize(width: 720 + abs(i % 20 - 10) * 36, height: 600 + i % 10 * 12))
        window.layoutIfNeeded()
      }
      if scenario != "repeat" && i % 5 == 2 {
        arrivals += 1
        key("n", false)
        inboxWait("delivery \(arrivals)") { status() == expected(i, arrivals) }
      }
      let sent = now()
      key("j", i > 0)
      let dispatched = now()
      inboxWait("move \(i + 1)") { status() == expected(i + 1, arrivals) }
      window.layoutIfNeeded()
      let applied = now()
      follow(i + 1 + arrivals)
      inboxWait("follow \(i + 1)") { covered(i + 1) }
      let end = now()
      samples.append([
        "status": status(), "covered": covered(i + 1),
        "start_lag_ms": (tick - due) * 1000, "lead_ms": (sent - tick) * 1000,
        "dispatch_ms": (dispatched - sent) * 1000, "applied_ms": (applied - sent) * 1000,
        "through_follow_ms": (end - tick) * 1000,
      ])
    }
  }
  let seconds = now() - start
  let report: [String: Any] = [
    "case": scenario, "worker": worker, "samples": samples, "seconds": seconds,
    "passes": pressure.passes - first,
    "cpu_pct": 100 * Double(clock() - startCPU) / Double(CLOCKS_PER_SEC) / seconds,
  ]
  try! JSONSerialization.data(withJSONObject: report, options: [.sortedKeys])
    .write(to: URL(fileURLWithPath: "report.json"))
}
