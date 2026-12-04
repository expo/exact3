// @exact/clipboard real iOS Swift 6 host adapter (LLP 1210.005 D2/D4, P12, P14).
// Uses UIPasteboard.general with 64 MiB cap, HTML sanitization, and zero global mutable state.

import ExactModules
import Foundation
import UIKit
import UniformTypeIdentifiers

@_cdecl("exact_clipboard_core_entry")
public func exact_clipboard_core_entry() -> UInt32 {
  1
}

public struct ClipboardTextResult: Sendable, Equatable {
  public let text: String?

  public init(text: String?) {
    self.text = text
  }
}

/// Per-session iOS UIPasteboard adapter conforming to ExactModuleSlice.
@MainActor
public final class ClipboardModule: ExactModuleSlice {
  public let packageId: String = "@exact/clipboard"
  public let sliceName: String = "core"
  public static let maxClipboardBytes: Int = 64 * 1024 * 1024

  private let sessionId: UInt64
  private var destroyed: Bool = false

  public init(sessionId: UInt64) {
    self.sessionId = sessionId
  }

  public func readText(context: CallContext) async throws -> ClipboardTextResult {
    guard !destroyed else {
      throw ModuleCallError.cancelled(requestId: context.requestId)
    }
    guard context.sessionId == sessionId else {
      throw ModuleCallError.invalidArgument(field: "sessionId", detail: "session mismatch")
    }
    guard context.foreground else {
      throw ModuleCallError.custom(
        code: "PERMISSION_DENIED",
        message: "clipboard read requires foreground session"
      )
    }
    return ClipboardTextResult(text: UIPasteboard.general.string)
  }

  public func writeText(context: CallContext, text: String) async throws {
    guard !destroyed else {
      throw ModuleCallError.cancelled(requestId: context.requestId)
    }
    guard context.sessionId == sessionId else {
      throw ModuleCallError.invalidArgument(field: "sessionId", detail: "session mismatch")
    }
    guard text.utf8.count <= Self.maxClipboardBytes else {
      throw ModuleCallError.custom(
        code: "PAYLOAD_TOO_LARGE",
        message: "clipboard text exceeds 64 MiB limit"
      )
    }
    UIPasteboard.general.string = text
  }

  public func writeHtml(context: CallContext, html: String) async throws -> String {
    guard !destroyed else {
      throw ModuleCallError.cancelled(requestId: context.requestId)
    }
    guard context.sessionId == sessionId else {
      throw ModuleCallError.invalidArgument(field: "sessionId", detail: "session mismatch")
    }
    guard html.utf8.count <= Self.maxClipboardBytes else {
      throw ModuleCallError.custom(
        code: "PAYLOAD_TOO_LARGE",
        message: "clipboard HTML exceeds 64 MiB limit"
      )
    }
    let clean = Self.sanitizeHtml(html)
    let plain = clean.replacingOccurrences(
      of: "<[^>]+>",
      with: "",
      options: .regularExpression
    )
    UIPasteboard.general.setItems(
      [
        [
          UTType.html.identifier: clean,
          UTType.utf8PlainText.identifier: plain,
        ]
      ],
      options: [:]
    )
    return clean
  }

  public static func sanitizeHtml(_ input: String) -> String {
    let dropBodyPattern = "<(script|style|iframe|object|embed|svg)\\b[^>]*>[\\s\\S]*?</\\1>"
    let dropVoidPattern = "<(script|style|iframe|object|embed|svg)\\b[^>]*?/?>"
    let step1 = input.replacingOccurrences(
      of: dropBodyPattern,
      with: "",
      options: [.regularExpression, .caseInsensitive]
    )
    let step2 = step1.replacingOccurrences(
      of: dropVoidPattern,
      with: "",
      options: [.regularExpression, .caseInsensitive]
    )
    let stripHandlers = step2.replacingOccurrences(
      of: "\\son[a-zA-Z]+\\s*=\\s*(\"[^\"]*\"|'[^']*'|[^\\s>]+)",
      with: "",
      options: [.regularExpression, .caseInsensitive]
    )
    return stripHandlers.replacingOccurrences(
      of: "(javascript|vbscript|data\\s*:\\s*text/html):",
      with: "",
      options: [.regularExpression, .caseInsensitive]
    )
  }

  public func destroy(sessionId: UInt64) async {
    guard sessionId == self.sessionId else {
      return
    }
    destroyed = true
  }
}
