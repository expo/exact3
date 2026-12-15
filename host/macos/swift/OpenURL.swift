// A partial URL cannot outlive the acknowledged batch (LLP 1258.001 D3).
struct MacURLCommand {
  private var text = ""
  private var receiving = false

  @MainActor mutating func consume(_ host: SessionView, _ kind: UInt32, _ arg: UInt32) -> Bool {
    switch kind {
    case 57:
      text = ""
      receiving = true
    case 58:
      guard receiving, let scalar = Unicode.Scalar(arg) else {
        receiving = false
        return true
      }
      text.unicodeScalars.append(scalar)
    case 59:
      guard receiving, !host.retired else { return true }
      receiving = false
      guard let url = AppExternalLinks.destination(text) else {
        NSLog("Exact refused an invalid or unsupported URL.")
        return true
      }
      if !host.externalLinks.open(url) {
        NSLog("No app opened the requested URL.")
      }
    default:
      receiving = false
      return false
    }
    return true
  }
}
