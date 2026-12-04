// @exact/local-auth real iOS Swift 6 host adapter (LLP 1210.005 D2/D4, P12, P14).
// Uses LocalAuthentication (LAContext) with per-session state, clean cancellation, and zero globals.

import ExactModules
import Foundation
import LocalAuthentication

@_cdecl("exact_pkg_local_auth_core_entry")
public func exact_pkg_local_auth_core_entry() -> UInt32 {
  1
}

public enum LocalAuthBiometricStrength: String, Sendable, Equatable {
  case none = "none"
  case weakClass2 = "weak-class2"
  case strongClass3 = "strong-class3"
}

public struct LocalAuthCapabilitiesResult: Sendable, Equatable {
  public let biometry: LocalAuthBiometricStrength
  public let canProtectSecrets: Bool

  public init(biometry: LocalAuthBiometricStrength, canProtectSecrets: Bool) {
    self.biometry = biometry
    self.canProtectSecrets = canProtectSecrets
  }
}

/// Per-session iOS LocalAuthentication adapter conforming to ExactModuleSlice.
public actor LocalAuthModule: ExactModuleSlice {
  public nonisolated let packageId: String = "@exact/local-auth"
  public nonisolated let sliceName: String = "core"

  private let sessionId: UInt64
  private var destroyed: Bool = false
  private var activeRequestId: UInt64?
  private var activeContext: LAContext?

  public init(sessionId: UInt64) {
    self.sessionId = sessionId
  }

  public func canAuthenticate(context: CallContext) async throws -> LocalAuthCapabilitiesResult {
    guard !destroyed else {
      throw ModuleCallError.cancelled(requestId: context.requestId)
    }
    guard context.sessionId == sessionId else {
      throw ModuleCallError.invalidArgument(field: "sessionId", detail: "session mismatch")
    }
    let laContext = LAContext()
    var bioError: NSError?
    let hasBiometrics = laContext.canEvaluatePolicy(
      .deviceOwnerAuthenticationWithBiometrics,
      error: &bioError
    )
    var passcodeError: NSError?
    let hasPasscode = laContext.canEvaluatePolicy(.deviceOwnerAuthentication, error: &passcodeError)

    let biometry: LocalAuthBiometricStrength
    if hasBiometrics {
      switch laContext.biometryType {
      case .faceID, .touchID, .opticID:
        biometry = .strongClass3
      default:
        biometry = .none
      }
    } else {
      biometry = .none
    }
    let canProtect = biometry == .strongClass3 || hasPasscode
    return LocalAuthCapabilitiesResult(biometry: biometry, canProtectSecrets: canProtect)
  }

  public func authenticate(context: CallContext, reason: String) async throws -> Bool {
    guard !destroyed else {
      throw ModuleCallError.cancelled(requestId: context.requestId)
    }
    guard context.sessionId == sessionId else {
      throw ModuleCallError.invalidArgument(field: "sessionId", detail: "session mismatch")
    }
    guard context.foreground else {
      throw ModuleCallError.custom(
        code: "ForegroundRequired",
        message: "local authentication requires a foreground session"
      )
    }
    guard context.userActivation || context.origin == .userGesture else {
      throw ModuleCallError.grantDenied(capability: "local-auth")
    }
    guard !reason.isEmpty, reason.utf8.count <= 256 else {
      throw ModuleCallError.invalidArgument(
        field: "reason",
        detail: "reason must be 1..256 UTF-8 bytes"
      )
    }
    guard activeContext == nil else {
      throw ModuleCallError.busy(resource: "prompt")
    }

    let laContext = LAContext()
    var canError: NSError?
    let policy: LAPolicy =
      laContext.canEvaluatePolicy(.deviceOwnerAuthenticationWithBiometrics, error: &canError)
      ? .deviceOwnerAuthenticationWithBiometrics
      : .deviceOwnerAuthentication

    activeContext = laContext
    activeRequestId = context.requestId
    let requestId = context.requestId

    defer {
      if activeRequestId == requestId {
        activeContext = nil
        activeRequestId = nil
      }
    }

    return try await withTaskCancellationHandler {
      do {
        return try await laContext.evaluatePolicy(policy, localizedReason: reason)
      } catch let err as LAError {
        switch err.code {
        case .userCancel, .appCancel, .systemCancel:
          throw ModuleCallError.custom(code: "UserCancelled", message: err.localizedDescription)
        case .biometryLockout:
          throw ModuleCallError.custom(code: "BiometryLockedOut", message: err.localizedDescription)
        default:
          throw ModuleCallError.custom(code: "LocalAuthFailed", message: err.localizedDescription)
        }
      }
    } onCancel: {
      Task {
        await self.cancel(requestId: requestId)
      }
    }
  }

  public func cancel(requestId: UInt64) {
    guard activeRequestId == requestId else {
      return
    }
    activeContext?.invalidate()
    activeContext = nil
    activeRequestId = nil
  }

  public func destroy(sessionId: UInt64) async {
    guard sessionId == self.sessionId else {
      return
    }
    destroyed = true
    activeContext?.invalidate()
    activeContext = nil
    activeRequestId = nil
  }
}
