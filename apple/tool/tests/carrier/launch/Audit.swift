import ExactTransport
import UIKit

@MainActor func readLaunchAudit(_ view: SessionView) {
  guard CommandLine.arguments.contains("--launch-audit"),
    let session = view.session
  else { return }
  if CommandLine.arguments.contains("--launch-lifecycle") { auditDiscardedTransport() }
  let bytes = Array(#"{"inspect":true}"#.utf8)
  let text = bytes.withUnsafeBufferPointer { b in
    stringBytes { exact_session_drive(session, b.baseAddress, b.count, $0) }
  }
  let row = (try? JSONSerialization.jsonObject(with: Data(text.utf8))) as? [String: Any]
  let turns = row?["turns"] as? [[String: Any]]
  let opens = turns?.compactMap { ($0["cause"] as? [String: Any])?["Open"] as? String }
  logEvent([
    "event": "launch-audit", "session": view.identity, "opens": opens ?? [],
    "texts": view.views.values.compactMap { ($0 as? UILabel)?.text },
  ])
}

private final class DiscardedTransport {
  weak var carrier: URLCarrier?
  weak var client: URLSession?
}

@MainActor private func auditDiscardedTransport() {
  let screen = ScreenController()
  prepareAppTransport(screen)
  let carrier = screen.launchTransports[0].carrier
  let lifetime = DiscardedTransport()
  lifetime.carrier = carrier
  let wire = Mirror(reflecting: carrier).descendant("wire") as! DispatchQueue
  wire.async {
    lifetime.client = Mirror(reflecting: carrier).descendant("client") as? URLSession
    logDiscardedTransport(lifetime, made: lifetime.client != nil, attempts: 20)
  }
}

private func logDiscardedTransport(_ lifetime: DiscardedTransport, made: Bool, attempts: Int) {
  DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) {
    if attempts > 0 && (lifetime.carrier != nil || lifetime.client != nil) {
      logDiscardedTransport(lifetime, made: made, attempts: attempts - 1)
      return
    }
    logEvent([
      "event": "launch-lifetime", "made": made, "carrierAlive": lifetime.carrier != nil,
      "sessionAlive": lifetime.client != nil,
    ])
  }
}
