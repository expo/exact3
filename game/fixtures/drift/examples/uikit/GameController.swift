import UIKit

@MainActor
private final class LiveRun {
  let handle: OpaquePointer

  init(level: Int) { handle = drift_open(UInt8(level))! }
  deinit { drift_close(handle) }
}

@MainActor
final class GameController: UIViewController, UIAdaptivePresentationControllerDelegate {
  let map: MapView
  private let palette: [UIColor]
  private var run: LiveRun?
  private var link: CADisplayLink?
  private var active = false
  private var showingMaps = false
  private var tick: UInt64 = 0
  private let status = UILabel()
  private let play = UIButton(type: .system)
  private let steer = UIButton(type: .system)
  private static let levels = ["Moving field", "Still field", "Short course"]

  init(palette: [UIColor]) {
    self.palette = palette
    map = MapView(palette: palette)
    super.init(nibName: nil, bundle: nil)
  }

  required init?(coder: NSCoder) { nil }

  override func viewDidLoad() {
    super.viewDidLoad()
    view.backgroundColor = .systemBackground
    status.text = "Tick 0"
    status.accessibilityIdentifier = "gameTime"
    play.setTitle("Play", for: .normal)
    play.addTarget(self, action: #selector(start), for: .touchUpInside)
    steer.setTitle("Hold right", for: .normal)
    steer.addTarget(self, action: #selector(press), for: [.touchDown, .touchDragEnter])
    steer.addTarget(
      self, action: #selector(release),
      for: [.touchUpInside, .touchUpOutside, .touchDragExit, .touchCancel])
    steer.isEnabled = false
    let maps = UIButton(type: .system)
    maps.setTitle("Maps", for: .normal)
    maps.addTarget(self, action: #selector(openMaps), for: .touchUpInside)
    let controls = UIStackView(arrangedSubviews: [play, steer, maps, status])
    controls.distribution = .equalSpacing
    fill(view, with: [map, controls])
    map.preview(0)
  }

  private func fill(_ container: UIView, with views: [UIView]) {
    let stack = UIStackView(arrangedSubviews: views)
    stack.axis = .vertical
    stack.spacing = 8
    stack.translatesAutoresizingMaskIntoConstraints = false
    container.addSubview(stack)
    let safe = container.safeAreaLayoutGuide
    NSLayoutConstraint.activate([
      stack.leadingAnchor.constraint(equalTo: safe.leadingAnchor, constant: 12),
      stack.trailingAnchor.constraint(equalTo: safe.trailingAnchor, constant: -12),
      stack.topAnchor.constraint(equalTo: safe.topAnchor, constant: 8),
      stack.bottomAnchor.constraint(equalTo: safe.bottomAnchor, constant: -8),
    ])
  }

  func sceneActive(_ value: Bool) {
    active = value
    updateClock()
  }

  private func updateClock() {
    guard active, !showingMaps, run != nil else {
      link?.invalidate()
      link = nil
      if let run { drift_pause(run.handle) }
      return
    }
    guard link == nil else { return }
    let display = CADisplayLink(target: self, selector: #selector(frame(_:)))
    link = display
    display.add(to: .main, forMode: .common)
  }

  @objc private func frame(_ display: CADisplayLink) {
    guard let run, display === link else { return }
    let next = drift_step(run.handle, UInt64(display.targetTimestamp * 1_000_000_000))
    guard tick != next else { return }
    tick = next
    map.publish(run.handle)
    status.text = "Tick \(tick)"
  }

  @objc private func start() { startLevel(0) }

  private func startLevel(_ level: Int) {
    let session = LiveRun(level: level)
    run = session
    tick = 0
    status.text = "Tick 0"
    map.publish(session.handle)
    play.isHidden = true
    steer.isEnabled = true
    updateClock()
  }

  @objc private func press() {
    if let run, active, !showingMaps { drift_right(run.handle, true) }
  }

  @objc private func release() {
    if let run { drift_right(run.handle, false) }
  }

  @objc private func openMaps() {
    guard !showingMaps else { return }
    showingMaps = true
    updateClock()
    let picker = UIViewController()
    picker.view.backgroundColor = .systemBackground
    let selector = UISegmentedControl(items: Self.levels)
    selector.selectedSegmentIndex = 0
    let preview = MapView(palette: palette)
    preview.accessibilityLabel = "Map preview"
    preview.preview(0)
    selector.addAction(
      UIAction { [weak selector, weak preview] _ in
        if let selector { preview?.preview(selector.selectedSegmentIndex) }
      }, for: .valueChanged)
    let saved = UILabel()
    saved.text = "Paused at tick \(tick)"
    saved.accessibilityIdentifier = "pausedTime"
    let playMap = UIButton(
      type: .system,
      primaryAction: UIAction(title: "Play selected map") { [weak self, weak selector] _ in
        guard let self, let selector else { return }
        let level = selector.selectedSegmentIndex
        self.dismiss(animated: true) {
          self.showingMaps = false
          self.startLevel(level)
        }
      })
    let close = UIButton(
      type: .system,
      primaryAction: UIAction(title: "Close maps") { [weak self] _ in
        self?.dismiss(animated: true) { self?.mapsClosed() }
      })
    fill(picker.view, with: [saved, selector, preview, playMap, close])
    picker.modalPresentationStyle = .pageSheet
    picker.presentationController?.delegate = self
    present(picker, animated: true)
  }

  private func mapsClosed() {
    showingMaps = false
    updateClock()
  }

  func presentationControllerDidDismiss(_ presentationController: UIPresentationController) {
    mapsClosed()
  }
}
