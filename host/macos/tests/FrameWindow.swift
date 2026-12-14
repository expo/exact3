// Hold callbacks across invalidation so a stale delivery is deterministic.
final class CADisplayLink: NSObject {
  let target: NSObject
  let selector: Selector
  var invalidated = false

  init(_ target: NSObject, _ selector: Selector) {
    self.target = target
    self.selector = selector
  }

  func add(to loop: RunLoop, forMode mode: RunLoop.Mode) {
    precondition(loop === RunLoop.main && mode == .common)
  }

  func invalidate() { invalidated = true }
  func deliver() { _ = target.perform(selector, with: self) }
}

final class FrameWindow: NSWindow {
  var shown = true
  override var occlusionState: NSWindow.OcclusionState { shown ? [.visible] : [] }
  func show(_ next: Bool) {
    shown = next
    NotificationCenter.default.post(
      name: NSWindow.didChangeOcclusionStateNotification, object: self)
  }
}

final class SessionView {
  let clock = MacWakeHost(framePaced: true)
  var window: NSWindow?
  var session: UnsafeMutableRawPointer? { Unmanaged.passUnretained(self).toOpaque() }
  var links: [CADisplayLink] = []
  var next: Double? = 0
  var draining = true
  var arms = 0
  var wakes = 0

  func displayLink(target: NSObject, selector: Selector) -> CADisplayLink {
    let link = CADisplayLink(target, selector)
    links.append(link)
    return link
  }

  func take() {
    if draining { clock.rearm(self) }
  }
}

func queryAppDeadline(
  _ raw: UnsafeMutableRawPointer, _ now: Double, _ at: inout Double, _ leeway: inout Double,
  _ token: inout OpaquePointer?
) -> Bool {
  let host = Unmanaged<SessionView>.fromOpaque(raw).takeUnretainedValue()
  guard let next = host.next else { return false }
  at = next
  host.arms += 1
  token = OpaquePointer(raw)
  return true
}

func sameAppDeadlineArm(_ a: OpaquePointer?, _ b: OpaquePointer?) -> Bool { a == b }

func releaseAppDeadlineArm(_ token: OpaquePointer) {
  let host = Unmanaged<SessionView>.fromOpaque(UnsafeRawPointer(token)).takeUnretainedValue()
  host.arms -= 1
  precondition(host.arms >= 0)
}

func postAppWake(_ raw: UnsafeMutableRawPointer, _ token: OpaquePointer?, _ now: Double) -> Bool {
  let host = Unmanaged<SessionView>.fromOpaque(raw).takeUnretainedValue()
  precondition(host.arms == 1 && token == OpaquePointer(raw) && now >= host.next!)
  host.wakes += 1
  return true
}

MainActor.assumeIsolated {
  _ = NSApplication.shared
  let window = FrameWindow(
    contentRect: NSMakeRect(0, 0, 100, 100), styleMask: [], backing: .buffered, defer: false)
  let host = SessionView()
  host.window = window
  host.take()
  host.take()
  precondition(host.links.count == 1 && host.arms == 1)
  let old = host.links[0]
  window.show(false)
  precondition(old.invalidated && host.arms == 1)
  window.show(true)
  precondition(host.links.count == 2)
  let current = host.links[1]
  old.deliver()
  precondition(!current.invalidated && host.wakes == 0, "Old callback stopped the new display link")

  for count in 1...4 {
    current.deliver()
    precondition(host.wakes == count && host.arms == 1)
    precondition(!current.invalidated && host.links.count == 2, "Rebuilt the link between frames")
  }
  host.next = macHostNowMs() + 30_000
  host.take()
  precondition(current.invalidated && host.arms == 1)
  host.next = 0
  host.take()
  precondition(host.links.count == 3)
  let previous = host.links[2]
  host.window = FrameWindow(
    contentRect: window.frame, styleMask: [], backing: .buffered, defer: false)
  host.take()
  precondition(previous.invalidated && host.links.count == 4)
  let moved = host.links[3]
  previous.deliver()
  precondition(!moved.invalidated && host.wakes == 4)
  host.draining = false
  moved.deliver()
  precondition(moved.invalidated && host.arms == 0 && host.wakes == 5)

  host.draining = true
  host.take()
  let last = host.links.last!
  precondition(!last.invalidated && host.arms == 1)
  host.next = nil
  host.take()
  last.deliver()
  precondition(last.invalidated && host.arms == 0 && host.wakes == 5)
}
