import ExactAppModules
import Foundation

import struct ExactModules.CallContext

final class StockModule: ExactModule {
  func tally(context: CallContext, args: LocalStock_TallyArgs) async throws -> Count {
    let code = args.code
    guard
      args.change == "list"
        || (1...48).contains(code.utf8.count)
          && code.utf8.allSatisfy({ byte in
            switch byte {
            case 45, 46, 48...57, 65...90, 95, 97...122: true
            default: false
            }
          })
    else { throw CocoaError(.coderInvalidValue) }
    let store = UserDefaults.standard
    let key = "stock-v1"
    var counts = store.dictionary(forKey: key) as? [String: Int] ?? [:]
    let before = counts[code] ?? 0
    let after: Int
    switch args.change {
    case "add": after = before + 1
    case "remove": after = max(0, before - 1)
    case "list": after = 0
    default: throw CocoaError(.coderInvalidValue)
    }
    if before != after {
      counts[code] = after == 0 ? nil : after
      store.set(counts, forKey: key)
    }
    let lines = counts.keys.sorted().map { "\($0)  ·  \(counts[$0] ?? 0)" }
    return Count(
      code: code, quantity: String(after), total: String(counts.values.reduce(0, +)),
      summary: lines.joined(separator: "\n"))
  }
}
