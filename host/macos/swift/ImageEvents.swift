typealias MacImageResults = ImageLoadHost

extension SessionView {
  fileprivate var imageResultsReady: Bool { !retired }

  fileprivate func currentImageSource(_ scene: Snapshot, _ id: UInt32) -> String {
    macImagePath(scene, id)
  }

  fileprivate func postImageResult(_ scene: Snapshot, _ id: UInt32, _ event: SceneNativeEvent)
    -> Bool
  {
    guard !retired, let session, let node = scene.node(id) else { return false }
    let target = ExactSceneTarget(
      revision: scene.header.revision, node: id, generation: node.generation)
    guard postAppNativeEvent(session, target, event.rawValue, "", scene) else { return false }
    take()
    return true
  }
}

extension ImageLoadHost {
  static func begin(_ host: SessionView) {
    ensure(on: host).phase = .applying
  }

  static func pending(_ host: SessionView) -> Bool {
    attached(to: host)?.pending.isEmpty == false
  }

  static func finish(_ host: SessionView, _ accepted: Bool) {
    guard let queue = attached(to: host) else { return }
    queue.phase = accepted ? .accepted : .refused
    guard accepted else {
      queue.pending.removeAll()
      return
    }
    queue.schedule(host)
  }
}
