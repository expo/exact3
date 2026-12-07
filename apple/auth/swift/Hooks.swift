// The sign-in hooks `Links.swift` carries for an app whose manifest signs in. The build puts the
// manifest's callback in place of the example literal. They outrank the session view's private
// generic fallbacks; an app that does not sign in carries neither these nor `AuthHost`.
func authHost(_ view: SessionView) -> AuthHost {
  AuthHost.host(of: view) {
    AuthHost(callback: "com.example.app:/oauth", anchor: { [weak view] in view?.window })
  }
}
func closeAuthHost(_ view: SessionView) { AuthHost.detach(from: view) }

/// Opens the sheet for the account door's authorization step over `view`: `requestUrl` is the
/// step's authorization URL and `callbackUri` its callback, which must be the manifest's. `done`
/// hears once how the sheet ended.
func startAuthSignIn(
  _ view: SessionView, requestUrl: URL, callbackUri: String,
  done: @escaping (AuthSheetOutcome) -> Void
) {
  let host = authHost(view)
  guard callbackUri == host.callback else {
    return done(
      .refused("the step returns to \(callbackUri), not \(host.callback); rebuild the app"))
  }
  host.authorize(requestUrl.absoluteString, done: done)
}

/// The C entry the account door's host calls with its authorization step, kept by the link: `view`
/// is the session's view, unretained, and `done(context, end, callback, length)` hears once `0`
/// with the callback URL, `1` when the person closed the sheet, or `2` for a sheet that failed or
/// did not open.
@_cdecl("exact_apple_auth_start")
public func exactAppleAuthStart(
  _ view: UnsafeRawPointer, _ url: UnsafePointer<UInt8>, _ urlLength: Int,
  _ callback: UnsafePointer<UInt8>, _ callbackLength: Int, _ context: UnsafeMutableRawPointer?,
  _ done: @convention(c) (UnsafeMutableRawPointer?, Int32, UnsafePointer<UInt8>?, Int) -> Void
) {
  let text = { String(decoding: UnsafeBufferPointer(start: $0, count: $1), as: UTF8.self) }
  guard let request = URL(string: text(url, urlLength)) else { return done(context, 2, nil, 0) }
  let view = Unmanaged<SessionView>.fromOpaque(view).takeUnretainedValue()
  startAuthSignIn(view, requestUrl: request, callbackUri: text(callback, callbackLength)) {
    switch $0 {
    case .callback(var returned):
      returned.withUTF8 { done(context, 0, $0.baseAddress, $0.count) }
    case .cancelled: done(context, 1, nil, 0)
    case .refused, .failed: done(context, 2, nil, 0)
    }
  }
}
