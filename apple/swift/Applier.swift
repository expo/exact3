import UIKit

@inline(never)
func loadBundledPlan() throws -> Data {
  guard let url = Bundle.main.url(forResource: "hello", withExtension: "plan") else {
    throw NSError(domain: "embed a compiled plan; rebuild the bundle", code: 1)
  }
  return try Data(contentsOf: url)
}

func measureText(
  _ bytes: UnsafePointer<UInt8>?,
  _ count: Int,
  _ size: Float,
  _ width: Float,
  _ output: UnsafeMutablePointer<ExactSceneMetrics>?
) {
  guard let bytes = bytes, let output = output else { return }
  let font = UIFont.preferredFont(forTextStyle: .body).withSize(CGFloat(size))
  let label = UILabel()
  label.font = font
  label.numberOfLines = 0
  label.text = String(decoding: UnsafeBufferPointer(start: bytes, count: count), as: UTF8.self)
  let measured = label.sizeThatFits(
    CGSize(width: CGFloat(width), height: .greatestFiniteMagnitude)
  )
  output.pointee = ExactSceneMetrics(
    width: Float(ceil(measured.width)),
    height: Float(ceil(measured.height)),
    baseline: Float(font.ascender)
  )
}

final class SessionView: UIView {
  let identity: UInt64
  private(set) var session: UnsafeMutableRawPointer?
  var snapshot: Snapshot? = Snapshot()
  var views: [UInt32: UIView] = [:]
  #if TEST_IDENTIFIERS
    var testIdentifiers = TestIdentifiers()
  #endif
  #if APPEARANCE
    var layers: [UInt32: CALayer] = [:]
  #endif
  #if COLOUR_SCOPES
    var installedColourScopes = Set<UInt32>()
  #endif
  var failure: UILabel?
  #if CANVAS
    let canvasBudget = CanvasBackingBudget()
  #endif
  #if CANVAS_DEVELOPMENT
    var canvasVisits = 0
    var canvasRootVisits = 0
    var canvasViewUpdates = 0
    var canvasWork = CanvasView.Work()
  #endif
  #if NAVIGATION
    var navigation: [UInt32: UINavigationController] = [:]
    var controllers: [UInt64: UIViewController] = [:]
    var installing = false
    #if BACK_GUARDS
      var departingLayers: Set<CALayer> = []
      var pendingGuardedPops: [UInt32: UIViewController] = [:]
    #endif
    #if ROUTED_PAINT
      var navigationAncestors: [UInt32: Set<UInt32>] = [:]
    #endif
  #endif
  var acknowledgement: CFRunLoopObserver?
  #if DIALOG_COMMANDS
    var heldDialogPresses: [() -> Void] = []
  #endif
  #if RESIDENT && (DIALOG_COMMANDS || BACK_GUARDS)
    var dialogFeatures = 0
    var usesDialogCommands: Bool { (dialogFeatures & 1) != 0 }
    var usesBackGuards: Bool { (dialogFeatures & 2) != 0 }
    var usesNativeDialogInvokers: Bool { (dialogFeatures & 4) != 0 }
    let dialogWitness = argument("--dialog-command-witness")
  #endif
  #if AUTHORED_INERT && RESIDENT && !CANVAS
    let authoredInert = Bundle.main.object(forInfoDictionaryKey: "ExactAuthoredInert") as? Bool
  #endif
  #if FIELD
    var fieldValues: [UInt32: String] = [:]
    var dirtyFields: [UInt32: String?] = [:]
    #if DEVELOPMENT
      var privateFieldCaptures: Set<UInt32> = []
    #endif
    #if FIELD_CHANGE && (CAPTURED_SHOWN || CANVAS_FIELD_EVENTS)
      var changeDrafts: [UInt32: FieldChangeDraft] = [:]
    #endif
    var composingFields: [UInt32: FieldComposition] = [:]
    #if FIELD_KEYS
      var heldKeys: [UIKeyboardHIDUsage: UInt32] = [:]
    #endif
    var postedRuns = 0
  #endif
  #if REPORTS
    let reports = ScrollReports()
  #endif
  #if CLOCK
    let wake = Wake()
  #endif
  #if TRANSPORT
    var transport: TransportOwner?
  #endif
  #if ACCEPTANCE
    var acceptanceSuites: [AnyObject] = []
    func acceptanceSuite<T: AnyObject>(_: T.Type) -> T? {
      acceptanceSuites.first { $0 is T } as? T
    }
  #endif
  var viewport = CGSize.zero
  var font = Float(UIFont.preferredFont(forTextStyle: .body).pointSize)
  var bodyFont: UIFont?, typographyCache: AnyObject?
  var inkCache: [UInt64: UIColor] = [:], mountedRoots: [UInt32] = []
  #if VIEWPORT
    var viewportInsets = UIEdgeInsets.zero
    var viewportUpdatePending = false
  #endif
  #if SCROLL && VIEWPORT
    var scrollInsets = ViewportScrollInsets()
  #endif
  #if DEVELOPMENT
    var workHistory: [[String: Any]] = []
    var workFailures: [String] = []
    var refusedChanges = 0
    var pressSink: ((ExactSceneTarget) -> Void)?
    var textSink: ((ExactSceneTarget) -> Void)?
    var backSink: ((UInt32) -> Void)?
    var revisionWork: [String: [UInt32]] = [:]
    #if COLOUR_SCOPES
      var scopeTraversals: [Int] = []
    #endif
    var operationWork: [String: Int] = [:]
    var navigationTrace: [[String: Any]] = []
    func countCompletionVerdictReads(_ count: Int) {
      operationWork["field-verdict-reads", default: 0] += count
    }
    var afterPresentation: (() -> Void)?
    var presentationIsSettled: Bool {
      #if RESIDENT && CANVAS && IMAGES
        acknowledgement == nil && nextOpenFrame == nil
      #else
        acknowledgement == nil
      #endif
    }
    var seedOverride: String?
    var seed: String { seedOverride ?? argument("--applier-seed") ?? "" }
  #endif
  #if RESIDENT
    var hostStarted = false
    var nextOpenFrame: OpenPresentation?
    let hostWitness = HostWitness()
  #endif
  #if VECTORS
    var vectorCatalogue: VectorCatalogue?
  #endif
  #if IMAGES
    let imageLoader = ImageLoader()
    var pendingImageSizes: [UInt32: (ExactSceneNaturalImageSize, String)] = [:]
    var imageSizePosted = false
    #if RESIDENT
      var heldImageReport: (ExactSceneNaturalImageSize, String)?
    #endif
    #if DEVELOPMENT
      var imageBatch: [String: Any] = [:]
      var configuredImages: [UInt32] = []
    #endif
  #endif
  #if ACCESSIBILITY
    var accessObjects: [UInt32: (UInt32, UIAccessibilityElement)] = [:]
    var presentedStates: [UInt32: UInt32] = [:]
    var openModal: UInt32?
    #if DEVELOPMENT
      var announcements: [[String: Any]] = []
    #endif
  #endif
  #if ALERTS
    lazy var dialogues = DialogHost(self)
    #if FIELD
      var adoptedPromptFields: Set<UInt32> = []
      func adoptPromptField(_ id: UInt32, _ field: UITextField) {
        #if ACCESSIBILITY_HIDDEN || PROMPT_FIELDS
          field.accessibilityElementsHidden =
            !seeded("prompt-loses-hidden") && views[id]?.accessibilityElementsHidden == true
        #endif
        if let replaced = views[id] as? UITextField { retireField(id, replaced) }
        views[id]?.removeFromSuperview()
        views[id] = field
        field.tag = Int(id)
        adoptedPromptFields.insert(id)
        installField(field)
        fieldFace(id)
        if let node = snapshot?.node(id) { updateHover(field, node) }
        updateTestIdentifier(id)
      }
    #endif
  #endif

  var objectIDs: Set<UInt32> {
    #if APPEARANCE
      return Set(views.keys).union(layers.keys)
    #else
      return Set(views.keys)
    #endif
  }

  #if APPEARANCE
    override func hitTest(_ point: CGPoint, with event: UIEvent?) -> UIView? {
      sceneHit(self, point, event)
    }
  #endif

  func seeded(_ name: String) -> Bool {
    #if DEVELOPMENT
      return seed == name
    #else
      return false
    #endif
  }

  init(frame: CGRect, identity: UInt64, openAtCreation: Bool = true) {
    self.identity = identity
    super.init(frame: frame)
    backgroundColor = .systemBackground
    viewport = frame.size
    #if !CANVAS
      do {
        #if AUTHORED_INERT && RESIDENT
          guard authoredInert != nil else {
            throw NSError(
              domain: "missing authored inert selection; restamp the development bundle",
              code: 1
            )
          }
        #endif
        #if RESIDENT && (DIALOG_COMMANDS || BACK_GUARDS)
          guard
            let features = Bundle.main.object(forInfoDictionaryKey: "ExactDialogFeatures") as? Int,
            (0...7).contains(features)
          else {
            throw NSError(
              domain: "missing or invalid dialog selection; restamp the development bundle",
              code: 1
            )
          }
          dialogFeatures = seeded("runs-unselected-dialog-features") ? features | 3 : features
        #endif
        let bytes = try loadBundledPlan()
        #if RESIDENT
          let identity = UInt64.random(in: 1...UInt64.max)
        #endif
        guard
          let raw = bytes.withUnsafeBytes({ b in
            createAppSession(
              b.bindMemory(to: UInt8.self).baseAddress,
              b.count,
              identity,
              Float(viewport.width),
              Float(viewport.height),
              font,
              openAtCreation
            )
          })
        else {
          throw NSError(domain: "session creation refused; inspect the app log", code: 1)
        }
        var committed = false
        defer { if !committed { exact_session_free(raw) } }
        func rawError() -> String { stringBytes { exact_session_error(raw, $0) } }
        #if DEVELOPMENT
          guard let table = Bundle.main.url(forResource: "hello", withExtension: "sites") else {
            throw NSError(
              domain: "embed the development site table; rebuild the bundle",
              code: 1
            )
          }
          let sites = try Data(contentsOf: table)
          if !sites.withUnsafeBytes({
            exact_session_development_sites(
              raw,
              $0.bindMemory(to: UInt8.self).baseAddress,
              $0.count
            )
          }) {
            throw NSError(domain: rawError(), code: 1)
          }
        #endif
        #if NOTES && !RESIDENT
          if !CommandLine.arguments.contains("--notes-suite") {
            guard let url = Bundle.main.url(forResource: "fixtures", withExtension: "json") else {
              throw NSError(domain: "embed fixtures.json; rebuild the bundle", code: 1)
            }
            let fixtures = try Data(contentsOf: url)
            let ok = fixtures.withUnsafeBytes { b in
              exact_session_fixtures(
                raw,
                b.bindMemory(to: UInt8.self).baseAddress,
                b.count
              )
            }
            if !ok { throw NSError(domain: rawError(), code: 1) }
          }
        #endif
        #if FIELD_POLICY || FIELD_KEYS || HOVER
          guard installAppInputs(raw) else { throw NSError(domain: rawError(), code: 1) }
        #endif
        #if CLOCK && !RESIDENT && !CANVAS
          if openAtCreation {
            guard exact_session_live_clock(raw, { hostNow() }) else {
              throw NSError(domain: rawError(), code: 1)
            }
            wake.live = true
          }
        #endif
        session = raw
        committed = true
        #if !VIEWPORT
          if openAtCreation { take() }
        #endif
      } catch { refuse(String(describing: error)) }
    #endif
  }

  #if NAVIGATION || DOCUMENT_HEAD || CANVAS
    override func didMoveToWindow() {
      super.didMoveToWindow()
      #if CANVAS
        if window != nil, session == nil, failure == nil {
          do {
            let raw = try makeMountedCanvasSession()
            var committed = false
            defer { if !committed { exact_session_free(raw) } }
            #if FIELD_POLICY || FIELD_KEYS || HOVER
              guard installAppInputs(raw) else {
                throw NSError(domain: stringBytes { exact_session_error(raw, $0) }, code: 1)
              }
            #endif
            session = raw
            committed = true
            #if !VIEWPORT
              take()
            #endif
          } catch { refuse(String(describing: error)) }
        }
      #endif
      if snapshot?.header.revision != 0 { presentDocumentTitle() }
      #if NAVIGATION
        var responder: UIResponder? = next
        while responder != nil && !(responder is UIViewController) { responder = responder?.next }
        if let owner = responder as? UIViewController {
          for nav in navigation.values where nav.parent == nil {
            owner.addChild(nav)
            nav.didMove(toParent: owner)
          }
        }
      #endif
    }
  #endif

  #if DEVELOPMENT || ACCEPTANCE
    init(frame: CGRect, holding: Snapshot) {
      identity = 1
      snapshot = holding
      mountedRoots = holding.all.filter { holding.parent($0) < 0 }
      super.init(frame: frame)
    }
  #endif

  required init?(coder: NSCoder) { preconditionFailure("create a session with a viewport") }

  deinit { dispose() }

  var contentRect: CGRect {
    #if VIEWPORT
      if viewportCover { return bounds }
    #endif
    #if NAV_CHROME
      if let rect = nativeContentRect { return rect }
    #endif
    #if NAVIGATION
      if let c = navigation.sorted(by: { $0.key < $1.key }).first?.value.topViewController {
        return c.view.convert(c.view.safeAreaLayoutGuide.layoutFrame, to: self)
      }
    #endif
    return bounds
  }

  override func traitCollectionDidChange(_ previous: UITraitCollection?) {
    super.traitCollectionDidChange(previous)
    (bodyFont, typographyCache, inkCache) = (nil, nil, [:])
    for (id, view) in views {
      if let label = view as? UILabel {
        label.font = platformFont(id)
        #if TYPOGRAPHY
          styleText(label, id)
        #endif
      }
    }
    for id in views.keys { controlFace(id) }
    #if CANVAS && COLOUR_SCOPES
      if traitCollection.hasDifferentColorAppearance(comparedTo: previous) {
        DispatchQueue.main.async { [weak self] in self?.refreshAppearance() }
      } else {
        refreshAppearance()
      }
      setNeedsLayout()
    #else
      refreshAppearance()
      setNeedsLayout()
    #endif
    #if CANVAS
      if traitCollection.hasDifferentColorAppearance(comparedTo: previous), let session,
        exact_canvas_appearance(session, traitCollection.userInterfaceStyle == .dark)
      {
        take()
      }
    #endif
    #if ROUTED_PAINT
      if traitCollection.hasDifferentColorAppearance(comparedTo: previous) {
        navigationAncestors.removeAll()
        layoutEntries()
      }
    #endif
    refreshImages()
  }

  override func layoutSubviews() {
    super.layoutSubviews()
    _ = resize(frame)
  }

  #if VIEWPORT
    // https://developer.apple.com/documentation/uikit/uiview/safeareainsetsdidchange()
    override func safeAreaInsetsDidChange() {
      super.safeAreaInsetsDidChange()
      scheduleViewportUpdate()
    }
  #endif

  func resize(_ frame: CGRect) -> Bool {
    let changed = frame != self.frame
    if changed { self.frame = frame }
    #if NAVIGATION
      #if ROUTED_PAINT
        if changed { navigationAncestors.removeAll() }
      #endif
      if !navigation.isEmpty { layoutEntries() }
    #endif
    #if RESIDENT
      // The listener sized the first scene.
      guard hostStarted && (snapshot?.header.revision ?? 0) > 0 else { return changed }
    #endif
    #if VIEWPORT
      scheduleViewportUpdate()
      return changed
    #else
      let font = Float(
        UIFont.preferredFont(forTextStyle: .body, compatibleWith: traitCollection).pointSize
      )
      let size = contentRect.size
      guard size.width > 0 && size.height > 0, size != viewport || font != self.font,
        let session = session
      else { return changed }
      viewport = size
      self.font = font
      if exact_session_resize(session, Float(size.width), Float(size.height), font) {
        take()
      } else {
        refuse(sessionError())
      }
      return true
    #endif
  }

  func sessionError() -> String {
    guard let session = session else { return "session closed; recreate it" }
    return stringBytes { exact_session_error(session, $0) }
  }

  func worked(_ kind: String, _ id: UInt32) {
    #if CANVAS_DEVELOPMENT
      if kind == "updated" { canvasViewUpdates += 1 }
    #endif
    #if DEVELOPMENT
      revisionWork[kind, default: []].append(id)
      if argument("--navigation-walk") != nil {
        operationWork[kind, default: 0] += 1
        if kind == "navigation-insert" { operationWork["navigation-insert-\(id)", default: 0] += 1 }
      }
    #endif
  }

  override var accessibilityElements: [Any]? {
    get { rootAccessibility { accessibleContent(nil) } }
    set { super.accessibilityElements = newValue }
  }

  #if TEST_IDENTIFIERS
    @available(iOS 17.0, *)
    override var automationElements: [Any]? {
      get { rootAutomationList(rootAccessibility { accessibleContent(nil, forAutomation: true) }) }
      set { super.automationElements = newValue }
    }
  #endif

  func open(_ location: String, launching: Bool = false) {
    guard let session else { return }
    #if CLOCK && !RESIDENT
      if !wake.live {
        guard exact_session_live_clock(session, { hostNow() }) else {
          return refuse(sessionError())
        }
        wake.live = true
      }
    #endif
    let bytes = Array(location.utf8)
    let opened = bytes.withUnsafeBufferPointer {
      exact_session_open(session, $0.baseAddress, $0.count)
    }
    let refusal = opened ? nil : sessionError()
    if let refusal {
      if launching {
        let root: StaticString = "/"
        guard exact_session_open(session, root.utf8Start, root.utf8CodeUnitCount)
        else { return refuse(refusal) }
      } else {
        #if VIEWPORT
          if snapshot?.header.revision != 0 { return refuse(refusal) }
        #else
          return refuse(refusal)
        #endif
      }
    }
    if launching { pumpAppTransport(self) }
    #if VIEWPORT
      if let error = prepareOpeningViewport() { return refuse(refusal ?? error) }
      if let refusal, seeded("skip-refused-cold-frame") { return refuse(refusal) }
    #endif
    failure?.removeFromSuperview()
    failure = nil
    take()
    if let refusal { refuse(refusal) }
  }

  func refuse(_ message: String) {
    NSLog("Exact refused: %@", message)
    let label = failure ?? UILabel()
    label.text = message
    label.textColor = .label
    label.font = .preferredFont(forTextStyle: .body)
    label.numberOfLines = 0
    label.frame = bounds
    addSubview(label)
    failure = label
  }

  func dispose() {
    if let acknowledgement = acknowledgement { CFRunLoopObserverInvalidate(acknowledgement) }
    acknowledgement = nil
    fieldCompletionAcknowledged(false)
    #if DIALOG_COMMANDS
      heldDialogPresses.removeAll()
    #endif
    #if TEST_IDENTIFIERS
      exact_identifier_cursor_free(testIdentifiers.cursor)
      testIdentifiers = TestIdentifiers()
    #endif
    #if CLOCK
      wake.dispose()
    #endif
    #if REPORTS
      reports.cancel()
    #endif
    #if TRANSPORT
      transport?.close()
      transport = nil
    #endif
    #if RESIDENT
      nextOpenFrame?.finish(.refused("session closed; recreate it"))
      nextOpenFrame = nil
    #endif
    #if IMAGES
      for view in views.values { (view as? SceneImageView)?.cancelImage() }
      pendingImageSizes.removeAll()
    #endif
    #if ALERTS
      dialogues.resetRequests()
    #endif
    snapshot = nil
    if let session = session {
      exact_session_free(session)
      self.session = nil
    }
    #if FIELD
      for (id, view) in views {
        if let field = view as? UITextField { retireField(id, field) }
      }
      postedRuns = 0
    #endif
    views.values.forEach { $0.removeFromSuperview() }
    views.removeAll()
    (bodyFont, typographyCache, inkCache) = (nil, nil, [:])
    mountedRoots.removeAll()
    #if SCROLL && VIEWPORT
      scrollInsets = ViewportScrollInsets()
    #endif
    #if COLOUR_SCOPES
      installedColourScopes.removeAll()
    #endif
    #if APPEARANCE
      layers.values.forEach { $0.removeFromSuperlayer() }
      layers.removeAll()
    #endif
    #if NAVIGATION
      navigation.values.forEach {
        $0.willMove(toParent: nil)
        $0.view.removeFromSuperview()
        $0.removeFromParent()
      }
      navigation.removeAll()
      controllers.removeAll()
    #endif
  }
}
