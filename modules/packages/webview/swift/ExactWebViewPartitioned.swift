// ExactWebViewPartitioned: iOS Swift 6 persistent partition administration adapter for
// `@exact/webview` (`partitioned` Beta slice, LLP 1209.003 D1/D2, LLP 1172.008.000 §3.1).
// Conforms directly to the schema-generated `ExactWebviewPartitionedSlice` protocol with
// zero `@MainActor` annotations on `ExecutionAffinity::Pool` operations and zero global state (P12).

import ExactModules
import Foundation
import WebKit

/// Session-scoped persistent partition store conforming directly to `ExactWebviewPartitionedSlice`.
public final class ExactWebViewPartitionedSession: ExactWebviewPartitionedSlice,
  @unchecked Sendable
{
  public let packageId = "@exact/webview"
  public let sliceName = "partitioned"

  private let lock = NSLock()
  private let appId: String
  private let sessionId: UInt64
  private let generation: UInt64
  private let hasAdminGrant: Bool
  private let index: ExactPartitionIndex
  private var destroyed = false

  public init(
    appId: String,
    sessionId: UInt64,
    generation: UInt64,
    hasAdminGrant: Bool,
    index: UserDefaults = .standard
  ) {
    self.appId = appId
    self.sessionId = sessionId
    self.generation = generation
    self.hasAdminGrant = hasAdminGrant
    self.index = ExactPartitionIndex(appId: appId, defaults: index)
  }

  /// Records a partition the `embed` slice did not mount itself; its mounts record theirs.
  public func recordAttachedPartition(_ partitionId: String) throws {
    _ = try exactPartitionUUID(appId: appId, partitionId: partitionId)
    try lock.withLock {
      if destroyed {
        throw ModuleCallError.cancelled(requestId: 0)
      }
    }
    index.record(partitionId)
  }

  public func listPartitions(
    context: CallContext,
    args: ExactWebview_ListPartitionsArgs
  ) async throws -> [PartitionSummary] {
    try args.validate()
    guard context.sessionId == sessionId, context.generation == generation else {
      throw ModuleCallError.staleLease(leaseId: context.requestId)
    }
    guard hasAdminGrant else {
      throw ModuleCallError.grantDenied(capability: "webview.partition.admin")
    }
    try lock.withLock {
      if destroyed {
        throw ModuleCallError.cancelled(requestId: context.requestId)
      }
    }
    return index.list().map { PartitionSummary(partitionId: $0) }
  }

  public func deletePartition(
    context: CallContext,
    args: ExactWebview_DeletePartitionArgs
  ) async throws {
    try args.validate()
    guard context.sessionId == sessionId, context.generation == generation else {
      throw ModuleCallError.staleLease(leaseId: context.requestId)
    }
    guard hasAdminGrant else {
      throw ModuleCallError.grantDenied(capability: "webview.partition.admin")
    }
    try lock.withLock {
      if destroyed {
        throw ModuleCallError.cancelled(requestId: context.requestId)
      }
    }
    let uuid = try exactPartitionUUID(appId: appId, partitionId: args.partitionId)
    do {
      try await Self.removeStore(uuid: uuid)
    } catch {
      throw Self.deleteRefusal(partitionId: args.partitionId, error: error)
    }
    index.remove(args.partitionId)
  }

  /// The domain and code WebKit answers a removal with while a view holds the store.
  static let storeInUse = (domain: "WKWebSiteDataStore", code: 1)

  /// A failed removal, as `PartitionDeleteRefused`: an in-use store says a view still holds
  /// it; any other failure carries WebKit's error.
  static func deleteRefusal(partitionId: String, error: Error) -> ModuleCallError {
    let cause = error as NSError
    let reason =
      (cause.domain, cause.code) == storeInUse
      ? "a view of this process still holds it until it is released"
      : "\(cause.domain) \(cause.code): \(cause.localizedDescription)"
    return ModuleCallError.custom(
      code: "PartitionDeleteRefused",
      message: "partition \(partitionId) was not deleted: \(reason)"
    )
  }

  /// Deletes the partition's store on the main actor. WebKit sets itself up only when one of
  /// its objects is made, and a delete before that crashes inside WebKit, so a delete that is
  /// the process's first WebKit call makes a non-persistent store first.
  @MainActor
  private static func removeStore(uuid: UUID) async throws {
    _ = WKWebsiteDataStore.nonPersistent()
    try await WKWebsiteDataStore.remove(forIdentifier: uuid)
  }

  /// Clears stored site data inside `(appId, partitionId)` on sign-out (`webview.partition.admin`).
  public func clearPartition(
    partitionId: String,
    callerAppId: String
  ) async throws {
    guard callerAppId == appId else {
      throw ModuleCallError.grantDenied(capability: "webview.partition.crossApp")
    }
    guard hasAdminGrant else {
      throw ModuleCallError.grantDenied(capability: "webview.partition.admin")
    }
    try lock.withLock {
      if destroyed {
        throw ModuleCallError.cancelled(requestId: 0)
      }
    }
    let uuid = try exactPartitionUUID(appId: appId, partitionId: partitionId)
    await Self.removeSiteData(uuid: uuid)
  }

  /// Removes every data type from the partition's store, keeping the partition itself.
  @MainActor
  private static func removeSiteData(uuid: UUID) async {
    let store = WKWebsiteDataStore(forIdentifier: uuid)
    await store.removeData(
      ofTypes: WKWebsiteDataStore.allWebsiteDataTypes(),
      modifiedSince: .distantPast
    )
  }

  public func destroy(sessionId: UInt64) async {
    guard sessionId == self.sessionId else { return }
    lock.withLock {
      destroyed = true
    }
  }
}
