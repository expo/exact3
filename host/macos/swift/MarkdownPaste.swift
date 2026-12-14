import libxml2

// Only the Markdown editor links this reader. TextKit keeps the live edit and its undo history.
@MainActor enum MacMarkdownPaste {
  static let markdown = NSPasteboard.PasteboardType("net.daringfireball.markdown")

  static func read(_ board: NSPasteboard, type: NSPasteboard.PasteboardType) -> String? {
    if type == .string { return board.string(forType: .string) }
    if type == markdown, let source = board.string(forType: markdown) { return source }
    let candidates: [NSPasteboard.PasteboardType] = type == .rtf ? [.rtf] : [.html, .rtf]
    for candidate in candidates {
      if let data = board.data(forType: candidate), let text = decode(data, type: candidate) {
        return text
      }
    }
    return board.string(forType: .string)
  }

  static func decode(_ data: Data, type: NSPasteboard.PasteboardType) -> String? {
    guard !data.isEmpty, data.count <= 1024 * 1024 else { return nil }
    if type == .rtf {
      guard data.starts(with: #"{\rtf"#.utf8),
        let text = NSAttributedString(rtf: data, documentAttributes: nil)
      else { return nil }
      var result = ""
      let source = text.string as NSString
      text.enumerateAttributes(in: NSRange(location: 0, length: text.length)) { attrs, range, _ in
        guard attrs[.attachment] == nil else { return }
        let face = attrs[.font] as? NSFont
        let traits = face.map { NSFontManager.shared.traits(of: $0) } ?? []
        let link = (attrs[.link] as? URL)?.absoluteString ?? attrs[.link] as? String
        result += styled(
          literal(source.substring(with: range)),
          bold: traits.contains(.boldFontMask), italic: traits.contains(.italicFontMask),
          strike: (attrs[.strikethroughStyle] as? Int ?? 0) != 0, href: link)
      }
      return result.isEmpty ? nil : result
    }
    guard type == .html else { return nil }
    // Parse bytes as an inert fragment. No browser, document stylesheets or image requests.
    let options =
      HTML_PARSE_NONET.rawValue | HTML_PARSE_NODEFDTD.rawValue
      | HTML_PARSE_NOERROR.rawValue | HTML_PARSE_NOWARNING.rawValue
    let document = data.withUnsafeBytes { buffer in
      htmlReadMemory(
        buffer.bindMemory(to: CChar.self).baseAddress, Int32(buffer.count), nil,
        "UTF-8", Int32(options))
    }
    guard let document else { return nil }
    defer { xmlFreeDoc(document) }
    guard let root = xmlDocGetRootElement(document),
      let text = contents(root, depth: 0, verbatim: false)?.trimmingCharacters(
        in: .whitespacesAndNewlines),
      !text.isEmpty
    else { return nil }
    return text
  }

  private static func literal(_ text: String, collapse: Bool = false) -> String {
    var result = ""
    for scalar in text.unicodeScalars {
      if collapse, " \r\n\t".unicodeScalars.contains(scalar) {
        if result.utf8.last != 32 { result += " " }
        continue
      }
      if #"\*`_[]~<>"#.unicodeScalars.contains(scalar) { result += "\\" }
      result.unicodeScalars.append(scalar)
    }
    return result
  }

  private static func styled(_ value: String, bold: Bool, italic: Bool, strike: Bool, href: String?)
    -> String
  {
    guard bold || italic || strike || href != nil else { return value }
    let body = value.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !body.isEmpty else { return value }
    let marks = (bold ? "**" : "") + (italic ? "*" : "")
    var text = marks + body + marks
    if strike { text = "~~" + text + "~~" }
    if let href, let url = macMarkdownURL(href) {
      let dest = url.absoluteString.replacingOccurrences(of: "(", with: "%28")
        .replacingOccurrences(of: ")", with: "%29")
      text = "[\(text)](\(dest))"
    }
    guard let range = value.range(of: body) else { return value }
    return value.replacingCharacters(in: range, with: text)
  }

  private static func attribute(_ node: xmlNodePtr, _ name: String) -> String? {
    guard let value = xmlGetProp(node, name) else { return nil }
    defer { xmlFree(value) }
    return String(cString: value)
  }

  // Only row groups and rows share this collector. A nested table starts its own.
  private final class Table {
    var rows: [[String]] = []
    var spans = false

    func render(layout: Bool) -> String {
      guard rows.contains(where: { row in row.contains(where: { !$0.isEmpty }) }) else { return "" }
      guard let width = rows.first?.count, width > 1, rows.count > 1, !layout, !spans,
        rows.allSatisfy({ $0.count == width && !$0.contains(where: { $0.contains("\n") }) })
      else {
        return rows.map { $0.joined(separator: "\t") }.joined(separator: "\n")
      }
      var lines = rows.map { row in
        let cells = row.map { $0.replacingOccurrences(of: "|", with: "\\|") }
        return "| " + cells.joined(separator: " | ") + " |"
      }
      lines.insert("|" + String(repeating: " --- |", count: width), at: 1)
      return lines.joined(separator: "\n")
    }
  }

  private static func contents(
    _ parent: xmlNodePtr, depth: Int, verbatim: Bool, enclosingTable: Table? = nil
  ) -> String? {
    guard depth < 64 else { return nil }
    var result = ""
    var pendingBreak = 0
    let tag = String(cString: parent.pointee.name)
    let table = tag == "table" && !verbatim ? Table() : enclosingTable
    var cells: [String] = []
    let ordered = tag == "ol"
    let reversed = ordered && xmlHasProp(parent, "reversed") != nil
    let start = ordered ? attribute(parent, "start").flatMap(Int.init) : nil
    var ordinal = start ?? 1
    if reversed, start == nil {
      ordinal = 0
      var child = xmlFirstElementChild(parent)
      while let item = child {
        if String(cString: item.pointee.name) == "li" { ordinal += 1 }
        child = xmlNextElementSibling(item)
      }
    }
    func append(_ text: String, block: Int = 0) {
      let lines = max(pendingBreak, block)
      var value = text[...]
      if !verbatim {
        if lines > 0 || result.hasSuffix(" ") || result.hasSuffix("\n") {
          value = value.drop(while: { $0 == " " })
        }
        if value.isEmpty { return }
      }
      if lines > 0, !result.isEmpty {
        while result.hasSuffix(" ") { result.removeLast() }
        result += String(repeating: "\n", count: lines)
      }
      result += value
      pendingBreak = block
    }
    var next = parent.pointee.children
    while let node = next {
      next = node.pointee.next
      if node.pointee.type == XML_TEXT_NODE, let bytes = node.pointee.content {
        let raw = String(cString: bytes)
        if (table != nil || ordered || tag == "ul") && raw.allSatisfy(\.isWhitespace) { continue }
        append(verbatim ? raw : literal(raw, collapse: true))
        continue
      }
      guard node.pointee.type == XML_ELEMENT_NODE else { continue }
      let name = String(cString: node.pointee.name)
      if ["script", "style", "head", "iframe", "svg", "template", "object", "noscript"].contains(
        name)
        || xmlHasProp(node, "hidden") != nil
      {
        continue
      }
      let css = attribute(node, "style")?.lowercased().filter { !$0.isWhitespace } ?? ""
      if css.contains("display:none") || css.contains("visibility:hidden") { continue }
      if name == "br" {
        append("\n")
        continue
      }
      if name == "img" {
        if let alt = attribute(node, "alt") { append(verbatim ? alt : literal(alt)) }
        continue
      }
      guard
        let inner = contents(
          node, depth: depth + 1, verbatim: verbatim || name == "code" || name == "pre",
          enclosingTable: ["thead", "tbody", "tfoot", "tr"].contains(name) ? table : nil)
      else { return nil }
      if verbatim {
        append(inner)
        continue
      }
      let bold =
        css.contains("font-weight:")
        ? css.contains("font-weight:bold")
          || (6...9).contains { css.contains("font-weight:\($0)00") }
        : name == "b" || name == "strong"
      let italic =
        css.contains("font-style:")
        ? css.contains("font-style:italic") : name == "i" || name == "em"
      let strike = ["del", "s", "strike"].contains(name) || css.contains("line-through")
      let href = name == "a" ? attribute(node, "href") : nil
      let body = styled(inner, bold: bold, italic: italic, strike: strike, href: href)
      switch name {
      case "td", "th":
        if let table, tag == "tr" {
          if ["rowspan", "colspan"].contains(where: { (attribute(node, $0) ?? "1") != "1" }) {
            table.spans = true
          }
          cells.append(body.trimmingCharacters(in: .whitespacesAndNewlines))
        } else {
          append(body, block: 1)
        }
      case "table": append(body, block: 2)
      case "ul", "ol", "div", "section", "article", "tr", "caption":
        append(body, block: 1)
      case "p": append(body, block: 2)
      case "li":
        if ordered, let value = attribute(node, "value").flatMap(Int.init) { ordinal = value }
        let prefix = ordered ? "\(ordinal). " : "- "
        let (next, overflow) = ordinal.addingReportingOverflow(reversed ? -1 : 1)
        if !overflow { ordinal = next }
        // The editor uses two spaces per list level, including numbered items.
        let item = body.trimmingCharacters(in: .whitespacesAndNewlines)
        append(prefix + item.replacingOccurrences(of: "\n", with: "\n  "), block: 1)
      case "blockquote":
        append("> " + body.replacingOccurrences(of: "\n", with: "\n> "), block: 1)
      case "h1", "h2", "h3", "h4", "h5", "h6":
        append(String(repeating: "#", count: Int(name.suffix(1))!) + " " + body, block: 2)
      case "code", "pre":
        var longest = 0
        var run = 0
        for byte in inner.utf8 {
          run = byte == 96 ? run + 1 : 0
          longest = max(longest, run)
        }
        let body = inner
        let ticks = String(repeating: "`", count: max(name == "pre" ? 3 : 1, longest + 1))
        if name == "pre" {
          append(ticks + "\n" + body + (body.hasSuffix("\n") ? "" : "\n") + ticks, block: 1)
        } else {
          let pad = body.hasPrefix("`") || body.hasSuffix("`") ? " " : ""
          append(ticks + pad + body + pad + ticks)
        }
      default:
        append(body)
      }
    }
    if !cells.isEmpty { table?.rows.append(cells) }
    if tag == "table", let table {
      let role = attribute(parent, "role")?.lowercased()
      let layout = role == "presentation" || role == "none"
      append(table.render(layout: layout), block: 1)
    }
    return result
  }
}
