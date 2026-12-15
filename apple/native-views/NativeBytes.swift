import Foundation

// Contract bytes cross the data boundary as canonical base64. Codable represents
// Swift [UInt8] as numbers. Convert only schema fields that declare bytes.
private indirect enum ExactByteLayout {
  case bytes
  case list(ExactByteLayout)
  case record([String: ExactByteLayout])

  func transcode(_ data: Data, toProvider: Bool) throws -> Data {
    let value = try JSONSerialization.jsonObject(with: data, options: [.fragmentsAllowed])
    return try JSONSerialization.data(
      withJSONObject: convert(value, toProvider), options: [.fragmentsAllowed])
  }

  private func convert(_ value: Any, _ toProvider: Bool) throws -> Any {
    if value is NSNull { return value }
    switch self {
    case .bytes:
      if toProvider, let text = value as? String, let data = Data(base64Encoded: text),
        data.base64EncodedString() == text
      {
        return Array(data)
      }
      if !toProvider, let bytes = value as? [UInt8] { return Data(bytes).base64EncodedString() }
    case .list(let item):
      if let items = value as? [Any] { return try items.map { try item.convert($0, toProvider) } }
    case .record(let fields):
      if var object = value as? [String: Any] {
        for (name, field) in fields {
          if let child = object[name] { object[name] = try field.convert(child, toProvider) }
        }
        return object
      }
    }
    throw ModuleCallError.declaredRefusal(reason: "Invalid bytes in native call")
  }
}
