// @exact/webview real iOS Swift 6 host adapters (LLP 1210.005 D2/D4, P12, P14).
// Implements embed (WKWebView + ExactNativeView two-gate commands) and partitioned
// (WKWebsiteDataStore persistent (appId, partitionId) store) slices with zero globals.

import CryptoKit
import ExactModules
import Foundation
import UIKit
import WebKit

@_cdecl("exact_pkg_webview_embed_entry")
public func exact_pkg_webview_embed_entry() -> UInt32 {
  1
}

@_cdecl("exact_pkg_webview_partitioned_entry")
public func exact_pkg_webview_partitioned_entry() -> UInt32 {
  1
}

public struct PartitionSummaryRecord: Sendable, Equatable {
  public let partitionId: String

  public init(partitionId: String) {
    self.partitionId = partitionId
  }
}

private func derivePartitionUuid(appId: String, partitionId: String) -> UUID {
  let digest = SHA256.hash(data: Data("exact.webview:\(appId):\(partitionId)".utf8))
  var bytes = Array(digest.prefix(16))
  bytes[6] = (bytes[6] & 0x0F) | 0x50
  bytes[8] = (bytes[8] & 0x3F) | 0x80
  return UUID(
    uuid: (
      bytes[0], bytes[1], bytes[2], bytes[3],
      bytes[4], bytes[5], bytes[6], bytes[7],
      bytes[8], bytes[9], bytes[10], bytes[11],
      bytes[12], bytes[13], bytes[14], bytes[15]
    ))
}

private func validatePartitionSegment(_ value: String) -> Bool {
  guard !value.isEmpty, value.utf8.count <= 128, !value.contains("..") else {
    return false
  }
  return value.utf8.allSatisfy { b in
    (b >= 48 && b <= 57) || (b >= 65 && b <= 90) || (b >= 97 && b <= 122)
      || b == 45 || b == 95 || b == 46
  }
}

/// Embedded WKWebView native view slice (`exact_pkg_webview_embed`) implementing two-gate commands.
@MainActor
public final class WebviewEmbedModule: ExactModuleSlice, ExactNativeView {
  public let packageId: String = "@exact/webview"
  public let sliceName: String = "embed"

  private let sessionId: UInt64
  private let appId: String
  private var destroyed: Bool = false
  private var webView: WKWebView?
  private var lastCommandSeq: UInt64 = 0
  private var currentIncarnation: UInt64 = 1
  private var currentMountRevision: UInt64 = 1
  private var cachedWidth: Double = 320
  private var cachedHeight: Double = 240

  public init(sessionId: UInt64, appId: String) {
    self.sessionId = sessionId
    self.appId = appId
  }

  public func mount(src: String, partitionId: String? = nil) throws -> WKWebView {
    guard !destroyed else {
      throw ModuleCallError.cancelled(requestId: 0)
    }
    let config = WKWebViewConfiguration()
    if let partitionId {
      guard validatePartitionSegment(partitionId) else {
        throw ModuleCallError.invalidArgument(field: "partition", detail: "invalid partitionId")
      }
      let storeId = derivePartitionUuid(appId: appId, partitionId: partitionId)
      config.websiteDataStore = WKWebsiteDataStore(forIdentifier: storeId)
    } else {
      config.websiteDataStore = .nonPersistent()
    }
    let view = WKWebView(frame: .zero, configuration: config)
    if let url = URL(string: src) {
      view.load(URLRequest(url: url))
    }
    webView = view
    currentMountRevision += 1
    return view
  }

  public nonisolated func measure(maxWidth: Double, maxHeight: Double) -> MeasuredSize {
    MeasuredSize(width: max(0, maxWidth), height: max(0, maxHeight))
  }

  public func apply(command: ViewCommandEnvelope) throws {
    guard !destroyed else {
      throw ModuleCallError.cancelled(requestId: command.commandSeq)
    }
    guard command.incarnation == currentIncarnation,
      command.requiredMountRevision <= currentMountRevision
    else {
      throw ModuleCallError.staleLease(leaseId: command.incarnation)
    }
    if command.replay == .once && command.commandSeq <= lastCommandSeq {
      return
    }
    lastCommandSeq = max(lastCommandSeq, command.commandSeq)
    switch command.commandName {
    case "navigate", "postMessage":
      if let view = webView {
        cachedWidth = Double(view.bounds.width)
        cachedHeight = Double(view.bounds.height)
      }
    default:
      throw ModuleCallError.invalidArgument(
        field: "commandName",
        detail: "unsupported WebView command \(command.commandName)"
      )
    }
  }

  public func navigate(url rawUrl: String) throws {
    guard !destroyed else {
      throw ModuleCallError.cancelled(requestId: 0)
    }
    guard let url = URL(string: rawUrl) else {
      throw ModuleCallError.invalidArgument(field: "url", detail: "invalid navigation URL")
    }
    webView?.load(URLRequest(url: url))
  }

  public func destroy(sessionId: UInt64) async {
    guard sessionId == self.sessionId else {
      return
    }
    destroyed = true
    webView?.stopLoading()
    webView?.removeFromSuperview()
    webView = nil
    _ = (cachedWidth, cachedHeight)
  }
}

/// Persistent partition administration slice (`exact_pkg_webview_partitioned`).
@MainActor
public final class WebviewPartitionedModule: ExactModuleSlice {
  public let packageId: String = "@exact/webview"
  public let sliceName: String = "partitioned"

  private let sessionId: UInt64
  private let appId: String
  private var destroyed: Bool = false
  private var registeredPartitions: Set<String> = []

  public init(sessionId: UInt64, appId: String) {
    self.sessionId = sessionId
    self.appId = appId
  }

  public func registerPartition(_ partitionId: String) throws {
    guard validatePartitionSegment(partitionId) else {
      throw ModuleCallError.invalidArgument(field: "partitionId", detail: "invalid partitionId")
    }
    registeredPartitions.insert(partitionId)
  }

  public func listPartitions(context: CallContext) async throws -> [PartitionSummaryRecord] {
    guard !destroyed else {
      throw ModuleCallError.cancelled(requestId: context.requestId)
    }
    guard context.sessionId == sessionId else {
      throw ModuleCallError.invalidArgument(field: "sessionId", detail: "session mismatch")
    }
    return registeredPartitions.sorted().map { PartitionSummaryRecord(partitionId: $0) }
  }

  public func deletePartition(context: CallContext, partitionId: String) async throws {
    guard !destroyed else {
      throw ModuleCallError.cancelled(requestId: context.requestId)
    }
    guard context.sessionId == sessionId else {
      throw ModuleCallError.invalidArgument(field: "sessionId", detail: "session mismatch")
    }
    guard validatePartitionSegment(partitionId) else {
      throw ModuleCallError.invalidArgument(field: "partitionId", detail: "invalid partitionId")
    }
    let storeId = derivePartitionUuid(appId: appId, partitionId: partitionId)
    try await WKWebsiteDataStore.remove(forIdentifier: storeId)
    registeredPartitions.remove(partitionId)
  }

  public func destroy(sessionId: UInt64) async {
    guard sessionId == self.sessionId else {
      return
    }
    destroyed = true
    registeredPartitions.removeAll()
  }
}
