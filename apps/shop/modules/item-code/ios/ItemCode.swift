import ExactAppModules
import Foundation

import struct ExactModules.CallContext

final class ItemCodeModule: ExactModule {
  func normalize(context: CallContext, args: LocalItemCode_NormalizeArgs) async throws -> String {
    let text = args.value.trimmingCharacters(in: .whitespacesAndNewlines)
    return String(decoding: text.utf8.map { (97...122).contains($0) ? $0 - 32 : $0 }, as: UTF8.self)
  }
}
