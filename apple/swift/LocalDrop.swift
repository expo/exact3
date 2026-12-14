import Foundation

extension LocalLinkTransfer {
  // Bind only the synchronous native hit test. A plain receiver still passes
  // ordinary taps and clicks through to views below it.
  static let hitOwner = TaskLocal<ObjectIdentifier?>(wrappedValue: nil)

  static func takesHit(_ host: SessionView, _ id: UInt32) -> Bool {
    hitOwner.get() == ObjectIdentifier(host)
      && host.snapshot?.row(id, .droptarget) as ExactSceneDropTarget? != nil
  }

  // A preview reads only the app-local item. The engine checks the live exclusion
  // list again when it consumes the drop, even if the scene has not caught up.
  func accepted(by id: UInt32, in scene: Snapshot) -> Bool {
    guard let row: ExactSceneDropTarget = scene.row(id, .droptarget),
      let node = scene.node(id), node.flags & SceneFlag.disabled == 0, !scene.inert(id)
    else { return false }
    let effect: ExactSceneEffect? = scene.row(id, .effect)
    guard effect?.interactive != 0 else { return false }
    var count = 0
    guard
      let start = exact_snapshot_side_text(
        scene.raw, SceneTable.droptarget.rawValue, UInt64(id), &count)
    else { return false }
    let bytes = UnsafeBufferPointer(start: start, count: count)
    let end = Int(row.type_end)
    guard end <= count, type.utf8.elementsEqual(bytes[..<end]) else { return false }
    if end == count { return true }
    let allowed = CharacterSet(
      charactersIn: "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_.!~*'()")
    guard let encoded = data.addingPercentEncoding(withAllowedCharacters: allowed) else {
      return false
    }
    var begin = end
    for i in end..<count where bytes[i] == 10 {
      if bytes[begin..<i].elementsEqual(encoded.utf8) { return false }
      begin = i + 1
    }
    return begin == count
  }

  func dropValue(client: CGPoint, offset: CGPoint) -> String {
    "\(type)\n\(client.x)\n\(client.y)\n\(offset.x)\n\(offset.y)\n\(data)"
  }
}
