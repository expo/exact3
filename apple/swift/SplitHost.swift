import UIKit

/// Instance-owned adaptive multi-column split presenter (`LLP 1212.000` D2, `LLP 1212.003` D2; `P9`).
@MainActor
final class SplitHost {
  private var columnNavs: [UInt64: UINavigationController] = [:]
  private var activeColumns: [UInt32: [UInt32]] = [:]
  private var columnWidths: [UInt32: [UInt32: (width: CGFloat, min: CGFloat, max: CGFloat)]] = [:]

  private func key(_ outlet: UInt32, _ column: UInt32) -> UInt64 {
    (UInt64(outlet) << 8) | UInt64(column)
  }

  func columnCount(outlet: UInt32) -> Int {
    activeColumns[outlet]?.count ?? 0
  }

  func allSecondaryNavs() -> [UINavigationController] {
    Array(columnNavs.values)
  }

  func nav(outlet: UInt32, column: UInt32) -> UINavigationController? {
    columnNavs[key(outlet, column)]
  }

  func owner(of nav: UINavigationController) -> (outlet: UInt32, column: UInt32)? {
    guard let entry = columnNavs.first(where: { $0.value === nav }) else { return nil }
    return (outlet: UInt32(entry.key >> 8), column: UInt32(entry.key & 0xff))
  }

  func syncColumns(
    _ view: SessionView,
    outlet: UInt32,
    entries: [ExactSceneEntry],
    buildController: (ExactSceneEntry) -> UIViewController,
    makeNavController: (UInt32) -> UINavigationController
  ) -> Bool {
    guard (entries.map(\.column).max() ?? 0) > 0 else {
      teardownSecondaryColumns(outlet: outlet)
      return false
    }
    var grouped: [UInt32: [UIViewController]] = [:]
    var specs: [UInt32: (width: CGFloat, min: CGFloat, max: CGFloat)] = [:]
    let authored = view.routeSplitWidths()
    for entry in entries {
      grouped[entry.column, default: []].append(buildController(entry))
      if specs[entry.column] == nil, let spec = authored[entry.route] {
        specs[entry.column] = spec
      }
    }
    let activeCols = grouped.keys.sorted()
    activeColumns[outlet] = activeCols
    columnWidths[outlet] = specs
    for existing in Array(columnNavs.keys)
    where (existing >> 8) == UInt64(outlet) && !activeCols.contains(UInt32(existing & 0xff)) {
      removeNav(forKey: existing)
    }
    let frames = computeFrames(view: view, outlet: outlet, activeCols: activeCols)
    for (idx, col) in activeCols.enumerated() {
      let frame = frames[idx]
      let stack = grouped[col] ?? []
      let nav: UINavigationController
      if col == 0, let primary = view.navigation[outlet] {
        nav = primary
      } else {
        let k = key(outlet, col)
        nav =
          columnNavs[k]
          ?? makeNav(view: view, outlet: outlet, frame: frame, factory: makeNavController)
        columnNavs[k] = nav
      }
      columnContainer(nav).view.frame = frame
      if nav.viewControllers != stack { nav.setViewControllers(stack, animated: false) }
      nav.view.layoutIfNeeded()
    }
    return true
  }

  func layoutColumns(_ view: SessionView, outlet: UInt32) {
    guard let activeCols = activeColumns[outlet], activeCols.count > 1 else { return }
    let frames = computeFrames(view: view, outlet: outlet, activeCols: activeCols)
    for (idx, col) in activeCols.enumerated() {
      let nav = col == 0 ? view.navigation[outlet] : columnNavs[key(outlet, col)]
      guard let nav else { continue }
      let frame = frames[idx]
      let host = columnContainer(nav)
      if host.view.frame != frame {
        host.view.frame = frame
        host.view.layoutIfNeeded()
      }
    }
  }

  func teardownSecondaryColumns(outlet: UInt32) {
    activeColumns.removeValue(forKey: outlet)
    columnWidths.removeValue(forKey: outlet)
    for k in Array(columnNavs.keys) where (k >> 8) == UInt64(outlet) { removeNav(forKey: k) }
  }

  func dispose() {
    for k in Array(columnNavs.keys) { removeNav(forKey: k) }
    activeColumns.removeAll()
    columnWidths.removeAll()
  }

  private func computeFrames(view: SessionView, outlet: UInt32, activeCols: [UInt32]) -> [CGRect] {
    let totalWidth = max(0, view.bounds.width)
    let height = max(0, view.bounds.height)
    let engineFrames = engineSplitColumnFrames(view, activeCols: activeCols, height: height)
    if engineFrames.count == activeCols.count {
      return engineFrames
    }
    let specs = columnWidths[outlet] ?? [:]
    let count = activeCols.count
    var widths = [CGFloat](repeating: 0, count: count)
    var used: CGFloat = 0
    for idx in 0..<count {
      if idx + 1 == count {
        widths[idx] = max(0, totalWidth - used)
      } else {
        let remaining = CGFloat(count - 1 - idx)
        let maxAvail = max(0, totalWidth - used - remaining)
        let spec = specs[activeCols[idx]]
        var preferred = spec?.width ?? min(320, totalWidth / CGFloat(max(count, 1)))
        if let spec, spec.min > 0 { preferred = max(preferred, spec.min) }
        if let spec, spec.max > 0 { preferred = min(preferred, spec.max) }
        let w = min(preferred, maxAvail)
        widths[idx] = w
        used += w
      }
    }
    let rtl = view.effectiveUserInterfaceLayoutDirection == .rightToLeft
    var cursor: CGFloat = 0
    var frames: [CGRect] = []
    frames.reserveCapacity(count)
    for w in widths {
      let x = rtl ? max(0, totalWidth - cursor - w) : cursor
      frames.append(CGRect(x: x, y: 0, width: w, height: height))
      cursor += w
    }
    return frames
  }

  private func makeNav(
    view: SessionView,
    outlet: UInt32,
    frame: CGRect,
    factory: (UInt32) -> UINavigationController
  ) -> UINavigationController {
    let nav = factory(outlet)
    nav.delegate = view
    let host = makeColumnContainer(view, nav)
    view.hostViewController()?.addChild(host)
    view.addSubview(host.view)
    host.view.frame = frame
    host.didMove(toParent: host.parent)
    if host !== nav { host.view.layoutIfNeeded() }
    return nav
  }

  private func removeNav(forKey k: UInt64) {
    guard let nav = columnNavs.removeValue(forKey: k) else { return }
    let host = columnContainer(nav)
    host.willMove(toParent: nil)
    host.view.removeFromSuperview()
    host.removeFromParent()
  }
}

@inline(__always) private func makeColumnContainer<T: UIView>(
  _ view: T, _ nav: UINavigationController
) -> UIViewController { nav }
@inline(__always) private func columnContainer<T: UIViewController>(_ nav: T) -> UIViewController {
  nav
}

// Default zero-cost split column rect hook when `FoldHost.swift` is not linked (`P9`).
@inline(__always)
private func engineSplitColumnFrames<T: UIView>(
  _: T, activeCols: [UInt32], height: CGFloat
) -> [CGRect] { [] }
