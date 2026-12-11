// Native Apple (iOS/macOS/tvOS) session adapter for `@exact/sign-in` (`apple` slice)
// (LLP 1209.003 D1 row 3, LLP 1172.008 E2/E3/E7/E12).
// Conforms directly to generated `ExactSignInAppleSlice`, wraps `ASAuthorizationAppleIDProvider`
// / `ASAuthorizationController` with strong coordinator retention, once-only continuation
// lifecycle, CryptoKit SHA-256 nonce binding, and links zero Google code (P9).

import CryptoKit
import ExactModules
import Foundation
import os

#if canImport(AuthenticationServices)
  import AuthenticationServices
#endif

/// Session-scoped Apple Sign-In adapter conforming to generated `ExactSignInAppleSlice` (P12).
public final class ExactSignInSession: ExactSignInAppleSlice, Sendable {
  public let packageId: String = "@exact/sign-in"
  public let sliceName: String = "apple"

  #if canImport(AuthenticationServices)
    private struct CoordinatorBox: @unchecked Sendable {
      let coordinator: AppleAuthCoordinator
      let cancelOnDestroy: @Sendable () -> Void
      let cancelForTask: @Sendable () -> Void
    }
  #endif

  private struct State: Sendable {
    var destroyed: Bool = false
    var inFlight: Bool = false
    var revokedUsers: Set<String> = []
    #if canImport(AuthenticationServices)
      var activeCoordinator: CoordinatorBox?
    #endif
  }

  private let lock: OSAllocatedUnfairLock<State>
  private let sessionId: UInt64?
  private let appleClientId: String
  private let anchorProvider: (@MainActor @Sendable () -> AnyObject?)?

  public init(
    sessionId: UInt64? = nil,
    appleClientId: String,
    anchorProvider: (@MainActor @Sendable () -> AnyObject?)? = nil
  ) {
    self.lock = OSAllocatedUnfairLock(initialState: State())
    self.sessionId = sessionId
    self.appleClientId = appleClientId
    self.anchorProvider = anchorProvider
  }

  deinit {
    teardownInternal()
  }

  /// Lowercase hex SHA-256 digest matching Apple's `ASAuthorizationAppleIDRequest.nonce`.
  public static func hashNonceSha256Hex(_ rawNonce: String) throws -> String {
    let bytes = Array(rawNonce.utf8)
    guard (16...256).contains(bytes.count) else {
      throw ModuleCallError.invalidArgument(
        field: "nonce",
        detail: "nonce must be 16..=256 bytes"
      )
    }
    let digest = SHA256.hash(data: Data(bytes))
    return digest.map { String(format: "%02x", $0) }.joined()
  }

  /// Verifies that the decoded JWT payload `nonce` claim matches `expectedHashedNonce`.
  public static func verifyJwtNonce(identityToken: String, expectedHashedNonce: String) throws {
    let parts = identityToken.split(separator: ".", omittingEmptySubsequences: false)
    guard parts.count == 3, !parts[0].isEmpty, !parts[1].isEmpty, !parts[2].isEmpty else {
      throw ModuleCallError.custom(
        code: "InvalidCredential",
        message: "Apple identity token is not a valid compact JWT"
      )
    }
    var base64 = String(parts[1])
      .replacingOccurrences(of: "-", with: "+")
      .replacingOccurrences(of: "_", with: "/")
    let rem = base64.count % 4
    if rem > 0 {
      base64 += String(repeating: "=", count: 4 - rem)
    }
    guard let payloadData = Data(base64Encoded: base64),
      let json = try? JSONSerialization.jsonObject(with: payloadData) as? [String: Any],
      let tokenNonce = json["nonce"] as? String,
      constantTimeEqual(tokenNonce, expectedHashedNonce)
    else {
      throw ModuleCallError.custom(
        code: "NonceMismatch",
        message: "Apple identity token nonce claim mismatch"
      )
    }
  }

  private static func constantTimeEqual(_ lhs: String, _ rhs: String) -> Bool {
    let a = Array(lhs.utf8)
    let b = Array(rhs.utf8)
    guard a.count == b.count else { return false }
    var diff: UInt8 = 0
    for i in 0..<a.count {
      diff |= a[i] ^ b[i]
    }
    return diff == 0
  }

  @MainActor
  public func signInWithApple(
    context: CallContext,
    args: ExactSignIn_SignInWithAppleArgs
  ) async throws -> SignInCredential {
    try ensureAlive()
    try args.validate()
    guard context.foreground else {
      throw ModuleCallError.custom(
        code: "FOREGROUND_REQUIRED",
        message: "signInWithApple requires foreground state"
      )
    }
    guard context.userActivation || context.origin == .userGesture else {
      throw ModuleCallError.custom(
        code: "USER_ACTIVATION_REQUIRED",
        message: "signInWithApple requires user activation"
      )
    }
    guard !appleClientId.isEmpty else {
      throw ModuleCallError.grantDenied(capability: "signin.apple")
    }
    let hashedNonce = try Self.hashNonceSha256Hex(args.nonce)

    #if canImport(AuthenticationServices)
      try lock.withLock { st in
        if st.destroyed {
          throw ModuleCallError.custom(
            code: "SESSION_DESTROYED",
            message: "@exact/sign-in session is destroyed"
          )
        }
        if st.inFlight {
          throw ModuleCallError.busy(resource: "apple-sheet")
        }
        st.inFlight = true
      }

      defer {
        lock.withLock { st in
          st.inFlight = false
          st.activeCoordinator = nil
        }
      }

      let provider = ASAuthorizationAppleIDProvider()
      let request = provider.createRequest()
      request.requestedScopes = [.fullName, .email]
      request.nonce = hashedNonce

      #if os(iOS) || os(macOS)
        let presentationAnchor = anchorProvider?() as? ASPresentationAnchor
      #endif

      let requestId = context.requestId
      let cancelOnTaskCancel: @Sendable () -> Void = { [weak self] in
        guard let self else { return }
        let active = self.lock.withLock { st -> CoordinatorBox? in
          guard st.activeCoordinator?.coordinator.requestId == requestId else { return nil }
          let current = st.activeCoordinator
          st.activeCoordinator = nil
          return current
        }
        active?.cancelForTask()
      }
      let credential: SignInCredential = try await withTaskCancellationHandler {
        try await withCheckedThrowingContinuation { continuation in
          let gate = OSAllocatedUnfairLock<CheckedContinuation<SignInCredential, Error>?>(
            initialState: continuation
          )
          let resumeOnce: @Sendable (Result<SignInCredential, Error>) -> Void = { result in
            let pending = gate.withLock { current -> CheckedContinuation<SignInCredential, Error>? in
              let taken = current
              current = nil
              return taken
            }
            guard let pending else { return }
            switch result {
            case .success(let value):
              pending.resume(returning: value)
            case .failure(let error):
              pending.resume(throwing: error)
            }
          }

          let coordinator = AppleAuthCoordinator(
            requestId: requestId,
            resumeOnce: resumeOnce,
            onComplete: { [weak self] in
              self?.lock.withLock { st in
                st.activeCoordinator = nil
              }
            }
          )
          #if os(iOS) || os(macOS)
            coordinator.presentationAnchor = presentationAnchor
          #endif

          let controller = ASAuthorizationController(authorizationRequests: [request])
          controller.delegate = coordinator
          #if os(iOS) || os(macOS)
            if presentationAnchor != nil {
              controller.presentationContextProvider = coordinator
            }
          #endif
          coordinator.retainController(controller)

          let box = CoordinatorBox(
            coordinator: coordinator,
            cancelOnDestroy: {
              resumeOnce(
                .failure(
                  ModuleCallError.custom(
                    code: "SESSION_DESTROYED",
                    message: "@exact/sign-in session is destroyed"
                  )
                )
              )
            },
            cancelForTask: {
              resumeOnce(.failure(ModuleCallError.cancelled(requestId: requestId)))
            }
          )
          let shouldStart = lock.withLock { st -> Bool in
            guard !st.destroyed else { return false }
            st.activeCoordinator = box
            return true
          }
          guard shouldStart else {
            coordinator.releaseController()
            box.cancelOnDestroy()
            return
          }
          if Task.isCancelled {
            cancelOnTaskCancel()
            return
          }
          controller.performRequests()
        }
      } onCancel: {
        cancelOnTaskCancel()
      }

      try ensureAlive()
      if Task.isCancelled {
        throw ModuleCallError.cancelled(requestId: requestId)
      }
      try Self.verifyJwtNonce(
        identityToken: credential.identityToken,
        expectedHashedNonce: hashedNonce
      )
      lock.withLock { st in
        _ = st.revokedUsers.remove(credential.userId)
      }
      return credential
    #else
      _ = hashedNonce
      throw ModuleCallError.declaredRefusal(
        reason: "AuthenticationServices is unavailable on this platform"
      )
    #endif
  }

  public func getAppleCredentialState(
    context _: CallContext,
    args: ExactSignIn_GetAppleCredentialStateArgs
  ) async throws -> AppleCredentialState {
    try ensureAlive()
    try args.validate()
    let fenced = lock.withLock { $0.revokedUsers.contains(args.userId) }
    if fenced {
      return .revoked
    }
    #if canImport(AuthenticationServices)
      let provider = ASAuthorizationAppleIDProvider()
      let osState = try await provider.credentialState(forUserID: args.userId)
      switch osState {
      case .authorized:
        return .authorized
      case .revoked:
        return .revoked
      case .notFound:
        return .notFound
      case .transferred:
        return .transferred
      @unknown default:
        return .notFound
      }
    #else
      return .notFound
    #endif
  }

  public func revokeCredential(userId: String) {
    lock.withLock { st in
      _ = st.revokedUsers.insert(userId)
    }
  }

  public func destroy(sessionId: UInt64) async {
    if let ownId = self.sessionId, ownId != sessionId {
      return
    }
    teardownInternal()
  }

  private func teardownInternal() {
    #if canImport(AuthenticationServices)
      let active = lock.withLock { st -> CoordinatorBox? in
        st.destroyed = true
        st.inFlight = false
        st.revokedUsers.removeAll()
        let current = st.activeCoordinator
        st.activeCoordinator = nil
        return current
      }
      active?.cancelOnDestroy()
    #else
      lock.withLock { st in
        st.destroyed = true
        st.inFlight = false
        st.revokedUsers.removeAll()
      }
    #endif
  }

  private func ensureAlive() throws {
    let destroyed = lock.withLock { $0.destroyed }
    if destroyed {
      throw ModuleCallError.custom(
        code: "SESSION_DESTROYED",
        message: "@exact/sign-in session is destroyed"
      )
    }
  }
}

#if canImport(AuthenticationServices)
  @MainActor
  private final class AppleAuthCoordinator: NSObject, ASAuthorizationControllerDelegate {
    nonisolated let requestId: UInt64
    private let resumeOnce: @Sendable (Result<SignInCredential, Error>) -> Void
    private let onComplete: @Sendable () -> Void
    private var retainedController: ASAuthorizationController?
    #if os(iOS) || os(macOS)
      var presentationAnchor: ASPresentationAnchor?
    #endif

    init(
      requestId: UInt64,
      resumeOnce: @escaping @Sendable (Result<SignInCredential, Error>) -> Void,
      onComplete: @escaping @Sendable () -> Void
    ) {
      self.requestId = requestId
      self.resumeOnce = resumeOnce
      self.onComplete = onComplete
    }

    func retainController(_ controller: ASAuthorizationController) {
      self.retainedController = controller
    }

    func releaseController() {
      self.retainedController = nil
    }

    func authorizationController(
      controller _: ASAuthorizationController,
      didCompleteWithAuthorization authorization: ASAuthorization
    ) {
      defer {
        retainedController = nil
        onComplete()
      }
      guard let cred = authorization.credential as? ASAuthorizationAppleIDCredential,
        let tokenData = cred.identityToken,
        let token = String(data: tokenData, encoding: .utf8)
      else {
        resumeOnce(
          .failure(
            ModuleCallError.custom(
              code: "InvalidCredential",
              message: "missing Apple identity token"
            )
          )
        )
        return
      }
      resumeOnce(
        .success(
          SignInCredential(
            provider: .apple,
            identityToken: token,
            userId: cred.user
          )
        )
      )
    }

    func authorizationController(
      controller _: ASAuthorizationController,
      didCompleteWithError error: Error
    ) {
      defer {
        retainedController = nil
        onComplete()
      }
      let nsErr = error as NSError
      if nsErr.domain == ASAuthorizationError.errorDomain,
        nsErr.code == ASAuthorizationError.canceled.rawValue
      {
        resumeOnce(.failure(ModuleCallError.cancelled(requestId: requestId)))
      } else {
        resumeOnce(
          .failure(
            ModuleCallError.custom(
              code: "SignInFailed",
              message: error.localizedDescription
            )
          )
        )
      }
    }
  }

  #if os(iOS) || os(macOS)
    extension AppleAuthCoordinator: ASAuthorizationControllerPresentationContextProviding {
      func presentationAnchor(for _: ASAuthorizationController) -> ASPresentationAnchor {
        presentationAnchor ?? ASPresentationAnchor()
      }
    }
  #endif
#endif
