import ObjectiveC.runtime
import UIKit

@MainActor private let feedbackKey = unsafeBitCast(HapticFeedback.self, to: UnsafeRawPointer.self)

@MainActor
func updateHapticWindow(_ view: SessionView) {
  // A fullscreen modal can temporarily detach the session without changing scenes.
  guard let window = view.window else { return }
  (objc_getAssociatedObject(view, feedbackKey) as? HapticFeedback)?.moved(to: window)
}

@MainActor
func closeHapticCommands(_ view: SessionView) {
  (objc_getAssociatedObject(view, feedbackKey) as? HapticFeedback)?.stop()
  objc_setAssociatedObject(view, feedbackKey, nil, .OBJC_ASSOCIATION_ASSIGN)
}

/// Play each cue once, using UIKit if the device or engine cannot play its pattern.
@MainActor
final class HapticFeedback: NSObject {
  private weak var scene: UIWindowScene?
  private let patterns = LinkedHapticPatterns()
  private lazy var selection = UISelectionFeedbackGenerator()
  private lazy var notification = UINotificationFeedbackGenerator()
  private lazy var light = UIImpactFeedbackGenerator(style: .light)
  private lazy var medium = UIImpactFeedbackGenerator(style: .medium)
  private lazy var heavy = UIImpactFeedbackGenerator(style: .heavy)
  private lazy var soft = UIImpactFeedbackGenerator(style: .soft)
  private lazy var rigid = UIImpactFeedbackGenerator(style: .rigid)

  static func forSession(_ view: SessionView) -> HapticFeedback {
    if let existing = objc_getAssociatedObject(view, feedbackKey) as? HapticFeedback {
      return existing
    }
    let feedback = HapticFeedback()
    objc_setAssociatedObject(view, feedbackKey, feedback, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
    return feedback
  }

  private static func window(for view: UIView) -> UIWindow? {
    if let window = view.window { return window }
    #if NAVIGATION
      return (view as? SessionView)?.modals.presentedWindow
    #else
      return nil
    #endif
  }

  func play(_ cue: HapticCue, in view: UIView, intensity: CGFloat? = nil) {
    guard let window = Self.window(for: view), let owner = window.windowScene else { return }
    let active = owner.activationState == .foregroundActive
    if !active || owner !== scene {
      if scene != nil { stop() }
      guard active else { return }
      scene = owner
      NotificationCenter.default.addObserver(
        self, selector: #selector(deactivate), name: UIScene.willDeactivateNotification,
        object: owner)
    }
    guard patterns.isSupported else { return feedback(cue, intensity: intensity) }
    patterns.play(cue) { [weak self, weak view, weak window, weak owner] in
      guard let view, let window, let owner, Self.window(for: view) === window,
        window.windowScene === owner, owner.activationState == .foregroundActive
      else { return }
      self?.feedback(cue, intensity: intensity)
    }
  }

  func moved(to window: UIWindow?) {
    if window == nil || window?.windowScene !== scene { stop() }
  }

  @objc private func deactivate(_ notification: Notification) {
    stop()
  }

  func stop() {
    NotificationCenter.default.removeObserver(
      self, name: UIScene.willDeactivateNotification, object: scene)
    scene = nil
    patterns.stop()
  }

  private func feedback(_ cue: HapticCue, intensity: CGFloat?) {
    let generator: UIImpactFeedbackGenerator
    switch cue {
    case .selection: return selection.selectionChanged()
    case .success: return notification.notificationOccurred(.success)
    case .warning: return notification.notificationOccurred(.warning)
    case .error: return notification.notificationOccurred(.error)
    case .impactLight: generator = light
    case .impact, .impactMedium: generator = medium
    case .impactHeavy: generator = heavy
    case .impactSoft: generator = soft
    case .impactRigid: generator = rigid
    }
    if let intensity {
      generator.impactOccurred(intensity: intensity)
    } else {
      generator.impactOccurred()
    }
  }
}

// The two existing wire formats number selection and impacts differently.
extension HapticCue {
  init?(world: UInt8) {
    switch world {
    case 0: self = .impactLight
    case 1: self = .impactMedium
    case 2: self = .impactHeavy
    case 3: self = .selection
    case 4: self = .success
    case 5: self = .warning
    case 6: self = .error
    default: return nil
    }
  }

  init?(gesture: UInt32) {
    switch gesture {
    case 0: self = .selection
    case 1: self = .impactLight
    case 2: self = .impactMedium
    case 3: self = .impactRigid
    default: return nil
    }
  }
}
