import Foundation

import struct ExactModules.CallContext

extension ExactSDKHost: ModuleServiceLifetime {}

@MainActor func activateNativeModules(_ view: SessionView) {
  view.pumpAppModules(activated: true)
}

extension SessionView {
  @MainActor func pumpAppModules(activated: Bool = false) {
    guard let session else { return }
    exact_app_modules_take(
      session, Unmanaged.passUnretained(self).toOpaque(), activated,
      { raw, ticket, sessionID, generation, owner, gesture, name, size, bytes, length in
        guard let raw, let name, let bytes else { return }
        let target = String(decoding: UnsafeBufferPointer(start: name, count: size), as: UTF8.self)
        let arguments = Data(bytes: bytes, count: length)
        let view = Unmanaged<SessionView>.fromOpaque(raw).takeUnretainedValue()
        MainActor.assumeIsolated {
          let context = CallContext(
            sessionId: sessionID, generation: generation, owner: owner, requestId: ticket,
            origin: gesture ? .userGesture : .app, userActivation: gesture,
            foreground: view.window != nil)
          view.startNativeRequest(context, target, arguments)
        }
      },
      { raw, ticket in
        guard let raw else { return }
        let view = Unmanaged<SessionView>.fromOpaque(raw).takeUnretainedValue()
        MainActor.assumeIsolated {
          if let host = AppModuleHost.attached(to: view) {
            host.requests.removeValue(forKey: ticket)?.cancel()
            Task { @MainActor [weak host] in host?.services?.retire(ticket) }
          }
        }
      })
  }

  @MainActor private func startNativeRequest(
    _ context: CallContext, _ target: String, _ arguments: Data
  ) {
    guard let session else { return }
    let host = AppModuleHost.owned(by: self)
    let id = context.requestId
    if let (tag, command) = appModuleCommand(target) {
      var args = (try? JSONSerialization.jsonObject(with: arguments) as? [String: Any]) ?? [:]
      let identifier = args.removeValue(forKey: "target") as? String ?? ""
      host.commands.append(
        (id, host.capture(tag: tag, id: identifier, command: command, args: args)))
      return
    }
    let services = host.services as? ExactSDKHost ?? ExactSDKHost(anchor: self)
    host.services = services
    let live: () -> Bool = { [weak self, weak host] in
      guard let self, let host, self.session == session, AppModuleHost.attached(to: self) === host
      else { return false }
      return exact_app_modules_live(session, id)
    }
    services.begin(context, live: live)
    host.requests[id] = Task { @MainActor [weak self, weak host] in
      defer { services.retire(id) }
      guard let host, !Task.isCancelled else { return }
      // The engine may have retired a scheduled call before its cancellation
      // reaches this actor. Check again before starting any provider work.
      guard live() else {
        host.requests.removeValue(forKey: id)
        return
      }
      let result = try? await invokeAppModule(host, target, context, arguments) {
        [weak self] sample in
        guard let self, !Task.isCancelled, self.session == session,
          AppModuleHost.attached(to: self) === host
        else { return false }
        let accepted = sample.withUnsafeBytes { bytes in
          exact_app_modules_publish(
            session, id, bytes.bindMemory(to: UInt8.self).baseAddress, bytes.count)
        }
        if accepted { self.take() }
        return accepted
      }
      guard !Task.isCancelled, let self, self.session == session,
        AppModuleHost.attached(to: self) === host,
        host.requests.removeValue(forKey: id) != nil
      else { return }
      let accepted = (result ?? Data()).withUnsafeBytes { bytes in
        exact_app_modules_reply(
          session, id, result != nil, bytes.bindMemory(to: UInt8.self).baseAddress, bytes.count)
      }
      if accepted { self.take() }
    }
  }
}

@MainActor
func completeModuleCommands(_ view: SessionView, _ accepted: Bool) {
  guard let host = AppModuleHost.attached(to: view) else { return }
  host.applied(accepted)
  guard let session = view.session, !host.commands.isEmpty else { return }
  let commands = host.commands
  host.commands.removeAll()
  var changed = false
  for (ticket, apply) in commands {
    guard exact_app_modules_live(session, ticket) else { continue }
    let success = accepted && apply()
    let unit: StaticString = "null"
    if exact_app_modules_reply(session, ticket, success, unit.utf8Start, unit.utf8CodeUnitCount) {
      changed = true
    }
  }
  if changed {
    DispatchQueue.main.async { [weak view] in view?.take() }
  }
}
