import Foundation

final class AppDelegate: NSObject {
  var selected: Data?
  var launches = 0
  var closes = 0
  var firstPixels = 0
}

struct UIApplication {
  static let current = TaskLocal<AppDelegate?>(wrappedValue: nil)
  static let shared = Self()
  var delegate: AnyObject? { Self.current.get() }
}

@MainActor final class ScreenController {}
final class SessionView: NSObject {
  func syncWindowAuthFence() {}
}

final class DeliveryHost {
  static func launchBundled() -> DeliveryHost? {
    UIApplication.current.get()!.launches += 1
    return DeliveryHost()
  }

  static func attached(to owner: AnyObject) -> DeliveryHost? {
    objc_getAssociatedObject(owner, unsafeBitCast(Self.self, to: UnsafeRawPointer.self))
      as? DeliveryHost
  }

  static func attach(_ host: DeliveryHost?, to owner: AnyObject) {
    objc_setAssociatedObject(
      owner, unsafeBitCast(Self.self, to: UnsafeRawPointer.self), host,
      .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
  }

  static func detach(from owner: AnyObject) {
    if attached(to: owner) != nil { UIApplication.current.get()!.closes += 1 }
    attach(nil, to: owner)
  }

  static func loadPlan(attachedTo owner: AnyObject) -> Data? {
    guard attached(to: owner) != nil else { return nil }
    let selected = UIApplication.current.get()!.selected
    if selected == nil { detach(from: owner) }
    return selected
  }

  func notifyFirstPixelAndScheduleHealth() { UIApplication.current.get()!.firstPixels += 1 }

  #if CARRIER
    var onDemoted: ((Data) -> Void)?
    var recovered = ["hello.plan": Data([7]), "app.ibc": Data([2])]
    func openAssets(_ names: [String]) throws -> [String: Data] { recovered }
    static func loadPlanAndAsset(attachedTo owner: AnyObject, assetName: String)
      -> (plan: Data, asset: Data)?
    {
      precondition(assetName == "app.ibc")
      return loadPlan(attachedTo: owner).map { ($0, Data([1])) }
    }
  #endif
}

#if CARRIER
  final class IbexCarrierHost {
    var bytecode: Data?
    init(plan: Data, ibc: Data) { reload(plan: plan, ibc: ibc) }
    func reload(plan: Data, ibc: Data) {
      precondition(plan == Data([7]))
      bytecode = ibc
    }
    func close() { bytecode = nil }
    static func loadBundled(plan: Data) -> IbexCarrierHost? { nil }
  }
#endif

func loadBundledPlan() throws -> Data { Data([8]) }

@main @MainActor
private struct Routed {
  static func main() {
    for update in [Data([7]), nil] {
      let delegate = AppDelegate()
      delegate.selected = update
      UIApplication.current.withValue(delegate) {
        var app: UnsafeMutableRawPointer?
        if update != nil {
          precondition(prepareScreenDeliveryPlan(ScreenController()) == update)
          delegate.selected = Data([9])
        }
        let first = ensureSharedExactApp(delegate, &app)
        precondition(Int(bitPattern: first) == (update == nil ? 8 : 7), "wrong launch cue")
        let a = SessionView()
        let b = SessionView()
        prepareDeliveryHost(a)
        closeDeliveryHost(a)
        precondition(DeliveryHost.attached(to: a) == nil)
        precondition(ensureSharedExactApp(delegate, &app) == first)
        prepareDeliveryHost(b)
        precondition(loadDeliveryPlan(b) == update)
        markDeliveryFirstPixel(b)
        precondition(delegate.firstPixels == (update == nil ? 0 : 1))
        checkCarriers(delegate)
        closeDeliveryHost(b)
        precondition(delegate.closes == (update == nil ? 1 : 0))
        precondition(delegate.launches == 1)
        destroySharedExactApp(delegate, &app)
        precondition(app == nil && delegate.closes == 1)
      }
    }
  }

  static func checkCarriers(_ delegate: AppDelegate) {
    #if CARRIER
      guard let host = DeliveryHost.attached(to: delegate) else { return }
      var windows = [ScreenController(), ScreenController()].compactMap {
        $0.prepareIbexCarrier() as? IbexCarrierHost
      }
      precondition(windows.count == 2 && windows[0] !== windows[1])
      precondition(windows.allSatisfy { $0.bytecode == Data([1]) })
      for expected in [Data([2]), nil] {
        host.onDemoted?(Data())
        precondition(windows.allSatisfy { $0.bytecode == expected }, "stale window after rollback")
        let next = ScreenController().prepareIbexCarrier() as? IbexCarrierHost
        precondition(next?.bytecode == expected, "new window used a demoted release")
        if let next { windows.append(next) }
        host.recovered["hello.plan"] = Data([9])
      }
      precondition(ScreenController().prepareIbexCarrier() == nil)
    #else
      precondition(ScreenController().prepareIbexCarrier() == nil)
    #endif
  }
}
