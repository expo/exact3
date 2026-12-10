import ExactTransport
import UIKit

final class TransportOwner {
  let carrier = URLCarrier(queue: .main)
  var persistKept = false
  private var keptWriteSeq: UInt64 = 0
  private let keptQueue = DispatchQueue(label: "exact.kept.io", qos: .utility)
  #if DEVELOPMENT
    var launch: LaunchObservation?
  #endif

  func install(_ host: SessionView, session: UnsafeMutableRawPointer, persistKept: Bool = false) {
    self.persistKept = persistKept
    carrier.attach(
      session: session,
      changed: { [weak host, weak self] in
        host?.take()
        if let self, self.persistKept {
          self.flushKept(session: session, sessionId: host?.identity ?? 0)
        }
      })
    #if DEVELOPMENT
      carrier.origin = argument("--transport-origin") ?? ""
    #endif
    carrier.install()
  }

  static func keptFileURL() -> URL? {
    FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first?
      .appendingPathComponent("exact-kept.bin")
  }

  static func readKeptData() -> Data? {
    guard let url = keptFileURL(),
      let attrs = try? FileManager.default.attributesOfItem(atPath: url.path),
      let size = attrs[.size] as? NSNumber, size.intValue > 0, size.intValue <= 512 * 1024
    else { return nil }
    return try? Data(contentsOf: url)
  }

  func flushKept(session: UnsafeMutableRawPointer, sessionId: UInt64) {
    var count = 0
    guard let raw = exact_carrier_take_kept(session, &count), count > 0 else { return }
    let data = Data(bytes: raw, count: count)
    exact_carrier_free_bytes(UnsafeMutablePointer(mutating: raw), count)
    keptWriteSeq &+= 1
    let seq = keptWriteSeq
    let pid = ProcessInfo.processInfo.processIdentifier
    guard let target = Self.keptFileURL() else { return }
    let tmp = target.deletingLastPathComponent()
      .appendingPathComponent("exact-kept.\(pid).\(sessionId).\(seq).tmp")
    keptQueue.async {
      do {
        try data.write(to: tmp, options: [])
        _ = try FileManager.default.replaceItemAt(target, withItemAt: tmp)
      } catch {
        try? FileManager.default.removeItem(at: tmp)
      }
    }
  }

  func close() { carrier.close() }
  deinit { carrier.close() }
}

/// Release-safe app delegate owning a take-once early transport (`LLP 1240.002` D3, `P12`).
/// Named `TransportAppDelegate` (never `LaunchAppDelegate`) to preserve release symbol isolation
/// (`apple/tool/tests/carrier/launch.rs:555`). Strictly guarded against `ActivePrewarm=1`,
/// background modes, `--two` multi-session isolation, and OTA-linked apps (`earlyLaunchAllowed`).
class TransportAppDelegate: UIResponder {
  private var earlyTransport: TransportOwner?

  override init() {
    super.init()
    #if !DEVELOPMENT
      let prewarming = ProcessInfo.processInfo.environment["ActivePrewarm"] == "1"
      let multi = CommandLine.arguments.contains("--two")
      let bgModes =
        (Bundle.main.object(forInfoDictionaryKey: "UIBackgroundModes") as? [Any])?.isEmpty == false
      let bgTasks =
        (Bundle.main.object(forInfoDictionaryKey: "BGTaskSchedulerPermittedIdentifiers") as? [Any])?
        .isEmpty == false
      let hasDelivery = Bundle.main.url(forResource: "delivery", withExtension: "json") != nil
      if !prewarming && !multi && !bgModes && !bgTasks && !hasDelivery,
        let exlsURL = Bundle.main.url(forResource: "launch", withExtension: "exls")
      {
        let owner = TransportOwner()
        owner.carrier.preload(exlsURL: exlsURL)
        earlyTransport = owner
      }
    #endif
  }

  func takeEarlyTransport() -> TransportOwner? {
    let taken = earlyTransport
    earlyTransport = nil
    return taken
  }
}

class TransportScreen: UIViewController {
  var launchTransports: [TransportOwner] = []
  var preloadedPlanData: Data?
}

extension SessionView {
  func installTransport(_ owner: TransportOwner, persistKept: Bool = false) {
    guard let session else { return }
    transport?.close()
    owner.install(self, session: session, persistKept: persistKept)
    transport = owner
  }
}

func prepareAppTransport(_ screen: ScreenController) {
  if screen.shouldAttachTransport() {
    let count = CommandLine.arguments.contains("--two") ? 2 : 1
    var owners: [TransportOwner] = []
    if count == 1, screen.isPrimaryScene,
      let delegate = UIApplication.shared.delegate as? TransportAppDelegate,
      let early = delegate.takeEarlyTransport()
    {
      owners.append(early)
    }
    while owners.count < count {
      owners.append(TransportOwner())
    }
    screen.launchTransports = owners
    #if !DEVELOPMENT
      if count == 1, let owner = screen.launchTransports.first {
        if let planData = prepareScreenDeliveryPlan(screen) {
          screen.preloadedPlanData = planData
          owner.carrier.preload(planData: planData, location: screen.location)
        } else {
          owner.carrier.preload(
            planURL: Bundle.main.url(forResource: "hello", withExtension: "plan"),
            location: screen.location)
        }
      }
    #endif
  }
}
func installAppTransport(_ screen: ScreenController, _ view: SessionView) {
  guard let owner = screen.launchTransports.popLast() else { return }
  let primarySingle =
    screen.isPrimaryScene && !screen.rootedLaunch && !CommandLine.arguments.contains("--two")
    && screen.sessions.count == 1
  view.installTransport(owner, persistKept: primarySingle)
  #if DEVELOPMENT
    observeLaunchTransport(owner)
  #endif
}
func openAppSession(
  _ view: SessionView, _ session: UnsafeMutableRawPointer, _ location: String, launching: Bool
) -> Bool {
  let bytes = Array(location.utf8)
  if launching, view.transport?.persistKept == true, let kept = TransportOwner.readKeptData() {
    return bytes.withUnsafeBufferPointer { u in
      kept.withUnsafeBytes { k in
        exact_carrier_open_kept(
          session, u.baseAddress, u.count, k.bindMemory(to: UInt8.self).baseAddress, k.count)
      }
    }
  }
  return bytes.withUnsafeBufferPointer {
    exact_session_open(session, $0.baseAddress, $0.count)
  }
}
func pumpAppTransport(_ view: SessionView) {
  #if DEVELOPMENT
    view.transport?.launch?.opened = sinceProcessStart()
  #endif
  view.transport?.carrier.pump()
}

// Generic fallback for non-delivery apps; delivery apps emit a concrete overload in `Links.swift`
// that opens `DeliveryHost` once on `ScreenController` and transfers it to `SessionView` (`LLP 1240.002` D1).
@inline(__always)
private func prepareScreenDeliveryPlan<T: UIViewController>(_: T) -> Data? { nil }
