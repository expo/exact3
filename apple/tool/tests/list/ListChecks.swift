import UIKit

// The paged list and the debounce on UIKit (apple/tool/tests/list.rs). A hand-built UITableView
// of the same rows, frame and margin loads its next page from scrollViewDidScroll; the same
// scripted drag and fling move both, one offset a frame, and each must ask for each page at the
// same offset and never twice. Then the search field, typed on the machine's clock: one wake,
// at the debounce, asks once; closing the search leaves no wake armed; an idle app arms no
// timer and wakes nothing for five seconds. Writes Documents/list.json.

/// The control: pages of 40 rows of 44 pt, the next asked when the last row meets the port
/// extended by half a port (`reach-margin="0px 50%"`), the fourth page the last.
final class HandBuilt: NSObject, UITableViewDataSource, UITableViewDelegate {
  let table = UITableView(frame: .zero, style: .plain)
  var rows = 40, asked: [(page: Int, offset: Double)] = [], last = false
  var label = ""
  override init() {
    super.init()
    table.dataSource = self
    table.delegate = self
    table.rowHeight = 44
    table.estimatedRowHeight = 44
    table.register(UITableViewCell.self, forCellReuseIdentifier: "row")
    table.separatorStyle = .none
    table.contentInsetAdjustmentBehavior = .never
  }
  func tableView(_ t: UITableView, numberOfRowsInSection s: Int) -> Int { rows }
  func tableView(_ t: UITableView, cellForRowAt i: IndexPath) -> UITableViewCell {
    let cell = t.dequeueReusableCell(withIdentifier: "row", for: i)
    cell.textLabel?.text = "Row \(i.row)"
    return cell
  }
  func scrollViewDidScroll(_ s: UIScrollView) {
    let offset = Double(s.contentOffset.y)
    let port = Double(s.bounds.height)
    let lastRow = Double(rows - 1) * 44
    guard !last, lastRow < offset + port + port / 2 else { return }
    let page = rows / 40 + 1
    asked.append((page, offset))
    rows += 40
    last = page == 4
    table.reloadData()
  }
}

final class ListChecks {
  weak var host: SessionView?
  let control = HandBuilt()
  var failures: [String] = [], frames = 0, step = "start", stepFrames = 0
  var script: [Double] = [], velocity = 0.0, offset = 0.0
  var tick: Timer?, typedAt = 0.0, wakesBefore = 0, idleWakes = 0, loopWakes = 0
  var report: [String: Any] = [:]
  var idleObserver: CFRunLoopObserver?
  var postsClose = false
  private var closeWakeArmed: Bool?
  func recordCloseWake(_ armed: Bool) { closeWakeArmed = armed }
  init(_ host: SessionView) {
    self.host = host
    if CommandLine.arguments.contains("--captured-inputs-suite") { return }
    if let rows = argument("--list-window-work").flatMap(Int.init) {
      let check = ListWindowWork(host, rows: rows)
      let timer = Timer(timeInterval: 1.0 / 60, repeats: true) { timer in
        if check.frame() { timer.invalidate() }
      }
      tick = timer
      RunLoop.main.add(timer, forMode: .common)
      return
    }
    // Every request is answered at once from the app's own data (fixtures.json).
    if let session = host.session,
      let url = Bundle.main.url(forResource: "fixtures", withExtension: "json"),
      let fixtures = try? Data(contentsOf: url),
      !fixtures.withUnsafeBytes({
        exact_session_fixtures(session, $0.bindMemory(to: UInt8.self).baseAddress, $0.count)
      })
    {
      failures.append("fixtures refused: \(host.sessionError())")
    }
    tick = Timer(timeInterval: 1.0 / 60, repeats: true) { [weak self] _ in self?.frame() }
    RunLoop.main.add(tick!, forMode: .common)
  }
  var scroll: UIScrollView? { host?.views.values.compactMap { $0 as? UIScrollView }.first }
  var field: UITextField? { host?.views.values.compactMap { $0 as? UITextField }.first }
  var state: [String] {
    let text =
      host?.views.values.compactMap { ($0 as? UILabel)?.text }.first {
        $0.filter { $0 == "|" }.count == 3
      } ?? ""
    return text.split(separator: "|").map(String.init)
  }
  /// The engine's turns, read through the development drive.
  func turns() -> [[String: Any]] {
    guard let session = host?.session else { return [] }
    let text = Array(#"{"inspect":true}"#.utf8).withUnsafeBufferPointer { b in
      stringBytes { exact_session_drive(session, b.baseAddress, b.count, $0) }
    }
    let value = (try? JSONSerialization.jsonObject(with: Data(text.utf8))) as? [String: Any]
    return value?["turns"] as? [[String: Any]] ?? []
  }
  /// Each turn that wrote the list's edge count: the offset its report carried, and whether
  /// it asked for a page.
  func edges() -> [(offset: Double, asked: Bool)] {
    turns().compactMap { t in
      guard
        (t["writes"] as? [[String: Any]])?.contains(where: { $0["slot"] as? String == "edges" })
          == true,
        let observed = ((t["cause"] as? [String: Any])?["Event"] as? [String: Any])?["Observed"]
          as? [String: Any]
      else { return nil }
      let bytes = (observed["value"] as? [NSNumber])?.map { $0.uint8Value } ?? []
      let offset = Double(String(decoding: bytes, as: UTF8.self)) ?? -1
      return (offset, !((t["released"] as? [Any]) ?? []).isEmpty)
    }
  }
  /// Clock turns that asked for something: the debounce's search.
  func searches() -> Int {
    turns().filter { t in
      (t["cause"] as? [String: Any])?["ClockFired"] != nil
        && !((t["released"] as? [Any]) ?? []).isEmpty
    }.count
  }
  func move(_ to: Double) {
    guard let scroll = scroll else { return }
    for s in [scroll, control.table] as [UIScrollView] {
      let maximum = max(0, Double(s.contentSize.height - s.bounds.height))
      s.setContentOffset(CGPoint(x: 0, y: min(to, maximum)), animated: false)
    }
  }
  func next(_ name: String) {
    step = name
    stepFrames = 0
    progress()
  }
  /// What the walk has seen so far, for a run that stops before it writes its report.
  func progress() {
    let url = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
      .appendingPathComponent("list-progress.json")
    let seen: [String: Any] = [
      "step": step, "frames": frames, "state": state, "failures": failures,
      "hand": control.asked.map { $0.offset }, "views": host?.views.count ?? -1,
      "revision": host?.snapshot?.header.revision ?? 0,
      "error": host.map { $0.failure?.text ?? "" } ?? "gone",
    ]
    try? JSONSerialization.data(withJSONObject: seen).write(to: url)
  }
  func frame() {
    frames += 1
    stepFrames += 1
    if frames % 60 == 0 { progress() }
    guard let host = host, let scroll = scroll else { return }
    switch step {
    case "start":
      guard state.first == "40", host.acknowledgement == nil, let window = host.window else {
        return
      }
      control.table.frame = scroll.convert(scroll.bounds, to: window)
      window.insertSubview(control.table, at: 0)
      control.table.layoutIfNeeded()
      report["port"] = [Double(scroll.bounds.height), Double(control.table.bounds.height)]
      if host.wake.timer != nil { failures.append("a wake armed before anything was typed") }
      host.reports.posted = 0
      next("drag")
    case "drag":
      // 22 pt a frame, through the asks for pages 2 and 3.
      offset += 22
      move(offset)
      if control.asked.count >= 2 || stepFrames > 600 {
        report["dragFrames"] = stepFrames
        velocity = 8000
        next("fling")
      }
    case "fling":
      // UIScrollView's normal deceleration, 0.998 a millisecond, flung again until both
      // lists stand at the end of their last page.
      offset += velocity / 60
      velocity *= pow(0.998, 1000.0 / 60)
      move(offset)
      let atEnd =
        control.last
        && Double(scroll.contentOffset.y) >= Double(
          scroll.contentSize.height - scroll.bounds.height) - 0.5
      if velocity < 20 && !atEnd { velocity = 8000 }
      if (atEnd && velocity < 20) || stepFrames > 900 { next("settle-scroll") }
    case "settle-scroll":
      guard stepFrames > 30 else { return }
      compareScroll(frames: frames)
      next("type")
    case "type":
      // `a`, then `ab` about 100 ms later.
      guard let field = field else {
        failures.append("no search field")
        return finish()
      }
      guard stepFrames == 1 || stepFrames == 7 else { return }
      field.text = stepFrames == 1 ? "a" : "ab"
      field.sendActions(for: .editingChanged)
      typedAt = hostNow()
      wakesBefore = host.wake.wakes
      if stepFrames == 7 { next("debounce") }
    case "debounce":
      if stepFrames == 1 {
        guard let at = host.wake.armedAt else {
          failures.append("typing armed no wake")
          return next("close")
        }
        report["armedAfterKeystrokeMs"] = at - typedAt
        // Armed for the last keystroke, not the first (100 ms earlier); the posted turn
        // reads the clock a frame or two after this check typed.
        if at - typedAt < 299 || at - typedAt > 350 {
          failures.append("debounce armed \(at - typedAt) ms after the last keystroke")
        }
      }
      let elapsed = hostNow() - typedAt
      if elapsed < 290 && searches() > 0 {
        failures.append("debounce asked \(elapsed) ms after the last keystroke")
        return next("close")
      }
      if elapsed > 600 {
        report["debounce"] = ["wakes": host.wake.wakes - wakesBefore, "searches": searches()]
        if searches() != 1 { failures.append("debounce asked \(searches()) times") }
        if host.wake.wakes - wakesBefore != 1 {
          failures.append("debounce woke \(host.wake.wakes - wakesBefore) times")
        }
        if host.wake.timer != nil { failures.append("a wake armed after the search was asked") }
        next("close")
      }
    case "close":
      if stepFrames == 1 {
        field?.text = "abc"
        field?.sendActions(for: .editingChanged)
        return
      }
      if stepFrames == 2 {
        if host.wake.timer == nil { failures.append("typing again armed no wake") }
        func says(_ v: UIView) -> Bool {
          (v as? UILabel)?.text == "Close search"
            || (v as? UIButton)?.title(for: .normal) == "Close search"
            || v.subviews.contains(where: says)
        }
        let button = host.views.values.compactMap { $0 as? UIControl }.first(where: says)
        if button == nil { failures.append("no close button") }
        postsClose = true
        button?.sendActions(for: .touchUpInside)
        postsClose = false
        if host.seeded("keeps-wake") {
          // The retained timer expires between posting Close and posting the old sample.
          Thread.sleep(forTimeInterval: 0.45)
          DispatchQueue.main.async { [weak self, weak host] in
            guard let self, let host else { return }
            self.report["closeWakeArmedAfterStall"] = host.wake.timer != nil
          }
        }
        return
      }
      // Read the later frame after the delayed main-queue handler runs.
      if host.seeded("keeps-wake") && stepFrames <= 30,
        host.wake.timer != nil || report["closeWakeArmedAfterStall"] == nil
      {
        return
      }
      if field != nil || host.acknowledgement != nil {
        guard stepFrames > 30 else { return }
        failures.append("the search did not close")
      }
      guard let closeWakeArmed else {
        if stepFrames <= 30 { return }
        failures.append("the Close turn did not sample its wake")
        return finish()
      }
      report["closeWakeArmed"] = closeWakeArmed
      if closeWakeArmed { failures.append("a wake armed after the search closed") }
      wakesBefore = host.wake.wakes
      idleObserver = CFRunLoopObserverCreateWithHandler(
        nil, CFRunLoopActivity.afterWaiting.rawValue, true, 0
      ) { [weak self] _, _ in self?.loopWakes += 1 }
      CFRunLoopAddObserver(CFRunLoopGetMain(), idleObserver, .commonModes)
      tick?.invalidate()
      // Five seconds with nothing to do: no wake is armed and none comes.
      DispatchQueue.main.asyncAfter(deadline: .now() + 5) { [weak self] in self?.idle() }
    default: break
    }
    if frames > 1200 {
      failures.append("the walk stopped at \(step), state \(state)")
      finish()
    }
  }
  func finish() {
    tick?.invalidate()
    write()
  }
  func compareScroll(frames: Int) {
    guard let host = host else { return }
    let seen = edges()
    let exact = seen.filter { $0.asked }.map { $0.offset }
    let control = self.control.asked.map { $0.offset }
    report["asked"] = [
      "exact3": exact, "handBuilt": control,
      "edgesWithoutAsking": seen.filter { !$0.asked }.map { $0.offset },
    ]
    report["reports"] = ["posted": host.reports.posted, "frames": frames]
    // An edge fires once for each arrival: once for each page it asks, and once more where the
    // reader reaches the end after the last page arrived, which asks nothing.
    let extra = seen.filter { !$0.asked }
    if extra.count > 1 || extra.contains(where: { $0.offset <= (exact.last ?? 0) }) {
      failures.append("the edge fired \(seen.count) times for \(exact.count) pages")
    }
    if exact.count != 3 || control.count != 3 {
      failures.append("pages asked: exact3 \(exact.count), hand-built \(control.count)")
    }
    for (i, (a, b)) in zip(exact, control).enumerated() where abs(a - b) > 0.5 {
      failures.append("page \(i + 2) asked at \(a) by exact3 and \(b) by hand")
    }
    if host.reports.posted > frames {
      failures.append("\(host.reports.posted) reports in \(frames) frames")
    }
    if state != ["160", "5", "true", "\(seen.count)"] {
      failures.append("state \(state) after the scroll")
    }
  }
  func idle() {
    guard let host = host else { return }
    if let o = idleObserver { CFRunLoopObserverInvalidate(o) }
    idleWakes = host.wake.wakes - wakesBefore
    report["idle"] = [
      "seconds": 5, "armed": host.wake.timer != nil ? 1 : 0, "wakes": idleWakes,
      "runLoopWakes": loopWakes,
    ]
    if host.wake.timer != nil || idleWakes != 0 {
      failures.append("idle: \(host.wake.timer != nil ? 1 : 0) armed, \(idleWakes) wakes")
    }
    write()
  }
  func write() {
    report["failures"] = failures
    let url = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
      .appendingPathComponent("list.json")
    do {
      try JSONSerialization.data(withJSONObject: report, options: [.sortedKeys]).write(
        to: url, options: .atomic)
    } catch { NSLog("Exact refused: list report: %@", String(describing: error)) }
  }
}

private final class ListWindowWork {
  private struct Window {
    let rows: [Int]
    let visible: [Int]
    let ids: Set<UInt32>
    let sceneOrder: [UInt32]
    let viewOrder: [UInt32]
    let nestedOrderMatches: Bool
  }

  private weak var host: SessionView?
  private let rows: Int
  private let moves: [(end: String, start: Int, shift: Int)]
  private var readings: [[String: Any]] = []
  private var failures: [String] = []
  private var start: UInt64?
  private var applied: UInt64?
  private var still = 0
  private var frames = 0

  init(_ host: SessionView, rows: Int) {
    self.host = host
    self.rows = rows
    let sizes = [1, 2, 4, 8]
    moves =
      sizes.map { ("top", 4, $0) }
      + sizes.map { ("far", rows - 8 - $0, $0) }
      + [("back", 5, -1), ("back", 12, -8)]
  }

  func frame() -> Bool {
    frames += 1
    if frames > 720 {
      failures.append("the list did not settle for move \(readings.count + 1)")
      return finish()
    }
    if let failure = host?.failure {
      failures.append(failure.text ?? "the host refused the list")
      return finish()
    }
    guard let host, let snapshot = host.snapshot, let session = host.session,
      let scroll = host.views.values.compactMap({ $0 as? UIScrollView }).first,
      scroll.window != nil, !scroll.isTracking, !scroll.isDragging, !scroll.isDecelerating,
      host.acknowledgement == nil, host.reports.pending.isEmpty
    else {
      still = 0
      return false
    }
    still += 1
    guard still >= 3 else { return false }
    still = 0
    if let applied {
      if snapshot.header.revision != applied {
        failures.append("the move applied another revision after \(applied)")
      }
      self.applied = nil
    }
    guard readings.count < moves.count else { return finish() }
    let move = moves[readings.count]
    guard let start else {
      self.start = snapshot.header.revision
      scroll.setContentOffset(CGPoint(x: 0, y: move.start * 32), animated: false)
      return false
    }
    guard mainAxis(scroll).offset == Double(move.start * 32) else {
      failures.append("the setup did not move to offset \(move.start * 32)")
      return finish()
    }
    let before = window(host, snapshot, scroll)
    let landing = move.start + move.shift
    let offset = Double(landing * 32)
    scroll.setContentOffset(CGPoint(x: 0, y: offset), animated: false)
    let report = host.reports.pending[UInt32(clamping: scroll.tag)]
    host.reports.cancel()
    guard let report, report.offset == offset else {
      failures.append("the UIKit delegate did not report the exact offset \(offset)")
      return finish()
    }
    var target = report.target
    guard
      exact_session_scrolled(
        session, report.session, report.publicationGeneration, &target, offset, report.maximum,
        false)
    else {
      failures.append("the scroll was refused: \(host.sessionError())")
      return finish()
    }
    let label = "\(move.end) \(move.shift)"
    let expectedWindow = Array((landing - 2)...(landing + 6))
    let expectedVisible = Array((landing + 1)...(landing + 3))
    let beforeWindow = Array((move.start - 2)...(move.start + 6))
    let beforeVisible = Array((move.start + 1)...(move.start + 3))
    let containsWindow = { (rows: [Int], want: [Int]) in
      want.allSatisfy { rows.contains($0) } && rows.count <= want.count + 4
    }
    var milliseconds = 0.0
    var appliedRevision: UInt64?
    #if DEVELOPMENT
      host.revisionWork.removeAll()
    #endif
    if let raw = exact_session_take(session) {
      let revision = Revision(raw)
      let h = revision.header
      guard h.whole == 0, h.base == target.revision else {
        failures.append("the scroll did not publish a delta from \(target.revision)")
        return finish()
      }
      precondition(Thread.isMainThread)
      let begin = CACurrentMediaTime()
      do { try host.apply(revision) } catch {
        failures.append("the applier refused the delta: \(error)")
        return finish()
      }
      milliseconds = (CACurrentMediaTime() - begin) * 1000
      host.layoutIfNeeded()
      var ack = ExactSceneAcknowledgement(
        session: h.session, revision: h.revision, generation: h.generation)
      guard exact_session_acknowledge(session, &ack) else {
        failures.append("the measured delta was not acknowledged: \(host.sessionError())")
        return finish()
      }
      appliedRevision = h.revision
    }
    let after = window(host, snapshot, scroll)
    let entered = after.ids.subtracting(before.ids)
    if !containsWindow(before.rows, beforeWindow)
      || !containsWindow(after.rows, expectedWindow)
      || before.visible != beforeVisible
      || after.visible != expectedVisible
    {
      failures.append(
        "\(label): mounted \(before.rows) → \(after.rows), visible \(before.visible) → \(after.visible)"
      )
    }
    if before.sceneOrder != before.viewOrder || after.sceneOrder != after.viewOrder
      || !before.nestedOrderMatches || !after.nestedOrderMatches
    {
      failures.append(
        "\(label): UIKit order \(after.viewOrder) differs from scene \(after.sceneOrder), or a row's labels are out of order"
      )
    }
    if before.ids.count < 27 || before.ids.count > 52 || after.ids.count < 27
      || after.ids.count > 52
    {
      failures.append(
        "\(label): \(entered.count) entering, \(before.ids.count) before, \(after.ids.count) after")
    }
    var reading: [String: Any] = [
      "end": move.end, "shift": move.shift, "entered": abs(move.shift),
      "ms": milliseconds, "enteredIDs": entered.sorted(),
      "mounted": after.rows, "visible": after.visible,
      "sceneOrder": after.sceneOrder, "viewOrder": after.viewOrder,
    ]
    #if DEVELOPMENT
      reading["parentedIDs"] = (host.revisionWork["parented"] ?? []).sorted()
      reading["work"] = host.revisionWork.mapValues(\.count)
    #endif
    readings.append(reading)
    applied = appliedRevision
    self.start = nil
    host.take()
    return false
  }

  private func window(_ host: SessionView, _ snapshot: Snapshot, _ scroll: UIScrollView) -> Window {
    func sceneViews(_ ids: [UInt32]) -> [UInt32] {
      ids.flatMap { host.views[$0] == nil ? sceneViews(snapshot.children($0)) : [$0] }
    }
    func managed(_ view: UIView) -> [UInt32] {
      view.subviews.compactMap {
        guard let id = UInt32(exactly: $0.tag), host.views[id] === $0 else { return nil }
        return id
      }
    }
    let sceneOrder = sceneViews(snapshot.children(UInt32(scroll.tag)))
    let viewOrder = managed(scroll)
    var rows: [Int] = []
    var visible: [Int] = []
    var ids = Set(viewOrder)
    var nested = true
    for id in viewOrder {
      guard let row = host.views[id] else { continue }
      let children = managed(row)
      ids.formUnion(children)
      // Direct scroll children include promoted gap spacers (0 children) and listitem wrappers
      // (wrapping the authored `column` row view, which holds the 2 labels).
      let rowBox: UIView?
      let labelViews: [UInt32]
      let labelScene: [UInt32]
      if snapshot.role(id) == .listitem {
        let inner = children.first.flatMap { host.views[$0] }
        let innerKids = inner.map(managed) ?? []
        ids.formUnion(innerKids)
        rowBox = inner
        labelViews = innerKids
        labelScene = children.first.map { sceneViews(snapshot.children($0)) } ?? []
        nested =
          nested && children.count == 1 && children == sceneViews(snapshot.children(id))
          && labelViews.count == 2 && labelViews == labelScene
      } else if children.isEmpty {
        // Gap spacer promoted to a UIView under the scroll view.
        continue
      } else {
        rowBox = row
        labelViews = children
        labelScene = sceneViews(snapshot.children(id))
        nested = nested && labelViews.count == 2 && labelViews == labelScene
      }
      guard let rowBox, !rowBox.isHidden, let title = (rowBox.subviews.first as? UILabel)?.text,
        title.hasPrefix("Row "), let number = Int(title.dropFirst(4))
      else { continue }
      rows.append(number)
      let frame = rowBox === row ? row.frame : rowBox.convert(rowBox.bounds, to: scroll)
      let overlap = frame.intersection(scroll.bounds)
      if overlap.width > 0 && overlap.height > 0 { visible.append(number) }
    }
    return Window(
      rows: rows, visible: visible, ids: ids, sceneOrder: sceneOrder,
      viewOrder: viewOrder, nestedOrderMatches: nested)
  }

  private func finish() -> Bool {
    let url = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
      .appendingPathComponent("list-window-\(rows).json")
    let report: [String: Any] = ["rows": rows, "readings": readings, "failures": failures]
    do {
      try JSONSerialization.data(withJSONObject: report, options: [.sortedKeys]).write(
        to: url, options: .atomic)
    } catch {
      NSLog("Exact refused: list window report: %@", String(describing: error))
    }
    return true
  }
}
