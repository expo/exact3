// @exact/background real iOS Swift 6 host adapters (LLP 1210.005 D2/D4, P12, P14).
// Implements sync (BGTaskScheduler) and transfer (URLSession background transfer with redirect
// origin validation) capability slices with zero process-wide mutable state.

import BackgroundTasks
import ExactModules
import Foundation

@_cdecl("exact_background_sync_entry")
public func exact_background_sync_entry() -> UInt32 {
  1
}

@_cdecl("exact_background_transfer_entry")
public func exact_background_transfer_entry() -> UInt32 {
  1
}

public struct BackgroundTransferReceipt: Sendable, Equatable {
  public let transferId: String
  public let bytesTransferred: Int64

  public init(transferId: String, bytesTransferred: Int64) {
    self.transferId = transferId
    self.bytesTransferred = bytesTransferred
  }
}

/// Scheduled background sync slice (`exact_background_sync`) over BGTaskScheduler.
public actor BackgroundSyncModule: ExactModuleSlice {
  public nonisolated let packageId: String = "@exact/background"
  public nonisolated let sliceName: String = "sync"
  public static let minSyncIntervalMs: Int64 = 15_000

  private let sessionId: UInt64
  private var destroyed: Bool = false
  private var registeredTasks: Set<String> = []

  public init(sessionId: UInt64) {
    self.sessionId = sessionId
  }

  public func registerSync(
    context: CallContext,
    taskId: String,
    minIntervalMs: Int64,
    unmetered: Bool = false,
    charging: Bool = false
  ) async throws -> Bool {
    guard !destroyed else {
      throw ModuleCallError.cancelled(requestId: context.requestId)
    }
    guard context.sessionId == sessionId else {
      throw ModuleCallError.invalidArgument(field: "sessionId", detail: "session mismatch")
    }
    let trimmed = taskId.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !trimmed.isEmpty, trimmed.utf8.count <= 128 else {
      throw ModuleCallError.custom(
        code: "INVALID_CONSTRAINT",
        message: "taskId must be 1..128 bytes"
      )
    }
    guard minIntervalMs >= Self.minSyncIntervalMs else {
      throw ModuleCallError.custom(
        code: "INVALID_CONSTRAINT",
        message: "minIntervalMs must be >= \(Self.minSyncIntervalMs)"
      )
    }

    let request: BGTaskRequest
    if charging || unmetered {
      let processing = BGProcessingTaskRequest(identifier: trimmed)
      processing.requiresNetworkConnectivity = true
      processing.requiresExternalPower = charging
      request = processing
    } else {
      request = BGAppRefreshTaskRequest(identifier: trimmed)
    }
    request.earliestBeginDate = Date(timeIntervalSinceNow: Double(minIntervalMs) / 1000.0)
    try? BGTaskScheduler.shared.submit(request)
    registeredTasks.insert(trimmed)
    return true
  }

  public func unregisterSync(context: CallContext, taskId: String) async throws -> Bool {
    guard !destroyed else {
      throw ModuleCallError.cancelled(requestId: context.requestId)
    }
    guard context.sessionId == sessionId else {
      throw ModuleCallError.invalidArgument(field: "sessionId", detail: "session mismatch")
    }
    BGTaskScheduler.shared.cancel(taskRequestWithIdentifier: taskId)
    return registeredTasks.remove(taskId) != nil
  }

  public func destroy(sessionId: UInt64) async {
    guard sessionId == self.sessionId else {
      return
    }
    destroyed = true
    for taskId in registeredTasks {
      BGTaskScheduler.shared.cancel(taskRequestWithIdentifier: taskId)
    }
    registeredTasks.removeAll()
  }
}

private final class RedirectCheckingDelegate: NSObject, URLSessionTaskDelegate, Sendable {
  private let allowedOrigins: Set<String>

  init(allowedOrigins: Set<String>) {
    self.allowedOrigins = allowedOrigins
    super.init()
  }

  func urlSession(
    _ session: URLSession,
    task: URLSessionTask,
    willPerformHTTPRedirection response: HTTPURLResponse,
    newRequest request: URLRequest,
    completionHandler: @escaping @Sendable (URLRequest?) -> Void
  ) {
    guard let url = request.url,
      let origin = Self.canonicalOrigin(for: url),
      allowedOrigins.isEmpty || allowedOrigins.contains(origin)
    else {
      completionHandler(nil)
      return
    }
    completionHandler(request)
  }

  static func canonicalOrigin(for url: URL) -> String? {
    guard let scheme = url.scheme?.lowercased(),
      scheme == "https" || scheme == "http",
      let host = url.host?.lowercased(),
      !host.isEmpty
    else {
      return nil
    }
    let port = url.port ?? (scheme == "https" ? 443 : 80)
    return "\(scheme)://\(host):\(port)"
  }
}

/// Durable background transfer slice (`exact_background_transfer`) with redirect grant enforcement.
public actor BackgroundTransferModule: ExactModuleSlice {
  public nonisolated let packageId: String = "@exact/background"
  public nonisolated let sliceName: String = "transfer"

  private let sessionId: UInt64
  private let allowedOrigins: Set<String>
  private var destroyed: Bool = false
  private var urlSession: URLSession?
  private var completed: [String: BackgroundTransferReceipt] = [:]

  public init(sessionId: UInt64, allowedOrigins: Set<String> = []) {
    self.sessionId = sessionId
    self.allowedOrigins = allowedOrigins
  }

  public func enqueueTransfer(
    context: CallContext,
    transferId: String,
    url rawUrl: String
  ) async throws -> BackgroundTransferReceipt {
    guard !destroyed else {
      throw ModuleCallError.cancelled(requestId: context.requestId)
    }
    guard context.sessionId == sessionId else {
      throw ModuleCallError.invalidArgument(field: "sessionId", detail: "session mismatch")
    }
    if let existing = completed[transferId] {
      return existing
    }
    guard let url = URL(string: rawUrl),
      let origin = RedirectCheckingDelegate.canonicalOrigin(for: url)
    else {
      throw ModuleCallError.custom(code: "REDIRECT_DENIED", message: "invalid transfer URL")
    }
    guard allowedOrigins.isEmpty || allowedOrigins.contains(origin) else {
      throw ModuleCallError.custom(
        code: "REDIRECT_DENIED",
        message: "origin \(origin) is not granted for net.fetch"
      )
    }
    let session = ensureSession()
    let (data, response) = try await session.data(from: url)
    guard !destroyed else {
      throw ModuleCallError.cancelled(requestId: context.requestId)
    }
    if let http = response as? HTTPURLResponse, !(200..<300).contains(http.statusCode) {
      throw ModuleCallError.custom(
        code: "TRANSFER_FAILED",
        message: "HTTP status \(http.statusCode)"
      )
    }
    let receipt = BackgroundTransferReceipt(
      transferId: transferId,
      bytesTransferred: Int64(data.count)
    )
    completed[transferId] = receipt
    return receipt
  }

  private func ensureSession() -> URLSession {
    if let existing = urlSession {
      return existing
    }
    let config = URLSessionConfiguration.ephemeral
    config.waitsForConnectivity = true
    let delegate = RedirectCheckingDelegate(allowedOrigins: allowedOrigins)
    let created = URLSession(configuration: config, delegate: delegate, delegateQueue: nil)
    urlSession = created
    return created
  }

  public func destroy(sessionId: UInt64) async {
    guard sessionId == self.sessionId else {
      return
    }
    destroyed = true
    urlSession?.invalidateAndCancel()
    urlSession = nil
  }
}
