import ObjectiveC
import UIKit

// UIKit retains the text field and its delegate. Use the search bar delegate
// for edits so the search controller can still manage activation and dismissal.
@MainActor
private final class SearchEvents: NSObject, UISearchBarDelegate, UISearchControllerDelegate {
  weak var host: SessionView?
  var id: UInt32 = 0
  var generation: UInt32 = 0

  weak var editor: UISearchTextField?
  private var cancellation: UInt64 = 0
  private var cancelled = false
  // UIKit can empty its field before dismissal. Only an unbound field
  // needs a saved draft for a cancelled default action.
  private var draft: String?

  // A search bar owns its text field delegate. A commit that only removes
  // the marked range gives the bar no text change to forward.
  private var composition: CFRunLoopObserver?

  private func observeCommit(_ bar: UISearchBar) {
    guard composition == nil, bar.searchTextField.markedTextRange != nil else { return }
    composition = CFRunLoopObserverCreateWithHandler(
      nil, CFRunLoopActivity.beforeWaiting.rawValue, true, 0
    ) { [weak self, weak bar] observer, _ in
      guard let self, let bar, let host = self.current(bar) else {
        CFRunLoopObserverInvalidate(observer)
        self?.composition = nil
        return
      }
      let field = bar.searchTextField
      guard field.markedTextRange == nil else { return }
      CFRunLoopObserverInvalidate(observer)
      self.composition = nil
      if host.fieldValues[self.id] == nil && !self.cancelled { self.draft = field.text }
      host.textFieldDidChangeSelection(field)
    }
    CFRunLoopAddObserver(CFRunLoopGetMain(), composition, .commonModes)
  }

  deinit { composition.map(CFRunLoopObserverInvalidate) }

  static let key = unsafeBitCast(SearchEvents.self, to: UnsafeRawPointer.self)

  func bind(_ next: UISearchTextField, _ host: SessionView, _ scene: Snapshot) {
    editor = next
    host.views[id] = next
    next.tag = Int(id)
    next.accessibilityIdentifier = host.testIdentifier(id)
    next.accessibilityLabel = scene.name(id)
    objc_setAssociatedObject(next, Self.key, self, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
  }

  func current(_ bar: UISearchBar) -> SessionView? {
    guard let host, let scene = host.snapshot, let node = scene.node(id),
      node.generation == generation, let editor, host.views[id] === editor,
      let _: ExactSceneChromeItem = scene.row(id, .chromeitem)
    else { return nil }
    // UIKit can replace its editor when search expands out of the toolbar.
    let next = bar.searchTextField
    if editor !== next {
      if editor.markedTextRange == nil, next.markedTextRange == nil, next.text?.isEmpty != false {
        next.text = editor.text
      }
      bind(next, host, scene)
      applySearchGate(next, scene, node)
      host.fieldFace(id)
    }
    return host
  }

  func searchBarShouldBeginEditing(_ bar: UISearchBar) -> Bool {
    guard let host = current(bar), host.textInputPermitsEdit(bar.searchTextField) else {
      return false
    }
    return (host as UITextFieldDelegate).textFieldShouldBeginEditing?(bar.searchTextField) ?? true
  }

  func searchBarTextDidBeginEditing(_ bar: UISearchBar) {
    cancelled = false
    cancellation &+= 1
    current(bar)?.textInputDidBegin(bar.searchTextField)
  }

  func searchBarTextDidEndEditing(_ bar: UISearchBar) {
    current(bar)?.textInputDidEnd(bar.searchTextField)
  }

  func searchBar(_ bar: UISearchBar, shouldChangeTextIn range: NSRange, replacementText: String)
    -> Bool
  {
    current(bar)?.textInputPermitsEdit(bar.searchTextField, continuingComposition: true) == true
  }

  func searchBar(_ bar: UISearchBar, textDidChange text: String) {
    guard !cancelled, let host = current(bar) else { return }
    if host.fieldValues[id] == nil, bar.searchTextField.markedTextRange == nil { draft = text }
    observeCommit(bar)
    host.edit(bar.searchTextField)
    revealSearchResults(host, bar)
  }

  func searchBarCancelButtonClicked(_ bar: UISearchBar) {
    cancelled = true
  }

  func didPresentSearchController(_ controller: UISearchController) {
    if let host = current(controller.searchBar) { layoutSearchPanes(host) }
  }

  func didDismissSearchController(_ controller: UISearchController) {
    let bar = controller.searchBar
    guard let host = current(bar) else { return }
    layoutSearchPanes(host)
    if let value = host.fieldValues[id] ?? draft, bar.searchTextField.markedTextRange == nil {
      bar.text = value
    }
    guard cancelled else { return }
    cancelled = false
    guard host.textInputPermitsEdit(bar.searchTextField) else { return }
    guard let target = host.snapshot?.nativeTarget(id) else { return }
    cancellation &+= 1
    let request = cancellation
    guard host.nativeInput(target, .requestclose, request: request) else { return }
    DispatchQueue.main.async { [weak self, weak bar] in
      guard let self, self.cancellation == request, let bar, let host = self.current(bar),
        let session = host.session
      else { return }
      var answer = ExactSceneNativeDecision()
      guard exact_session_native_decision(session, &answer), answer.request == request,
        answer.node == self.id, answer.generation == self.generation
      else { return }
      if answer.allowed != 0, host.textInputPermitsEdit(bar.searchTextField) {
        self.draft = nil
        bar.text = ""
        host.edit(bar.searchTextField)
      }
    }
  }

  func searchBarSearchButtonClicked(_ bar: UISearchBar) {
    guard let host = current(bar) else { return }
    observeCommit(bar)
    _ = (host as UITextFieldDelegate).textFieldShouldReturn?(bar.searchTextField)
  }
}

@MainActor
private final class HeaderSearch: UISearchController {
  let events = SearchEvents()
}

// A search field placed outside the navigation bar needs its own accessibility entry.
@MainActor
func floatingSearchEditor(_ nav: UINavigationController) -> UIView? {
  guard let search = nav.topViewController?.navigationItem.searchController as? HeaderSearch,
    let editor = search.events.editor, let root = nav.viewIfLoaded,
    searchFieldOwner(editor) != nil
  else { return nil }
  var current: UIView? = editor
  while let view = current {
    if view === nav.navigationBar || view.isHidden || view.accessibilityElementsHidden
      || view.alpha <= 0.01
    {
      return nil
    }
    if view === root { return editor }
    current = view.superview
  }
  return nil
}

@MainActor
func nativeSearchField(_ view: UIView?) -> Bool {
  guard let field = view as? UISearchTextField else { return false }
  return objc_getAssociatedObject(field, SearchEvents.key) != nil
}

@MainActor
func searchFieldOwner(_ field: UITextField) -> SessionView? {
  guard field is UISearchTextField,
    let owner = objc_getAssociatedObject(field, SearchEvents.key) as? SearchEvents,
    owner.editor === field, let host = owner.host, host.views[owner.id] === field
  else { return nil }
  return host
}

@MainActor
func applySearchGate(_ view: UIView, _ scene: Snapshot, _ node: ExactSceneNode) {
  let blocked = !scene.acceptsTarget(node.node, generation: node.generation)
  let enabled = !blocked && node.flags & SceneFlag.disabled == 0
  (view as? UIControl)?.isEnabled = enabled && node.flags & SceneFlag.editable != 0
  view.accessibilityElementsHidden = blocked && node.flags & SceneFlag.disabled == 0
}

@MainActor
func prepareHeaderSearch(
  _ host: SessionView, _ scene: Snapshot, _ revision: Revision, _ changed: Bool,
  _ touched: inout Set<UInt32>, _ gates: inout Set<UInt32>, _ geometry: inout [UInt32]
) {
  guard
    changed || revision.header.whole != 0 || !revision.chrome_items.isEmpty
      || !revision.chrome.isEmpty || replacedSearchRoot(host, scene)
      || revision.removals.contains(where: {
        $0.table == SceneTable.chromeitem.rawValue || $0.table == SceneTable.chrome.rawValue
      })
  else { return }
  defer { bindSearchPanes(host, scene, &geometry) }
  for entry in scene.entries {
    guard let controller = host.controllers[entry.visit] else { continue }
    let item = controller.navigationItem
    let old = item.searchController as? HeaderSearch
    let chrome: ExactSceneChrome? = scene.row(entry.node, .chrome)
    var field: ExactSceneNode?
    if let chrome, chrome.header != 0, chrome.bar != 2 {
      for id in scene.subtree([chrome.header]) {
        guard let node = scene.node(id), node.kind == SceneKind.field.rawValue,
          let row: ExactSceneChromeItem = scene.row(id, .chromeitem),
          row.route == entry.node, row.header == chrome.header
        else { continue }
        field = node
        break
      }
    }
    if let old {
      let id = old.events.id
      if id == field?.node && old.events.generation == field?.generation,
        old.events.current(old.searchBar) != nil
      {
        // The header stays covered by native chrome while its route moves
        // behind a detail or becomes interactive again in a separate column.
        if changed { gates.insert(id) }
        continue
      }
      old.events.host = nil
      old.isActive = false
      item.searchController = nil
      if let editor = old.events.editor, host.views[id] === editor {
        host.remove(id)
        if scene.node(id) != nil {
          touched.insert(id)
          gates.insert(id)
          geometry.append(id)
        }
      }
    }
    guard let node = field else { continue }
    let id = node.node
    let search = HeaderSearch(searchResultsController: nil)
    search.obscuresBackgroundDuringPresentation = false
    search.events.host = host
    search.events.id = id
    search.events.generation = node.generation
    search.searchBar.delegate = search.events
    search.delegate = search.events
    controller.definesPresentationContext = true
    item.hidesSearchBarWhenScrolling = false
    item.searchController = search
    let editor = search.searchBar.searchTextField
    if host.views[id] != nil { host.remove(id) }
    search.events.bind(editor, host, scene)
    // The initial toolbar placement can finish after this scene application.
    DispatchQueue.main.async { [weak search] in
      if let search { _ = search.events.current(search.searchBar) }
    }
    touched.insert(id)
    gates.insert(id)
  }
}
