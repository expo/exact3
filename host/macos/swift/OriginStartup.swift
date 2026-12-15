import AppKit
import Foundation
import os

/// Session-owned AppKit startup controller for local-first Origin apps (`apps/notes/fixtures/local`,
/// `LLP 1172.026.006`, `LLP 1252` Slice 2). Keeps origin data under the user's Application
/// Support directory (`<bundleId>/Origin`), never touches UIKit, and pumps
/// `exact_origin_begin` / `exact_origin_pump` / `exact_origin_session_pump` cleanly on main.
private final class MacOriginWake: Sendable {
  private let state = OSAllocatedUnfairLock(
    initialState: (current: 0, queued: false, wanted: nil as Int?))
  private let drain: @MainActor @Sendable (Int) -> Void

  init(_ drain: @escaping @MainActor @Sendable (Int) -> Void) { self.drain = drain }

  func advance() -> Int {
    state.withLock {
      $0.current += 1
      return $0.current
    }
  }

  func signal(_ attempt: Int) {
    let shouldEnqueue = state.withLock { s -> Bool in
      guard s.current == attempt else { return false }
      s.wanted = attempt
      guard !s.queued else { return false }
      s.queued = true
      return true
    }
    guard shouldEnqueue else { return }
    DispatchQueue.main.async {
      let next = self.state.withLock { s -> Int? in
        s.queued = false
        return s.wanted == s.current ? s.current : nil
      }
      if let next { self.drain(next) }
    }
  }
}

@MainActor
final class MacOriginStartup {
  private weak var hostView: SessionView?
  private var start: OpaquePointer?
  private var deadline: DispatchWorkItem?
  private var attempt = 0
  private lazy var wake = MacOriginWake { [weak self] token in
    self?.pump(token)
  }

  deinit {
    deadline?.cancel()
    if let s = start {
      exact_origin_drop(s)
      start = nil
    }
  }

  func begin(in hostView: SessionView) {
    self.hostView = hostView
    attempt = wake.advance()
    guard let planPath = Bundle.main.path(forResource: "origin", ofType: "plan") else {
      hostView.presentRefusal("origin refusal: missing Resources/origin.plan")
      return
    }
    let dirPath: String
    let args = ProcessInfo.processInfo.arguments
    if let idx = args.firstIndex(of: "--exact-origin-dir"), idx + 1 < args.count {
      dirPath = args[idx + 1]
    } else {
      let bundleId = Bundle.main.bundleIdentifier ?? "org.exact.macos"
      let appSupport =
        (try? FileManager.default.url(
          for: .applicationSupportDirectory, in: .userDomainMask, appropriateFor: nil, create: true))
        ?? FileManager.default.temporaryDirectory
      let bundleDir = appSupport.appendingPathComponent(bundleId, isDirectory: true)
      try? FileManager.default.createDirectory(
        at: bundleDir, withIntermediateDirectories: true, attributes: nil)
      dirPath = bundleDir.appendingPathComponent("Origin", isDirectory: true).path
    }
    let w = Float(max(1, hostView.bounds.width))
    let h = Float(max(1, hostView.bounds.height))
    let font = Float(NSFont.systemFontSize)
    let ctx = Unmanaged.passRetained(wake).toOpaque()
    start = exact_origin_begin(
      planPath, dirPath, w, h, font, measureStyledTextMac, attempt, ctx,
      { Unmanaged<MacOriginWake>.fromOpaque($0!).takeUnretainedValue().signal($1) },
      { Unmanaged<MacOriginWake>.fromOpaque($0!).release() })
    pump(attempt)
  }

  private func pump(_ token: Int) {
    guard token == attempt, let hostView else { return }
    if let raw = hostView.session {
      exact_origin_session_pump(raw)
      hostView.take()
      return
    }
    guard let start else { return }
    deadline?.cancel()
    var session: UnsafeMutableRawPointer?
    let status = exact_origin_pump(start, &session)
    switch status {
    case ExactOriginWaiting:
      let ns = exact_origin_deadline_ns(start)
      let clampedNs = Int(min(ns, UInt64(Int.max)))
      let item = DispatchWorkItem { [weak self] in self?.pump(token) }
      deadline = item
      DispatchQueue.main.asyncAfter(deadline: .now() + .nanoseconds(clampedNs), execute: item)
    case ExactOriginReady:
      exact_origin_drop(start)
      self.start = nil
      guard let session else { return }
      hostView.mountPreparedOriginSession(session)
    default:
      let msg = exact_origin_message(start).map { String(cString: $0) } ?? "origin refused"
      exact_origin_drop(start)
      self.start = nil
      hostView.presentRefusal("origin refusal: \(msg)")
    }
  }
}
