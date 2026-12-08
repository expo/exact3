import ExactModules
import Foundation

typealias SignInReply = (bundle: TokenBundle, refreshToken: String?, returnedState: String)
typealias RefreshReply = (bundle: TokenBundle, refreshToken: String?)

/// A transport whose calls the probe answers; it records what each call was given.
final class Transport: ExactOAuthTransport, @unchecked Sendable {
  let lock = NSLock()
  var signIns: [(challenge: String, verifier: String, state: String)] = []
  var refreshTokens: [String] = []
  var revoked: [String] = []
  var signInReply: (String) -> Held<SignInReply> = { _ in Held() }
  var refreshHeld: [Held<RefreshReply>] = []

  func signIn(issuer: String, codeChallenge: String, codeVerifier: String, state: String)
    async throws -> SignInReply
  {
    let held = lock.withLock {
      signIns.append((codeChallenge, codeVerifier, state))
      return signInReply(state)
    }
    return try await held.wait()
  }

  func refresh(issuer: String, refreshToken: String) async throws -> RefreshReply {
    let held = Held<RefreshReply>()
    lock.withLock {
      refreshTokens.append(refreshToken)
      refreshHeld.append(held)
    }
    return try await held.wait()
  }

  func revoke(issuer: String, token: String) async throws {
    lock.withLock { revoked.append(token) }
  }

  /// Answers every sign-in at once with `state` transformed by `returned`.
  func answerSignIns(refreshToken: String, returned: @escaping @Sendable (String) -> String) {
    lock.withLock {
      signInReply = { state in
        let held = Held<SignInReply>()
        held.answer(
          .success((TokenBundle(accessToken: "a", expiresAtSecs: 1), refreshToken, returned(state)))
        )
        return held
      }
    }
  }

  func refreshCalls() -> Int { lock.withLock { refreshTokens.count } }
  func heldRefresh(_ i: Int) -> Held<RefreshReply> { lock.withLock { refreshHeld[i] } }
}

let unreserved = Set("ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-._~")

@main
struct Probe {
  static func main() async {
    let checks = Checks()
    // RFC 7636 Appendix B.
    let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"
    let challenge = try? ExactOAuthSession.pkceS256Challenge(verifier: verifier)
    checks.that(
      challenge == "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM",
      "the S256 challenge differs from RFC 7636's vector")
    checks.that(
      (try? ExactOAuthSession.pkceS256Challenge(verifier: "short")) == nil,
      "a verifier shorter than 43 characters was accepted")
    checks.that(
      (try? ExactOAuthSession.pkceS256Challenge(verifier: String(repeating: "+", count: 43)))
        == nil,
      "a verifier with a reserved character was accepted")
    let first = (try? ExactOAuthSession.generatePkceVerifier()) ?? ""
    let second = (try? ExactOAuthSession.generatePkceVerifier()) ?? ""
    checks.that(
      first.count == 43 && first.allSatisfy { unreserved.contains($0) } && first != second,
      "generated verifiers are not fresh 43-character unreserved strings")
    checks.that(
      ExactOAuthSession.constantTimeEqual("abc", "abc")
        && !ExactOAuthSession.constantTimeEqual("abc", "abd")
        && !ExactOAuthSession.constantTimeEqual("abc", "abcd"),
      "constant-time comparison misjudged equality")

    // The transport is given the S256 challenge of the verifier it redeems, and a fresh state.
    let transport = Transport()
    let session = ExactOAuthSession(transport: transport)
    transport.answerSignIns(refreshToken: "r1", returned: { $0 })
    let signedIn = try? await session.signIn(
      context: context(), args: ExactOauth_SignInArgs(issuer: "https://issuer.example"))
    let call = transport.lock.withLock { transport.signIns.first }
    checks.that(signedIn?.accessToken == "a", "a sign-in whose state matched was refused")
    checks.that(
      call.map { (try? ExactOAuthSession.pkceS256Challenge(verifier: $0.verifier)) == $0.challenge }
        == true && call?.state.count == 43,
      "the transport was not given the verifier's S256 challenge and a 43-character state")

    // A returned state that differs is refused, and nothing it carried is kept.
    let mismatched = ExactOAuthSession(transport: transport)
    transport.answerSignIns(refreshToken: "forged", returned: { $0 + "x" })
    var error: Error?
    do {
      _ = try await mismatched.signIn(
        context: context(), args: ExactOauth_SignInArgs(issuer: "https://issuer.example"))
    } catch let e { error = e }
    checks.that(code(error) == "StateMismatch", "a sign-in whose state differed was accepted")
    error = nil
    do {
      _ = try await mismatched.refresh(context: context(), args: ExactOauth_RefreshArgs())
    } catch let e { error = e }
    checks.that(code(error) == "NoRefreshToken", "a refused sign-in left its refresh token")

    // Two refreshes at once share one exchange.
    async let one = session.refresh(context: context(request: 2), args: ExactOauth_RefreshArgs())
    async let two = session.refresh(context: context(request: 3), args: ExactOauth_RefreshArgs())
    await until { transport.refreshCalls() >= 1 }
    try? await Task.sleep(nanoseconds: 50_000_000)
    checks.that(transport.refreshCalls() == 1, "two concurrent refreshes made two exchanges")
    transport.heldRefresh(0).answer(
      .success((TokenBundle(accessToken: "b", expiresAtSecs: 2), "r2")))
    let both = [try? await one, try? await two].compactMap { $0?.accessToken }
    checks.that(both == ["b", "b"], "coalesced refreshes did not both receive the exchange")

    // A refresh in flight across a sign-out is fenced: its rotated token is not kept.
    let fenced = Task {
      try await session.refresh(context: context(request: 4), args: ExactOauth_RefreshArgs())
    }
    await until { transport.refreshCalls() >= 2 }
    try? await session.signOut()
    transport.heldRefresh(1).answer(
      .success((TokenBundle(accessToken: "c", expiresAtSecs: 3), "r3")))
    error = nil
    do { _ = try await fenced.value } catch let e { error = e }
    checks.that(
      code(error) == "AuthEpochStale",
      "a refresh that outlived a sign-out was accepted: \(code(error))")
    checks.that(
      transport.lock.withLock { transport.revoked } == ["r2"],
      "sign-out did not revoke the rotated refresh token")
    error = nil
    do {
      _ = try await session.refresh(context: context(), args: ExactOauth_RefreshArgs())
    } catch let e { error = e }
    checks.that(code(error) == "NoRefreshToken", "a fenced refresh stored its rotated token")

    // A sign-in in flight when the session is destroyed ends refused; later calls are refused.
    let doomed = ExactOAuthSession(transport: transport)
    let held = Held<SignInReply>()
    transport.lock.withLock { transport.signInReply = { _ in held } }
    let pending = Task {
      try await doomed.signIn(
        context: context(), args: ExactOauth_SignInArgs(issuer: "https://issuer.example"))
    }
    await until { held.waiting }
    await doomed.destroy(sessionId: 1)
    let state = transport.lock.withLock { transport.signIns.last?.state } ?? ""
    held.answer(.success((TokenBundle(accessToken: "late", expiresAtSecs: 1), "r9", state)))
    error = nil
    do { _ = try await pending.value } catch let e { error = e }
    checks.that(
      code(error) == "SESSION_DESTROYED",
      "a sign-in that outlived destroy was accepted: \(code(error))")
    await doomed.destroy(sessionId: 1)
    error = nil
    do {
      _ = try await doomed.refresh(context: context(), args: ExactOauth_RefreshArgs())
    } catch let e { error = e }
    checks.that(code(error) == "SESSION_DESTROYED", "a destroyed session accepted a refresh")
    checks.finish()
  }
}
