import QuartzCore

// A partially exposed row at either edge belongs to the visible range.
func mailClipCovered(_ y: CGFloat, _ height: CGFloat, _ mounted: Set<Int>) -> Bool {
  let start = max(0, Int(floor(y / 36)))
  let end = min(200, Int(ceil((y + height) / 36)))
  return height > 0 && start < end && (start..<end).allSatisfy(mounted.contains)
}

// Total travel minus net displacement counts the shorter leg twice.
func mailRoundTrip(_ travel: CGFloat, _ displacement: CGFloat, _ viewport: CGFloat) -> Bool {
  viewport > 0 && travel - abs(displacement) >= 2 * viewport
}

private func mailTimings(_ seconds: [Double]) -> [String: Any] {
  guard !seconds.isEmpty else { return ["n": 0] }
  let values = seconds.map { $0 * 1000 }.sorted()
  func percentile(_ fraction: Double) -> Double {
    values[Int(ceil(Double(values.count) * fraction)) - 1]
  }
  return [
    "n": values.count, "p50_ms": percentile(0.5), "p95_ms": percentile(0.95),
    "max_ms": values.last!, "over_8_33ms": values.filter { $0 > 1000 / 120 }.count,
    "over_16_67ms": values.filter { $0 > 1000 / 60 }.count,
  ]
}

// This fixture runs on an actual screen. Input stays in this window. A display
// link target is a timing proxy, not evidence of scanout or a physical gesture.
@MainActor
final class MailLive: NSObject {
  private struct Timing {
    var dispatch = [Double]()
    var commit = [Double]()
    var nextTarget = [Double]()
    var report: [String: Any] {
      [
        "dispatch": mailTimings(dispatch), "to_commit": mailTimings(commit),
        "to_next_target": mailTimings(nextTarget),
      ]
    }
  }

  private let window: NSWindow
  private let host: SessionView
  private var list: SceneScrollView!
  private var link: CADisplayLink?
  private let physical = CommandLine.arguments.contains("--trackpad")
  private let replay = CommandLine.arguments.contains("--replay")
  private var sweep = 0
  private var pending = [(String, Double)]()
  private var committed = [(String, Double)]()
  private var previousFrame = 0.0
  private var intervals = [Double]()
  private var timings = [String: Timing]()
  private var step = 0
  private var cursor = 0
  private var lateFrames = 0
  private var lastMountCount = 0
  private var mountedPerFrame = [Int]()
  private var lateWithMounts = 0
  private var missed = 0
  private var uncovered = 0
  private var posts = 0
  private var quiet = 0
  private var cpu = clock()
  private var began = 0.0
  private var firstWheel: Double?
  private var eventLag = [Double]()
  private var peakOffset = 0.0
  private var previousOffset = 0.0
  private var travel = 0.0
  private var initialOffset = 0.0
  private var preciseDrags = 0
  private var starts = 0
  private var ends = 0
  private var motionFrames = 0
  private var momentumEvents = Set<TimeInterval>()
  private var phases = [String: Int]()
  private var idleEvents = 0
  private var inactiveFrames = 0

  init(_ window: NSWindow, _ host: SessionView) {
    self.window = window
    self.host = host
  }

  func start() {
    precondition(!mailRoundTrip(900, 900, 700))
    precondition(!mailRoundTrip(1300, 0, 700))
    precondition(mailRoundTrip(1600, 200, 700))
    precondition(mailClipCovered(36, 72, [1, 2]))
    precondition(!mailClipCovered(37, 72, [1, 2]))
    precondition(!mailClipCovered(36, 72, [0, 2]))
    precondition(!NSScreen.screens.isEmpty && window.makeFirstResponder(host))
    window.title = "Exact mail test • checking repeat keys"
    DispatchQueue.global().asyncAfter(deadline: .now() + 120) {
      fputs("MailLive timed out waiting for display or input\n", stderr)
      _exit(124)
    }
    DispatchQueue.main.asyncAfter(deadline: .now() + 90) { [weak self] in
      guard let self, self.firstWheel == nil, self.link != nil else { return }
      self.window.orderOut(nil)
      exit(124)
    }
    let driver = host.displayLink(target: self, selector: #selector(frame(_:)))
    link = driver
    driver.add(to: .main, forMode: .common)
  }

  private func text(_ id: String) -> String? {
    guard let node = host.testIds.first(where: { $0.value == id })?.key else { return nil }
    return host.snapshot?.text(node)
  }

  private func covered() -> Bool {
    let mounted = Set(
      host.testIds.compactMap { id, name -> Int? in
        guard name.hasPrefix("thread-"), host.views[id]?.window === window else { return nil }
        return Int(name.dropFirst("thread-".count))
      })
    let clip = list.contentView.bounds
    return mailClipCovered(clip.minY, clip.height, mounted)
  }

  // Responsive scrolling can consume a gesture after one window event.
  // Observe only this list's clip to count the subsequent physical motion.
  @objc private func moved(_ note: Notification) {
    guard firstWheel != nil, link != nil else { return }
    let point = list.mainAxis().offset
    guard point != previousOffset else { return }
    travel += abs(point - previousOffset)
    peakOffset = max(peakOffset, point)
    previousOffset = point
    if let event = NSApp.currentEvent, event.type == .scrollWheel, event.window === window,
      !event.momentumPhase.isEmpty
    {
      momentumEvents.insert(event.timestamp)
    }
    record("clip", CACurrentMediaTime())
  }

  @objc private func scrollStarted(_ note: Notification) { starts += 1 }
  @objc private func scrollEnded(_ note: Notification) { ends += 1 }

  fileprivate func wheel(_ event: NSEvent, _ dispatch: () -> Void) {
    guard physical, let list, step >= 64 else {
      dispatch()
      return
    }
    guard let link else {
      idleEvents += 1
      dispatch()
      return
    }
    let now = CACurrentMediaTime()
    if firstWheel == nil {
      guard event.scrollingDeltaY != 0 || event.phase == .began else {
        dispatch()
        return
      }
      initialOffset = list.mainAxis().offset
      previousOffset = initialOffset
      firstWheel = now
      began = now
      cpu = clock()
      previousFrame = 0
      intervals.removeAll()
      lateFrames = 0
      mountedPerFrame.removeAll()
      lateWithMounts = 0
      link.isPaused = false
      window.title = "Exact mail test • scroll down and back up until asked to stop"
      DispatchQueue.main.asyncAfter(deadline: .now() + 12) { [self] in
        window.title = "Exact mail test • please stop scrolling, measuring idle"
      }
    }
    if !event.momentumPhase.isEmpty { momentumEvents.insert(event.timestamp) }
    let label = !event.momentumPhase.isEmpty ? "momentum" : event.phase.isEmpty ? "wheel" : "drag"
    if label == "drag" && event.hasPreciseScrollingDeltas { preciseDrags += 1 }
    let phase = label == "momentum" ? event.momentumPhase : event.phase
    phases["\(label)_\(phase.rawValue)", default: 0] += 1
    eventLag.append(now - event.timestamp)
    measure(label, dispatch)
    peakOffset = max(peakOffset, list.mainAxis().offset)
  }

  private func measure(_ label: String, _ dispatch: () -> Void) {
    let sent = CACurrentMediaTime()
    dispatch()
    let elapsed = CACurrentMediaTime() - sent
    timings[label, default: Timing()].dispatch.append(elapsed)
    record(label, sent)
  }

  private func record(_ label: String, _ sent: Double) {
    pending.append((label, sent))
    guard pending.count == 1 else { return }
    let observer = CFRunLoopObserverCreateWithHandler(
      nil, CFRunLoopActivity.beforeWaiting.rawValue, true, CFIndex.max
    ) { [weak self] observer, _ in
      guard let self else {
        CFRunLoopObserverInvalidate(observer)
        return
      }
      let time = CACurrentMediaTime()
      // A posted key is complete only after its selected row is on the window.
      if let (label, sent) = self.pending.first, label == "repeat",
        self.text("cursor") != "Thread \(self.cursor)"
      {
        if time - sent < 1 { return }
        self.missed += 1
      }
      CFRunLoopObserverInvalidate(observer)
      for (label, start) in self.pending {
        self.timings[label, default: Timing()].commit.append(time - start)
      }
      self.committed += self.pending
      self.pending.removeAll(keepingCapacity: true)
    }
    CFRunLoopAddObserver(CFRunLoopGetMain(), observer, .commonModes)
  }

  @objc private func frame(_ driver: CADisplayLink) {
    let shown = window.isVisible && window.screen != nil && window.occlusionState.contains(.visible)
    if list == nil {
      guard shown, text("count") == "200 loaded", text("cursor") == "Thread 0",
        let id = host.testIds.first(where: { $0.value == "rows" })?.key,
        let scroll = host.views[id] as? SceneScrollView
      else { return }
      list = scroll
      if physical {
        let nc = NotificationCenter.default
        nc.addObserver(
          self, selector: #selector(moved), name: NSView.boundsDidChangeNotification,
          object: scroll.contentView)
        nc.addObserver(
          self, selector: #selector(scrollStarted),
          name: NSScrollView.willStartLiveScrollNotification, object: scroll)
        nc.addObserver(
          self, selector: #selector(scrollEnded), name: NSScrollView.didEndLiveScrollNotification,
          object: scroll)
      }
      cpu = clock()
      began = CACurrentMediaTime()
      posts = appScrollPostedCount(host)
      quiet = appScrollQuietHits(host)
    }
    if !shown { inactiveFrames += 1 }
    let totalMounts = host.createdViewCount + host.recycledViewCount
    if previousFrame > 0 {
      let mounts = totalMounts - lastMountCount
      mountedPerFrame.append(mounts)
      let gap = driver.timestamp - previousFrame
      intervals.append(gap)
      if gap > 1.5 * (driver.targetTimestamp - driver.timestamp) {
        if mounts > 0 { lateWithMounts += 1 }
        lateFrames += 1
      }
    }
    lastMountCount = totalMounts
    previousFrame = driver.timestamp
    if list.isLiveScrolling { motionFrames += 1 }
    if !covered() { uncovered += 1 }
    peakOffset = max(peakOffset, list.mainAxis().offset)
    for (label, start) in committed {
      timings[label]!.nextTarget.append(driver.targetTimestamp - start)
    }
    committed.removeAll(keepingCapacity: true)
    guard pending.isEmpty else { return }
    if step < 64 {
      let forward = step % 16 < 8
      cursor += forward ? 1 : -1
      let key = forward ? "j" : "k"
      let event = NSEvent.keyEvent(
        with: .keyDown, location: .zero, modifierFlags: [],
        timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
        context: nil, characters: key, charactersIgnoringModifiers: key,
        isARepeat: true, keyCode: forward ? 38 : 40)!
      measure("repeat") { window.sendEvent(event) }
      step += 1
      return
    }
    if replay {
      if sweep == 0 {
        window.title = "Exact mail test • automatic scrolling"
        began = CACurrentMediaTime()
        cpu = clock()
        previousFrame = 0
        intervals.removeAll()
        lateFrames = 0
        mountedPerFrame.removeAll()
        lateWithMounts = 0
      }
      if sweep < 400 {
        sweep += 1
        let step = sweep % 200
        let target = Double(min(step, 200 - step)) * list.mainAxis().maximum / 100
        measure("sweep") {
          precondition(scriptAppScroll(host, list.nodeId, target))
        }
        return
      }
      if sweep == 400 {
        sweep += 1
        precondition(scriptAppScrollSettle(host, list.nodeId))
        return
      }
      guard settled && abs(list.mainAxis().offset) <= 1 && covered() else { return }
    }
    if physical {
      guard let firstWheel else {
        window.title = "Exact mail test • two-finger scroll down and back up, including a flick"
        driver.isPaused = true
        return
      }
      let elapsed = CACurrentMediaTime() - firstWheel
      guard elapsed >= 13, elapsed > 18 || settled else { return }
    }
    finish()
  }

  private var settled: Bool {
    !list.isLiveScrolling && host.scrollReports.pending.isEmpty
      && !host.scrollReports.settle.contains(list.nodeId)
      && !host.scrollReports.skipped.contains(list.nodeId)
  }

  private func finish() {
    NotificationCenter.default.removeObserver(self)
    link?.invalidate()
    link = nil
    let duration = CACurrentMediaTime() - began
    let activeCPU = 100 * Double(clock() - cpu) / (Double(CLOCKS_PER_SEC) * duration)
    let revision = host.snapshot!.header.revision
    let posted = appScrollPostedCount(host)
    let displacement = list.mainAxis().offset - initialOffset
    let roundTrip = mailRoundTrip(travel, displacement, list.contentView.bounds.height)
    let validScroll =
      !physical
      || (settled && roundTrip && preciseDrags > 0 && posted > posts
        && starts > 0 && ends > 0 && timings["clip"] != nil && timings["drag"] != nil)
    var report: [String: Any] = [
      "mode": replay ? "replay" : physical ? "physical" : "keys",
      "worker": macCoreOffMain,
      "live_starts": starts, "live_ends": ends, "live_frames": motionFrames,
      "observed_momentum_events": momentumEvents.count,
      "travel_pt": travel, "valid_scroll": validScroll,
      "precise_drags": preciseDrags, "round_trip": roundTrip, "phases": phases,
      "event_lag": mailTimings(eventLag),
      "peak_offset": peakOffset, "settled": settled, "occluded_frames": inactiveFrames,
      "max_hz": window.screen?.maximumFramesPerSecond ?? 0,
      "input":
        "synthetic key repeats, display-paced clip movement for replay, window wheel input for physical",
      "timing":
        "dispatch to beforeWaiting after commit and subsequent display-link target, in-process proxies",
      "trial_cpu_pct": activeCPU, "trial_seconds": duration,
      "frame_intervals": mailTimings(intervals), "late_frames": lateFrames,
      "mount_frames": mountedPerFrame.filter { $0 > 0 }.count,
      "peak_mounts": mountedPerFrame.max() ?? 0, "total_mounts": mountedPerFrame.reduce(0, +),
      "late_with_mounts": lateWithMounts,
      "missed_moves": missed, "uncovered_frames": uncovered,
      "offset": list.mainAxis().offset, "scroll_posted": posted - posts,
      "scroll_quiet": appScrollQuietHits(host) - quiet,
    ]
    for (key, timing) in timings { report[key] = timing.report }
    if let keys = timings["repeat"]?.commit, let first = keys.first {
      report["first_key_ms"] = first * 1000
      report["warm_keys"] = mailTimings(Array(keys.dropFirst()))
      report["slow_keys"] = keys.enumerated().compactMap { index, time in
        time > 1.0 / 60.0 ? index + 1 : nil
      }
    }
    var wakes = 0
    let observer = CFRunLoopObserverCreateWithHandler(
      nil, CFRunLoopActivity.afterWaiting.rawValue, true, 0
    ) { _, _ in wakes += 1 }
    CFRunLoopAddObserver(CFRunLoopGetMain(), observer, .commonModes)
    let idleCPU = clock()
    let start = CACurrentMediaTime()
    DispatchQueue.main.asyncAfter(deadline: .now() + 5) { [self] in
      CFRunLoopObserverInvalidate(observer)
      let elapsed = CACurrentMediaTime() - start
      report["idle_cpu_pct"] = 100 * Double(clock() - idleCPU) / (Double(CLOCKS_PER_SEC) * elapsed)
      report["idle_seconds"] = elapsed
      report["idle_loop_wakes"] = wakes
      report["idle_scroll_posts"] = appScrollPostedCount(host) - posted
      report["idle_revision_changed"] = host.snapshot!.header.revision != revision
      report["idle_wheels"] = idleEvents
      try! JSONSerialization.data(withJSONObject: report, options: [.prettyPrinted, .sortedKeys])
        .write(to: URL(fileURLWithPath: "report.json"))
      let ok =
        missed == 0 && uncovered == 0 && validScroll && inactiveFrames == 0 && idleEvents == 0
        && host.snapshot!.header.revision == revision && appScrollPostedCount(host) == posted
      window.orderOut(nil)
      if !ok { exit(1) }
      NSApp.terminate(nil)
    }
  }
}

extension ExactWindow {
  override func sendEvent(_ event: NSEvent) {
    guard event.type == .scrollWheel,
      let observer = (NSApp.delegate as? ExactMacAppDelegate)?.mailLive
    else {
      super.sendEvent(event)
      return
    }
    observer.wheel(event) { super.sendEvent(event) }
  }
}
