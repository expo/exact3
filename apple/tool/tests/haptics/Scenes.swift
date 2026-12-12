import UIKit

@MainActor final class UIWindowScene: NSObject {
  enum State { case foregroundActive, foregroundInactive }
  static let willDeactivateNotification = Notification.Name("willDeactivate")
  var activationState = State.foregroundActive
}

typealias UIScene = UIWindowScene

@MainActor final class UIWindow {
  var windowScene: UIWindowScene?
  init(_ scene: UIWindowScene) { windowScene = scene }
}

@MainActor final class UIView: NSObject {
  var window: UIWindow?
}

typealias SessionView = UIView

enum HapticCue {
  case selection, success, warning, error
  case impact, impactLight, impactMedium, impactHeavy, impactSoft, impactRigid
}

@MainActor final class Trace {
  static let current = TaskLocal<Trace?>(wrappedValue: nil)
  var pending: (@MainActor () -> Void)?
  var selections = 0
  var stops = 0

  func resolve() {
    let fallback = pending!
    pending = nil
    fallback()
  }
}

@MainActor struct LinkedHapticPatterns {
  private let trace = Trace.current.get()!
  let isSupported = true
  func play(_ cue: HapticCue, fallback: @escaping @MainActor () -> Void) {
    trace.pending = fallback
  }
  func stop() {
    trace.pending = nil
    trace.stops += 1
  }
}

@MainActor struct UISelectionFeedbackGenerator {
  func selectionChanged() { Trace.current.get()!.selections += 1 }
}

struct UINotificationFeedbackGenerator {
  func notificationOccurred(_ cue: HapticCue) { fatalError("unexpected notification") }
}

struct UIImpactFeedbackGenerator {
  enum Style { case light, medium, heavy, soft, rigid }
  init(style: Style) {}
  func impactOccurred(intensity: CGFloat? = nil) { fatalError("unexpected impact") }
}

@main @MainActor
private struct Scenes {
  static func main() {
    let trace = Trace()
    Trace.current.withValue(trace) {
      let scene = UIWindowScene()
      let first = UIWindow(scene)
      let view = SessionView()
      let owner = HapticFeedback.forSession(view)
      view.window = first
      owner.play(.selection, in: view)
      let other = UIWindowScene()
      first.windowScene = other
      trace.resolve()
      precondition(trace.selections == 0, "fallback followed the window to another scene")
      first.windowScene = scene

      owner.play(.selection, in: view)
      view.window = UIWindow(scene)
      updateHapticWindow(view)
      trace.resolve()
      precondition(trace.selections == 0, "fallback followed the view to another window")

      owner.play(.selection, in: view)
      trace.resolve()
      precondition(trace.selections == 1)
      owner.play(.selection, in: view)
      scene.activationState = .foregroundInactive
      trace.resolve()
      precondition(trace.selections == 1, "fallback played in an inactive scene")
      scene.activationState = .foregroundActive

      owner.play(.selection, in: view)
      let inactive = UIWindowScene()
      inactive.activationState = .foregroundInactive
      view.window = UIWindow(inactive)
      updateHapticWindow(view)
      precondition(trace.stops == 1 && trace.pending == nil, "move left a cue pending")

      view.window = first
      owner.play(.selection, in: view)
      view.window = UIWindow(inactive)
      owner.play(.selection, in: view)
      precondition(trace.stops == 2 && trace.pending == nil, "previous scene still playing")

      view.window = first
      owner.play(.selection, in: view)
      precondition(trace.pending != nil)
      NotificationCenter.default.post(name: UIScene.willDeactivateNotification, object: scene)
      precondition(trace.stops == 3 && trace.pending == nil, "deactivation left a cue pending")
      closeHapticCommands(view)
    }
  }
}
