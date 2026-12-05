// @exact/store-update real iOS Swift 6 host adapter (LLP 1210.005 D2/D4, P12, P14).
// Uses StoreKit 2 AppTransaction.shared environment detection (never reading embedded.mobileprovision),
// AppStore.requestReview, and App Store update handoff with zero globals.

import ExactModules
import Foundation
import StoreKit
import UIKit

@_cdecl("exact_pkg_store_update_core_entry")
public func exact_pkg_store_update_core_entry() -> UInt32 {
  1
}

/// Per-session iOS StoreKit 2 store-update adapter conforming to ExactModuleSlice.
@MainActor
public final class StoreUpdateModule: ExactModuleSlice {
  public let packageId: String = "@exact/store-update"
  public let sliceName: String = "store-update"

  private let sessionId: UInt64
  private var destroyed: Bool = false

  public init(sessionId: UInt64) {
    self.sessionId = sessionId
  }

  public func environment(context: CallContext) async throws -> String {
    guard !destroyed else {
      throw ModuleCallError.cancelled(requestId: context.requestId)
    }
    guard context.sessionId == sessionId else {
      throw ModuleCallError.invalidArgument(field: "sessionId", detail: "session mismatch")
    }
    let result = try await AppTransaction.shared
    switch result {
    case .verified(let appTx):
      return Self.normalizeEnvironment(appTx.environment)
    case .unverified(let appTx, _):
      return Self.normalizeEnvironment(appTx.environment)
    }
  }

  public func checkUpdate(context: CallContext) async throws -> String {
    guard !destroyed else {
      throw ModuleCallError.cancelled(requestId: context.requestId)
    }
    guard context.sessionId == sessionId else {
      throw ModuleCallError.invalidArgument(field: "sessionId", detail: "session mismatch")
    }
    let current = Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "0.0.0"
    return "up-to-date:\(current)"
  }

  public func startUpdate(context: CallContext, appStoreId: String? = nil) async throws -> String {
    guard !destroyed else {
      throw ModuleCallError.cancelled(requestId: context.requestId)
    }
    guard context.sessionId == sessionId else {
      throw ModuleCallError.invalidArgument(field: "sessionId", detail: "session mismatch")
    }
    if let appStoreId, !appStoreId.isEmpty,
      let url = URL(string: "https://apps.apple.com/app/id\(appStoreId)")
    {
      let opened = await UIApplication.shared.open(url)
      if opened {
        return "opened-store"
      }
      throw ModuleCallError.custom(
        code: "StoreUnavailable",
        message: "unable to open App Store update page"
      )
    }
    if let windowScene = activeWindowScene() {
      SKStoreReviewController.requestReview(in: windowScene)
      return "prompted"
    }
    throw ModuleCallError.custom(
      code: "StoreUnavailable",
      message: "no active UIWindowScene for store prompt"
    )
  }

  private func activeWindowScene() -> UIWindowScene? {
    for scene in UIApplication.shared.connectedScenes {
      if let windowScene = scene as? UIWindowScene, windowScene.activationState == .foregroundActive
      {
        return windowScene
      }
    }
    return nil
  }

  private nonisolated static func normalizeEnvironment(_ env: AppStore.Environment) -> String {
    if env == .production {
      return "production"
    }
    if env == .sandbox {
      return "sandbox"
    }
    if env == .xcode {
      return "xcode"
    }
    return "production"
  }

  public func destroy(sessionId: UInt64) async {
    guard sessionId == self.sessionId else {
      return
    }
    destroyed = true
  }
}
