import UIKit

// The harness links Chrome without the rest of the text presenter.
func textWeight(_ value: UInt32) -> UIFont.Weight {
  value == 500 ? .medium : .bold
}

extension ChromeBarItemsMain {
  static func checkTitles(_ session: SessionView, _ bar: UINavigationBar, _ item: UINavigationItem)
  {
    guard let snap = session.snapshot else { fatalError() }
    let original = bar.standardAppearance.titleTextAttributes[.font] as? UIFont
    let edge = UINavigationBarAppearance()
    edge.backgroundEffect = UIBlurEffect(style: .systemMaterial)
    bar.scrollEdgeAppearance = edge
    let medium = UIFont.systemFont(
      ofSize: UIFont.preferredFont(forTextStyle: .headline, compatibleWith: bar.traitCollection)
        .pointSize,
      weight: .medium)
    snap.subtitles[31] = "  Current\nrun "
    snap.chromes[20]?.title_weight = 500
    snap.chromes[20]?.subtitle = 31
    session.applyNavigationChrome(changed: true, coverage: [])
    if #available(iOS 26, *) {
      print("CHROME_NATIVE_SUBTITLE")
      check(item.subtitle == "Current run", "missing native subtitle")
      snap.subtitles[31] = "Build\u{a0}7"
      session.refreshChromeTitles([32])
      check(item.subtitle == "Current run", "unrelated text changed subtitle")
      session.refreshChromeTitles([31])
      check(item.subtitle == "Build\u{a0}7", "subtitle update lost nonbreaking space")
    }
    for a in [
      item.standardAppearance, item.compactAppearance, item.scrollEdgeAppearance,
      item.compactScrollEdgeAppearance,
    ] {
      check(a?.titleTextAttributes[.font] as? UIFont == medium, "inline heading lost its weight")
    }
    check(
      item.scrollEdgeAppearance?.backgroundEffect != nil, "styled title lost the bar's material")
    check(
      bar.standardAppearance.titleTextAttributes[.font] as? UIFont == original,
      "one route styled the whole bar")
    // The destination has no parent when UIKit first reads the item.
    let pending = UIViewController()
    session.projectChromeTitle(pending, 20, in: snap, on: bar)
    let pendingItem = pending.navigationItem
    check(pending.title == "Detail", "push began without its heading")
    check(
      pendingItem.scrollEdgeAppearance?.backgroundEffect != nil,
      "unattached item lost the destination bar's material")
    check(
      pendingItem.standardAppearance?.titleTextAttributes[.font] as? UIFont == medium,
      "push began without its heading weight")
    if #available(iOS 26, *) {
      check(pendingItem.subtitle == "Build\u{a0}7", "push began without its subtitle")
    }
    let previous = item.standardAppearance
    session.applyNavigationChrome(changed: true, coverage: [])
    check(item.standardAppearance === previous, "an unchanged title rewrote its appearance")
    snap.chromes[20]?.mode = 2
    snap.chromes[20]?.large = 1
    snap.chromes[20]?.title_weight = 700
    session.applyNavigationChrome(changed: true, coverage: [])
    let large = UIFont.systemFont(
      ofSize: UIFont.preferredFont(forTextStyle: .largeTitle, compatibleWith: bar.traitCollection)
        .pointSize,
      weight: .bold)
    check(
      item.scrollEdgeAppearance?.largeTitleTextAttributes[.font] as? UIFont == large,
      "transparent edge lost large title weight")
    check(
      item.scrollEdgeAppearance?.backgroundEffect == nil, "styled edge stopped being transparent")
    snap.chromes[20]?.mode = 0
    snap.chromes[20]?.large = 0
    snap.chromes[20]?.title_weight = 0
    snap.chromes[20]?.subtitle = 0
    session.applyNavigationChrome(changed: true, coverage: [])
    if #available(iOS 26, *) { check(item.subtitle == nil, "old subtitle survived removal") }
    check(
      item.standardAppearance == nil && item.compactAppearance == nil
        && item.scrollEdgeAppearance == nil && item.compactScrollEdgeAppearance == nil,
      "clearing heading weight kept a styled appearance")
  }
}
