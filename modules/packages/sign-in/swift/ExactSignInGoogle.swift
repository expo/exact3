// Native Apple (iOS) session adapter for `@exact/sign-in` (`google` slice)
// (LLP 1209.003 D1 row 3, LLP 1172.008 E2/E3/E7/E12).
// Separate P9 link unit conforming directly to generated `ExactSignInGoogleSlice`, linking
// zero Sign-in-with-Apple types, enforcing SHA-256 nonce binding verified against the
// returned OIDC JWT `nonce` claim, strong retention of active presentation state, and
// deterministic teardown in `destroy(sessionId:)`. A session without an injected bridge
// presents through `ExactGoogleWebAuthBridge` (system-browser OIDC with PKCE S256) under the
// iOS client id `google.iosClientId`, holding its presentation context for its lifetime.

import CryptoKit
import ExactModules
import Foundation
import os

#if canImport(AuthenticationServices)
  import AuthenticationServices
  import Security
#endif
#if canImport(UIKit)
  import UIKit
#elseif canImport(AppKit)
  import AppKit
#endif

/// Pluggable iOS Google Sign-In presentation bridge (e.g. Google Sign-In SDK or system-browser OIDC).
public protocol ExactGoogleSignInBridge: Sendable {
  @MainActor
  func presentGoogleSignIn(
    clientId: String,
    hashedNonce: String,
    requestId: UInt64
  ) async throws -> SignInCredential
}

/// Session-scoped iOS Google Sign-In adapter conforming to generated `ExactSignInGoogleSlice` (P12).
public final class ExactSignInGoogleSession: ExactSignInGoogleSlice, Sendable {
  public let packageId: String = "@exact/sign-in"
  public let sliceName: String = "google"

  private struct State: Sendable {
    var destroyed: Bool = false
    var inFlight: Bool = false
    var activeTask: Task<SignInCredential, Error>?
    /// Ends the active call's wait, so `destroy` returns it although its presenter has not.
    var endWait: (@Sendable () -> Void)?
  }

  private static let destroyedError = ModuleCallError.custom(
    code: "SESSION_DESTROYED",
    message: "@exact/sign-in google session is destroyed"
  )

  private let lock: OSAllocatedUnfairLock<State>
  private let sessionId: UInt64?
  private let googleClientId: String
  private let bridge: Result<any ExactGoogleSignInBridge, ModuleCallError>

  /// `googleClientId` is `google.serverClientId`, the client the slice's grant names.
  /// `iosClientId` is the optional `google.iosClientId`. A session with no injected `bridge`
  /// presents through `defaultBridge(iosClientId:serverClientId:anchorProvider:)`, and a
  /// missing or server-only iOS client id is refused at the call.
  public init(
    sessionId: UInt64? = nil,
    googleClientId: String,
    iosClientId: String? = nil,
    bridge: (any ExactGoogleSignInBridge)? = nil,
    anchorProvider: (@MainActor @Sendable () -> AnyObject?)? = nil
  ) {
    self.lock = OSAllocatedUnfairLock(initialState: State())
    self.sessionId = sessionId
    self.googleClientId = googleClientId
    if let bridge {
      self.bridge = .success(bridge)
    } else {
      self.bridge = Self.defaultBridge(
        iosClientId: iosClientId,
        serverClientId: googleClientId,
        anchorProvider: anchorProvider
      )
    }
  }

  /// The presenter a session uses when none is injected: the system-browser OIDC flow under
  /// the iOS client where AuthenticationServices can present it, and otherwise the refusal
  /// the call throws.
  public static func defaultBridge(
    iosClientId: String?,
    serverClientId: String,
    anchorProvider: (@MainActor @Sendable () -> AnyObject?)?
  ) -> Result<any ExactGoogleSignInBridge, ModuleCallError> {
    #if canImport(AuthenticationServices) && (os(iOS) || os(macOS) || os(visionOS))
      do {
        let bridge = try ExactGoogleWebAuthBridge(
          iosClientId: iosClientId ?? "",
          serverClientId: serverClientId,
          anchorProvider: anchorProvider
        )
        return .success(bridge)
      } catch let error as ModuleCallError {
        return .failure(error)
      } catch {
        return .failure(.custom(code: "Unavailable", message: "\(error)"))
      }
    #else
      return .failure(
        .custom(code: "Unavailable", message: "no iOS Google Sign-In bridge configured"))
    #endif
  }

  deinit {
    teardownInternal()
  }

  /// Lowercase hex SHA-256 digest matching Google OIDC `nonce` parameter binding.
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
        message: "Google identity token is not a valid compact JWT"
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
        message: "Google identity token nonce claim mismatch"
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
  public func signInWithGoogle(
    context: CallContext,
    args: ExactSignIn_SignInWithGoogleArgs
  ) async throws -> SignInCredential {
    try ensureAlive()
    try args.validate()
    guard context.foreground else {
      throw ModuleCallError.custom(
        code: "FOREGROUND_REQUIRED",
        message: "signInWithGoogle requires foreground state"
      )
    }
    guard context.userActivation || context.origin == .userGesture else {
      throw ModuleCallError.custom(
        code: "USER_ACTIVATION_REQUIRED",
        message: "signInWithGoogle requires user activation"
      )
    }
    guard !googleClientId.isEmpty else {
      throw ModuleCallError.grantDenied(capability: "signin.google")
    }
    let hashedNonce = try Self.hashNonceSha256Hex(args.nonce)
    let bridge = try self.bridge.get()

    let task: Task<SignInCredential, Error> = try lock.withLock { st in
      if st.destroyed {
        throw ModuleCallError.custom(
          code: "SESSION_DESTROYED",
          message: "@exact/sign-in google session is destroyed"
        )
      }
      if st.inFlight {
        throw ModuleCallError.busy(resource: "google-sheet")
      }
      st.inFlight = true
      let clientId = self.googleClientId
      let reqId = context.requestId
      let created = Task<SignInCredential, Error> { @MainActor in
        try await bridge.presentGoogleSignIn(
          clientId: clientId,
          hashedNonce: hashedNonce,
          requestId: reqId
        )
      }
      st.activeTask = created
      return created
    }

    defer {
      lock.withLock { st in
        st.inFlight = false
        st.activeTask = nil
        st.endWait = nil
      }
    }

    // The presenter may never answer, even when cancelled: the wait ends at whichever comes
    // first, its answer, task cancellation or `destroy`.
    let requestId = context.requestId
    let cancelWait = OSAllocatedUnfairLock<(@Sendable () -> Void)?>(initialState: nil)
    let credential: SignInCredential = try await withTaskCancellationHandler {
      try await withCheckedThrowingContinuation {
        (continuation: CheckedContinuation<SignInCredential, Error>) in
        let gate = OSAllocatedUnfairLock<CheckedContinuation<SignInCredential, Error>?>(
          initialState: continuation
        )
        let resumeOnce: @Sendable (Result<SignInCredential, Error>) -> Void = { result in
          let pending = gate.withLock { current -> CheckedContinuation<SignInCredential, Error>? in
            let taken = current
            current = nil
            return taken
          }
          pending?.resume(with: result)
        }
        let waiting = lock.withLock { st -> Bool in
          guard !st.destroyed else { return false }
          st.endWait = { resumeOnce(.failure(Self.destroyedError)) }
          return true
        }
        guard waiting else {
          resumeOnce(.failure(Self.destroyedError))
          return
        }
        cancelWait.withLock {
          $0 = {
            task.cancel()
            resumeOnce(.failure(ModuleCallError.cancelled(requestId: requestId)))
          }
        }
        if Task.isCancelled {
          task.cancel()
          resumeOnce(.failure(ModuleCallError.cancelled(requestId: requestId)))
          return
        }
        Task { resumeOnce(await task.result) }
      }
    } onCancel: {
      task.cancel()
      cancelWait.withLock { $0 }?()
    }
    try ensureAlive()
    if Task.isCancelled {
      throw ModuleCallError.cancelled(requestId: requestId)
    }
    try Self.verifyJwtNonce(
      identityToken: credential.identityToken,
      expectedHashedNonce: hashedNonce
    )
    return SignInCredential(
      provider: .google,
      identityToken: credential.identityToken,
      userId: credential.userId
    )
  }

  public func destroy(sessionId: UInt64) async {
    if let ownId = self.sessionId, ownId != sessionId {
      return
    }
    teardownInternal()
  }

  private func teardownInternal() {
    let (pending, endWait) = lock.withLock {
      st -> (Task<SignInCredential, Error>?, (@Sendable () -> Void)?) in
      st.destroyed = true
      st.inFlight = false
      let current = (st.activeTask, st.endWait)
      st.activeTask = nil
      st.endWait = nil
      return current
    }
    pending?.cancel()
    endWait?()
  }

  private func ensureAlive() throws {
    let destroyed = lock.withLock { $0.destroyed }
    if destroyed {
      throw ModuleCallError.custom(
        code: "SESSION_DESTROYED",
        message: "@exact/sign-in google session is destroyed"
      )
    }
  }
}

#if canImport(AuthenticationServices) && (os(iOS) || os(macOS) || os(visionOS))
  /// Default iOS Google presenter: the OIDC authorization-code flow in
  /// `ASWebAuthenticationSession` under the iOS client (`google.iosClientId`), bound by PKCE
  /// S256, a fresh `state` and the hashed nonce, redeemed at Google's token endpoint for the ID
  /// token. An iOS client is public, so the code verifier is the only proof of possession.
  public struct ExactGoogleWebAuthBridge: ExactGoogleSignInBridge {
    public static let authorizationEndpoint = "https://accounts.google.com/o/oauth2/v2/auth"
    public static let tokenEndpoint = "https://oauth2.googleapis.com/token"
    private static let clientIdSuffix = ".apps.googleusercontent.com"

    public let iosClientId: String
    /// `com.googleusercontent.apps.<prefix>:/oauthredirect` for `iosClientId`.
    public let redirectUri: String
    /// Held for the bridge's lifetime: `ASWebAuthenticationSession` keeps its
    /// `presentationContextProvider` only weakly.
    public let presentationContextProvider: ExactGoogleWebAuthPresentationContext

    /// Refuses, as `invalidArgument` on `google.iosClientId`, an id that is missing, is not a
    /// Google client id, or is `serverClientId`: a web or server client has no reversed-id
    /// redirect, so it cannot complete this flow.
    public init(
      iosClientId: String,
      serverClientId: String? = nil,
      anchorProvider: (@MainActor @Sendable () -> AnyObject?)? = nil
    ) throws {
      guard !iosClientId.isEmpty else {
        throw ModuleCallError.invalidArgument(
          field: "google.iosClientId",
          detail: "missing; the default iOS presenter needs the iOS OAuth client id"
        )
      }
      guard iosClientId != serverClientId else {
        throw ModuleCallError.invalidArgument(
          field: "google.iosClientId",
          detail: "names google.serverClientId; configure the iOS OAuth client id"
        )
      }
      guard let redirectUri = Self.redirectUri(clientId: iosClientId) else {
        throw ModuleCallError.invalidArgument(
          field: "google.iosClientId",
          detail: "expected an iOS client id ending in \(Self.clientIdSuffix)"
        )
      }
      self.iosClientId = iosClientId
      self.redirectUri = redirectUri
      self.presentationContextProvider = ExactGoogleWebAuthPresentationContext(
        anchorProvider: anchorProvider
      )
    }

    /// The redirect URI Google registers for an iOS client: its reversed client id scheme.
    public static func redirectUri(clientId: String) -> String? {
      guard clientId.hasSuffix(clientIdSuffix) else { return nil }
      let prefix = clientId.dropLast(clientIdSuffix.count)
      let allowed = prefix.unicodeScalars.allSatisfy {
        CharacterSet.alphanumerics.contains($0) || $0 == "-"
      }
      guard !prefix.isEmpty, allowed else { return nil }
      return "com.googleusercontent.apps.\(prefix):/oauthredirect"
    }

    public static func authorizationURL(
      clientId: String,
      redirectUri: String,
      hashedNonce: String,
      state: String,
      codeChallenge: String
    ) -> URL? {
      var components = URLComponents(string: authorizationEndpoint)
      components?.queryItems = [
        URLQueryItem(name: "client_id", value: clientId),
        URLQueryItem(name: "redirect_uri", value: redirectUri),
        URLQueryItem(name: "response_type", value: "code"),
        URLQueryItem(name: "scope", value: "openid email profile"),
        URLQueryItem(name: "nonce", value: hashedNonce),
        URLQueryItem(name: "state", value: state),
        URLQueryItem(name: "code_challenge", value: codeChallenge),
        URLQueryItem(name: "code_challenge_method", value: "S256"),
      ]
      return components?.url
    }

    public static func base64Url(_ data: Data) -> String {
      data.base64EncodedString()
        .replacingOccurrences(of: "+", with: "-")
        .replacingOccurrences(of: "/", with: "_")
        .replacingOccurrences(of: "=", with: "")
    }

    /// RFC 7636 S256 challenge of `verifier`.
    public static func pkceChallenge(verifier: String) -> String {
      base64Url(Data(SHA256.hash(data: Data(verifier.utf8))))
    }

    /// `byteCount` bytes from the system CSPRNG, base64url-encoded.
    public static func randomToken(byteCount: Int = 32) throws -> String {
      var bytes = [UInt8](repeating: 0, count: byteCount)
      guard SecRandomCopyBytes(kSecRandomDefault, byteCount, &bytes) == errSecSuccess else {
        throw ModuleCallError.custom(code: "Unavailable", message: "system CSPRNG failed")
      }
      return base64Url(Data(bytes))
    }

    /// Returns the authorization code of a callback that matches `redirectUri` and carries
    /// `expectedState`; an `error` parameter or any mismatch is refused.
    public static func extractAuthorizationCode(
      callbackUrl: URL,
      redirectUri: String,
      expectedState: String,
      requestId: UInt64
    ) throws -> String {
      guard let got = URLComponents(url: callbackUrl, resolvingAgainstBaseURL: false),
        let want = URLComponents(string: redirectUri),
        got.scheme?.lowercased() == want.scheme?.lowercased(),
        (got.host ?? "") == (want.host ?? ""),
        got.path == want.path
      else {
        throw ModuleCallError.custom(
          code: "CallbackMismatch",
          message: "Google callback does not match the registered redirect URI"
        )
      }
      let items = got.queryItems ?? []
      func singleValue(_ name: String) throws -> String? {
        let matches = items.filter { $0.name == name }
        if matches.count > 1 {
          throw ModuleCallError.custom(
            code: "CallbackMismatch",
            message: "Google callback carries duplicate `\(name)` parameter"
          )
        }
        return matches.first?.value
      }
      if let error = try singleValue("error") {
        if error == "access_denied" {
          throw ModuleCallError.cancelled(requestId: requestId)
        }
        throw ModuleCallError.custom(code: "ProviderError", message: "Google returned \(error)")
      }
      guard let state = try singleValue("state"), constantTimeEqual(state, expectedState) else {
        throw ModuleCallError.custom(
          code: "StateMismatch", message: "Google callback state mismatch")
      }
      guard let code = try singleValue("code"), !code.isEmpty else {
        throw ModuleCallError.custom(
          code: "InvalidCredential",
          message: "Google callback carries no authorization code"
        )
      }
      return code
    }

    /// The credential in a token endpoint response: its `id_token` and the token's `sub`.
    public static func credential(fromTokenResponse data: Data) throws -> SignInCredential {
      guard let json = try? JSONSerialization.jsonObject(with: data) as? [String: Any],
        let idToken = json["id_token"] as? String,
        let sub = jwtClaims(idToken)?["sub"] as? String,
        !sub.isEmpty
      else {
        throw ModuleCallError.custom(
          code: "InvalidCredential",
          message: "Google token response carries no ID token with a subject"
        )
      }
      return SignInCredential(provider: .google, identityToken: idToken, userId: sub)
    }

    private static func jwtClaims(_ token: String) -> [String: Any]? {
      let parts = token.split(separator: ".", omittingEmptySubsequences: false)
      guard parts.count == 3, !parts[0].isEmpty, !parts[1].isEmpty, !parts[2].isEmpty else {
        return nil
      }
      var base64 = String(parts[1])
        .replacingOccurrences(of: "-", with: "+")
        .replacingOccurrences(of: "_", with: "/")
      let rem = base64.count % 4
      if rem > 0 {
        base64 += String(repeating: "=", count: 4 - rem)
      }
      guard let data = Data(base64Encoded: base64) else { return nil }
      return (try? JSONSerialization.jsonObject(with: data)) as? [String: Any]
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

    private static func formEncode(_ fields: [(String, String)]) -> Data {
      var allowed = CharacterSet.alphanumerics
      allowed.insert(charactersIn: "-._~")
      let body = fields.map { name, value in
        let encoded = value.addingPercentEncoding(withAllowedCharacters: allowed) ?? ""
        return "\(name)=\(encoded)"
      }
      return Data(body.joined(separator: "&").utf8)
    }

    /// Presents under `iosClientId`; the session's server client id is not used here.
    @MainActor
    public func presentGoogleSignIn(
      clientId _: String,
      hashedNonce: String,
      requestId: UInt64
    ) async throws -> SignInCredential {
      let clientId = iosClientId
      guard let callbackScheme = URLComponents(string: redirectUri)?.scheme else {
        throw ModuleCallError.invalidArgument(
          field: "google.iosClientId",
          detail: "expected an iOS client id ending in \(Self.clientIdSuffix)"
        )
      }
      let state = try Self.randomToken()
      let verifier = try Self.randomToken()
      guard
        let authUrl = Self.authorizationURL(
          clientId: clientId,
          redirectUri: redirectUri,
          hashedNonce: hashedNonce,
          state: state,
          codeChallenge: Self.pkceChallenge(verifier: verifier)
        ),
        let tokenUrl = URL(string: Self.tokenEndpoint)
      else {
        throw ModuleCallError.custom(code: "Unavailable", message: "invalid Google endpoint")
      }
      let callback = try await runWebSession(
        url: authUrl,
        callbackScheme: callbackScheme,
        requestId: requestId
      )
      let code = try Self.extractAuthorizationCode(
        callbackUrl: callback,
        redirectUri: redirectUri,
        expectedState: state,
        requestId: requestId
      )
      var request = URLRequest(url: tokenUrl)
      request.httpMethod = "POST"
      request.setValue("application/x-www-form-urlencoded", forHTTPHeaderField: "Content-Type")
      request.httpBody = Self.formEncode([
        ("client_id", clientId),
        ("code", code),
        ("code_verifier", verifier),
        ("grant_type", "authorization_code"),
        ("redirect_uri", redirectUri),
      ])
      let config = URLSessionConfiguration.ephemeral
      config.httpShouldSetCookies = false
      config.httpCookieAcceptPolicy = .never
      config.urlCache = nil
      config.requestCachePolicy = .reloadIgnoringLocalCacheData
      let redirectRefuser = GoogleTokenRedirectRefuser()
      let tokenSession = URLSession(
        configuration: config,
        delegate: redirectRefuser,
        delegateQueue: nil
      )
      defer { tokenSession.finishTasksAndInvalidate() }
      let (data, response) = try await tokenSession.data(for: request)
      guard (response as? HTTPURLResponse)?.statusCode == 200 else {
        throw ModuleCallError.custom(
          code: "TokenExchangeFailed",
          message: "Google token endpoint refused the authorization code"
        )
      }
      return try Self.credential(fromTokenResponse: data)
    }

    /// An unstarted web session presented through `presentationContextProvider`.
    @MainActor
    public func makeWebSession(
      url: URL,
      callbackScheme: String,
      completion: @escaping @Sendable (URL?, Error?) -> Void
    ) -> ASWebAuthenticationSession {
      let webSession = ASWebAuthenticationSession(
        url: url,
        callbackURLScheme: callbackScheme,
        completionHandler: completion
      )
      webSession.presentationContextProvider = presentationContextProvider
      return webSession
    }

    @MainActor
    private func runWebSession(
      url: URL,
      callbackScheme: String,
      requestId: UInt64
    ) async throws -> URL {
      let holder = GoogleWebSessionHolder()
      holder.contextProvider = presentationContextProvider
      return try await withTaskCancellationHandler {
        try await withCheckedThrowingContinuation {
          (continuation: CheckedContinuation<URL, Error>) in
          let gate = OSAllocatedUnfairLock<CheckedContinuation<URL, Error>?>(
            initialState: continuation
          )
          let resumeOnce: @Sendable (Result<URL, Error>) -> Void = { result in
            let pending = gate.withLock { current -> CheckedContinuation<URL, Error>? in
              let taken = current
              current = nil
              return taken
            }
            pending?.resume(with: result)
          }
          let webSession = makeWebSession(url: url, callbackScheme: callbackScheme) {
            returned, error in
            if let returned {
              resumeOnce(.success(returned))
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
                    message: error?.localizedDescription ?? "Google sign-in session failed"
                  )
                )
              )
            }
          }
          holder.session = webSession
          holder.cancelContinuation = {
            resumeOnce(.failure(ModuleCallError.cancelled(requestId: requestId)))
          }
          if Task.isCancelled {
            holder.cancel()
          } else if !webSession.start() {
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
        Task { @MainActor in holder.cancel() }
      }
    }
  }

  /// Supplies the window an `ASWebAuthenticationSession` presents over: the injected anchor
  /// when it is one, else the key window.
  @MainActor
  public final class ExactGoogleWebAuthPresentationContext: NSObject,
    ASWebAuthenticationPresentationContextProviding
  {
    private let anchorProvider: (@MainActor @Sendable () -> AnyObject?)?

    public nonisolated init(anchorProvider: (@MainActor @Sendable () -> AnyObject?)?) {
      self.anchorProvider = anchorProvider
      super.init()
    }

    public func presentationAnchor(for _: ASWebAuthenticationSession) -> ASPresentationAnchor {
      (anchorProvider?() as? ASPresentationAnchor) ?? Self.keyWindowAnchor()
        ?? ASPresentationAnchor()
    }

    /// The key window of the foreground scene, or of the application on macOS.
    public static func keyWindowAnchor() -> ASPresentationAnchor? {
      #if canImport(UIKit)
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        let active = scenes.filter { $0.activationState == .foregroundActive }
        let windows = (active.isEmpty ? scenes : active).flatMap { $0.windows }
        return windows.first { $0.isKeyWindow } ?? windows.first
      #elseif canImport(AppKit)
        guard let app = NSApp else { return nil }
        return app.keyWindow ?? app.mainWindow ?? app.windows.first
      #else
        return nil
      #endif
    }
  }

  /// Refuses 3xx redirects on the OAuth token POST so the authorization code and PKCE verifier
  /// are never forwarded to another origin.
  private final class GoogleTokenRedirectRefuser: NSObject, URLSessionTaskDelegate, Sendable {
    func urlSession(
      _ session: URLSession,
      task: URLSessionTask,
      willPerformHTTPRedirection response: HTTPURLResponse,
      newRequest request: URLRequest,
      completionHandler: @escaping @Sendable (URLRequest?) -> Void
    ) {
      completionHandler(nil)
    }
  }

  /// Retains the active web session and its presentation context for the flow's lifetime and
  /// cancels it on task cancellation.
  @MainActor
  private final class GoogleWebSessionHolder {
    var session: ASWebAuthenticationSession?
    var contextProvider: ExactGoogleWebAuthPresentationContext?
    var cancelContinuation: (@Sendable () -> Void)?

    func cancel() {
      session?.cancel()
      session = nil
      contextProvider = nil
      cancelContinuation?()
      cancelContinuation = nil
    }
  }
#endif
