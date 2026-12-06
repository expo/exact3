import UIKit

enum OriginProbeControl {
  case release
  case wake
  case holdEdit
  case releaseEdit
}

// The app's ordinary applier is the source of the mounted UIKit state. Display-link
// timestamps distinguish frames, but aren't compositor traces.
@MainActor
private final class OriginReading: NSObject {
  static func key() -> UnsafeRawPointer {
    UnsafeRawPointer(bitPattern: UInt(bitPattern: ObjectIdentifier(self)))!
  }
  weak var startup: OriginStartup?
  let output: URL
  let args = CommandLine.arguments
  let birth = exact_process_start()
  var observesEdits: Bool { args.contains("--origin-edit") }
  var sequentialEdits: Bool {
    args.contains("--origin-hold-first-add") || args.contains("--origin-covering-read")
  }
  var reading: [String: Any] = [:]
  var link: CADisplayLink?
  struct VisibleRow {
    let id: String?
    let text: String
  }
  struct Committed {
    let time: CFTimeInterval
    let revision: UInt64
    let labels: [String]
    let width: Float?
    let firstRow: VisibleRow?
  }
  var commits: [Committed] = []
  var commitObserver: CFRunLoopObserver?
  var remainingFrames = 3
  var waitingFrames = 0
  var retrySamples: [Int] = []
  var finishingRefusal = false
  var editHistory: [[String: Any]] = []
  var editButtons: Set<ObjectIdentifier> = []
  weak var editDraft: UITextField?
  weak var editScroller: UIScrollView?
  var lastScroll: CGFloat = 0
  var editWriteQueued = false
  var firstAddHeld = false
  var firstAddReleased = false
  var lastAddReports: UInt64?
  var saveRecorded = false
  var doneRecorded = false
  var backgroundNotice: NSObjectProtocol?
  #if ORIGIN_ROW_REUSE
    private final class RowBinding {
      let id: UInt32
      let generation: UInt32
      weak var label: UILabel?
      let buttonID: UInt32
      weak var button: UIControl?

      init(
        _ id: UInt32, _ generation: UInt32, _ label: UILabel, _ buttonID: UInt32,
        _ button: UIControl
      ) {
        self.id = id
        self.generation = generation
        self.label = label
        self.buttonID = buttonID
        self.button = button
      }
    }
    private var rowsAtEdit: [String: RowBinding] = [:]
    private var rebuiltRows = Set<String>()
    private var savedReuse = false
    private var firstRowEdit = 0
  #endif

  init(_ startup: OriginStartup, _ name: String) {
    self.startup = startup
    output = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
      .appendingPathComponent(name)
    super.init()
    record("connected")
    if args.contains("--origin-waiting") { observeFrames() }
    if args.contains("--origin-background-ack") || args.contains("--origin-background-abort")
      || args.contains("--origin-covering-read")
    {
      // https://developer.apple.com/documentation/uikit/uiapplication/didenterbackgroundnotification
      backgroundNotice = NotificationCenter.default.addObserver(
        forName: UIApplication.didEnterBackgroundNotification, object: nil, queue: .main
      ) { [weak self] _ in
        MainActor.assumeIsolated {
          guard let self, let app = self.startup?.mounted,
            let revision = app.snapshot?.header.revision
          else { return }
          self.recordEdit("background", time: CACurrentMediaTime(), revision: revision)
          originProbeBackground(app)
        }
      }
    }
    DispatchQueue.main.asyncAfter(deadline: .now() + 5) { [weak self] in self?.write() }
  }

  deinit {
    if let backgroundNotice { NotificationCenter.default.removeObserver(backgroundNotice) }
  }

  func record(_ event: String) {
    if event == "pumped" {
      if observesEdits, let revision = startup?.mounted?.snapshot?.header.revision {
        recordEdit("outcome", time: CACurrentMediaTime(), revision: revision)
      }
      return
    }
    reading[event] = (Date().timeIntervalSince1970 - birth) * 1000
    if event == "ready" {
      reading["readySignals"] = (reading["readySignals"] as? Int ?? 0) + 1
      reading["viewsAtReady"] = startup?.view.subviews.count ?? 0
      if let startup, let certified = originProbeReading(startup)["certifications"] as? UInt64,
        certified == 0
      {
        reading["readyBeforeCertification"] = true
      }
    }
    if event == "refused" { refused() }
    if event == "mounted", (startup?.mounted?.snapshot?.header.revision ?? 0) > 0 {
      let observer = CFRunLoopObserverCreateWithHandler(
        nil, CFRunLoopActivity.beforeWaiting.rawValue, true, CFIndex.max
      ) { [weak self] _, _ in self?.commit() }
      commitObserver = observer
      CFRunLoopAddObserver(CFRunLoopGetMain(), observer, .commonModes)
      if link == nil { observeFrames() }
    }
  }

  func refused() {
    guard let startup else { return }
    func descendants(_ view: UIView) -> [UIView] { [view] + view.subviews.flatMap(descendants) }
    let visible = descendants(startup.view).filter { !$0.isHidden && $0.window != nil }
    reading["refusal"] = visible.compactMap { ($0 as? UILabel)?.text }.first
    let button = visible.compactMap { $0 as? UIButton }.first {
      $0.currentTitle == "Retry" && $0.isEnabled && $0.isUserInteractionEnabled
    }
    var handlers = 0
    button?.enumerateEventHandlers { action, _, events, _ in
      if action != nil && events.contains(.touchUpInside) { handlers += 1 }
    }
    retrySamples.append(handlers)
    reading["retryActions"] = retrySamples
    reading["refusalCount"] = retrySamples.count
    let busyWake = args.contains("--origin-busy-wake")
    if busyWake && retrySamples.count == 1 {
      originProbeControl(startup, .wake)
    }
    let userRetry =
      (args.contains("--origin-later") && retrySamples.count == 1)
      || (busyWake && retrySamples.count == 2)
    if userRetry, let button {
      DispatchQueue.main.async { button.sendActions(for: .touchUpInside) }
    }
    let waitFor =
      busyWake ? 3 : (args.contains("--origin-busy") || args.contains("--origin-later") ? 2 : 1)
    if retrySamples.count >= waitFor && !finishingRefusal {
      finishingRefusal = true
      DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(340)) { [weak self] in
        self?.write()
      }
    }
  }

  func observeFrames() {
    let link = CADisplayLink(target: self, selector: #selector(frame(_:)))
    self.link = link
    link.add(to: .main, forMode: .common)
  }

  func waiting(_ startup: OriginStartup) {
    guard waitingFrames < 2, originProbeReading(startup)["certificationBlocked"] as? Bool == true,
      let window = startup.window, window.isKeyWindow
    else { return }
    let previous = reading["waitingSubviews"] as? Int ?? 0
    reading["waitingSubviews"] = max(previous, startup.view.subviews.count)
    reading["waitingBackground"] = startup.view.backgroundColor == .systemBackground
    waitingFrames += 1
    reading["waitingFrames"] = waitingFrames
    guard waitingFrames == 2 else { return }
    let area = startup.view.safeAreaLayoutGuide
    reading["beforeWidth"] = area.layoutFrame.width
    var frame = window.frame
    frame.size.width -= 80
    window.frame = frame
    window.layoutIfNeeded()
    if area.layoutFrame.width == reading["beforeWidth"] as? CGFloat {
      startup.view.frame.size.width -= 80
    }
    startup.view.layoutIfNeeded()
    reading["resizedWidth"] = area.layoutFrame.width
    originProbeControl(startup, .release)
  }

  func commit() {
    guard let app = startup?.mounted, let snapshot = app.snapshot else { return }
    if observesEdits {
      observeTouchUp(app)
      #if TEST_IDENTIFIERS
        if #available(iOS 17.0, *) { publishPaintedTitles(app) }
      #endif
    }
    guard commits.last?.revision != snapshot.header.revision else { return }
    let labels = liveLabels(app)
    let root = snapshot.all.first { snapshot.parent($0) < 0 }
    var firstRow: VisibleRow?
    #if TEST_IDENTIFIERS
      if !observesEdits { firstRow = firstVisibleRow(app) }
    #endif
    commits.append(
      Committed(
        time: CACurrentMediaTime(), revision: snapshot.header.revision, labels: labels,
        width: root.flatMap { snapshot.node($0)?.width }, firstRow: firstRow))
  }

  private func liveLabels(_ app: SessionView) -> [String] {
    app.views.values.compactMap { view -> String? in
      guard view.window != nil, !view.isHidden else { return nil }
      return (view as? UILabel)?.text
    }.sorted()
  }

  func applied(_ app: SessionView, _ revision: UInt64) {
    guard observesEdits else { return }
    recordEdit("applied", time: CACurrentMediaTime(), revision: revision, labels: liveLabels(app))
  }

  @available(iOS 17.0, *)
  private func automationObjects(_ app: SessionView) -> [NSObject] {
    var visited = Set<ObjectIdentifier>()
    var objects: [NSObject] = []
    func visit(_ object: NSObject) {
      guard visited.insert(ObjectIdentifier(object)).inserted else { return }
      if let view = object as? UIView, view.window == nil || view.isHidden { return }
      objects.append(object)
      if let children = object.automationElements, !children.isEmpty {
        children.compactMap { $0 as? NSObject }.forEach(visit)
      } else if let view = object as? UIView {
        view.subviews.forEach(visit)
      }
    }
    visit(app)
    return objects
  }

  @available(iOS 17.0, *)
  func automationIDs(_ app: SessionView) -> [String] {
    Set(automationObjects(app).compactMap(automationIdentifier)).sorted()
  }

  private func automationIdentifier(_ object: NSObject) -> String? {
    (object as? UIView)?.accessibilityIdentifier
      ?? (object as? UIAccessibilityElement)?.accessibilityIdentifier
  }

  private func setAutomationIdentifier(_ object: NSObject, _ value: String?) {
    if let view = object as? UIView {
      view.accessibilityIdentifier = value
    } else if let element = object as? UIAccessibilityElement {
      element.accessibilityIdentifier = value
    }
  }

  @objc func frame(_ link: CADisplayLink) {
    guard let startup else { return link.invalidate() }
    guard let app = startup.mounted else {
      if args.contains("--origin-waiting") { waiting(startup) }
      return
    }
    guard let shown = commits.lastIndex(where: { $0.time <= link.timestamp }) else { return }
    commits.removeFirst(shown)
    let frame = commits[0]
    let ms = (link.timestamp + Date().timeIntervalSince1970 - CACurrentMediaTime() - birth) * 1000
    if reading["firstFrame"] == nil {
      reading["firstFrame"] = ms
      reading["firstRevision"] = frame.revision
      reading["firstLabels"] = frame.labels
      reading["firstWidth"] = frame.width
    }
    reading["labels"] = frame.labels
    if let row = frame.firstRow, reading["rows"] == nil {
      reading["rows"] = ms
      reading["rowRevision"] = frame.revision
      reading["firstRow"] = row.id
      reading["firstRowText"] = row.text
    }
    if observesEdits {
      recordEdit("frame", time: link.timestamp, revision: frame.revision, labels: frame.labels)
      editCheckpoint(app, frame)
      if let scroll = editScroller, scroll.contentOffset.y != lastScroll {
        lastScroll = scroll.contentOffset.y
        recordEdit("scroll", time: link.timestamp, revision: frame.revision, offset: lastScroll)
      }
      return
    }
    if #available(iOS 17.0, *) {
      reading["identifiers"] = automationIDs(app)
    }
    #if TEST_IDENTIFIERS
      reading["certifiedIdentifiers"] = app.testIdentifiers.names.values.map(\.value).sorted()
    #endif
    #if ORIGIN_ROW_REUSE
      if args.contains("--origin-first-row-out-of-order") {
        observeRowChange(app, frame, ms)
        return
      }
    #endif
    if !args.contains("--origin-rows") || reading["rows"] != nil { remainingFrames -= 1 }
    if remainingFrames == 0 {
      if args.contains("--origin-teardown") {
        self.link?.invalidate()
        self.link = nil
        originProbeTeardown(startup) { self.write() }
      } else {
        write()
      }
    }
  }

  private func editCheckpoint(_ app: SessionView, _ frame: Committed) {
    guard let startup else { return }
    if firstAddHeld && !firstAddReleased,
      FileManager.default.fileExists(atPath: output.appendingPathExtension("release").path)
    {
      firstAddReleased = true
      originProbeControl(startup, .releaseEdit)
    }
    #if ORIGIN_ROW_REUSE
      if args.contains("--origin-order-reuse") { checkRowReuse(app, frame) }
    #endif
    #if TEST_IDENTIFIERS
      let background = args.contains("--origin-background-ack")
      guard sequentialEdits || background else { return }
      let sample = originProbeReading(startup)
      let button = { (name: String) in
        app.testIdentifiers.names.first(where: { $0.value.value == name })
          .flatMap { app.views[$0.key] as? UIButton }
      }
      let head = sample["head"] as? UInt64 ?? 0
      let waiting = sample["waitingEdits"] as? UInt64 ?? 0
      if sequentialEdits, let add = button("add") {
        let held = sample["heldReads"] as? UInt64 ?? 0
        let reports = sample["writerReports"] as? UInt64 ?? 0
        let covered = lastAddReports.map { reports >= $0 + 2 } ?? false
        add.accessibilityValue = "\(head)/\(waiting)/\(held)/\(covered ? "covered" : "uncovered")"
      }
      guard background, head == 2, waiting == 0 else { return }
      if !saveRecorded, frame.labels.contains("ack"), !frame.labels.contains("Saving…"),
        let save = button("save")
      {
        recordEdit("save-frame", time: frame.time, revision: frame.revision, labels: frame.labels)
        reading["edits"] = editHistory
        saveRecorded = write()
        if saveRecorded { save.accessibilityValue = "save recorded" }
      }
      if saveRecorded, !doneRecorded, frame.labels.contains("Add note"), let add = button("add") {
        recordEdit("done-frame", time: frame.time, revision: frame.revision, labels: frame.labels)
        reading["edits"] = editHistory
        doneRecorded = write()
        if doneRecorded { add.accessibilityValue = "done recorded" }
      }
    #endif
  }

  #if TEST_IDENTIFIERS
    private func clippedRect(
      _ rect: CGRect, from view: UIView, in window: UIWindow, clipped: Bool
    ) -> CGRect? {
      var rect = rect
      var current: UIView? = view
      while let shown = current, shown !== window {
        if shown.isHidden || shown.alpha <= 0.01 { return nil }
        if clipped, shown.clipsToBounds {
          rect = rect.intersection(shown.convert(shown.bounds, to: window))
        }
        current = shown.superview
      }
      return clipped ? rect.intersection(window.bounds) : rect
    }

    /// Where the window draws `view`, in window coordinates, or nil when it or an ancestor is
    /// hidden or transparent. `clipped` cuts it by each ancestor that clips its subviews and by
    /// the window's bounds, leaving the part a person can see.
    private func windowRect(_ view: UIView, clipped: Bool) -> CGRect? {
      guard let window = view.window else { return nil }
      return clippedRect(
        view.convert(view.bounds, to: window), from: view, in: window, clipped: clipped)
    }

    private func visibleLabels(in view: UIView) -> [(String, CGRect)] {
      guard !view.isHidden else { return [] }
      var found: [(String, CGRect)] = []
      if let label = view as? UILabel, let text = label.text, !text.isEmpty,
        let shown = windowRect(label, clipped: true), !shown.isEmpty
      {
        found.append((text, shown))
      }
      return found + view.subviews.flatMap(visibleLabels)
    }

    private func windowFrame(_ object: NSObject, in window: UIWindow, clipped: Bool = false)
      -> CGRect?
    {
      if let view = object as? UIView { return windowRect(view, clipped: clipped) }
      guard let element = object as? UIAccessibilityElement,
        let container = element.accessibilityContainer as? UIView,
        container.window != nil
      else { return nil }
      let frame = container.convert(element.accessibilityFrameInContainerSpace, to: window)
      return clippedRect(frame, from: container, in: window, clipped: clipped)
    }

    /// The row whose label leads what the window shows of a list: the label's visible rect is
    /// its bounds cut by every clipping ancestor and the window, and its row is the mounted row
    /// whose window frame holds that rect's midpoint.
    private func firstVisibleRow(_ app: SessionView) -> VisibleRow? {
      guard #available(iOS 17.0, *), let window = app.window else { return nil }
      let lists = app.views.values.compactMap { $0 as? UIScrollView }.filter {
        windowRect($0, clipped: true)?.isEmpty == false
      }
      // Seed: lift each list a third of its height past the window's top edge. The rows
      // there stay inside the list's bounds, but no person sees them.
      let lifted: [(UIScrollView, CGFloat)] =
        args.contains("--origin-list-above-window")
        ? lists.map { list in
          let lift = list.convert(list.bounds, to: window).minY + list.bounds.height / 3
          list.center.y -= lift
          return (list, lift)
        } : []
      defer {
        for (list, lift) in lifted { list.center.y += lift }
      }
      var leading: (list: UIScrollView, text: String, frame: CGRect)?
      for list in lists {
        guard
          let (text, frame) = visibleLabels(in: list).min(by: { $0.1.minY < $1.1.minY })
        else { continue }
        if leading == nil || frame.minY < leading!.frame.minY {
          leading = (list, text, frame)
        }
      }
      guard let (list, text, label) = leading,
        let shown = windowRect(list, clipped: true)
      else { return nil }
      let rows = automationObjects(app).compactMap { object -> (NSObject, CGRect)? in
        guard automationIdentifier(object)?.hasPrefix("row-") == true,
          let frame = windowFrame(object, in: window)
        else { return nil }
        return shown.intersects(frame) ? (object, frame) : nil
      }.sorted { $0.1.minY < $1.1.minY }
      let point = CGPoint(x: label.midX, y: label.midY)
      let row = rows.first(where: { $0.1.contains(point) })?.0
      let seeded: [(NSObject, String?)]
      if args.contains("--origin-swap-mounted-ids"), rows.count >= 2 {
        let first = rows[0].0
        let second = rows[1].0
        seeded = [(first, automationIdentifier(first)), (second, automationIdentifier(second))]
        setAutomationIdentifier(first, seeded[1].1)
        setAutomationIdentifier(second, seeded[0].1)
      } else if args.contains("--origin-missing-mounted-id"), reading["rows"] == nil, let row {
        seeded = [(row, automationIdentifier(row))]
        setAutomationIdentifier(row, nil)
      } else {
        seeded = []
      }
      defer {
        for (object, id) in seeded { setAutomationIdentifier(object, id) }
      }
      let id = automationIdentifier(list) == "notes" ? row.flatMap(automationIdentifier) : nil
      return VisibleRow(id: id, text: text)
    }

    /// Publish each mounted row's painted title as its open button's accessibility value: the
    /// text of the one mounted label inside the row. For a row the window shows, that label
    /// must be painted there: its bounds cut by every clipping ancestor and the window still
    /// meet the row's frame. An edit check compares the value with what automation reads back
    /// and with the title the fixture wrote.
    @available(iOS 17.0, *)
    private func publishPaintedTitles(_ app: SessionView) {
      guard let window = app.window else { return }
      let objects = automationObjects(app)
      func framed(_ prefix: String) -> [(NSObject, CGRect)] {
        objects.compactMap { object in
          guard automationIdentifier(object)?.hasPrefix(prefix) == true,
            let frame = windowFrame(object, in: window)
          else { return nil }
          return (object, frame)
        }
      }
      func belongs(_ object: NSObject, to list: UIView) -> Bool {
        if let view = object as? UIView { return view.isDescendant(of: list) }
        if let element = object as? UIAccessibilityElement,
          let container = element.accessibilityContainer as? UIView
        {
          return container.isDescendant(of: list)
        }
        return false
      }
      // Seed: move each list down until only the top 4 points of its first row show at the
      // window's bottom edge, and push that row's button to the window edge so both the button
      // and its label are fully clipped while the row's edge stays visible.
      var lowered: [(UIScrollView, CGFloat)] = []
      var pushed: [(UIView, CGFloat)] = []
      if args.contains("--origin-label-clipped") {
        let initialButtons = framed("open-")
        for list in app.views.values.compactMap({ $0 as? UIScrollView }) {
          let rows = framed("row-").filter { belongs($0.0, to: list) }
          guard windowRect(list, clipped: true)?.isEmpty == false,
            let first = rows.min(by: { $0.1.minY < $1.1.minY })
          else { continue }
          let drop = window.bounds.maxY - 4 - first.1.minY
          list.center.y += drop
          lowered.append((list, drop))
          if let button = initialButtons.first(where: {
            first.1.contains(CGPoint(x: $0.1.midX, y: $0.1.midY))
          })?.0 as? UIView, let frame = windowRect(button, clipped: false),
            frame.minY < window.bounds.maxY
          {
            let shift = window.bounds.maxY - frame.minY
            button.center.y += shift
            pushed.append((button, shift))
          }
        }
      }
      defer {
        for (view, shift) in pushed { view.center.y -= shift }
        for (list, drop) in lowered { list.center.y -= drop }
      }
      let labels = app.views.values.compactMap { view -> (String, CGRect, CGRect?)? in
        guard let label = view as? UILabel, let frame = windowRect(label, clipped: false)
        else { return nil }
        let shown = windowRect(label, clipped: true)
        return (label.text ?? "", frame, shown)
      }
      let buttons = framed("open-")
      for (rowObject, row) in framed("row-") {
        func inside(_ frame: CGRect) -> Bool {
          row.contains(CGPoint(x: frame.midX, y: frame.midY))
        }
        guard let button = buttons.first(where: { inside($0.1) })?.0 as? UIView else { continue }
        let visibleRow = windowFrame(rowObject, in: window, clipped: true).flatMap {
          !$0.isNull && !$0.isEmpty ? $0 : nil
        }
        let painted = labels.filter { label in
          guard inside(label.1) else { return false }
          guard let visibleRow else { return true }
          guard let shown = label.2 else { return false }
          let met = shown.intersection(visibleRow)
          return !met.isNull && !met.isEmpty
        }.map(\.0)
        let value = painted.count == 1 ? painted[0] : "\(painted.count) painted labels"
        if button.accessibilityValue != value { button.accessibilityValue = value }
      }
    }
  #endif

  #if ORIGIN_ROW_REUSE
    private func observeRowChange(_ app: SessionView, _ frame: Committed, _ ms: Double) {
      guard let row = frame.firstRow else { return }
      if row.id == "row-r00000035" {
        reading["laterFirstRow"] = row.id
        reading["laterFirstRowText"] = row.text
        reading["laterRowRevision"] = frame.revision
        reading["laterRows"] = ms
        write()
        return
      }
      let targets = ["open-note 35", "save"]
      guard firstRowEdit < targets.count,
        let id = app.testIdentifiers.names.first(where: { $0.value.value == targets[firstRowEdit] }
        )?.key,
        let control = app.views[id] as? UIControl, control.allControlEvents.contains(.touchUpInside)
      else { return }
      firstRowEdit += 1
      DispatchQueue.main.async { control.sendActions(for: .touchUpInside) }
    }

    private func mountedRows(_ app: SessionView) -> [String: RowBinding] {
      guard let snapshot = app.snapshot else { return [:] }
      var rows: [String: RowBinding] = [:]
      for (id, name) in app.testIdentifiers.names where name.value.hasPrefix("row-") {
        let subtree = snapshot.subtree([id])
        guard let row = snapshot.node(id),
          let label = subtree.lazy.compactMap({ app.views[$0] as? UILabel }).first,
          let buttonID = subtree.first(where: {
            app.testIdentifiers.names[$0]?.value.hasPrefix("open-") == true
          }),
          let button = app.views[buttonID] as? UIControl, button.window != nil
        else { continue }
        rows[name.value] = RowBinding(id, row.generation, label, buttonID, button)
      }
      return rows
    }

    private func checkRowReuse(_ app: SessionView, _ frame: Committed) {
      guard !savedReuse,
        let saveID = app.testIdentifiers.names.first(where: { $0.value.value == "save" })?.key,
        let save = app.views[saveID] as? UIButton
      else { return }
      let rows = mountedRows(app)
      if rowsAtEdit.isEmpty {
        rowsAtEdit = rows
        save.accessibilityValue = "counting \(rows.count) rows"
      }
      rebuiltRows.formUnion(replacedRows(rows))
      guard frame.labels.contains("edited"), !frame.labels.contains("Saving…") else { return }
      savedReuse = true
      let reused = rowsAtEdit.count - rebuiltRows.count
      let seed = rows.keys.sorted().first.flatMap { key -> Bool? in
        guard let binding = rows[key], let button = binding.button, let parent = button.superview,
          let index = parent.subviews.firstIndex(of: button)
        else { return nil }
        let replacement = UIControl(frame: button.frame)
        let children = button.subviews
        parent.insertSubview(replacement, at: index)
        for child in children { replacement.addSubview(child) }
        button.removeFromSuperview()
        app.views[binding.buttonID] = replacement
        defer {
          parent.insertSubview(button, at: index)
          for child in children { button.addSubview(child) }
          replacement.removeFromSuperview()
          app.views[binding.buttonID] = button
        }
        return replacedRows(mountedRows(app)) == [key]
      }
      let refusal = seed == true ? "button replacement detected" : "button replacement missed"
      save.accessibilityValue = "\(reused) reused, \(rebuiltRows.count) rebuilt; \(refusal)"
    }

    private func replacedRows(_ rows: [String: RowBinding]) -> Set<String> {
      Set(
        rowsAtEdit.compactMap { key, before in
          guard let after = rows[key], let label = after.label, let button = after.button,
            (before.id, before.generation) == (after.id, after.generation),
            before.label === label, before.button === button
          else { return key }
          return nil
        })
    }
  #endif

  private func observeTouchUp(_ app: SessionView) {
    #if TEST_IDENTIFIERS
      for (id, name) in app.testIdentifiers.names {
        if name.value == "notes", let list = app.views[id] as? UIScrollView {
          editScroller = list
        }
        if name.value == "draft", let draft = app.views[id] as? UITextField, editDraft !== draft {
          editDraft = draft
          originProbeDraft(app, draft)
        }
        guard ["add", "save", "done"].contains(name.value) else { continue }
        guard let button = app.views[id] as? UIButton,
          editButtons.insert(ObjectIdentifier(button)).inserted
        else { continue }
        // https://developer.apple.com/documentation/uikit/uicontrol/addaction(_:for:)
        button.addAction(
          UIAction { [weak self, weak app] _ in
            guard let self, let app, let revision = app.snapshot?.header.revision else { return }
            let time = CACurrentMediaTime()
            if name.value == "add", self.sequentialEdits, let startup = self.startup {
              self.lastAddReports = originProbeReading(startup)["writerReports"] as? UInt64
              if self.args.contains("--origin-hold-first-add"), !self.firstAddHeld {
                self.firstAddHeld = true
                originProbeControl(startup, .holdEdit)
              }
            }
            originProbeTouch(app, name.value)
            self.recordEdit(name.value, time: time, revision: revision)
          }, for: .touchUpInside)
      }
    #endif
  }

  private func recordEdit(
    _ kind: String, time: CFTimeInterval, revision: UInt64, labels: [String]? = nil,
    offset: CGFloat? = nil
  ) {
    guard let startup else { return }
    var sample = originProbeReading(startup)
    let counters = [
      "head", "waitingEdits", "strictCommits", "writerReports", "mainStore", "blockedEdit",
    ]
    .map { sample[$0] as? UInt64 ?? 0 }
    let signature = [kind == "frame" ? revision : 0] + counters
    let first = kind == "frame" ? "editFrame" : "editOutcome"
    if kind == "frame" || kind == "outcome" {
      guard reading[first] as? [UInt64] != signature else { return }
      reading[first] = signature
    }
    sample["time"] = time * 1000
    sample["event"] = kind
    sample["revision"] = revision
    sample["labels"] = labels
    sample["offset"] = offset
    editHistory.append(sample)
    if kind == "background" {
      reading["edits"] = editHistory
      write()
      return
    }
    guard !editWriteQueued else { return }
    editWriteQueued = true
    DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(80)) { [weak self] in
      guard let self else { return }
      self.editWriteQueued = false
      self.reading["edits"] = self.editHistory
      self.write()
    }
  }

  @discardableResult
  func write() -> Bool {
    if let startup {
      reading.merge(originProbeReading(startup)) { _, new in new }
      if let app = startup.mounted {
        reading["revision"] = app.snapshot?.header.revision ?? 0
      }
    }
    do {
      let bytes = try JSONSerialization.data(withJSONObject: reading, options: [.sortedKeys])
      try bytes.write(to: output, options: .atomic)
    } catch {
      NSLog("Origin observation refused: %@", error.localizedDescription)
      return false
    }
    guard !observesEdits else { return true }
    link?.invalidate()
    link = nil
    if let commitObserver { CFRunLoopObserverInvalidate(commitObserver) }
    commitObserver = nil
    return true
  }
}

@MainActor
func originEditApplied(_ app: SessionView, _ revision: UInt64) {
  guard let startup = app.window?.rootViewController as? OriginStartup,
    let reading = objc_getAssociatedObject(startup, OriginReading.key()) as? OriginReading
  else { return }
  reading.applied(app, revision)
}

@MainActor
func originStartupWitness(_ startup: OriginStartup, _ event: String) {
  guard let name = argument("--tree"), !name.contains("/") else { return }
  if event == "connected" {
    let reading = OriginReading(startup, name)
    objc_setAssociatedObject(
      startup, OriginReading.key(), reading, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
  } else {
    let reading = objc_getAssociatedObject(startup, OriginReading.key()) as? OriginReading
    reading?.record(event)
  }
}
