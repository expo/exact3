import QuartzCore

extension ExactSceneTransitionTiming {
  func animation(_ key: String, from: Any, to: Any, now: CFTimeInterval) -> CABasicAnimation {
    let animation: CABasicAnimation
    if curve == 5 {
      let spring = CASpringAnimation(keyPath: key)
      spring.mass = CGFloat(mass)
      spring.stiffness = CGFloat(stiffness)
      spring.damping = CGFloat(damping)
      animation = spring
    } else {
      animation = CABasicAnimation(keyPath: key)
      switch curve {
      case 1: animation.timingFunction = CAMediaTimingFunction(controlPoints: 0.25, 0.1, 0.25, 1)
      case 2: animation.timingFunction = CAMediaTimingFunction(name: .easeIn)
      case 3: animation.timingFunction = CAMediaTimingFunction(name: .easeOut)
      case 4: animation.timingFunction = CAMediaTimingFunction(name: .easeInEaseOut)
      case 6: animation.timingFunction = CAMediaTimingFunction(controlPoints: x1, y1, x2, y2)
      default: animation.timingFunction = CAMediaTimingFunction(name: .linear)
      }
    }
    animation.fromValue = from
    if duration == 0 {
      // A delayed step holds the old value until removal exposes the new model value.
      animation.toValue = from
      animation.duration = Double(delay)
    } else {
      animation.toValue = to
      animation.duration = Double(duration)
      animation.beginTime = now + Double(delay)
      if delay > 0 { animation.fillMode = .backwards }
    }
    return animation
  }
}

// Read the model after the host paints. Only a running animation owns
// a more recent starting color than the previous model.
@MainActor final class BackgroundTransition {
  static let key = "exact.backgroundColor"
  private weak var owner: CALayer?
  // The old layer can enter the pool before its replacement paints.
  private struct Transfer {
    let clock: CABasicAnimation
    let displayed: CGColor?
    let instant: CFTimeInterval
    let elapsed: CFTimeInterval
  }
  private var transfer: Transfer?
  private var sampled = false
  private var color: CGColor?
  private var timing = ExactSceneTransitionTiming()

  func configure(_ next: ExactSceneTransitionTiming) {
    timing = next
    if timing.duration + timing.delay <= 0 { cancel() }
  }

  func cancel() {
    transfer = nil
    owner?.removeAnimation(forKey: Self.key)
  }

  private func displayed() -> CGColor? {
    guard let owner, owner.animation(forKey: Self.key) != nil, let live = owner.presentation()
    else { return color }
    if let shape = live as? CAShapeLayer { return shape.fillColor ?? color }
    return live.backgroundColor ?? color
  }

  func detach() {
    guard let owner else { return }
    if let clock = owner.animation(forKey: Self.key)?.copy() as? CABasicAnimation {
      let instant = CACurrentMediaTime()
      transfer = Transfer(
        clock: clock, displayed: displayed(), instant: instant,
        elapsed: owner.convertTime(instant, from: nil) - clock.beginTime)
      owner.removeAnimation(forKey: Self.key)
    }
    self.owner = nil
  }

  func painted(_ target: CALayer, reduced: Bool) {
    let shape = target as? CAShapeLayer
    let end = shape == nil ? target.backgroundColor : shape?.fillColor
    defer {
      color = end
      owner = target
      sampled = true
      transfer = nil
    }
    guard sampled else { return }
    if owner !== target { detach() }
    guard !reduced, timing.duration + timing.delay > 0 else {
      cancel()
      return
    }
    let path = shape == nil ? "backgroundColor" : "fillColor"
    if color == end {
      // Reparenting the same fill preserves the easing curve and deadline,
      // including any part of the delay that has already elapsed.
      if let transfer {
        transfer.clock.keyPath = path
        transfer.clock.beginTime =
          target.convertTime(transfer.instant, from: nil) - transfer.elapsed
        target.add(transfer.clock, forKey: Self.key)
      }
      return
    }
    let start = transfer?.displayed ?? displayed()
    // A missing fill is transparent in the other endpoint's color space.
    guard let from = start ?? end?.copy(alpha: 0), let to = end ?? start?.copy(alpha: 0) else {
      return
    }
    let now = target.convertTime(CACurrentMediaTime(), from: nil)
    let animation = timing.animation(path, from: from, to: to, now: now)
    if timing.duration == 0 { animation.beginTime = now }
    target.add(animation, forKey: Self.key)
  }
}
