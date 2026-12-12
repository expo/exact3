extension ExactMacAppDelegate {
  @MainActor func exerciseWindow() {
    let visible = !ProcessInfo.processInfo.arguments.contains("--exact-background")
    precondition(!visible || !NSScreen.screens.isEmpty)
    applicationDidFinishLaunching(Notification(name: NSApplication.didFinishLaunchingNotification))
    guard let window, let host = sessionView else { preconditionFailure("missing window") }
    func find(_ name: String) -> UInt32? { host.testIds.first { $0.value == name }?.key }
    func text(_ name: String) -> String {
      guard let id = find(name) else { return "" }
      return host.snapshot?.text(id) ?? ""
    }
    func expect(_ name: String, _ value: String) {
      if text(name) != value {
        fatalError("\(name) expected \(value), got \(text(name))")
      }
    }
    func until(_ label: String, _ ready: () -> Bool) {
      let timeout = Date().addingTimeInterval(30)
      while !ready() {
        if Date() > timeout {
          fatalError(
            "timed out waiting for \(label) at \(text("cursor")), \(text("count")), \(text("mode"))"
          )
        }
        _ = RunLoop.main.run(mode: .default, before: Date().addingTimeInterval(0.01))
      }
    }
    func layout() {
      window.layoutIfNeeded()
      if visible { window.displayIfNeeded() }
    }
    layout()
    until("first rows") {
      text("cursor") == "Thread 0" && text("count") == "200 loaded" && find("thread-0") != nil
    }
    layout()
    let processStart = exact_process_start()
    precondition(processStart > 0)
    let launch =
      (CFAbsoluteTimeGetCurrent() + kCFAbsoluteTimeIntervalSince1970 - processStart) * 1000
    let rows = host.testIds.values.filter { $0.hasPrefix("thread-") }.count
    precondition((1..<200).contains(rows), "expected a virtualized window, got \(rows)")
    let list = find("rows")!
    let scroll = host.views[list] as! SceneScrollView
    let first = host.snapshot!.node(find("thread-0")!)!
    precondition(first.height == 36)
    let required = Int(ceil(scroll.contentSize.height / CGFloat(first.height)))
    let coversViewport = (0..<required).allSatisfy { find("thread-\($0)") != nil }
    if !visible { window.becomeKey() }
    precondition(window.makeFirstResponder(host))

    let observeEdit = ProcessInfo.processInfo.environment["EXACT_MAIL_EDIT_TURN"] == "1"
    var firstPaletteEditTurn: [String: Double] = [:]
    var cursor = 0
    var samples = [String: [Double]]()
    var counts = [String: [String: Int]]()
    func measure(_ label: String, _ action: () -> Void) {
      var labels = [label]
      if label == "escape" {
        labels.append("escape_" + text("mode"))
      } else if label == "palette" || label == "palette_focus" {
        labels.append((samples[label] == nil ? "first_" : "warm_") + label)
      }
      let previous = host.snapshot!.header.revision
      let created = host.createdViewCount
      let recycled = host.recycledViewCount
      let loops = host.keyLoopRebuildCount
      let scrollReports = appScrollPostedCount(host)
      let start = DispatchTime.now().uptimeNanoseconds
      action()
      let dispatched = DispatchTime.now().uptimeNanoseconds
      let isScroll = ["scroll", "follow", "flick", "sweep"].contains(label)
      if macCoreOffMain && !isScroll && label != "f13" && !label.hasSuffix("_focus") {
        until(label) {
          // A pending focus or selection change can publish first.
          guard host.snapshot?.header.revision != previous else { return false }
          switch label {
          case "repeat_j_30ms", "repeat_j_60hz": return text("cursor") == "Thread \(cursor + 1)"
          case "escape": return text("mode") == "list"
          case "palette", "search", "compose": return text("mode") == label
          case "palette_insert", "search_insert": return text("filter-value") == "i"
          case "compose_insert": return text("body-value") == "a"
          case "enter": return text("mode") == "conversation"
          default: return true
          }
        }
      }
      layout()
      let elapsed = Double(DispatchTime.now().uptimeNanoseconds - start) / 1_000_000
      if isScroll {
        labels.append(label + (appScrollPostedCount(host) == scrollReports ? "_quiet" : "_posted"))
      } else {
        samples[label + "_dispatch", default: []].append(Double(dispatched - start) / 1e6)
      }
      let changed = host.snapshot!.header.revision != previous
      for label in labels {
        samples[label, default: []].append(elapsed)
        counts[label, default: [:]]["published", default: 0] += changed ? 1 : 0
        counts[label]!["created", default: 0] += host.createdViewCount - created
        counts[label]!["recycled", default: 0] += host.recycledViewCount - recycled
        counts[label]!["key_loops", default: 0] += host.keyLoopRebuildCount - loops
        counts[label]!["last_placements", default: 0] += changed ? host.lastApplyPlacementCount : 0
      }
    }
    func key(
      _ label: String, _ value: String, _ code: UInt16, command: Bool = false,
      repeated: Bool = false, awaitRow: Int? = nil
    ) {
      let event = NSEvent.keyEvent(
        with: .keyDown, location: .zero, modifierFlags: command ? .command : [],
        timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
        context: nil, characters: value, charactersIgnoringModifiers: value, isARepeat: repeated,
        keyCode: code)!
      measure(label) {
        if command {
          precondition(host.performKeyEquivalent(with: event), "shortcut not delivered")
        } else {
          host.keyDown(with: event)
        }
        if let row = awaitRow {
          until("\(label) row \(row)") {
            text("cursor") == "Thread \(row)" && text("count") == "200 loaded"
          }
        }
      }
      // A changed cursor alone cannot prove that recycled views show the new mailbox.
      if label == "tab_rows", let first = awaitRow {
        for index in first..<(first + required) {
          let children = host.snapshot!.children(find("thread-\(index)")!)
          let subject = host.views[children[2]] as! SceneTextView
          precondition(subject.accessibilityLabel()?.hasSuffix(" #\(index)") == true)
        }
      }
    }
    func escape() {
      precondition(window.makeFirstResponder(host))
      key("escape", "\u{1b}", 53)
      expect("mode", "list")
    }
    key("first_j", "j", 38)
    expect("cursor", "Thread 1")
    let usable =
      (CFAbsoluteTimeGetCurrent() + kCFAbsoluteTimeIntervalSince1970 - processStart) * 1000
    key("first_k", "k", 40)
    expect("cursor", "Thread 0")
    // Let AppKit finish menu setup and one-time service lookups between cold and steady runs.
    let menuStart = ProcessInfo.processInfo.systemUptime
    RunLoop.main.run(until: Date().addingTimeInterval(0.2))
    let settleTime = (ProcessInfo.processInfo.systemUptime - menuStart) * 1000
    func labelImage(_ row: Int, _ column: Int) -> AnyObject {
      let child = host.snapshot!.children(find("thread-\(row)")!)[column]
      let label = host.views[child] as! SceneTextView
      label.updateLayer()
      return label.layer!.contents! as AnyObject
    }
    if macCoreOffMain {
      precondition(labelImage(0, 0) === labelImage(1, 0), "duplicate checkbox bitmap")
      precondition(labelImage(1, 1) === labelImage(11, 1), "duplicate sender bitmap")
      precondition(labelImage(1, 1) !== labelImage(6, 1), "different weights shared a bitmap")
      precondition(labelImage(1, 1) !== labelImage(2, 1), "different senders shared a bitmap")
    }
    for cycle in 0..<24 {
      key("x", "x", 7)
      expect("checked", "1 selected")
      if cycle == 0 && macCoreOffMain {
        precondition(labelImage(0, 0) !== labelImage(1, 0), "stale checkmark")
      }
      key("j", "j", 38)
      expect("cursor", "Thread 1")
      key("x", "x", 7)
      expect("checked", "2 selected")
      key("e", "e", 14)
      expect("done", "2 done")
      expect("count", "198 loaded")
      expect("cursor", "Thread 3")
      key("z", "z", 6)
      expect("done", "0 done")
      expect("count", "200 loaded")
      expect("cursor", "Thread 1")
      key("x", "x", 7)
      expect("checked", "1 selected")
      key("k", "k", 40)
      expect("cursor", "Thread 0")
      key("x", "x", 7)
      expect("checked", "0 selected")
      key("f13", "\u{f710}", 105)
      expect("cursor", "Thread 0")
      key("tab_rows", "\t", 48, awaitRow: 50_000)
      key("tab_rows", "\t", 48, awaitRow: 0)
      key("enter", "\r", 36)
      expect("mode", "conversation")
      precondition(!text("subject").isEmpty)
      escape()
      for mode in ["palette", "search"] {
        let firstEdit = observeEdit && mode == "palette" && firstPaletteEditTurn.isEmpty
        let startOfEdit = firstEdit ? DispatchTime.now().uptimeNanoseconds : 0
        let startCPU = firstEdit ? clock() : 0
        if mode == "palette" {
          key(mode, "k", 40, command: true)
        } else {
          key(mode, "/", 44)
        }
        expect("mode", mode)
        let field = host.views[find("query")!] as! SceneTextField
        measure(mode + "_focus") { precondition(window.makeFirstResponder(field)) }
        let editor = field.currentEditor() as! NSTextView
        measure(mode + "_insert") {
          editor.insertText("i", replacementRange: NSRange(location: 0, length: 0))
        }
        if firstEdit {
          // Stop the timer at the first idle boundary. Measure synchronous dispatch,
          // focus, insertion and any queued work that runs before AppKit waits.
          let observer = CFRunLoopObserverCreateWithHandler(
            nil, CFRunLoopActivity.beforeWaiting.rawValue, false, CFIndex.max
          ) { _, _ in
            firstPaletteEditTurn = [
              "wall_ms": Double(DispatchTime.now().uptimeNanoseconds - startOfEdit) / 1e6,
              "cpu_ms": Double(clock() - startCPU) * 1e3 / Double(CLOCKS_PER_SEC),
            ]
          }
          CFRunLoopAddObserver(CFRunLoopGetMain(), observer, .commonModes)
          until("first edit run-loop turn") { !firstPaletteEditTurn.isEmpty }
        }
        expect("filter-value", "i")
        if mode == "search" { precondition(text("count") != "200 loaded") }
        escape()
      }
      key("compose", "c", 8)
      expect("mode", "compose")
      let editor = (host.views[find("body")!] as! SceneTextAreaScroll).textArea
      precondition(window.makeFirstResponder(editor))
      measure("compose_insert") {
        editor.insertText("a", replacementRange: NSRange(location: 0, length: 0))
      }
      expect("body-value", "a")
      escape()
    }
    key("tab_rows", "\t", 48, awaitRow: 50_000)
    key("end_rows", "\u{f72b}", 119, awaitRow: 99_999)
    key("home_rows", "\u{f729}", 115, awaitRow: 50_000)
    key("tab_rows", "\t", 48, awaitRow: 0)

    var missed = 0
    func paced(_ count: Int, hz: Double, _ action: (Int) -> Void) -> Double {
      let start = ProcessInfo.processInfo.systemUptime
      for i in 0..<count {
        let wait = start + Double(i) / hz - ProcessInfo.processInfo.systemUptime
        if wait > 0 { RunLoop.main.run(until: Date().addingTimeInterval(wait)) }
        autoreleasepool { action(i) }
      }
      // Complete the last tick, too. Its asynchronous follow scroll must
      // not get charged to the first key of the next measurement.
      let remaining = start + Double(count) / hz - ProcessInfo.processInfo.systemUptime
      if remaining > 0 { RunLoop.main.run(until: Date().addingTimeInterval(remaining)) }
      return ProcessInfo.processInfo.systemUptime - start
    }
    func moveList(to point: Double) {
      precondition(scriptAppScroll(host, list, point))
    }
    func covered() -> Bool {
      let clip = scroll.contentView.bounds
      let mounted = Set(host.testIds.values)
      let lo = max(0, Int(floor(clip.minY / 36)))
      let hi = min(200, Int(ceil(clip.maxY / 36)))
      return lo < hi && (lo..<hi).allSatisfy { mounted.contains("thread-\($0)") }
    }
    func settle() {
      precondition(scriptAppScrollSettle(host, list))
      if macCoreOffMain {
        until("scroll settlement") { covered() }
      }
    }
    // Follow the selection by moving the native clip view once it would leave the viewport.
    // Keep the follow work separate so the raw dispatch cost remains visible.
    var late = 0
    var maxLag = 0.0
    func repeatKeys(_ count: Int, period: Double, label: String) -> Double {
      let start = ProcessInfo.processInfo.systemUptime
      return paced(count, hz: 1 / period) { i in
        let lateness = ProcessInfo.processInfo.systemUptime - start - Double(i) * period
        maxLag = max(maxLag, lateness)
        if lateness > period { late += 1 }
        key(label, "j", 38, repeated: true)
        cursor += 1
        if text("cursor") != "Thread \(cursor)" { missed += 1 }
        let offset = max(0, Double((cursor + 1) * 36) - Double(scroll.contentSize.height))
        if offset > 0 {
          measure("follow") { moveList(to: offset) }
        }
        precondition(find("thread-\(cursor)") != nil, "unmounted selection \(cursor)")
      }
    }
    func cpuPercent(_ start: clock_t, _ duration: Double) -> Double {
      100 * Double(clock() - start) / (Double(CLOCKS_PER_SEC) * duration)
    }
    let normalStart = clock()
    let normalSeconds = repeatKeys(40, period: 0.03, label: "repeat_j_30ms")
    let normalCPU = cpuPercent(normalStart, normalSeconds)
    let repeatStart = clock()
    let repeatSeconds = repeatKeys(120, period: 1 / 60, label: "repeat_j_60hz")
    let repeatCPU = cpuPercent(repeatStart, repeatSeconds)
    moveList(to: 0)
    settle()
    let posted = appScrollPostedCount(host)
    let quiet = appScrollQuietHits(host)
    let scrollStart = clock()
    let scrollSeconds = paced(240, hz: 120) { i in
      measure("scroll") { moveList(to: Double((i + 1) * 12)) }
    }
    let scrollCPU = cpuPercent(scrollStart, scrollSeconds)
    settle()
    let axis = scroll.mainAxis()
    if abs(axis.offset - 2880) > 1 || find("thread-80") == nil || find("thread-0") != nil {
      fatalError("scroll offset \(axis.offset), maximum \(axis.maximum)")
    }
    let scrollQuiet = appScrollQuietHits(host) - quiet
    let scrollPosted = appScrollPostedCount(host) - posted
    moveList(to: 0)
    settle()
    // Full-height, paced travel in both directions. Count coverage before
    // the next input so enqueue time alone cannot pass for presentation.
    var gaps = 0
    var lateTicks = 0
    var lastTick = ProcessInfo.processInfo.systemUptime
    let sweepCPUStart = clock()
    let sweepSeconds = paced(400, hz: 60) { i in
      let now = ProcessInfo.processInfo.systemUptime
      if now - lastTick > 1.5 / 60 { lateTicks += 1 }
      lastTick = now
      if !covered() { gaps += 1 }
      let step = (i + 1) % 200
      let offset = Double(min(step, 200 - step)) * axis.maximum / 100
      measure("sweep") { moveList(to: offset) }
    }
    settle()
    let sweepCPU = cpuPercent(sweepCPUStart, sweepSeconds)
    precondition(abs(scroll.mainAxis().offset) <= 1 && covered())
    let steps = Int(ceil(axis.maximum / 54))
    precondition(steps > 40 && steps < 200)
    for i in 1...steps {
      measure("flick") { moveList(to: min(axis.maximum, Double(i * 54))) }
      if i % 8 == 0 { RunLoop.main.run(until: Date().addingTimeInterval(0.005)) }
    }
    settle()
    precondition(find("thread-199") != nil, "flick failed to reach last row")
    // A burst on one displayed revision must retain the order of all
    // delivered keys. Reading after every event would hide dropped input.
    for (direction, row) in [("k", 144), ("j", 160)] {
      let code: UInt16 = direction == "k" ? 40 : 38
      for _ in 0..<16 {
        let event = NSEvent.keyEvent(
          with: .keyDown, location: .zero, modifierFlags: [],
          timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
          context: nil, characters: direction, charactersIgnoringModifiers: direction,
          isARepeat: true, keyCode: code)!
        host.keyDown(with: event)
      }
      until("burst " + direction) { text("cursor") == "Thread \(row)" }
    }
    // A layout may produce different characters at the same physical key position.
    // Check this after the cold shortcut measurement to avoid initializing keyboard services.
    let chords: [(String, String, NSEvent.ModifierFlags, String)] = [
      ("k", "k", .command, "Meta+K"),
      ("ä", "ä", .command, "Meta+ä"),
      ("+", "+", [.command, .shift], "Meta+Shift+Plus"),
      ("", "e", [.command, .option], "Meta+Option+E"),
    ]
    for (characters, logicalKey, flags, chord) in chords {
      let event = NSEvent.keyEvent(
        with: .keyDown, location: .zero, modifierFlags: flags,
        timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
        context: nil, characters: characters, charactersIgnoringModifiers: logicalKey,
        isARepeat: false, keyCode: 40)!
      precondition(
        MacKeyChord.from(event) == MacKeyChord.parse(chord),
        "shortcut retranslated the event using the physical key code")
    }
    var timings = [String: [String: Any]]()
    for (label, values) in samples {
      let sorted = values.sorted()
      func percentile(_ p: Double) -> Double {
        sorted[Int(ceil(p * Double(sorted.count))) - 1]
      }
      timings[label] = [
        "n": sorted.count, "p50_ms": percentile(0.5), "p95_ms": percentile(0.95),
        "max_ms": sorted.last!, "over_8_33ms": sorted.filter { $0 > 1000 / 120 }.count,
        "over_16ms": sorted.filter { $0 > 16 }.count,
        "over_100ms": sorted.filter { $0 > 100 }.count, "work": counts[label] ?? [:],
      ]
    }
    var report: [String: Any] = [
      "worker": macCoreOffMain, "sweep_late": lateTicks, "sweep_gaps": gaps,
      "sweep_cpu_pct": sweepCPU,
      "startup_settle_ms": settleTime, "visible": visible, "launch_rows_ms": launch,
      "launch_first_key_ms": usable, "initial_mounted": rows,
      "repeat_30ms_cpu_pct": normalCPU, "repeat_60hz_cpu_pct": repeatCPU,
      "scroll_cpu_pct": scrollCPU,
      "viewport_rows": required, "covers_viewport": coversViewport,
      "repeat_30ms_seconds": normalSeconds, "late_keys": late, "max_key_lag_ms": maxLag * 1000,
      "missed_moves": missed, "repeat_seconds": repeatSeconds, "scroll_seconds": scrollSeconds,
      "scroll_quiet": scrollQuiet,
      "scroll_posted": scrollPosted,
      "actions": timings,
      "tab_rows_ms": samples["tab_rows"]!,
    ]
    if observeEdit { report["first_palette_edit_turn"] = firstPaletteEditTurn }
    func ownedTrackingAreas(_ view: NSView) -> Int {
      let own = view.trackingAreas.filter {
        $0.owner is SessionView || $0.owner is SceneBoxView || $0.owner is SceneTextView
      }.count
      return own + view.subviews.reduce(0) { $0 + ownedTrackingAreas($1) }
    }
    report["tracking_areas"] = ownedTrackingAreas(host)
    report["key_loop_rebuilds"] = host.keyLoopRebuildCount
    var usage = rusage()
    precondition(getrusage(RUSAGE_SELF, &usage) == 0)
    report["peak_rss_bytes"] = usage.ru_maxrss
    if visible {
      let cpu = clock()
      let start = ProcessInfo.processInfo.systemUptime
      RunLoop.main.run(until: Date().addingTimeInterval(5))
      report["idle_cpu_pct"] = cpuPercent(cpu, ProcessInfo.processInfo.systemUptime - start)
    }
    // Exercise cache invalidation after collecting timing and memory samples.
    let sample = SceneTextView(frame: NSRect(x: 0, y: 0, width: 72.1, height: 24))
    scroll.flippedDoc.addSubview(sample)
    defer { sample.removeFromSuperview() }
    func bitmap(_ spacing: Float = 0, text: String = "Sample") -> CGImage {
      sample.configure(
        text: text, font: .systemFont(ofSize: 13), lightInk: 0xff00_00ff,
        darkInk: 0x0000_ffff, hasInk: true, alignment: .left, decoration: 0,
        spacing: spacing, lineHeight: nil, clamp: 1, ellipsis: false, whitespace: 0)
      sample.updateLayer()
      return sample.layer!.contents! as! CGImage
    }
    sample.appearance = NSAppearance(named: .aqua)
    let light = bitmap()
    precondition(bitmap() === light)
    sample.appearance = NSAppearance(named: .darkAqua)
    let dark = bitmap()
    precondition(!CFEqual(light.dataProvider!.data!, dark.dataProvider!.data!), "stale ink")
    sample.setFrameSize(NSSize(width: 72.2, height: 24))
    let wider = bitmap()
    precondition(wider !== dark, "fractional size change reused the old layout")
    precondition(bitmap(2) !== wider, "stale letter spacing")
    sample.resetForRecycle()
    precondition(sample.layer!.contents == nil && sample.accessibilityLabel() == "")
    sample.appearance = NSAppearance(named: .aqua)
    sample.setFrameSize(NSSize(width: 72.1, height: 24))
    let restored = bitmap()
    precondition(sample.accessibilityLabel() == "Sample")
    if macCoreOffMain {
      precondition(restored === light)
      // Fill one complete turn of the cache and check both ends after eviction.
      let oldest = bitmap(text: "0")
      let second = bitmap(text: "1")
      for n in 2...32 { _ = bitmap(text: String(n)) }
      precondition(bitmap(text: "1") === second)
      precondition(bitmap(text: "0") !== oldest)
      func checkBypass(_ text: String) {
        let image = bitmap(text: text)
        _ = bitmap(text: "other")
        precondition(bitmap(text: text) !== image)
      }
      checkBypass(String(repeating: "a", count: 33))
      sample.setFrameSize(NSSize(width: 750, height: 32))
      let compact = bitmap(text: "Status #42")
      let fullWidth = Int(ceil(sample.bounds.width * sample.layer!.contentsScale))
      precondition(compact.width < fullWidth / 2, "short label allocated a full row")
      precondition(bitmap(text: "Status ✓").width == fullWidth)
      sample.setFrameSize(NSSize(width: 750, height: 320))
      checkBypass("oversized label")
    }
    if macCoreOffMain {
      let probe = SceneScrollView(nodeId: list, frame: scroll.frame)
      probe.host = host
      let doc = probe.flippedDoc
      let top = SceneBoxView(nodeId: 1, frame: NSRect(x: 0, y: 0, width: 100, height: 30))
      let bottom = SceneBoxView(nodeId: 2, frame: NSRect(x: 0, y: 30, width: 100, height: 30))
      let caption = SceneTextView(frame: top.bounds)
      top.addSubview(caption)
      doc.addSubview(bottom)
      doc.addSubview(top)
      let rows = [top, bottom]
      precondition(!deferAppScrollOrder(doc, rows))
      probe.isLiveScrolling = true
      top.isPressable = true
      precondition(!deferAppScrollOrder(doc, rows))
      top.isPressable = false
      bottom.setFrameOrigin(NSPoint(x: 0, y: 29))
      precondition(!deferAppScrollOrder(doc, rows))
      bottom.setFrameOrigin(NSPoint(x: 0, y: 30))
      caption.setFrameOrigin(NSPoint(x: 0, y: 1))
      precondition(!deferAppScrollOrder(doc, rows))
      caption.setFrameOrigin(.zero)
      if host.rowRecycleAllowed {
        precondition(deferAppScrollOrder(doc, rows) && doc.subviews.first === bottom)
        _ = doc.accessibilityChildren()
        precondition(doc.subviews.first === top)
        bottom.setFrameOrigin(.zero)
        top.setFrameOrigin(NSPoint(x: 0, y: 30))
        precondition(deferAppScrollOrder(doc, [bottom, top]))
        probe.isLiveScrolling = false
        precondition(doc.subviews.first === bottom)
      }

      // Pin the quiet interval in viewports from the end, independent of worker timing.
      let end = scroll.mainAxis().maximum
      let port = scroll.contentView.bounds.height
      moveList(to: end)
      host.enqueueMacScroll(scroll, allowQuiet: false, interactive: false)
      host.flushMacScrollReports()
      let before = appScrollPostedCount(host)
      func back(_ fraction: Double, within quiet: ClosedRange<Double> = 0...0.35) {
        host.scrollReports.quiet[list] = (
          host.snapshot!.header.revision, scroll.bounds.size,
          end - quiet.upperBound * port, end - quiet.lowerBound * port
        )
        scroll.contentView.scroll(to: NSPoint(x: 0, y: end - fraction * port))
        host.enqueueMacScroll(scroll, allowQuiet: true, interactive: true)
      }
      for step in [0.08, 0.16, 0.24, 0.32, 0.16, 0.0, 0.17] {
        back(step)
        host.flushMacScrollReports()
      }
      precondition(appScrollPostedCount(host) == before, "ordinary travel should stay quiet")
      back(0.34)
      precondition(host.scrollReports.pending[list]?.offset == scroll.mainAxis().offset)
      // A reversal in the same run-loop turn must replace the queued offset.
      back(0.18)
      precondition(host.scrollReports.pending[list]?.offset == scroll.mainAxis().offset)
      host.flushMacScrollReports()
      precondition(appScrollPostedCount(host) == before + 1)

      // A jump widens the quiet interval. Four small steps should trigger a
      // report before a fifth would look like another jump in either direction.
      back(0.70)
      host.flushMacScrollReports()
      for direction in [1.0, -1.0] {
        let start = direction > 0 ? 0.70 : 1.10
        let quiet = direction > 0 ? 0.35...1.55 : 0.25...1.45
        for step in 1...3 {
          back(start + direction * Double(step) * 0.10, within: quiet)
          precondition(host.scrollReports.pending[list] == nil)
        }
        back(start + direction * 0.40, within: quiet)
        guard host.scrollReports.pending[list]?.offset == scroll.mainAxis().offset else {
          fatalError("expected an early refill inside the widened quiet interval")
        }
        host.flushMacScrollReports()
      }
      // Nothing needs refilling when the quiet interval reaches the end.
      back(0.30, within: 0...1.05)
      precondition(host.scrollReports.pending[list] == nil)
      settle()
    }
    try! JSONSerialization.data(withJSONObject: report, options: [.prettyPrinted, .sortedKeys])
      .write(
        to: URL(fileURLWithPath: "report.json"))
  }
}
