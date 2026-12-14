import Foundation

/// Present only complete requests from the acknowledged command drain (LLP 1258.001 D3).
struct AppleShareDecoder {
  struct Request {
    var origin: UInt32?
    var title = ""
    var text = ""
    var url = ""
    var pictures: [UInt32] = []
    func initialItems() -> [Any]? {
      var items: [Any] = []
      if !text.isEmpty { items.append(text) }
      if !url.isEmpty {
        guard let address = URL(string: url), address.scheme != nil, !address.isFileURL else {
          return nil
        }
        items.append(address)
      }
      return items
    }
  }
  private var request: Request?

  mutating func read(_ kind: UInt32, _ arg: UInt32) -> Request? {
    switch kind {
    case 10, 53:
      request = Request(origin: kind == 10 ? arg : nil)
    case 11...13:
      guard let scalar = Unicode.Scalar(arg) else {
        request = nil
        return nil
      }
      if kind == 11 {
        request?.title.unicodeScalars.append(scalar)
      } else if kind == 12 {
        request?.text.unicodeScalars.append(scalar)
      } else {
        request?.url.unicodeScalars.append(scalar)
      }
    case 14:
      request?.pictures.append(arg)
    case 15:
      let next = request
      request = nil
      return arg == 1 ? next : nil
    default: break
    }
    return nil
  }

  static func refused() {
    NSLog(
      "Share unavailable. Check the URL, picture, and presentation window. File paths require a grant."
    )
  }
}
