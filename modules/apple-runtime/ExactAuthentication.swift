import AuthenticationServices
import ExactModules
import Foundation

#if os(macOS)
  import AppKit
#else
  import UIKit
#endif

@MainActor
private final class AuthenticationAnchor: NSObject, ASWebAuthenticationPresentationContextProviding
{
  let window: ASPresentationAnchor
  init(_ window: ASPresentationAnchor) { self.window = window }
  func presentationAnchor(for session: ASWebAuthenticationSession) -> ASPresentationAnchor {
    window
  }
}

extension ExactModuleContext {
  /// Start a browser flow on the window that issued the action. The OS callback
  /// belongs to this session, and state also binds the redirect to this request.
  public func authenticate(
    _ call: CallContext, start: URL, callback: URL
  ) async throws -> URL {
    _ = try sdk(call, grant: "auth.redirect")
    let schemes =
      Bundle.main.object(forInfoDictionaryKey: "ExactAuthenticationSchemes") as? [String] ?? []
    guard let scheme = callback.scheme?.lowercased(), schemes.contains(scheme),
      callback.user == nil,
      callback.password == nil, callback.query == nil, callback.fragment == nil,
      var request = URLComponents(url: start, resolvingAgainstBaseURL: false),
      request.scheme == "https", request.host != nil,
      !(request.queryItems ?? []).contains(where: { $0.name == "state" })
    else {
      throw ModuleCallError.invalidArgument(
        field: "start", detail: "Use HTTPS, a registered callback, and leave state to the host")
    }
    let token = UUID().uuidString
    request.queryItems = (request.queryItems ?? []) + [URLQueryItem(name: "state", value: token)]
    guard let url = request.url else {
      throw ModuleCallError.declaredRefusal(reason: "Invalid authorization URL")
    }
    return try await present(call) { presenter, reply in
      #if os(macOS)
        let context = AuthenticationAnchor(presenter)
      #else
        guard let window = presenter.viewIfLoaded?.window else {
          throw ModuleCallError.cancelled(requestId: call.requestId)
        }
        let context = AuthenticationAnchor(window)
      #endif
      let session = ASWebAuthenticationSession(url: url, callbackURLScheme: scheme) {
        response, error in
        Task { @MainActor in
          if let error {
            reply.fail(error)
            return
          }
          guard let response,
            var result = URLComponents(url: response, resolvingAgainstBaseURL: false)
          else {
            reply.fail(ModuleCallError.declaredRefusal(reason: "Missing authorization response"))
            return
          }
          let states = (result.queryItems ?? []).filter { $0.name == "state" }
          result.query = nil
          guard result.url == callback, states == [URLQueryItem(name: "state", value: token)] else {
            reply.fail(ModuleCallError.declaredRefusal(reason: "Unmatched authorization response"))
            return
          }
          reply.send(response)
        }
      }
      session.presentationContextProvider = context
      guard session.start() else { throw ModuleCallError.busy(resource: "authentication") }
      return { [context] in
        withExtendedLifetime(context) { session.cancel() }
      }
    }
  }
}
