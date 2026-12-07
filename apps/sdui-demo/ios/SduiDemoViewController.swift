// Native iOS UIKit showcase driving `ExactSduiSessionBridge` + `ExactSduiTreeView` + `ExactVectors`
// against `sdui_demo_server` (`LLP 1210.000`, `LLP 1219.002`, `LLP 1020`).
// Zero hardcoded sliders or quiz buttons: Tab 1 (X3RS) and Tab 2 (X3WD) are 100% server-driven.
import ExactVectors
import Foundation
import UIKit

public final class SduiDemoViewController: UIViewController {
  private let baseURL: URL
  private var bridge: ExactSduiSessionBridge?
  private let tabs = UISegmentedControl(items: ["X3RS Feed", "X3WD Widgets", "Tier 2b Jail"])
  private let contentStack = UIStackView()
  private let statusLabel = UILabel()
  private var currentSection: String = "overview"
  private var streamId: UInt64 = 0
  private var localIslandClicks: Double = 0

  private var remoteTreeView: ExactSduiTreeView?
  private var mortgageTreeView: ExactSduiTreeView?
  private var quizTreeView: ExactSduiTreeView?

  public init(baseURL: URL = URL(string: "http://127.0.0.1:8787")!) {
    self.baseURL = baseURL
    super.init(nibName: nil, bundle: nil)
  }

  @available(*, unavailable)
  required init?(coder: NSCoder) {
    fatalError("init(coder:) is unsupported")
  }

  public override func viewDidLoad() {
    super.viewDidLoad()
    title = "Exact SDUI Showcase"
    view.backgroundColor = .systemBackground

    tabs.selectedSegmentIndex = 0
    tabs.addTarget(self, action: #selector(tabChanged), for: .valueChanged)

    statusLabel.font = .monospacedSystemFont(ofSize: 12, weight: .medium)
    statusLabel.textColor = .secondaryLabel
    statusLabel.numberOfLines = 0
    statusLabel.text = "Connecting to \(baseURL.absoluteString)..."

    contentStack.axis = .vertical
    contentStack.spacing = 12

    let scroll = UIScrollView()
    scroll.translatesAutoresizingMaskIntoConstraints = false
    let container = UIStackView(arrangedSubviews: [tabs, statusLabel, contentStack])
    container.axis = .vertical
    container.spacing = 14
    container.translatesAutoresizingMaskIntoConstraints = false
    scroll.addSubview(container)
    view.addSubview(scroll)

    NSLayoutConstraint.activate([
      scroll.topAnchor.constraint(equalTo: view.safeAreaLayoutGuide.topAnchor),
      scroll.leadingAnchor.constraint(equalTo: view.leadingAnchor),
      scroll.trailingAnchor.constraint(equalTo: view.trailingAnchor),
      scroll.bottomAnchor.constraint(equalTo: view.bottomAnchor),
      container.topAnchor.constraint(equalTo: scroll.topAnchor, constant: 16),
      container.leadingAnchor.constraint(equalTo: scroll.leadingAnchor, constant: 16),
      container.trailingAnchor.constraint(equalTo: scroll.trailingAnchor, constant: -16),
      container.bottomAnchor.constraint(equalTo: scroll.bottomAnchor, constant: -24),
      container.widthAnchor.constraint(equalTo: scroll.widthAnchor, constant: -32),
    ])

    bootstrapSession()
  }

  private func bootstrapSession() {
    let req = URLRequest(url: baseURL.appendingPathComponent("api/meta"))
    fetchBinary(req) { [weak self] data in
      guard let self else { return }
      var digest: UInt64 = 0
      if let obj = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
        let str = obj["envelopeDigest"] as? String,
        let parsed = UInt64(str)
      {
        digest = parsed
      }
      let height = self.view.window?.bounds.height ?? 852
      let b = ExactSduiSessionBridge(sessionId: 1, envelopeDigest: digest, viewportHeight: height)
      _ = b.registerComponent("NoteScratchpad")
      _ = b.registerAction("bump_counter")
      _ = b.registerAction("refresh_feed")
      _ = b.registerAction("toggle_unknown")
      self.bridge = b

      let remote = ExactSduiTreeView(profile: .firstParty, bridge: b, arenaId: 1)
      remote.registerIsland(component: "NoteScratchpad", slot: "scratch") { [weak self] in
        self?.buildNoteScratchpadIsland() ?? ExactSduiIslandHost(rootView: UIView())
      }
      remote.onServerAction = { [weak self] actionName, button in
        self?.triggerServerAction(actionName, button: button)
      }
      self.remoteTreeView = remote

      self.mortgageTreeView = ExactSduiTreeView(profile: .sandboxed, bridge: b, arenaId: 2)
      self.quizTreeView = ExactSduiTreeView(profile: .sandboxed, bridge: b, arenaId: 3)

      self.mountRemoteTab()
    }
  }

  private func buildNoteScratchpadIsland() -> ExactSduiIslandHost {
    let card = makeCard(title: "Client Island: NoteScratchpad (survives X3RS refreshes)")
    let slotBox = UIStackView()
    slotBox.axis = .vertical
    slotBox.spacing = 6
    let field = UITextField()
    field.borderStyle = .roundedRect
    field.placeholder = "Type local note — survives server refresh..."
    let btn = makeButton("Local Island Clicks: 0", filled: false) {}
    btn.addAction(
      UIAction { [weak self, weak btn] _ in
        guard let self, let bridge = self.bridge else { return }
        self.localIslandClicks += 1
        _ = bridge.setRemoteIslandNumber(
          arenaId: 1, component: "NoteScratchpad", slot: "scratch", key: "clicks",
          value: self.localIslandClicks
        )
        var cfg = btn?.configuration ?? UIButton.Configuration.tinted()
        cfg.title = "Local Island Clicks: \(Int(self.localIslandClicks))"
        btn?.configuration = cfg
      },
      for: .touchUpInside
    )
    card.addArrangedSubview(slotBox)
    card.addArrangedSubview(field)
    card.addArrangedSubview(btn)
    return ExactSduiIslandHost(rootView: card, slotContainer: slotBox)
  }

  @objc private func tabChanged() {
    switch tabs.selectedSegmentIndex {
    case 0: mountRemoteTab()
    case 1: loadWidgetsTab()
    default: showArtifactPreview()
    }
  }

  private func clearContent() {
    for sub in contentStack.arrangedSubviews {
      contentStack.removeArrangedSubview(sub)
      sub.removeFromSuperview()
    }
  }

  private func mountRemoteTab() {
    clearContent()
    let sectionBar = UIStackView()
    sectionBar.axis = .horizontal
    sectionBar.spacing = 8
    sectionBar.distribution = .fillEqually
    for s in ["overview", "finance", "study"] {
      sectionBar.addArrangedSubview(
        makeButton(s.capitalized, filled: s == currentSection) { [weak self] in
          self?.currentSection = s
          self?.mountRemoteTab()
        }
      )
    }
    contentStack.addArrangedSubview(sectionBar)
    if let remoteTreeView {
      contentStack.addArrangedSubview(remoteTreeView)
    }
    loadRemoteFeed(section: currentSection)
  }

  private func loadRemoteFeed(section: String) {
    statusLabel.text = "Streaming FirstParty X3RS (\(section))..."
    var comps = URLComponents(
      url: baseURL.appendingPathComponent("api/screen"),
      resolvingAgainstBaseURL: false
    )!
    comps.queryItems = [URLQueryItem(name: "section", value: section)]
    var req = URLRequest(url: comps.url!)
    req.setValue("application/vnd.exact.x3rs+stream", forHTTPHeaderField: "Accept")
    fetchBinary(req) { [weak self] data in
      guard let self, let bridge = self.bridge, let tree = self.remoteTreeView else { return }
      self.streamId += 1
      let rc = bridge.deliverRemoteStream(arenaId: 1, streamId: self.streamId, stream: data)
      self.statusLabel.text = "X3RS stream delivered (\(data.count) B, rc=\(rc))"
      tree.refreshFromBridge()
    }
  }

  private func triggerServerAction(_ name: String, button: UIButton) {
    button.isEnabled = false
    var comps = URLComponents(
      url: baseURL.appendingPathComponent("api/action"),
      resolvingAgainstBaseURL: false
    )!
    comps.queryItems = [
      URLQueryItem(name: "name", value: name),
      URLQueryItem(name: "section", value: currentSection),
    ]
    var req = URLRequest(url: comps.url!)
    req.httpMethod = "POST"
    req.setValue("application/vnd.exact.x3rs+stream", forHTTPHeaderField: "Accept")
    if let skel = remoteTreeView?.skeletonId, !skel.isEmpty {
      req.setValue(skel, forHTTPHeaderField: "X-Exact-Skeleton-Id")
    }
    fetchBinary(req) { [weak self, weak button] data in
      defer { button?.isEnabled = true }
      guard let self, let bridge = self.bridge, let tree = self.remoteTreeView else { return }
      self.streamId += 1
      let rc = bridge.deliverRemoteStream(arenaId: 1, streamId: self.streamId, stream: data)
      self.statusLabel.text = "Server Action '\(name)' -> X3RS stream (\(data.count) B, rc=\(rc))"
      tree.refreshFromBridge()
    }
  }

  private func loadWidgetsTab() {
    clearContent()
    statusLabel.text = "Fetching Sandboxed X3WD Mortgage + Quiz frames..."
    let req1 = URLRequest(url: baseURL.appendingPathComponent("api/widget/mortgage"))
    fetchBinary(req1) { [weak self] mortgageData in
      guard let self, let bridge = self.bridge else { return }
      let rc1 = bridge.mountSandboxedWidget(
        arenaId: 2, messageId: 1, widgetHash: 0x1210, frame: mortgageData,
        fallback: "Mortgage unavailable"
      )
      let req2 = URLRequest(url: self.baseURL.appendingPathComponent("api/widget/quiz"))
      self.fetchBinary(req2) { [weak self] quizData in
        guard let self, let bridge = self.bridge else { return }
        let rc2 = bridge.mountSandboxedWidget(
          arenaId: 3, messageId: 2, widgetHash: 0x1211, frame: quizData,
          fallback: "Quiz unavailable"
        )
        self.statusLabel.text =
          "X3WD mounted via ExactSduiTreeView: Mortgage (\(mortgageData.count) B, rc=\(rc1)) + Quiz (\(quizData.count) B, rc=\(rc2))"
        self.clearContent()
        if let mortgageTree = self.mortgageTreeView {
          let card = self.makeCard(title: "Mortgage Calculator + 120 Hz Chart (Server-Driven X3WD)")
          card.addArrangedSubview(mortgageTree)
          self.contentStack.addArrangedSubview(card)
          mortgageTree.refreshFromBridge()
        }
        if let quizTree = self.quizTreeView {
          let card = self.makeCard(title: "Interactive SDUI Quiz (Server-Driven X3WD)")
          card.addArrangedSubview(quizTree)
          self.contentStack.addArrangedSubview(card)
          quizTree.refreshFromBridge()
        }
      }
    }
  }

  private func showArtifactPreview() {
    clearContent()
    statusLabel.text = "Tier 2b Artifact Preview Card (0 live WKWebViews in hierarchy)."
    let card = makeCard(title: "Orbital Double-Pendulum Sandbox (LLP 1020)")
    let desc = UILabel()
    desc.numberOfLines = 0
    desc.font = .systemFont(ofSize: 14)
    desc.text =
      "Opens one ephemeral WKWebView inside a .medium()/.large() detent sheet with nonPersistent() storage, compiled WKContentRuleList blocking '.*', dedicated WKContentWorld, and <= 4 KiB main-frame WidgetEvents."
    card.addArrangedSubview(desc)
    card.addArrangedSubview(
      makeButton("Open Jailed WKWebView Detent Sheet", filled: true) { [weak self] in
        guard let self, let bridge = self.bridge else { return }
        let req = URLRequest(url: self.baseURL.appendingPathComponent("api/artifact/html"))
        self.fetchBinary(req) { [weak self] data in
          guard let self, let html = String(data: data, encoding: .utf8) else { return }
          bridge.presentArtifactSheet(
            from: self, artifactId: "pendulum", html: html, largeDetent: false
          ) { [weak self] eventJson in
            self?.statusLabel.text = "Verified <= 4 KiB WidgetEvent: \(eventJson)"
          }
        }
      }
    )
    contentStack.addArrangedSubview(card)
  }

  private func makeCard(title: String) -> UIStackView {
    let stack = UIStackView()
    stack.axis = .vertical
    stack.spacing = 8
    stack.isLayoutMarginsRelativeArrangement = true
    stack.directionalLayoutMargins = NSDirectionalEdgeInsets(
      top: 12, leading: 12, bottom: 12, trailing: 12
    )
    stack.backgroundColor = .secondarySystemBackground
    stack.layer.cornerRadius = 12
    let heading = UILabel()
    heading.font = .systemFont(ofSize: 15, weight: .semibold)
    heading.numberOfLines = 0
    heading.text = title
    stack.addArrangedSubview(heading)
    return stack
  }

  private func makeButton(
    _ title: String, filled: Bool, action: @escaping () -> Void
  ) -> UIButton {
    var cfg = filled ? UIButton.Configuration.filled() : UIButton.Configuration.tinted()
    cfg.title = title
    return UIButton(configuration: cfg, primaryAction: UIAction { _ in action() })
  }

  private func fetchBinary(_ request: URLRequest, completion: @escaping (Data) -> Void) {
    URLSession.shared.dataTask(with: request) { data, _, err in
      DispatchQueue.main.async {
        if let data {
          completion(data)
        } else if let err {
          self.statusLabel.text = "Network error: \(err.localizedDescription)"
        }
      }
    }.resume()
  }
}
