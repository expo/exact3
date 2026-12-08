import ExactModules
import Foundation

/// One transport call held until the probe answers it.
final class Held<T: Sendable>: @unchecked Sendable {
  private let lock = NSLock()
  private var continuation: CheckedContinuation<T, Error>?
  private var early: Result<T, Error>?

  func wait() async throws -> T {
    try await withCheckedThrowingContinuation { next in
      let ready: Result<T, Error>? = lock.withLock {
        if let early { return early }
        continuation = next
        return nil
      }
      if let ready { next.resume(with: ready) }
    }
  }

  func answer(_ result: Result<T, Error>) {
    let pending: CheckedContinuation<T, Error>? = lock.withLock {
      guard let taken = continuation else {
        early = result
        return nil
      }
      continuation = nil
      return taken
    }
    pending?.resume(with: result)
  }

  var waiting: Bool { lock.withLock { continuation != nil } }
}

func code(_ error: Error?) -> String {
  switch error as? ModuleCallError {
  case .custom(let code, _): return code
  case .invalidArgument(let field, _): return "invalid:\(field)"
  case .some(let other): return "\(other)"
  case .none: return error.map { "\($0)" } ?? "none"
  }
}

func until(_ condition: @Sendable () -> Bool) async {
  for _ in 0..<400 where !condition() {
    try? await Task.sleep(nanoseconds: 5_000_000)
  }
}

/// Fails `message` unless cancelled within `seconds`: a wait the adapter never ends fails by
/// name instead of at the runner's deadline.
func watchdog(_ checks: Checks, _ message: String, seconds: UInt64 = 5) -> Task<Void, Never> {
  Task.detached {
    try? await Task.sleep(nanoseconds: seconds * 1_000_000_000)
    if !Task.isCancelled { checks.that(false, message) }
  }
}
