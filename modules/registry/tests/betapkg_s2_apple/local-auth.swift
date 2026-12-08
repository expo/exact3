import ExactModules
import Foundation

@MainActor
func authenticate(
  _ session: ExactLocalAuthSession, reason: String = "Unlock notes",
  context ctx: CallContext = context(gesture: true)
) async -> String {
  do {
    return
      "\(try await session.authenticate(context: ctx, args: ExactLocalAuth_AuthenticateArgs(reason: reason)))"
  } catch { return code(error) }
}

func capabilities(_ session: ExactLocalAuthSession) async -> String {
  do {
    let caps = try await session.canAuthenticate(
      context: context(), args: ExactLocalAuth_CanAuthenticateArgs())
    return "\(caps.biometry.rawValue) \(caps.canProtectSecrets)"
  } catch { return code(error) }
}

@main
struct Probe {
  @MainActor
  static func main() async {
    let checks = Checks()
    let session = ExactLocalAuthSession()
    // A fresh Simulator device has no enrolled biometry.
    let caps = await capabilities(session)
    checks.that(caps.hasPrefix("none "), "a device with no enrolled biometry reported \(caps)")

    checks.that(
      await authenticate(session, context: context()) == "USER_ACTIVATION_REQUIRED",
      "a prompt without user activation was shown")
    let background = CallContext(
      sessionId: 1, generation: 1, owner: 1, requestId: 1, origin: .userGesture,
      userActivation: true, foreground: false)
    checks.that(
      await authenticate(session, context: background) == "FOREGROUND_REQUIRED",
      "a prompt was shown from the background")
    checks.that(
      await authenticate(session, reason: " \n") == "invalid:reason",
      "an empty reason was accepted")

    // No prompt can show in this process, so an evaluation stays in flight: a second is
    // refused as busy, and destroy() invalidates the first, which ends cancelled.
    let prompt = Task { @MainActor in await authenticate(session) }
    try? await Task.sleep(nanoseconds: 300_000_000)
    let busyWait = watchdog(checks, "a second prompt while one is in flight was not refused")
    let second = await authenticate(session)
    busyWait.cancel()
    checks.that(
      second == "busy(resource: \"prompt\")",
      "a second prompt while one is in flight was not refused: it gave \(second)")
    let guardWait = watchdog(checks, "a prompt in flight outlived destroy()")
    await session.destroy(sessionId: 1)
    let ended = await prompt.value
    guardWait.cancel()
    checks.that(ended == "UserCancelled", "a prompt ended by destroy() gave \(ended)")

    await session.destroy(sessionId: 1)
    await session.destroy(sessionId: 1)
    let afterPrompt = await authenticate(session)
    let afterCaps = await capabilities(session)
    checks.that(
      afterPrompt == "SESSION_DESTROYED" && afterCaps == "SESSION_DESTROYED",
      "a destroyed session answered")
    checks.finish()
  }
}
