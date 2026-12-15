//! Per-app launch URL handlers, selected alongside native providers.
use std::collections::{BTreeMap, BTreeSet};

use super::local::Packages;
use std::fmt::Write;

impl Packages {
    pub fn url_schemes(&self) -> Vec<String> {
        self.routes.keys().chain(&self.callbacks).cloned().collect()
    }
    pub(super) fn register_routes(&self, library: &mut String) {
        library.push_str(&mapper(&self.routes, &self.callbacks, true));
    }
    pub(super) fn route_source(
        &self,
        mac: bool,
        registration: Option<&mut String>,
    ) -> Option<String> {
        if !self.installed_abi && self.routes.is_empty() && (mac || self.callbacks.is_empty()) {
            return None;
        }
        let mut code = if let Some(library) = registration {
            self.register_routes(library);
            String::new()
        } else {
            mapper(&self.routes, &self.callbacks, false)
        };
        code.push_str(if mac { MAC } else { IOS });
        Some(code)
    }
}

fn mapper(
    routes: &BTreeMap<String, String>,
    callbacks: &BTreeSet<String>,
    separate: bool,
) -> String {
    let mut swift = String::from("import Foundation\n");
    if separate {
        swift.push_str("@inline(never) public ");
    }
    if routes.is_empty() && callbacks.is_empty() {
        swift
            .push_str("func appProtocolRoute(_ raw: String, recipients: Int) -> String? { raw }\n");
        return swift;
    }
    swift.push_str(
        r#"func appProtocolRoute(_ raw: String, recipients: Int) -> String? {
  guard let scheme = URLComponents(string: raw)?.scheme?.lowercased() else { return raw }
  let template: String
  switch scheme {
"#,
    );
    for name in callbacks {
        writeln!(swift, "  case {name:?}: return nil").unwrap();
    }
    for (name, path) in routes {
        if !callbacks.contains(name) {
            writeln!(
                swift,
                "  case {name:?}: template = {}",
                serde_json::to_string(path).unwrap()
            )
            .unwrap();
        }
    }
    swift.push_str(r#"  default: return raw
  }
  let allowed = CharacterSet(charactersIn: "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-._~!*'()")
  guard recipients == 1, let value = raw.addingPercentEncoding(withAllowedCharacters: allowed)
  else { return nil }
  return template.replacingOccurrences(of: "%s", with: value)
}
"#);
    swift
}

const IOS: &str = r#"@MainActor
func sceneLocation(_ screen: ScreenController, _ raw: String, _ entries: @autoclosure () -> Int) -> String? {
  guard entries() <= 1 else { return nil }
  let count = screen.sessions.isEmpty ? (CommandLine.arguments.contains("--two") ? 2 : 1) : screen.sessions.count
  return appProtocolRoute(raw, recipients: count)
}
"#;

const MAC: &str = r#"import AppKit
@MainActor
func macLaunchLocation(_ app: ExactMacAppDelegate, _ raw: String) -> String {
  appProtocolRoute(raw, recipients: 1) ?? "/"
}
extension ExactMacAppDelegate {
  @MainActor func application(_ application: NSApplication, open urls: [URL]) {
    guard urls.count == 1, let url = urls.first else { return }
    let views = application.windows.compactMap { ($0 as? ExactWindow)?.sessionView }
    guard let route = appProtocolRoute(url.absoluteString, recipients: started ? views.count : 1),
      route.hasPrefix("/") else { return }
    if !started { startIfNeeded(at: route); return }
    guard views.count == 1, let view = views.first, let session = view.session else { return }
    let opened = Array(route.utf8).withUnsafeBufferPointer {
      exact_session_open(session, $0.baseAddress, $0.count)
    }
    if opened { view.take() }
  }
}
"#;

#[cfg(all(test, target_os = "macos"))]
#[test]
fn only_one_recipient_gets_the_encoded_link_and_sdk_callbacks_stay_private() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("Launch.swift");
    let mut code = mapper(
        &BTreeMap::from([
            ("sample".into(), "/p?url=%s".into()),
            ("appauth".into(), "/auth/%s".into()),
        ]),
        &BTreeSet::from(["appauth".into()]),
        false,
    );
    code.push_str(r#"
precondition(appProtocolRoute("sample://p/abc", recipients:1) == "/p?url=sample%3A%2F%2Fp%2Fabc")
precondition(appProtocolRoute("Sample://p/a%20b?q=x&y=1#tail", recipients:1) == "/p?url=Sample%3A%2F%2Fp%2Fa%2520b%3Fq%3Dx%26y%3D1%23tail")
precondition(appProtocolRoute("sample://p/!*'()", recipients:1) == "/p?url=sample%3A%2F%2Fp%2F!*'()")
precondition(appProtocolRoute("sample://p/abc", recipients:2) == nil)
precondition(appProtocolRoute("sample://p/abc", recipients:0) == nil)
precondition(appProtocolRoute("APPAUTH://ok", recipients:1) == nil)
precondition(appProtocolRoute("/local", recipients:1) == "/local")
precondition(appProtocolRoute("exact3:///path", recipients:1) == "exact3:///path")
"#);
    std::fs::write(&source, code).unwrap();
    crate::run("xcrun", &["swift".to_owned(), source.display().to_string()]).unwrap();
}
