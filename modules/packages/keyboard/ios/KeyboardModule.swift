// @exact/keyboard real iOS Swift 6 host adapter (LLP 1210.005 D2/D4, P12, P14).
// Observes UIResponder keyboard frame notifications and dismisses first responder with zero globals.

import ExactModules
import Foundation
import UIKit

@_cdecl("exact_pkg_keyboard_core_entry")
public func exact_pkg_keyboard_core_entry() -> UInt32 {
  1
}

public struct KeyboardMetricsRecord: Sendable, Equatable {
  public let visible: Bool
  public let heightPx: Int
  public let durationMs: Int

  public init(visible: Bool, heightPx: Int, durationMs: Int) {
    self.visible = visible
    self.heightPx = heightPx
    self.durationMs = durationMs
  }
}

/// Per-session iOS software keyboard geometry and dismissal adapter.
@MainActor
public final class KeyboardModule: ExactModuleSlice {
  public let packageId: String = "@exact/keyboard"
  public let sliceName: String = "core"

  private let sessionId: UInt64
  private var destroyed: Bool = false
  private var observers: [NSObjectProtocol] = []
  private var latestMetrics: KeyboardMetricsRecord = KeyboardMetricsRecord(
    visible: false,
    heightPx: 0,
    durationMs: 0
  )
  private var onMetricsChange: (@Sendable (KeyboardMetricsRecord) -> Void)?

  public init(sessionId: UInt64) {
    self.sessionId = sessionId
  }

  public func startObserving(
    onChange: @escaping @Sendable (KeyboardMetricsRecord) -> Void
  ) {
    guard !destroyed else {
      return
    }
    stopObserving()
    onMetricsChange = onChange
    let center = NotificationCenter.default
    let names: [Notification.Name] = [
      UIResponder.keyboardWillShowNotification,
      UIResponder.keyboardWillHideNotification,
      UIResponder.keyboardWillChangeFrameNotification,
    ]
    for name in names {
      let token = center.addObserver(forName: name, object: nil, queue: .main) {
        [weak self] notification in
        let isHide = name == UIResponder.keyboardWillHideNotification
        let endFrame =
          (notification.userInfo?[UIResponder.keyboardFrameEndUserInfoKey] as? NSValue)?.cgRectValue
          ?? .zero
        let durationSec =
          (notification.userInfo?[UIResponder.keyboardAnimationDurationUserInfoKey] as? NSNumber)?
          .doubleValue ?? 0.25
        let height = isHide ? 0 : min(4096, max(0, Int(endFrame.height.rounded())))
        let durationMs = min(2000, max(0, Int((durationSec * 1000.0).rounded())))
        let record = KeyboardMetricsRecord(
          visible: height > 0,
          heightPx: height,
          durationMs: durationMs
        )
        Task { @MainActor [weak self] in
          guard let self, !self.destroyed else {
            return
          }
          self.latestMetrics = record
          self.onMetricsChange?(record)
        }
      }
      observers.append(token)
    }
  }

  public func currentMetrics() -> KeyboardMetricsRecord {
    latestMetrics
  }

  public func dismiss(context: CallContext) async throws {
    guard !destroyed else {
      throw ModuleCallError.cancelled(requestId: context.requestId)
    }
    guard context.sessionId == sessionId else {
      throw ModuleCallError.invalidArgument(field: "sessionId", detail: "session mismatch")
    }
    guard context.foreground else {
      throw ModuleCallError.custom(
        code: "ForegroundRequired",
        message: "keyboard dismiss requires a foreground session"
      )
    }
    UIApplication.shared.sendAction(
      #selector(UIResponder.resignFirstResponder),
      to: nil,
      from: nil,
      for: nil
    )
    latestMetrics = KeyboardMetricsRecord(visible: false, heightPx: 0, durationMs: 0)
  }

  private func stopObserving() {
    let center = NotificationCenter.default
    for token in observers {
      center.removeObserver(token)
    }
    observers.removeAll()
    onMetricsChange = nil
  }

  public func destroy(sessionId: UInt64) async {
    guard sessionId == self.sessionId else {
      return
    }
    destroyed = true
    stopObserving()
  }
}
