import ExactModules
import Foundation

typealias Slice = ExactAuthSessionSlice

func valid(_ url: String) -> Bool { (try? Slice.validateAuthUrl(url)) != nil }

func redirect(_ url: String, callback: String = "http://127.0.0.1/cb", state: String = "s1")
  -> String
{
  do {
    _ = try Slice.verifyCallbackRedirect(
      expectedCallback: callback, expectedState: state, redirectUrl: url)
    return "ok"
  } catch { return code(error) }
}

@MainActor
func open(
  _ session: Slice, url: String = "https://issuer.example/authorize",
  callback: String = "http://127.0.0.1/cb", state: String = "s1",
  context ctx: CallContext = context(gesture: true)
) async -> String {
  do {
    _ = try await session.openAuthSession(
      context: ctx,
      args: ExactAuthSession_OpenAuthSessionArgs(
        url: url, callback: callback, state: state, ephemeral: true))
    return "ok"
  } catch { return code(error) }
}

@main
struct Probe {
  @MainActor
  static func main() async {
    let checks = Checks()
    checks.that(
      valid("https://issuer.example/authorize?x=1") && valid("http://127.0.0.1:8080/a")
        && valid("http://localhost/a") && valid("http://[::1]:9/a"),
      "an https or loopback http auth URL was refused")
    checks.that(
      !valid("http://issuer.example/authorize") && !valid("http://127.0.0.1.evil.example/")
        && !valid("javascript:alert(1)") && !valid("ftp://issuer.example/"),
      "a non-https, non-loopback auth URL was accepted")
    checks.that(
      !valid("https://user:pw@issuer.example/") && !valid("https://user@issuer.example/"),
      "an auth URL with userinfo was accepted")

    checks.that(
      Slice.callbackMatchesGrant("myapp://cb", grant: "myapp://cb")
        && Slice.callbackMatchesGrant("http://127.0.0.1:49152/cb", grant: "http://127.0.0.1/cb")
        && Slice.callbackMatchesGrant("http://localhost:8080/", grant: "http://localhost"),
      "a callback its grant names was refused")
    checks.that(
      !Slice.callbackMatchesGrant("http://127.0.0.1:49152/other", grant: "http://127.0.0.1/cb")
        && !Slice.callbackMatchesGrant(
          "http://127.0.0.1.evil.example:80/cb", grant: "http://127.0.0.1/cb")
        && !Slice.callbackMatchesGrant(
          "http://127.0.0.1:80@evil.example/cb", grant: "http://127.0.0.1/cb")
        && !Slice.callbackMatchesGrant("myapp://cb2", grant: "myapp://cb"),
      "a callback outside its grant was accepted")

    checks.that(
      redirect("http://127.0.0.1:5000/cb?code=c&state=s1") == "ok",
      "a redirect to the granted callback with its state was refused")
    checks.that(
      redirect("http://127.0.0.1:5000/cb?code=c&state=s2") == "StateMismatch"
        && redirect("http://127.0.0.1:5000/cb?code=c") == "StateMismatch",
      "a redirect with another or no state was accepted")
    checks.that(
      redirect("http://127.0.0.1:5000/evil?state=s1") == "CallbackMismatch"
        && redirect("https://evil.example/cb?state=s1") == "CallbackMismatch",
      "a redirect to another callback was accepted")

    // Each guard refuses before any browser sheet is created.
    let session = Slice(allowedCallbacks: ["http://127.0.0.1/cb"])
    checks.that(
      await open(session, context: context()) == "USER_ACTIVATION_REQUIRED",
      "an auth session without user activation was opened")
    let background = CallContext(
      sessionId: 1, generation: 1, owner: 1, requestId: 1, origin: .userGesture,
      userActivation: true, foreground: false)
    checks.that(
      await open(session, context: background) == "FOREGROUND_REQUIRED",
      "an auth session was opened from the background")
    checks.that(
      await open(session, state: "  ") == "invalid:state", "an empty state was accepted")
    checks.that(
      await open(session, callback: "http://127.0.0.1:1/elsewhere")
        == "grantDenied(capability: \"auth.callback\")",
      "a callback outside the allowed callbacks was accepted")
    checks.that(
      await open(session, url: "http://issuer.example/authorize") == "invalid:url",
      "a cleartext auth URL was opened")

    // A sheet cannot present in this process (no window): it fails, and leaves the session free.
    let firstStart = await open(session)
    let secondStart = await open(session)
    checks.that(
      firstStart == "AuthSessionFailed" && secondStart == firstStart,
      "a failed start left the session busy: \(firstStart), then \(secondStart)")

    await session.destroy(sessionId: 1)
    await session.destroy(sessionId: 1)
    checks.that(
      await open(session) == "SESSION_DESTROYED", "a destroyed session opened an auth session")
    checks.finish()
  }
}
