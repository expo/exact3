//! The Swift sign-in host, compiled with `swiftc` beside the hooks `Links.swift` carries and a
//! harness whose sheets are doubles, so nothing opens a browser: a URL that returns elsewhere is
//! refused before any sheet, a closed sheet ends `cancelled`, one sheet is open at a time, a late
//! completion of an earlier sheet ends nothing, the session's close ends its sheet, a completion
//! on another thread ends it on the host's, a detaching host opens no sheet, the door's C entry
//! carries a callback and a cancellation through the hooks to the host and back, and the system
//! sheet shares the browser's sign-in. Each seeded mutation of the host fails the harness.
#![cfg(target_os = "macos")]
use std::ffi::{c_char, c_void, CString};
use std::path::{Path, PathBuf};
use std::process::Command;

const CALLBACK: &str = "com.exact.notebook:/oauth";

const HARNESS: &str = r#"
import AuthenticationServices
import Foundation

final class SessionView: NSObject { var window: AnyObject? = NSObject() }

final class FakeSheet: AuthSheet {
  let scheme: String
  let complete: (URL?, Error?) -> Void
  var starts = true
  var started = 0
  var cancelled = 0
  init(_ scheme: String, _ complete: @escaping (URL?, Error?) -> Void) {
    self.scheme = scheme
    self.complete = complete
  }
  func start() -> Bool {
    started += 1
    return starts
  }
  func cancel() { cancelled += 1 }
}

final class Sheets {
  var made: [FakeSheet] = []
  var starts = true
  func make(_ url: URL, _ scheme: String, _ complete: @escaping (URL?, Error?) -> Void) -> AuthSheet {
    let sheet = FakeSheet(scheme, complete)
    sheet.starts = starts
    made.append(sheet)
    return sheet
  }
}

final class Heard { var ends: [String] = [] }

let hear: @convention(c) (UnsafeMutableRawPointer?, Int32, UnsafePointer<UInt8>?, Int) -> Void = {
  context, end, bytes, count in
  let text = bytes.map { String(decoding: UnsafeBufferPointer(start: $0, count: count), as: UTF8.self) }
  Unmanaged<Heard>.fromOpaque(context!).takeUnretainedValue().ends.append("\(end) \(text ?? "")")
}

@_cdecl("exact_auth_host_check")
public func check(_ out: UnsafeMutablePointer<UInt8>, _ cap: Int) -> Int {
  var failures: [String] = []
  func expect(_ ok: Bool, _ what: String) { if !ok { failures.append(what) } }
  let callback = "CALLBACK"
  let good = "https://idp.example/authorize?client_id=c&redirect_uri=\(callback)&state=s"
  let returned = URL(string: "\(callback)?code=c&state=s")!
  func host(_ sheets: Sheets, window: AnyObject? = NSObject()) -> AuthHost {
    AuthHost(callback: callback, anchor: { window }, sheets: sheets.make, hop: { $0() })
  }
  var ends: [AuthSheetOutcome] = []

  // A URL that returns to another scheme or path opens no sheet.
  var sheets = Sheets()
  var h = host(sheets)
  for other in ["com.example.other:/oauth", "com.exact.notebook:/elsewhere"] {
    ends = []
    h.authorize(good.replacingOccurrences(of: callback, with: other)) { ends.append($0) }
    if case .refused = ends.first {} else { failures.append("redirect: \(other) opened") }
  }
  expect(sheets.made.isEmpty, "redirect: a sheet was made")

  // The controller's URL opens on the callback's scheme and ends with the callback.
  ends = []
  h.authorize(good) { ends.append($0) }
  expect(sheets.made.first?.scheme == "com.exact.notebook", "open: scheme")
  expect(sheets.made.first?.started == 1 && h.isOpen, "open: started")
  sheets.made.first?.complete(returned, nil)
  expect(ends == [.callback(returned.absoluteString)] && !h.isOpen, "open: callback \(ends)")

  // One sheet at a time: a second is refused and the first goes on.
  sheets = Sheets()
  h = host(sheets)
  var first: [AuthSheetOutcome] = []
  ends = []
  h.authorize(good) { first.append($0) }
  h.authorize(good) { ends.append($0) }
  if case .refused = ends.first {} else { failures.append("single: second \(ends)") }
  expect(sheets.made.count == 1 && h.isOpen && first.isEmpty, "single: first disturbed")
  sheets.made[0].complete(returned, nil)
  expect(first == [.callback(returned.absoluteString)], "single: first \(first)")

  // The person closing the sheet is a cancellation; other ends are failures.
  ends = []
  h.authorize(good) { ends.append($0) }
  sheets.made.last?.complete(nil, ASWebAuthenticationSessionError(.canceledLogin))
  h.authorize(good) { ends.append($0) }
  sheets.made.last?.complete(nil, NSError(domain: "sheet", code: 7))
  h.authorize(good) { ends.append($0) }
  sheets.made.last?.complete(nil, nil)
  expect(ends == [.cancelled, .failed(7), .failed(0)], "cancel: \(ends)")

  // Close ends the open sheet; a late completion of it ends nothing, not even a newer sheet.
  sheets = Sheets()
  h = host(sheets)
  ends = []
  h.authorize(good) { ends.append($0) }
  h.close()
  expect(ends == [.cancelled] && sheets.made[0].cancelled == 1, "close: \(ends)")
  var second: [AuthSheetOutcome] = []
  h.authorize(good) { second.append($0) }
  sheets.made[0].complete(returned, nil)
  expect(ends == [.cancelled] && second.isEmpty && h.isOpen, "late: \(ends) \(second)")
  sheets.made[1].complete(nil, ASWebAuthenticationSessionError(.canceledLogin))
  expect(second == [.cancelled], "late: second \(second)")

  // No window, or a sheet that does not start, is refused and leaves nothing open.
  sheets = Sheets()
  ends = []
  host(sheets, window: nil).authorize(good) { ends.append($0) }
  if case .refused = ends.first {} else { failures.append("window: \(ends)") }
  expect(sheets.made.isEmpty, "window: a sheet was made")
  sheets.starts = false
  h = host(sheets)
  ends = []
  h.authorize(good) { ends.append($0) }
  if case .refused = ends.first {} else { failures.append("start: \(ends)") }
  expect(!h.isOpen, "start: left open")

  // A host released with a sheet open ends it.
  sheets = Sheets()
  ends = []
  do { host(sheets).authorize(good) { ends.append($0) } }
  expect(ends == [.cancelled], "release: \(ends)")

  // The generated hooks keep one host per view, for the manifest's callback, and close ends it.
  let view = SessionView()
  let attached = authHost(view)
  expect(attached === authHost(view) && attached.callback == callback, "hooks: host")
  closeAuthHost(view)
  expect(AuthHost.attached(to: view) == nil, "hooks: detached")

  // A completion on another thread ends the sheet through the host's hop, not on that thread.
  var hopped: [() -> Void] = []
  sheets = Sheets()
  h = AuthHost(
    callback: callback, anchor: { NSObject() }, sheets: sheets.make, hop: { hopped.append($0) })
  ends = []
  h.authorize(good) { ends.append($0) }
  let completed = DispatchSemaphore(value: 0)
  let late = sheets.made[0]
  Thread.detachNewThread {
    late.complete(returned, nil)
    completed.signal()
  }
  completed.wait()
  expect(ends.isEmpty && h.isOpen && hopped.count == 1, "thread: ended off its thread \(ends)")
  hopped.forEach { $0() }
  expect(ends == [.callback(returned.absoluteString)], "thread: \(ends)")
  var ran = false
  AuthHost.onMain { ran = true }
  expect(!ran, "thread: the main hop ran off the main thread")

  // A host detaching refuses the sheet its cancellation asks for, so none outlives the session.
  let closing = SessionView()
  sheets = Sheets()
  let closingHost = AuthHost.host(of: closing) { host(sheets) }
  var retried: [AuthSheetOutcome] = []
  ends = []
  closingHost.authorize(good) {
    ends.append($0)
    authHost(closing).authorize(good) { retried.append($0) }
  }
  closeAuthHost(closing)
  expect(ends == [.cancelled], "detach: \(ends)")
  if case .refused = retried.first {} else { failures.append("detach: retry \(retried)") }
  expect(sheets.made.count == 1 && !closingHost.isOpen, "detach: a sheet reopened")

  // The door's C entry reaches the view's host: one sign-in reaches the callback, one is closed
  // by the person, and a step for another callback opens nothing.
  let signing = SessionView()
  sheets = Sheets()
  _ = AuthHost.host(of: signing) { host(sheets) }
  let heard = Heard()
  func start(_ url: String, _ returnsTo: String) {
    var (url, returnsTo) = (url, returnsTo)
    url.withUTF8 { u in
      returnsTo.withUTF8 { c in
        exactAppleAuthStart(
          Unmanaged.passUnretained(signing).toOpaque(), u.baseAddress!, u.count, c.baseAddress!,
          c.count, Unmanaged.passUnretained(heard).toOpaque(), hear)
      }
    }
  }
  start(good, callback)
  sheets.made.last?.complete(returned, nil)
  start(good, callback)
  sheets.made.last?.complete(nil, ASWebAuthenticationSessionError(.canceledLogin))
  start(good, "com.example.other:/oauth")
  expect(
    heard.ends == ["0 \(returned.absoluteString)", "1 ", "2 "] && sheets.made.count == 2,
    "start: \(heard.ends)")
  closeAuthHost(signing)

  // The system sheet shares the browser's sign-in and is presented by its host.
  let system = h.system(URL(string: good)!, "com.exact.notebook") { _, _ in }
  if let session = system as? ASWebAuthenticationSession {
    expect(!session.prefersEphemeralWebBrowserSession, "system: ephemeral")
    expect(session.presentationContextProvider === h, "system: presenter")
  } else {
    failures.append("system: not the system sheet")
  }

  let report = Array(failures.joined(separator: "\n").utf8.prefix(cap))
  report.withUnsafeBufferPointer { out.update(from: $0.baseAddress!, count: $0.count) }
  return report.count
}
"#;

extern "C" {
    fn dlopen(path: *const c_char, mode: i32) -> *mut c_void;
    fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
}

type Check = unsafe extern "C" fn(*mut u8, isize) -> isize;

fn manifest() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
}

/// What the generated hooks are for this app: the template with the manifest's callback.
fn hooks() -> String {
    let template = std::fs::read_to_string(manifest().join("swift/Hooks.swift")).unwrap();
    let hooks = template.replace("\"com.example.app:/oauth\"", &format!("{CALLBACK:?}"));
    assert_ne!(hooks, template, "the template names the example callback");
    // `Links.swift` imports UIKit before the hooks; the harness's file stands alone.
    format!("import Foundation\n{hooks}")
}

/// Compiles `host` with the hooks and the harness as module `name`, loads it into this process,
/// whose test binary carries the C entry the host asks, and answers the harness's report.
fn report(host: &str, name: &str) -> String {
    // The C entry must be in this binary for the loaded module to find it.
    std::hint::black_box(exact_apple_auth::exact_apple_auth_sheet_scheme as *const ());
    let dir = tempfile::tempdir().unwrap();
    let write = |file: &str, text: &str| -> PathBuf {
        let path = dir.path().join(file);
        std::fs::write(&path, text).unwrap();
        path
    };
    let sources = [
        write("AuthHost.swift", host),
        write("Hooks.swift", &hooks()),
        write("Harness.swift", &HARNESS.replace("CALLBACK", CALLBACK)),
    ];
    let library = dir.path().join(format!("{name}.dylib"));
    let cache = manifest().join("../../target/swift-cache");
    let out = Command::new("xcrun")
        .args([
            "swiftc",
            "-emit-library",
            "-parse-as-library",
            "-module-name",
            name,
        ])
        .args(["-Xlinker", "-undefined", "-Xlinker", "dynamic_lookup"])
        .arg("-import-objc-header")
        .arg(manifest().join("include/exact_apple_auth.h"))
        .arg("-module-cache-path")
        .arg(cache)
        .arg("-o")
        .arg(&library)
        .args(sources)
        .output()
        .expect("xcrun swiftc runs");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let path = CString::new(library.to_str().unwrap()).unwrap();
    let mut text = vec![0u8; 4096];
    // SAFETY: the library was just built with this entry and its signature.
    let n = unsafe {
        let handle = dlopen(path.as_ptr(), 2);
        assert!(!handle.is_null(), "the Swift host loads");
        let entry = dlsym(handle, c"exact_auth_host_check".as_ptr());
        assert!(!entry.is_null(), "the harness entry resolves");
        let check: Check = std::mem::transmute(entry);
        check(text.as_mut_ptr(), text.len() as isize)
    };
    String::from_utf8(text[..n as usize].to_vec()).unwrap()
}

fn source() -> String {
    std::fs::read_to_string(manifest().join("swift/AuthHost.swift")).unwrap()
}

#[test]
#[ignore = "compiles the Swift host with swiftc; the hourly unit runs it"]
fn the_swift_host_refuses_a_foreign_redirect_ends_once_and_keeps_one_sheet() {
    let report = report(&source(), "ExactAuthHostCheck");
    assert!(report.is_empty(), "{report}");
}

/// Each mutation, applied to the host's source, and the harness line that must catch it.
const SEEDS: [(&str, &str, &str, &str); 7] = [
    (
        "scheme",
        "AuthHost.scheme(callback: callback, url: url)",
        "callback.components(separatedBy: \":\").first",
        "redirect:",
    ),
    (
        "cancel",
        "error.code == .canceledLogin",
        "error.code == .presentationContextNotProvided",
        "cancel:",
    ),
    (
        "single",
        "if open != nil { return done(.refused(\"a sign-in sheet is open; wait for it to end\")) }",
        "",
        "single:",
    ),
    (
        "late",
        "guard let current = open, current.attempt == attempt else { return }",
        "guard let current = open else { return }",
        "late:",
    ),
    (
        "hop",
        "self?.hop { [weak self] in self?.finish(attempt, outcome) }",
        "self?.finish(attempt, outcome)",
        "thread:",
    ),
    ("detach", "      host.detached = true\n", "", "detach:"),
    (
        "ephemeral",
        "ephemeral: Bool = false",
        "ephemeral: Bool = true",
        "system: ephemeral",
    ),
];

#[test]
#[ignore = "compiles seven mutated Swift hosts with swiftc; the hourly unit runs it"]
fn seeded_swift_host_mutations_are_refused() {
    let source = source();
    let runs: Vec<_> = SEEDS
        .into_iter()
        .map(|(seed, from, to, caught)| {
            assert_eq!(source.matches(from).count(), 1, "seed {seed} applies once");
            let mutated = source.replace(from, to);
            let name = format!("ExactAuthHostSeed{}", seed.to_uppercase());
            std::thread::spawn(move || (seed, caught, report(&mutated, &name)))
        })
        .collect();
    for run in runs {
        let (seed, caught, report) = run.join().unwrap();
        assert!(
            report.contains(caught),
            "seed {seed} passed the harness: {report:?}"
        );
    }
}
