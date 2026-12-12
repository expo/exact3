import UIKit

/// The floating window accepts touches only inside the card.
@MainActor private final class FrameWindow: UIWindow {
  weak var card: FrameCard?
  override func hitTest(_ point: CGPoint, with event: UIEvent?) -> UIView? {
    guard let card, card.frame.contains(point) else { return nil }
    return super.hitTest(point, with: event)
  }
  override func layoutSubviews() {
    super.layoutSubviews()
    card?.fit()
  }
}

@MainActor final class FrameCard: UIView {
  private var host: FrameWindow?
  private var menu: (() -> Void)?
  private let title = UILabel()
  private let figures = UILabel()
  private let graph = CAShapeLayer()
  private var history = [CGFloat]()
  private var frames = 0, late = 0
  private var maximum = 0.0, last = 0.0
  var paused = false { didSet { updateTitle() } }
  var recording = false { didSet { updateTitle() } }

  static func show(in scene: UIWindowScene, menu: @escaping () -> Void) -> FrameCard {
    let window = FrameWindow(windowScene: scene)
    window.windowLevel = .alert + 1
    let root = UIViewController()
    root.view.backgroundColor = .clear
    window.rootViewController = root
    let card = FrameCard(frame: CGRect(x: 16, y: 90, width: 220, height: 102))
    card.host = window
    card.menu = menu
    window.card = card
    root.view.addSubview(card)
    card.backgroundColor = UIColor(white: 0.07, alpha: 0.94)
    card.layer.cornerRadius = 17
    card.accessibilityIdentifier = "exact.frame-health"
    card.isAccessibilityElement = true
    card.accessibilityTraits = .button
    card.title.frame = CGRect(x: 12, y: 8, width: 196, height: 20)
    card.title.font = .systemFont(ofSize: 13, weight: .semibold)
    card.title.textColor = .white
    card.addSubview(card.title)
    card.figures.frame = CGRect(x: 12, y: 30, width: 196, height: 20)
    card.figures.font = .monospacedDigitSystemFont(ofSize: 12, weight: .medium)
    card.figures.textColor = .white
    card.figures.adjustsFontSizeToFitWidth = true
    card.figures.text = "Waiting for updates"
    card.addSubview(card.figures)
    card.graph.strokeColor = UIColor.systemMint.cgColor
    card.graph.fillColor = nil
    card.graph.lineWidth = 2
    card.layer.addSublayer(card.graph)
    card.updateTitle()
    card.addGestureRecognizer(UITapGestureRecognizer(target: card, action: #selector(open)))
    card.addGestureRecognizer(UIPanGestureRecognizer(target: card, action: #selector(drag)))
    window.isHidden = false
    return card
  }

  func close() {
    host?.isHidden = true
    removeFromSuperview()
    host = nil
  }

  private func updateTitle() {
    title.text = "Frame Health" + (paused ? " · Paused" : "") + (recording ? " · REC" : "")
    title.textColor = recording ? .systemOrange : .white
    accessibilityLabel = title.text
  }

  func sample(_ frame: FrameSampler.Record) {
    guard !paused else { return }
    frames += 1
    if frame.overrun > 0 { late += 1 }
    maximum = max(maximum, frame.update?.work ?? 0)
    guard frame.t - last >= 500 || frame.t < last || last == 0 else { return }
    last = frame.t
    figures.text = String(format: "%d/%d late   %.1f ms peak work", late, frames, maximum)
    accessibilityValue = figures.text
    history.append(min(1, maximum / max(frame.period * 2, 1)))
    if history.count > 60 { history.removeFirst() }
    let path = UIBezierPath()
    for (i, height) in history.reversed().enumerated() {
      let x = 207 - CGFloat(i) * 3.25
      path.move(to: CGPoint(x: x, y: 90))
      path.addLine(to: CGPoint(x: x, y: 90 - max(2, height * 35)))
    }
    graph.path = path.cgPath
    frames = 0
    late = 0
    maximum = 0
  }

  fileprivate func fit() {
    guard let host else { return }
    let area = host.bounds.inset(by: host.safeAreaInsets).insetBy(dx: 8, dy: 8)
    let point = CGPoint(
      x: max(area.minX, min(frame.minX, area.maxX - bounds.width)),
      y: max(area.minY, min(frame.minY, area.maxY - bounds.height)))
    if frame.origin != point { frame.origin = point }
  }

  @objc private func open() { menu?() }
  override func accessibilityActivate() -> Bool {
    open()
    return true
  }
  @objc private func drag(_ pan: UIPanGestureRecognizer) {
    let change = pan.translation(in: superview)
    center = CGPoint(x: center.x + change.x, y: center.y + change.y)
    pan.setTranslation(.zero, in: superview)
    fit()
  }
}
