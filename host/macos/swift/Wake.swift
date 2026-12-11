import Foundation

/// Session-owned monotonic deadline wake timer (`LLP 1172.005` E1, `P12`).
func macHostNowMs() -> Double {
  Double(DispatchTime.now().uptimeNanoseconds) / 1_000_000.0
}

final class MacWakeHost {
  private var timer: DispatchSourceTimer?
  private var armedAt: Double?
  private var armedToken: OpaquePointer?

  deinit {
    cancel()
  }

  func cancel() {
    timer?.cancel()
    timer = nil
    armedAt = nil
    if let tok = armedToken {
      releaseAppDeadlineArm(tok)
      armedToken = nil
    }
  }

  func rearm(_ host: SessionView) {
    guard let session = host.session else {
      cancel()
      return
    }
    var at = 0.0
    var leeway = 0.0
    var token: OpaquePointer?
    guard queryAppDeadline(session, macHostNowMs(), &at, &leeway, &token) else {
      cancel()
      return
    }
    if let prev = armedAt, abs(prev - at) < 0.01 {
      if let tok = token { releaseAppDeadlineArm(tok) }
      return
    }
    cancel()
    armedAt = at
    armedToken = token
    let source = DispatchSource.makeTimerSource(queue: .main)
    source.setEventHandler { [weak self, weak host] in
      guard let self, let host, let session = host.session else { return }
      let tok = self.armedToken
      self.armedToken = nil
      self.timer?.cancel()
      self.timer = nil
      self.armedAt = nil
      let ran = postAppWake(session, tok, macHostNowMs())
      if let tok { releaseAppDeadlineArm(tok) }
      if ran {
        host.take()
      } else {
        self.rearm(host)
      }
    }
    timer = source
    let delayMs = max(0, at - macHostNowMs())
    source.schedule(
      deadline: .now() + .microseconds(Int((delayMs * 1000.0).rounded(.up))),
      repeating: .never,
      leeway: .microseconds(max(100, Int(leeway * 1000.0))))
    source.resume()
  }
}
