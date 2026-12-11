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
      host?.take()
      if let self, self.persistKept { self.flushKept() }
    }
    carrier.install()
  }

  static func keptURL() -> URL? {
    FileManager.default.urls(for: .cachesDirectory, in: .userDomainMask).first?
      .appendingPathComponent("exact-macos-kept.bin")
  }

  func flushKept() {
    guard let data = carrier.takeKept(), !data.isEmpty, let target = Self.keptURL() else { return }
    let tmp = target.appendingPathExtension("tmp.\(UUID().uuidString)")
    keptQueue.async {
      try? data.write(to: tmp, options: [])
      _ = try? FileManager.default.replaceItemAt(target, withItemAt: tmp)
    }
  }

  func close() {
    carrier.close()
  }

  deinit {
    carrier.close()
  }
}
