import UIKit

/// Simulator acceptance probe for iPadOS multi-window (`WindowHost`) and Tier-1 adaptive
/// split (`SplitHost`) qualification (`LLP 1212.003` D2). Placed under `apple/tests/swift/`
/// and linked only via `Links.swift` (`--window-split-suite`) so production bundles pay 0 B.
@MainActor
final class WindowSplitChecks {
  private weak var view: SessionView?

  init(_ view: SessionView) {
    self.view = view
  }

  func verify() -> [String: Any] {
    guard let view else { return ["ok": false, "reason": "deallocated"] }
    let outlet = view.viewportOutlet ?? 0
    let colCount = view.splitColumnCount(outlet)
    let col0Width = view.navigation[outlet]?.view.frame.width ?? 0
    let secondaryWidths = view.splitColumnNavs().map { $0.view.frame.width }
    let poppable = view.entriesForPop(outlet).allSatisfy { $0.visit < (1 << 63) }
    let restoration = view.exportWindowRestorationActivity() != nil
    let scenePredicate =
      view.window?.windowScene?.activationConditions.canActivateForTargetContentIdentifierPredicate?
      .predicateFormat ?? ""
    return [
      "ok": poppable && (colCount <= 1 || col0Width < view.bounds.width),
      "columns": colCount,
      "col0Width": col0Width,
      "secondaryWidths": secondaryWidths,
      "excludesPlaceholderSentinels": poppable,
      "exportsRestoration": restoration,
      "rejectsNewPrefix": scenePredicate.contains("exact:new:"),
    ]
  }
}
