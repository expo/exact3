import Foundation

private func measure(
  _ text: UnsafePointer<UInt8>?, _ count: Int, _ size: Float, _ width: Float,
  _ metrics: UnsafeMutablePointer<ExactSceneMetrics>?
) {
  metrics?.pointee = ExactSceneMetrics(
    width: min(Float(count) * size / 2, width), height: size, baseline: size * 0.8)
}

@main
enum Conformance {
  static func main() async throws {
    let plan = URL(fileURLWithPath: CommandLine.arguments[1])
    let driver = WatchDriver(plan: plan, measure: measure)
    let size = WatchSize(width: 184, height: 224, font: 17)
    let initial = try await driver.send(.size(size))!
    precondition(initial.items.map(\.title) == ["Laps: 0", "Add", "Reset"])
    let add = initial.items[1]
    let reset = initial.items[2]
    precondition(add.name == "Record lap" && add.enabled && !reset.enabled)
    precondition(add.frame.height == 44 && add.frame.minY >= initial.items[0].frame.maxY)
    // Watch buttons draw beyond the 44-point layout box. Keep their edges apart.
    precondition(reset.frame.minY >= add.frame.maxY + 12)
    let idle = try await driver.send(.shown(initial.ack))
    precondition(idle == nil)
    let disabled = try await driver.send(.press(reset.target!))
    precondition(disabled == nil)
    var stale = add.target!
    stale.generation &+= 1
    let ignored = try await driver.send(.press(stale))
    precondition(ignored == nil)
    let next = try await driver.send(.press(add.target!))!
    precondition(next.items.map(\.title) == ["Laps: 1", "Add", "Reset"])
    precondition(next.items[2].enabled)
    let withheld = try await driver.send(.size(WatchSize(width: 202, height: 246, font: 20)))
    precondition(withheld == nil)
    let resized = try await driver.send(.shown(next.ack))!
    precondition(resized.items[1].frame.width > add.frame.width)
    precondition(resized.items[0].title == "Laps: 1")
    _ = try await driver.send(.shown(resized.ack))
    let last = try await driver.send(.press(resized.items[2].target!))!
    precondition(last.items[0].title == "Laps: 0" && !last.items[2].enabled)
    let styled = WatchDriver(plan: URL(fileURLWithPath: CommandLine.arguments[2]), measure: measure)
    do {
      _ = try await styled.send(.size(size))
      preconditionFailure("The watch silently discarded the authored text colour")
    } catch let refusal as WatchRefusal {
      precondition(refusal.description.contains("unstyled"))
    }
    print("watch counter passed")
  }
}
