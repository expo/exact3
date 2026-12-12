import CoreText
import UIKit

@inline(never)
func loadBundledPlan() throws -> Data {
  guard let url = Bundle.main.url(forResource: "hello", withExtension: "plan") else {
    throw NSError(domain: "embed a compiled plan; rebuild the bundle", code: 1)
  }
  return try Data(contentsOf: url)
}
func clampBaseline(_ baseline: CGFloat, height: Float) -> Float {
  let b = Float(baseline)
  guard b.isFinite, height.isFinite, height > 0 else { return 0 }
  return min(max(0, b), height)
}
func measureSingleLineCoreText(
  _ raw: UnsafeBufferPointer<UInt8>, _ font: UIFont, _ width: Float
) -> ExactSceneMetrics? {
  guard !raw.isEmpty, width > 0, !raw.contains(where: { $0 == 0x0A || $0 == 0x0D || $0 == 0x09 })
  else { return nil }
  let line = CTLineCreateWithAttributedString(
    NSAttributedString(string: String(decoding: raw, as: UTF8.self), attributes: [.font: font]))
  let w = CTLineGetTypographicBounds(line, nil, nil, nil)
  let h = Float(ceil(font.lineHeight))
  return !width.isFinite || ceil(w) + 1 <= CGFloat(width)
    ? ExactSceneMetrics(
      width: Float(ceil(w)), height: h, baseline: clampBaseline(font.ascender, height: h))
    : nil
}
func measureText(
  _ bytes: UnsafePointer<UInt8>?, _ count: Int, _ size: Float, _ width: Float,
  _ output: UnsafeMutablePointer<ExactSceneMetrics>?
) {
  guard let bytes, let output else { return }
  let (raw, font) = (
    UnsafeBufferPointer(start: bytes, count: count),
    UIFont.preferredFont(forTextStyle: .body).withSize(CGFloat(size))
  )
  if let fast = measureSingleLineCoreText(raw, font, width) {
    output.pointee = fast
    return
  }
  let label = UILabel()
  (label.font, label.numberOfLines, label.text) = (font, 0, String(decoding: raw, as: UTF8.self))
  let m = label.sizeThatFits(CGSize(width: CGFloat(width), height: .greatestFiniteMagnitude))
  let h = Float(ceil(m.height))
  output.pointee = ExactSceneMetrics(
    width: Float(ceil(m.width)), height: h, baseline: clampBaseline(font.ascender, height: h))
}
final class SessionView: UIView {
  let identity: UInt64
  var session: UnsafeMutableRawPointer?
  var snapshot: Snapshot? = Snapshot()
  var views: [UInt32: UIView] = [:]
  #if TEST_IDENTIFIERS
    var testIdentifiers = TestIdentifiers()
  #endif
  #if APPEARANCE
    var layers: [UInt32: CALayer] = [:]
    var paintCache: [ObjectIdentifier: (ExactScenePaint, CGSize, Int)] = [:]
  #endif
  #if COLOUR_SCOPES
    var installedColourScopes = Set<UInt32>()
  #endif
  var failure: UILabel?
  var orderIndex: [ObjectIdentifier: [ObjectIdentifier: Int]]?
  var orderKeeps: [ObjectIdentifier: Set<ObjectIdentifier>] = [:]
  #if CANVAS
    let canvasBudget = CanvasBackingBudget()
  #endif
  #if CANVAS_DEVELOPMENT
    var canvasVisits = 0, canvasRootVisits = 0, canvasViewUpdates = 0,
      canvasWork = CanvasView.Work()
  #endif
  #if NAVIGATION
    var navigation: [UInt32: UINavigationController] = [:],
      controllers: [UInt64: UIViewController] = [:]
    let modals = ModalChain()
    var routeDetents: [UInt32: [UISheetPresentationController.Detent]] = [:]
    var windowHost: AnyObject?
    var splitHost: AnyObject?
    var installing = false
    #if BACK_GUARDS
      var departingLayers: Set<CALayer> = [], pendingGuardedPops: [UInt32: UIViewController] = [:]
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
    var authoredInert: Bool?
  #endif
  #if FIELD
    var applyingFieldRevision = false
    var fieldValues: [UInt32: String] = [:], dirtyFields: [UInt32: String?] = [:]
    #if DEVELOPMENT
      var privateFieldCaptures: Set<UInt32> = []
    #endif
    #if FIELD_CHANGE && (CAPTURED_SHOWN || CANVAS_FIELD_EVENTS)
      var changeDrafts: [UInt32: FieldChangeDraft] = [:]
    #endif
    var composingFields: [UInt32: FieldComposition] = [:], postedRuns = 0
    #if FIELD_KEYS
      var heldKeys: [UIKeyboardHIDUsage: UInt32] = [:]
    #endif
  #endif
  #if REPORTS
    let reports = ScrollReports()
    var rowArchetypePool: [UInt32: [UIView]] = [:]
  #endif
  #if CLOCK
    let wake = Wake()
  #endif
  #if TRANSPORT
    var transport: TransportOwner?
  #endif
  #if ACCEPTANCE
    var acceptanceSuites: [AnyObject] = []
    func acceptanceSuite<T: AnyObject>(_: T.Type) -> T? { acceptanceSuites.first { $0 is T } as? T }
  #endif
  var viewport = CGSize.zero, font = Float(UIFont.preferredFont(forTextStyle: .body).pointSize)
  var bodyFont: UIFont?, typographyCache: AnyObject?, recyclePool: AnyObject?,
    inkCache: [UInt64: UIColor] = [:]
  var mountedRoots: [UInt32] = [], entryByNode: [UInt32: ExactSceneEntry] = [:],
    paintOrderNodes = Set<UInt32>()
  var accessCustom = Set<UInt32>(), containerAccess = Set<ObjectIdentifier>()
  #if VIEWPORT
    var viewportInsets = UIEdgeInsets.zero, viewportUpdatePending = false
  #endif
  #if SCROLL && VIEWPORT
    var scrollInsets = ViewportScrollInsets()
  #endif
  #if DEVELOPMENT
    var workHistory: [[String: Any]] = [], workFailures: [String] = [], refusedChanges = 0
    var pressSink: ((ExactSceneTarget) -> Void)?, textSink: ((ExactSceneTarget) -> Void)?
    var backSink: ((UInt32) -> Void)?, revisionWork: [String: [UInt32]] = [:]
    #if COLOUR_SCOPES
      var scopeTraversals: [Int] = []
    #endif
    var operationWork: [String: Int] = [:], navigationTrace: [[String: Any]] = []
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
  #endif
  #if RESIDENT
    var hostStarted = false, nextOpenFrame: OpenPresentation?, hostWitness = HostWitness()
  #endif
  #if VECTORS
    var vectorCatalogue: VectorCatalogue?
  #endif
  #if IMAGES
    let imageLoader = ImageLoader()
    var pendingImageSizes: [UInt32: (ExactSceneNaturalImageSize, String)] = [:],
      imageSizePosted = false
    #if RESIDENT
      var heldImageReport: (ExactSceneNaturalImageSize, String)?
    #endif
    #if DEVELOPMENT
      var imageBatch: [String: Any] = [:], configuredImages: [UInt32] = []
    #endif
  #endif
  #if ACCESSIBILITY
    var accessObjects: [UInt32: (UInt32, UIAccessibilityElement)] = [:],
      presentedStates: [UInt32: UInt32] = [:],
      liveRegionCadence: [UInt32: (TimeInterval, String)] = [:]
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
          field.accessibilityElementsHidden = views[id]?.accessibilityElementsHidden == true
        #endif
        if let replaced = views[id] as? UITextField { retireField(id, replaced) }
        views[id]?.removeFromSuperview()
        (views[id], field.tag) = (field, Int(id))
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
  init(
    frame: CGRect, identity: UInt64, openAtCreation: Bool = true,
    exactApp: UnsafeMutableRawPointer? = nil, isPrimary: Bool = true, rooted: Bool = false
  ) {
    self.identity = identity
    super.init(frame: frame)
    (backgroundColor, viewport) = (.systemBackground, frame.size)
    #if !CANVAS
      if defersAppSession(SessionView.self) { return }
      do {
        prepareCustomFontsHook(self)
        prepareDeliveryHost(self)
        #if RESIDENT
          let identity = UInt64.random(in: 1...UInt64.max)
        #endif
        let inAppRaw = exactApp.flatMap {
          createSessionInApp(
            $0, identity, isPrimary, rooted, Float(viewport.width), Float(viewport.height), font,
            openAtCreation)
        }
        let raw: UnsafeMutableRawPointer?
        if let inAppRaw {
          raw = inAppRaw
        } else {
          let bytes = try loadDeliveryPlan(self) ?? loadBundledPlan()
          #if RESIDENT && (DIALOG_COMMANDS || BACK_GUARDS || AUTHORED_INERT)
            let flags = bytes.withUnsafeBytes {
              exact_session_plan_flags($0.bindMemory(to: UInt8.self).baseAddress, $0.count)
            }
            #if DIALOG_COMMANDS || BACK_GUARDS
              let features = Int(flags & 7)
              dialogFeatures = features
            #endif
            #if AUTHORED_INERT
              authoredInert = flags & 8 != 0
            #endif
          #endif
          raw = bytes.withUnsafeBytes({
            createAppSession(
              $0.bindMemory(to: UInt8.self).baseAddress, $0.count, identity,
              Float(viewport.width), Float(viewport.height), font, openAtCreation)
          })
        }
        guard let raw else {
          throw NSError(domain: "session creation refused; inspect the app log", code: 1)
        }
        var committed = false
        defer { if !committed { exact_session_free(raw) } }
        func rawError() -> String { stringBytes { exact_session_error(raw, $0) } }
        #if DEVELOPMENT
          guard let table = Bundle.main.url(forResource: "hello", withExtension: "sites") else {
            throw NSError(domain: "embed the development site table; rebuild the bundle", code: 1)
          }
          let sites = try Data(contentsOf: table)
          if !sites.withUnsafeBytes({
            exact_session_development_sites(
              raw, $0.bindMemory(to: UInt8.self).baseAddress, $0.count)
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
            if !fixtures.withUnsafeBytes({
              exact_session_fixtures(raw, $0.bindMemory(to: UInt8.self).baseAddress, $0.count)
            }) {
              throw NSError(domain: rawError(), code: 1)
            }
          }
        #endif
        guard installAppInputs(raw) else { throw NSError(domain: rawError(), code: 1) }
        #if CLOCK && !RESIDENT && !CANVAS
          if openAtCreation {
            guard exact_session_live_clock(raw, { hostNow() }) else {
              throw NSError(domain: rawError(), code: 1)
            }
            wake.live = true
          }
        #endif
        (session, committed) = (raw, true)
        attachWorkerHost(self, raw)
        runTier2BenchIfNeeded(raw)
        #if !VIEWPORT
          if openAtCreation { take() }
        #endif
      } catch { refuse(String(describing: error)) }
    #endif
  }
  #if NAVIGATION || DOCUMENT_HEAD || CANVAS
    override func didMoveToWindow() {
      super.didMoveToWindow()
      updateHapticWindow(self)
      #if CANVAS
        if window != nil, session == nil, failure == nil {
          do {
            prepareDeliveryHost(self)
            let raw = try makeMountedCanvasSession()
            var committed = false
            defer { if !committed { exact_session_free(raw) } }
            guard installAppInputs(raw) else {
              throw NSError(domain: stringBytes { exact_session_error(raw, $0) }, code: 1)
            }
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
          attachTabBarControllerHook(self, owner)
        }
        publishWindowActivity()
        if window != nil { presentWaitingModals() }
      #endif
    }
  #endif
  #if DEVELOPMENT || ACCEPTANCE
    init(frame: CGRect, holding: Snapshot) {
      (identity, snapshot, mountedRoots) = (
        1, holding, holding.all.filter { holding.parent($0) < 0 }
      )
      super.init(frame: frame)
    }
  #endif
  required init?(coder: NSCoder) { preconditionFailure("create a session with a viewport") }
  deinit { dispose() }
  var contentRect: CGRect {
    #if VIEWPORT
      if viewportCover || usesOwnerViewport(self) { return bounds }
    #endif
    #if NAV_CHROME
      if let rect = nativeContentRect { return rect }
    #endif
    #if NAVIGATION
      if let c = viewportOutlet.flatMap({ navigation[$0] })?.topViewController {
        let content = c.view.safeAreaLayoutGuide.layoutFrame
        let whole = c.view.bounds
        return bounds.inset(
          by: UIEdgeInsets(
            top: content.minY - whole.minY, left: content.minX - whole.minX,
            bottom: whole.maxY - content.maxY, right: whole.maxX - content.maxX))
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
      controlFace(id)
    }
    let colourChanged = traitCollection.hasDifferentColorAppearance(comparedTo: previous)
    #if CANVAS && COLOUR_SCOPES
      if colourChanged {
        DispatchQueue.main.async { [weak self] in self?.refreshAppearance() }
      } else {
        refreshAppearance()
      }
    #else
      refreshAppearance()
    #endif
    setNeedsLayout()
    #if CANVAS
      if colourChanged, let session,
        exact_canvas_appearance(session, traitCollection.userInterfaceStyle == .dark)
      {
        take()
      }
    #endif
    #if ROUTED_PAINT
      if colourChanged {
        navigationAncestors.removeAll()
        layoutEntries()
      }
    #endif
    refreshImages()
    refreshRowRasterTraits(self)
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
        UIFont.preferredFont(forTextStyle: .body, compatibleWith: traitCollection).pointSize)
      let size = contentRect.size
      guard size.width > 0 && size.height > 0, size != viewport || font != self.font, let session
      else {
        return changed
      }
      #if FIELD && DEVELOPMENT
        if size.height != viewport.height { worked("field-viewport-resize", 0) }
      #endif
      (viewport, self.font) = (size, font)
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
        if kind == "field-completion", acknowledgement == nil, let snapshot {
          operationWork["field-acknowledged-revision"] = Int(clamping: snapshot.header.revision)
        }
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
    let opened = openAppSession(self, session, location, launching: launching)
    let refusal = opened ? nil : sessionError()
    if let refusal {
      if launching {
        let root: StaticString = "/"
        guard exact_session_open(session, root.utf8Start, root.utf8CodeUnitCount) else {
          return refuse(refusal)
        }
      } else {
        #if VIEWPORT
          if snapshot?.header.revision != 0 { return refuse(refusal) }
        #else
          return refuse(refusal)
        #endif
      }
    }
    if launching { pumpAppTransport(self) }
    _ = pumpIbexCarrier(self)
    #if VIEWPORT
      if let error = prepareOpeningViewport() { return refuse(refusal ?? error) }
    #endif
    failure?.removeFromSuperview()
    failure = nil
    take()
    if let refusal { refuse(refusal) }
  }
  func refuse(_ message: String) {
    NSLog("Exact refused: %@", message)
    let label = failure ?? UILabel()
    (label.text, label.textColor, label.font, label.numberOfLines, label.frame) = (
      message, .label, .preferredFont(forTextStyle: .body), 0, bounds
    )
    addSubview(label)
    failure = label
  }
  func dispose() {
    acknowledgement.map(CFRunLoopObserverInvalidate)
    (acknowledgement, snapshot) = (nil, nil)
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
      rowArchetypePool.removeAll()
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
      imageSizePosted = false
    #endif
    #if ALERTS
      dialogues.dispose()
    #endif
    // The open sign-in sheet ends while the session it answers still exists.
    closeAuthHost(self)
    if let session { exact_session_free(session) }
    session = nil
    closeDeliveryHost(self)
    closeRowRasterHost(self)
    closeWorkerHost(self)
    closeHapticCommands(self)
    closeFoldHost(self)
    disposeVideoViews(self)
    disposeNativeViews(self)
    closeMaterialHost(self)
    closeBoxShadowHost(self)
    closeTransformHost(self)
    closeTabBarHost(self)
    closeCustomFontsHook(self)
    closeIbexCarrierHost(self)
    closeImageLoadHost(self)
    #if FIELD
      for (id, view) in views {
        if let field = view as? UITextField {
          field.delegate = nil
          retireField(id, field)
        } else {
          disposeTextArea(self, id, view)
        }
      }
      fieldValues.removeAll()
      dirtyFields.removeAll()
      composingFields.removeAll()
      postedRuns = 0
    #endif
    detachAllGestureBridges()
    disposeAccess(self)
    views.values.forEach { $0.removeFromSuperview() }
    (views, bodyFont, typographyCache, recyclePool, inkCache) = ([:], nil, nil, nil, [:])
    (mountedRoots, entryByNode, accessCustom, containerAccess, paintOrderNodes) = (
      [], [:], [], [], []
    )
    (orderIndex, orderKeeps) = (nil, [:])
    #if SCROLL && VIEWPORT
      scrollInsets = ViewportScrollInsets()
    #endif
    #if COLOUR_SCOPES
      installedColourScopes.removeAll()
    #endif
    #if APPEARANCE
      layers.values.forEach { $0.removeFromSuperlayer() }
      (layers, paintCache) = ([:], [:])
    #endif
    #if NAVIGATION
      disposeSplitHost()
      modals.retire(keeping: [])
      routeDetents.removeAll()
      windowHost = nil
      navigation.values.forEach {
        $0.delegate = nil
        $0.willMove(toParent: nil)
        $0.view.removeFromSuperview()
        $0.removeFromParent()
      }
      (navigation, controllers) = ([:], [:])
    #endif
  }
}
@inline(__always)
private func defersAppSession<T: UIView>(_: T.Type) -> Bool { false }

// Delivery hooks for an app without `delivery.json`; an app with it gets non-generic hooks in
// `Links.swift`, which outrank these. The host hangs off the view, so an app without it keeps
// no stored property for one.
@inline(__always)
private func prepareDeliveryHost<T: UIView>(_: T) {}

@inline(__always)
private func loadDeliveryPlan<T: UIView>(_: T) -> Data? { nil }

@inline(__always)
private func closeDeliveryHost<T: UIView>(_: T) {}

// The sign-in host's close for an app that does not sign in; an app that does gets the
// non-generic hook in `Links.swift`, which ends the view's open sheet.
@inline(__always)
private func closeAuthHost<T: UIView>(_: T) {}

@inline(__always) private func closeRowRasterHost<T: UIView>(_: T) {}
@inline(__always) private func refreshRowRasterTraits<T: UIView>(_: T) {}
@inline(__always) private func attachWorkerHost<T: UIView>(_: T, _: UnsafeMutableRawPointer) {}
@inline(__always) private func closeWorkerHost<T: UIView>(_: T) {}
@inline(__always) private func closeHapticCommands<T: UIView>(_: T) {}
@inline(__always) private func updateHapticWindow<T: UIView>(_: T) {}
@inline(__always) private func closeFoldHost<T: UIView>(_: T) {}
@inline(__always) private func disposeAccess<T: UIView>(_: T) {}
@inline(__always) private func disposeTextArea<T: UIView>(_: T, _: UInt32, _: UIView) {}
@inline(__always) private func disposeVideoViews<T: UIView>(_: T) {}
@inline(__always) private func disposeNativeViews<T: UIView>(_: T) {}
@inline(__always) private func closeMaterialHost<T: UIView>(_: T) {}
@inline(__always) private func closeBoxShadowHost<T: UIView>(_: T) {}
@inline(__always) private func closeTransformHost<T: UIView>(_: T) {}
@inline(__always) private func closeTabBarHost<T: UIView>(_: T) {}
@inline(__always) private func attachTabBarControllerHook<T: UIView>(_: T, _: UIViewController) {}
@inline(__always) private func prepareCustomFontsHook<T: UIView>(_: T) {}
@inline(__always) private func closeCustomFontsHook<T: UIView>(_: T) {}
@inline(__always) private func pumpIbexCarrier<T: UIView>(_: T) -> Bool { false }
@inline(__always) private func closeIbexCarrierHost<T: UIView>(_: T) {}
@inline(__always) private func usesOwnerViewport<T: UIView>(_: T) -> Bool { false }
@inline(__always) private func closeImageLoadHost<T: UIView>(_: T) {}
