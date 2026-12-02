import UIKit

final class MeasuredSizingLabel: UILabel {
  override func sizeThatFits(_ size: CGSize) -> CGSize {
    measurementProbe.calls += 1
    return super.sizeThatFits(size)
  }
}

let measurementProbe = MeasurementProbe()

func attachMeasurementProbe(_ host: SessionView) {
  if CommandLine.arguments.contains("--text-measurement") {
    measurementProbe.attach(host)
  }
}

final class MeasurementProbe {
  var calls = 0
  var compared = 0
  var mismatchCount = 0
  var differences = [String]()
  private var sessions = [[String: Int]]()
  private weak var host: SessionView?
  private var timer: Timer?
  private var steps = [(String, Int, Double)]()
  private var previousCalls = 0
  private var previousTime = 0.0
  private var previousRows = Set<UInt32>()
  private var previousCards = Set<String>()
  private var baselineRevision: UInt64 = 0
  private var started = 0.0
  private var stage = 0
  private var destination = 27
  private var returned = 0
  private var returnCalls = 0
  private var failures = [String]()

  func beginSession() -> () -> Void {
    guard CommandLine.arguments.contains("--text-measurement-two") else { return {} }
    let beforeCompared = compared
    let beforeCalls = calls
    return {
      #if TEXT_STYLES
        let cache = StyledTextMeasurer.shared
        let held = ["entries": cache.resultCount, "bytes": cache.byteCount]
      #else
        let held: [String: Int] = [:]
      #endif
      self.sessions.append(
        held.merging([
          "compared": self.compared - beforeCompared, "calls": self.calls - beforeCalls,
        ]) { _, new in new })
    }
  }

  func attach(_ host: SessionView) {
    guard self.host == nil else { return }
    self.host = host
    started = ProcessInfo.processInfo.systemUptime
    timer = Timer.scheduledTimer(withTimeInterval: 0.02, repeats: true) { [weak self] _ in
      self?.tick()
    }
  }

  private func tick() {
    let now = ProcessInfo.processInfo.systemUptime
    guard let host, host.window != nil, host.snapshot != nil, host.acknowledgement == nil else {
      if now - started > 12 { finish("no acknowledged session view") }
      return
    }
    let longList = CommandLine.arguments.contains("--text-measurement-list-back")
    if longList || CommandLine.arguments.contains("--text-measurement-list") {
      list(host, now, longList)
      return
    }
    if now - started < 0.6 { return }
    if CommandLine.arguments.contains("--text-measurement-two") {
      let hosts = host.superview?.subviews.compactMap { $0 as? SessionView } ?? []
      if hosts.count != 2
        || hosts.contains(where: { $0.snapshot == nil || $0.acknowledgement != nil })
      {
        if now - started > 12 { finish("both session views did not acknowledge a snapshot") }
        return
      }
    }
    if CommandLine.arguments.contains("--text-measurement-notes") {
      if stage == 0 {
        stage = 1
        host.open("/notes/1")
        return
      }
      if !host.views.values.contains(where: { $0.accessibilityIdentifier == "save" }) {
        if now - started > 12 { finish("the note detail did not present its Save button") }
        return
      }
    }
    #if TEXT_STYLES
      if CommandLine.arguments.contains("--text-measurement-right-to-left") {
        let liveCompared = compared
        var corpus = measurementCorpus(measureStyledText, rightToLeft: true)
        corpus["rightToLeftInterface"] =
          UIApplication.shared.userInterfaceLayoutDirection == .rightToLeft
          && UILabel().traitCollection.layoutDirection == .rightToLeft
        finish(nil, corpus: corpus, liveCompared: liveCompared)
        return
      }
      if CommandLine.arguments.contains("--text-measurement-corpus")
        || CommandLine.arguments.contains("--text-measurement-two")
      {
        let liveCompared = compared
        let invoke: TextMeasurement = measureStyledText
        let dynamic = dynamicTypeReadings(invoke, { self.calls })
        let corpus = measurementCorpus(invoke)
        let measurer = StyledTextMeasurer.shared
        let held = { (measurer.byteCount, measurer.resultCount) }
        let cache = cacheReadings(invoke, { self.calls }, held)
        let capacity = capacityReadings(invoke, held, { measurer.styleCounts })
        #if !DEVELOPMENT
          let bytesBefore = measurer.byteCount
          let before = calls
          if !offMainMeasurementsAgree() || calls - before != 2
            || measurer.byteCount != bytesBefore
          {
            failures.append(
              "off-main callback did not size twice without changing the shared cache")
          }
        #endif
        finish(
          nil, corpus: corpus, dynamic: dynamic, cache: cache, capacity: capacity,
          liveCompared: liveCompared)
        return
      }
    #endif
    finish(nil)
  }

  private func list(_ host: SessionView, _ now: Double, _ longList: Bool) {
    guard let snapshot = host.snapshot,
      let scroll = host.views.values.compactMap({ $0 as? UIScrollView }).first,
      scroll.contentSize.height > 40 * 32
    else {
      if now - started > 12 { finish("the list has no usable scroll range") }
      return
    }
    #if REPORTS
      if !host.reports.pending.isEmpty { return }
    #endif
    guard now - previousTime >= (stage <= 5 ? 0.16 : 0.018) else { return }
    let rows = Set(snapshot.children(UInt32(clamping: scroll.tag)))
    let cards = Set(
      rows.compactMap { row in
        snapshot.subtree([row]).compactMap { host.views[$0]?.accessibilityIdentifier }.first {
          $0.hasPrefix("card-")
        }
      })
    func begin(_ next: Int) {
      stage = next
      previousRows = rows
      previousCards = cards
      previousTime = now
      previousCalls = calls
      baselineRevision = snapshot.header.revision
    }
    func record(_ name: String) {
      let elapsed = (now - previousTime) * 1_000
      steps.append((name, calls - previousCalls, elapsed))
    }
    func verifyExchange(_ name: String, _ offset: CGFloat) {
      let entered = cards.subtracting(previousCards).count
      let left = previousCards.subtracting(cards).count
      let ok: Bool
      if name == "leave" {
        ok = !cards.contains("card-65") && baselineRevision != snapshot.header.revision
      } else if name == "reenter" {
        ok =
          cards.contains("card-65") && !previousCards.contains("card-65")
          && baselineRevision != snapshot.header.revision
      } else if name == "enter" {
        ok = entered == 1 && left <= 1 && baselineRevision != snapshot.header.revision
      } else {
        // Row rebinding holds up to four retiring rows across reversals or window growth.
        ok =
          (entered == 1 && left <= 1 && baselineRevision != snapshot.header.revision)
          || (entered == 0 && left == 0 && cards.count <= 13)
      }
      if scroll.contentOffset.y != offset || !ok {
        failures.append("\(name) did not exchange one acknowledged row at \(offset)")
      }
    }
    func exchange(_ name: String, _ offset: CGFloat) {
      verifyExchange(name, offset)
      record(name)
    }
    func move(_ row: Int, _ next: Int) {
      destination = row
      begin(next)
      scroll.setContentOffset(CGPoint(x: 0, y: row * 32), animated: false)
    }
    switch stage {
    case 0:
      begin(1)
      scroll.setContentOffset(CGPoint(x: 0, y: 26 * 32), animated: false)
    case 1:
      begin(2)
      scroll.setContentOffset(CGPoint(x: 0, y: 27 * 32), animated: false)
    case 2:
      exchange("enter", 27 * 32)
      begin(3)
      scroll.setContentOffset(CGPoint(x: 0, y: 21 * 32), animated: false)
    case 3:
      exchange("leave", 21 * 32)
      begin(4)
      scroll.setContentOffset(CGPoint(x: 0, y: 27 * 32), animated: false)
    case 4:
      exchange("reenter", 27 * 32)
      guard
        let card = host.views.values.compactMap({ $0 as? UIControl }).first(where: {
          $0.accessibilityIdentifier == "card-65"
        })
      else { return finish("the entering card has no press control") }
      begin(5)
      host.press(card)
    case 5:
      if rows != previousRows || baselineRevision == snapshot.header.revision
        || !snapshot.subtree(Array(rows)).contains(where: { snapshot.text($0) == "Wide 65" })
      {
        failures.append("the text did not change in the acknowledged mounted row")
      }
      record("edit")
      if longList {
        move(28, 6)
      } else {
        finish(nil)
      }
    case 6:
      verifyExchange("outbound", CGFloat(destination * 32))
      if destination == 283 {
        move(destination - 1, 7)
      } else {
        move(destination + 1, 6)
      }
    default:
      verifyExchange("return", CGFloat(destination * 32))
      returned += 1
      returnCalls += calls - previousCalls
      if destination == 27 {
        finish(nil)
      } else {
        move(destination - 1, 7)
      }
    }
  }

  private func finish(
    _ failure: String?, corpus: [String: Any] = [:], dynamic: [String: Any] = [:],
    cache: [String: Any] = [:], capacity: [String: Any] = [:], liveCompared: Int? = nil
  ) {
    if let failure { failures.append(failure) }
    timer?.invalidate()
    let report: [String: Any] = [
      "calls": calls, "compared": compared, "mismatches": mismatchCount, "differences": differences,
      "failures": failures, "corpus": corpus, "dynamic": dynamic,
      "cache": cache, "capacity": capacity, "liveCompared": liveCompared ?? compared,
      "sessions": sessions,
      "scrollBack": ["moves": returned, "cards": 2 * returned, "calls": returnCalls],
      "moves": steps.map { ["operation": $0.0, "calls": $0.1, "settledMs": $0.2] },
    ]
    let path = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
    do {
      try JSONSerialization.data(withJSONObject: report).write(
        to: path.appendingPathComponent("text-measurement.json"), options: .atomic)
    } catch {
      preconditionFailure("write text measurement report: \(error)")
    }
  }
}
