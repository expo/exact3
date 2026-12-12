import Foundation
import UIKit

typealias SceneScrollBase = UIScrollView
func isSceneScrollSurface(_ view: UIView) -> Bool { view is SceneScroll }
func hasGestureBridge(_ view: UIView) -> Bool { false }

struct ExactScenePaintOrder {
  var node: UInt32 = 0
  var rank: Int32 = 0
}
struct ExactSceneClipRect {
  var x: Float = 0
  var y: Float = 0
  var width: Float = 0
  var height: Float = 0
}
struct ExactSceneSlop {
  var top: Float = 0
  var left: Float = 0
  var bottom: Float = 0
  var right: Float = 0
}
struct ExactSceneTextColour {
  var light: UInt32 = 0
  var dark: UInt32 = 0
}
struct ExactScenePaint {
  var background_light: UInt32 = 0
  var background_dark: UInt32 = 0
  var top: Float = 0
  var right: Float = 0
  var bottom: Float = 0
  var left: Float = 0
  var top_light: UInt32 = 0
  var top_dark: UInt32 = 0
  var right_light: UInt32 = 0
  var right_dark: UInt32 = 0
  var bottom_light: UInt32 = 0
  var bottom_dark: UInt32 = 0
  var left_light: UInt32 = 0
  var left_dark: UInt32 = 0
  var top_left_x: Float = 0
  var top_left_y: Float = 0
  var top_right_x: Float = 0
  var top_right_y: Float = 0
  var bottom_right_x: Float = 0
  var bottom_right_y: Float = 0
  var bottom_left_x: Float = 0
  var bottom_left_y: Float = 0
}
enum SceneTable { case paintorder, cliprect, slop, textcolour, paint }
enum SceneFlag {
  static let scrolls: UInt32 = 1 << 3
  static let pressable: UInt32 = 1 << 0
  static let editable: UInt32 = 1 << 1
}
struct ExactSceneNode {
  var node: UInt32
  var flags: UInt32
  var frame: CGRect
}
final class Snapshot {
  var nodes: [UInt32: ExactSceneNode] = [:]
  var clips: [UInt32: ExactSceneClipRect] = [:]
  var ranks: [UInt32: ExactScenePaintOrder] = [:]
  var parents: [UInt32: Int64] = [:]
  var paints: [UInt32: ExactScenePaint] = [:]
  func node(_ id: UInt32) -> ExactSceneNode? { nodes[id] }
  func row<T>(_ id: UInt32, _ table: SceneTable) -> T? {
    switch table {
    case .cliprect: return clips[id] as? T
    case .paint: return paints[id] as? T
    case .paintorder: return ranks[id] as? T
    default: return nil
    }
  }
  func parent(_ id: UInt32) -> Int64 { parents[id] ?? -1 }
  func children(_ id: UInt32) -> [UInt32] { [] }
}
final class SessionView: UIView {
  var snapshot: Snapshot? = Snapshot()
  var views: [UInt32: UIView] = [:]
  var layers: [UInt32: CALayer] = [:]
  var paintCache: [ObjectIdentifier: (ExactScenePaint, CGSize, Int)] = [:]
  var inkCache: [UInt64: UIColor] = [:]
  var paintOrderNodes = Set<UInt32>()
  func placement(_ id: UInt32) -> (UIView, CGRect)? {
    snapshot?.node(id).map { (self, $0.frame) }
  }
  func takePooledLayer() -> CALayer? { nil }
  func poolRemovedLayer(_ layer: CALayer) { layer.removeFromSuperlayer() }
  func frameLayer(_ layer: CALayer, _ rect: CGRect) { layer.frame = rect }
  func placeLayer(_ layer: CALayer, below: CALayer, in parent: CALayer) {
    parent.insertSublayer(layer, below: below)
  }
}

@main
@MainActor
struct StyleCornerClipMain {
  static func check(_ cond: Bool, _ msg: String) {
    if !cond {
      fputs("FAIL: \(msg)\n", stderr)
      exit(2)
    }
  }

  static func main() {
    let host = SessionView(frame: CGRect(x: 0, y: 0, width: 300, height: 300))
    let s = host.snapshot!

    // 1. SceneScroll with uniform border-radius=20 and full-bounds ClipRect (no border):
    //    uses native cornerRadius=20 + clipsToBounds=true (zero CAShapeLayer mask overhead).
    let scroll = SceneScroll(frame: CGRect(x: 0, y: 0, width: 120, height: 80))
    scroll.host = host
    scroll.tag = 1
    host.views[1] = scroll
    host.addSubview(scroll)
    s.nodes[1] = ExactSceneNode(node: 1, flags: 0, frame: scroll.frame)
    s.clips[1] = ExactSceneClipRect(x: 0, y: 0, width: 120, height: 80)
    var uniformPaint = ExactScenePaint()
    uniformPaint.background_light = 0x153f_6aff
    uniformPaint.background_dark = 0x153f_6aff
    uniformPaint.top_left_x = 20
    uniformPaint.top_left_y = 20
    uniformPaint.top_right_x = 20
    uniformPaint.top_right_y = 20
    uniformPaint.bottom_right_x = 20
    uniformPaint.bottom_right_y = 20
    uniformPaint.bottom_left_x = 20
    uniformPaint.bottom_left_y = 20
    s.paints[1] = uniformPaint
    host.style(1)

    check(scroll.clipsToBounds == true, "rounded SceneScroll must have clipsToBounds=true")
    check(
      scroll.layer.cornerRadius == 20,
      "uniform rounded SceneScroll must apply cornerRadius=20; got \(scroll.layer.cornerRadius)"
    )
    check(
      scroll.layer.mask == nil,
      "uniform rounded SceneScroll should use native cornerRadius without CAShapeLayer mask")

    // Removing paint clears cornerRadius back to 0 cleanly!
    s.paints[1] = nil
    host.style(1)
    check(
      scroll.layer.cornerRadius == 0,
      "removing paint must clear SceneScroll cornerRadius; got \(scroll.layer.cornerRadius)")

    // 2. SceneScroll with unequal per-corner radii (elliptical 24x12 + 0 on other corners):
    //    applies rounded CAShapeLayer mask whose path excludes the clipped outer corner (1, 1)!
    var elliptical = ExactScenePaint()
    elliptical.background_light = 0x153f_6aff
    elliptical.background_dark = 0x153f_6aff
    elliptical.top_left_x = 24
    elliptical.top_left_y = 16
    s.paints[1] = elliptical
    host.style(1)
    guard let scrollMask = scroll.layer.mask as? CAShapeLayer, let scrollPath = scrollMask.path
    else {
      check(false, "elliptical rounded SceneScroll must install a CAShapeLayer clip mask")
      return
    }
    check(
      !scrollPath.contains(CGPoint(x: 1, y: 1)),
      "elliptical rounded SceneScroll mask must exclude top-left outer corner (1,1)"
    )
    check(
      scrollPath.contains(CGPoint(x: 60, y: 40)),
      "elliptical rounded SceneScroll mask must include interior center (60,40)"
    )
    check(
      scrollPath.boundingBoxOfPath == CGRect(x: 0, y: 0, width: 120, height: 80),
      "rounded mask boundingBoxOfPath must still match ClipRect for SceneChecks; got \(scrollPath.boundingBoxOfPath)"
    )

    // 3. SceneBox with ClipRect and border-radius=20:
    //    applies rounded CAShapeLayer mask excluding outer corner (1, 1) and rejecting hitTest at corner!
    let box = SceneBox(frame: CGRect(x: 0, y: 100, width: 120, height: 80))
    box.host = host
    box.tag = 2
    host.views[2] = box
    host.addSubview(box)
    let childBtn = SceneControl(frame: CGRect(x: 0, y: 0, width: 120, height: 80))
    childBtn.tag = 3
    box.addSubview(childBtn)
    s.nodes[2] = ExactSceneNode(node: 2, flags: 0, frame: box.frame)
    s.clips[2] = ExactSceneClipRect(x: 0, y: 0, width: 120, height: 80)
    s.paints[2] = uniformPaint
    host.style(2)

    guard let boxMask = box.layer.mask as? CAShapeLayer, let boxPath = boxMask.path else {
      check(false, "rounded clipped SceneBox must install a CAShapeLayer clip mask")
      return
    }
    check(
      !boxPath.contains(CGPoint(x: 1, y: 1)),
      "rounded SceneBox clip mask must exclude clipped corner (1,1)"
    )
    check(
      boxPath.contains(CGPoint(x: 60, y: 40)),
      "rounded SceneBox clip mask must include interior (60,40)"
    )
    check(
      box.hitTest(CGPoint(x: 1, y: 1), with: nil) == nil,
      "hitTest inside clipped rounded corner of SceneBox must return nil"
    )
    check(
      box.hitTest(CGPoint(x: 60, y: 40), with: nil) === childBtn,
      "hitTest inside rounded SceneBox interior must hit child control"
    )

    // 4. Plain SceneScroll with ClipRect and NO border-radius keeps zero masks & zero cornerRadius!
    let plainScroll = SceneScroll(frame: CGRect(x: 150, y: 0, width: 100, height: 48))
    plainScroll.host = host
    plainScroll.tag = 4
    host.views[4] = plainScroll
    host.addSubview(plainScroll)
    s.nodes[4] = ExactSceneNode(node: 4, flags: SceneFlag.scrolls, frame: plainScroll.frame)
    s.clips[4] = ExactSceneClipRect(x: 0, y: 0, width: 100, height: 48)
    host.style(4)
    check(
      plainScroll.clipsToBounds && plainScroll.layer.mask == nil
        && plainScroll.layer.cornerRadius == 0,
      "unrounded SceneScroll must pay zero masks and zero cornerRadius"
    )

    // A scroll child must remain below UIKit's edge effects even with a positive paint rank
    let child = SceneBox(frame: plainScroll.bounds)
    plainScroll.addSubview(child)
    host.views[5] = child
    s.nodes[5] = ExactSceneNode(node: 5, flags: 0, frame: child.frame)
    s.parents[5] = 4
    s.ranks[5] = ExactScenePaintOrder(node: 5, rank: 1)
    host.paintOrderNodes.insert(5)
    host.style(5)
    check(child.layer.zPosition == 0, "ranked content obscures the system scroll edge")
    check(
      host.paintOrdered([5, 6, 7]) == [6, 7, 5], "scroll children lost their stable paint order")

    print("STYLE_ROUNDED_CORNER_CLIP_PASSED")
    exit(0)
  }
}
