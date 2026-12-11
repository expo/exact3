// The account-origin hooks `Links.swift` carries for an app whose plan declares an account
// partition and whose manifest signs in. The build puts the manifest's sign-in record in place
// of the example literal. The scene is the account origin's, and the session view and its
// scroll reports reach the shown engine through the account view entries only, as its fields
// do through the field entries the build binds with the account view's prefix; an app without
// an account carries none of it.
@inline(__always) func appSceneDelegate(_: SceneDelegate.Type) -> AnyClass {
  AccountOriginStartup.self
}
@inline(__always) func defersAppSession(_: SessionView.Type) -> Bool { true }
func createAppSession(
  _ b: UnsafePointer<UInt8>?, _ n: Int, _ id: UInt64, _ w: Float, _ h: Float, _ font: Float,
  _ openAtCreation: Bool = true
) -> UnsafeMutableRawPointer? { preconditionFailure("mount the account origin's view") }
let exact_session_open = exact_account_view_open
let exact_session_resize = exact_account_view_resize
let exact_session_run = exact_account_view_run
let exact_session_take = exact_account_view_take
let exact_session_free = exact_account_view_free
let exact_session_error = exact_account_view_error
let exact_session_acknowledge = exact_account_view_acknowledge
let exact_session_refuse = exact_account_view_refuse
let exact_session_scrolled = exact_account_view_scrolled
let exact_session_press = exact_account_view_press
let exact_session_text = exact_account_view_text
let exact_session_live_clock = exact_account_view_live_clock
let exact_session_deadline = exact_account_view_deadline
let exact_session_wake = exact_account_view_wake
let exact_session_scroll_quiet = exact_account_view_scroll_quiet
let exact_session_scroll_interactive = exact_account_view_scroll_interactive
let exact_session_take_renewed = exact_account_view_take_renewed

/// The manifest's sign-in record: issuer, endpoints, client, callback, secret, scopes, grants.
func accountOriginRecord() -> String { "com.example.app:/record" }

/// Opens the sign-in sheet for the door's step over `view` through the sign-in hooks' C entry.
func accountOriginAuthorize(
  _ view: SessionView, _ url: String, _ callback: String,
  _ done: @escaping AccountOriginHost.SheetDone
) {
  final class Heard {
    let done: AccountOriginHost.SheetDone
    init(_ done: @escaping AccountOriginHost.SheetDone) { self.done = done }
  }
  let heard = Unmanaged.passRetained(Heard(done)).toOpaque()
  var (url, callback) = (url, callback)
  let emptyByte: UInt8 = 0
  withUnsafePointer(to: emptyByte) { emptyPtr in
    url.withUTF8 { u in
      callback.withUTF8 { c in
        exactAppleAuthStart(
          Unmanaged.passUnretained(view).toOpaque(), u.baseAddress ?? emptyPtr, u.count,
          c.baseAddress ?? emptyPtr, c.count, heard
        ) { context, end, bytes, count in
          let heard = Unmanaged<Heard>.fromOpaque(context!).takeRetainedValue()
          let text = bytes.map {
            String(decoding: UnsafeBufferPointer(start: $0, count: count), as: UTF8.self)
          }
          heard.done(end, text)
        }
      }
    }
  }
}
