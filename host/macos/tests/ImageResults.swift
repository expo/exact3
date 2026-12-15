enum SceneNativeEvent: UInt32 { case load, imageerror }
enum SceneTable { case imagesource }

final class Snapshot {
  let header = ExactSceneHeader()
  var path = "café"
  var image = ExactSceneImageSource()
  var mounted = ExactSceneNode()

  func node(_ id: UInt32) -> ExactSceneNode? { mounted }
  func row(_ id: UInt32, _ table: SceneTable) -> ExactSceneImageSource? { image }
}

@MainActor final class SessionView: NSView {
  let retired = false
  let snapshot: Snapshot? = Snapshot()
  var session: UnsafeMutableRawPointer? { Unmanaged.passUnretained(self).toOpaque() }
  var views: [UInt32: NSView] = [1: NSView()]
  var deliveries = 0
  func take() { deliveries += 1 }
}

func macImagePath(_ scene: Snapshot, _ id: UInt32) -> String { scene.path }
func postAppNativeEvent(
  _ session: UnsafeMutableRawPointer, _ target: ExactSceneTarget, _ kind: UInt32,
  _ value: String, _ scene: Snapshot
) -> Bool { true }

MainActor.assumeIsolated {
  let host = SessionView()
  let scene = host.snapshot!
  @MainActor func complete() {
    MacImageResults.notify(
      host, id: 1, generation: scene.mounted.generation, kind: scene.image.kind,
      source: scene.path, view: host.views[1], event: .load)
  }
  @MainActor func drain() {
    var drained = false
    DispatchQueue.main.async { drained = true }
    let deadline = Date().addingTimeInterval(2)
    while !drained && Date() < deadline {
      _ = RunLoop.main.run(mode: .default, before: deadline)
    }
    precondition(drained)
  }
  MacImageResults.begin(host)
  complete()
  drain()
  precondition(host.deliveries == 0)
  MacImageResults.finish(host, false)
  complete()
  drain()
  precondition(host.deliveries == 0 && !MacImageResults.pending(host), "refused image delivered")
  MacImageResults.begin(host)
  complete()
  MacImageResults.finish(host, true)
  scene.path = "cafe\u{301}"
  drain()
  precondition(host.deliveries == 0, "source bytes changed")
  complete()
  drain()
  precondition(host.deliveries == 1)
  complete()
  drain()
  precondition(host.deliveries == 1, "duplicate delivery")
}
