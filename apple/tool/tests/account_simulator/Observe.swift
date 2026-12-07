import XCTest

/// Drives the signed-in Notebook from a process of its own, as a person would: it taps the
/// app's buttons, types into its field and answers the system's prompt before the sign-in
/// sheet, so nothing in the app is there for the test. `ACCOUNT_APP` names the app's bundle and
/// `ACCOUNT_SCRIPT` its steps, separated by `;`:
///
/// - `activate` brings the app, already launched, to the front, and `launch` launches it cold;
/// - `wait <label>` waits for an element with that label, and `gone <label>` for its absence;
/// - `tap <label>` taps the button with that label, and `type <label>=<text>` types into the
///   field with that label;
/// - `sheet` continues past the system's prompt to sign in, when it asks, and `sheet required`
///   fails unless it asks;
/// - `see <name>` prints every label the app shows at once, as `ACCOUNT SEEN <name> <json>`;
/// - `frames <name>=<label>` reads the app's labels again and again once the step before (such as
///   `app.launch()`, which returns when the app is idle) has returned, printing each set that
///   differs from the last as `ACCOUNT FRAME <name> <json>`, until a set showing `<label>` has
///   stood unchanged for `settled`.
///
/// A step that cannot go on prints `ACCOUNT STOPPED` with what the app showed, and fails.
final class Observe: XCTestCase {
  static let bound: TimeInterval = 60
  static let settled: TimeInterval = 3

  func testScript() throws {
    let environment = ProcessInfo.processInfo.environment
    guard let id = environment["ACCOUNT_APP"], let script = environment["ACCOUNT_SCRIPT"] else {
      return XCTFail("ACCOUNT_APP and ACCOUNT_SCRIPT name the app and its steps")
    }
    let app = XCUIApplication(bundleIdentifier: id)
    let started = Date()
    for step in script.split(separator: ";").map(String.init) {
      let (verb, rest) = Observe.split(step)
      var done = true
      switch verb {
      case "activate": app.activate()
      case "launch": app.launch()
      case "wait": done = Observe.labelled(app, rest).waitForExistence(timeout: Observe.bound)
      case "gone": done = Observe.vanished(Observe.labelled(app, rest))
      case "tap":
        let button = app.buttons[rest]
        done = button.waitForExistence(timeout: Observe.bound)
        if done { button.tap() }
      case "type":
        let (label, text) = Observe.split(rest, at: "=")
        let field = app.textFields[label]
        done = field.waitForExistence(timeout: Observe.bound)
        if done {
          field.tap()
          field.typeText(text)
        }
      case "sheet":
        // https://developer.apple.com/documentation/authenticationservices/aswebauthenticationsession
        let prompt = XCUIApplication(bundleIdentifier: "com.apple.springboard").buttons["Continue"]
        let asked = prompt.waitForExistence(timeout: 20)
        if asked { prompt.tap() }
        print("ACCOUNT PROMPT \(asked ? "continued" : "absent")")
        done = asked || rest != "required"
      case "see": print("ACCOUNT SEEN \(rest) \(Observe.json(Observe.labels(app)))")
      case "frames":
        let (name, label) = Observe.split(rest, at: "=")
        done = Observe.frames(app, name, until: label)
      default: done = false
      }
      let elapsed = String(format: "%.1f", Date().timeIntervalSince(started))
      guard done else {
        print("ACCOUNT STOPPED \(step) \(Observe.json(Observe.labels(app)))")
        return XCTFail("\(step): the app showed \(Observe.labels(app))")
      }
      print("ACCOUNT STEP \(elapsed)s \(step)")
    }
  }

  static func split(_ text: String, at mark: Character = " ") -> (String, String) {
    guard let index = text.firstIndex(of: mark) else { return (text, "") }
    return (String(text[..<index]), String(text[text.index(after: index)...]))
  }

  static func labelled(_ app: XCUIApplication, _ label: String) -> XCUIElement {
    app.descendants(matching: .any).matching(NSPredicate(format: "label == %@", label)).firstMatch
  }

  static func vanished(_ element: XCUIElement) -> Bool {
    let gone = XCTNSPredicateExpectation(
      predicate: NSPredicate(format: "exists == false"), object: element)
    return XCTWaiter().wait(for: [gone], timeout: bound) == .completed
  }

  /// Every nonempty label the app shows, read from one snapshot of its tree, in order.
  static func labels(_ app: XCUIApplication) -> [String] {
    guard let tree = try? app.snapshot() else { return [] }
    var found: [String] = []
    func walk(_ node: XCUIElementSnapshot) {
      if !node.label.isEmpty { found.append(node.label) }
      node.children.forEach(walk)
    }
    walk(tree)
    return found
  }

  /// Prints each distinct set of labels the app shows, read as fast as snapshots come, until
  /// one showing `label` has stood for `settled`; whether one did within `bound`.
  static func frames(_ app: XCUIApplication, _ name: String, until label: String) -> Bool {
    let deadline = Date().addingTimeInterval(bound)
    var last: [String]?
    var since = Date()
    while Date() < deadline {
      let shown = labels(app)
      if shown != last {
        print("ACCOUNT FRAME \(name) \(json(shown))")
        (last, since) = (shown, Date())
      } else if shown.contains(label) && Date().timeIntervalSince(since) >= settled {
        return true
      }
    }
    return false
  }

  static func json(_ labels: [String]) -> String {
    let data = (try? JSONSerialization.data(withJSONObject: labels)) ?? Data("[]".utf8)
    return String(decoding: data, as: UTF8.self)
  }
}
