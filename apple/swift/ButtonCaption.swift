extension Snapshot {
  /// Native layout joins trimmed captions and uses the first contributing text node's font.
  func buttonCaption(_ ids: [UInt32]) -> (title: String, first: UInt32?) {
    var parts = [String]()
    var first: UInt32?
    for id in ids {
      let scalars = text(id).unicodeScalars
      guard let start = scalars.firstIndex(where: { !$0.properties.isWhitespace }),
        let end = scalars.lastIndex(where: { !$0.properties.isWhitespace })
      else { continue }
      if first == nil { first = id }
      parts.append(String(scalars[start...end]))
    }
    return (parts.joined(separator: " "), first)
  }

  func buttonTitleInk(_ title: UInt32?, button: UInt32) -> ExactSceneTextColour? {
    title.flatMap { row($0, .textcolour) } ?? row(button, .textcolour)
  }
}
