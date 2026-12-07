// Native iOS UIKit showcase driving `ExactSduiSessionBridge` + `ExactVectors` against
// `sdui_demo_server` (`LLP 1210.000`, `LLP 1020`).
import ExactVectors
import Foundation
import UIKit

public final class SduiDemoViewController: UIViewController {
  private let baseURL: URL
  private var bridge: ExactSduiSessionBridge?
  private let tabs = UISegmentedControl(items: ["X3RS Feed", "X3WD Widgets", "Tier 2b Jail"])
  private let contentStack = UIStackView()
  private let statusLabel = UILabel()
  private var localIslandClicks: Double = 0
  private var localIslandDraft: String = ""
  private var currentSection: String = "overview"
  private var loanValue: Double = 400_000
  private var aprValue: Double = 6.5
  private var yearsValue: Double = 30
  private weak var chartHost: UIView?
  private weak var scrubLabel: UILabel?
  private weak var mortgageSummaryLabel: UILabel?
  private weak var quizStack: UIStackView?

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
      self.loadRemoteFeed(section: self.currentSection)
    }
  }

  @objc private func tabChanged() {
    switch tabs.selectedSegmentIndex {
    case 0: loadRemoteFeed(section: currentSection)
    case 1: loadWidgets()
    default: showArtifactPreview()
    }
  }

  private func clearContent() {
    for sub in contentStack.arrangedSubviews {
      contentStack.removeArrangedSubview(sub)
      sub.removeFromSuperview()
    }
  }

  private func loadRemoteFeed(section: String) {
    currentSection = section
    statusLabel.text = "Fetching FirstParty X3RS frame (\(section))..."
    var comps = URLComponents(
      url: baseURL.appendingPathComponent("api/screen"),
      resolvingAgainstBaseURL: false
    )!
    comps.queryItems = [URLQueryItem(name: "section", value: section)]
    var req = URLRequest(url: comps.url!)
    req.setValue("application/vnd.exact.x3rs+bin", forHTTPHeaderField: "Accept")
    fetchBinary(req) { [weak self] data in
      guard let self, let bridge = self.bridge else { return }
      let rc = bridge.deliverRemoteFrame(arenaId: 1, streamId: 1, frame: data)
      self.statusLabel.text = "X3RS binary frame delivered (\(data.count) B, rc=\(rc))"
      self.renderRemoteProjection(section: section)
    }
  }

  private func triggerServerAction(_ name: String, section: String) {
    var comps = URLComponents(
      url: baseURL.appendingPathComponent("api/action"),
      resolvingAgainstBaseURL: false
    )!
    comps.queryItems = [
      URLQueryItem(name: "name", value: name),
      URLQueryItem(name: "section", value: section),
    ]
    var req = URLRequest(url: comps.url!)
    req.httpMethod = "POST"
    req.setValue("application/vnd.exact.x3rs+bin", forHTTPHeaderField: "Accept")
    fetchBinary(req) { [weak self] data in
      guard let self, let bridge = self.bridge else { return }
      let rc = bridge.deliverRemoteFrame(arenaId: 1, streamId: 1, frame: data)
      self.statusLabel.text = "Server Action '\(name)' -> X3RS (\(data.count) B, rc=\(rc))"
      self.renderRemoteProjection(section: section)
    }
  }

  private func renderRemoteProjection(section: String) {
    guard let bridge else { return }
    clearContent()

    let sectionBar = UIStackView()
    sectionBar.axis = .horizontal
    sectionBar.spacing = 8
    sectionBar.distribution = .fillEqually
    for s in ["overview", "finance", "study"] {
      sectionBar.addArrangedSubview(
        makeButton(s.capitalized, filled: s == section) { [weak self] in
          self?.loadRemoteFeed(section: s)
        }
      )
    }
    contentStack.addArrangedSubview(sectionBar)

    let saved =
      bridge.getRemoteIslandNumber(
        arenaId: 1, component: "NoteScratchpad", slot: "scratch", key: "clicks"
      ) ?? localIslandClicks
    localIslandClicks = saved

    if let textsData = bridge.copyLastTextsJson(),
      let texts = try? JSONSerialization.jsonObject(with: textsData) as? [String]
    {
      let card = makeCard(title: "Server-Driven X3RS Nodes (CoreSession)")
      for line in texts {
        let lbl = UILabel()
        lbl.numberOfLines = 0
        lbl.font = .systemFont(ofSize: 14)
        lbl.text = line
        card.addArrangedSubview(lbl)
      }
      contentStack.addArrangedSubview(card)
    }

    let islandCard = makeCard(title: "Client Island: NoteScratchpad (survives X3RS refresh)")
    let field = UITextField()
    field.borderStyle = .roundedRect
    field.placeholder = "Type local note — survives server refresh..."
    field.text = localIslandDraft
    field.addAction(
      UIAction { [weak self, weak field] _ in
        self?.localIslandDraft = field?.text ?? ""
      },
      for: .editingChanged
    )
    let islandBtn = makeButton("Local Island Clicks: \(Int(localIslandClicks))", filled: false) {
      [weak self] in
      guard let self, let bridge = self.bridge else { return }
      self.localIslandClicks += 1
      _ = bridge.setRemoteIslandNumber(
        arenaId: 1, component: "NoteScratchpad", slot: "scratch", key: "clicks",
        value: self.localIslandClicks
      )
      self.renderRemoteProjection(section: section)
    }
    islandCard.addArrangedSubview(field)
    islandCard.addArrangedSubview(islandBtn)
    contentStack.addArrangedSubview(islandCard)

    contentStack.addArrangedSubview(
      makeButton("Dispatch Server Action (+1)", filled: true) { [weak self] in
        self?.triggerServerAction("bump_counter", section: section)
      }
    )
    contentStack.addArrangedSubview(
      makeButton("Toggle Unknown Component Fallback", filled: false) { [weak self] in
        self?.triggerServerAction("toggle_unknown", section: section)
      }
    )
  }

  private func loadWidgets() {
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
          "X3WD mounted: Mortgage (\(mortgageData.count) B, rc=\(rc1)) + Quiz (\(quizData.count) B, rc=\(rc2)) — 0 fetches on interaction"
        self.renderWidgets()
      }
    }
  }

  private func renderWidgets() {
    clearContent()

    let calcCard = makeCard(title: "Mortgage Calculator + 120 Hz VectorScene Chart (X3WD)")
    let summary = UILabel()
    summary.numberOfLines = 0
    summary.font = .monospacedSystemFont(ofSize: 13, weight: .semibold)
    mortgageSummaryLabel = summary
    calcCard.addArrangedSubview(summary)

    let loanSlider = makeSlider(min: 50_000, max: 1_000_000, value: Float(loanValue)) {
      [weak self] val in
      guard let self, let bridge = self.bridge else { return }
      self.loanValue = (Double(val) / 10_000).rounded() * 10_000
      _ = bridge.setWidgetNumberCell(arenaId: 2, cellIndex: 0, value: self.loanValue)
      self.refreshMortgageUI()
    }
    let aprSlider = makeSlider(min: 3.0, max: 10.0, value: Float(aprValue)) { [weak self] val in
      guard let self, let bridge = self.bridge else { return }
      self.aprValue = (Double(val) * 4).rounded() / 4
      _ = bridge.setWidgetNumberCell(arenaId: 2, cellIndex: 1, value: self.aprValue)
      self.refreshMortgageUI()
    }
    let yearsSlider = makeSlider(min: 10, max: 30, value: Float(yearsValue)) { [weak self] val in
      guard let self, let bridge = self.bridge else { return }
      self.yearsValue = (Double(val) / 5).rounded() * 5
      _ = bridge.setWidgetNumberCell(arenaId: 2, cellIndex: 2, value: self.yearsValue)
      self.refreshMortgageUI()
    }
    calcCard.addArrangedSubview(loanSlider)
    calcCard.addArrangedSubview(aprSlider)
    calcCard.addArrangedSubview(yearsSlider)

    let scrub = UILabel()
    scrub.font = .monospacedSystemFont(ofSize: 12, weight: .regular)
    scrub.textColor = .secondaryLabel
    scrub.text = "Touch & drag chart below for 120 Hz Core Animation scrub reticle."
    scrubLabel = scrub
    calcCard.addArrangedSubview(scrub)

    let host = UIView()
    host.heightAnchor.constraint(equalToConstant: 210).isActive = true
    host.layer.cornerRadius = 10
    host.backgroundColor = .tertiarySystemBackground
    chartHost = host
    calcCard.addArrangedSubview(host)
    contentStack.addArrangedSubview(calcCard)

    let quizCard = makeCard(title: "Interactive SDUI Quiz (X3WD State Cells)")
    quizStack = quizCard
    contentStack.addArrangedSubview(quizCard)

    refreshMortgageUI()
    refreshQuizUI()
  }

  private func refreshMortgageUI() {
    guard let bridge else { return }
    _ = bridge.setWidgetNumberCell(arenaId: 2, cellIndex: 0, value: loanValue)
    if let textsData = bridge.copyLastTextsJson(),
      let texts = try? JSONSerialization.jsonObject(with: textsData) as? [String]
    {
      mortgageSummaryLabel?.text = texts.joined(separator: "\n")
    }
    guard let host = chartHost else { return }
    for subview in host.subviews {
      subview.removeFromSuperview()
    }
    if let record = try? bridge.lowerChartVector(
      arenaId: 2, chartIndex: 0, size: CGSize(width: 340, height: 200)
    ) {
      let vectorView = VectorView(record: record)
      vectorView.frame = host.bounds
      vectorView.autoresizingMask = [.flexibleWidth, .flexibleHeight]
      vectorView.onScrub = { [weak self] target in
        if let target {
          self?.scrubLabel?.text = "Scrubbing \(target.label) (0 engine wakes)"
        }
      }
      host.addSubview(vectorView)
    }
  }

  private func refreshQuizUI() {
    guard let bridge, let card = quizStack else { return }
    for sub in card.arrangedSubviews.dropFirst() {
      card.removeArrangedSubview(sub)
      sub.removeFromSuperview()
    }
    // Read quiz state via press or projected scene JSON.
    let status = UILabel()
    status.numberOfLines = 0
    status.font = .systemFont(ofSize: 14)
    if let sceneData = bridge.copyProjectedSceneJson(),
      let obj = try? JSONSerialization.jsonObject(with: sceneData) as? [String: Any],
      let nodes = obj["nodes"] as? [[String: Any]]
    {
      let visibleTexts = nodes.compactMap { node -> String? in
        guard (node["visible"] as? Bool) != false else { return nil }
        return (node["text"] as? String) ?? (node["label"] as? String)
      }
      if !visibleTexts.isEmpty {
        status.text = visibleTexts.joined(separator: "\n")
      }
    }
    if (status.text ?? "").isEmpty {
      status.text = "Tap Choice A or B to advance the zero-JS X3WD quiz."
    }
    card.addArrangedSubview(status)

    let row = UIStackView()
    row.axis = .horizontal
    row.spacing = 8
    row.distribution = .fillEqually
    row.addArrangedSubview(
      makeButton("Choose A", filled: true) { [weak self] in
        guard let self, let bridge = self.bridge else { return }
        _ = bridge.pressWidgetNode(arenaId: 3, nodeIndex: 2, userGesture: true)
        self.refreshQuizUI()
      }
    )
    row.addArrangedSubview(
      makeButton("Choose B", filled: true) { [weak self] in
        guard let self, let bridge = self.bridge else { return }
        _ = bridge.pressWidgetNode(arenaId: 3, nodeIndex: 3, userGesture: true)
        self.refreshQuizUI()
      }
    )
    row.addArrangedSubview(
      makeButton("Reset", filled: false) { [weak self] in
        guard let self, let bridge = self.bridge else { return }
        _ = bridge.pressWidgetNode(arenaId: 3, nodeIndex: 6, userGesture: true)
        self.refreshQuizUI()
      }
    )
    card.addArrangedSubview(row)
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

  private func makeSlider(
    min: Float, max: Float, value: Float, onChange: @escaping (Float) -> Void
  ) -> UISlider {
    let slider = UISlider()
    slider.minimumValue = min
    slider.maximumValue = max
    slider.value = value
    slider.addAction(
      UIAction { [weak slider] _ in
        if let slider { onChange(slider.value) }
      },
      for: .valueChanged
    )
    return slider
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
