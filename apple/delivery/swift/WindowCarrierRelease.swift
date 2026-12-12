private final class WindowRelease {
  let plan: Data
  private let lock = NSLock()
  private var bytecode: Data?
  private let carriers = NSHashTable<IbexCarrierHost>.weakObjects()

  init?(_ delegate: AppDelegate) {
    guard let pair = DeliveryHost.loadPlanAndAsset(attachedTo: delegate, assetName: "app.ibc")
    else { return nil }
    plan = pair.plan
    bytecode = pair.asset
    // Rollback can run off main. It must retire the old bytecode before returning.
    guard let host = DeliveryHost.attached(to: delegate) else { return nil }
    host.onDemoted = { [weak self, weak host] _ in
      guard let self else { return }
      self.lock.withLock {
        let files = try? host?.openAssets(["hello.plan", "app.ibc"])
        // A different plan needs a new ExactApp before it can run its bytecode.
        self.bytecode = files?["hello.plan"] == self.plan ? files?["app.ibc"] : nil
        for carrier in self.carriers.allObjects {
          if let bytecode = self.bytecode {
            carrier.reload(plan: self.plan, ibc: bytecode)
          } else {
            carrier.close()
          }
        }
      }
    }
  }

  func makeCarrier() -> IbexCarrierHost? {
    lock.withLock {
      guard let bytecode else { return nil }
      let carrier = IbexCarrierHost(plan: plan, ibc: bytecode)
      carriers.add(carrier)
      return carrier
    }
  }
}

extension WindowDelivery {
  func makeCarrier() -> IbexCarrierHost? {
    if let release { return release.makeCarrier() }
    return (try? loadBundledPlan()).flatMap { IbexCarrierHost.loadBundled(plan: $0) }
  }
}
