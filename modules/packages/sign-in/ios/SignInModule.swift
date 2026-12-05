// @exact/sign-in real iOS Swift 6 host adapters (LLP 1210.005 D2/D4, P12, P14).
// Implements separate apple (ASAuthorizationAppleIDProvider) and google
// (ASWebAuthenticationSession OIDC) capability slices with SHA-256 nonce hashing and zero globals.

import AuthenticationServices
import CryptoKit
import ExactModules
import Foundation
import UIKit

@_cdecl("exact_pkg_sign_in_apple_entry")
public func exact_pkg_sign_in_apple_entry() -> UInt32 {
  1
}

@_cdecl("exact_pkg_sign_in_google_entry")
public func exact_pkg_sign_in_google_entry() -> UInt32 {
  1
}

public enum SignInProviderKind: String, Sendable, Equatable {
  case apple = "apple"
  case google = "google"
}

public enum AppleCredentialStateKind: String, Sendable, Equatable {
  case authorized = "authorized"
  case revoked = "revoked"
  case notFound = "not-found"
  case transferred = "transferred"
}

public struct SignInCredentialRecord: Sendable, Equatable {
  public let provider: SignInProviderKind
  public let identityToken: String
  public let userId: String

  public init(provider: SignInProviderKind, identityToken: String, userId: String) {
    self.provider = provider
    self.identityToken = identityToken
    self.userId = userId
  }
}

private func sha256NonceHex(_ rawNonce: String) throws -> String {
  guard (16...256).contains(rawNonce.utf8.count) else {
    throw ModuleCallError.custom(code: "InvalidNonce", message: "nonce must be 16..256 bytes")
  }
  let digest = SHA256.hash(data: Data(rawNonce.utf8))
  return digest.map { String(format: "%02x", $0) }.joined()
}

/// Native Sign in with Apple capability slice (`exact_pkg_sign_in_apple`).
@MainActor
public final class SignInAppleModule: NSObject, ExactModuleSlice, ASAuthorizationControllerDelegate,
  ASAuthorizationControllerPresentationContextProviding
{
  public let packageId: String = "@exact/sign-in"
  public let sliceName: String = "apple"

  private let sessionId: UInt64
  private weak var anchorWindow: UIWindow?
  private var destroyed: Bool = false
  private var activeRequestId: UInt64?
  private var activeContinuation: CheckedContinuation<SignInCredentialRecord, Error>?

  public init(sessionId: UInt64, anchorWindow: UIWindow? = nil) {
    self.sessionId = sessionId
    self.anchorWindow = anchorWindow
    super.init()
  }

  public func signInWithApple(context: CallContext, nonce: String) async throws
    -> SignInCredentialRecord
  {
    guard !destroyed else {
      throw ModuleCallError.cancelled(requestId: context.requestId)
    }
    guard context.sessionId == sessionId else {
      throw ModuleCallError.invalidArgument(field: "sessionId", detail: "session mismatch")
    }
    guard context.foreground, context.userActivation || context.origin == .userGesture else {
      throw ModuleCallError.grantDenied(capability: "signin.apple")
    }
    guard activeRequestId == nil else {
      throw ModuleCallError.busy(resource: "apple-sheet")
    }
    let hashedNonce = try sha256NonceHex(nonce)

    let provider = ASAuthorizationAppleIDProvider()
    let request = provider.createRequest()
    request.requestedScopes = [.fullName, .email]
    request.nonce = hashedNonce

    let controller = ASAuthorizationController(authorizationRequests: [request])
    controller.delegate = self
    controller.presentationContextProvider = self

    let requestId = context.requestId
    return try await withTaskCancellationHandler {
      try await withCheckedThrowingContinuation { continuation in
        self.activeRequestId = requestId
        self.activeContinuation = continuation
        controller.performRequests()
      }
    } onCancel: {
      Task { @MainActor [weak self] in
        self?.cancel(requestId: requestId)
      }
    }
  }

  public func getAppleCredentialState(context: CallContext, userId: String) async throws
    -> AppleCredentialStateKind
  {
    guard !destroyed else {
      throw ModuleCallError.cancelled(requestId: context.requestId)
    }
    guard context.sessionId == sessionId else {
      throw ModuleCallError.invalidArgument(field: "sessionId", detail: "session mismatch")
    }
    let state = try await ASAuthorizationAppleIDProvider().credentialState(forUserID: userId)
    switch state {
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
  }

  public func presentationAnchor(for controller: ASAuthorizationController) -> ASPresentationAnchor
  {
    if let anchorWindow {
      return anchorWindow
    }
    for scene in UIApplication.shared.connectedScenes {
      if let windowScene = scene as? UIWindowScene,
        let keyWindow = windowScene.windows.first(where: { $0.isKeyWindow })
      {
        return keyWindow
      }
    }
    return UIWindow()
  }

  nonisolated public func authorizationController(
    controller: ASAuthorizationController,
    didCompleteWithAuthorization authorization: ASAuthorization
  ) {
    let credential = authorization.credential as? ASAuthorizationAppleIDCredential
    let tokenData = credential?.identityToken
    let userId = credential?.user ?? ""
    Task { @MainActor [weak self] in
      guard let self, let continuation = self.activeContinuation else {
        return
      }
      let requestId = self.activeRequestId ?? 0
      self.activeRequestId = nil
      self.activeContinuation = nil
      guard let tokenData, let token = String(data: tokenData, encoding: .utf8), !token.isEmpty
      else {
        continuation.resume(throwing: ModuleCallError.cancelled(requestId: requestId))
        return
      }
      continuation.resume(
        returning: SignInCredentialRecord(
          provider: .apple,
          identityToken: token,
          userId: userId
        )
      )
    }
  }

  nonisolated public func authorizationController(
    controller: ASAuthorizationController,
    didCompleteWithError error: Error
  ) {
    let message = error.localizedDescription
    Task { @MainActor [weak self] in
      guard let self, let continuation = self.activeContinuation else {
        return
      }
      self.activeRequestId = nil
      self.activeContinuation = nil
      continuation.resume(throwing: ModuleCallError.custom(code: "Cancelled", message: message))
    }
  }

  public func cancel(requestId: UInt64) {
    guard activeRequestId == requestId else {
      return
    }
    let continuation = activeContinuation
    activeRequestId = nil
    activeContinuation = nil
    continuation?.resume(throwing: ModuleCallError.cancelled(requestId: requestId))
  }

  public func destroy(sessionId: UInt64) async {
    guard sessionId == self.sessionId else {
      return
    }
    destroyed = true
    if let requestId = activeRequestId {
      cancel(requestId: requestId)
    }
  }
}

/// Native Sign in with Google capability slice (`exact_pkg_sign_in_google`).
@MainActor
public final class SignInGoogleModule: NSObject, ExactModuleSlice,
  ASWebAuthenticationPresentationContextProviding
{
  public let packageId: String = "@exact/sign-in"
  public let sliceName: String = "google"

  private let sessionId: UInt64
  private weak var anchorWindow: UIWindow?
  private var destroyed: Bool = false
  private var activeRequestId: UInt64?
  private var activeSession: ASWebAuthenticationSession?
  private var activeContinuation: CheckedContinuation<SignInCredentialRecord, Error>?

  public init(sessionId: UInt64, anchorWindow: UIWindow? = nil) {
    self.sessionId = sessionId
    self.anchorWindow = anchorWindow
    super.init()
  }

  public func signInWithGoogle(
    context: CallContext,
    nonce: String,
    clientId: String,
    callbackScheme: String
  ) async throws -> SignInCredentialRecord {
    guard !destroyed else {
      throw ModuleCallError.cancelled(requestId: context.requestId)
    }
    guard context.sessionId == sessionId else {
      throw ModuleCallError.invalidArgument(field: "sessionId", detail: "session mismatch")
    }
    guard context.foreground, context.userActivation || context.origin == .userGesture else {
      throw ModuleCallError.grantDenied(capability: "signin.google")
    }
    guard activeRequestId == nil else {
      throw ModuleCallError.busy(resource: "google-sheet")
    }
    let hashedNonce = try sha256NonceHex(nonce)
    var comps = URLComponents(string: "https://accounts.google.com/o/oauth2/v2/auth")!
    comps.queryItems = [
      URLQueryItem(name: "client_id", value: clientId),
      URLQueryItem(name: "response_type", value: "id_token"),
      URLQueryItem(name: "scope", value: "openid email profile"),
      URLQueryItem(name: "nonce", value: hashedNonce),
      URLQueryItem(name: "redirect_uri", value: "\(callbackScheme):/oauth2redirect"),
    ]
    guard let authUrl = comps.url else {
      throw ModuleCallError.invalidArgument(
        field: "clientId", detail: "failed to construct OIDC URL")
    }

    let requestId = context.requestId
    return try await withTaskCancellationHandler {
      try await withCheckedThrowingContinuation { continuation in
        let session = ASWebAuthenticationSession(
          url: authUrl,
          callbackURLScheme: callbackScheme
        ) { [weak self] callbackUrl, error in
          Task { @MainActor in
            guard let self, self.activeRequestId == requestId,
              let pending = self.activeContinuation
            else {
              return
            }
            self.activeRequestId = nil
            self.activeSession = nil
            self.activeContinuation = nil
            if let error {
              pending.resume(
                throwing: ModuleCallError.custom(
                  code: "Cancelled",
                  message: error.localizedDescription
                )
              )
              return
            }
            let fragment = callbackUrl?.fragment ?? ""
            let token = Self.extractParam(named: "id_token", from: fragment) ?? ""
            guard !token.isEmpty else {
              pending.resume(throwing: ModuleCallError.cancelled(requestId: requestId))
              return
            }
            pending.resume(
              returning: SignInCredentialRecord(
                provider: .google,
                identityToken: token,
                userId: "google-oidc-user"
              )
            )
          }
        }
        session.presentationContextProvider = self
        self.activeRequestId = requestId
        self.activeSession = session
        self.activeContinuation = continuation
        if !session.start() {
          self.activeRequestId = nil
          self.activeSession = nil
          self.activeContinuation = nil
          continuation.resume(
            throwing: ModuleCallError.custom(
              code: "Cancelled",
              message: "failed to start Google ASWebAuthenticationSession"
            )
          )
        }
      }
    } onCancel: {
      Task { @MainActor [weak self] in
        self?.cancel(requestId: requestId)
      }
    }
  }

  public func presentationAnchor(for session: ASWebAuthenticationSession) -> ASPresentationAnchor {
    if let anchorWindow {
      return anchorWindow
    }
    for scene in UIApplication.shared.connectedScenes {
      if let windowScene = scene as? UIWindowScene,
        let keyWindow = windowScene.windows.first(where: { $0.isKeyWindow })
      {
        return keyWindow
      }
    }
    return UIWindow()
  }

  private nonisolated static func extractParam(named key: String, from query: String) -> String? {
    for part in query.split(separator: "&") {
      let kv = part.split(separator: "=", maxSplits: 1)
      if kv.count == 2 && kv[0] == key {
        return String(kv[1]).removingPercentEncoding
      }
    }
    return nil
  }

  public func cancel(requestId: UInt64) {
    guard activeRequestId == requestId else {
      return
    }
    let session = activeSession
    let continuation = activeContinuation
    activeRequestId = nil
    activeSession = nil
    activeContinuation = nil
    session?.cancel()
    continuation?.resume(throwing: ModuleCallError.cancelled(requestId: requestId))
  }

  public func destroy(sessionId: UInt64) async {
    guard sessionId == self.sessionId else {
      return
    }
    destroyed = true
    if let requestId = activeRequestId {
      cancel(requestId: requestId)
    }
  }
}
