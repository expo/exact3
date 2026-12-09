import ExactModules
import Foundation

/// Counts a probe's checks. The first that fails prints `FAIL <message>` and ends the run;
/// `finish()` prints how many passed.
final class Checks: @unchecked Sendable {
  private let lock = NSLock()
  private var passed = 0

  func that(_ ok: Bool, _ message: String) {
    guard ok else {
      print("FAIL \(message)")
      fflush(stdout)
      exit(1)
    }
    lock.withLock { passed += 1 }
  }

  /// Names the step that follows, so a run that crashes in it is reported as failing there.
  func step(_ name: String) {
    print("step \(name)")
    fflush(stdout)
  }

  /// Clears the active step marker so a later crash is not attributed to an earlier step.
  func endStep() {
    print("step")
    fflush(stdout)
  }

  func finish() -> Never {
    print("passed \(lock.withLock { passed })")
    fflush(stdout)
    exit(0)
  }
}

func context(session: UInt64 = 1, request: UInt64 = 1, gesture: Bool = false) -> CallContext {
  CallContext(
    sessionId: session, generation: 1, owner: 1, requestId: request,
    origin: gesture ? .userGesture : .app, userActivation: gesture, foreground: true)
}
