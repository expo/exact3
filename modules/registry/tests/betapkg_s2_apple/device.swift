import ExactModules
import Foundation

/// The outcome of a read run in its own task, polled with a deadline so a read that is never
/// answered fails its check instead of hanging the probe.
final class Outcome: @unchecked Sendable {
  let lock = NSLock()
  var value: Result<NetworkState, any Error>?
  var current: Result<NetworkState, any Error>? { lock.withLock { value } }
}

func read(_ session: ExactDeviceSession) -> Outcome {
  let outcome = Outcome()
  Task.detached {
    let result: Result<NetworkState, any Error>
    do {
      result = .success(try await session.getNetwork(context: context(), args: .init()))
    } catch {
      result = .failure(error)
    }
    outcome.lock.withLock { outcome.value = result }
  }
  return outcome
}

/// Waits up to `ms` for `outcome`; nil when it never came.
func settle(_ outcome: Outcome, ms: Int) async -> Result<NetworkState, any Error>? {
  for _ in 0..<(ms / 10) {
    if let value = outcome.current { return value }
    try? await Task.sleep(nanoseconds: 10_000_000)
  }
  return outcome.current
}

func destroyed(_ result: Result<NetworkState, any Error>?) -> Bool {
  guard case .failure(ModuleCallError.custom(let code, _))? = result else { return false }
  return code == "SESSION_DESTROYED"
}

final class Seen: @unchecked Sendable {
  let lock = NSLock()
  var states: [NetworkState] = []
  var count: Int { lock.withLock { states.count } }
}

@main
struct Probe {
  static func main() async {
    let checks = Checks()
    let wifi = NetworkState(connection: .wifi, isInternetReachable: true, saveData: false)
    let offline = NetworkState(connection: .none, isInternetReachable: false, saveData: true)
    let unsettled = NetworkState(connection: .unknown, isInternetReachable: nil, saveData: false)

    let live = ExactDeviceSession(sessionId: 1)
    let info = try? await live.getInfo(context: context(), args: .init())
    checks.that(
      info?.os == "ios" && info?.arch == "aarch64" && (info?.logicalCpus ?? 0) >= 1,
      "device info did not describe the Simulator: \(String(describing: info))")
    let real = await settle(read(live), ms: 2000)
    let again = await settle(read(live), ms: 2000)
    checks.that(
      (try? real?.get())?.isInternetReachable != nil
        && (try? again?.get())?.isInternetReachable != nil,
      "the platform path monitor did not settle the network within the bound")
    await live.destroy(sessionId: 1)

    // Before the monitor's first callback a read waits for it, up to the bound.
    let quiet = ExactDeviceSession(sessionId: 2, startMonitor: false)
    let started = Date()
    let expired = await settle(read(quiet), ms: 2000)
    let waited = Date().timeIntervalSince(started)
    checks.that(
      (try? expired?.get()) == unsettled && waited >= 0.4,
      "an unsettled read outlived the settle bound or did not wait for it")

    let early = ExactDeviceSession(sessionId: 3, startMonitor: false)
    let other = ExactDeviceSession(sessionId: 4, startMonitor: false)
    let waiting = read(early)
    try? await Task.sleep(nanoseconds: 50_000_000)
    early.recordNetworkUpdate(wifi)
    checks.that(
      (try? await settle(waiting, ms: 300)?.get()) == wifi,
      "a read waiting for the first callback was not answered by it")
    early.recordNetworkUpdate(offline)
    checks.that(
      (try? await early.getNetwork(context: context(), args: .init())) == offline,
      "a settled read did not answer the last update")
    let isolated = await settle(read(other), ms: 2000)
    checks.that(
      (try? isolated?.get()) == unsettled, "one session's update settled another session")

    let seen = Seen()
    let id = try? early.subscribeNetworkChanges { s in seen.lock.withLock { seen.states.append(s) }
    }
    early.recordNetworkUpdate(wifi)
    checks.that(seen.count == 1, "a network observer was not notified")
    if let id { early.unsubscribeNetworkChanges(id: id) }
    early.recordNetworkUpdate(offline)
    checks.that(seen.count == 1, "an unsubscribed network observer was notified")

    // destroy ends a read still waiting for the first callback.
    await other.destroy(sessionId: 4)
    let fresh = ExactDeviceSession(sessionId: 5, startMonitor: false)
    let pending = read(fresh)
    try? await Task.sleep(nanoseconds: 50_000_000)
    await fresh.destroy(sessionId: 5)
    checks.that(
      destroyed(await settle(pending, ms: 300)), "a read waiting at destroy was not ended by it")

    _ = try? early.subscribeNetworkChanges { s in seen.lock.withLock { seen.states.append(s) } }
    await early.destroy(sessionId: 3)
    early.recordNetworkUpdate(wifi)
    checks.that(seen.count == 1, "a destroyed session notified an observer")
    checks.that(
      (try? await early.getInfo(context: context(), args: .init())) == nil,
      "getInfo after destroy was not refused")
    checks.that(
      destroyed(await settle(read(early), ms: 300)), "a read after destroy was not refused")
    checks.that(
      (try? early.subscribeNetworkChanges { _ in }) == nil,
      "a subscription after destroy was accepted")
    await early.destroy(sessionId: 3)
    await quiet.destroy(sessionId: 2)
    checks.finish()
  }
}
