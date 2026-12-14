extension ExactMacAppDelegate {
  @MainActor func exerciseWindow() {
    applicationDidFinishLaunching(Notification(name: NSApplication.didFinishLaunchingNotification))
    guard let window, let host = sessionView else { fatalError("missing list") }
    func find(_ name: String) -> UInt32? { host.testIds.first { $0.value == name }?.key }
    func check(_ index: Int) {
      let deadline = Date().addingTimeInterval(15)
      while find("square-\(index)") == nil {
        precondition(Date() < deadline, "missing font row")
        RunLoop.main.run(until: Date().addingTimeInterval(0.01))
      }
      window.layoutIfNeeded()
      let scale = window.backingScaleFactor
      for (prefix, name) in [
        ("square", "FlowSquare-Regular"), ("serif", "Georgia-BoldItalic"),
        ("mono", "Menlo-Regular"),
        ("composed", "Georgia"), ("decomposed", "Georgia"),
        ("fixed", resolveMacFont(size: 18, weight: 400, slant: 0, numeric: 0, family: 6).fontName),
        ("round", resolveMacFont(size: 18, weight: 425, slant: 0, numeric: 0, family: 7).fontName),
        ("book", resolveMacFont(size: 21, weight: 500, slant: 1, numeric: 0, family: 4).fontName),
        ("digits", resolveMacFont(size: 18, weight: 400, slant: 0, numeric: 1).fontName),
        ("fallback", "FlowSquare-Regular"),
        ("system", resolveMacFont(size: 13, weight: 425, slant: 0, numeric: 0).fontName),
        ("stack", resolveMacFont(size: 13, weight: 550, slant: 1, numeric: 0).fontName),
      ] {
        guard let id = find("\(prefix)-\(index)"), let node = host.snapshot?.node(id),
          let label = (host.views[id] as? SceneTextView)?.label
        else { fatalError("missing label \(prefix)") }
        guard label.font.fontName == name else {
          fatalError("expected \(name), drew \(label.font.fontName)")
        }
        let line = CTLineCreateWithAttributedString(
          NSAttributedString(string: label.text, attributes: [.font: label.font]))
        if prefix == "fallback" {
          let runs = CTLineGetGlyphRuns(line) as! [CTRun]
          let attrs = CTRunGetAttributes(runs.last!) as NSDictionary
          let last = attrs[kCTFontAttributeName] as! CTFont
          precondition(CTFontCopyPostScriptName(last) as String == "Menlo-Regular")
        }
        let width = Float(ceil(CTLineGetTypographicBounds(line, nil, nil, nil) * scale) / scale)
        if prefix == "digits" {
          let nines = CTLineCreateWithAttributedString(
            NSAttributedString(string: "9999999", attributes: [.font: label.font]))
          precondition(
            width == Float(ceil(CTLineGetTypographicBounds(nines, nil, nil, nil) * scale) / scale))
        }
        guard abs(node.width - width) < 0.01 else {
          fatalError("\(name) expected \(width), got \(node.width)")
        }
      }
    }
    check(0)
    let list = find("rows")!
    let scroll = host.views[list] as! SceneScrollView
    checkWrapping(in: scroll.flippedDoc)
    checkSpelling(in: scroll.flippedDoc)
    checkPreviewBreaks()
    checkParagraphPreviews()
    checkTitleFit()
    for (name, reference, expected) in [
      ("normal", "space", "One Two"), ("nowrap", "space", "One Two"),
      ("lines", "break", "One\nTwo"), ("wrap", "break", "One\nTwo"),
      ("vertical", "break", "One\u{b}Two"), ("collapsed", "space", "One Two"),
      ("page", "break", "One\u{c}Two"), ("next", "break", "One\u{85}Two"),
      ("line", "break", "One\u{2028}Two"), ("paragraph", "break", "One\u{2029}Two"),
    ] {
      let id = find(name)!
      let view = host.views[id] as! SceneTextView
      let node = host.snapshot!.node(id)!
      let other = host.snapshot!.node(find(reference)!)!
      precondition(view.label?.text == expected, "wrong displayed text for \(name)")
      if node.width != other.width || node.height != other.height {
        let sizes = "\(node.width) × \(node.height) vs \(other.width) × \(other.height)"
        FileHandle.standardError.write(Data("\(name) vs \(reference) measured \(sizes)\n".utf8))
        fatalError("line endings changed the measured size")
      }
    }
    precondition(scriptAppScroll(host, list, scroll.mainAxis().maximum))
    precondition(scriptAppScrollSettle(host, list))
    check(79)
    precondition(find("square-0") == nil)
    precondition(macCoreOffMain == expectsWorker)
    print("Checked bundled, installed and fallback fonts on original and recycled rows")
  }

  @MainActor private func checkTitleFit() {
    let title = String(repeating: "Review the agenda for next week. 🗓️ ", count: 120)
    let font = NSFont.systemFont(ofSize: 13, weight: .semibold)
    for (value, width, limit): (String, CGFloat, Int?) in [
      (title, 280, 192), (title, 800, 510),
      (title, .infinity, nil), (title, 50_000, nil),
      (String(repeating: "明日の予定について。", count: 140), 280, 192),
      (String(repeating: "Unbroken", count: 160), 280, nil),
      (String(repeating: "1234.56 ", count: 160) + "متابعة", 280, nil),
      (String(repeating: "نص طويل ", count: 160), 280, nil),
    ] {
      let text = NSAttributedString(string: value, attributes: [.font: font])
      let fit = macTextFit(text, width: width, clamp: 1, lineHeight: nil)
      guard case .line(let line) = fit else { fatalError("expected a single title line") }
      let length = CTLineGetStringRange(line).length
      if let limit {
        guard length <= limit else { fatalError("shaped \(length) units for a \(width) pt title") }
        precondition(CTLineGetTypographicBounds(line, nil, nil, nil) > 2 * width)
      } else {
        precondition(length == text.length, "cut a title without proof of overflow and direction")
      }
    }
  }

  @MainActor private func checkPreviewBreaks() {
    for phrase in ["明日の予定について。", "明天我们将一起参加会议。", "오늘도좋은하루보내세요."] {
      let text = NSAttributedString(
        string: String(repeating: phrase, count: 120),
        attributes: [.font: NSFont.systemFont(ofSize: 13)])
      let (full, _) = macTextFrame(text, width: 280, clamp: 0)
      let (short, _) = macTextFrame(text, width: 280, clamp: 2)
      guard CTFrameGetStringRange(short).length <= 256 else {
        fatalError("shaped the entire preview without spaces")
      }
      let expected = CTFrameGetLines(full) as! [CTLine]
      let actual = CTFrameGetLines(short) as! [CTLine]
      precondition(actual.count >= 4)
      for (a, b) in zip(actual.prefix(2), expected) {
        let range = CTLineGetStringRange(a)
        let reference = CTLineGetStringRange(b)
        precondition(range.location == reference.location && range.length == reference.length)
        precondition(
          CTLineGetTypographicBounds(a, nil, nil, nil)
            == CTLineGetTypographicBounds(b, nil, nil, nil))
      }
    }
  }

  @MainActor private func checkParagraphPreviews() {
    let paragraph = String(repeating: "Review the next release with the team. ", count: 120)
    let numbers = String(repeating: "123.456 ", count: 440) + "متابعة"
    let lines = String(repeating: "Hi\n\nTomorrow\n", count: 240)
    let brief = String(repeating: "Quick note\n\nThank you\n", count: 240)
    for (message, clamp, budget): (String, Int, Int?) in [
      (brief, 2, 44), (lines, 1, 26), (lines, 3, 26),
      ("Hello\n" + paragraph, 2, 256), ("العنوان\n" + paragraph, 2, 256),
      ("١٢٣\nمتابعة\n" + numbers, 2, 256), ("١٢٣\u{2029}متابعة\u{2029}" + numbers, 2, 256),
      ("Hello\n" + numbers, 2, nil), ("Hello\u{2028}" + numbers, 2, nil),
    ] {
      let text = NSAttributedString(
        string: message, attributes: [.font: NSFont.systemFont(ofSize: 13)])
      let (full, fullHeight) = macTextFrame(text, width: 280, clamp: 0)
      let (preview, height) = macTextFrame(text, width: 280, clamp: clamp)
      let expected = CTFrameGetLines(full) as! [CTLine]
      let actual = CTFrameGetLines(preview) as! [CTLine]
      let shaped = CTFrameGetStringRange(preview).length
      let end = macTruncationEnd(actual, from: clamp - 1, width: 280, text: message as NSString)
      if let budget {
        guard shaped <= budget, end <= budget else {
          fatalError(
            "expected at most \(budget) units for \(clamp) lines, shaped \(shaped), tail \(end)")
        }
      } else {
        precondition(shaped == text.length && end == text.length, "cut off direction context")
      }
      precondition(actual.count > clamp)
      let hidden = CTLineGetStringRange(actual[clamp])
      precondition(end >= hidden.location + hidden.length)
      for i in 0..<clamp {
        let a = actual[i]
        let b = expected[i]
        let range = CTLineGetStringRange(a)
        let reference = CTLineGetStringRange(b)
        precondition(range.location == reference.location && range.length == reference.length)
        precondition(
          CTLineGetTypographicBounds(a, nil, nil, nil)
            == CTLineGetTypographicBounds(b, nil, nil, nil))
        var p = CGPoint.zero
        var q = CGPoint.zero
        CTFrameGetLineOrigins(preview, CFRange(location: i, length: 1), &p)
        CTFrameGetLineOrigins(full, CFRange(location: i, length: 1), &q)
        precondition(p.x == q.x && height - p.y == fullHeight - q.y)
      }
    }
  }

  @MainActor private func checkWrapping(in document: NSView) {
    let view = SceneTextView(frame: NSRect(x: 0, y: 0, width: 40, height: 32))
    document.addSubview(view)
    defer { view.removeFromSuperview() }
    func draw(
      _ text: String, _ mode: SceneKernelWhiteSpace, ellipsis: Bool = false, height: CGFloat? = 16
    ) -> Data {
      view.configure(
        text: text, font: .systemFont(ofSize: 13), lightInk: 0x0000_00ff, darkInk: 0x0000_00ff,
        hasInk: true, alignment: .left, decoration: 0, spacing: 0, lineHeight: height,
        clamp: ellipsis ? 1 : 0, ellipsis: ellipsis, whitespace: mode.rawValue)
      view.updateLayer()
      let image = view.layer!.contents as! CGImage
      precondition(view.accessibilityLabel() == text)
      return image.dataProvider!.data! as Data
    }
    let first = "The first line extends beyond the column."
    let message = first + "\nOK"
    let wrapped = draw(message, .prewrap)
    let clipped = draw(message, .pre)
    guard clipped != wrapped else { fatalError("pre wrapped the long first line") }
    let second = draw("\nOK", .prewrap)
    precondition(clipped.count == second.count)
    let half = second.count / 2
    guard second.suffix(half).contains(where: { $0 != 0 }),
      clipped.suffix(half) == second.suffix(half)
    else { fatalError("missing second preformatted line") }
    precondition(draw(message, .prewrap) == wrapped)
    precondition(draw(first, .nowrap).prefix(half) == clipped.prefix(half))
    let title = String(repeating: first + " ", count: 100) + "Done"
    for tail in ["", "مرحبا", "漢字", "🛠️"] {
      guard draw(title + tail, .nowrap) == draw(title + tail, .pre),
        draw(title + tail, .nowrap, height: nil) == draw(title + tail, .pre, height: nil)
      else {
        fatalError("clipping changed visible glyphs before \(tail)")
      }
    }
    precondition(draw(title, .nowrap, ellipsis: true) == draw(title, .normal, ellipsis: true))
    let style = NSMutableParagraphStyle()
    style.lineBreakMode = .byClipping
    style.alignment = .left
    let label = NSAttributedString(
      string: title,
      attributes: [.font: NSFont.systemFont(ofSize: 13), .paragraphStyle: style])
    let full = macTextFrame(label, width: 40, clamp: 1).0
    precondition(CTFrameGetStringRange(full).length == label.length)
    let frame = macTextFrame(label, width: 40, clamp: 1, leadingClip: true).0
    let units = CTFrameGetStringRange(frame).length
    guard units <= 192 else { fatalError("shaped \(units) units for a clipped title") }
  }

  @MainActor private func checkSpelling(in document: NSView) {
    let composed = "\u{1f0}"
    let decomposed = "j\u{30c}"
    precondition(composed == decomposed)
    let probe = SceneTextView(frame: NSRect(x: 0, y: 0, width: 60, height: 24))
    let font = NSFont(name: "Georgia", size: 17)!
    document.addSubview(probe)
    defer { probe.removeFromSuperview() }
    var images = [AnyObject]()
    for text in [composed, decomposed, composed] {
      probe.configure(
        text: text, font: font, lightInk: 0, darkInk: 0, hasInk: false, alignment: .left,
        decoration: 0, spacing: 0, lineHeight: nil, clamp: 1, ellipsis: false, whitespace: 0)
      guard probe.accessibilityLabel()?.utf8.elementsEqual(text.utf8) == true else {
        fatalError("stale label text after changing the Unicode representation")
      }
      probe.updateLayer()
      images.append(probe.layer!.contents! as AnyObject)
    }
    guard images[0] !== images[1] else { fatalError("different strings shared a bitmap") }
    if expectsWorker {
      precondition(images[0] === images[2], "identical strings lost their bitmap")
    }
  }
}
