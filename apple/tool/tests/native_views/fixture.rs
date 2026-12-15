use std::{fs, path::Path};

/// Both Apple hosts drive the same Contract, two independently built packages
/// and one captured event through the ordinary scene and data paths.
pub fn create(app: &Path, platform: &str) {
    fs::write(app.join("app.json"),r#"{"name":"Panels","app":{"id":"dev.exact.nativepanels","name":"Panels"},"packages":["local/first","local/other"]}"#).unwrap();
    fs::write(
        app.join("app.ts"),
        r#"import { read as check } from "local/first";
export async function lookup(): Promise<string> {
  return await check({label:"start"});
}
"#,
    )
    .unwrap();
    fs::write(app.join("app.contract"),r#"use read, tap-view from "local/first"
use ready, samples, tap-view as other-view from "local/other"

component App:
  state label = "initial"
  resource available = ready() as shape bool
  resource latest = samples() as shape string
  resource nested = lookup() as shape string else empty()
  mutation answer as shape string
  derive display = match answer { case some(v) => v, case none => "" }
  action receive(value: string):
    label = value
    send answer = read(label=value)
    other-view.highlight(target="panel", amount=2)
  view:
    column:
      tap-view label=label changed=receive width=240 height=100
      other-view id="panel" label=(available && nested == "answer-start" && latest == "two" ? display : "waiting") width=240 height=100
"#).unwrap();
    for (slug, name) in [("first", "First"), ("other", "Other")] {
        let dir = app.join("modules").join(slug);
        fs::create_dir_all(dir.join(platform)).unwrap();
        let operation = if slug == "first" {
            "  async read(label: string) -> string\n"
        } else {
            "  value ready: boolean\n  stream samples: string lossless(2)\n"
        };
        fs::write(dir.join("module.contract"),format!("module:\n{operation}  view tap-view:\n    prop label: string\n    event changed(value: string)\n    command highlight(amount: number) once\n")).unwrap();
        let call = if slug == "first" {
            r#"func read(context: CallContext, args: LocalFirst_ReadArgs) async throws -> String {
                "answer-" + args.label
            }"#
        } else {
            r#"var ready: Bool { true }
  func samples(context: CallContext) -> AsyncStream<String> {
    AsyncStream(bufferingPolicy: .bufferingOldest(2)) { continuation in
      continuation.yield("one")
      continuation.yield("two")
      continuation.finish()
    }
  }"#
        };
        fs::write(dir.join(platform).join("Provider.swift"),r#"import Foundation
import ExactAppModules
import struct ExactModules.CallContext
#if os(macOS)
import AppKit
#else
import UIKit
#endif

final class NAMEModule: ExactModule {
  CALL
  override class var views: [String: ExactNativeFactory] {
    [Panel.tag: Panel.factory { _, events in Panel(events: events) }]
  }
}

final class Panel: LocalNAME_TapView {
  let control = ExactNativeView(frame: .zero)
  override var view: ExactNativeView { control }
  var highlighted = false
  var answer = ""
  override func perform(_ command: Command) throws {
    precondition(!highlighted)
    switch command { case .highlight(let amount): highlighted = amount == 2 }
    try check()
  }
  override func update(_ props: Props) throws {
    if "NAME" == "First", props.label == "initial" {
      DispatchQueue.main.async { [weak self] in try? self?.emitChanged("fresh") }
    }
    answer = props.label
    try check()
  }
  func check() throws {
    if "NAME" == "Other", answer == "answer-fresh", highlighted {
      #if os(macOS)
      let report = URL(fileURLWithPath: ProcessInfo.processInfo.environment["EXACT_TEST_RESULT"]!)
      #else
      let report = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0].appendingPathComponent("result")
      #endif
      try "visible".write(to: report, atomically: true, encoding: .utf8)
    }
  }
}
"#.replace("NAME",name).replace("CALL",call)).unwrap();
    }
}

/// A separately built SDK owns its resources. Typed props drive PDFKit and
/// its page event dismisses the view through an ordinary Contract action.
pub fn document(app: &Path, platform: &str) {
    use std::os::unix::fs::symlink;
    use std::process::Command;
    let mac = platform == "macos";
    let (sdk, triple, module, id) = if mac {
        (
            "macosx",
            "arm64-apple-macos14",
            "arm64-apple-macos",
            "@rpath/FolioKit.framework/Versions/A/FolioKit",
        )
    } else {
        (
            "iphonesimulator",
            "arm64-apple-ios16.0-simulator",
            "arm64-apple-ios-simulator",
            "@rpath/FolioKit.framework/FolioKit",
        )
    };
    let package = app.join("modules/document");
    let source = package.join(platform);
    let framework = source
        .join("Frameworks")
        .join(sdk)
        .join("FolioKit.framework");
    let dir = if mac {
        framework.join("Versions/A")
    } else {
        framework.clone()
    };
    let resources = if mac {
        dir.join("Resources")
    } else {
        dir.clone()
    };
    let modules = dir.join("Modules/FolioKit.swiftmodule");
    fs::create_dir_all(&modules).unwrap();
    fs::create_dir_all(&resources).unwrap();
    fs::write(resources.join("Marker.txt"), "Chapter").unwrap();
    fs::write(resources.join("Info.plist"),r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>FolioKit</string>
<key>CFBundleIdentifier</key><string>dev.exact.FolioKit</string>
<key>CFBundlePackageType</key><string>FMWK</string>
<key>CFBundleShortVersionString</key><string>1.0</string><key>CFBundleVersion</key><string>1</string>
</dict></plist>"#).unwrap();
    let code = app.join("FolioKit.swift");
    fs::write(
        &code,
        r#"import Foundation
import PDFKit

@MainActor public final class Folio: NSObject {
  public static func document(_ title: String) throws -> PDFDocument {
    let file = Bundle(for: Folio.self).url(forResource: "Marker", withExtension: "txt")!
    let label = try String(contentsOf: file, encoding: .utf8)
    precondition(label == title)
    let data = NSMutableData()
    var media = CGRect(x: 0, y: 0, width: 200, height: 120)
    let canvas = CGContext(consumer: CGDataConsumer(data: data)!, mediaBox: &media, nil)!
    for i in 1...2 {
      canvas.beginPDFPage(nil)
      canvas.setFillColor(gray: CGFloat(i) / 3, alpha: 1)
      canvas.fill(media)
      canvas.endPDFPage()
    }
    canvas.closePDF()
    return PDFDocument(data: data as Data)!
  }
}
"#,
    )
    .unwrap();
    let compiled = Command::new("xcrun")
        .args([
            "--sdk",
            sdk,
            "swiftc",
            "-target",
            triple,
            "-parse-as-library",
            "-emit-library",
            "-module-name",
            "FolioKit",
            "-Xlinker",
            "-install_name",
            "-Xlinker",
            id,
            "-emit-module-path",
        ])
        .arg(modules.join(format!("{module}.swiftmodule")))
        .arg(&code)
        .arg("-o")
        .arg(dir.join("FolioKit"))
        .output()
        .unwrap();
    assert!(
        compiled.status.success(),
        "{}",
        String::from_utf8_lossy(&compiled.stderr)
    );
    if mac {
        symlink("A", framework.join("Versions/Current")).unwrap();
        for member in ["FolioKit", "Resources", "Modules"] {
            symlink(format!("Versions/Current/{member}"), framework.join(member)).unwrap();
        }
    }
    fs::write(app.join("app.json"),r#"{"name":"Folio","app":{"id":"dev.exact.folio","name":"Folio"},"packages":["local/document"]}"#).unwrap();
    fs::write(
        app.join("app.contract"),
        r#"use page-view from "local/document"
component App:
  state page = 1
  action moved(value: number):
    page = value
  view:
    column:
      if page == 1:
        page-view title="Chapter" advanced=moved width=244 height=160
      else:
        text `Page ${page}`
"#,
    )
    .unwrap();
    fs::write(
        package.join("module.contract"),
        "module:\n  view page-view:\n    prop title: string\n    event advanced(value: number)\n",
    )
    .unwrap();
    fs::write(source.join("Document.swift"), r#"import ExactAppModules
import FolioKit
import PDFKit
import Foundation

final class DocumentModule: ExactModule {
  override class var views: [String: ExactNativeFactory] {
    [Reader.tag: Reader.factory { _, events in Reader(events: events) }]
  }
}
final class Reader: LocalDocument_PageView {
  private let panel = PDFView(frame: .zero)
  private var selected = false
  override var view: ExactNativeView { panel }
  override func update(_ props: Props) throws {
    let document = try Folio.document(props.title)
    panel.document = document
    panel.displayMode = .singlePage
    panel.autoScales = true
    DispatchQueue.main.async { [weak self] in
      guard let self, self.panel.window != nil else { return }
      precondition(self.panel.bounds.width == 244 && self.panel.bounds.height == 160)
      let page = self.panel.document!.page(at: 1)!
      self.panel.go(to: page)
      self.selected = self.panel.currentPage === page
      if self.selected { try? self.emitAdvanced(2) }
    }
  }
  override func destroy() {
    let done = selected && panel.superview == nil
    panel.document = nil
    #if os(macOS)
    let report = URL(fileURLWithPath: ProcessInfo.processInfo.environment["EXACT_TEST_RESULT"]!)
    #else
    let report = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0].appendingPathComponent("result")
    #endif
    try? (done ? "visible" : "stale").write(to: report, atomically: true, encoding: .utf8)
  }
}
"#).unwrap();
}

pub fn verify_document(bundle: &Path) {
    let dir = bundle.join("Frameworks/FolioKit.framework");
    assert!(dir.join("FolioKit").is_file());
    assert!(!dir.join("Modules").exists());
    for signed in [
        dir.as_path(),
        if bundle.ends_with("Contents") {
            bundle.parent().unwrap()
        } else {
            bundle
        },
    ] {
        let status = std::process::Command::new("/usr/bin/codesign")
            .args(["--verify", "--deep", "--strict"])
            .arg(signed)
            .status()
            .unwrap();
        assert!(status.success(), "{}", signed.display());
    }
}

/// The route must carry the complete original URL into a fresh ordinary request.
pub fn cold_route(app: &Path, platform: &str) {
    let dir = app.join("modules/entry");
    fs::create_dir_all(dir.join(platform)).unwrap();
    fs::write(
        app.join("app.json"),
        r#"{
      "app":{"id":"dev.exact.linktest","name":"LinkTest"},
      "start_url":"sample://p/abc",
      "packages":["local/entry"],
      "protocol_handlers":[{"protocol":"sample","url":"/p?url=%s"}]
    }"#,
    )
    .unwrap();
    fs::write(
        app.join("app.contract"),
        r#"use recordLink, entry-view from "local/entry"
routes nav:
  home "/":
    detail "/p"

component App:
  derive current = top(nav)
  derive link = current.name == "detail" ? searchParam(current, "url") : ""
  mutation message as shape string
  action entered(value: string):
    send message = recordLink(value=value)
  view:
    column:
      if link != "":
        entry-view value=link arrived=entered width=200 height=50
      else:
        text "Home"
"#,
    )
    .unwrap();
    fs::write(dir.join("module.contract"),"module:\n  async recordLink(value: string) -> string\n  view entry-view:\n    prop value: string\n    event arrived(value: string)\n").unwrap();
    fs::write(dir.join(platform).join("Entry.swift"), r#"import Foundation
import ExactAppModules
import struct ExactModules.CallContext

final class Entry: LocalEntry_EntryView {
  private let box = ExactNativeView(frame: .zero)
  override var view: ExactNativeView { box }
  override func update(_ props: Props) throws { try emitArrived(props.value) }
}
final class EntryModule: ExactModule {
  override class var views: [String: ExactNativeFactory] {
    [Entry.tag: Entry.factory { _, events in Entry(events: events) }]
  }
  func recordLink(context: CallContext, args: LocalEntry_RecordLinkArgs) async throws -> String {
    let schemes = (Bundle.main.object(forInfoDictionaryKey: "CFBundleURLTypes") as! [[String:Any]])
      .flatMap { $0["CFBundleURLSchemes"] as? [String] ?? [] }
    let ok = schemes.contains("sample") && !context.userActivation && args.value == "sample://p/abc"
    #if os(macOS)
    let report = URL(fileURLWithPath: ProcessInfo.processInfo.environment["EXACT_TEST_RESULT"]!)
    #else
    let report = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0].appendingPathComponent("result")
    #endif
    try (ok ? "visible" : args.value).write(to: report, atomically: true, encoding: .utf8)
    return args.value
  }
}
"#).unwrap();
}
