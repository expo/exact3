import UIKit

struct ExactSceneEntry {
  var node: UInt32 = 10
  var visit: UInt64 = 1
  var column: UInt32 = 0
  let outlet: UInt32 = 1
  let modal_group = 0
}

struct ExactContentOwnerId {
  let node: UInt32
  let generation: UInt32
}

struct ExactSceneChrome { let header: UInt32 = 11 }
struct ExactSceneChromeItem {
  let route: UInt32 = 10
  let flags = 4
  let results: UInt32
}
enum Table { case chrome, chromeitem }
final class Snapshot {
  var entries = [ExactSceneEntry()]
  var target: UInt32 = 20
  var generation: UInt32 = 1
  func children(_ id: UInt32) -> [UInt32] { [12] }
  func node(_ id: UInt32) -> ExactContentOwnerId? {
    ExactContentOwnerId(node: id, generation: generation)
  }
  func row<T>(_ id: UInt32, _ table: Table) -> T? {
    if table == .chrome { return ExactSceneChrome() as? T }
    return ExactSceneChromeItem(results: target) as? T
  }
}

enum FoldHost {
  static func columnFrames(session: UnsafeMutableRawPointer?, activeCols: [UInt32], height: CGFloat)
    -> [CGRect]
  {
    if height > 700 { return [] }
    return [
      CGRect(x: 0, y: 0, width: 320, height: height),
      CGRect(x: 320, y: 0, width: 480, height: height),
    ]
  }
}

func exact_session_update_owner(
  _ s: UnsafeMutableRawPointer, _ id: ExactContentOwnerId, _ sample: UnsafeRawPointer?
) -> Int32 { 0 }

final class SessionView: UIView {
  var editable = true
  var fieldValues = [UInt32: String]()
  var edits = [String]()
  var cancellations = 0
  var snapshot: Snapshot?
  var session: UnsafeMutableRawPointer?
  let owner = UIViewController()
  var controllers = [UInt64: UIViewController]()
  var navigation = [UInt32: UINavigationController]()
  var views = [UInt32: UIView]()
  func hostViewController() -> UIViewController? { owner }
  func splitColumnNav(_ id: UInt32, _ col: UInt32) -> UINavigationController? { nil }
  func take() {}
  func reportContentOwner(
    _ view: UIView, rect: CGRect, node: UInt32, generation: UInt32, session: UnsafeMutableRawPointer
  ) {}
  func layoutEntries() { layoutSearchPanes(self) }
}

final class Search: UISearchController {
  override var isActive: Bool {
    get { true }
    set {}
  }
}

typealias ExactSceneNode = ExactContentOwnerId
enum SceneKind: UInt32 { case field = 5 }
enum SceneFlag { static let disabled: UInt32 = 1, editable: UInt32 = 2 }
enum SceneTable: UInt32 { case chrome, chromeitem }
extension ExactContentOwnerId {
  var flags: UInt32 { SceneFlag.editable }
  var kind: UInt32 { SceneKind.field.rawValue }
}
extension ExactSceneChrome { var bar: UInt32 { 0 } }
extension ExactSceneChromeItem { var header: UInt32 { 11 } }
extension Snapshot {
  func name(_ id: UInt32) -> String { "Search" }
  func nativeTarget(_ id: UInt32) -> UInt32? { id }
  func subtree(_ ids: [UInt32]) -> [UInt32] { [12] }
  func acceptsTarget(_ id: UInt32, generation: UInt32) -> Bool { true }
}
struct Revision {
  struct Removal { let table: UInt32 }
  var header: (whole: UInt32, unused: UInt32) = (1, 0)
  var removals: [Removal] = []
  var chrome_items: [Int] = []
  var chrome: [Int] = []
}
struct ExactSceneNativeDecision {
  var request: UInt64 = 0
  var node: UInt32 = 0
  var generation: UInt32 = 0
  var allowed: UInt32 = 0
}
enum Input { case requestclose }
func exact_session_native_decision(
  _ ptr: UnsafeMutableRawPointer, _ answer: inout ExactSceneNativeDecision
) -> Bool { false }

extension SessionView: UITextFieldDelegate {
  func remove(_ id: UInt32) { views.removeValue(forKey: id) }
  func testIdentifier(_ id: UInt32) -> String { "search" }
  func textInputPermitsEdit(_ input: UITextField, continuingComposition: Bool = false) -> Bool {
    editable
  }
  func fieldFace(_ id: UInt32) {}
  func textInputDidBegin(_ input: UITextField) {}
  func textInputDidEnd(_ input: UITextField) {}
  func textFieldDidChangeSelection(_ field: UITextField) {}
  func edit(_ field: UITextField) {
    edits.append(field.text ?? "")
    fieldValues[UInt32(field.tag)] = field.text
  }
  func nativeInput(_ id: UInt32, _ input: Input, request: UInt64) -> Bool {
    cancellations += 1
    return true
  }
}

@MainActor
func checkSearchClear() {
  let host = SessionView()
  let scene = Snapshot()
  host.snapshot = scene
  let source = UIViewController()
  host.controllers[1] = source
  host.navigation[1] = UINavigationController(rootViewController: source)
  var touched = Set<UInt32>()
  var gates = Set<UInt32>()
  var geometry = [UInt32]()
  prepareHeaderSearch(host, scene, Revision(), true, &touched, &gates, &geometry)
  let controller = source.navigationItem.searchController!
  let bar = controller.searchBar
  let field = bar.searchTextField
  let events = bar.delegate!
  func enter(_ word: String) {
    field.text = word
    events.searchBar?(bar, textDidChange: word)
  }
  func dismiss() {
    events.searchBarCancelButtonClicked?(bar)
    enter("")
    controller.delegate?.didDismissSearchController?(controller)
  }
  host.editable = false
  precondition(field.delegate?.textFieldShouldClear?(field) == false)
  host.editable = true
  enter("e")
  // The sidebar clear button asks for a clear, then cancels presentation
  // before the bar reports its empty value. A separate Cancel skips the ask.
  precondition(field.delegate?.textFieldShouldClear?(field) != false)
  dismiss()
  precondition(
    host.edits == ["e", ""] && host.cancellations == 0 && field.text == "",
    "the sidebar clear button became a cancellable close")
  enter("a")
  dismiss()
  precondition(
    host.cancellations == 1 && field.text == "a" && host.edits.last == "a",
    "a separate Cancel lost the retained query")
  precondition(field.delegate?.textFieldShouldClear?(field) != false)
  enter("")
  enter("next")
  dismiss()
  precondition(host.cancellations == 2 && field.text == "next", "an old clear swallowed Cancel")
  let forwarder = field.delegate!
  scene.generation += 1
  prepareHeaderSearch(host, scene, Revision(), true, &touched, &gates, &geometry)
  precondition(field.delegate !== forwarder && host.views[12] !== field)
  precondition(forwarder.textFieldShouldClear?(field) == false, "retired field accepted Clear")
}

@main
enum Probe {
  @MainActor static func main() {
    checkSearchClear()
    let host = SessionView(frame: CGRect(x: 0, y: 0, width: 800, height: 600))
    let scene = Snapshot()
    host.snapshot = scene
    let source = UIViewController()
    let search = Search(searchResultsController: nil)
    source.navigationItem.searchController = search
    host.controllers[1] = source
    host.navigation[1] = UINavigationController(rootViewController: source)
    func bind() {
      var geometry = [UInt32]()
      bindSearchPanes(host, scene, &geometry)
    }
    bind()
    precondition(resultParent(host, 20)?.isHidden == false)
    let detail = ExactSceneEntry(node: 40, visit: 2, column: 1)
    scene.entries.append(detail)
    bind()
    precondition(resultParent(host, 20)?.isHidden == true)
    precondition(coveredSearchRoots(host) == [20], "hidden results leaked through a detail")
    scene.target = 21
    bind()
    precondition(coveredSearchRoots(host) == [21], "replacement leaked through a detail")
    precondition(resultParent(host, 21)?.isHidden == true, "replacement covered a push")
    scene.generation += 1
    precondition(replacedSearchRoot(host, scene))
    bind()
    precondition(!replacedSearchRoot(host, scene))
    precondition(resultParent(host, 21)?.isHidden == true, "generation change covered a push")
    scene.target = 0
    bind()
    scene.target = 21
    scene.generation += 1
    bind()
    precondition(resultParent(host, 21)?.isHidden == true, "remount covered a push")
    scene.entries.removeLast()
    bind()
    precondition(resultParent(host, 21)?.isHidden == false, "Back did not uncover the replacement")
    scene.entries.append(detail)
    bind()
    revealSearchResults(host, search.searchBar)
    precondition(resultParent(host, 21)?.isHidden == false, "editing did not reveal results")
    precondition(coveredSearchRoots(host) == [40], "the detail leaked through results")
    let sidebar = UIView(frame: source.view.bounds)
    sidebar.layer.zPosition = 3
    source.view.addSubview(sidebar)
    host.frame.size = CGSize(width: 400, height: 800)
    host.layoutEntries()
    let results = resultParent(host, 21)!
    precondition(results.superview === source.view && !results.isHidden)
    precondition(coveredSearchRoots(host)?.isEmpty == true, "compact results hid their own route")
    precondition(results.layer.zPosition >= sidebar.layer.zPosition, "sidebar covers results")
    precondition(source.view.subviews.last === results)
    sidebar.layer.zPosition = 5
    host.layoutEntries()
    precondition(results.layer.zPosition == 5, "sidebar changed paint order")
    host.frame.size = CGSize(width: 800, height: 600)
    host.layoutEntries()
    precondition(resultParent(host, 21) === results && results.superview === host)
    precondition(results.layer.zPosition == 0, "compact rank leaked into detail")
    print("Search replacement passed")
  }
}
