import AVFoundation

extension ExactMacAppDelegate {
  @MainActor func exerciseWindow() {
    applicationDidFinishLaunching(Notification(name: NSApplication.didFinishLaunchingNotification))
    guard let window, let host = sessionView, macCoreOffMain == expectsWorker else {
      fatalError("missing window or wrong list owner")
    }
    func find(_ name: String) -> UInt32? { host.testIds.first { $0.value == name }?.key }
    func clip(_ index: Int) -> SceneVideoView? {
      find("clip-\(index)").flatMap { host.views[$0] as? SceneVideoView }
    }
    func layer(_ view: SceneVideoView) -> AVPlayerLayer? {
      view.layer?.sublayers?.compactMap { $0 as? AVPlayerLayer }.first
    }
    func until(_ label: String, _ ready: () -> Bool) {
      let deadline = Date().addingTimeInterval(10)
      while true {
        window.layoutIfNeeded()
        if ready() { return }
        if Date() > deadline {
          fatalError("waiting for \(label), \(host.testIds.values.sorted())")
        }
        RunLoop.main.run(until: Date().addingTimeInterval(0.01))
      }
    }
    func press(_ name: String) {
      guard let id = find(name), host.performAccessiblePress(id) else {
        fatalError("press \(name) refused")
      }
    }
    func check(_ index: Int) -> (SceneVideoView, AVPlayer) {
      until("clip \(index)") { clip(index) != nil }
      guard let view = clip(index), let surface = layer(view), let player = surface.player,
        surface.videoGravity == .resizeAspectFill, player.isMuted, player.rate == 0,
        view.accessibilityLabel() == "Clip \(index)",
        view.accessibilityIdentifier() == "clip-\(index)"
      else { fatalError("missing player or stale clip \(index)") }
      until("ready \(index)") { player.currentItem?.status == .readyToPlay }
      prepareMacVideoSnapshot(view)
      guard let still = view.layer?.sublayers?.first?.contents,
        CFGetTypeID(still as CFTypeRef) == CGImage.typeID
      else {
        fatalError("bundled clip did not decode")
      }
      return (view, player)
    }
    let (first, original) = check(0)
    let rows = find("rows")!
    press("toggle")
    until("play") { original.rate > 0 }
    press("toggle")
    until("pause") { original.rate == 0 }
    guard layer(first)?.player === original else { fatalError("pause rebuilt the player") }
    press("toggle")
    until("resume") { original.rate > 0 }
    guard scriptAppScroll(host, rows, 2400), scriptAppScrollSettle(host, rows) else {
      fatalError("scroll refused")
    }
    let (second, next) = check(30)
    guard find("clip-0") == nil, original.currentItem == nil, original.rate == 0, next !== original
    else { fatalError("departing row kept its player") }
    press("mount")
    until("list removed") { find("rows") == nil }
    guard next.currentItem == nil, layer(second)?.player == nil else {
      fatalError("removed list kept its player")
    }
    press("mount")
    until("remounted clip") { clip(0) != nil || clip(30) != nil }
    let (last, closing) = check(clip(0) == nil ? 30 : 0)
    host.teardownForTermination()
    guard closing.currentItem == nil, layer(last)?.player == nil else {
      fatalError("retired session kept its player")
    }
    print("Checked list video, decoding, play, pause, scrolling, removal and shutdown")
  }
}
