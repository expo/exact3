import ExactModules
import Foundation

func jwt(_ claims: [String: String]) -> String {
  let payload = try! JSONSerialization.data(withJSONObject: claims)
  let body = payload.base64EncodedString()
    .replacingOccurrences(of: "+", with: "-")
    .replacingOccurrences(of: "/", with: "_")
    .replacingOccurrences(of: "=", with: "")
  return "eyJhbGciOiJSUzI1NiJ9.\(body).c2ln"
}

/// A presenter the probe answers. It records the nonce it was given, and never answers a call
/// it was not told to, cancelled or not, as a provider that hangs.
final class Bridge: ExactGoogleSignInBridge, @unchecked Sendable {
  let lock = NSLock()
  var nonces: [String] = []
  var held: [Held<SignInCredential>] = []

  @MainActor
  func presentGoogleSignIn(clientId: String, hashedNonce: String, requestId: UInt64)
    async throws -> SignInCredential
  {
    let call = Held<SignInCredential>()
    lock.withLock {
      nonces.append(hashedNonce)
      held.append(call)
    }
    return try await call.wait()
  }

  func calls() -> Int { lock.withLock { held.count } }
  func call(_ i: Int) -> Held<SignInCredential> { lock.withLock { held[i] } }
  func nonce(_ i: Int) -> String { lock.withLock { nonces[i] } }
}

let rawNonce = "0123456789abcdef-nonce"

@MainActor
func signIn(_ session: ExactSignInGoogleSession, _ ctx: CallContext = context(gesture: true))
  async -> Result<SignInCredential, Error>
{
  do {
    return .success(
      try await session.signInWithGoogle(
        context: ctx, args: ExactSignIn_SignInWithGoogleArgs(nonce: rawNonce)))
  } catch { return .failure(error) }
}

func failure<T>(_ result: Result<T, Error>?) -> String {
  guard case .failure(let error) = result else { return "none" }
  return code(error)
}

@main
struct Probe {
  @MainActor
  static func main() async {
    let checks = Checks()
    let hashed = (try? ExactSignInGoogleSession.hashNonceSha256Hex(rawNonce)) ?? ""
    checks.that(
      hashed.count == 64 && hashed == hashed.lowercased() && hashed != rawNonce,
      "the nonce was not hashed to lowercase SHA-256 hex")
    checks.that(
      (try? ExactSignInGoogleSession.hashNonceSha256Hex("short")) == nil,
      "a nonce shorter than 16 bytes was accepted")
    checks.that(
      (try? ExactSignInGoogleSession.verifyJwtNonce(
        identityToken: jwt(["nonce": hashed, "sub": "u"]), expectedHashedNonce: hashed)) != nil,
      "a token carrying the hashed nonce was refused")
    checks.that(
      (try? ExactSignInGoogleSession.verifyJwtNonce(
        identityToken: jwt(["nonce": rawNonce, "sub": "u"]), expectedHashedNonce: hashed)) == nil,
      "a token carrying another nonce was accepted")
    checks.that(
      (try? ExactSignInGoogleSession.verifyJwtNonce(
        identityToken: jwt(["sub": "u"]), expectedHashedNonce: hashed)) == nil
        && (try? ExactSignInGoogleSession.verifyJwtNonce(
          identityToken: "not-a-jwt", expectedHashedNonce: hashed)) == nil,
      "a token without a nonce claim, or not a JWT, was accepted")

    // The default presenter refuses a server client id named as the iOS client.
    let serverOnly = ExactSignInGoogleSession(googleClientId: "srv.apps.googleusercontent.com")
    checks.that(
      failure(await signIn(serverOnly)) == "invalid:google.iosClientId",
      "a session with no iOS client id presented")

    let bridge = Bridge()
    let session = ExactSignInGoogleSession(googleClientId: "srv", bridge: bridge)
    checks.that(
      failure(await signIn(session, context())) == "USER_ACTIVATION_REQUIRED",
      "a sign-in without user activation was presented")
    checks.that(bridge.calls() == 0, "a refused sign-in reached the presenter")

    // The presenter sees the hashed nonce; a returned token is checked against it.
    let first = Task { @MainActor in await signIn(session) }
    await until { bridge.calls() == 1 }
    checks.that(bridge.nonce(0) == hashed, "the presenter was not given the hashed nonce")
    let second = Task { @MainActor in await signIn(session) }
    try? await Task.sleep(nanoseconds: 200_000_000)
    checks.that(
      bridge.calls() == 1, "a second sign-in while one is presented was not refused as busy")
    checks.that(
      failure(await second.value) == "busy(resource: \"google-sheet\")",
      "a second sign-in while one is presented failed for another reason")
    bridge.call(0).answer(
      .success(
        SignInCredential(provider: .apple, identityToken: jwt(["nonce": hashed]), userId: "u1")))
    let accepted = try? await first.value.get()
    checks.that(
      accepted?.provider == .google && accepted?.userId == "u1", "a matching sign-in was refused")

    let replay = Task { @MainActor in await signIn(session) }
    await until { bridge.calls() == 2 }
    bridge.call(1).answer(
      .success(
        SignInCredential(provider: .google, identityToken: jwt(["nonce": "other"]), userId: "u2")))
    checks.that(
      failure(await replay.value) == "NonceMismatch", "a token bound to another nonce was accepted")

    // A sign-in the presenter never answers ends when the session is destroyed.
    let hung = Task { @MainActor in await signIn(session) }
    await until { bridge.calls() == 3 }
    await session.destroy(sessionId: 1)
    let ended = Task { @MainActor in await hung.value }
    let deadline = Task {
      try? await Task.sleep(nanoseconds: 3_000_000_000)
      bridge.call(2).answer(.failure(ModuleCallError.custom(code: "StillPending", message: "")))
    }
    let outcome = await ended.value
    deadline.cancel()
    checks.that(
      failure(outcome) == "SESSION_DESTROYED",
      "a sign-in the provider never answered outlived destroy(): \(failure(outcome))")
    await session.destroy(sessionId: 1)
    checks.that(
      failure(await signIn(session)) == "SESSION_DESTROYED" && bridge.calls() == 3,
      "a destroyed session presented a sign-in")
    checks.finish()
  }
}
