import UIKit

/// A semantic cue has one renderer. UIKit remains available if the device or the
/// engine cannot play the authored pattern.
@MainActor
final class HapticFeedback: NSObject {
  private weak var scene: UIWindowScene?
  private let patterns = LinkedHapticPatterns()
  private lazy var selection = UISelectionFeedbackGenerator()
  private lazy var notification = UINotificationFeedbackGenerator()
  private var impacts: [UIImpactFeedbackGenerator.FeedbackStyle: UIImpactFeedbackGenerator] = [:]

  func play(_ cue: HapticCue, in view: UIView, intensity: CGFloat? = nil) {
    guard let window = view.window else { return }
    if let owner = window.windowScene {
      guard owner.activationState == .foregroundActive else { return }
      if owner !== scene {
        if scene != nil { stop() }
        scene = owner
        NotificationCenter.default.addObserver(
          self, selector: #selector(deactivate), name: UIScene.willDeactivateNotification,
          object: owner)
      }
    }
    patterns.play(cue) { [weak self, weak view, weak window] in
      guard let window, view?.window === window else { return }
      self?.feedback(cue, intensity: intensity)
    }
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
    let style: UIImpactFeedbackGenerator.FeedbackStyle
    switch cue {
    case .selection: return selection.selectionChanged()
    case .success: return notification.notificationOccurred(.success)
    case .warning: return notification.notificationOccurred(.warning)
    case .error: return notification.notificationOccurred(.error)
    case .impactLight: style = .light
    case .impact, .impactMedium: style = .medium
    case .impactHeavy: style = .heavy
    case .impactSoft: style = .soft
    case .impactRigid: style = .rigid
    }
    if impacts[style] == nil { impacts[style] = UIImpactFeedbackGenerator(style: style) }
    if let intensity {
      impacts[style]?.impactOccurred(intensity: intensity)
    } else {
      impacts[style]?.impactOccurred()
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
