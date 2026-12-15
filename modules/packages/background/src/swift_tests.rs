//! Runs the iOS adapter's registration store and wake on macOS. `BackgroundTasks` is
//! unavailable there, so a boundary double of the scheduler and request types stands in for
//! it; the adapter, its generated interface and the runtime compile unchanged.

use crate::schema;
use exact_module_schema::codegen::generate_swift6;
use std::path::{Path, PathBuf};
use std::process::Command;

const ADAPTER: &str = include_str!("../swift/ExactBackground.swift");

/// The `BackgroundTasks` types the adapter names, with no scheduling behind them.
const BACKGROUND_TASKS_DOUBLE: &str = r#"
import Foundation

open class BGTaskRequest: @unchecked Sendable {
  public let identifier: String
  public var earliestBeginDate: Date?
  public init(identifier: String) { self.identifier = identifier }
}

public final class BGAppRefreshTaskRequest: BGTaskRequest, @unchecked Sendable {}

public final class BGProcessingTaskRequest: BGTaskRequest, @unchecked Sendable {
  public var requiresNetworkConnectivity = false
  public var requiresExternalPower = false
}

open class BGTask: @unchecked Sendable {
  public let identifier: String
  public var expirationHandler: (() -> Void)?
  public init(identifier: String) { self.identifier = identifier }
  open func setTaskCompleted(success: Bool) {}
}

public final class BGTaskScheduler: @unchecked Sendable {
  public static let shared = BGTaskScheduler()
  public func submit(_ taskRequest: BGTaskRequest) throws {}
  public func cancel(taskRequestWithIdentifier identifier: String) {}
}
"#;

const PROBE: &str = r#"
import BackgroundTasks
import ExactModules
import Foundation

final class Scheduler: ExactBackgroundTaskScheduling, @unchecked Sendable {
  let lock = NSLock()
  var submitted: [String] = []
  var cancelled: [String] = []
  var onSubmit: (() -> Void)?
  func submit(_ taskRequest: BGTaskRequest) throws {
    let hook: (() -> Void)? = lock.withLock {
      submitted.append(taskRequest.identifier)
      defer { onSubmit = nil }
      return onSubmit
    }
    hook?()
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

/// A store owner whose outbox holds three entries; each is claimed inside `wake.claim` and
/// sent (recorded under the wake's account) after the claim returns.
final class Owner: ExactBackgroundStoreOwnerWake, @unchecked Sendable {
  let lock = NSLock()
  var calls = 0
  var interruptions = 0
  var outbox = ["e0", "e1", "e2"]
  var drained: [String] = []
  var beforeDrain: (() -> Void)?
  var beforeClaim: (() -> Void)?
  var insideClaim: (() -> Void)?
  var afterSend: (() -> Void)?
  func take(_ hook: inout (() -> Void)?) -> (() -> Void)? {
    lock.withLock {
      defer { hook = nil }
      return hook
    }
  }
  func drainOutbox(
    wake: ExactBackgroundWakeAuthority,
    isExpired: @escaping @Sendable () -> Bool
  ) -> ExactWakeOutcome {
    lock.withLock { calls += 1 }
    take(&beforeDrain)?()
    while !isExpired() {
      take(&beforeClaim)?()
      let claimed: String?? = wake.claim {
        take(&insideClaim)?()
        return lock.withLock { outbox.isEmpty ? nil : outbox.removeFirst() }
      }
      guard let claimed else { return .unknown }
      guard claimed != nil else { return .drained }
      lock.withLock { drained.append(wake.accountId) }
      take(&afterSend)?()
    }
    return .unknown
  }
  func recordInterruptedUnknown(taskId: String, reason: String) {
    lock.withLock { interruptions += 1 }
  }
}

final class Flags: @unchecked Sendable {
  let lock = NSLock()
  var signedOut = false
  var interleaved = false
}

func context(_ session: UInt64, _ request: UInt64) -> CallContext {
  CallContext(
    sessionId: session, generation: 1, owner: 1, requestId: request, origin: .app,
    userActivation: false, foreground: true)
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

func chmod(_ url: URL, _ mode: Int) throws {
  try FileManager.default.setAttributes([.posixPermissions: mode], ofItemAtPath: url.path)
}

@main
struct Probe {
  static func main() throws {
    let root = URL(fileURLWithPath: CommandLine.arguments[1])
    let file = root.appendingPathComponent("registrations.json")

    // A registration whose atomic write fails is never submitted, and the write's error
    // reaches the caller. The directory exists and the file does not, so the read and the
    // directory creation succeed and only the write itself can fail.
    let readOnly = root.appendingPathComponent("read-only")
    try FileManager.default.createDirectory(at: readOnly, withIntermediateDirectories: true)
    try chmod(readOnly, 0o555)
    let unwritable = ExactBackgroundFileRegistrationStore(
      file: readOnly.appendingPathComponent("registrations.json"))
    let refused = Scheduler()
    let blocked = ExactBackgroundSession(
      sessionId: 1, generation: 1, store: unwritable, scheduler: refused)
    var failure: (any Error)?
    do {
      try blocked.registerSync(sync("t", "acct-a"), context: context(1, 1))
    } catch {
      failure = error
    }
    try chmod(readOnly, 0o755)
    precondition(failure is CocoaError, "the write failure did not propagate: \(String(describing: failure))")
    precondition(refused.submitted.isEmpty, "submitted a registration that was not written")
    let unwrittenRecord = try unwritable.load(taskId: "t")
    precondition(unwrittenRecord == nil, "an unwritten registration was kept")

    // A corrupt store is an error, never an empty one: nothing overwrites it, sign-out does
    // not report zero schedules, and a wake drains nothing.
    let corruptFile = root.appendingPathComponent("corrupt.json")
    let garbage = Data("{\"t\": not json".utf8)
    try garbage.write(to: corruptFile)
    let corrupt = ExactBackgroundFileRegistrationStore(file: corruptFile)
    let corruptScheduler = Scheduler()
    let corruptSession = ExactBackgroundSession(
      sessionId: 4, generation: 1, store: corrupt, scheduler: corruptScheduler)
    precondition(fails { _ = try corrupt.load(taskId: "t") }, "a corrupt store read as empty")
    let direct = ExactBackgroundRegistration(request: sync("n", "acct-a"), token: "direct")
    precondition(fails { try corrupt.save(direct) }, "a direct save over a corrupt store succeeded")
    precondition(
      fails { try corruptSession.registerSync(sync("n", "acct-a"), context: context(4, 1)) },
      "a save over a corrupt store succeeded")
    precondition(
      fails { _ = try corruptSession.cancelSchedules(forAccount: "acct-a") },
      "sign-out reported a corrupt store as empty")
    let corruptOwner = Owner()
    precondition(wake(corruptSession, "t", corruptOwner) == false, "a corrupt wake succeeded")
    precondition(corruptOwner.calls == 0, "a wake drained from a corrupt store")
    let corruptBytes = try Data(contentsOf: corruptFile)
    precondition(corruptBytes == garbage, "a corrupt store was overwritten")
    precondition(corruptScheduler.submitted.isEmpty, "submitted over a corrupt store")

    // An unreadable store is an error too, and keeps its bytes.
    let lockedFile = root.appendingPathComponent("locked.json")
    let locked = ExactBackgroundFileRegistrationStore(file: lockedFile)
    let lockedSession = ExactBackgroundSession(
      sessionId: 5, generation: 1, store: locked, scheduler: Scheduler())
    try lockedSession.registerSync(sync("l", "acct-a"), context: context(5, 1))
    let original = try Data(contentsOf: lockedFile)
    try chmod(lockedFile, 0o000)
    let lockedLoad = fails { _ = try locked.load(taskId: "l") }
    let lockedDirectSave = fails { try locked.save(direct) }
    let lockedSave = fails {
      try lockedSession.registerSync(sync("m", "acct-a"), context: context(5, 2))
    }
    let lockedSignOut = fails { _ = try lockedSession.cancelSchedules(forAccount: "acct-a") }
    try chmod(lockedFile, 0o600)
    precondition(lockedLoad, "an unreadable store read as empty")
    precondition(lockedDirectSave, "a direct save over an unreadable store succeeded")
    precondition(lockedSave, "a save over an unreadable store succeeded")
    precondition(lockedSignOut, "sign-out reported an unreadable store as empty")
    let lockedBytes = try Data(contentsOf: lockedFile)
    precondition(lockedBytes == original, "an unreadable store was overwritten")

    // A saved registration is on disk before the submit: a fresh store reads it back.
    let scheduler = Scheduler()
    let store = ExactBackgroundFileRegistrationStore(file: file)
    let session = ExactBackgroundSession(
      sessionId: 2, generation: 1, store: store, scheduler: scheduler)
    try session.registerSync(sync("t", "acct-a"), context: context(2, 1))
    let persisted = try ExactBackgroundFileRegistrationStore(file: file).load(taskId: "t")
    precondition(persisted?.request.accountId == "acct-a", "the registration is not on disk")
    precondition(scheduler.submitted == ["t"], "the registration was not submitted")

    // An ordinary wake drains for the persisted account.
    let owner = Owner()
    precondition(wake(session, "t", owner) == true, "the wake did not complete")
    precondition(owner.drained == ["acct-a", "acct-a", "acct-a"], "drained \(owner.drained)")

    // Expiration can arrive after the owner checks its budget but before it claims a row.
    let expired = Owner()
    var expiredCompletion: Bool?
    session.handleWake(
      taskId: "t", onExpiration: { expire in expired.beforeClaim = expire },
      complete: { expiredCompletion = $0 }, storeOwner: expired)
    precondition(expired.drained.isEmpty && expired.outbox.count == 3, "expired wake claimed a row")
    precondition(expiredCompletion == false, "expired wake reported success")

    let saved = try store.load(taskId: "t")
    precondition(saved == persisted, "expiration dropped the next wake's registration")
    let interrupted = Owner()
    var expireLater: (@Sendable () -> Void)?
    session.handleWake(
      taskId: "t", onExpiration: { expire in
        expireLater = expire
        interrupted.afterSend = {
          expire()
          expire()
        }
      }, complete: { precondition(!$0, "an interrupted send reported success") }, storeOwner: interrupted)
    expireLater?()
    precondition(interrupted.interruptions == 1, "expiration was recorded more than once")
    precondition(interrupted.drained == ["acct-a"] && interrupted.outbox.count == 2,
      "expiration must retain the claimed send and fence later claims")
    precondition(wake(session, "t", interrupted) == true && interrupted.outbox.isEmpty,
      "the next wake could not resume the persisted registration")

    // Sign-out at the claim boundary, after the resubmission: nothing is drained.
    let signedOut = Owner()
    signedOut.beforeDrain = { _ = try? session.cancelSchedules(forAccount: "acct-a") }
    let signedOutCompleted = wake(session, "t", signedOut)
    precondition(signedOut.calls == 1, "the drain was not reached")
    precondition(signedOut.drained.isEmpty, "drained \(signedOut.drained) after sign-out")
    precondition(signedOutCompleted == false, "a signed-out wake reported success")
    let signedOutRecord = try store.load(taskId: "t")
    precondition(signedOutRecord == nil, "sign-out left the registration")

    // Sign-out from another thread while an entry is being claimed waits for the claim, and
    // no entry is claimed after it returns.
    try session.registerSync(sync("t", "acct-a"), context: context(2, 4))
    let raced = Owner()
    let flags = Flags()
    let done = DispatchSemaphore(value: 0)
    raced.insideClaim = {
      Thread.detachNewThread {
        _ = try? session.cancelSchedules(forAccount: "acct-a")
        flags.lock.withLock { flags.signedOut = true }
        done.signal()
      }
      let early = done.wait(timeout: .now() + 0.3) == .success
      flags.lock.withLock { flags.interleaved = early }
    }
    raced.afterSend = {
      if !flags.lock.withLock({ flags.interleaved }) { done.wait() }
    }
    let racedCompleted = wake(session, "t", raced)
    precondition(!flags.interleaved, "sign-out interleaved with a claim")
    precondition(raced.drained == ["acct-a"], "drained \(raced.drained) across a sign-out")
    precondition(racedCompleted == false, "a wake signed out mid-drain reported success")

    // Sign-out during the resubmission: the store owner is not entered at all.
    try session.registerSync(sync("t", "acct-a"), context: context(2, 2))
    scheduler.onSubmit = { _ = try? session.cancelSchedules(forAccount: "acct-a") }
    let fenced = Owner()
    precondition(wake(session, "t", fenced) == true, "the fenced wake did not complete")
    precondition(fenced.calls == 0 && fenced.drained.isEmpty, "a fenced wake drained")

    // Another account takes the task over before the drain: the old wake drains nothing,
    // and the next wake drains for the new account.
    try session.registerSync(sync("t", "acct-a"), context: context(2, 3))
    let other = ExactBackgroundSession(
      sessionId: 3, generation: 1, store: store, scheduler: scheduler)
    let replaced = Owner()
    replaced.beforeDrain = { try? other.registerSync(sync("t", "acct-b"), context: context(3, 1)) }
    precondition(wake(session, "t", replaced) == false, "a replaced wake reported success")
    precondition(replaced.drained.isEmpty, "drained \(replaced.drained) for a replaced registration")
    let next = Owner()
    precondition(wake(other, "t", next) == true, "the new owner's wake did not complete")
    precondition(next.drained == ["acct-b", "acct-b", "acct-b"], "drained \(next.drained)")

    // A failed unregister keeps the schedule and this session's ownership of it, so
    // teardown still deletes it.
    let flaky = FlakyStore(file: root.appendingPathComponent("flaky.json"))
    let flakyScheduler = Scheduler()
    let unregistering = ExactBackgroundSession(
      sessionId: 6, generation: 1, store: flaky, scheduler: flakyScheduler)
    try unregistering.registerSync(sync("u", "acct-a"), context: context(6, 1))
    flaky.failRemove = true
    precondition(
      fails { _ = try unregistering.unregisterSync(taskId: "u", context: context(6, 2)) },
      "a failed delete was not reported")
    precondition(flakyScheduler.cancelled.isEmpty, "a failed unregister cancelled the schedule")
    flaky.failRemove = false
    precondition(unregistering.destroy() == 0, "teardown left a task")
    let unregisteredRecord = try flaky.load(taskId: "u")
    precondition(unregisteredRecord == nil, "a failed unregister dropped ownership")

    // Teardown whose delete fails still cancels the OS request and keeps the task for a retry.
    let tearing = ExactBackgroundSession(
      sessionId: 7, generation: 1, store: flaky, scheduler: flakyScheduler)
    try tearing.registerSync(sync("d", "acct-a"), context: context(7, 1))
    flaky.failRemove = true
    let left = tearing.destroy()
    precondition(flakyScheduler.cancelled.contains("d"), "teardown did not cancel the OS request")
    precondition(left == 1, "teardown did not keep a failed delete for a retry")
    flaky.failRemove = false
    precondition(tearing.destroy() == 0, "the retry left a task")
    let retriedRecord = try flaky.load(taskId: "d")
    precondition(retriedRecord == nil, "the retry did not delete the record")
    print("ok")
  }
}
"#;

fn run(dir: &Path, args: &[&str]) -> Result<(), String> {
    let out = Command::new("xcrun")
        .current_dir(dir)
        .args(args)
        .output()
        .expect("xcrun is required on macOS to run the Swift adapter probe");
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "{args:?} failed:\n{}",
            String::from_utf8_lossy(&out.stderr)
        ))
    }
}

/// Compiles `adapter` with the generated interface, the runtime and the scheduler double,
/// runs the probe, and returns its failure report.
fn run_probe(adapter: &str, tag: &str) -> Result<(), String> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let runtime = root.join("../../apple-runtime/ExactModules.swift");
    let tmp = std::env::temp_dir().join(format!("exact-bg-probe-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(tmp.join("data")).unwrap();
    let stub = generate_swift6(&schema(), "sync", "ExactModules").unwrap();
    std::fs::write(tmp.join("Stub.swift"), stub.content).unwrap();
    std::fs::write(tmp.join("Adapter.swift"), adapter).unwrap();
    std::fs::write(tmp.join("BackgroundTasks.swift"), BACKGROUND_TASKS_DOUBLE).unwrap();
    std::fs::write(tmp.join("Probe.swift"), PROBE).unwrap();
    let library = |module: &str, source: &str| -> Result<(), String> {
        let lib = format!("lib{module}.a");
        run(
            &tmp,
            &[
                "swiftc",
                "-swift-version",
                "6",
                "-warnings-as-errors",
                "-parse-as-library",
                "-emit-library",
                "-static",
                "-emit-module",
                "-module-name",
                module,
                "-o",
                &lib,
                source,
            ],
        )
    };
    let result = library("ExactModules", runtime.to_str().unwrap())
        .and_then(|()| library("BackgroundTasks", "BackgroundTasks.swift"))
        .and_then(|()| {
            run(
                &tmp,
                &[
                    "swiftc",
                    "-swift-version",
                    "6",
                    "-warnings-as-errors",
                    "-parse-as-library",
                    "-I",
                    ".",
                    "-L",
                    ".",
                    "-lExactModules",
                    "-lBackgroundTasks",
                    "Stub.swift",
                    "Adapter.swift",
                    "Probe.swift",
                    "-o",
                    "probe",
                ],
            )
        })
        .and_then(|()| {
            let out = Command::new(tmp.join("probe"))
                .arg(tmp.join("data"))
                .output()
                .unwrap();
            if out.status.success() && out.stdout == b"ok\n" {
                Ok(())
            } else {
                Err(String::from_utf8_lossy(&out.stderr).into_owned())
            }
        });
    let _ = std::fs::remove_dir_all(&tmp);
    result
}

/// Replaces the single occurrence of `anchor` in the adapter.
fn seed(anchor: &str, with: &str) -> String {
    assert_eq!(ADAPTER.matches(anchor).count(), 1, "seed anchor {anchor:?}");
    ADAPTER.replace(anchor, with)
}

#[test]
#[ignore = "compiles ExactBackground.swift with swiftc; run via hourly pkg-background-swift unit"]
fn ios_background_store_and_wake_run_on_macos() {
    assert_eq!(run_probe(ADAPTER, "real"), Ok(()));
}

#[test]
#[ignore = "compiles 10 seeded Swift mutations with swiftc; run via hourly pkg-background-swift unit"]
fn ios_background_swift_seeds_are_refused() {
    let seeds = [
        // Authorization that ignores the persisted registration drains after sign-out.
        (
            "unchecked",
            seed(
                "guard live(), (try? store.load(taskId: taskId)) == registration else",
                "guard live() else",
            ),
            "after sign-out",
        ),
        // The check and the claim in separate critical sections let sign-out in between.
        (
            "split",
            seed(
                "    try store.exclusive {\n      guard live(), (try? store.load(taskId: taskId)) == registration else { return nil }\n      return try claim()\n    }",
                "    let current = store.exclusive {\n      live() && (try? store.load(taskId: taskId)) == registration\n    }\n    guard current else { return nil }\n    return try claim()",
            ),
            "sign-out interleaved with a claim",
        ),
        // A save that swallows its atomic write's error lets the scheduler submit.
        (
            "swallowed",
            seed(
                "try data.write(to: file, options: [.atomic])",
                "try? data.write(to: file, options: [.atomic])",
            ),
            "the write failure did not propagate",
        ),
        // A corrupt file decodes as an empty store.
        (
            "corrupt",
            seed(
                "return try JSONDecoder().decode([String: ExactBackgroundRegistration].self, from: data)",
                "return (try? JSONDecoder().decode([String: ExactBackgroundRegistration].self, from: data)) ?? [:]",
            ),
            "a corrupt store read as empty",
        ),
        // An unreadable file reads as an empty store.
        (
            "unreadable",
            seed(
                "where error.code == .fileReadNoSuchFile",
                "where error.code == .fileReadNoSuchFile || error.code == .fileReadNoPermission",
            ),
            "an unreadable store read as empty",
        ),
        // A save that reads a damaged store as empty overwrites it.
        (
            "save-empty",
            seed(
                "      var all = try read()\n      all[registration.request.taskId] = registration\n",
                "      var all = (try? read()) ?? [:]\n      all[registration.request.taskId] = registration\n",
            ),
            "a direct save over a corrupt store succeeded",
        ),
        // A save that reads an unreadable store as empty overwrites it.
        (
            "save-unreadable",
            seed(
                "      var all = try read()\n      all[registration.request.taskId] = registration\n",
                "      var all: [String: ExactBackgroundRegistration]\n      do {\n        all = try read()\n      } catch let error as CocoaError where error.code == .fileReadNoPermission {\n        all = [:]\n      }\n      all[registration.request.taskId] = registration\n",
            ),
            "a direct save over an unreadable store succeeded",
        ),
        // Unregister gives up ownership before its delete succeeds.
        (
            "early-drop",
            seed(
                "      let existed = try store.load(taskId: taskId) != nil\n",
                "      lock.withLock { _ = ownedTokens.removeValue(forKey: taskId) }\n      let existed = try store.load(taskId: taskId) != nil\n",
            ),
            "a failed unregister dropped ownership",
        ),
        // Teardown cancels the OS request only once the delete succeeds.
        (
            "late-cancel",
            seed(
                "        scheduler.cancel(taskRequestWithIdentifier: id)\n        if (try? store.remove(taskId: id)) != nil {\n          settled.append(id)\n",
                "        if (try? store.remove(taskId: id)) != nil {\n          scheduler.cancel(taskRequestWithIdentifier: id)\n          settled.append(id)\n",
            ),
            "teardown did not cancel the OS request",
        ),
        // Teardown forgets a task whose delete failed.
        (
            "forgotten",
            seed(
                "        if (try? store.remove(taskId: id)) != nil {\n          settled.append(id)\n        }",
                "        _ = try? store.remove(taskId: id)\n        settled.append(id)",
            ),
            "teardown did not keep a failed delete for a retry",
        ),
    ];
    std::thread::scope(|scope| {
        let seeded: Vec<_> = seeds
            .iter()
            .map(|(tag, src, _)| scope.spawn(move || run_probe(src, tag)))
            .collect();
        for ((tag, _, expected), handle) in seeds.iter().zip(seeded) {
            let err = handle.join().unwrap().unwrap_err();
            assert!(err.contains(expected), "seed {tag}: {err}");
        }
    });
}
