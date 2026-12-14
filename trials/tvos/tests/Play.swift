import Foundation

@main
struct Play {
  static func main() throws {
    let plan = try Data(contentsOf: URL(fileURLWithPath: CommandLine.arguments[1]))
    let measure: ExactMeasure = {
      _, count, size, width, result in
      result!.pointee = ExactSceneMetrics(
        width: min(Float(count) * size / 2, width), height: size, baseline: 0.8 * size)
    }

    let size = CGSize(width: 1600, height: 900)
    do {
      _ = try Remote(plan: Data(), size: size, font: 32, measure: measure)
      fatalError("An empty plan cannot start a session")
    } catch let error as Refusal {
      precondition(error.description.contains("empty plan"))
    }
    let game = try Remote(plan: plan, size: size, font: 32, measure: measure)

    func presented(_ score: String, reset: Bool) throws -> [Panel.Item] {
      guard let panel = try game.take() else { fatalError("Missing score update") }
      let items = panel.items
      precondition(items.map(\.title) == [score, "Home +1", "Away +1", "Reset"])
      precondition(items.map(\.button) == [false, true, true, true])
      precondition(items.map { $0.target != nil } == [false, true, true, reset])
      precondition(items[0].size == 64)
      precondition(items.allSatisfy { size.width >= $0.frame.maxX && size.height >= $0.frame.maxY })
      precondition(items[1].name == "Add home point" && items[2].name == "Add away point")
      precondition(items[0].frame.maxY < items[1].frame.minY)
      precondition(items[1].frame.maxX < items[2].frame.minX)
      precondition(items[2].frame.maxY < items[3].frame.minY)
      try game.presented(panel.receipt)
      return items
    }

    let first = try presented("Home 0   Away 0", reset: false)
    var stale = first[1].target!
    stale.generation += 1
    try game.press(stale)
    let unexpected = try game.take()
    precondition(unexpected == nil, "A retired control must not score")

    try game.press(first[2].target!)
    let away = try presented("Home 0   Away 1", reset: true)
    precondition(first[2].key == away[2].key)
    try game.press(away[1].target!)
    let draw = try presented("Home 1   Away 1", reset: true)
    try game.press(draw[3].target!)
    let last = try presented("Home 0   Away 0", reset: false)
    precondition(first.map(\.key) == last.map(\.key))
    try game.press(draw[3].target!)
    let repeated = try game.take()
    precondition(repeated == nil, "A disabled Reset must not publish")
  }
}
