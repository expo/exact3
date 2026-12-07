import AuthenticationServices
import Foundation

/// How a sign-in sheet ended.
enum AuthSheetOutcome: Equatable {
  /// The sheet reached the app's callback.
  case callback(String)
  /// The person closed the sheet, or the session closed it.
  case cancelled
  /// The sheet did not open: the reason says why and what to change.
  case refused(String)
  /// The system sheet failed with this error code.
  case failed(Int)
}

/// A sign-in sheet once made: started at most once, cancelled at any time.
protocol AuthSheet: AnyObject {
  func start() -> Bool
  func cancel()
}

extension ASWebAuthenticationSession: AuthSheet {}

/// The system sign-in sheet for one session (LLP 1172.009 E5; P12). It hangs off the session's
/// view, keeps at most one sheet open, and checks each authorization URL against the app's
/// callback, through the account link's own rule, before anything opens. Each sheet ends once
/// with a typed outcome: the person closing it is `cancelled`, never a failure or a hang. Call
/// it from the main thread.
final class AuthHost: NSObject, ASWebAuthenticationPresentationContextProviding {
  /// Makes the sheet for a URL, its callback scheme and its completion. The system's is
  /// `ASWebAuthenticationSession`.
  typealias Sheets = (URL, String, @escaping (URL?, Error?) -> Void) -> AuthSheet
  /// Runs a sheet's completion on the host's thread.
  typealias Hop = (@escaping () -> Void) -> Void

  /// The main thread's hop: at once on the main thread, queued to it from any other.
  static let onMain: Hop = { work in
    if Thread.isMainThread { work() } else { DispatchQueue.main.async(execute: work) }
  }

  /// The app's callback, from its manifest.
  let callback: String
  /// Whether a sheet shares no cookies with the browser. Off, the system's sign-in is shared.
  let ephemeral: Bool
  private let anchor: () -> AnyObject?
  private let sheets: Sheets?
  private let hop: Hop
  private var detached = false
  private var open: (sheet: AuthSheet, attempt: UInt64, done: (AuthSheetOutcome) -> Void)?
  private var attempts: UInt64 = 0

  /// A host for `callback`, whose sheets are presented over the window `anchor` answers and
  /// whose completions, which the system may deliver on any thread, end them through `hop`.
  init(
    callback: String, ephemeral: Bool = false, anchor: @escaping () -> AnyObject?,
    sheets: Sheets? = nil, hop: @escaping Hop = AuthHost.onMain
  ) {
    self.callback = callback
    self.ephemeral = ephemeral
    self.anchor = anchor
    self.sheets = sheets
    self.hop = hop
  }

  deinit {
    guard let current = open else { return }
    current.sheet.cancel()
    current.done(.cancelled)
  }

  /// Whether a sheet is open.
  var isOpen: Bool { open != nil }

  /// Opens a sheet for `url`; `done` hears how it ended, exactly once. A URL whose redirect is
  /// not the app's callback, a host with no window and a host with a sheet already open are
  /// refused at once, and the open sheet is left as it is. A detached host opens nothing more.
  func authorize(_ url: String, done: @escaping (AuthSheetOutcome) -> Void) {
    if detached { return done(.refused("the session closed; sign in from the one now shown")) }
    if open != nil { return done(.refused("a sign-in sheet is open; wait for it to end")) }
    guard anchor() != nil else {
      return done(.refused("the session has no window; sign in once it is shown"))
    }
    guard let scheme = AuthHost.scheme(callback: callback, url: url), let target = URL(string: url)
    else {
      return done(
        .refused(
          "the sign-in URL does not return to \(callback); rebuild the app from its manifest")
      )
    }
    attempts += 1
    let attempt = attempts
    let complete: (URL?, Error?) -> Void = { [weak self] returned, error in
      let outcome = AuthHost.outcome(returned, error)
      self?.hop { [weak self] in self?.finish(attempt, outcome) }
    }
    let sheet = sheets?(target, scheme, complete) ?? system(target, scheme, complete)
    open = (sheet, attempt, done)
    if !sheet.start() {
      finish(attempt, .refused("the system sign-in sheet did not start; try again"))
    }
  }

  /// Closes the open sheet, which ends `cancelled`.
  func close() {
    guard let current = open else { return }
    current.sheet.cancel()
    finish(current.attempt, .cancelled)
  }

  func presentationAnchor(for session: ASWebAuthenticationSession) -> ASPresentationAnchor {
    anchor() as? ASPresentationAnchor ?? ASPresentationAnchor()
  }

  func system(_ url: URL, _ scheme: String, _ complete: @escaping (URL?, Error?) -> Void)
    -> AuthSheet
  {
    let session = ASWebAuthenticationSession(
      url: url, callbackURLScheme: scheme, completionHandler: complete)
    session.prefersEphemeralWebBrowserSession = ephemeral
    session.presentationContextProvider = self
    return session
  }

  /// Ends `attempt` if it is still the open sheet; a late completion of an earlier one is not.
  private func finish(_ attempt: UInt64, _ outcome: AuthSheetOutcome) {
    guard let current = open, current.attempt == attempt else { return }
    open = nil
    current.done(outcome)
  }

  static func outcome(_ returned: URL?, _ error: Error?) -> AuthSheetOutcome {
    if let error {
      if let error = error as? ASWebAuthenticationSessionError, error.code == .canceledLogin {
        return .cancelled
      }
      return .failed((error as NSError).code)
    }
    guard let returned else { return .failed(0) }
    return .callback(returned.absoluteString)
  }

  /// The scheme the sheet for `url` waits on, or nil when `url` does not return to `callback`.
  static func scheme(callback: String, url: String) -> String? {
    var callback = callback
    var url = url
    var out = [UInt8](repeating: 0, count: 256)
    let length = callback.withUTF8 { c in
      url.withUTF8 { u in
        exact_apple_auth_sheet_scheme(c.baseAddress, c.count, u.baseAddress, u.count, &out, 256)
      }
    }
    guard length > 0 else { return nil }
    return String(decoding: out[..<length], as: UTF8.self)
  }

  private static let key = unsafeBitCast(AuthHost.self, to: UnsafeRawPointer.self)

  /// The host `owner` holds. It hangs off the owner (a session's view), so an app that never
  /// signs in stores nothing for it.
  static func attached(to owner: AnyObject) -> AuthHost? {
    objc_getAssociatedObject(owner, key) as? AuthHost
  }

  /// The host `owner` holds, attached by `make` the first time it is asked for.
  static func host(of owner: AnyObject, make: () -> AuthHost) -> AuthHost {
    if let host = attached(to: owner) { return host }
    let host = make()
    objc_setAssociatedObject(owner, key, host, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
    return host
  }

  /// Closes the host `owner` holds, ending its open sheet, and detaches it. The host is detached
  /// before the sheet's end is heard, so that end cannot open another sheet on it.
  static func detach(from owner: AnyObject) {
    if let host = attached(to: owner) {
      host.detached = true
      host.close()
    }
    objc_setAssociatedObject(owner, key, nil, .OBJC_ASSOCIATION_RETAIN_NONATOMIC)
  }
}
