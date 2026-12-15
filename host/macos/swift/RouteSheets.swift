import AppKit

/// One window per presented group. The scene determines page order and visibility.
final class AppRouteSheets {
  private(set) var windows: [MacRouteSheet] = []
  var front: NSWindow? { windows.last }
  var toolbar: AnyObject? { windows.last?.toolbarStorage }
  private var pending: [[ExactSceneEntry]]?
  private var ending: MacRouteSheet?
  private var applying = false
  private var takeAgain = false
  private var chromeChanged = false
  func changedChrome() { chromeChanged = true }

  var transitioning: Bool { applying || ending != nil || pending != nil }

  // AppKit can finish presentation before the page receives its first local allocation.
  @MainActor var probePending: Bool {
    transitioning || windows.contains { $0.measuring }
  }

  func deferTake() -> Bool {
    if applying { takeAgain = true }
    return applying
  }

  func prepare(_ entries: [ExactSceneEntry]) -> Bool {
    let tabbed = entries.contains { entryPresentedStack($0) != 0 }
    let groups = Dictionary(
      grouping: entries.filter {
        $0.modal_group != 0 && (!tabbed || entryPresentedStack($0) != 0)
      }, by: \.modal_group)
    let stacks = groups.keys.sorted().compactMap { groups[$0] }
    // Keep a mixed full-screen chain together in the document.
    for pages in stacks {
      guard let root = pages.first, pages.allSatisfy({ $0.node != 0 }),
        let presentation = ScenePresentation(rawValue: root.presentation),
        [.sheet, .modaloncompact, .inspector].contains(presentation)
      else {
        pending = []
        return false
      }
    }
    pending = stacks
    return !stacks.isEmpty
  }

  // AppKit can synchronously move focus while beginning or ending a sheet.
  // Only reconcile acknowledged entries. Leave a reentrant take in the engine.
  @MainActor func settle(_ host: SessionView) {
    guard pending != nil || chromeChanged, !applying, ending == nil, !host.retired,
      let snapshot = host.snapshot, let document = host.window
    else { return }
    if pending != nil && waitingForDialog(host) { return }
    applying = true
    defer {
      applying = false
      if takeAgain {
        takeAgain = false
        DispatchQueue.main.async { [weak host] in host?.take() }
      }
    }
    if let stacks = pending {
      var kept = 0
      while kept < windows.count, kept < stacks.count,
        let root = stacks[kept].first, windows[kept].visit == root.visit
      {
        kept += 1
      }
      if windows.count > kept, let sheet = windows.last {
        ending = sheet
        sheet.end(live: true)
        return
      }
      pending = nil
      for (index, entries) in stacks.enumerated() {
        guard let root = entries.first, let node = snapshot.node(root.node) else { break }
        if index == windows.count {
          let parent = front ?? document
          let available = parent.contentView?.bounds.size ?? host.bounds.size
          let size = CGSize(
            width: min(available.width, max(1, CGFloat(node.width))),
            height: min(available.height, max(1, CGFloat(node.height))))
          // AppKit constrains resizable sheets to the available screen.
          var style: NSWindow.StyleMask = [.titled]
          if parent.screen != nil && parent.styleMask.contains(.resizable) {
            style.insert(.resizable)
          }
          let sheet = MacRouteSheet(
            contentRect: CGRect(origin: .zero, size: size),
            styleMask: style, backing: .buffered, defer: true)
          windows.append(sheet)
          sheet.start(host, root, parent)
        }
        windows[index].showPages(entries, snapshot)
      }
      host.keyViewLoopDirty = true
    }
    chromeChanged = false
    if !windows.isEmpty { syncRouteToolbars(host, snapshot) }
  }

  @MainActor func ended(_ sheet: MacRouteSheet, _ host: SessionView) {
    guard ending === sheet, windows.last === sheet, !host.retired else { return }
    windows.removeLast()
    ending = nil
    settle(host)
    if !transitioning, let presenter = sheet.presenter, macInputWindow(host) === presenter,
      let previous = sheet.previous, previous.window === presenter,
      !previous.isHiddenOrHasHiddenAncestor, presenter.firstResponder !== previous
    {
      presenter.makeFirstResponder(previous)
    }
  }

  @MainActor func retire() {
    pending = nil
    let closing = ending
    ending = nil
    while let sheet = windows.popLast() {
      if sheet !== closing { sheet.end(live: false) }
    }
  }
}

final class MacRouteSheet: NSWindow {
  weak var host: SessionView?
  var toolbarStorage: AnyObject?
  private let pane = AppRoutePane()
  private(set) var visit: UInt64 = 0
  private var pages: [ExactContentOwnerId] = []
  private var observation: NSKeyValueObservation?
  private var appearanceObservation: NSKeyValueObservation?
  fileprivate var measuring = false
  private(set) weak var presenter: NSWindow?
  private(set) weak var previous: NSView?
  var route: UInt32? { pages.last?.node }
  var pushed: Bool { pages.count > 1 }

  func start(_ host: SessionView, _ root: ExactSceneEntry, _ parent: NSWindow) {
    self.host = host
    visit = root.visit
    presenter = parent
    previous = parent.firstResponder as? NSView
    isReleasedWhenClosed = false
    // A new sheet otherwise inherits from the app, even with a window override.
    appearanceObservation = parent.observe(\.appearance, options: [.initial, .new]) {
      [weak self] presenter, _ in
      self?.appearance = presenter.appearance
    }
    contentView = pane
    observation = pane.observe(\.safeAreaInsets) { view, _ in view.needsLayout = true }
    pane.onLayout = { [weak self] in self?.measure() }
    parent.beginSheet(self) { [weak host, weak self] _ in
      guard let self, let host else { return }
      DispatchQueue.main.async { [weak self, weak host] in
        if let self, let host { host.routeSheets.ended(self, host) }
      }
    }
  }

  func showPages(_ entries: [ExactSceneEntry], _ snapshot: Snapshot) {
    guard let host else { return }
    let next = entries.compactMap { entry -> ExactContentOwnerId? in
      guard let node = snapshot.node(entry.node) else { return nil }
      return ExactContentOwnerId(node: entry.node, generation: node.generation)
    }
    let retained = Dictionary(uniqueKeysWithValues: next.map { ($0.node, $0.generation) })
    for id in pages where retained[id.node] != id.generation {
      releasePage(host, id)
    }
    pages = next
    for id in pages
    where host.views[id.node]?.superview !== pane
      || host.routeOwners.pane(id.node, id.generation) !== pane
    {
      _ = host.attachRoute(id, to: pane)
    }
    measure()
  }

  // AppKit may lay out several times during a scene update. Sample after acknowledgement.
  private func measure() {
    guard !measuring else { return }
    measuring = true
    DispatchQueue.main.async { [weak self] in
      guard let self else { return }
      self.measuring = false
      guard let host = self.host, !host.retired, let id = self.pages.last,
        host.routeOwners.pane(id.node, id.generation) === self.pane,
        self.sheetParent != nil
      else { return }
      let cover = host.window?.styleMask.contains(.fullSizeContentView) == true
      let status = host.routeOwners.update(host, id, content: self.pane, cover: cover)
      if status > 0 && !macCoreOffMain { host.take() }
    }
  }

  private func releasePage(_ host: SessionView, _ id: ExactContentOwnerId) {
    if host.detachRoute(id, from: pane) {
      if host.routeOwners.update(host, id, content: nil, cover: false) > 0 && !macCoreOffMain {
        host.take()
      }
    }
  }

  func end(live: Bool) {
    appearanceObservation = nil
    observation = nil
    pane.onLayout = nil
    if let host, live {
      for id in pages { releasePage(host, id) }
    }
    host = nil
    presenter?.endSheet(self)
    if !live { orderOut(nil) }
  }

  // The document's SessionView is outside the sheet's responder chain.
  override func keyDown(with event: NSEvent) {
    guard let host, !host.routeSheets.transitioning, macInputWindow(host) === self,
      event.window == nil || event.window === self
    else { return }
    if event.keyCode == 53 && appOpenDialogsCount(host) == 0 {
      cancelOperation(nil)
      return
    }
    if !host.dispatchMacKeyEvent(event) { super.keyDown(with: event) }
  }

  override func cancelOperation(_ sender: Any?) {
    guard let host, !host.routeSheets.transitioning, macInputWindow(host) === self else { return }
    _ = host.performNavigationBack()
  }

  override func performKeyEquivalent(with event: NSEvent) -> Bool {
    if event.modifierFlags.intersection(.deviceIndependentFlagsMask) == .command,
      let host, !host.routeSheets.transitioning, macInputWindow(host) === self
    {
      if event.charactersIgnoringModifiers == "." {
        cancelOperation(nil)
        return true
      }
      if event.charactersIgnoringModifiers == "[", appMenuAllowsBack(host) {
        return host.performNavigationBack()
      }
    }
    return super.performKeyEquivalent(with: event)
  }
}
