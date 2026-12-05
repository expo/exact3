// @exact/purchases real iOS Swift 6 host adapter (LLP 1210.005 D2/D4, P12, P14).
// Implements single-flight StoreKit 2 purchasing and transaction verification with zero globals.

import ExactModules
import Foundation
import StoreKit

@_cdecl("exact_pkg_purchases_core_entry")
public func exact_pkg_purchases_core_entry() -> UInt32 {
  1
}

public struct PurchaseReceiptRecord: Sendable, Equatable {
  public let transactionId: String
  public let productId: String

  public init(transactionId: String, productId: String) {
    self.transactionId = transactionId
    self.productId = productId
  }
}

/// Single-flight StoreKit 2 billing adapter conforming to ExactModuleSlice.
@MainActor
public final class PurchasesModule: ExactModuleSlice {
  public let packageId: String = "@exact/purchases"
  public let sliceName: String = "core"

  private let sessionId: UInt64
  private var destroyed: Bool = false
  private var activePurchaseRequestId: UInt64?

  public init(sessionId: UInt64) {
    self.sessionId = sessionId
  }

  public func purchase(context: CallContext, productId: String) async throws
    -> PurchaseReceiptRecord
  {
    guard !destroyed else {
      throw ModuleCallError.cancelled(requestId: context.requestId)
    }
    guard context.sessionId == sessionId else {
      throw ModuleCallError.invalidArgument(field: "sessionId", detail: "session mismatch")
    }
    guard context.foreground, context.userActivation || context.origin == .userGesture else {
      throw ModuleCallError.grantDenied(capability: "purchases")
    }
    let trimmed = productId.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !trimmed.isEmpty, trimmed.utf8.count <= 256 else {
      throw ModuleCallError.custom(
        code: "UnknownProduct", message: "productId must be 1..256 bytes")
    }
    guard activePurchaseRequestId == nil else {
      throw ModuleCallError.busy(resource: "billing-sheet")
    }

    activePurchaseRequestId = context.requestId
    defer {
      if activePurchaseRequestId == context.requestId {
        activePurchaseRequestId = nil
      }
    }

    let products = try await Product.products(for: [trimmed])
    guard !destroyed else {
      throw ModuleCallError.cancelled(requestId: context.requestId)
    }
    guard let product = products.first else {
      throw ModuleCallError.custom(
        code: "UnknownProduct",
        message: "StoreKit product not found: \(trimmed)"
      )
    }

    let outcome = try await product.purchase()
    guard !destroyed else {
      throw ModuleCallError.cancelled(requestId: context.requestId)
    }
    switch outcome {
    case .success(let verification):
      switch verification {
      case .verified(let transaction):
        await transaction.finish()
        return PurchaseReceiptRecord(
          transactionId: String(transaction.id),
          productId: transaction.productID
        )
      case .unverified(_, let error):
        throw ModuleCallError.custom(
          code: "VerificationFailed",
          message: error.localizedDescription
        )
      }
    case .userCancelled:
      throw ModuleCallError.custom(code: "UserCancelled", message: "purchase cancelled by user")
    case .pending:
      throw ModuleCallError.custom(
        code: "PendingApproval",
        message: "purchase is awaiting external approval"
      )
    @unknown default:
      throw ModuleCallError.custom(code: "UserCancelled", message: "unknown StoreKit outcome")
    }
  }

  public func destroy(sessionId: UInt64) async {
    guard sessionId == self.sessionId else {
      return
    }
    destroyed = true
    activePurchaseRequestId = nil
  }
}
