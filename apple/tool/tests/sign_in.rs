//! An app whose manifest signs in links the sign-in unit, and Hello, which does not, links none
//! of it (P9). Built for the Simulator, the signing-in app's `Links.swift` carries
//! the hooks, its link map keeps `AuthHost`, the door's C entry and the Rust launch check live, and
//! its executable loads AuthenticationServices. The release executable is stripped, so the link
//! map's live symbols say what it holds; a name the linker dead-stripped is not linked. On a
//! Simulator the test creates, the app's own hooks and sign-in archive carry one callback and
//! one cancellation through the door's C entry.
use exact_apple_tool::{build, ledger, root, simulator};
use std::path::{Path, PathBuf};
use std::process::Command;

/// What of the sign-in unit a link map's live symbols hold.
fn linked(map: &[u8]) -> Vec<&'static str> {
    let live = ledger::live_symbols(map).unwrap_or_else(|e| panic!("{e}"));
    let holds = |name: &str| {
        live.iter()
            .any(|symbol| symbol.windows(name.len()).any(|w| w == name.as_bytes()))
    };
    [
        ("AuthHost", "AuthHost linked"),
        ("ASWebAuthenticationSession", "the system sheet linked"),
        ("exact_apple_auth_start", "the door's entry linked"),
        (
            "exact_apple_auth_sheet_scheme",
            "the Rust launch check linked",
        ),
        ("exact_auth_door", "the account door linked"),
    ]
    .into_iter()
    .filter_map(|(name, what)| holds(name).then_some(what))
    .collect()
}

/// What of the sign-in unit the product built into `out` carries: its hooks, its live symbols,
/// and the framework its executable's load commands name.
fn sign_in_code(product: &build::Product) -> Vec<&'static str> {
    let out = product.bundle.parent().unwrap();
    let read = |file: &str| std::fs::read(out.join(file)).unwrap();
    let links = String::from_utf8(read("Links.swift")).unwrap();
    let mut found = Vec::new();
    found.extend(links.contains("AuthHost").then_some("Links.swift hooks"));
    found.extend(linked(&read("link.map")));
    let loads = Command::new("xcrun")
        .arg("otool")
        .arg("-L")
        .arg(&product.executable)
        .output()
        .expect("otool runs");
    assert!(
        loads.status.success(),
        "otool -L {}",
        product.executable.display()
    );
    let loads = String::from_utf8_lossy(&loads.stdout);
    found.extend(
        loads
            .contains("/AuthenticationServices.framework/")
            .then_some("AuthenticationServices loaded"),
    );
    found
}

const ALL: [&str; 6] = [
    "AuthHost linked",
    "the system sheet linked",
    "the door's entry linked",
    "the Rust launch check linked",
    "the account door linked",
    "AuthenticationServices loaded",
];

/// A link map of the linker's shape: `live` under its symbols, `dead` under the dead-stripped.
fn map(live: &str, dead: &str) -> Vec<u8> {
    format!(
        "# Object files:\n[  0] linker synthesized\n[  1] /tmp/App.o\n# Symbols:\n\
         # Address\tSize    \tFile  Name\n0x1000\t0x10\t[  1] _main\n{live}\
         # Dead Stripped Symbols:\n#        \tSize    \tFile  Name\n{dead}"
    )
    .into_bytes()
}

#[test]
fn a_name_the_linker_dead_stripped_is_not_linked() {
    let names = "$s3App8AuthHostC9authorizeyySS_yAA0B11SheetOutcomeOctF\n\
                 $sSo26ASWebAuthenticationSessionC\n\
                 exact_apple_auth_start\nexact_apple_auth_sheet_scheme\n\
                 _RNvCs1_15exact_auth_door4open";
    let rows = |prefix: &str| -> String {
        names
            .lines()
            .map(|name| format!("{prefix}\t0x10\t[  1] _{name}\n"))
            .collect()
    };
    assert_eq!(linked(&map("", &rows("<<dead>> "))), Vec::<&str>::new());
    assert_eq!(linked(&map(&rows("0x2000"), "")), ALL[..5]);
    // The seed: reading the whole map counts the dead-stripped names as linked.
    let whole = String::from_utf8(map("", &rows("<<dead>> "))).unwrap();
    assert!(whole.contains("AuthHost") && whole.contains("exact_apple_auth_start"));
}

#[test]
#[ignore = "builds two Simulator apps; the hourly unit runs it"]
fn an_app_that_signs_in_links_the_unit_and_hello_does_not() {
    let options = build::Options {
        simulator: true,
        development: false,
        reference: false,
    };
    let app = tempfile::tempdir().unwrap();
    std::fs::copy(
        root().join("apps/hello/app.contract"),
        app.path().join("app.contract"),
    )
    .unwrap();
    std::fs::copy(
        root().join("contract/tests/fixtures/account/app.json"),
        app.path().join("app.json"),
    )
    .unwrap();
    let signing = build::build_app_from(options, "sign-in", &app.path().join("app.contract"))
        .unwrap_or_else(|e| panic!("{e}"));
    let mut carried = sign_in_code(&signing);
    assert_eq!(carried.remove(0), "Links.swift hooks");
    // The door's entry reaches the sheet and the launch check; the unit carries no account door.
    let expected: Vec<_> = ALL
        .into_iter()
        .filter(|w| !w.contains("door linked"))
        .collect();
    assert_eq!(carried, expected);
    let heard = entry_on_the_simulator(&signing).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(heard, ENDS.join("\n"));
    // Notes and Notebook select no sign-in either; `build::auth`'s selection test reads them.
    let hello = build::build_app(options, "hello").unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(sign_in_code(&hello), Vec::<&str>::new());
}

/// The program the Simulator runs: the app's hooks and `AuthHost` over a stand-in session view
/// whose sheets are doubles, driven through the door's C entry, found by name in the executable.
const HARNESS: &str = r#"
import AuthenticationServices
import Foundation

final class SessionView: NSObject { var window: AnyObject? = NSObject() }

final class FakeSheet: AuthSheet {
  let complete: (URL?, Error?) -> Void
  init(_ complete: @escaping (URL?, Error?) -> Void) { self.complete = complete }
  func start() -> Bool { true }
  func cancel() {}
}

typealias Done = @convention(c) (UnsafeMutableRawPointer?, Int32, UnsafePointer<UInt8>?, Int) -> Void
typealias Start = @convention(c) (
  UnsafeRawPointer, UnsafePointer<UInt8>, Int, UnsafePointer<UInt8>, Int, UnsafeMutableRawPointer?,
  Done
) -> Void

final class Heard { var ends: [String] = [] }

@main
struct Harness {
  static func main() {
    guard let entry = dlsym(UnsafeMutableRawPointer(bitPattern: -2), "exact_apple_auth_start") else {
      print("the door's entry is not in the executable")
      exit(1)
    }
    let start = unsafeBitCast(entry, to: Start.self)
    let view = SessionView()
    var made: [FakeSheet] = []
    _ = AuthHost.host(of: view) {
      AuthHost(
        callback: authHost(view).callback, anchor: { view.window },
        sheets: { _, _, complete in
          let sheet = FakeSheet(complete)
          made.append(sheet)
          return sheet
        }, hop: { $0() })
    }
    let heard = Heard()
    let hear: Done = { context, end, bytes, count in
      let text = bytes.map {
        String(decoding: UnsafeBufferPointer(start: $0, count: count), as: UTF8.self)
      }
      Unmanaged<Heard>.fromOpaque(context!).takeUnretainedValue().ends.append(
        "\(end) \(text ?? "")")
    }
    let callback = authHost(view).callback
    let good = "https://idp.example/authorize?client_id=c&redirect_uri=\(callback)&state=s"
    func ask(_ returnsTo: String) {
      var (url, returnsTo) = (good, returnsTo)
      url.withUTF8 { u in
        returnsTo.withUTF8 { c in
          start(
            Unmanaged.passUnretained(view).toOpaque(), u.baseAddress!, u.count, c.baseAddress!,
            c.count, Unmanaged.passUnretained(heard).toOpaque(), hear)
        }
      }
    }
    ask(callback)
    made.last?.complete(URL(string: "\(callback)?code=c&state=s"), nil)
    ask(callback)
    made.last?.complete(nil, ASWebAuthenticationSessionError(.canceledLogin))
    ask("com.example.other:/oauth")
    closeAuthHost(view)
    print((heard.ends + ["sheets \(made.count)"]).joined(separator: "\n"))
  }
}
"#;

/// What the door's host hears on the Simulator: the callback, a closed sheet, and a step for
/// another callback that opens no sheet.
const ENDS: [&str; 4] = [
    "0 com.exact.notebook:/oauth?code=c&state=s",
    "1 ",
    "2 ",
    "sheets 2",
];

/// The sign-in archive the product's link map names.
fn linked_archive(map: &str) -> Option<PathBuf> {
    map.lines()
        .find_map(|line| {
            line.split_once("] ")?
                .1
                .split_once("libexact_apple_auth.a(")
        })
        .map(|(directory, _)| PathBuf::from(format!("{directory}libexact_apple_auth.a")))
}

/// The hooks the product's `Links.swift` carries: the template with the manifest's callback.
fn linked_hooks(links: &str) -> Option<String> {
    let template = std::fs::read_to_string(root().join("apple/auth/swift/Hooks.swift")).ok()?;
    let start = links.find("AuthHost(callback: \"")? + "AuthHost(callback: ".len();
    let callback = &links[start..start + links[start + 1..].find('"')? + 2];
    let hooks = template.replace("\"com.example.app:/oauth\"", callback);
    links.contains(&hooks).then_some(hooks)
}

/// Builds the harness for the Simulator with the product's own hooks, `AuthHost` and sign-in
/// archive, runs it on a Simulator this test creates and deletes, and answers what it printed.
fn entry_on_the_simulator(product: &build::Product) -> Result<String, String> {
    let out = product.bundle.parent().unwrap();
    let read = |file: &str| match std::fs::read(out.join(file)) {
        Ok(bytes) => Ok(String::from_utf8_lossy(&bytes).into_owned()),
        Err(e) => Err(format!("{}: {e}", out.join(file).display())),
    };
    let archive = linked_archive(&read("link.map")?).ok_or("no sign-in archive in the link map")?;
    let hooks = linked_hooks(&read("Links.swift")?).ok_or("Links.swift lacks the hooks")?;
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let write = |file: &str, text: &str| -> Result<PathBuf, String> {
        let path = dir.path().join(file);
        std::fs::write(&path, text).map_err(|e| e.to_string())?;
        Ok(path)
    };
    let auth = root().join("apple/auth");
    let sources = [
        write("Hooks.swift", &format!("import Foundation\n{hooks}"))?,
        write("Harness.swift", HARNESS)?,
        auth.join("swift/AuthHost.swift"),
    ];
    let executable = dir.path().join("sign-in-harness");
    let swiftc = Command::new("xcrun")
        .args(["--sdk", "iphonesimulator", "swiftc", "-parse-as-library"])
        .args([
            "-swift-version",
            "5",
            "-target",
            "arm64-apple-ios16.0-simulator",
        ])
        .arg("-import-objc-header")
        .arg(auth.join("include/exact_apple_auth.h"))
        .arg("-module-cache-path")
        .arg(root().join("target/swift-cache"))
        .args(["-framework", "Security", "-o"])
        .arg(&executable)
        .args(&sources)
        .arg(&archive)
        .output()
        .map_err(|e| e.to_string())?;
    if !swiftc.status.success() {
        return Err(String::from_utf8_lossy(&swiftc.stderr).into());
    }
    run_on_a_simulator(&executable)
}

fn run_on_a_simulator(executable: &Path) -> Result<String, String> {
    let device = simulator::Simulator::fresh_named("sign-in").map_err(|e| e.to_string())?;
    let path = executable.to_str().ok_or("the harness path is not UTF-8")?;
    let printed = simulator::simctl(&["spawn", &device.id, path]).map_err(|e| e.to_string());
    drop(device);
    Ok(printed?.trim().to_owned())
}

#[test]
fn the_product_names_its_archive_and_carries_the_hooks() {
    let map = "# Object files:\n[  9] /t/rust-auth/aarch64-apple-ios-sim/release/\
               libexact_apple_auth.a(exact_apple_auth-1.o)\n";
    assert_eq!(
        linked_archive(map),
        Some(PathBuf::from(
            "/t/rust-auth/aarch64-apple-ios-sim/release/libexact_apple_auth.a"
        ))
    );
    assert_eq!(linked_archive("[  1] /tmp/App.o\n"), None);
    let template = std::fs::read_to_string(root().join("apple/auth/swift/Hooks.swift")).unwrap();
    let hooks = template.replace(
        "\"com.example.app:/oauth\"",
        "\"com.exact.notebook:/oauth\"",
    );
    let links = format!("import UIKit\n{hooks}\nfunc other() {{}}\n");
    assert_eq!(linked_hooks(&links).as_deref(), Some(hooks.as_str()));
    assert_eq!(linked_hooks("func other() {}\n"), None);
}
