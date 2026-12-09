import BackgroundTasks
import ExactModules
import Foundation

final class Scheduler: ExactBackgroundTaskScheduling, @unchecked Sendable {
  let lock = NSLock()
  var submitted: [String] = []
  var cancelled: [String] = []
  var failSubmit = false
  func submit(_ taskRequest: BGTaskRequest) throws {
    try lock.withLock {
      if failSubmit { throw CocoaError(.featureUnsupported) }
      submitted.append(taskRequest.identifier)
    }
  }
  func cancel(taskRequestWithIdentifier identifier: String) {
    lock.withLock { cancelled.append(identifier) }
  }
}

/// The file store, with removals that fail while `failRemove` is set.
final class FlakyStore: ExactBackgroundRegistrationStore, @unchecked Sendable {
  let inner: ExactBackgroundFileRegistrationStore
  var failRemove = false
  init(file: URL) { inner = ExactBackgroundFileRegistrationStore(file: file) }
  func exclusive<T>(_ body: () throws -> T) rethrows -> T { try inner.exclusive(body) }
  func load(taskId: String) throws -> ExactBackgroundRegistration? {
    try inner.load(taskId: taskId)
  }
  func loadAll() throws -> [ExactBackgroundRegistration] { try inner.loadAll() }
  func save(_ registration: ExactBackgroundRegistration) throws { try inner.save(registration) }
  func remove(taskId: String) throws {
    if failRemove { throw CocoaError(.fileWriteUnknown) }
    try inner.remove(taskId: taskId)
  }
}

/// A store owner whose outbox holds three entries, each claimed under the wake's authority.
final class Owner: ExactBackgroundStoreOwnerWake, @unchecked Sendable {
  let lock = NSLock()
  var calls = 0
  var outbox = ["e0", "e1", "e2"]
  var drained: [String] = []
  var beforeDrain: (() -> Void)?
  func drainOutbox(
    wake: ExactBackgroundWakeAuthority,
    isExpired: @escaping @Sendable () -> Bool
  ) -> ExactWakeOutcome {
    let hook: (() -> Void)? = lock.withLock {
      calls += 1
      defer { beforeDrain = nil }
      return beforeDrain
    }
    hook?()
    while !isExpired() {
      let claimed: String?? = wake.claim {
        lock.withLock { outbox.isEmpty ? nil : outbox.removeFirst() }
      }
      guard let claimed else { return .unknown }
      guard claimed != nil else { return .drained }
      lock.withLock { drained.append(wake.accountId) }
    }
    return .unknown
  }
  func recordInterruptedUnknown(taskId: String, reason: String) {}
}

func ctx(_ session: UInt64, _ request: UInt64) -> CallContext {
  context(session: session, request: request)
}

func sync(_ taskId: String, _ accountId: String) -> ExactBackgroundSyncRequest {
  ExactBackgroundSyncRequest(taskId: taskId, accountId: accountId, minIntervalMs: 900_000)
}

func wake(_ session: ExactBackgroundSession, _ taskId: String, _ owner: Owner) -> Bool? {
  var completed: Bool?
  session.handleWake(
    taskId: taskId, onExpiration: { _ in }, complete: { completed = $0 }, storeOwner: owner)
  return completed
}

func fails(_ body: () throws -> Void) -> Bool {
  do {
    try body()
    return false
  } catch {
    return true
  }
}

@main
struct Probe {
  static func main() async {
    let checks = Checks()
    let root = FileManager.default.temporaryDirectory.appendingPathComponent(
      "background-\(UUID().uuidString)")
    try? FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
    let file = root.appendingPathComponent("registrations.json")

    // The platform scheduler refuses a task this process never declared; the registration
    // it refused is not kept.
    let platformStore = ExactBackgroundFileRegistrationStore(
      file: root.appendingPathComponent("platform.json"))
    let platform = ExactBackgroundSession(sessionId: 9, generation: 1, store: platformStore)
    checks.that(
      fails { try platform.registerSync(sync("undeclared", "acct-a"), context: ctx(9, 1)) },
      "the platform scheduler accepted an undeclared task")
    checks.that(
      (try? platformStore.load(taskId: "undeclared")) == .some(nil),
      "a registration the scheduler refused was kept")

    // A saved registration is on disk before the submit: a fresh store reads it back.
    let scheduler = Scheduler()
    let store = ExactBackgroundFileRegistrationStore(file: file)
    let session = ExactBackgroundSession(
      sessionId: 2, generation: 1, store: store, scheduler: scheduler)
    try? session.registerSync(sync("t", "acct-a"), context: ctx(2, 1))
    let persisted = try? ExactBackgroundFileRegistrationStore(file: file).load(taskId: "t")
    checks.that(persisted?.request.accountId == "acct-a", "the registration is not on disk")
    checks.that(scheduler.submitted == ["t"], "the registration was not submitted")
    checks.that(
      fails { try session.registerSync(sync("s", "acct-a"), context: ctx(3, 1)) },
      "a call from another session's context was accepted")

    // A failed submit restores the prior record.
    scheduler.failSubmit = true
    checks.that(
      fails { try session.registerSync(sync("t", "acct-b"), context: ctx(2, 2)) },
      "a failed submit was not reported")
    scheduler.failSubmit = false
    checks.that(
      (try? store.load(taskId: "t"))??.request.accountId == "acct-a",
      "a failed replacement took the task from its first owner")

    // A wake drains for the persisted account; after sign-out it drains nothing.
    let owner = Owner()
    checks.that(wake(session, "t", owner) == true, "the wake did not complete")
    checks.that(owner.drained == ["acct-a", "acct-a", "acct-a"], "drained \(owner.drained)")
    let signedOut = Owner()
    signedOut.beforeDrain = { _ = try? session.cancelSchedules(forAccount: "acct-a") }
    let signedOutCompleted = wake(session, "t", signedOut)
    checks.that(
      signedOut.drained.isEmpty && signedOutCompleted == false,
      "a wake drained after sign-out")

    // Another session takes the task over before the drain: the old wake drains nothing.
    try? session.registerSync(sync("t", "acct-a"), context: ctx(2, 3))
    let other = ExactBackgroundSession(
      sessionId: 3, generation: 1, store: store, scheduler: scheduler)
    let replaced = Owner()
    replaced.beforeDrain = { try? other.registerSync(sync("t", "acct-b"), context: ctx(3, 1)) }
    checks.that(wake(session, "t", replaced) == false, "a replaced wake reported success")
    checks.that(replaced.drained.isEmpty, "a wake drained for a replaced registration")

    // Destroying the first session leaves the task the second session took.
    checks.that(session.destroy() == 0, "teardown left a task")
    checks.that(
      (try? store.load(taskId: "t"))??.request.accountId == "acct-b",
      "teardown deleted another session's registration")
    checks.that(
      fails { try session.registerSync(sync("u", "acct-a"), context: ctx(2, 4)) },
      "a destroyed session registered a task")

    // A failed unregister keeps the schedule and its ownership, so teardown still deletes it.
    let flaky = FlakyStore(file: root.appendingPathComponent("flaky.json"))
    let flakyScheduler = Scheduler()
    let unregistering = ExactBackgroundSession(
      sessionId: 6, generation: 1, store: flaky, scheduler: flakyScheduler)
    try? unregistering.registerSync(sync("u", "acct-a"), context: ctx(6, 1))
    flaky.failRemove = true
    checks.that(
      fails { _ = try unregistering.unregisterSync(taskId: "u", context: ctx(6, 2)) },
      "a failed delete was not reported")
    checks.that(flakyScheduler.cancelled.isEmpty, "a failed unregister cancelled the schedule")
    flaky.failRemove = false
    checks.that(unregistering.destroy() == 0, "teardown left a task")
    checks.that(
      (try? flaky.load(taskId: "u")) == .some(nil), "a failed unregister dropped ownership")

    // Teardown whose delete fails still cancels the OS request and keeps the task for a retry.
    let tearing = ExactBackgroundSession(
      sessionId: 7, generation: 1, store: flaky, scheduler: flakyScheduler)
    try? tearing.registerSync(sync("d", "acct-a"), context: ctx(7, 1))
    flaky.failRemove = true
    let left = tearing.destroy()
    checks.that(flakyScheduler.cancelled.contains("d"), "teardown did not cancel the OS request")
    checks.that(left == 1, "teardown did not keep a failed delete for a retry")
    flaky.failRemove = false
    checks.that(tearing.destroy() == 0, "the retry left a task")

    try? FileManager.default.removeItem(at: root)
    checks.finish()
  }
}
