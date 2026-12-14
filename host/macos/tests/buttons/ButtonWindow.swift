extension ExactMacAppDelegate {
  @MainActor func exerciseWindow() {
    NSApp.appearance = NSAppearance(named: .aqua)
    applicationDidFinishLaunching(Notification(name: NSApplication.didFinishLaunchingNotification))
    guard let window, let host = sessionView else { fatalError("no window") }
    window.appearance = NSAppearance(named: .aqua)
    window.layoutIfNeeded()
    func control(_ name: String) -> SceneControlView {
      guard let id = host.testIds.first(where: { $0.value == name })?.key,
        let box = host.views[id] as? SceneControlView
      else { fatalError("no native control \(name) \(host.sessionError())") }
      return box
    }
    let badge = control("badge")
    let trail = control("trail")
    let park = control("park")
    func checkInk(_ dark: Bool, _ visible: Bool) {
      window.layoutIfNeeded()
      guard let pixels = trail.bitmapImageRepForCachingDisplay(in: trail.bounds) else {
        fatalError("no bitmap")
      }
      trail.cacheDisplay(in: trail.bounds, to: pixels)
      var count = 0
      for x in 0..<pixels.pixelsWide {
        for y in 0..<pixels.pixelsHigh {
          guard let pixel = pixels.colorAt(x: x, y: y)?.usingColorSpace(.sRGB) else { continue }
          let contrast = pixel.redComponent - pixel.greenComponent
          if (dark ? -contrast : contrast) > 0.5 && pixel.alphaComponent > 0.5 { count += 1 }
        }
      }
      guard visible ? count > 15 : count == 0 else {
        fatalError("map symbol ink: dark \(dark), expected \(visible), tinted pixels \(count)")
      }
    }
    let auto = control("auto")
    let computed = control("computed")
    func face(_ box: SceneControlView) -> MacButtonFace {
      let views = box.subviews.compactMap { $0 as? MacButtonFace }
      guard views.count == 1, let view = views.first, view.frame == box.bounds,
        view.trackingAreas.isEmpty, !view.isAccessibilityElement()
      else {
        fatalError("caption should use one passive AppKit face")
      }
      let point = box.convert(NSPoint(x: box.bounds.midX, y: box.bounds.midY), to: host.superview)
      precondition(host.hitTest(point) === box)
      guard !box.subviews.contains(where: { $0.isAccessibilityElement() || $0 is SceneImageView })
      else { fatalError("caption mounted a second accessible label or image") }
      return view
    }
    func checkCaptionUpdates() {
      let button = SceneControlView(nodeId: 0, frame: trail.bounds)
      let owner = NSWindow(
        contentRect: button.bounds, styleMask: [.titled], backing: .buffered, defer: false)
      owner.contentView = button
      defer { owner.contentView = nil }
      let font = NSFont.systemFont(ofSize: 14)
      let ink = ExactSceneTextColour(node: 0, light: 0xff00_00ff, dark: 0x00ff_00ff)
      let caption = button.applyNativeButton(title: "Trail", font: font, ink: nil, drawBezel: true)
      owner.display()
      guard let layer = caption.layer else { fatalError("missing caption layer") }
      func update(
        _ title: String, _ font: NSFont, _ ink: ExactSceneTextColour?, _ bezel: Bool,
        redraw: Bool
      ) {
        layer.displayIfNeeded()
        precondition(!layer.needsDisplay(), "caption remained dirty")
        precondition(
          button.applyNativeButton(title: title, font: font, ink: ink, drawBezel: bezel) === caption
        )
        precondition(layer.needsDisplay() == redraw, "unexpected redraw for \(title)")
      }
      update("Trail", font, nil, true, redraw: false)
      update("Walk", font, nil, true, redraw: true)
      update("Walk", font, ink, true, redraw: true)
      update("Walk", font, ink, true, redraw: false)
      var changed = ink
      changed.dark = 0x0000_ffff
      update("Walk", font, changed, true, redraw: true)
      update("Walk", font, nil, true, redraw: true)
      button.setAccessibilitySelected(true)
      update("Walk", font, nil, true, redraw: true)
      precondition(caption.selectedBezel && !caption.cell.isBordered)
      update("Walk", font, nil, false, redraw: true)
      update("Walk", font, ink, false, redraw: true)
      update("Walk", NSFont.boldSystemFont(ofSize: 14), ink, false, redraw: true)
    }
    checkCaptionUpdates()
    let required = face(auto).cell.cellSize
    guard auto.bounds.width >= required.width, auto.bounds.height >= required.height else {
      fatalError("automatic button got \(auto.bounds.size), AppKit requires \(required)")
    }
    let map = face(trail)
    let star = face(park)
    let activity = control("activity")
    func checkActivity(_ checked: Bool) {
      guard activity === control("activity"), face(activity).cell.image != nil,
        let bitmap = activity.bitmapImageRepForCachingDisplay(in: activity.bounds)
      else { fatalError("missing activity symbol") }
      activity.cacheDisplay(in: activity.bounds, to: bitmap)
      var indigo = 0
      var red = 0
      for x in 0..<bitmap.pixelsWide {
        for y in 0..<bitmap.pixelsHigh {
          guard let c = bitmap.colorAt(x: x, y: y)?.usingColorSpace(.sRGB) else { continue }
          if c.redComponent - max(c.greenComponent, c.blueComponent) > 0.35
            && c.alphaComponent > 0.8
          {
            red += 1
          }
          if c.blueComponent - max(c.redComponent, c.greenComponent) > 0.35
            && c.alphaComponent > 0.8
          {
            indigo += 1
          }
        }
      }
      precondition(checked ? red == 0 : red > 15, "red activity pixels \(red)")
      precondition(checked ? indigo > 15 : indigo == 0, "activity palette pixels \(indigo)")
    }
    let badgeFace = face(badge)
    let split = control("split")
    let spelling = control("spelling")
    func checkFaces(_ open: Bool) {
      window.layoutIfNeeded()
      precondition(!macImagesPending(host))
      let combined = face(split)
      let cell = combined.cell
      guard cell.title == (open ? "Mail" : "Archive Mail"),
        cell.font
          == resolveMacFont(size: open ? 21 : 12, weight: open ? 700 : 400, slant: 0, numeric: 0),
        combined.titleInk?.light == (open ? 0x0000_ffff : 0xff00_00ff),
        cell.imagePosition == (open ? .imageLeading : .imageTrailing),
        split.bounds.width == ceil(cell.cellSize.width)
      else {
        fatalError(
          "wrong split caption \(cell.title ?? "") at \(cell.font?.pointSize ?? 0) pt with symbol position \(cell.imagePosition.rawValue), width \(split.bounds.width) needs \(cell.cellSize.width)"
        )
      }
      guard split.accessibilityLabel() == cell.title else {
        fatalError("split accessibility label '\(split.accessibilityLabel() ?? "")'")
      }
      let title = open ? "j\u{30c}" : "\u{1f0}"
      guard face(spelling).cell.title.utf8.elementsEqual(title.utf8),
        spelling.accessibilityLabel()?.utf8.elementsEqual(title.utf8) == true
      else {
        fatalError(
          "expected \(Array(title.utf8)), drew \(Array((face(spelling).cell.title ?? "").utf8)), announced \(Array((spelling.accessibilityLabel() ?? "").utf8))"
        )
      }
      let automatic = face(auto).cell
      precondition(automatic.title == (open ? "Clear trail" : "Trail"))
      precondition(auto.bounds.width == ceil(automatic.cellSize.width))
      let width = open ? control("title").bounds.width : ceil(face(computed).cell.cellSize.width)
      guard computed === control("computed"), computed.bounds.width == width,
        (face(computed).cell.image == nil) == open, host.sessionError().isEmpty
      else {
        fatalError(
          "computed symbol kept stale width \(computed.bounds.width) vs \(width) \(host.sessionError())"
        )
      }
      let unavailable = control("unavailable")
      guard (face(unavailable).cell.image == nil) == open, unavailable.bounds.width == width else {
        fatalError("missing symbol width \(unavailable.bounds.width) vs \(width)")
      }
      for key in ["title", "large", "largeMissing", "computed", "unavailable"] {
        let button = control(key)
        let cell = face(button).cell
        if key == "large" || key == "largeMissing" {
          precondition(cell.font == resolveMacFont(size: 22, weight: 800, slant: 0, numeric: 0))
        }
        let needed = cell.cellSize
        guard button.bounds.width >= needed.width, button.bounds.height >= needed.height else {
          fatalError("\(key) got \(button.bounds.size), cell needs \(needed)")
        }
      }
      precondition(control("narrow").bounds.width == 55)
      precondition(face(trail) === map && face(park) === star && face(badge) === badgeFace)
      precondition(map.cell.title == "Trail" && map.cell.font?.pointSize == 14)
      precondition(map.cell.imagePosition == (open ? .noImage : .imageLeading))
      precondition(star.cell.title == "Park" && star.cell.font?.pointSize == 15)
      precondition(star.cell.imagePosition == (open ? .noImage : .imageTrailing))
      precondition((map.cell.image == nil) == open && (star.cell.image == nil) == open)
      precondition(badgeFace.cell.imagePosition == .imageOnly && badgeFace.cell.image != nil)
      precondition(badge.bounds.width == 64 && trail.bounds.width == 180)
    }
    checkFaces(false)
    func capture(_ path: String) {
      host.layer?.backgroundColor = (host.isDarkAppearance ? NSColor.black : NSColor.white).cgColor
      let rect = CGRect(x: 0, y: 0, width: 440, height: 420)
      let pixels = host.bitmapImageRepForCachingDisplay(in: rect)!
      host.cacheDisplay(in: rect, to: pixels)
      try! pixels.representation(using: .png, properties: [:])!.write(
        to: URL(fileURLWithPath: path))
    }
    guard let id = host.testIds.first(where: { $0.value == "standalone" })?.key,
      let symbol = host.views[id] as? SceneImageView
    else { fatalError("no standalone symbol") }
    let size = symbol.bounds.size
    let incarnation = symbol.incarnation
    func checkSymbol(_ dark: Bool) {
      guard symbol.bounds.size == size && symbol.incarnation == incarnation else {
        fatalError("standalone changed size or identity")
      }
      guard let image = symbol.currentImage else { fatalError("no standalone bitmap") }
      let pixels = NSBitmapImageRep(cgImage: image)
      var count = 0
      for x in 0..<pixels.pixelsWide {
        for y in 0..<pixels.pixelsHigh {
          guard let c = pixels.colorAt(x: x, y: y)?.usingColorSpace(.sRGB) else { continue }
          let contrast = c.blueComponent - c.redComponent
          if (dark ? contrast : -contrast) > 0.5 && c.alphaComponent > 0.8 { count += 1 }
        }
      }
      guard count > 15 else { fatalError("standalone dark \(dark), colored pixels \(count)") }
    }
    checkSymbol(false)
    checkActivity(false)
    checkInk(false, true)
    capture("light.png")
    let pt = badge.convert(NSPoint(x: badge.bounds.midX, y: badge.bounds.midY), to: nil)
    func mouse(_ type: NSEvent.EventType, at point: NSPoint) -> NSEvent {
      NSEvent.mouseEvent(
        with: type, location: point, modifierFlags: [],
        timestamp: ProcessInfo.processInfo.systemUptime, windowNumber: window.windowNumber,
        context: nil, eventNumber: 1, clickCount: 1, pressure: 1)!
    }
    badge.mouseDown(with: mouse(.leftMouseDown, at: pt))
    badge.updateLayer()
    precondition(badgeFace.cell.isHighlighted && badgeFace.cell.image != nil)
    badge.mouseUp(with: mouse(.leftMouseUp, at: NSPoint(x: -1, y: -1)))
    badge.updateLayer()
    precondition(!badgeFace.cell.isHighlighted && badgeFace.cell.image != nil)
    precondition(badge.accessibilityLabel() == "Badges")
    let revision = host.snapshot!.header.revision
    window.appearance = NSAppearance(named: .darkAqua)
    checkInk(true, true)
    NSAppearance(named: .aqua)!.performAsCurrentDrawingAppearance {
      host.refreshAllAppearances()
    }
    checkSymbol(true)
    precondition(!macImagesPending(host) && host.snapshot!.header.revision == revision)
    capture("dark.png")
    for open in [true, false] {
      precondition(badge.accessibilityPerformPress())
      precondition(
        badge === control("badge") && trail === control("trail") && park === control("park"))
      precondition(badge.accessibilityLabel() == (open ? "Close" : "Badges"))
      checkFaces(open)
      checkActivity(open)
      checkInk(true, !open)
      if open { capture("open.png") }
    }
  }
}
