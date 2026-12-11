// Native Apple (iOS/macOS) session adapter for `@exact/auth-session`
// (LLP 1209.003 D1 row 1, LLP 1172.008 E2/E3/E7/E12).
// Conforms directly to generated `ExactAuthSessionCoreSlice`, wraps
// `ASWebAuthenticationSession` with `prefersEphemeralWebBrowserSession`, enforces
// parsed HTTPS/strict-loopback URLs without userinfo, single active sheet per session,
// and deterministic cancellation in `destroy(sessionId:)`.

import ExactModules
import Foundation
import os

#if canImport(AuthenticationServices)
  import AuthenticationServices
#endif

/// Session-scoped Apple adapter conforming to generated `ExactAuthSessionCoreSlice` (P12).
public final class ExactAuthSessionSlice: ExactAuthSessionCoreSlice, Sendable {
  public let packageId: String = "@exact/auth-session"
  public let sliceName: String = "core"

  #if canImport(AuthenticationServices) && !os(tvOS)
    private struct ActiveSessionBox: @unchecked Sendable {
      let requestId: UInt64
      let session: ASWebAuthenticationSession
      let cancelContinuation: @Sendable () -> Void
      let cancelForTask: @Sendable () -> Void
    }
  #endif

  private struct State: Sendable {
    var destroyed: Bool = false
    var inFlight: Bool = false
    #if canImport(AuthenticationServices) && !os(tvOS)
      var activeSession: ActiveSessionBox?
    #endif
  }

  private let lock: OSAllocatedUnfairLock<State>
  private let sessionId: UInt64?
  private let allowedCallbacks: Set<String>
  private let anchorProvider: (@MainActor @Sendable () -> AnyObject?)?

  public init(
    sessionId: UInt64? = nil,
    allowedCallbacks: Set<String>,
    anchorProvider: (@MainActor @Sendable () -> AnyObject?)? = nil
  ) {
    self.lock = OSAllocatedUnfairLock(initialState: State())
    self.sessionId = sessionId
    self.allowedCallbacks = allowedCallbacks
    self.anchorProvider = anchorProvider
  }

  deinit {
    cancelAllInternal()
  }

  /// Parses `rawUrl` via `URLComponents`, rejects userinfo (`user`/`password`), and allows only
  /// `https:` or strict loopback `http:` (`127.0.0.1`, `::1`, or `localhost`).
  public static func validateAuthUrl(_ rawUrl: String) throws -> URL {
    // `URLComponents` keeps an IPv6 literal's brackets (`[::1]`).
    guard let components = URLComponents(string: rawUrl),
      let scheme = components.scheme?.lowercased(),
      let host = components.host?.lowercased().trimmingCharacters(
        in: CharacterSet(charactersIn: "[]")),
      !host.isEmpty,
      components.user == nil,
      components.password == nil,
      let parsed = components.url
    else {
      throw ModuleCallError.invalidArgument(
        field: "url",
        detail: "auth URL must be a valid https or loopback http URL without userinfo"
      )
    }
    if scheme == "https" {
      return parsed
    }
    if scheme == "http" && (host == "127.0.0.1" || host == "::1" || host == "localhost") {
      return parsed
    }
    throw ModuleCallError.invalidArgument(
      field: "url",
      detail: "auth URL must use https or strict loopback http"
    )
  }

  public static func callbackMatchesGrant(_ callback: String, grant: String) -> Bool {
    if callback == grant {
      return true
    }
    for prefix in ["http://127.0.0.1", "http://localhost", "http://[::1]"] {
      if grant.hasPrefix(prefix) {
        let grantPath = String(grant.dropFirst(prefix.count))
        guard grantPath.isEmpty || grantPath.hasPrefix("/") else { continue }
        let withColon = "\(prefix):"
        if callback.hasPrefix(withColon) {
          let rest = String(callback.dropFirst(withColon.count))
          if let slashIdx = rest.firstIndex(of: "/") {
            let portStr = String(rest[..<slashIdx])
            let cbPath = String(rest[slashIdx...])
            if UInt16(portStr) != nil {
              return cbPath == grantPath || (grantPath.isEmpty && cbPath == "/")
            }
          }
        }
      }
    }
    return false
  }

  public static func verifyCallbackRedirect(
    expectedCallback: String,
    expectedState: String,
    redirectUrl: String
  ) throws -> String {
    let base =
      redirectUrl
      .split(whereSeparator: { $0 == "?" || $0 == "#" })
      .first
      .map(String.init) ?? redirectUrl
    guard callbackMatchesGrant(base, grant: expectedCallback) else {
      throw ModuleCallError.custom(
        code: "CallbackMismatch",
        message: "callback URL did not match expected redirect"
      )
    }
    guard let components = URLComponents(string: redirectUrl) else {
      throw ModuleCallError.custom(
        code: "StateMismatch",
        message: "returned OAuth state did not match request state"
      )
    }
    let items = components.queryItems ?? []
    let states = items.filter { $0.name == "state" }
    let codes = items.filter { $0.name == "code" }
    let errors = items.filter { $0.name == "error" }
    guard states.count <= 1, codes.count <= 1, errors.count <= 1 else {
      throw ModuleCallError.invalidArgument(
        field: "callback",
        detail: "OAuth callback contains duplicate state, code, or error parameter"
      )
    }
    guard
      let actualState = states.first?.value,
      !expectedState.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
      !actualState.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty,
      actualState == expectedState
    else {
      throw ModuleCallError.custom(
        code: "StateMismatch",
        message: "returned OAuth state did not match request state"
      )
    }
    return redirectUrl
  }

  @MainActor
  public func openAuthSession(
    context: CallContext,
    args: ExactAuthSession_OpenAuthSessionArgs
  ) async throws -> AuthResult {
    try ensureAlive()
    try args.validate()
    guard context.foreground else {
      throw ModuleCallError.custom(
        code: "FOREGROUND_REQUIRED",
        message: "openAuthSession requires foreground state"
      )
    }
    guard context.userActivation || context.origin == .userGesture else {
      throw ModuleCallError.custom(
        code: "USER_ACTIVATION_REQUIRED",
        message: "openAuthSession requires user activation"
      )
    }
    guard !args.state.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else {
      throw ModuleCallError.invalidArgument(
        field: "state",
        detail: "state must be non-empty"
      )
    }
    guard allowedCallbacks.contains(where: { Self.callbackMatchesGrant(args.callback, grant: $0) })
    else {
      throw ModuleCallError.grantDenied(capability: "auth.callback")
    }
    let authUrl = try Self.validateAuthUrl(args.url)
    let ephemeral = args.ephemeral ?? false

    #if os(tvOS)
      _ = (authUrl, ephemeral)
      throw ModuleCallError.declaredRefusal(
        reason: "tvOS has no interactive system authentication browser."
      )
    #elseif canImport(AuthenticationServices)
      guard let callbackScheme = URL(string: args.callback)?.scheme, !callbackScheme.isEmpty else {
        throw ModuleCallError.invalidArgument(
          field: "callback",
          detail: "callback URL must include a non-empty scheme"
        )
      }
      try lock.withLock { st in
        if st.destroyed {
          throw ModuleCallError.custom(
            code: "SESSION_DESTROYED",
            message: "@exact/auth-session session is destroyed"
          )
        }
        if st.inFlight {
          throw ModuleCallError.busy(resource: "auth-sheet")
        }
        st.inFlight = true
      }

      let requestId = context.requestId
      let providerAnchor = anchorProvider
      let cancelOnTaskCancel: @Sendable () -> Void = { [weak self] in
        guard let self else { return }
        let active = self.lock.withLock { st -> ActiveSessionBox? in
          guard st.activeSession?.requestId == requestId else { return nil }
          let current = st.activeSession
          st.activeSession = nil
          st.inFlight = false
          return current
        }
        active?.session.cancel()
        active?.cancelForTask()
      }
      let returnedUrl: String = try await withTaskCancellationHandler {
        try await withCheckedThrowingContinuation { continuation in
          let gate = OSAllocatedUnfairLock<CheckedContinuation<String, Error>?>(
            initialState: continuation
          )
          let resumeOnce: @Sendable (Result<String, Error>) -> Void = { result in
            let pending = gate.withLock { current -> CheckedContinuation<String, Error>? in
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

          let webSession = ASWebAuthenticationSession(
            url: authUrl,
            callbackURLScheme: callbackScheme
          ) { [weak self] returned, error in
          self?.clearInFlight()
          if let returned {
            resumeOnce(.success(returned.absoluteString))
          } else if let nsErr = error as NSError?,
            nsErr.domain == ASWebAuthenticationSessionErrorDomain,
            nsErr.code == ASWebAuthenticationSessionError.canceledLogin.rawValue
          {
            resumeOnce(.failure(ModuleCallError.cancelled(requestId: requestId)))
          } else {
            resumeOnce(
              .failure(
                ModuleCallError.custom(
                  code: "AuthSessionFailed",
                  message: error?.localizedDescription ?? "authentication session failed"
                )
              )
            )
          }
        }
        webSession.prefersEphemeralWebBrowserSession = ephemeral
        #if os(iOS) || os(macOS)
          if let provider = providerAnchor?() as? ASWebAuthenticationPresentationContextProviding {
            webSession.presentationContextProvider = provider
          }
        #endif
        let sessionBox = ActiveSessionBox(
          requestId: requestId,
          session: webSession,
          cancelContinuation: {
            resumeOnce(
              .failure(
                ModuleCallError.custom(
                  code: "SESSION_DESTROYED",
                  message: "@exact/auth-session session is destroyed"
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
          st.activeSession = sessionBox
          return true
        }
        guard shouldStart else {
          webSession.cancel()
          clearInFlight()
          sessionBox.cancelContinuation()
          return
        }
        if Task.isCancelled {
          cancelOnTaskCancel()
          return
        }
        if !webSession.start() {
          clearInFlight()
          resumeOnce(
            .failure(
              ModuleCallError.custom(
                code: "AuthSessionStartFailed",
                message: "ASWebAuthenticationSession failed to start"
              )
            )
          )
        }
        }
      } onCancel: {
        cancelOnTaskCancel()
      }

      try ensureAlive()
      if Task.isCancelled {
        throw ModuleCallError.cancelled(requestId: requestId)
      }

      let verified = try Self.verifyCallbackRedirect(
        expectedCallback: args.callback,
        expectedState: args.state,
        redirectUrl: returnedUrl
      )
      return AuthResult(callbackUrl: verified, ephemeral: ephemeral)
    #else
      _ = (authUrl, ephemeral)
      throw ModuleCallError.declaredRefusal(
        reason: "AuthenticationServices is unavailable on this platform"
      )
    #endif
  }

  public func destroy(sessionId: UInt64) async {
    if let ownId = self.sessionId, ownId != sessionId {
      return
    }
    cancelAllInternal()
  }

  private func clearInFlight() {
    lock.withLock { st in
      st.inFlight = false
      #if canImport(AuthenticationServices) && !os(tvOS)
        st.activeSession = nil
      #endif
    }
  }

  private func cancelAllInternal() {
    #if canImport(AuthenticationServices) && !os(tvOS)
      let active = lock.withLock { st -> ActiveSessionBox? in
        st.destroyed = true
        st.inFlight = false
        let current = st.activeSession
        st.activeSession = nil
        return current
      }
      active?.session.cancel()
      active?.cancelContinuation()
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
        message: "@exact/auth-session session is destroyed"
      )
    }
  }
}
