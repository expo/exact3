import ExactModules
import Foundation
import UIKit

/// A notification center that counts the observers added and removed through it.
final class CountingCenter: NotificationCenter, @unchecked Sendable {
  let lock = NSLock()
  var added = 0
  var removed = 0

  override func addObserver(
    forName name: NSNotification.Name?, object obj: Any?, queue: OperationQueue?,
    using block: @escaping @Sendable (Notification) -> Void
  ) -> any NSObjectProtocol {
    lock.withLock { added += 1 }
    return super.addObserver(forName: name, object: obj, queue: queue, using: block)
  }

  override func removeObserver(_ observer: Any) {
    lock.withLock { removed += 1 }
    super.removeObserver(observer)
  }
}

final class Received: @unchecked Sendable {
  let lock = NSLock()
  var metrics: [KeyboardMetrics] = []
  func append(_ m: KeyboardMetrics) { lock.withLock { metrics.append(m) } }
  var all: [KeyboardMetrics] { lock.withLock { metrics } }
}

@MainActor
func show(_ center: NotificationCenter, height: CGFloat, window: UIWindow) async {
  let frame = CGRect(
    x: 0, y: window.bounds.height - height, width: window.bounds.width, height: height)
  center.post(
    name: UIResponder.keyboardWillShowNotification, object: nil,
    userInfo: [
      UIResponder.keyboardFrameEndUserInfoKey: frame,
      UIResponder.keyboardAnimationDurationUserInfoKey: 0.25,
    ])
  // The adapter observes on the main queue; let it run.
  try? await Task.sleep(nanoseconds: 100_000_000)
}

@MainActor
func code(_ body: () async throws -> Void) async -> String? {
  do {
    try await body()
    return nil
  } catch ModuleCallError.custom(let code, _) {
    return code
  } catch {
    return "\(error)"
  }
}

@main
struct Probe {
  @MainActor
  static func main() async {
    let checks = Checks()
    checks.that(
      exactKeyboardOverlap(
        keyboardFrame: CGRect(x: 0, y: 500, width: 390, height: 344),
        windowBounds: CGRect(x: 0, y: 0, width: 390, height: 844)) == 344,
      "the overlap of a keyboard inside the window was not its height")
    checks.that(
      exactKeyboardOverlap(
        keyboardFrame: CGRect(x: 0, y: 900, width: 390, height: 300),
        windowBounds: CGRect(x: 0, y: 0, width: 390, height: 844)) == 0,
      "a keyboard outside the window overlapped it")

    let window = UIWindow(frame: CGRect(x: 0, y: 0, width: 390, height: 844))
    let center = CountingCenter()
    let session = ExactKeyboardSession(window: { window }, notificationCenter: center)
    checks.that(center.lock.withLock { center.added } == 3, "the session did not observe 3 names")
    let received = Received()
    let first = try? session.subscribeMetrics { received.append($0) }
    await show(center, height: 300, window: window)
    let expected = KeyboardMetrics(visible: true, heightPx: 300, durationMs: 250)
    checks.that(received.all == [expected], "a keyboard frame was not published: \(received.all)")
    checks.that((try? session.currentMetrics()) == expected, "current metrics missed the frame")

    if let first { session.unsubscribeMetrics(id: first) }
    await show(center, height: 200, window: window)
    checks.that(received.all.count == 1, "an unsubscribed listener still received metrics")

    let background = CallContext(
      sessionId: 1, generation: 1, owner: 1, requestId: 2, origin: .app,
      userActivation: false, foreground: false)
    let refused = await code {
      try await session.dismiss(context: background, args: ExactKeyboard_DismissArgs())
    }
    checks.that(refused == "FOREGROUND_REQUIRED", "dismiss ran in the background")

    _ = try? session.subscribeMetrics { received.append($0) }
    await session.destroy(sessionId: 1)
    checks.that(
      center.lock.withLock { center.removed } == 3, "destroy left keyboard observers registered")
    await show(center, height: 250, window: window)
    checks.that(received.all.count == 1, "a destroyed session published metrics")
    let dismissed = await code {
      try await session.dismiss(context: context(), args: ExactKeyboard_DismissArgs())
    }
    checks.that(dismissed == "SESSION_DESTROYED", "dismiss after destroy was not refused")
    checks.that(
      (try? session.subscribeMetrics { _ in }) == nil, "a subscription after destroy was accepted")
    await session.destroy(sessionId: 1)
    checks.that(
      center.lock.withLock { center.removed } == 3, "a second destroy removed observers again")
    checks.finish()
  }
}
