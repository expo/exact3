// @exact/auth-session real iOS Swift 6 host adapter (LLP 1210.005 D2/D4, P12, P14).
// Uses ASWebAuthenticationSession with per-session state, clean cancellation, and zero globals.

import AuthenticationServices
import ExactModules
import Foundation
import UIKit

@_cdecl("exact_pkg_auth_session_core_entry")
public func exact_pkg_auth_session_core_entry() -> UInt32 {
  1
}

public struct AuthSessionCallbackResult: Sendable, Equatable {
  public let callbackUrl: String
  public let ephemeral: Bool

  public init(callbackUrl: String, ephemeral: Bool) {
    self.callbackUrl = callbackUrl
    self.ephemeral = ephemeral
  }
}

@MainActor
private final class PresentationAnchorProvider: NSObject,
  ASWebAuthenticationPresentationContextProviding
{
  private weak var anchorWindow: UIWindow?

  init(anchorWindow: UIWindow?) {
    self.anchorWindow = anchorWindow
  }

  func presentationAnchor(for session: ASWebAuthenticationSession) -> ASPresentationAnchor {
    if let window = anchorWindow {
      return window
    }
    for scene in UIApplication.shared.connectedScenes {
      if let windowScene = scene as? UIWindowScene,
        let keyWindow = windowScene.windows.first(where: { $0.isKeyWindow })
      {
        return keyWindow
      }
    }
    return ASPresentationAnchor()
  }
}

/// Per-session iOS ASWebAuthenticationSession adapter conforming to ExactModuleSlice.
@MainActor
public final class AuthSessionModule: ExactModuleSlice {
  public let packageId: String = "@exact/auth-session"
  public let sliceName: String = "core"

  private let sessionId: UInt64
  private weak var anchorWindow: UIWindow?
  private var destroyed: Bool = false
  private var activeSession: ASWebAuthenticationSession?
  private var activeProvider: PresentationAnchorProvider?
  private var activeRequestId: UInt64?
  private var activeContinuation: CheckedContinuation<AuthSessionCallbackResult, Error>?

  public init(sessionId: UInt64, anchorWindow: UIWindow? = nil) {
    self.sessionId = sessionId
    self.anchorWindow = anchorWindow
  }

  public func openAuthSession(
    context: CallContext,
    url: String,
    callback: String,
    state: String,
    ephemeral: Bool? = nil
  ) async throws -> AuthSessionCallbackResult {
    guard !destroyed else {
      throw ModuleCallError.cancelled(requestId: context.requestId)
    }
    guard context.sessionId == sessionId else {
      throw ModuleCallError.invalidArgument(field: "sessionId", detail: "session mismatch")
    }
    guard context.userActivation || context.origin == .userGesture else {
      throw ModuleCallError.grantDenied(capability: "auth.callback")
    }
    guard activeSession == nil else {
      throw ModuleCallError.busy(resource: "auth-sheet")
    }
    guard let authURL = URL(string: url),
      let scheme = authURL.scheme?.lowercased(),
      scheme == "https"
        || (scheme == "http"
          && (authURL.host == "127.0.0.1" || authURL.host == "localhost" || authURL.host == "::1"))
    else {
      throw ModuleCallError.invalidArgument(
        field: "url",
        detail: "auth URL must use https or loopback http"
      )
    }
    guard !state.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, state.utf8.count <= 512
    else {
      throw ModuleCallError.invalidArgument(
        field: "state",
        detail: "non-empty CSRF state <= 512 bytes required"
      )
    }
    guard let callbackURL = URL(string: callback), let callbackScheme = callbackURL.scheme else {
      throw ModuleCallError.invalidArgument(
        field: "callback",
        detail: "callback URL must carry a valid scheme"
      )
    }

    let preferEphemeral = ephemeral ?? false
    let requestId = context.requestId
    let expectedBase =
      callback.split(whereSeparator: { $0 == "?" || $0 == "#" }).first.map(
        String.init
      ) ?? callback

    return try await withTaskCancellationHandler {
      try await withCheckedThrowingContinuation { continuation in
        let provider = PresentationAnchorProvider(anchorWindow: anchorWindow)
        let webSession = ASWebAuthenticationSession(
          url: authURL,
          callbackURLScheme: callbackScheme
        ) { [weak self] returnedURL, error in
          Task { @MainActor [weak self] in
            self?.finishRequest(
              requestId: requestId,
              expectedBase: expectedBase,
              expectedState: state,
              ephemeral: preferEphemeral,
              returnedURL: returnedURL,
              error: error
            )
          }
        }
        webSession.presentationContextProvider = provider
        webSession.prefersEphemeralWebBrowserSession = preferEphemeral

        self.activeSession = webSession
        self.activeProvider = provider
        self.activeRequestId = requestId
        self.activeContinuation = continuation

        if !webSession.start() {
          self.activeSession = nil
          self.activeProvider = nil
          self.activeRequestId = nil
          let pending = self.activeContinuation
          self.activeContinuation = nil
          pending?.resume(
            throwing: ModuleCallError.custom(
              code: "Cancelled",
              message: "failed to start ASWebAuthenticationSession"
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

  private func finishRequest(
    requestId: UInt64,
    expectedBase: String,
    expectedState: String,
    ephemeral: Bool,
    returnedURL: URL?,
    error: Error?
  ) {
    guard activeRequestId == requestId, let continuation = activeContinuation else {
      return
    }
    activeSession = nil
    activeProvider = nil
    activeRequestId = nil
    activeContinuation = nil

    if let error {
      let nsErr = error as NSError
      if nsErr.domain == ASWebAuthenticationSessionErrorDomain,
        nsErr.code == ASWebAuthenticationSessionError.canceledLogin.rawValue
      {
        continuation.resume(throwing: ModuleCallError.cancelled(requestId: requestId))
      } else {
        continuation.resume(
          throwing: ModuleCallError.custom(code: "AuthFailed", message: error.localizedDescription)
        )
      }
      return
    }
    guard let returnedURL else {
      continuation.resume(throwing: ModuleCallError.cancelled(requestId: requestId))
      return
    }
    let returnedString = returnedURL.absoluteString
    let returnedBase =
      returnedString.split(whereSeparator: { $0 == "?" || $0 == "#" }).first.map(
        String.init
      ) ?? returnedString
    guard returnedBase == expectedBase else {
      continuation.resume(
        throwing: ModuleCallError.custom(
          code: "CallbackMismatch",
          message: "returned callback URL did not match expected callback"
        )
      )
      return
    }
    let components = URLComponents(url: returnedURL, resolvingAgainstBaseURL: false)
    let actualState = components?.queryItems?.first(where: { $0.name == "state" })?.value ?? ""
    guard actualState == expectedState else {
      continuation.resume(
        throwing: ModuleCallError.custom(
          code: "StateMismatch",
          message: "returned OAuth state mismatch"
        )
      )
      return
    }
    continuation.resume(
      returning: AuthSessionCallbackResult(callbackUrl: returnedString, ephemeral: ephemeral)
    )
  }

  public func cancel(requestId: UInt64) {
    guard activeRequestId == requestId else {
      return
    }
    let session = activeSession
    let continuation = activeContinuation
    activeSession = nil
    activeProvider = nil
    activeRequestId = nil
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
