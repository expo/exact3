import ExactModules
import Foundation

let rawNonce = "0123456789abcdef-nonce"

@MainActor
func signIn(
  _ session: ExactSignInSession, nonce: String = rawNonce,
  context ctx: CallContext = context(gesture: true)
) async -> String {
  do {
    let credential = try await session.signInWithApple(
      context: ctx, args: ExactSignIn_SignInWithAppleArgs(nonce: nonce))
    return "ok \(credential.userId)"
  } catch { return code(error) }
}

func state(_ session: ExactSignInSession, _ user: String) async -> String {
  do {
    return try await session.getAppleCredentialState(
      context: context(), args: ExactSignIn_GetAppleCredentialStateArgs(userId: user)
    ).rawValue
  } catch { return code(error) }
}

@main
struct Probe {
  @MainActor
  static func main() async {
    let checks = Checks()
    checks.that(
      (try? ExactSignInSession.hashNonceSha256Hex(rawNonce))
        == "db0fc435aa49295ce90e59fbf9f18faafbcfd7c947f620781fd206bdfbf14e2d",
      "the nonce's SHA-256 hex differs from its digest")
    checks.that(
      (try? ExactSignInSession.hashNonceSha256Hex("short")) == nil,
      "a nonce shorter than 16 bytes was accepted")

    let session = ExactSignInSession(appleClientId: "com.example.app")
    checks.that(
      await signIn(session, context: context()) == "USER_ACTIVATION_REQUIRED",
      "a sign-in without user activation was presented")
    let background = CallContext(
      sessionId: 1, generation: 1, owner: 1, requestId: 1, origin: .userGesture,
      userActivation: true, foreground: false)
    checks.that(
      await signIn(session, context: background) == "FOREGROUND_REQUIRED",
      "a sign-in was presented from the background")
    checks.that(
      await signIn(session, nonce: "short") == "invalid:nonce",
      "a sign-in with a short nonce was presented")
    checks.that(
      await signIn(ExactSignInSession(appleClientId: ""))
        == "grantDenied(capability: \"signin.apple\")",
      "a session without a client id presented")

    // A revocation the app learned of is answered without asking the system, per session.
    let other = ExactSignInSession(appleClientId: "com.example.app")
    session.revokeCredential(userId: "u1")
    checks.that(await state(session, "u1") == "revoked", "a revoked user was not reported revoked")
    other.revokeCredential(userId: "u2")
    let seen = await state(session, "u2")
    checks.that(seen != "revoked", "a revocation in one session was seen by another")

    // The system sheet cannot present in this process: each request fails, and a failed
    // request leaves the session free for the next.
    let first = await signIn(session)
    let second = await signIn(session)
    checks.that(
      first == "SignInFailed" && second == first,
      "a sign-in after a failed one gave \(second) (first \(first))")
    await session.destroy(sessionId: 1)
    await session.destroy(sessionId: 1)
    let afterSignIn = await signIn(session)
    let afterState = await state(session, "u1")
    checks.that(
      afterSignIn == "SESSION_DESTROYED" && afterState == "SESSION_DESTROYED",
      "a destroyed session answered")
    checks.finish()
  }
}
