import Dispatch
import Foundation
import ObjectiveC

private final class IbexCarrierAssocKey {
  static let token = IbexCarrierAssocKey()
}

/// Session-owned off-main-thread host for the opt-in `ibex3` app carrier (`LLP 1208` S1, E8, P12).
public final class IbexCarrierHost: @unchecked Sendable {
  private static let bundledQueue = DispatchQueue(label: "Exact IbexCarrier.bundled")
  private static let activeLock = NSLock()
  private static weak var activeCarrier: IbexCarrierHost?

  private let queue: DispatchQueue
  private var raw: UnsafeMutableRawPointer?

  private static func assocKey() -> UnsafeRawPointer {
    UnsafeRawPointer(Unmanaged.passUnretained(IbexCarrierAssocKey.token).toOpaque())
  }

  public static func attached(to owner: AnyObject) -> IbexCarrierHost? {
    objc_getAssociatedObject(owner, assocKey()) as? IbexCarrierHost
  }

  public static func attach(_ carrier: IbexCarrierHost?, to owner: AnyObject) {
    if let existing = attached(to: owner), existing !== carrier { existing.retire() }
    objc_setAssociatedObject(owner, assocKey(), carrier, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
    activeLock.withLock { activeCarrier = carrier }
  }

  public static func detach(from owner: AnyObject) {
    guard let host = attached(to: owner) else { return }
    activeLock.withLock {
      if activeCarrier === host { activeCarrier = nil }
    }
    host.retire()
    objc_setAssociatedObject(owner, assocKey(), nil, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
  }

  private let lifetime = NSLock()
  private var retired = false

  private func retire() {
    lifetime.withLock { retired = true }
    queue.async { [self] in releaseHandle() }
  }

  @MainActor
  func pumpAttached(
    _ current: @escaping @MainActor () -> UnsafeMutableRawPointer?,
    publish: @escaping @MainActor () -> Void
  ) -> Bool {
    #if BUNDLED_SERVICES
      guard let session = current() else { return false }
      var jobs: [UInt] = []
      withUnsafeMutablePointer(to: &jobs) { buffer in
        exact_ibex_drain(session, buffer) { context, job in
          context!.assumingMemoryBound(to: [UInt].self).pointee.append(UInt(bitPattern: job!))
        }
      }
      let original = UInt(bitPattern: session)
      for job in jobs {
        queue.async { [self] in
          guard let raw, !lifetime.withLock({ retired }) else {
            exact_ibex_finish(UnsafeMutableRawPointer(bitPattern: job), nil)
            return
          }
          exact_ibex_run(UnsafeMutableRawPointer(bitPattern: job), raw)
          DispatchQueue.main.async { [self] in
            let owner = current()
            let live =
              owner.map { UInt(bitPattern: $0) == original } == true
              && !lifetime.withLock { retired }
            exact_ibex_finish(UnsafeMutableRawPointer(bitPattern: job), live ? owner : nil)
            if live { publish() }
          }
        }
      }
      return false
    #else
      return pumpSession(current())
    #endif
  }

  public func pumpSession(_ session: UnsafeMutableRawPointer?) -> Bool {
    guard let session else { return false }
    return queue.sync {
      guard let handle = raw else { return false }
      return exact_ibex_carrier_pump_session(session, handle)
    }
  }

  public init(plan: Data, ibc: Data, serialQueue: DispatchQueue? = nil) {
    queue = serialQueue ?? DispatchQueue(label: "Exact IbexCarrier")
    raw = plan.withUnsafeBytes { p in
      ibc.withUnsafeBytes { b in
        exact_ibex_carrier_create(
          p.bindMemory(to: UInt8.self).baseAddress,
          p.count,
          b.bindMemory(to: UInt8.self).baseAddress,
          b.count
        )
      }
    }
  }

  public static func loadBundled(plan: Data) -> IbexCarrierHost? {
    guard let url = Bundle.main.url(forResource: "app", withExtension: "ibc"),
      let ibc = try? Data(contentsOf: url)
    else { return nil }
    let carrier = IbexCarrierHost(plan: plan, ibc: ibc, serialQueue: bundledQueue)
    #if BUNDLED_SERVICES || BUNDLED_SECRETS
      if hasBundledService {
        guard let handle = carrier.raw,
          exact_ibex_carrier_bind_service(
            handle,
            { op, opCount, input, count, context, respond in
              guard let op, let input, let respond
              else { return false }
              let name = String(
                decoding: UnsafeBufferPointer(start: op, count: opCount), as: UTF8.self)
              let bytes: Data
              let accepted: Bool
              do {
                bytes = try bundledRequest(name, Data(bytes: input, count: count))
                accepted = true
              } catch {
                bytes = Data(error.localizedDescription.utf8)
                accepted = false
              }
              bytes.withUnsafeBytes {
                respond(context, $0.bindMemory(to: UInt8.self).baseAddress, bytes.count)
              }
              return accepted
            })
        else {
          carrier.close()
          return nil
        }
      }
    #endif
    return carrier
  }

  /// Replaces the underlying native carrier handle with a freshly verified `(plan, ibc)` pair
  /// (e.g. after a delivery generation rollback), closing the previous handle first.
  public func reload(plan: Data, ibc: Data) {
    queue.sync {
      if let handle = raw {
        raw = nil
        exact_ibex_carrier_free(handle)
      }
      raw = plan.withUnsafeBytes { p in
        ibc.withUnsafeBytes { b in
          exact_ibex_carrier_create(
            p.bindMemory(to: UInt8.self).baseAddress,
            p.count,
            b.bindMemory(to: UInt8.self).baseAddress,
            b.count
          )
        }
      }
    }
  }

  public func callSync(_ source: String, args: Data) throws -> Data {
    try queue.sync { try invoke(source, args: args) }
  }

  public func call(
    _ source: String,
    args: Data,
    completion: @escaping @Sendable (Result<Data, Error>) -> Void
  ) {
    queue.async { [self] in
      let outcome = Result { try invoke(source, args: args) }
      DispatchQueue.main.async { completion(outcome) }
    }
  }

  /// Invoke one bundled source export outside a screen turn (for example from a `BGAppRefreshTask`).
  /// Reuses the live session carrier when the app is resident, or runs a short-lived bundled carrier
  /// serialized on the same queue so token rotation and storage writes never race.
  public static func callBundledSource(
    _ source: String,
    args: Data,
    completion: @escaping @Sendable (Result<Data, Error>) -> Void
  ) {
    bundledQueue.async {
      let existing = activeLock.withLock { activeCarrier }
      if let existing, !existing.lifetime.withLock({ existing.retired }), existing.raw != nil {
        let outcome = Result { try existing.invoke(source, args: args) }
        DispatchQueue.main.async { completion(outcome) }
        return
      }
      guard let planURL = Bundle.main.url(forResource: "hello", withExtension: "plan"),
        let plan = try? Data(contentsOf: planURL),
        let temporary = loadBundled(plan: plan)
      else {
        let err = NSError(
          domain: "ExactIbexCarrier", code: 4,
          userInfo: [NSLocalizedDescriptionKey: "bundled plan or bytecode unavailable"])
        DispatchQueue.main.async { completion(.failure(err)) }
        return
      }
      defer { temporary.releaseHandle() }
      let outcome = Result { try temporary.invoke(source, args: args) }
      DispatchQueue.main.async { completion(outcome) }
    }
  }

  public func close() {
    queue.sync { releaseHandle() }
  }

  private func releaseHandle() {
    guard let handle = raw else { return }
    raw = nil
    exact_ibex_carrier_free(handle)
  }

  deinit { releaseHandle() }

  private func invoke(_ source: String, args: Data) throws -> Data {
    guard let handle = raw else {
      throw NSError(
        domain: "ExactIbexCarrier", code: 1,
        userInfo: [
          NSLocalizedDescriptionKey: "ibex carrier is closed"
        ])
    }
    var outPtr: UnsafePointer<UInt8>?
    var outLen = 0
    var srcCopy = source
    let ok = srcCopy.withUTF8 { src -> Bool in
      args.withUnsafeBytes { argBuf in
        exact_ibex_carrier_call(
          handle,
          src.baseAddress,
          src.count,
          argBuf.bindMemory(to: UInt8.self).baseAddress,
          argBuf.count,
          &outPtr,
          &outLen
        )
      }
    }
    if ok {
      if let outPtr, outLen > 0 { return Data(bytes: outPtr, count: outLen) }
      return Data()
    }
    var errLen = 0
    let errPtr = exact_ibex_carrier_error(handle, &errLen)
    let msg =
      errPtr.map { String(decoding: UnsafeBufferPointer(start: $0, count: errLen), as: UTF8.self) }
      ?? "ibex carrier call failed"
    throw NSError(
      domain: "ExactIbexCarrier", code: 2,
      userInfo: [
        NSLocalizedDescriptionKey: msg
      ])
  }
}

#if BUNDLED_SERVICES || BUNDLED_SECRETS
  private var hasBundledService: Bool {
    #if BUNDLED_SECRETS
      return true
    #else
      return exactModule.bundledService != nil
    #endif
  }

  private func bundledRequest(_ name: String, _ data: Data) throws -> Data {
    #if BUNDLED_SECRETS
      if name.hasPrefix("secret.") { return try BundledSecrets.request(name, data) }
    #endif
    #if BUNDLED_SERVICES
      if let service = exactModule.bundledService { return try service(name, data) }
    #endif
    throw NSError(
      domain: "ExactIbexCarrier", code: 3,
      userInfo: [
        NSLocalizedDescriptionKey:
          "The app has no handler for this operation. Check its bundled service declarations."
      ])
  }
#endif
