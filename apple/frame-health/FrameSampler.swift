// Adapted from expo/exact b7232e06 (MIT, see LICENSE)
import UIKit

enum FrameSampler {
  struct Record {
    let t: Double, interval: Double, missed: Int, seq: (UInt64, UInt64)?, batches: Int,
      apply: Double
    var period = 0.0
    var overrun = 0.0
    var byDeadline = false
    var commit: Double?
    var scroll: (Double, String)?
    var main: Double?
    var taken: Int?
    var probe: Probe?, screenLate: Double?
    enum Probe: String, CaseIterable { case noDrawable, pending, zero, presented }
    var ownOverrun = 0.0
    var update: (start: Double, events: Double, links: Double, work: Double, own: Double)?
    var quiet = false
    var json: [String: Any] {
      var o: [String: Any] = [
        "t": t, "target": t + period, "period": period, "interval": interval, "missed": missed,
        "batches": batches, "apply": apply, "overrun": overrun,
      ]
      o["seq"] = seq.map { [$0.0, $0.1] } ?? NSNull()
      if let commit { o["commit"] = commit }
      if let main { o["main"] = main }
      if let probe { o["probe"] = probe.rawValue }
      if let screenLate { o["screenLate"] = screenLate }
      if quiet { o["quiet"] = true }
      if let update {
        o["start"] = update.start
        o["events"] = update.events
        o["links"] = update.links
        o["work"] = update.work
        o["own"] = update.own
      }
      if let scroll { o["scroll"] = [scroll.0, scroll.1] }
      return o
    }
  }
  final class Recording {
    let source = "ui-updates"
    var records: [Record] = []
    var dropped = 0
    struct Taken {
      let name: String
      var from: Double? = nil, moved = false
    }
    var scrollers: [Taken] = []
    #if canImport(UIKit)
      weak var scroller: UIScrollView?
      struct Named {
        weak var scroll: UIScrollView?
        let name: String
      }
      var names: [ObjectIdentifier: Named] = [:]
      var given: Set<String> = []
    #endif
    var awaiting: [Int: (frame: Int, expected: CFTimeInterval)] = [:]
    let thermal = ProcessInfo.processInfo.thermalState
    @discardableResult func keep(_ record: Record) -> Bool {
      guard records.count < FrameSampler.recordingKept else {
        dropped += 1
        return false
      }
      records.append(record)
      return true
    }
    func shown(drawable: Int, presented: CFTimeInterval) {
      guard let entry = awaiting.removeValue(forKey: drawable) else { return }
      let i = entry.frame
      guard presented > 0 else {
        records[i].probe = .zero
        return
      }
      records[i].probe = .presented
      let late = ((presented - entry.expected) * 1000 * 100).rounded() / 100
      if late > records[i].period / 2 { records[i].screenLate = late }
    }
  }
  static let recordingKept = 36_000
}
