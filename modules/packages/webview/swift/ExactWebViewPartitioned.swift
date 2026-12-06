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
    try await WKWebsiteDataStore.remove(forIdentifier: uuid)
    index.remove(args.partitionId)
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
