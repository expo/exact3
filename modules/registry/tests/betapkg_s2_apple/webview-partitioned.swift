import ExactModules
import Foundation
import WebKit

func ctx(session: UInt64 = 1, generation: UInt64 = 1, request: UInt64 = 1) -> CallContext {
  CallContext(
    sessionId: session, generation: generation, owner: 1, requestId: request, origin: .app,
    userActivation: false, foreground: true)
}

/// How a call was refused, or nil when it was served.
@MainActor
func refusal(_ body: () async throws -> Void) async -> String? {
  do {
    try await body()
    return nil
  } catch ModuleCallError.grantDenied(let capability) {
    return "grant:\(capability)"
  } catch ModuleCallError.staleLease {
    return "stale"
  } catch ModuleCallError.cancelled {
    return "cancelled"
  } catch ModuleCallError.invalidArgument(let field, _) {
    return "invalid:\(field)"
  } catch ModuleCallError.custom(let code, _) {
    return code
  } catch {
    return "raw:\(error)"
  }
}

@main
struct Probe {
  @MainActor
  static func main() async {
    let checks = Checks()
    let a = try? exactPartitionUUID(appId: "app", partitionId: "work")
    checks.that(
      a != nil && a == (try? exactPartitionUUID(appId: "app", partitionId: "work")),
      "a partition's identifier is not stable")
    checks.that(
      a != (try? exactPartitionUUID(appId: "app2", partitionId: "work"))
        && a != (try? exactPartitionUUID(appId: "app", partitionId: "home")),
      "two apps or two partitions share a data store identifier")
    let bytes = a.map { withUnsafeBytes(of: $0.uuid) { Array($0) } } ?? []
    checks.that(
      bytes.count == 16 && bytes[6] >> 4 == 5 && bytes[8] >> 6 == 2,
      "a partition identifier is not an RFC 4122 version 5 UUID")
    for bad in ["", "..", "a/b", "a:b", "a..b", String(repeating: "x", count: 129)] {
      checks.that(
        (try? exactPartitionUUID(appId: "app", partitionId: bad)) == nil,
        "an unsafe partition identifier was accepted: \(bad.prefix(8))")
    }

    let suite = "exact.betapkg.probe.\(getpid())"
    let defaults = UserDefaults(suiteName: suite)!
    defer { defaults.removePersistentDomain(forName: suite) }
    let session = ExactWebViewPartitionedSession(
      appId: "app", sessionId: 1, generation: 1, hasAdminGrant: true, index: defaults)
    let neighbour = ExactWebViewPartitionedSession(
      appId: "app2", sessionId: 2, generation: 1, hasAdminGrant: true, index: defaults)
    try? session.recordAttachedPartition("work")
    try? session.recordAttachedPartition("home")
    try? neighbour.recordAttachedPartition("other")
    let listed = try? await session.listPartitions(context: ctx(), args: .init())
    checks.that(
      listed?.map(\.partitionId) == ["home", "work"],
      "the index did not list exactly this app's partitions: \(String(describing: listed))")
    let theirs = try? await neighbour.listPartitions(context: ctx(session: 2), args: .init())
    checks.that(
      theirs?.map(\.partitionId) == ["other"], "another app's partitions leaked into its list")

    let unadmin = ExactWebViewPartitionedSession(
      appId: "app", sessionId: 3, generation: 1, hasAdminGrant: false, index: defaults)
    let denied = await refusal {
      _ = try await unadmin.listPartitions(context: ctx(session: 3), args: .init())
    }
    checks.that(
      denied == "grant:webview.partition.admin", "a list without the admin grant was served")
    let deniedDelete = await refusal {
      try await unadmin.deletePartition(context: ctx(session: 3), args: .init(partitionId: "work"))
    }
    checks.that(
      deniedDelete == "grant:webview.partition.admin",
      "a delete without the admin grant was served")
    let stale = await refusal {
      _ = try await session.listPartitions(context: ctx(generation: 2), args: .init())
    }
    checks.that(stale == "stale", "a call from another generation was served")
    let foreign = await refusal {
      try await session.deletePartition(context: ctx(session: 9), args: .init(partitionId: "work"))
    }
    checks.that(foreign == "stale", "a delete from another session was served")
    let crossApp = await refusal {
      try await session.clearPartition(partitionId: "work", callerAppId: "app2")
    }
    checks.that(crossApp == "grant:webview.partition.crossApp", "another app cleared a partition")
    let invalid = await refusal {
      try await session.deletePartition(context: ctx(), args: .init(partitionId: "../x"))
    }
    checks.that(invalid == "invalid:partitionId", "an unsafe partition delete was not refused")

    // The process's first WebKit call: a removal before WebKit has set itself up.
    checks.step("the process's first WebKit call deletes a partition")
    let deleted = await refusal {
      try await session.deletePartition(context: ctx(), args: .init(partitionId: "home"))
    }
    checks.endStep()
    let afterDelete = try? await session.listPartitions(context: ctx(), args: .init())
    checks.that(
      deleted == nil && afterDelete?.map(\.partitionId) == ["work"],
      "deleting a released partition did not remove it: \(String(describing: deleted))")

    // A partition a live view holds is refused by name, with nothing changed.
    let store = WKWebsiteDataStore(forIdentifier: a!)
    let config = WKWebViewConfiguration()
    config.websiteDataStore = store
    let view = WKWebView(frame: .zero, configuration: config)
    var inUseMessage = ""
    let inUse = await refusal {
      do {
        try await session.deletePartition(context: ctx(), args: .init(partitionId: "work"))
      } catch ModuleCallError.custom(let code, let message) {
        inUseMessage = message
        throw ModuleCallError.custom(code: code, message: message)
      }
    }
    let stillListed = try? await session.listPartitions(context: ctx(), args: .init())
    checks.that(
      inUse == "PartitionDeleteRefused" && stillListed?.map(\.partitionId) == ["work"],
      "an in-use partition was not refused by name with nothing deleted: \(String(describing: inUse))"
    )
    checks.that(
      inUseMessage.hasSuffix("a view of this process still holds it until it is released"),
      "an in-use partition's refusal did not say a view holds it: \(inUseMessage)")
    _ = view
    // Any other removal failure carries WebKit's cause and claims no view holds the store.
    let other = ExactWebViewPartitionedSession.deleteRefusal(
      partitionId: "work", error: CocoaError(.fileWriteNoPermission))
    let otherMessage: String
    if case .custom(let code, let message) = other, code == "PartitionDeleteRefused" {
      otherMessage = message
    } else {
      otherMessage = "\(other)"
    }
    checks.that(
      otherMessage.contains("NSCocoaErrorDomain 513") && !otherMessage.contains("still holds"),
      "a removal that failed for another cause was blamed on a live view: \(otherMessage)")

    await session.destroy(sessionId: 7)
    checks.that(
      (try? await session.listPartitions(context: ctx(), args: .init())) != nil,
      "a destroy naming another session ended this one")
    await session.destroy(sessionId: 1)
    let gone = await refusal { _ = try await session.listPartitions(context: ctx(), args: .init()) }
    checks.that(gone == "cancelled", "a list after destroy was not refused")
    checks.that(
      (try? session.recordAttachedPartition("late")) == nil,
      "a partition was recorded after destroy")
    let lateClear = await refusal {
      try await session.clearPartition(partitionId: "work", callerAppId: "app")
    }
    checks.that(lateClear == "cancelled", "a clear after destroy was not refused")
    checks.finish()
  }
}
