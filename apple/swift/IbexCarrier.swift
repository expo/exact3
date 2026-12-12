import Dispatch
import Foundation
import ObjectiveC

private final class IbexCarrierAssocKey {
  static let token = IbexCarrierAssocKey()
}

/// Session-owned off-main-thread host for the opt-in `ibex3` app carrier (`LLP 1208` S1, E8, P12).
public final class IbexCarrierHost: @unchecked Sendable {
  private let queue = DispatchQueue(label: "Exact IbexCarrier")
  private var raw: UnsafeMutableRawPointer?

  private static func assocKey() -> UnsafeRawPointer {
    UnsafeRawPointer(Unmanaged.passUnretained(IbexCarrierAssocKey.token).toOpaque())
  }

  public static func attached(to owner: AnyObject) -> IbexCarrierHost? {
    objc_getAssociatedObject(owner, assocKey()) as? IbexCarrierHost
  }

  public static func attach(_ carrier: IbexCarrierHost?, to owner: AnyObject) {
    if let existing = attached(to: owner), existing !== carrier { existing.close() }
    objc_setAssociatedObject(owner, assocKey(), carrier, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
  }

  public static func detach(from owner: AnyObject) {
    guard let host = attached(to: owner) else { return }
    host.close()
    objc_setAssociatedObject(owner, assocKey(), nil, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
  }

  public func pumpSession(_ session: UnsafeMutableRawPointer?) -> Bool {
    guard let session else { return false }
    return queue.sync {
      guard let handle = raw else { return false }
      return exact_ibex_carrier_pump_session(session, handle)
    }
  }

  public init(plan: Data, ibc: Data) {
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
    let carrier = IbexCarrierHost(plan: plan, ibc: ibc)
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

  public func close() {
    queue.sync {
      guard let handle = raw else { return }
      raw = nil
      exact_ibex_carrier_free(handle)
    }
  }

  deinit { close() }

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
