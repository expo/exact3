import ObjectiveC
import UIKit

private final class ChromeBarCacheAssocKey {
  static let token = ChromeBarCacheAssocKey()
}

private struct ChromeBarItemKey: Equatable {
  let id: UInt32
  let flags: UInt32
  let spec: String
  let testId: String?
}

private struct ChromeBarSignature: Equatable {
  let leading: [ChromeBarItemKey]
  let trailing: [ChromeBarItemKey]
}

@MainActor
private final class ChromeBarCache {
  private struct Entry {
    weak var controller: UIViewController?
    var signature: ChromeBarSignature
  }
  private var entries: [ObjectIdentifier: Entry] = [:]
  var itemsByNode: [UInt32: UIBarButtonItem] = [:]
  var routeOfItem: [UInt32: UInt32] = [:]

  func signature(for controller: UIViewController) -> ChromeBarSignature? {
    guard let entry = entries[ObjectIdentifier(controller)], entry.controller === controller else {
      return nil
    }
    return entry.signature
  }

  func setSignature(_ sig: ChromeBarSignature, for controller: UIViewController) {
    entries[ObjectIdentifier(controller)] = Entry(controller: controller, signature: sig)
  }

  func removeSignature(for controller: UIViewController) -> ChromeBarSignature? {
    entries.removeValue(forKey: ObjectIdentifier(controller))?.signature
  }

  func prune(liveControllers: Set<ObjectIdentifier>, liveNodes: Set<UInt32>) {
    entries = entries.filter { key, entry in
      entry.controller != nil && liveControllers.contains(key)
    }
    for id in Array(itemsByNode.keys) where !liveNodes.contains(id) {
      itemsByNode.removeValue(forKey: id)
      routeOfItem.removeValue(forKey: id)
    }
  }

  private static func assocKey() -> UnsafeRawPointer {
    UnsafeRawPointer(Unmanaged.passUnretained(ChromeBarCacheAssocKey.token).toOpaque())
  }

  static func attached(to view: SessionView) -> ChromeBarCache? {
    objc_getAssociatedObject(view, assocKey()) as? ChromeBarCache
  }

  static func ensure(on view: SessionView) -> ChromeBarCache {
    if let existing = attached(to: view) { return existing }
    let cache = ChromeBarCache()
    objc_setAssociatedObject(view, assocKey(), cache, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
    return cache
  }
}

private func decodeChromeItemSpec(_ raw: String) -> (String, String, String) {
  let bytes = Array(raw.utf8)
  var pos = 0
  func readField() -> String {
    var len = 0
    let start = pos
    while pos < bytes.count, bytes[pos] >= 48, bytes[pos] <= 57 {
      len = len &* 10 &+ Int(bytes[pos] - 48)
      pos += 1
    }
    guard pos > start, pos < bytes.count, bytes[pos] == 58 else { return "" }
    pos += 1
    guard len >= 0, pos + len <= bytes.count else { return "" }
    let slice = bytes[pos..<(pos + len)]
    pos += len
    return String(decoding: slice, as: UTF8.self)
  }
  return (readField(), readField(), readField())
}

extension SessionView {
  func chrome(_ id: UInt32) -> ExactSceneChrome? { snapshot?.row(id, .chrome) }
  func applyTitle(to controller: UIViewController, node: UInt32, chrome: ExactSceneChrome?) {
    controller.title = chromeTitle(node)
    controller.navigationItem.largeTitleDisplayMode = chrome?.large == 1 ? .always : .never
  }
  func chromeTitle(_ id: UInt32) -> String {
    guard let s = snapshot else { return "" }
    let title = stringBytes {
      exact_snapshot_side_text(s.raw, SceneTable.chrome.rawValue, UInt64(id), $0)
    }
    // Give UIKit an empty title for a heading of only white space or default-ignorable
    // characters, such as U+200B: UIKit shows such a title between quotes
    return title.unicodeScalars.allSatisfy {
      $0.properties.isWhitespace || $0.properties.isDefaultIgnorableCodePoint
    } ? "" : title
  }
  func chromeRect(_ entry: ExactSceneEntry) -> CGRect {
    guard let c = controllers[entry.visit] else { return bounds }
    #if VIEWPORT
      if viewportCover { return c.view.bounds }
    #endif
    return chrome(entry.node)?.mode == 2 ? c.view.bounds : c.view.safeAreaLayoutGuide.layoutFrame
  }
  var nativeContentRect: CGRect? {
    if let rect = tabBarContentRectHook(self) { return rect }
    guard let outlet = viewportOutlet, let e = entryGroups()[outlet]?.last,
      let c = controllers[e.visit]
    else { return nil }
    let content = chromeRect(e)
    let whole = c.view.bounds
    // The viewport pays only the platform's insets. An authored outlet may occupy
    // part of the session; feeding its height back into layout shrinks it each turn.
    return bounds.inset(
      by: UIEdgeInsets(
        top: content.minY - whole.minY, left: content.minX - whole.minX,
        bottom: whole.maxY - content.maxY, right: whole.maxX - content.maxX))
  }
  func chromeItemSpec(_ id: UInt32) -> String {
    guard let s = snapshot else { return "" }
    return stringBytes {
      exact_snapshot_side_text(s.raw, SceneTable.chromeitem.rawValue, UInt64(id), $0)
    }
  }
  func updateChromeBarItemTestIdentifier(_ id: UInt32, _ identifier: String?) {
    guard let cache = ChromeBarCache.attached(to: self), let item = cache.itemsByNode[id] else {
      return
    }
    let next = (identifier?.isEmpty == false) ? identifier : nil
    if item.accessibilityIdentifier != next {
      item.accessibilityIdentifier = next
    }
  }
  private func applyChromeBarItems(
    _ controller: UIViewController, routeNode: UInt32, chrome: ExactSceneChrome?, in s: Snapshot
  ) {
    let cache = ChromeBarCache.ensure(on: self)
    guard let chrome, chrome.bar != 2, chrome.header != 0 else {
      if let old = cache.removeSignature(for: controller) {
        for item in old.leading + old.trailing {
          if cache.routeOfItem[item.id] == routeNode {
            cache.itemsByNode.removeValue(forKey: item.id)
            cache.routeOfItem.removeValue(forKey: item.id)
          }
        }
      }
      if controller.navigationItem.leftItemsSupplementBackButton {
        controller.navigationItem.leftItemsSupplementBackButton = false
      }
      if controller.navigationItem.leftBarButtonItems != nil {
        controller.navigationItem.leftBarButtonItems = nil
      }
      if controller.navigationItem.rightBarButtonItems != nil {
        controller.navigationItem.rightBarButtonItems = nil
      }
      return
    }
    var leadingRows: [(UInt32, ExactSceneChromeItem)] = []
    var trailingRows: [(UInt32, ExactSceneChromeItem)] = []
    var stack = Array(s.children(chrome.header).reversed())
    var seen = Set<UInt32>()
    while let id = stack.popLast() {
      guard seen.insert(id).inserted else { continue }
      if let item: ExactSceneChromeItem = s.row(id, .chromeitem),
        item.route == routeNode, item.header == chrome.header
      {
        if (item.flags & 1) != 0 {
          trailingRows.append((id, item))
        } else {
          leadingRows.append((id, item))
        }
        continue
      }
      stack.append(contentsOf: s.children(id).reversed())
    }
    leadingRows.sort { $0.1.ordinal < $1.1.ordinal }
    trailingRows.sort { $0.1.ordinal < $1.1.ordinal }
    func itemKey(_ id: UInt32, _ row: ExactSceneChromeItem) -> ChromeBarItemKey {
      #if TEST_IDENTIFIERS
        let tid = testIdentifier(id)
      #else
        let tid: String? = nil
      #endif
      return ChromeBarItemKey(
        id: id, flags: row.flags, spec: chromeItemSpec(id),
        testId: (tid?.isEmpty == false) ? tid : nil)
    }
    let sig = ChromeBarSignature(
      leading: leadingRows.map { itemKey($0.0, $0.1) },
      trailing: trailingRows.map { itemKey($0.0, $0.1) })
    guard cache.signature(for: controller) != sig else { return }
    if let old = cache.signature(for: controller) {
      for item in old.leading + old.trailing {
        if cache.routeOfItem[item.id] == routeNode {
          cache.itemsByNode.removeValue(forKey: item.id)
          cache.routeOfItem.removeValue(forKey: item.id)
        }
      }
    }
    cache.setSignature(sig, for: controller)
    func makeBarItem(_ item: ChromeBarItemKey) -> UIBarButtonItem {
      let id = item.id
      let (title, symbol, label) = decodeChromeItemSpec(item.spec)
      let image = symbol.isEmpty ? nil : UIImage(systemName: symbol)
      let action = UIAction(title: image == nil ? title : "", image: image) { [weak self] _ in
        guard let self, let snap = self.snapshot, let node = snap.node(id),
          snap.acceptsTarget(node.node, generation: node.generation)
        else { return }
        self.dispatchPress(node.node, generation: node.generation, snapshot: snap)
      }
      let barButton = UIBarButtonItem(primaryAction: action)
      if image == nil && title.isEmpty && !label.isEmpty {
        barButton.title = label
      }
      barButton.isEnabled = (item.flags & (1 << 1)) == 0
      let a11yLabel = !label.isEmpty ? label : title
      if !a11yLabel.isEmpty {
        barButton.accessibilityLabel = a11yLabel
      }
      if let testId = item.testId {
        barButton.accessibilityIdentifier = testId
      }
      cache.itemsByNode[id] = barButton
      cache.routeOfItem[id] = routeNode
      return barButton
    }
    controller.navigationItem.leftItemsSupplementBackButton = !sig.leading.isEmpty
    controller.navigationItem.leftBarButtonItems =
      sig.leading.isEmpty ? nil : sig.leading.map { makeBarItem($0) }
    // UIKit places rightBarButtonItems right-to-left (index 0 at the trailing edge),
    // so reverse authored left-to-right trailing order to preserve visual order.
    controller.navigationItem.rightBarButtonItems =
      sig.trailing.isEmpty ? nil : sig.trailing.reversed().map { makeBarItem($0) }
  }
  func applyModalChrome() {
    guard let s = snapshot else { return }
    for modalGroup in modalEntryGroups() {
      guard let nav = modals.navigation[modalGroup.group] else { continue }
      nav.navigationBar.prefersLargeTitles = modalGroup.entries.contains {
        chrome($0.node)?.large == 1
      }
      for entry in modalGroup.entries {
        guard let c = controllers[entry.visit] else { continue }
        let r = chrome(entry.node)
        applyTitle(to: c, node: entry.node, chrome: r)
        let scroll = r.flatMap { $0.scroll != 0 ? views[$0.scroll] as? UIScrollView : nil }
        c.setContentScrollView(scroll, for: .top)
        if r?.mode == 2 {
          let clear = UINavigationBarAppearance()
          clear.configureWithTransparentBackground()
          c.navigationItem.scrollEdgeAppearance = clear
          c.navigationItem.compactScrollEdgeAppearance = clear
        } else {
          c.navigationItem.scrollEdgeAppearance = nil
          c.navigationItem.compactScrollEdgeAppearance = nil
        }
        applyChromeBarItems(c, routeNode: entry.node, chrome: r, in: s)
      }
      let hidden =
        modalGroup.entries.last.flatMap { chrome($0.node) }.map { $0.bar == 2 }
        ?? (modalGroup.entries.count <= 1)
      nav.setNavigationBarHidden(hidden, animated: false)
      nav.view.layoutIfNeeded()
    }
    scheduleModalBoundsSyncHook(self)
  }
  func applyNavigationChrome(changed: Bool, coverage: Set<UInt32>, itemRoutes: Set<UInt32> = []) {
    guard let s = snapshot else { return }
    for (outlet, group) in changed ? entryGroups() : [:] {
      var byColumn: [UInt32: [ExactSceneEntry]] = [:]
      for entry in group { byColumn[entry.column, default: []].append(entry) }
      for (col, colGroup) in byColumn {
        guard let nav = (col == 0 ? navigation[outlet] : splitColumnNav(outlet, col)) else {
          continue
        }
        nav.navigationBar.prefersLargeTitles = colGroup.contains { chrome($0.node)?.large == 1 }
        for entry in colGroup {
          guard let c = controllers[entry.visit] else { continue }
          worked("chrome", entry.node)
          let r = chrome(entry.node)
          applyTitle(to: c, node: entry.node, chrome: r)
          let zeroIsView = allowZeroScrollSeed()
          let scroll = r.flatMap {
            $0.scroll != 0 || zeroIsView ? views[$0.scroll] as? UIScrollView : nil
          }
          c.setContentScrollView(scroll, for: .top)
          if r?.mode == 2 {
            let clear = UINavigationBarAppearance()
            clear.configureWithTransparentBackground()
            c.navigationItem.scrollEdgeAppearance = clear
            c.navigationItem.compactScrollEdgeAppearance = clear
          } else {
            c.navigationItem.scrollEdgeAppearance = nil
            c.navigationItem.compactScrollEdgeAppearance = nil
          }
          applyChromeBarItems(c, routeNode: entry.node, chrome: r, in: s)
        }
        let hidden =
          colGroup.last.flatMap { chrome($0.node) }.map { $0.bar == 2 } ?? (colGroup.count <= 1)
        nav.setNavigationBarHidden(hidden, animated: false)
        nav.view.layoutIfNeeded()
      }
    }
    if changed {
      applyModalChrome()
    } else if !itemRoutes.isEmpty {
      for (_, group) in entryGroups() {
        for entry in group where itemRoutes.contains(entry.node) {
          guard let c = controllers[entry.visit] else { continue }
          applyChromeBarItems(c, routeNode: entry.node, chrome: chrome(entry.node), in: s)
        }
      }
      for modalGroup in modalEntryGroups() {
        for entry in modalGroup.entries where itemRoutes.contains(entry.node) {
          guard let c = controllers[entry.visit] else { continue }
          applyChromeBarItems(c, routeNode: entry.node, chrome: chrome(entry.node), in: s)
        }
      }
    }
    for id in coverage {
      guard let view = views[id] else { continue }
      let row: ExactSceneCovered? = s.row(id, .covered)
      worked("visibility", id)
      let hidden = row?.whole == 1
      if view.isHidden != hidden { view.isHidden = hidden }
    }
    if let cache = ChromeBarCache.attached(to: self) {
      cache.prune(
        liveControllers: Set(controllers.values.map(ObjectIdentifier.init)),
        liveNodes: Set(s.all))
    }
  }
}
@inline(__always)
private func tabBarContentRectHook<T: UIView>(_: T) -> CGRect? { nil }
@inline(__always)
private func scheduleModalBoundsSyncHook<T: UIView>(_: T) {}
