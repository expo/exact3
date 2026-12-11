// Native Apple (iOS/macOS) session adapter for `@exact/oauth`
// (LLP 1209.003 D1 row 2, LLP 1172.008 E2/E3/E7/E12).
// Conforms directly to generated `ExactOauthProtocolSlice`, implements CSPRNG RFC 7636
// PKCE S256 verifier/challenge & CSRF state generation, full verifier redemption handoff,
// constant-time returned state verification, single-flight refresh coalescing fenced by
// monotonic `authEpoch`, redacted Debug output, and deterministic `destroy(sessionId:)`.

import CryptoKit
import ExactModules
import Foundation
import os

#if canImport(Security)
  import Security
#endif

public protocol ExactOAuthTransport: Sendable {
  func signIn(
    issuer: String,
    codeChallenge: String,
    codeVerifier: String,
    state: String
  ) async throws -> (
    bundle: TokenBundle, refreshToken: String?, returnedState: String
  )
  func refresh(issuer: String, refreshToken: String) async throws -> (
    bundle: TokenBundle, refreshToken: String?
  )
  func revoke(issuer: String, token: String) async throws
  func endSession(logoutUrl: URL, postLogoutRedirectUri: String?, state: String) async throws
}

extension ExactOAuthTransport {
  public func endSession(
    logoutUrl _: URL,
    postLogoutRedirectUri _: String?,
    state _: String
  ) async throws {
    throw ModuleCallError.custom(
      code: "Unavailable",
      message: "no platform OAuth end-session bridge bound"
    )
  }
}

public struct ExactOAuthSignOutOptions: Sendable, Equatable {
  public let endSession: Bool
  public let endSessionEndpoint: String?
  public let clientId: String?
  public let idTokenHint: String?
  public let postLogoutRedirectUri: String?
  public let grantedOrigins: Set<String>
  public let allowLanDevHttp: Bool

  public init(
    endSession: Bool = false,
    endSessionEndpoint: String? = nil,
    clientId: String? = nil,
    idTokenHint: String? = nil,
    postLogoutRedirectUri: String? = nil,
    grantedOrigins: Set<String> = [],
    allowLanDevHttp: Bool = false
  ) {
    self.endSession = endSession
    self.endSessionEndpoint = endSessionEndpoint
    self.clientId = clientId
    self.idTokenHint = idTokenHint
    self.postLogoutRedirectUri = postLogoutRedirectUri
    self.grantedOrigins = grantedOrigins
    self.allowLanDevHttp = allowLanDevHttp
  }
}

public struct ExactOAuthSignOutOutcome: Sendable, Equatable {
  public let revoked: Bool
  public let endSessionCompleted: Bool
  public let code: String?

  public init(revoked: Bool, endSessionCompleted: Bool, code: String?) {
    self.revoked = revoked
    self.endSessionCompleted = endSessionCompleted
    self.code = code
  }
}

/// Session-scoped Apple OAuth 2.0 / OIDC PKCE adapter conforming to `ExactOauthProtocolSlice`.
public final class ExactOAuthSession:
  ExactOauthProtocolSlice, Sendable, CustomDebugStringConvertible
{
  public let packageId: String = "@exact/oauth"
  public let sliceName: String = "protocol"

  private struct State: Sendable {
    var destroyed: Bool = false
    var issuer: String?
    var refreshToken: String?
    var rotationEpoch: UInt64 = 0
    var authEpoch: UInt64 = 0
    var nextFlightId: UInt64 = 0
    var activeRefreshFlightId: UInt64?
    var inFlightRefresh: Task<TokenBundle, Error>?
  }

  private let lock: OSAllocatedUnfairLock<State>
  private let sessionId: UInt64?
  private let transport: any ExactOAuthTransport

  public init(sessionId: UInt64? = nil, transport: any ExactOAuthTransport) {
    self.lock = OSAllocatedUnfairLock(initialState: State())
    self.sessionId = sessionId
    self.transport = transport
  }

  deinit {
    clearInternal()
  }

  public var debugDescription: String {
    let summary = lock.withLock { st in
      (st.issuer ?? "<none>", st.rotationEpoch, st.authEpoch, st.destroyed)
    }
    return
      "ExactOAuthSession(issuer: \(summary.0), epoch: \(summary.1), authEpoch: \(summary.2), destroyed: \(summary.3))"
  }

  /// Generates 32 cryptographically random bytes encoded as 43-char base64url (RFC 7636).
  public static func generateRandomToken() throws -> String {
    var bytes = [UInt8](repeating: 0, count: 32)
    #if canImport(Security)
      let status = SecRandomCopyBytes(kSecRandomDefault, bytes.count, &bytes)
      guard status == errSecSuccess else {
        throw ModuleCallError.custom(
          code: "CsprngFailed",
          message: "SecRandomCopyBytes failed with status \(status)"
        )
      }
      return Data(bytes).base64EncodedString()
        .replacingOccurrences(of: "+", with: "-")
        .replacingOccurrences(of: "/", with: "_")
        .replacingOccurrences(of: "=", with: "")
    #else
      let key = SymmetricKey(size: .bits256)
      return key.withUnsafeBytes { raw in
        Data(raw).base64EncodedString()
          .replacingOccurrences(of: "+", with: "-")
          .replacingOccurrences(of: "/", with: "_")
          .replacingOccurrences(of: "=", with: "")
      }
    #endif
  }

  /// Generates a 43-character RFC 7636 unreserved PKCE verifier from OS CSPRNG bytes.
  public static func generatePkceVerifier() throws -> String {
    try generateRandomToken()
  }

  /// Computes RFC 7636 PKCE S256 code challenge (`BASE64URL(SHA256(verifier))`),
  /// strictly enforcing length `43...128` and unreserved ASCII `[A-Za-z0-9\-._~]`.
  public static func pkceS256Challenge(verifier: String) throws -> String {
    let bytes = Array(verifier.utf8)
    guard (43...128).contains(bytes.count) else {
      throw ModuleCallError.invalidArgument(
        field: "codeVerifier",
        detail: "PKCE verifier must be 43..=128 RFC 7636 unreserved ASCII characters"
      )
    }
    for byte in bytes {
      let isUpper = byte >= 0x41 && byte <= 0x5A
      let isLower = byte >= 0x61 && byte <= 0x7A
      let isDigit = byte >= 0x30 && byte <= 0x39
      let isUnreservedPunct = byte == 0x2D || byte == 0x2E || byte == 0x5F || byte == 0x7E
      guard isUpper || isLower || isDigit || isUnreservedPunct else {
        throw ModuleCallError.invalidArgument(
          field: "codeVerifier",
          detail: "PKCE verifier contains non-RFC-7636 character"
        )
      }
    }
    let digest = SHA256.hash(data: Data(bytes))
    return Data(digest).base64EncodedString()
      .replacingOccurrences(of: "+", with: "-")
      .replacingOccurrences(of: "/", with: "_")
      .replacingOccurrences(of: "=", with: "")
  }

  public static func constantTimeEqual(_ lhs: String, _ rhs: String) -> Bool {
    let a = Array(lhs.utf8)
    let b = Array(rhs.utf8)
    guard a.count == b.count else { return false }
    var diff: UInt8 = 0
    for i in 0..<a.count {
      diff |= a[i] ^ b[i]
    }
    return diff == 0
  }

  public func signIn(
    context _: CallContext,
    args: ExactOauth_SignInArgs
  ) async throws -> TokenBundle {
    try args.validate()
    // Starting a sign-in advances `authEpoch` and supersedes any in-flight refresh; the result
    // commits only if no later signIn, signOut or destroy advanced it again.
    let (capturedEpoch, supersededAtStart): (UInt64, Task<TokenBundle, Error>?) =
      try lock.withLock { st in
        if st.destroyed {
          throw ModuleCallError.custom(
            code: "SESSION_DESTROYED",
            message: "@exact/oauth session is destroyed"
          )
        }
        st.authEpoch &+= 1
        let oldRefresh = st.inFlightRefresh
        st.inFlightRefresh = nil
        st.activeRefreshFlightId = nil
        return (st.authEpoch, oldRefresh)
      }
    supersededAtStart?.cancel()
    let verifier = try Self.generatePkceVerifier()
    let challenge = try Self.pkceS256Challenge(verifier: verifier)
    let state = try Self.generateRandomToken()
    let (bundle, refreshToken, returnedState) = try await transport.signIn(
      issuer: args.issuer,
      codeChallenge: challenge,
      codeVerifier: verifier,
      state: state
    )
    guard Self.constantTimeEqual(returnedState, state) else {
      throw ModuleCallError.custom(
        code: "StateMismatch",
        message: "returned OAuth state did not match request state"
      )
    }
    let supersededRefresh: Task<TokenBundle, Error>? = try lock.withLock { st in
      if st.destroyed {
        throw ModuleCallError.custom(
          code: "SESSION_DESTROYED",
          message: "@exact/oauth session is destroyed"
        )
      }
      guard st.authEpoch == capturedEpoch else {
        throw ModuleCallError.custom(
          code: "AuthEpochStale",
          message: "signIn superseded by signOut or a newer signIn"
        )
      }
      // A refresh admitted while this sign-in was pending used the previous token: fence it.
      st.authEpoch &+= 1
      let oldRefresh = st.inFlightRefresh
      st.inFlightRefresh = nil
      st.activeRefreshFlightId = nil
      st.issuer = args.issuer
      st.refreshToken = refreshToken
      st.rotationEpoch &+= 1
      return oldRefresh
    }
    supersededRefresh?.cancel()
    return bundle
  }

  /// Coalesces concurrent refresh calls into a single in-flight rotating exchange fenced by `authEpoch`.
  public func refresh(
    context _: CallContext,
    args: ExactOauth_RefreshArgs
  ) async throws -> TokenBundle {
    try args.validate()
    let task: Task<TokenBundle, Error> = try lock.withLock { st in
      if st.destroyed {
        throw ModuleCallError.custom(
          code: "SESSION_DESTROYED",
          message: "@exact/oauth session is destroyed"
        )
      }
      if let existing = st.inFlightRefresh {
        return existing
      }
      guard let issuer = st.issuer, let rt = st.refreshToken else {
        throw ModuleCallError.custom(
          code: "NoRefreshToken",
          message: "no refresh token stored in session"
        )
      }
      let capturedEpoch = st.authEpoch
      st.nextFlightId &+= 1
      let flightId = st.nextFlightId
      let transport = self.transport
      let created = Task<TokenBundle, Error> { [weak self] in
        defer {
          self?.lock.withLock { s in
            if s.activeRefreshFlightId == flightId {
              s.inFlightRefresh = nil
              s.activeRefreshFlightId = nil
            }
          }
        }
        let (bundle, nextRefresh) = try await transport.refresh(issuer: issuer, refreshToken: rt)
        guard let self else {
          throw ModuleCallError.custom(
            code: "SESSION_DESTROYED",
            message: "@exact/oauth session released"
          )
        }
        try self.lock.withLock { s in
          if s.destroyed {
            throw ModuleCallError.custom(
              code: "SESSION_DESTROYED",
              message: "@exact/oauth session is destroyed"
            )
          }
          guard s.authEpoch == capturedEpoch && s.activeRefreshFlightId == flightId else {
            throw ModuleCallError.custom(
              code: "AuthEpochStale",
              message: "refresh superseded by signOut or new signIn"
            )
          }
          if let nextRefresh {
            s.refreshToken = nextRefresh
          }
          s.rotationEpoch &+= 1
        }
        return bundle
      }
      st.activeRefreshFlightId = flightId
      st.inFlightRefresh = created
      return created
    }
    return try await task.value
  }

  /// Validates an OAuth endpoint URL against `grantedOrigins` (HTTPS, strict loopback HTTP, or
  /// explicit LAN dev HTTP when opted in) and builds the RP-initiated logout URL carrying
  /// `id_token_hint`, `client_id`, `post_logout_redirect_uri`, and CSRF `state`.
  public static func buildLogoutUrl(
    endSessionEndpoint: String,
    clientId: String?,
    idTokenHint: String?,
    postLogoutRedirectUri: String?,
    state: String,
    grantedOrigins: Set<String>,
    allowLanDevHttp: Bool = false
  ) throws -> URL {
    guard var components = URLComponents(string: endSessionEndpoint),
      let scheme = components.scheme?.lowercased(),
      let rawHost = components.host,
      !rawHost.isEmpty,
      components.user == nil,
      components.password == nil
    else {
      throw ModuleCallError.custom(
        code: "UngrantedOrigin",
        message: "invalid end_session_endpoint origin"
      )
    }
    let host = rawHost.lowercased()
    let bareHost = host.trimmingCharacters(in: CharacterSet(charactersIn: "[]"))
    let isLoopback = bareHost == "127.0.0.1" || bareHost == "localhost" || bareHost == "::1"
    guard scheme == "https" || (scheme == "http" && (allowLanDevHttp || isLoopback)) else {
      throw ModuleCallError.custom(
        code: "UngrantedOrigin",
        message: "scheme \(scheme) refused for end_session_endpoint"
      )
    }
    let defaultPort = scheme == "https" ? 443 : 80
    let effectivePort = components.port ?? defaultPort
    let canonicalHost = bareHost.contains(":") ? "[\(bareHost)]" : bareHost
    let originWithPort = "\(scheme)://\(canonicalHost):\(effectivePort)"
    let originDefault =
      effectivePort == defaultPort ? "\(scheme)://\(canonicalHost)" : originWithPort
    let allowed = grantedOrigins.contains { raw in
      let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
      return trimmed == originDefault || trimmed == originWithPort
    }
    guard allowed else {
      throw ModuleCallError.custom(
        code: "UngrantedOrigin",
        message: "end_session_endpoint origin is not granted"
      )
    }
    var items = components.queryItems ?? []
    if let idTokenHint, !idTokenHint.isEmpty {
      items.append(URLQueryItem(name: "id_token_hint", value: idTokenHint))
    }
    if let clientId, !clientId.isEmpty {
      items.append(URLQueryItem(name: "client_id", value: clientId))
    }
    if let postLogoutRedirectUri, !postLogoutRedirectUri.isEmpty {
      items.append(URLQueryItem(name: "post_logout_redirect_uri", value: postLogoutRedirectUri))
    }
    if !state.isEmpty {
      items.append(URLQueryItem(name: "state", value: state))
    }
    components.queryItems = items
    guard let url = components.url else {
      throw ModuleCallError.custom(
        code: "UngrantedOrigin",
        message: "could not encode end_session_endpoint URL"
      )
    }
    return url
  }

  public func signOut() async throws {
    _ = try await signOut(options: ExactOAuthSignOutOptions())
  }

  public func signOut(options: ExactOAuthSignOutOptions) async throws -> ExactOAuthSignOutOutcome {
    let snapshot: (String?, String?, Task<TokenBundle, Error>?) = try lock.withLock { st in
      if st.destroyed {
        throw ModuleCallError.custom(
          code: "SESSION_DESTROYED",
          message: "@exact/oauth session is destroyed"
        )
      }
      st.authEpoch &+= 1
      let pending = st.inFlightRefresh
      st.inFlightRefresh = nil
      st.activeRefreshFlightId = nil
      let pair = (st.issuer, st.refreshToken, pending)
      st.refreshToken = nil
      return pair
    }
    snapshot.2?.cancel()
    var revoked = false
    if let issuer = snapshot.0, let token = snapshot.1 {
      try await transport.revoke(issuer: issuer, token: token)
      revoked = true
    }
    guard options.endSession else {
      return ExactOAuthSignOutOutcome(revoked: revoked, endSessionCompleted: false, code: nil)
    }
    guard let endpoint = options.endSessionEndpoint, !endpoint.isEmpty else {
      return ExactOAuthSignOutOutcome(
        revoked: revoked,
        endSessionCompleted: false,
        code: "end_session"
      )
    }
    let state = try Self.generateRandomToken()
    let logoutUrl = try Self.buildLogoutUrl(
      endSessionEndpoint: endpoint,
      clientId: options.clientId,
      idTokenHint: options.idTokenHint,
      postLogoutRedirectUri: options.postLogoutRedirectUri,
      state: state,
      grantedOrigins: options.grantedOrigins,
      allowLanDevHttp: options.allowLanDevHttp
    )
    do {
      try await transport.endSession(
        logoutUrl: logoutUrl,
        postLogoutRedirectUri: options.postLogoutRedirectUri,
        state: state
      )
      return ExactOAuthSignOutOutcome(revoked: revoked, endSessionCompleted: true, code: nil)
    } catch let err as ModuleCallError {
      if case .custom(let code, _) = err, code == "UngrantedOrigin" {
        throw err
      }
      return ExactOAuthSignOutOutcome(
        revoked: revoked,
        endSessionCompleted: false,
        code: "end_session"
      )
    } catch {
      return ExactOAuthSignOutOutcome(
        revoked: revoked,
        endSessionCompleted: false,
        code: "end_session"
      )
    }
  }

  public func destroy(sessionId: UInt64) async {
    if let ownId = self.sessionId, ownId != sessionId {
      return
    }
    clearInternal()
  }

  private func clearInternal() {
    let task = lock.withLock { st -> Task<TokenBundle, Error>? in
      st.destroyed = true
      st.authEpoch &+= 1
      st.refreshToken = nil
      st.issuer = nil
      let pending = st.inFlightRefresh
      st.inFlightRefresh = nil
      st.activeRefreshFlightId = nil
      return pending
    }
    task?.cancel()
  }

  private func ensureAlive() throws {
    let destroyed = lock.withLock { $0.destroyed }
    if destroyed {
      throw ModuleCallError.custom(
        code: "SESSION_DESTROYED",
        message: "@exact/oauth session is destroyed"
      )
    }
  }
}
