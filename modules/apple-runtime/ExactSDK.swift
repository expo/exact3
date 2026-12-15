import ExactModules
import Foundation
import ObjectiveC

#if os(macOS)
  import AppKit
  public typealias ExactPresenter = NSWindow
#else
  import UIKit
  public typealias ExactPresenter = UIViewController
#endif

/// A dedicated result channel. The first valid result wins. The SDK never has
/// to infer a destination from whichever screen is currently visible.
@MainActor
public final class ExactSDKReply<Value: Sendable> {
  private var finish: ((Result<Value, Error>) -> Bool)?

  fileprivate init(_ finish: @escaping (Result<Value, Error>) -> Bool) {
    self.finish = finish
  }

  @discardableResult
  public func send(_ value: Value) -> Bool { consume(.success(value)) }

  @discardableResult
  public func fail(_ error: Error) -> Bool { consume(.failure(error)) }

  private func consume(_ result: Result<Value, Error>) -> Bool {
    let action = finish
    finish = nil
    return action?(result) ?? false
  }
}

/// The host creates a coordinator for one session. No callback or reservation
/// lives in static storage.
@MainActor
public final class ExactSDKHost {
  private struct Request {
    let call: CallContext
    let live: () -> Bool
    var module: ObjectIdentifier?
    var grants: Set<String> = []
  }

  @MainActor private final class Slot {
    let ticket: UInt64
    var retire: (() -> Void)?
    var stop: (() -> Void)?
    var cancelled = false
    init(_ ticket: UInt64) { self.ticket = ticket }
  }

  private static let presenterKey = NSObject()
  private weak var anchor: ExactNativeView?

  // Multiple sessions can share a window. Reserve the presenting surface
  // even before the SDK has installed its sheet or child controller.
  fileprivate func reserveWindow() throws -> () -> Void {
    let key = UnsafeRawPointer(Unmanaged.passUnretained(Self.presenterKey).toOpaque())
    guard let window = anchor?.window, objc_getAssociatedObject(window, key) == nil else {
      throw ModuleCallError.busy(resource: "presentation")
    }
    let reservation = NSObject()
    objc_setAssociatedObject(window, key, reservation, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
    return { [weak window] in
      guard let window, objc_getAssociatedObject(window, key) as? NSObject === reservation else {
        return
      }
      objc_setAssociatedObject(window, key, nil, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
    }
  }
  private var requests: [UInt64: Request] = [:]
  private var slots: [String: Slot] = [:]
  private var closed = false

  public init(anchor: ExactNativeView) { self.anchor = anchor }

  public func begin(_ call: CallContext, live: @escaping () -> Bool) {
    guard !closed, requests[call.requestId] == nil else { return }
    requests[call.requestId] = Request(call: call, live: live)
  }

  public func bind(_ module: ExactModuleContext, _ call: CallContext, grants: Set<String>) {
    guard var request = requests[call.requestId], request.call == call, request.module == nil else {
      return
    }
    request.module = ObjectIdentifier(module)
    request.grants = grants
    requests[call.requestId] = request
    module.services = self
  }

  public func retire(_ ticket: UInt64) {
    requests.removeValue(forKey: ticket)
    for (key, slot) in slots where slot.ticket == ticket { cancel(key, slot) }
  }

  public func close() {
    closed = true
    for ticket in Array(requests.keys) { retire(ticket) }
    anchor = nil
  }

  private func cancel(_ key: String, _ slot: Slot) {
    guard slots[key] === slot else { return }
    slots.removeValue(forKey: key)
    slot.cancelled = true
    slot.retire?()
    slot.stop?()
  }

  fileprivate func require(_ call: CallContext, module: ExactModuleContext, grant: String? = nil)
    throws
  {
    guard !closed, let request = requests[call.requestId], request.call == call,
      request.module == ObjectIdentifier(module), request.live(), !Task.isCancelled
    else { throw ModuleCallError.cancelled(requestId: call.requestId) }
    if let grant, !request.grants.contains(grant) {
      throw ModuleCallError.grantDenied(capability: grant)
    }
  }

  fileprivate func presenter(_ call: CallContext) throws -> ExactPresenter {
    guard call.userActivation, call.foreground, let window = anchor?.window else {
      throw ModuleCallError.declaredRefusal(
        reason: "Presentation needs a live foreground user action")
    }
    #if os(macOS)
      guard window.isVisible, NSApp.isActive, window.attachedSheet == nil else {
        throw ModuleCallError.busy(resource: "presentation")
      }
      return window
    #else
      guard window.windowScene?.activationState == .foregroundActive,
        let root = window.rootViewController, root.presentedViewController == nil
      else {
        throw ModuleCallError.busy(resource: "presentation")
      }
      return root
    #endif
  }

  fileprivate func run<Value: Sendable>(
    _ call: CallContext, module: ExactModuleContext, key: String,
    start: @MainActor (ExactSDKReply<Value>) throws -> () -> Void
  ) async throws -> Value {
    try require(call, module: module)
    guard slots[key] == nil else { throw ModuleCallError.busy(resource: key) }
    let slot = Slot(call.requestId)
    slots[key] = slot
    let result: Result<Value, Error> = await withTaskCancellationHandler {
      await withCheckedContinuation { continuation in
        slot.retire = {
          continuation.resume(
            returning: .failure(ModuleCallError.cancelled(requestId: call.requestId)))
        }
        let reply = ExactSDKReply<Value> { [weak self, weak slot] result in
          guard let self, let slot, self.slots[key] === slot else { return false }
          guard let request = self.requests[call.requestId], request.live() else {
            self.cancel(key, slot)
            return false
          }
          self.slots.removeValue(forKey: key)
          continuation.resume(returning: result)
          return true
        }
        do {
          let stop = try start(reply)
          if slot.cancelled { stop() } else { slot.stop = stop }
        } catch {
          reply.fail(error)
        }
      }
    } onCancel: { [weak self, weak slot] in
      Task { @MainActor in
        if let slot { self?.cancel(key, slot) }
      }
    }
    try require(call, module: module)
    return try result.get()
  }
}

extension ExactModuleContext {
  func sdk(_ call: CallContext, grant: String? = nil) throws -> ExactSDKHost {
    guard let host = services as? ExactSDKHost else {
      throw ModuleCallError.cancelled(requestId: call.requestId)
    }
    try host.require(call, module: self, grant: grant)
    return host
  }

  /// Reserve a session facility until its correlated callback finishes. Return
  /// a cancellation action that unregisters the callback from the SDK.
  public func withSDKResult<Value: Sendable>(
    _ call: CallContext, facility: String,
    start: @MainActor (ExactSDKReply<Value>) throws -> () -> Void
  ) async throws -> Value {
    try await sdk(call).run(call, module: self, key: "sdk." + facility, start: start)
  }

  /// Present from the originating foreground scene only. The returned action
  /// dismisses the SDK screen when the engine revokes the request.
  public func present<Value: Sendable>(
    _ call: CallContext,
    start: @MainActor (ExactPresenter, ExactSDKReply<Value>) throws -> () -> Void
  ) async throws -> Value {
    let host = try sdk(call)
    let presenter = try host.presenter(call)
    let release = try host.reserveWindow()
    defer { release() }
    return try await host.run(call, module: self, key: "presentation") { reply in
      try start(presenter, reply)
    }
  }
}
