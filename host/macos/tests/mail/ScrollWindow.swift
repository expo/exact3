private final class RangeProbeClip: NSClipView {
  var invalid = false
  override var documentRect: NSRect {
    var rect = super.documentRect
    if invalid { rect.size.width = .infinity }
    return rect
  }
}

private final class RecycledBox: SceneBoxView {
  var appearanceWrites = 0
  var visibilityWrites = 0
  override var appearance: NSAppearance? {
    didSet { appearanceWrites += 1 }
  }
  override var isHidden: Bool {
    didSet { visibilityWrites += 1 }
  }
  override var alphaValue: CGFloat {
    didSet { visibilityWrites += 1 }
  }
}

@MainActor private func checkRowMatches(_ host: SessionView) {
  func row(_ id: UInt32, _ kind: SceneKind, _ flags: UInt32 = 0) -> ExactSceneNode {
    var n = ExactSceneNode()
    n.node = id
    n.kind = kind.rawValue
    n.flags = flags
    n.generation = 1
    return n
  }
  func check(_ old: [ExactSceneNode], _ next: [ExactSceneNode], _ expected: [(UInt32, UInt32)]) {
    let before = [row(1, .box)] + old
    let held = Dictionary(uniqueKeysWithValues: before.map { ($0.node, $0) })
    var root = row(2, .box)
    root.children_count = UInt32(next.count)
    var reads = 0
    let matches = ([root] + next).withUnsafeBufferPointer { nodes in
      next.map(\.node).withUnsafeBufferPointer { children in
        [ExactSceneReplace(node: 2, from: 1)].withUnsafeBufferPointer { pairs in
          host.macRowRecyclePlan(
            nodes, children, pairs, before.map(\.node),
            node: {
              reads += 1
              return held[$0]
            },
            oldChildren: { $0 == 1 ? old.map(\.node) : [] })
        }
      }
    }
    precondition(matches.elementsEqual([(1, 2)] + expected, by: ==))
    let limit = old.count + next.count + 3
    if reads > limit { fatalError("row matching read \(reads) nodes for a limit of \(limit)") }
  }

  let labels = (10..<138).map { row(UInt32($0), .text) }
  let boxes = (200..<328).map { row(UInt32($0), .box) }
  check(labels, boxes + [row(328, .text)], [(10, 328)])
  check(
    labels, (200..<328).map { row(UInt32($0), .text) },
    (10..<138).map { (UInt32($0), UInt32($0 + 190)) })
  check(
    [
      row(10, .box), row(11, .field), row(12, .box, SceneFlag.pressable), row(13, .text),
      row(14, .text),
    ],
    [
      row(20, .field), row(21, .box, SceneFlag.pressable), row(22, .box), row(23, .text),
      row(24, .text),
    ],
    [(12, 21), (13, 23), (14, 24)])

  var replacement = row(10, .text)
  replacement.generation = 2
  check(
    [row(10, .text), row(11, .text)],
    [row(11, .text), replacement, row(22, .text)], [(10, 10), (11, 22)])
}

@MainActor private func checkRowReset(_ host: SessionView) {
  let old = UInt32.max
  let box = RecycledBox(nodeId: old)
  precondition(host.views[old] == nil)
  func recycle(_ view: NSView) {
    host.views[old] = view
    let removed = host.detachMacRecycledViews([(old, old - 1)])
    precondition(removed.count == 1 && removed.first?.view === view && host.views[old] == nil)
    precondition(view.appearance == nil && view.accessibilityIdentifier() == "")
    precondition(view.alphaValue == 1 && !view.isHidden)
  }
  box.appearance = NSAppearance(named: .darkAqua)
  box.setAccessibilityIdentifier("prior")
  box.appearanceWrites = 0
  box.visibilityWrites = 0
  recycle(box)
  guard box.appearanceWrites == 1, box.visibilityWrites == 0 else {
    fatalError(
      "recycled row wrote appearance \(box.appearanceWrites) times and default visibility \(box.visibilityWrites) times"
    )
  }
  for view in [SceneTextView(frame: .zero), NSView(frame: .zero)] {
    view.appearance = NSAppearance(named: .aqua)
    view.setAccessibilityIdentifier("prior")
    view.alphaValue = 0.25
    view.isHidden = true
    recycle(view)
  }
}

extension ExactMacAppDelegate {
  @MainActor func exerciseWindow() {
    applicationDidFinishLaunching(Notification(name: NSApplication.didFinishLaunchingNotification))
    guard let window, let host = sessionView else { fatalError("missing window") }
    func find(_ name: String) -> UInt32? { host.testIds.first { $0.value == name }?.key }
    func expect(_ name: String, _ value: String) {
      let deadline = Date().addingTimeInterval(10)
      while true {
        window.layoutIfNeeded()
        let actual = find(name).flatMap { host.snapshot?.text($0) }
        if actual == value { return }
        if Date() > deadline {
          fatalError("\(name) expected \(value), got \(actual ?? "missing")")
        }
        RunLoop.main.run(until: Date().addingTimeInterval(0.01))
      }
    }
    func move(_ name: String, _ offset: Double) {
      guard let id = find(name), scriptAppScroll(host, id, offset),
        scriptAppScrollSettle(host, id)
      else { fatalError("cannot scroll \(name)") }
    }
    expect("status", "1:80:0:-")
    precondition(macCoreOffMain == expectsWorker)
    move("rows", 83)
    expect("status", "1:80:1:row:0:83:r2:3")
    move("rows", 83)
    move("rows", 120)
    expect("status", "1:80:2:row:0:120:r3:0")
    move("rows", 3000)
    expect("status", "1:90:3:row:0:3000:r75:0")
    let inbox = host.views[find("rows")!] as! SceneScrollView
    precondition(inbox.mainAxis().offset == 3000, "followed an appended page")
    move("rows", 3400)
    expect("status", "1:100:4:row:0:3400:r85:0")
    precondition(inbox.mainAxis().offset == 3400, "followed the next page")
    expect("item-89", "Row 89")
    move("rows", 0)
    expect("status", "2:100:5:row:0:0:r0:0")
    move("strip", 240)
    expect("page", "240:0:240:720:240")
    func press(_ name: String) {
      guard let id = find(name), host.performAccessiblePress(id) else {
        fatalError("missing \(name)")
      }
    }
    func waitForOffset(_ name: String, _ desired: Double) {
      let deadline = Date().addingTimeInterval(4)
      let view = host.views[find(name)!] as! SceneScrollView
      while abs(view.mainAxis().offset - desired) > 0.01 {
        if Date() > deadline {
          fatalError("\(name) expected \(desired), got \(view.mainAxis().offset)")
        }
        RunLoop.main.run(until: Date().addingTimeInterval(0.01))
      }
    }
    press("end")
    waitForOffset("rows", 2468)
    expect("item-65", "Row 65")
    press("center")
    waitForOffset("rows", 1248)
    press("visible")
    press("missing")
    press("reveal")
    waitForOffset("strip", 368)
    waitForOffset("rows", 1248)
    press("before")
    waitForOffset("rows", 468)
    press("after")
    waitForOffset("rows", 988)
    press("anchor")
    waitForOffset("rows", 2009)
    expect("item-50", "Row 50")
    press("earlier")
    waitForOffset("rows", 1993)
    precondition(window.makeFirstResponder(host))
    func repeatKey(_ key: String, _ count: Int) {
      for _ in 0..<count {
        window.sendEvent(
          NSEvent.keyEvent(
            with: .keyDown, location: .zero, modifierFlags: [],
            timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
            context: nil, characters: key, charactersIgnoringModifiers: key,
            isARepeat: true, keyCode: key == "j" ? 38 : 40)!)
      }
    }
    repeatKey("j", 10)
    expect("selection", "60")
    waitForOffset("rows", 2268)
    repeatKey("k", 7)
    expect("selection", "53")
    waitForOffset("rows", 2108)
    func snap(_ name: String, _ offset: Double, _ target: Double) {
      move(name, offset)
      waitForOffset(name, target)
    }
    snap("pages", 180, 200)
    snap("other-pages", 200, 180)
    snap("pages", 300, 200)
    press("advance")
    expect("stage", "1")
    snap("pages", 230, 400)
    snap("other-pages", 220, 190)
    press("advance")
    expect("stage", "2")
    snap("pages", 420, 600)
    press("advance")
    expect("stage", "3")
    snap("pages", 420, 420)
    snap("pages", 550, 600)
    snap("other-pages", 230, 230)
    snap("other-pages", 490, 360)
    let strip = host.views[find("strip")!] as! SceneScrollView
    strip.automaticallyAdjustsContentInsets = false
    strip.contentInsets = NSEdgeInsets(top: 0, left: 0, bottom: 0, right: 84)
    strip.layoutSubtreeIfNeeded()
    precondition(strip.mainAxis().maximum == 564, "unexpected strip range \(strip.mainAxis())")
    move("strip", 564)
    waitForOffset("strip", 564)
    expect("page", "564:0:564:804:240")
    let id = strip.nodeId
    let probe = SceneScrollView(nodeId: id, frame: strip.frame)
    let clip = RangeProbeClip(frame: probe.bounds)
    probe.contentView = clip
    probe.documentView = probe.flippedDoc
    var reads = 0
    func extent() -> CGSize {
      reads += 1
      return CGSize(width: clip.bounds.width + 90, height: 10)
    }
    updateAppScrollExtent(probe.flippedDoc, extent())
    precondition(reads == 0, "placing a non-scroll view measured its subtree")
    updateAppScrollExtent(probe, extent())
    precondition(reads == 1 && probe.flippedDoc.frame.width == clip.bounds.width + 90)
    clip.scroll(to: CGPoint(x: 60, y: 0))
    host.views[id] = probe
    host.enqueueMacScroll(probe, allowQuiet: false, interactive: true)
    guard let first = host.scrollReports.pending[id], first.offset == 60, first.maximum == 90 else {
      fatalError("missing initial scroll sample \(probe.mainAxis())")
    }
    clip.scroll(to: CGPoint(x: 70, y: 0))
    clip.invalid = true
    host.enqueueMacScroll(probe, allowQuiet: false, interactive: true)
    clip.invalid = false
    let pending = host.scrollReports.pending.removeValue(forKey: id)
    guard pending?.offset == 60, pending?.maximum == 90 else {
      fatalError("invalid range replaced queued scroll with \(String(describing: pending))")
    }
    host.views[id] = strip
    checkRowMatches(host)
    checkRowReset(host)
    print("Checked scroll callbacks, pagination, key repeat, list alignment and element reveal")
  }
}
