// Native Apple (iOS/macOS) session adapter for `@exact/local-auth`
// (LLP 1209.003 D1 row 4, LLP 1172.008 E2/E3/E7/E12).
// Conforms directly to generated `ExactLocalAuthCoreSlice`, wraps `LAContext` per session
// with zero cached unlock across sessions (P12), and guarantees `context.invalidate()` in
// `destroy(sessionId:)`, `deinit` and when the calling task is cancelled.

import ExactModules
import Foundation
import os

#if canImport(LocalAuthentication)
  import LocalAuthentication
#endif

/// Session-scoped Apple LocalAuthentication adapter conforming to `ExactLocalAuthCoreSlice`.
public final class ExactLocalAuthSession: ExactLocalAuthCoreSlice, Sendable {
  public let packageId: String = "@exact/local-auth"
  public let sliceName: String = "core"

  #if canImport(LocalAuthentication) && !os(tvOS)
    private struct ContextBox: @unchecked Sendable {
      let context: LAContext
    }

    /// Evaluates the owner-authentication policy on a context with a reason.
    typealias Evaluation = @MainActor @Sendable (LAContext, String) async throws -> Bool

    private let evaluation: Evaluation
  #endif

  private struct State: Sendable {
    var destroyed: Bool = false
    var inFlight: Bool = false
    #if canImport(LocalAuthentication) && !os(tvOS)
      var activeContext: ContextBox?
    #endif
  }

  private let lock: OSAllocatedUnfairLock<State>
  private let sessionId: UInt64?

  public init(sessionId: UInt64? = nil) {
    self.lock = OSAllocatedUnfairLock(initialState: State())
    self.sessionId = sessionId
    #if canImport(LocalAuthentication) && !os(tvOS)
      self.evaluation = { context, reason in
        try await context.evaluatePolicy(.deviceOwnerAuthentication, localizedReason: reason)
      }
    #endif
  }

  #if canImport(LocalAuthentication) && !os(tvOS)
    /// A session whose prompts run `evaluation` in place of LocalAuthentication's.
    init(sessionId: UInt64? = nil, evaluation: @escaping Evaluation) {
      self.lock = OSAllocatedUnfairLock(initialState: State())
      self.sessionId = sessionId
      self.evaluation = evaluation
    }
  #endif

  deinit {
    invalidateAllInternal()
  }

  public func canAuthenticate(
    context _: CallContext,
    args: ExactLocalAuth_CanAuthenticateArgs
  ) async throws -> LocalAuthCapabilities {
    try ensureAlive()
    try args.validate()
    #if os(tvOS)
      throw ModuleCallError.declaredRefusal(
        reason: "tvOS has no local biometric authentication."
      )
    #elseif canImport(LocalAuthentication)
      let ctx = LAContext()
      defer { ctx.invalidate() }
      var bioError: NSError?
      let hasBiometry = ctx.canEvaluatePolicy(
        .deviceOwnerAuthenticationWithBiometrics,
        error: &bioError
      )
      var passcodeError: NSError?
      let hasPasscode = ctx.canEvaluatePolicy(.deviceOwnerAuthentication, error: &passcodeError)
      let strength: BiometricStrength
      if hasBiometry && ctx.biometryType != .none {
        strength = .strongClass3
      } else {
        strength = .none
      }
      return LocalAuthCapabilities(
        biometry: strength,
        canProtectSecrets: strength == .strongClass3 || hasPasscode
      )
    #else
      return LocalAuthCapabilities(biometry: .none, canProtectSecrets: false)
    #endif
  }

  @MainActor
  public func authenticate(
    context: CallContext,
    args: ExactLocalAuth_AuthenticateArgs
  ) async throws -> Bool {
    try ensureAlive()
    try args.validate()
    guard context.foreground else {
      throw ModuleCallError.custom(
        code: "FOREGROUND_REQUIRED",
        message: "authenticate requires foreground session state"
      )
    }
    guard context.userActivation || context.origin == .userGesture else {
      throw ModuleCallError.custom(
        code: "USER_ACTIVATION_REQUIRED",
        message: "authenticate requires user activation"
      )
    }
    guard !args.reason.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
      throw ModuleCallError.invalidArgument(
        field: "reason",
        detail: "localized reason must be non-empty"
      )
    }

    #if os(tvOS)
      throw ModuleCallError.declaredRefusal(
        reason: "tvOS has no local biometric authentication."
      )
    #elseif canImport(LocalAuthentication)
      let laContext = LAContext()
      laContext.touchIDAuthenticationAllowableReuseDuration = 0
      let contextBox = ContextBox(context: laContext)
      try lock.withLock { st in
        if st.destroyed {
          contextBox.context.invalidate()
          throw ModuleCallError.custom(
            code: "SESSION_DESTROYED",
            message: "@exact/local-auth session is destroyed"
          )
        }
        if st.inFlight {
          contextBox.context.invalidate()
          throw ModuleCallError.busy(resource: "prompt")
        }
        st.inFlight = true
        st.activeContext = contextBox
      }

      defer {
        lock.withLock { st in
          st.inFlight = false
          st.activeContext = nil
        }
        laContext.invalidate()
      }

      do {
        // A cancelled caller ends its prompt: the sheet goes and the evaluation ends.
        let evaluate = evaluation
        let passed = try await withTaskCancellationHandler {
          try await evaluate(contextBox.context, args.reason)
        } onCancel: {
          contextBox.context.invalidate()
        }
        // An evaluation that succeeded as `destroy()` ran or its task was cancelled cannot be
        // retracted by `invalidate()`; the caller is answered as destroyed or cancelled.
        try ensureAlive()
        if Task.isCancelled {
          throw ModuleCallError.custom(code: "UserCancelled", message: "authentication cancelled")
        }
        return passed
      } catch let error as LAError {
        // Check session liveness first so `destroy()` reports SESSION_DESTROYED rather than
        // misreporting an invalidated context as UserCancelled or LocalAuthFailed.
        try ensureAlive()
        // A context invalidated before its evaluation began ends as `invalidContext`.
        if Task.isCancelled {
          throw ModuleCallError.custom(code: "UserCancelled", message: "authentication cancelled")
        }
        switch error.code {
        case .userCancel, .appCancel, .systemCancel:
          throw ModuleCallError.custom(code: "UserCancelled", message: "authentication cancelled")
        case .biometryLockout:
          throw ModuleCallError.custom(
            code: "BiometryLockedOut",
            message: "biometry is locked out; passcode required"
          )
        default:
          throw ModuleCallError.custom(
            code: "LocalAuthFailed",
            message: error.localizedDescription
          )
        }
      }
    #else
      throw ModuleCallError.declaredRefusal(
        reason: "LocalAuthentication is unavailable on this platform"
      )
    #endif
  }

  public func destroy(sessionId: UInt64) async {
    if let ownId = self.sessionId, ownId != sessionId {
      return
    }
    invalidateAllInternal()
  }

  private func invalidateAllInternal() {
    #if canImport(LocalAuthentication) && !os(tvOS)
      let ctx = lock.withLock { st -> ContextBox? in
        st.destroyed = true
        st.inFlight = false
        let existing = st.activeContext
        st.activeContext = nil
        return existing
      }
      ctx?.context.invalidate()
    #else
      lock.withLock { st in
        st.destroyed = true
        st.inFlight = false
      }
    #endif
  }

  private func ensureAlive() throws {
    let destroyed = lock.withLock { $0.destroyed }
    if destroyed {
      throw ModuleCallError.custom(
        code: "SESSION_DESTROYED",
        message: "@exact/local-auth session is destroyed"
      )
    }
  }
}
