// ExactBackground: iOS Swift 6 BGTaskScheduler adapter for `@exact/background`
// (`sync` Beta slice, LLP 1209.003 D1/D2, LLP 1192 D4).
// Session-scoped (zero process-wide mutable state, P12). Persists only its own wake
// registrations and never writes app data directly; re-enters the store owner under a
// bounded budget and records `Unknown` cleanly when OS expiration triggers.

import BackgroundTasks
import ExactModules
import Foundation

public struct ExactBackgroundConstraints: Sendable, Equatable, Codable {
  public let unmetered: Bool
  public let charging: Bool
  public let requiresProcessing: Bool

  public init(unmetered: Bool = false, charging: Bool = false, requiresProcessing: Bool = false) {
    self.unmetered = unmetered
    self.charging = charging
    self.requiresProcessing = requiresProcessing
  }
}

public struct ExactBackgroundSyncRequest: Sendable, Equatable, Codable {
  public let taskId: String
  public let accountId: String
  public let minIntervalMs: Int64
  public let constraints: ExactBackgroundConstraints

  public init(
    taskId: String,
    accountId: String,
    minIntervalMs: Int64,
    constraints: ExactBackgroundConstraints = ExactBackgroundConstraints()
  ) {
    self.taskId = taskId
    self.accountId = accountId
    self.minIntervalMs = minIntervalMs
    self.constraints = constraints
  }
}

/// A registration as persisted across launches. `token` is minted per `registerSync` call,
/// so a session can tell its own record from one another session wrote over it.
public struct ExactBackgroundRegistration: Sendable, Equatable, Codable {
  public let request: ExactBackgroundSyncRequest
  public let token: String

  public init(request: ExactBackgroundSyncRequest, token: String) {
    self.request = request
    self.token = token
  }
}

/// Durable registrations keyed by task id. One store is shared by every session of the
/// process: `exclusive` serializes record changes together with the scheduler calls they
/// gate, which is what keeps a wake from resubmitting a request that was just cancelled.
/// A read that fails throws: only a store that has never been written reads as empty, so a
/// damaged record is never taken for "no registrations" and overwritten.
public protocol ExactBackgroundRegistrationStore: AnyObject, Sendable {
  func exclusive<T>(_ body: () throws -> T) rethrows -> T
  func load(taskId: String) throws -> ExactBackgroundRegistration?
  func loadAll() throws -> [ExactBackgroundRegistration]
  /// Returns only once the record will survive a relaunch; throws if it may not.
  func save(_ registration: ExactBackgroundRegistration) throws
  /// Returns only once the removal will survive a relaunch; throws, changing nothing, if not.
  func remove(taskId: String) throws
}

/// File-backed registration store. Every record lives in one JSON file, replaced atomically
/// on each change; `save` and `remove` return only after the replacement is written and throw
/// the write's error otherwise. A missing file is an empty store; any other read or decode
/// error is thrown and the file left as it is.
public final class ExactBackgroundFileRegistrationStore: ExactBackgroundRegistrationStore,
  @unchecked Sendable
{
  private let lock = NSRecursiveLock()
  private let file: URL

  public init(file: URL) {
    self.file = file
  }

  /// The store in the app's Application Support directory.
  public static func applicationSupport() throws -> ExactBackgroundFileRegistrationStore {
    let directory = try FileManager.default.url(
      for: .applicationSupportDirectory,
      in: .userDomainMask,
      appropriateFor: nil,
      create: true
    )
    return ExactBackgroundFileRegistrationStore(
      file: directory.appendingPathComponent("exact.background.registrations.json")
    )
  }

  public func exclusive<T>(_ body: () throws -> T) rethrows -> T {
    try lock.withLock(body)
  }

  public func load(taskId: String) throws -> ExactBackgroundRegistration? {
    try lock.withLock { try read()[taskId] }
  }

  public func loadAll() throws -> [ExactBackgroundRegistration] {
    try lock.withLock { Array(try read().values) }
  }

  public func save(_ registration: ExactBackgroundRegistration) throws {
    try lock.withLock {
      var all = try read()
      all[registration.request.taskId] = registration
      try write(all)
    }
  }

  public func remove(taskId: String) throws {
    try lock.withLock {
      var all = try read()
      guard all.removeValue(forKey: taskId) != nil else { return }
      try write(all)
    }
  }

  private func read() throws -> [String: ExactBackgroundRegistration] {
    let data: Data
    do {
      data = try Data(contentsOf: file)
    } catch let error as CocoaError where error.code == .fileReadNoSuchFile {
      return [:]
    } catch let error as POSIXError where error.code == .ENOENT {
      return [:]
    }
    return try JSONDecoder().decode([String: ExactBackgroundRegistration].self, from: data)
  }

  private func write(_ all: [String: ExactBackgroundRegistration]) throws {
    let data = try JSONEncoder().encode(all)
    try FileManager.default.createDirectory(
      at: file.deletingLastPathComponent(),
      withIntermediateDirectories: true
    )
    try data.write(to: file, options: [.atomic])
  }
}

/// The `BGTaskScheduler` calls a session makes.
public protocol ExactBackgroundTaskScheduling: AnyObject {
  func submit(_ taskRequest: BGTaskRequest) throws
  func cancel(taskRequestWithIdentifier identifier: String)
}

extension BGTaskScheduler: ExactBackgroundTaskScheduling {}

public enum ExactWakeOutcome: String, Sendable, Equatable {
  case drained
  case unknown
  case budgetExhausted
}

/// The persisted registration a wake drains for. It is current while that exact registration
/// (task, account and registration token) is still the persisted one and its session still
/// live; it stops being current at sign-out, unregister, a newer registration of the task,
/// teardown, expiration, completion, or a store that cannot be read.
public final class ExactBackgroundWakeAuthority: Sendable {
  public let taskId: String
  public let accountId: String
  public let registrationToken: String
  private let registration: ExactBackgroundRegistration
  private let store: ExactBackgroundRegistrationStore
  private let live: @Sendable () -> Bool

  init(
    registration: ExactBackgroundRegistration,
    store: ExactBackgroundRegistrationStore,
    live: @escaping @Sendable () -> Bool
  ) {
    self.taskId = registration.request.taskId
    self.accountId = registration.request.accountId
    self.registrationToken = registration.token
    self.registration = registration
    self.store = store
    self.live = live
  }

  /// Runs `claim` only if this registration is current, in the same critical section as the
  /// check, and returns its result; returns nil without running it otherwise. Sign-out,
  /// unregister and teardown take the same section, so none of them lands between the check
  /// and the claim. The store owner claims one outbox entry here and sends it after return.
  public func claim<T>(_ claim: () throws -> T) rethrows -> T? {
    try store.exclusive {
      guard live(), (try? store.load(taskId: taskId)) == registration else { return nil }
      return try claim()
    }
  }

  public func isCurrent() -> Bool {
    claim { () } != nil
  }
}

public protocol ExactBackgroundStoreOwnerWake: Sendable {
  /// Re-enters LLP 1192 D4 store owner to drain `wake.accountId`'s outbox until completion or
  /// expiration. The owner claims each entry inside `wake.claim`, sends it after the claim
  /// returns, and stops at the first claim that returns nil.
  func drainOutbox(
    wake: ExactBackgroundWakeAuthority,
    isExpired: @escaping @Sendable () -> Bool
  ) -> ExactWakeOutcome
  /// Records `Unknown` when OS expiration interrupts an in-flight outbox send.
  func recordInterruptedUnknown(taskId: String, reason: String)
}

/// Session-scoped iOS BGTaskScheduler adapter (`@exact/background`, `sync` slice)
/// conforming directly to the schema-generated `ExactBackgroundSyncSlice` protocol.
/// The app passes every session the same `ExactBackgroundRegistrationStore`.
///
/// Each task id is submitted as its own OS request identifier, so the app lists its task
/// ids in `BGTaskSchedulerPermittedIdentifiers` (the schema declares the key, filled from
/// the `EXACT_BACKGROUND_TASK_IDENTIFIERS` build setting) and registers a launch handler
/// for each that calls `handleSystemWake`.
public final class ExactBackgroundSession: ExactBackgroundSyncSlice, @unchecked Sendable {
  public let packageId = "@exact/background"
  public let sliceName = "sync"
  public static let minSyncIntervalMs: Int64 = 15_000

  private let lock = NSLock()
  private let sessionId: UInt64
  private let generation: UInt64
  private let defaultAccountId: String
  private let scheduler: ExactBackgroundTaskScheduling
  private let store: ExactBackgroundRegistrationStore
  /// Task id to the token of the registration this session last wrote for it.
  private var ownedTokens: [String: String] = [:]
  private var destroyed = false

  /// Lock order: `store.exclusive` first, then `lock`; never the reverse.
  public init(
    sessionId: UInt64,
    generation: UInt64,
    store: ExactBackgroundRegistrationStore,
    defaultAccountId: String = "default",
    scheduler: ExactBackgroundTaskScheduling = BGTaskScheduler.shared
  ) {
    self.sessionId = sessionId
    self.generation = generation
    self.store = store
    self.defaultAccountId = defaultAccountId
    self.scheduler = scheduler
  }

  public func registerSync(
    context: CallContext,
    args: ExactBackground_RegisterSyncArgs
  ) async throws -> Bool {
    try args.validate()
    try registerSync(
      ExactBackgroundSyncRequest(
        taskId: args.taskId,
        accountId: defaultAccountId,
        minIntervalMs: args.minIntervalMs,
        constraints: ExactBackgroundConstraints(
          unmetered: args.unmetered ?? false,
          charging: args.charging ?? false,
          requiresProcessing: args.charging ?? false
        )
      ),
      context: context
    )
    return true
  }

  public func unregisterSync(
    context: CallContext,
    args: ExactBackground_UnregisterSyncArgs
  ) async throws -> Bool {
    try args.validate()
    return try unregisterSync(taskId: args.taskId, context: context)
  }

  public func destroy(sessionId: UInt64) async {
    guard sessionId == self.sessionId else { return }
    destroy()
  }

  /// Persists the registration before submitting it, so a wake that cold-starts the app
  /// resubmits with this account, interval and constraints. A failed save throws before
  /// anything is submitted; a failed submit restores the prior record.
  public func registerSync(
    _ request: ExactBackgroundSyncRequest,
    context: CallContext
  ) throws {
    guard context.sessionId == sessionId, context.generation == generation else {
      throw ModuleCallError.staleLease(leaseId: context.requestId)
    }
    guard !request.taskId.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
      throw ModuleCallError.invalidArgument(
        field: "taskId",
        detail: "taskId must be non-empty"
      )
    }
    guard !request.accountId.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
      throw ModuleCallError.invalidArgument(
        field: "accountId",
        detail: "accountId must be non-empty"
      )
    }
    guard request.minIntervalMs >= Self.minSyncIntervalMs else {
      throw ModuleCallError.invalidArgument(
        field: "minIntervalMs",
        detail: "minIntervalMs must be >= \(Self.minSyncIntervalMs)"
      )
    }
    let registration = ExactBackgroundRegistration(request: request, token: UUID().uuidString)
    try store.exclusive {
      try lock.withLock {
        if destroyed {
          throw ModuleCallError.cancelled(requestId: context.requestId)
        }
      }
      let prior = try store.load(taskId: request.taskId)
      try store.save(registration)
      do {
        try scheduler.submit(Self.osRequest(for: request))
      } catch {
        if let prior {
          try? store.save(prior)
        } else {
          try? store.remove(taskId: request.taskId)
        }
        throw error
      }
      // `destroy` marks the session before it waits for `store.exclusive`, so a destroy that
      // landed during the submit has not seen this token yet: withdraw it here.
      let destroyedDuringSubmit: Bool = lock.withLock {
        if destroyed { return true }
        ownedTokens[request.taskId] = registration.token
        return false
      }
      if destroyedDuringSubmit {
        scheduler.cancel(taskRequestWithIdentifier: request.taskId)
        if (try? store.remove(taskId: request.taskId)) == nil {
          // Kept for the next `destroy()` to delete.
          lock.withLock { ownedTokens[request.taskId] = registration.token }
        }
        throw ModuleCallError.cancelled(requestId: context.requestId)
      }
    }
  }

  /// Deletes the persisted registration, whoever wrote it, then cancels the OS request, so a
  /// schedule submitted before a relaunch is withdrawn too. A failed delete throws and leaves
  /// the schedule, and this session's ownership of it, as they were.
  public func unregisterSync(taskId: String, context: CallContext) throws -> Bool {
    guard context.sessionId == sessionId, context.generation == generation else {
      throw ModuleCallError.staleLease(leaseId: context.requestId)
    }
    return try store.exclusive {
      try lock.withLock {
        if destroyed {
          throw ModuleCallError.cancelled(requestId: context.requestId)
        }
      }
      let existed = try store.load(taskId: taskId) != nil
      try store.remove(taskId: taskId)
      lock.withLock { _ = ownedTokens.removeValue(forKey: taskId) }
      scheduler.cancel(taskRequestWithIdentifier: taskId)
      return existed
    }
  }

  /// Sign-out fencing (LLP 1209.003 D2): deletes and cancels every persisted registration
  /// owned by `accountId`, including ones submitted before a relaunch. A failed delete throws;
  /// that registration and the ones after it keep their schedules.
  public func cancelSchedules(forAccount accountId: String) throws -> Int {
    try store.exclusive {
      guard !lock.withLock({ destroyed }) else { return 0 }
      let owned = try store.loadAll().filter { $0.request.accountId == accountId }
      var removed: [String] = []
      defer {
        lock.withLock {
          for id in removed {
            ownedTokens.removeValue(forKey: id)
          }
        }
      }
      for registration in owned {
        let id = registration.request.taskId
        try store.remove(taskId: id)
        removed.append(id)
        scheduler.cancel(taskRequestWithIdentifier: id)
      }
      return owned.count
    }
  }

  /// Handles an OS `BGTask` wake, including one that cold-starts the app before any
  /// `registerSync` call in this launch. The next periodic request is submitted from the
  /// persisted registration, read and submitted under `store.exclusive` so unregistering,
  /// signing out or destroying cannot interleave; a task with no registration is completed
  /// without resubmitting or draining, and one whose store cannot be read completes as failed.
  /// The store owner drains for that registration's account only while it stays the persisted
  /// one, so a sign-out or takeover after the resubmission drains nothing. `expirationHandler` is forwarded so the store owner stops immediately
  /// and records `Unknown` on any interrupted send (LLP 1192 D4).
  public func handleSystemWake(
    task: BGTask,
    storeOwner: ExactBackgroundStoreOwnerWake
  ) {
    handleWake(
      taskId: task.identifier,
      onExpiration: { handler in task.expirationHandler = handler },
      complete: { task.setTaskCompleted(success: $0) },
      storeOwner: storeOwner
    )
  }

  func handleWake(
    taskId: String,
    onExpiration: (@escaping @Sendable () -> Void) -> Void,
    complete: (Bool) -> Void,
    storeOwner: ExactBackgroundStoreOwnerWake
  ) {
    // The registration store serializes wake retirement with the owner's durable claim.
    final class WakeState: @unchecked Sendable {
      var active = true
      var expired = false
    }
    let state = WakeState()
    let store = self.store
    func finish(_ success: Bool) {
      let result = store.exclusive {
        state.active = false
        return success && !state.expired
      }
      complete(result)
    }

    onExpiration {
      let interrupted = store.exclusive {
        guard state.active && !state.expired else { return false }
        state.expired = true
        return true
      }
      if interrupted {
        storeOwner.recordInterruptedUnknown(taskId: taskId, reason: "os-expiration")
      }
    }

    enum Resubmission {
      case destroyed
      case unregistered
      case unreadable(any Error)
      case submitted(ExactBackgroundRegistration, failure: (any Error)?)
    }
    let resubmission: Resubmission = store.exclusive {
      guard !lock.withLock({ destroyed }) else { return .destroyed }
      let loaded: ExactBackgroundRegistration?
      do {
        loaded = try store.load(taskId: taskId)
      } catch {
        return .unreadable(error)
      }
      guard let current = loaded else { return .unregistered }
      do {
        try scheduler.submit(Self.osRequest(for: current.request))
        return .submitted(current, failure: nil)
      } catch {
        return .submitted(current, failure: error)
      }
    }
    let registration: ExactBackgroundRegistration
    switch resubmission {
    case .destroyed:
      finish(false)
      return
    case .unregistered:
      finish(true)
      return
    case .unreadable(let error):
      storeOwner.recordInterruptedUnknown(taskId: taskId, reason: "store-unreadable: \(error)")
      finish(false)
      return
    case .submitted(let current, let failure):
      registration = current
      if let failure {
        storeOwner.recordInterruptedUnknown(taskId: taskId, reason: "resubmit-failed: \(failure)")
      }
    }

    let wake = ExactBackgroundWakeAuthority(
      registration: registration,
      store: store,
      live: { [self] in state.active && !state.expired && !lock.withLock({ destroyed }) }
    )
    guard wake.isCurrent() else {
      finish(true)
      return
    }
    let outcome = storeOwner.drainOutbox(wake: wake) {
      store.exclusive { state.expired }
    }
    finish(outcome == .drained && wake.isCurrent())
  }

  /// Marks the session destroyed, then cancels and deletes only registrations whose
  /// persisted token is still the one this session wrote; a task another session has
  /// since re-registered keeps its schedule (P12, E9). The OS request is cancelled even when
  /// the delete fails. A task whose record could not be read or deleted stays owned, and
  /// calling `destroy()` again retries it; the result is how many remain.
  @discardableResult
  public func destroy() -> Int {
    lock.withLock { destroyed = true }
    return store.exclusive {
      let owned: [String: String] = lock.withLock { ownedTokens }
      var settled: [String] = []
      for (id, token) in owned {
        let persisted: ExactBackgroundRegistration?
        do {
          persisted = try store.load(taskId: id)
        } catch {
          continue
        }
        guard persisted?.token == token else {
          settled.append(id)
          continue
        }
        scheduler.cancel(taskRequestWithIdentifier: id)
        if (try? store.remove(taskId: id)) != nil {
          settled.append(id)
        }
      }
      return lock.withLock {
        for id in settled {
          ownedTokens.removeValue(forKey: id)
        }
        return ownedTokens.count
      }
    }
  }

  private static func osRequest(for request: ExactBackgroundSyncRequest) -> BGTaskRequest {
    let bgRequest: BGTaskRequest
    if request.constraints.requiresProcessing || request.constraints.charging
      || request.constraints.unmetered
    {
      let processing = BGProcessingTaskRequest(identifier: request.taskId)
      processing.requiresExternalPower = request.constraints.charging
      processing.requiresNetworkConnectivity = true
      bgRequest = processing
    } else {
      bgRequest = BGAppRefreshTaskRequest(identifier: request.taskId)
    }
    bgRequest.earliestBeginDate = Date(
      timeIntervalSinceNow: Double(request.minIntervalMs) / 1000.0
    )
    return bgRequest
  }
}
