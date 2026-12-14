@main struct PanProbe {
  @MainActor static func main() {
    var moves: [CGPoint] = []
    var releases: [CGPoint] = []
    var cancellations = 0
    let gate = LayoutPan { sample in
      switch sample {
      case .move(let point): moves.append(point)
      case .release(let point): releases.append(point)
      case .cancel: cancellations += 1
      }
    }
    gate.policy = 3 | 4 | 8
    let scroll = UIScrollView()
    precondition(gate.canPrevent(scroll.panGestureRecognizer))
    precondition(gate.accepts(CGPoint(x: -20, y: 8)))
    precondition(!gate.accepts(CGPoint(x: 4, y: -9)))
    gate.policy = 2 | 4 | 8
    precondition(!gate.accepts(CGPoint(x: -20, y: 8)))
    precondition(gate.accepts(CGPoint(x: 4, y: -9)))
    func sample(_ state: UIGestureRecognizer.State, _ x: CGFloat, _ y: CGFloat) {
      gate.track(state, translation: CGPoint(x: x, y: y), velocity: CGPoint(x: -612, y: 2))
    }
    sample(.failed, 0, 0)
    precondition(releases.isEmpty)
    let handle = UIView()
    handle.addGestureRecognizer(gate)
    gate.touchDown(CGPoint(x: 84, y: 155), on: handle)
    sample(.began, 86, 170)
    sample(.changed, 88, 173)
    sample(.ended, 87, 177)
    gate.reset()
    precondition(moves == [CGPoint(x: 2, y: 15), CGPoint(x: 2, y: 3), CGPoint(x: -1, y: 4)])
    precondition(releases == [CGPoint(x: -612, y: 2)])
    sample(.began, 0, 0)
    sample(.changed, 0, -17)
    sample(.cancelled, 0, -100)
    sample(.ended, 0, -100)
    precondition(moves.count == 4 && moves.last == CGPoint(x: 0, y: -17))
    precondition(releases.count == 2 && releases.last == .zero)
    gate.reset()
    gate.touchDown(CGPoint(x: -4.25, y: 83), on: handle)
    sample(.began, 1.5, 80)
    sample(.failed, 1.5, 78)
    sample(.cancelled, 1.5, 77)
    precondition(moves.last == CGPoint(x: 5.75, y: -3))
    precondition(releases == [CGPoint(x: -612, y: 2), .zero, .zero])
    gate.reset()
    gate.policy = 4 | 8 | 16
    sample(.failed, 0, 0)
    precondition(cancellations == 0)
    sample(.began, 0, 0)
    sample(.cancelled, 0, 30)
    sample(.ended, 0, 30)
    precondition(cancellations == 1 && releases.count == 3 && moves.count == 5)
    gate.reset()
    let childHandle = UIView()
    handle.addSubview(childHandle)
    let child = LayoutPan { _ in }
    childHandle.addGestureRecognizer(child)
    precondition(gate.gestureRecognizer(gate, shouldRequireFailureOf: child))
    precondition(!child.gestureRecognizer(child, shouldRequireFailureOf: gate))
    precondition(!gate.gestureRecognizer(gate, shouldRecognizeSimultaneouslyWith: child))
    gate.policy = 4
    gate.reset()
    let outer = UIScrollView(frame: CGRect(x: 0, y: 0, width: 100, height: 100))
    let inner = UIScrollView(frame: outer.bounds)
    let row = UIView(frame: inner.bounds)
    handle.addSubview(outer)
    outer.addSubview(inner)
    inner.addSubview(row)
    for list in [outer, inner] {
      list.contentSize = CGSize(width: 100, height: 240)
      list.contentInset.top = 12
      list.contentOffset.y = -12
    }
    let down = CGPoint(x: 1, y: 20)
    gate.touchDown(.zero, on: row)
    precondition(gate.accepts(down))
    precondition(!gate.accepts(CGPoint(x: 0, y: -20)), "the list owns an upward drag at its top")
    outer.contentOffset.y = 0
    precondition(!gate.accepts(down), "the outer list still has content above the row")
    outer.isScrollEnabled = false
    precondition(gate.accepts(down))
    inner.contentOffset.y = 3
    precondition(!gate.accepts(down), "the inner list owns a downward drag below its inset")
    let sideways = CGPoint(x: 30, y: 2)
    precondition(gate.accepts(sideways))
    inner.contentSize.width = 240
    precondition(!gate.accepts(sideways), "the horizontal scroller owns a sideways drag")
    row.removeFromSuperview()
    precondition(!gate.accepts(down))
    gate.reset()
    gate.touchDown(.zero, on: handle)
    sample(.began, 2, 0)
    sample(.ended, 2, 0)
    precondition(moves.count == 6 && releases.count == 3)
    sample(.began, 0, 0)
    gate.retire()
    sample(.ended, 4, 3)
    precondition(moves.count == 6 && releases.count == 3)
    print("incremental pan passed")
  }
}
