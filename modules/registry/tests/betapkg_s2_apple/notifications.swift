import ExactModules
import Foundation
import UserNotifications

/// A notification center that records requests and removals. While `holdAdds` is set, each
/// `add` waits until `releaseAdds()`.
final class Center: ExactNotificationCenter, @unchecked Sendable {
  let lock = NSLock()
  weak var delegate: (any UNUserNotificationCenterDelegate)?
  var pending: [String: UNNotificationRequest] = [:]
  var removed: [String] = []
  var holdAdds = false
  var addsEntered = 0
  var held: [CheckedContinuation<Void, Never>] = []

  func add(_ request: UNNotificationRequest) async throws {
    let hold = lock.withLock {
      addsEntered += 1
      return holdAdds
    }
    if hold {
      await withCheckedContinuation { waiter in lock.withLock { held.append(waiter) } }
    }
    lock.withLock { pending[request.identifier] = request }
  }

  func releaseAdds() {
    let waiters = lock.withLock {
      holdAdds = false
      defer { held.removeAll() }
      return held
    }
    for waiter in waiters { waiter.resume() }
  }

  func removePendingNotificationRequests(withIdentifiers identifiers: [String]) {
    lock.withLock {
      for id in identifiers { pending[id] = nil }
      removed += identifiers
    }
  }

  func removeDeliveredNotifications(withIdentifiers identifiers: [String]) {}

  var pendingIds: Set<String> { lock.withLock { Set(pending.keys) } }
}

final class Taps: @unchecked Sendable {
  let lock = NSLock()
  var taps: [ExactNotificationTap] = []
  func add(_ tap: ExactNotificationTap) { lock.withLock { taps.append(tap) } }
  var all: [ExactNotificationTap] { lock.withLock { taps } }
}

final class Flag: @unchecked Sendable {
  let lock = NSLock()
  var value = false
  func set() { lock.withLock { value = true } }
  var isSet: Bool { lock.withLock { value } }
}

func refused(_ raw: String) -> Bool {
  (try? exactValidateNotificationTapUrl(
    raw, allowedSchemes: ["https"], allowedHosts: ["example.com"])) == nil
}

@MainActor
func waitUntil(_ condition: () -> Bool) async -> Bool {
  for _ in 0..<200 {
    if condition() { return true }
    try? await Task.sleep(nanoseconds: 10_000_000)
  }
  return condition()
}

@main
struct Probe {
  @MainActor
  static func main() async {
    let checks = Checks()

    // Tap URLs: only allowed schemes and hosts, no credentials, no traversal.
    checks.that(!refused("https://example.com/item/1"), "an allowed tap URL was refused")
    checks.that(refused("javascript:alert(1)"), "a javascript: tap URL was accepted")
    checks.that(refused("https://evil.test/x"), "a tap URL outside the host allowlist was accepted")
    checks.that(refused("https://user:pw@example.com/"), "a tap URL with credentials was accepted")
    checks.that(refused("https://example.com/a/../b"), "a tap URL with traversal was accepted")
    checks.that(
      refused("http://example.com/"), "a tap URL outside the scheme allowlist was accepted")

    // Two sessions on one center: each schedules under its own scoped identifier.
    let center = Center()
    let tapsA = Taps()
    let tapsB = Taps()
    let a = ExactNotificationsSession(
      sessionId: 7, generation: 1, allowedSchemes: ["https"], allowedHosts: ["example.com"],
      center: center, onTap: { tapsA.add($0) })
    let b = ExactNotificationsSession(
      sessionId: 8, generation: 1, allowedSchemes: ["https"], allowedHosts: ["example.com"],
      center: center, onTap: { tapsB.add($0) })
    let reminder = ExactLocalReminder(
      id: "r1", title: "t", body: "b", tapUrl: "https://example.com/item/1")
    try? await a.scheduleLocal(reminder, context: context(session: 7))
    try? await b.scheduleLocal(reminder, context: context(session: 8))
    checks.that(
      center.pendingIds == ["exact.7.1.r1", "exact.8.1.r1"],
      "requests were not scoped to their sessions: \(center.pendingIds)")
    var bad: Error?
    do {
      try await a.scheduleLocal(
        ExactLocalReminder(id: "r2", title: "t", body: "b", tapUrl: "https://evil.test/"),
        context: context(session: 7))
    } catch { bad = error }
    checks.that(
      bad != nil && !center.pendingIds.contains("exact.7.1.r2"),
      "a reminder with a foreign tap URL was posted")
    var stale: Error?
    do {
      try await a.scheduleLocal(reminder, context: context(session: 8))
    } catch { stale = error }
    checks.that(
      stale as? ModuleCallError == .staleLease(leaseId: 1),
      "a call from another session's context was accepted")

    // A tap reaches only the session whose identifier it carries; a foreign URL arrives empty.
    guard let router = center.delegate as? ExactNotificationsCenterRouter else {
      checks.that(false, "no router was installed")
      checks.finish()
    }
    _ = router.deliverTap(
      identifier: a.scopedIdentifier(for: "r1"), actionId: "open",
      userInfo: ["exact.tapUrl": "https://example.com/item/1"])
    checks.that(
      tapsA.all.map(\.notificationId) == ["r1"] && tapsB.all.isEmpty,
      "a tap for one session reached another: A \(tapsA.all), B \(tapsB.all)")
    _ = router.deliverTap(
      identifier: b.scopedIdentifier(for: "r1"), actionId: "open",
      userInfo: ["exact.tapUrl": "https://evil.test/"])
    checks.that(
      tapsB.all.count == 1 && tapsB.all[0].tapUrl == nil,
      "a tap carrying a foreign URL delivered it: \(tapsB.all)")

    // Destroying A removes only A's requests and stops only A's taps.
    await a.destroy().value
    checks.that(
      center.pendingIds == ["exact.8.1.r1"], "destroy removed another session's requests")
    checks.that(
      !router.deliverTap(identifier: a.scopedIdentifier(for: "r1"), actionId: "x", userInfo: [:])
        && router.deliverTap(
          identifier: b.scopedIdentifier(for: "r1"), actionId: "x", userInfo: [:]),
      "destroy changed another session's taps")

    // A post that passed its check before destroy is swept before destroy returns.
    center.holdAdds = true
    let entered = center.lock.withLock { center.addsEntered }
    let posting = Task { try? await b.scheduleLocal(reminder, context: context(session: 8)) }
    checks.that(
      await waitUntil { center.lock.withLock { center.addsEntered } == entered + 1 },
      "the held post never reached the center")
    let returned = Flag()
    let destroying = Task { @MainActor in
      await b.destroy().value
      returned.set()
    }
    try? await Task.sleep(nanoseconds: 200_000_000)
    checks.that(!returned.isSet, "destroy() returned while a checked post was still to come")
    center.releaseAdds()
    await destroying.value
    await posting.value
    checks.that(center.pendingIds.isEmpty, "a post that passed its check outlived destroy")
    checks.that(center.delegate == nil, "the router outlived its last session")

    // After destroy a post is refused before it reaches the center.
    let before = center.lock.withLock { center.addsEntered }
    var late: Error?
    do { try await b.scheduleLocal(reminder, context: context(session: 8)) } catch { late = error }
    checks.that(
      late != nil && center.lock.withLock { center.addsEntered } == before,
      "a destroyed session posted a reminder")
    checks.finish()
  }
}
