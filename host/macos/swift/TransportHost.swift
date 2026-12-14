import AppKit
import Foundation

/// Session-owned AppKit host wrapper around `URLCarrier` (`apple/transport/Carrier.swift`,
/// reused verbatim via module `ExactTransport`) plus `EXKP` kept-answer persistence (`LLP 1252` Slice 1c).
final class MacTransportHost {
  let carrier = URLCarrier(queue: .main)
  private var persistKept = false
  private let keptQueue = DispatchQueue(label: "exact.macos.kept.io", qos: .utility)

  func attach(session: UnsafeMutableRawPointer, host: SessionView, persistKept: Bool = false) {
    self.persistKept = persistKept
    let args = ProcessInfo.processInfo.arguments
    #if DEVELOPMENT
      if let idx = args.firstIndex(of: "--transport-origin"), idx + 1 < args.count {
        carrier.origin = args[idx + 1]
      }
    #endif
    carrier.attach(session: session) { [weak host, weak self] in
      guard !macCoreOffMain else { return }
      host?.take()
      self?.flushKept()
    }
    if !macCoreOffMain { carrier.install() }
  }

  static func keptURL() -> URL? {
    let rawId = Bundle.main.bundleIdentifier ?? "exact-macos"
    let clean = rawId.lowercased().filter {
      ($0 >= "a" && $0 <= "z") || ($0 >= "0" && $0 <= "9") || $0 == "." || $0 == "-" || $0 == "_"
    }
    let dirName = clean.isEmpty ? "exact-macos" : String(clean.prefix(64))
    return FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first?
      .appendingPathComponent("exact-macos-kept", isDirectory: true)
      .appendingPathComponent(dirName, isDirectory: true)
      .appendingPathComponent("kept.bin")
  }

  static func readKeptData() -> Data? {
    guard let url = keptURL(),
      let attrs = try? FileManager.default.attributesOfItem(atPath: url.path),
      let size = attrs[.size] as? NSNumber, size.intValue > 0, size.intValue <= 512 * 1024
    else { return nil }
    return try? Data(contentsOf: url)
  }

  func open(location: String) -> Bool {
    if persistKept, let kept = Self.readKeptData() {
      return carrier.openKept(location: location, kept: kept)
    }
    return false
  }

  func pump() {
    carrier.pump()
    if macCoreOffMain { flushKept() }
  }

  private func flushKept() {
    guard persistKept, let data = carrier.takeKept(), !data.isEmpty, let target = Self.keptURL()
    else { return }
    let parent = target.deletingLastPathComponent()
    let tmp = target.appendingPathExtension("tmp.\(UUID().uuidString)")
    keptQueue.async {
      try? FileManager.default.createDirectory(at: parent, withIntermediateDirectories: true)
      try? data.write(to: tmp, options: [])
      _ = try? FileManager.default.replaceItemAt(target, withItemAt: tmp)
    }
  }

  func close() {
    carrier.close()
  }

  func probeMetrics() -> [String: Any]? {
    #if DEVELOPMENT
      return [
        "released": carrier.released.count,
        "delivered": carrier.delivered,
        "deliveries": carrier.deliveries,
        "answers": carrier.answers,
        "cancelled": carrier.cancelled.count,
        "violations": carrier.violations,
      ]
    #else
      return nil
    #endif
  }

  deinit {
    carrier.close()
  }
}
