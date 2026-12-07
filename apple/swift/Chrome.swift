import UIKit

extension SessionView {
  func chrome(_ id: UInt32) -> ExactSceneChrome? { snapshot?.row(id, .chrome) }
  func chromeTitle(_ id: UInt32) -> String {
    guard let s = snapshot else { return "" }
    return stringBytes {
      exact_snapshot_side_text(s.raw, SceneTable.chrome.rawValue, UInt64(id), $0)
    }
  }
  func chromeRect(_ entry: ExactSceneEntry) -> CGRect {
    guard let c = controllers[entry.visit] else { return bounds }
    #if VIEWPORT
      if viewportCover { return c.view.bounds }
    #endif
    return chrome(entry.node)?.mode == 2 ? c.view.bounds : c.view.safeAreaLayoutGuide.layoutFrame
  }
  var nativeContentRect: CGRect? {
    guard let outlet = viewportOutlet, let e = entryGroups()[outlet]?.last,
      let c = controllers[e.visit]
    else { return nil }
    let content = chromeRect(e)
    let whole = c.view.bounds
    if seeded("shrinks-to-outlet") { return c.view.convert(content, to: self) }
    // The viewport pays only the platform's insets. An authored outlet may occupy
    // part of the session; feeding its height back into layout shrinks it each turn.
    return bounds.inset(
      by: UIEdgeInsets(
        top: content.minY - whole.minY, left: content.minX - whole.minX,
        bottom: whole.maxY - content.maxY, right: whole.maxX - content.maxX))
  }
  func applyNavigationChrome(changed: Bool, coverage: Set<UInt32>) {
    guard let s = snapshot else { return }
    for (outlet, group) in changed ? entryGroups() : [:] {
      var byColumn: [UInt32: [ExactSceneEntry]] = [:]
      for entry in group { byColumn[entry.column, default: []].append(entry) }
      for (col, colGroup) in byColumn {
        guard let nav = (col == 0 ? navigation[outlet] : splitColumnNav(outlet, col)) else {
          continue
        }
        nav.navigationBar.prefersLargeTitles =
          !seeded("chrome-large") && colGroup.contains { chrome($0.node)?.large == 1 }
        for entry in colGroup {
          guard let c = controllers[entry.visit] else { continue }
          worked("chrome", entry.node)
          let r = chrome(entry.node)
          c.title = chromeTitle(entry.node)
          c.navigationItem.largeTitleDisplayMode =
            r?.large == 1 && !seeded("chrome-large") ? .always : .never
          let zeroIsView = allowZeroScrollSeed()
          let scroll = r.flatMap {
            $0.scroll != 0 || zeroIsView ? views[$0.scroll] as? UIScrollView : nil
          }
          c.setContentScrollView(seeded("chrome-scroll") ? nil : scroll, for: .top)
          if r?.mode == 2 {
            let clear = UINavigationBarAppearance()
            clear.configureWithTransparentBackground()
            c.navigationItem.scrollEdgeAppearance = clear
            c.navigationItem.compactScrollEdgeAppearance = clear
          } else {
            c.navigationItem.scrollEdgeAppearance = nil
            c.navigationItem.compactScrollEdgeAppearance = nil
          }
        }
        let hidden =
          colGroup.last.flatMap { chrome($0.node) }.map { $0.bar == 2 } ?? (colGroup.count <= 1)
        nav.setNavigationBarHidden(seeded("chrome-bar") ? !hidden : hidden, animated: false)
        nav.view.layoutIfNeeded()
      }
    }
    let visibility = seeded("tab-visits-all") ? Set(s.all) : coverage
    for id in visibility {
      guard let view = views[id] else { continue }
      let row: ExactSceneCovered? = s.row(id, .covered)
      worked("visibility", id)
      let hidden = row?.whole == 1
      if view.isHidden != hidden { view.isHidden = hidden }
    }
  }
}
