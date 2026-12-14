//! Native alert and sheet presentation, authored actions, and the resident session's input.
#[path = "alerts/action_duplicates.rs"]
mod action_duplicates;
#[path = "navigation/applier_helpers.rs"]
mod applier_helpers;
#[path = "../../../tools/browser/cargo.rs"]
mod tools;
use exact_apple_tool::{
    build::{self, Options},
    root,
    simulator::Simulator,
    Result,
};
use std::fs;
#[test]
fn alert_fixture_selects_native_presentation() {
    let plan = contract::compile_path(&root().join("apps/apple-alerts/app.contract")).unwrap();
    assert!(exact_apple_tool::selection::alerts(&plan));
}
#[test]
#[ignore = "presents native alerts and sheets on a dedicated simulator"]
fn alerts_equal_independent_controllers_and_actions_return_through_the_door() -> Result<()> {
    build::prebuild(true)?;
    run(true)?;
    run(false)
}
fn run(development: bool) -> Result<()> {
    let product = build::build_app(
        Options {
            simulator: true,
            development,
            reference: false,
        },
        "apple-alerts",
    )?;
    let mut device = Simulator::named(&format!("native-alerts-{}", std::process::id()))?;
    let result = (|| -> Result<()> {
        device.install(&product)?;
        let development_seeds = [
            "control",
            "alert-title",
            "alert-message",
            "alert-action-style",
            "alert-loses-action",
            "alert-keeps-open",
            "sheet-not-sheet",
            "alert-handler-before-dismiss",
            "stale-generation-accepted",
            "cancel-request-ignored",
            "alert-press-before-dismissal",
            "alert-keeps-action-update",
            "disabled-update",
            "retired-alert-handler",
        ];
        let seeds = if development {
            &development_seeds[..]
        } else {
            &[
                "control",
                "alert-press-before-dismissal",
                "retired-alert-handler",
            ][..]
        };
        for &seed in seeds {
            let report = device.documents(&product)?.join("alerts.json");
            let _ = fs::remove_file(&report);
            let disabled = seed == "disabled-update";
            let applier_seed = if disabled { "control" } else { seed };
            let mut args = vec!["--alerts-suite", "--applier-seed", applier_seed];
            if disabled {
                args.push("--alerts-disabled-update");
            }
            if seed == "retired-alert-handler" {
                args.push("--retired-alert-handler");
            }
            let pid = device.start(&product, &args)?;
            let row = device.tree(&product, "alerts.json", pid);
            device.stop(pid)?;
            let row = row?;
            let failures = row["failures"].as_array().ok_or("missing failures")?;
            if seed == "control" || seed == "disabled-update" {
                assert!(failures.is_empty(), "{row}");
            } else if seed == "alert-press-before-dismissal" {
                assert!(
                    failures
                        .iter()
                        .any(|failure| failure == "stage 11 hittable Open alert"),
                    "{seed} escaped: {row}"
                );
            } else if seed == "alert-keeps-action-update" {
                assert!(
                    failures.iter().any(|failure| failure.as_str()
                        == Some("stage 14 live action update refused by name, got no refusal")),
                    "{seed} escaped: {row}"
                );
            } else if seed == "retired-alert-handler" {
                assert!(
                    failures.iter().any(|failure| failure
                        == "stage 3 retired alert action dispatched to the replacement"),
                    "{seed} escaped: {row}"
                );
            } else {
                assert!(!failures.is_empty(), "{seed} escaped: {row}");
            }
            eprintln!(
                "{seed}: {} comparisons; {} refusals",
                row["comparisons"],
                failures.len()
            );
        }
        Ok(())
    })();
    let deleted = device.delete();
    result?;
    deleted
}

#[test]
#[ignore = "drives alert actions and presentation waits through the real CLI on its own simulator"]
fn resident_alert_press_show_and_presented_wait() -> Result<()> {
    use serde_json::{json, Value};
    use std::{path::Path, process::Command};
    fn command(app: &Path, words: &[&str]) -> Value {
        let output = Command::new(tools::tool(
            &root(),
            "exact",
            &["-p", "exact-cli", "--bins"],
        ))
        .args(words)
        .arg("--json")
        .current_dir(app)
        .output()
        .unwrap();
        let value: Value = serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|_| panic!("{words:?}: {}", String::from_utf8_lossy(&output.stderr)));
        eprintln!("{words:?}: {}", value["result"]);
        assert!(
            output.status.success() && value["verdict"] == "pass",
            "{words:?}: {value}"
        );
        value
    }
    struct Closing(std::path::PathBuf);
    impl Drop for Closing {
        fn drop(&mut self) {
            for words in [["close", "ios"].as_slice(), ["close"].as_slice()] {
                let _ = Command::new(tools::tool(
                    &root(),
                    "exact",
                    &["-p", "exact-cli", "--bins"],
                ))
                .args(words)
                .arg("--json")
                .current_dir(&self.0)
                .output();
            }
        }
    }
    fn lease(path: &Path) -> Option<Value> {
        for entry in fs::read_dir(path).ok()?.flatten() {
            let p = entry.path();
            if p.file_name()?.to_str()? == "lease.json" {
                return serde_json::from_slice(&fs::read(p).ok()?).ok();
            }
            if p.is_dir() {
                if let Some(v) = lease(&p) {
                    return Some(v);
                }
            }
        }
        None
    }
    let _ = tools::tool(&root(), "exact", &["-p", "exact-cli", "--bins"]);
    let app = root().join(format!("target/alert-cli-{}", std::process::id()));
    fs::create_dir_all(&app).map_err(|e| e.to_string())?;
    for file in ["app.contract", "app.json"] {
        fs::copy(root().join("apps/apple-alerts").join(file), app.join(file))
            .map_err(|e| e.to_string())?;
    }
    let closing = Closing(app.clone());
    command(&app, &["open", "/"]);
    command(&app, &["open", "ios", "/"]);
    let held = lease(&app.join(".exact")).expect("one owned simulator lease");
    fs::write(
        app.join("owned-device.json"),
        serde_json::to_vec(&held).unwrap(),
    )
    .map_err(|e| e.to_string())?;
    let device = held["device"].as_str().unwrap().to_string();
    for (action, state) in [("remove", "remove|1"), ("cancel", "remove|2")] {
        command(&app, &["press", "ios", "open"]);
        command(&app, &["wait", "ios", "--presented", "--within", "3000"]);
        let shown = command(&app, &["show", "ios", "alert"]);
        assert_eq!(
            shown["result"]["texts"],
            json!([
                "Remove item?",
                "This cannot be undone.",
                "Cancel",
                "Keep",
                "Remove"
            ]),
            "{shown}"
        );
        let pressed = command(&app, &["press", "ios", action]);
        assert_eq!(pressed["result"]["through"], "platform", "{pressed}");
        command(&app, &["wait", "ios", "--presented", "--within", "3000"]);
        let shown = command(&app, &["show", "ios", "state"]);
        assert_eq!(shown["result"]["texts"], json!([state]), "{shown}");
        let hidden = command(&app, &["show", "ios"]);
        let texts = hidden["result"]["texts"]
            .as_array()
            .expect("platform screen texts");
        assert!(
            !texts.iter().any(|t| t == "Remove item?"
                || t == "This cannot be undone."
                || t == "Cancel"
                || t == "Remove"),
            "dismissed alert remains visible: {hidden}"
        );
    }
    command(&app, &["close", "ios"]);
    command(&app, &["close"]);
    drop(closing);
    let registry = exact_session_host::lease::Registry::machine().map_err(|e| e.to_string())?;
    assert!(
        !registry
            .list()
            .map_err(|e| e.to_string())?
            .iter()
            .any(|l| l.alive && l.holder.session == held["holder"].as_str().unwrap()),
        "the CLI retains its lease"
    );
    // A shared pool can retain an idle device while another host lives. Cleanup needs a new claim.
    let resource = format!("simulator:pool:{device}");
    match registry.claim(
        &resource,
        exact_session_host::lease::Holder::current("alert-cleanup", &app)
            .map_err(|e| e.to_string())?,
        None,
    ) {
        Ok(_claim) => {
            let list = exact_apple_tool::run(
                "xcrun",
                &exact_apple_tool::strings(&["simctl", "list", "devices", "-j"]),
            )?;
            let list: Value = serde_json::from_str(&list).unwrap();
            if let Some(d) = list["devices"]
                .as_object()
                .unwrap()
                .values()
                .flat_map(|r| r.as_array().unwrap())
                .find(|d| d["udid"] == device)
            {
                assert!(d["name"]
                    .as_str()
                    .unwrap()
                    .starts_with("exact3-session-pool-v1-"));
                if d["state"] == "Booted" {
                    exact_apple_tool::run(
                        "xcrun",
                        &exact_apple_tool::strings(&["simctl", "shutdown", &device]),
                    )?;
                }
                exact_apple_tool::run(
                    "xcrun",
                    &exact_apple_tool::strings(&["simctl", "delete", &device]),
                )?;
            }
            let after = exact_apple_tool::run(
                "xcrun",
                &exact_apple_tool::strings(&["simctl", "list", "devices", "-j"]),
            )?;
            assert!(
                !after.contains(&device),
                "cleanup retains the owned simulator"
            );
            eprintln!("CLI: authored events, presented waits and lease release pass; its idle simulator is deleted under a cleanup claim");
        }
        Err(error) => {
            assert!(
                registry
                    .list()
                    .map_err(|e| e.to_string())?
                    .iter()
                    .any(|l| l.resource == resource && l.alive),
                "{error}"
            );
            eprintln!("CLI: its lease is released; another live holder owns the pooled device");
        }
    }
    Ok(())
}

#[test]
#[ignore = "exercises DialogHost stacked retirement, non-DIALOG_COMMANDS close, and deferredRetirements on a simulator"]
fn dialog_host_stacked_retirement_close_and_deferred_flush() -> Result<()> {
    let dir = root()
        .join("target/dialog-host-probe")
        .join(format!("{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    fs::write(dir.join("Scene.h"), exact_scene::NATIVE_C_HEADER).map_err(|e| e.to_string())?;
    fs::write(dir.join("SceneReader.swift"), exact_scene::NATIVE_SWIFT)
        .map_err(|e| e.to_string())?;

    let bridge_h = r#"#pragma once
#define NATIVE_HINTS 1
#include "Session.h"
void dialog_probe_set_decision(uint64_t request, uint32_t node, uint32_t generation, uint32_t allowed);
"#;
    let stubs_c = r#"#include <stdlib.h>
#include <stdint.h>
#include <stdbool.h>
#include "DialogProbe.h"

static ExactSceneNativeDecision g_decision = {0};
static bool g_has_decision = false;

void dialog_probe_set_decision(uint64_t request, uint32_t node, uint32_t generation, uint32_t allowed) {
    g_decision.request = request;
    g_decision.node = node;
    g_decision.generation = generation;
    g_decision.allowed = allowed;
    g_has_decision = true;
}

bool exact_session_native_decision(void *s, ExactSceneNativeDecision *out) {
    (void)s;
    if (!g_has_decision) return false;
    *out = g_decision;
    return true;
}
const uint8_t *exact_snapshot_side_text(const void *s, uint32_t t, uint64_t k, size_t *n) {
    (void)s; (void)t; (void)k; *n = 0; return (const uint8_t *)"";
}
"#;

    let swift_probe = r#"import UIKit

func argument(_ name: String) -> String? { nil }
func stringBytes(_ read: (UnsafeMutablePointer<Int>) -> UnsafePointer<UInt8>?) -> String {
    var count = 0
    return String(decoding: UnsafeBufferPointer(start: read(&count), count: count), as: UTF8.self)
}
struct NativeTarget { var target: ExactSceneTarget }

final class Snapshot {
    let raw = UnsafeMutableRawPointer.allocate(byteCount: 1, alignment: 1)
    deinit { raw.deallocate() }
    var header = ExactSceneHeader(session: 1, revision: 1, base: 0, tables: 0, schema: 1, generation: 2, whole: 1, roots: 0)
    var activeNodes: Set<UInt32> = [1, 2]
    var generations: [UInt32: UInt32] = [1: 1, 2: 1, 3: 1]
    var all: [UInt32] { Array(activeNodes).sorted() }
    var entries: [ExactSceneEntry] { [] }
    func subtree(_ roots: [UInt32]) -> [UInt32] { roots.filter { activeNodes.contains($0) } }
    func node(_ id: UInt32) -> ExactSceneNode? {
        guard let gen = generations[id], activeNodes.contains(id) else { return nil }
        return ExactSceneNode(node: id, generation: gen, kind: SceneKind.box.rawValue, flags: 0, x: 0, y: 0, width: 280, height: 220, children_offset: 0, children_count: 0)
    }
    func name(_ id: UInt32) -> String { "Dialog \(id)" }
    func text(_ id: UInt32) -> String { "Dialog \(id)" }
    func inert(_ id: UInt32) -> Bool { !activeNodes.contains(id) }
    func nativeTarget(_ id: UInt32) -> NativeTarget? {
        guard let n = node(id) else { return nil }
        return NativeTarget(target: ExactSceneTarget(revision: header.revision, node: id, generation: n.generation))
    }
    func row<T>(_ id: UInt32, _ table: SceneTable) -> T? {
        guard table == .dialog, activeNodes.contains(id), T.self == ExactSceneDialog.self else { return nil }
        let d = ExactSceneDialog(node: id, kind: 1, commanded: 1, closedby: 1, title_offset: 0, title_count: 0)
        return d as? T
    }
}

final class SceneContent: UIView { weak var host: SessionView? }
extension DialogHost {
    func allowsRetiredAlertHandler() -> Bool { false }
    func auditDialogDetached(_ host: SessionView) {}
    func auditDialogInnerCover(_ content: SceneContent) {}
    func auditDialogFocus(_ phase: String, _ labels: [String]) {}
}

var reportedStacks: [[UInt32]] = []
var queuedDialogCommands: [(UInt32, Bool)] = []
#if DIALOG_COMMANDS
func takeDialogCommands(_ s: UnsafeMutableRawPointer, _ ack: UnsafePointer<ExactSceneAcknowledgement>, _ ctx: UnsafeMutableRawPointer?, _ recv: @convention(c) (UnsafeMutableRawPointer?, UInt32, Bool) -> Void) -> Bool {
    let pending = queuedDialogCommands; queuedDialogCommands.removeAll()
    for (node, opens) in pending { recv(ctx, node, opens) }
    return true
}
func publishDialogStack(_ s: UnsafeMutableRawPointer, _ ptr: UnsafePointer<UInt32>?, _ count: Int) {
    if let ptr, count > 0 { reportedStacks.append(Array(UnsafeBufferPointer(start: ptr, count: count))) }
    else { reportedStacks.append([]) }
}
#endif

final class SessionView: UIView {
    var session: UnsafeMutableRawPointer? = UnsafeMutableRawPointer.allocate(byteCount: 1, alignment: 1)
    var snapshot: Snapshot? = Snapshot()
    var views: [UInt32: UIView] = [:]
    var departingLayers = Set<CALayer>()
    var work: [String: [UInt32]] = [:]
    var events: [(UInt32, SceneNativeEvent)] = []
    var refusals: [String] = []
    var operationWork: [String: Int] = [:]
    var revisionWork: [String: [UInt32]] = [:]
    lazy var dialogues = DialogHost(self)
    func seeded(_ name: String) -> Bool { false }
    func worked(_ kind: String, _ id: UInt32) { work[kind, default: []].append(id) }
    func refuse(_ msg: String) { refusals.append(msg) }
    @discardableResult func nativeInput(_ input: NativeTarget, _ kind: SceneNativeEvent, request: UInt64 = 0, value: String = "", reportError: Bool = true) -> Bool {
        events.append((input.target.node, kind))
        return true
    }
}

func runChecks(_ controller: UIViewController, done: @escaping ([String]) -> Void) {
    var failures: [String] = []
    func check(_ cond: Bool, _ msg: String) { if !cond { failures.append(msg) } }

    let host = SessionView(frame: controller.view.bounds)
    controller.view.addSubview(host)
    let d = host.dialogues

    var steps: [() -> Void] = []
#if DIALOG_COMMANDS
    // Case 1: Retiring lower dialog A while upper B stays active unwinds B, reports [], posts Close(B), and allows reopening B.
    steps.append {
        host.snapshot!.activeNodes = [1, 2]
        d.refresh(replaced: [])
        d.show(1)
    }
    steps.append {
        check(d.controllers[1]?.presentingViewController != nil, "case1: A not presented")
        d.show(2)
    }
    steps.append {
        check(d.controllers[2]?.presentingViewController != nil, "case1: B not presented")
        host.events.removeAll(); reportedStacks.removeAll()
        host.snapshot!.activeNodes = [2]
        d.refresh(replaced: [])
        d.publishRetiredStack()
    }
    steps.append {
        check(d.controllers[2]?.presentingViewController == nil, "case1: B still presented after A retired")
        check(reportedStacks.last == [], "case1: reported stack not empty after A retired: \(reportedStacks)")
        check(host.events.contains(where: { $0.0 == 2 && $0.1 == .close }), "case1: missing Close(B): \(host.events)")
        d.show(2)
    }
    steps.append {
        check(d.controllers[2]?.presentingViewController != nil, "case1: B could not reopen after A retired")
        check(reportedStacks.last == [2], "case1: B reopen did not report [2]: \(reportedStacks)")
        d.close(2)
    }

    // Case 3: Retiring pending dialog A alongside upper B clears pending and flushes deferredRetirements immediately.
    steps.append {
        host.snapshot!.activeNodes = [1, 2]
        d.refresh(replaced: [])
        d.show(1)
    }
    steps.append { d.show(2) }
    steps.append {
        check(d.controllers[2]?.presentingViewController != nil, "case3: B not presented")
        host.events.removeAll(); host.work.removeAll()
        d.requestClose(1)
        check(d.pending?.1 == 1, "case3: pending not set to A")
        d.refresh(replaced: [1, 2])
        check(d.pending == nil, "case3: pending was not cleared")
        let deferred = host.work["dialog-retirement-deferred"] ?? []
        let posted = host.work["dialog-retirement-post"] ?? []
        check(deferred == [2], "case3: expected B deferred once, got \(deferred)")
        check(posted == [2, 1], "case3: deferred B was not flushed before A: \(posted)")
        check(host.events.filter({ $0.1 == .close }).map(\.0) == [2, 1], "case3: expected Close for [2, 1], got \(host.events)")
    }

    // Case 4: Pending requestClose(B) when lower A retires: even if cancel rejects (allowed=0), cascaded B unwinds and flushes A.
    steps.append {
        host.snapshot!.activeNodes = [1, 2]
        d.refresh(replaced: [])
        d.show(1)
    }
    steps.append { d.show(2) }
    steps.append {
        check(d.controllers[2]?.presentingViewController != nil, "case4: B not presented")
        host.events.removeAll(); host.work.removeAll(); reportedStacks.removeAll()
        d.requestClose(2)
        let req = d.request
        dialog_probe_set_decision(req, 2, 1, 0)
        host.snapshot!.activeNodes = [2]
        d.refresh(replaced: [])
    }
    steps.append {
        check(d.pending == nil, "case4: pending not cleared")
        check(host.work["dialog-retirement-deferred"] == [1], "case4: expected only A deferred, got \(String(describing: host.work["dialog-retirement-deferred"]))")
        check(host.work["dialog-retirement-post"] == [1], "case4: expected only A retirement-post, got \(String(describing: host.work["dialog-retirement-post"]))")
        check(host.events.contains(where: { $0.0 == 2 && $0.1 == .close }), "case4: cascaded B did not post Close(B)")
        check(reportedStacks.last == [], "case4: stack not empty after cascaded B close: \(reportedStacks)")
    }

    // Case 5: Out-of-band UIKit cascading dismissal reconciles presented state in true reverse
    // presentation order (present 2 then 1 above it -> Close [1, 2]), publishes [] with no show,
    // ignores stale requestClose, and allows ShowModal(1) via acknowledge to reopen A (LLP 1194 D1.3).
    steps.append {
        host.snapshot!.activeNodes = [1, 2, 3]
        d.refresh(replaced: [])
        d.show(2)
    }
    steps.append { d.show(1) }
    steps.append {
        check(d.controllers[1]?.presentingViewController != nil, "case5: A above B not presented")
        reportedStacks.removeAll(); host.events.removeAll()
        d.controllers[2]?.presentingViewController?.dismiss(animated: false)
    }
    steps.append {
        var ack = ExactSceneAcknowledgement(session: 1, revision: 1, generation: 2)
        queuedDialogCommands = []
        check(d.acknowledge(host.session!, &ack), "case5: empty acknowledge failed")
        check(reportedStacks.last == [], "case5: empty acknowledge did not publish [] after out-of-band dismiss: \(reportedStacks)")
        let closedOrder = host.events.filter({ $0.1 == .close }).map(\.0)
        check(closedOrder == [1, 2], "case5: expected reverse presentation order Close [1, 2], got \(closedOrder)")
        d.requestClose(1)
        check(d.pending == nil, "case5: requestClose started for detached dialog 1")
        queuedDialogCommands = [(1, true)]
        check(d.acknowledge(host.session!, &ack), "case5: reopen acknowledge failed")
    }
    steps.append {
        check(d.controllers[1]?.presentingViewController != nil, "case5: ShowModal(1) failed to reopen after out-of-band dismiss")
        check(reportedStacks.last == [1], "case5: reopened stack expected [1], got \(reportedStacks)")
        // Case 6: Covered close still unwinds A and B through A's presenter even if B's view.tag is cleared.
        d.show(2)
    }
    steps.append {
        check(d.controllers[2]?.presentingViewController != nil, "case6: B not presented")
        d.controllers[2]?.view.tag = 0
        d.close(1)
    }
    steps.append {
        check(d.controllers[1]?.presentingViewController == nil, "case6: A left on screen after covered close with cleared tag")
        check(d.controllers[2]?.presentingViewController == nil, "case6: B left on screen after covered close with cleared tag")
        check(reportedStacks.last == [], "case6: expected empty stack after covered close, got \(reportedStacks)")
    }
#else
    // Case 2: Without DIALOG_COMMANDS, close(A) on stacked [A, B] dismisses both A and B through presenter.
    steps.append {
        host.snapshot!.activeNodes = [1, 2]
        d.refresh(replaced: [])
        d.show(1)
    }
    steps.append {
        check(d.controllers[1]?.presentingViewController != nil, "case2: A not presented")
        d.show(2)
    }
    steps.append {
        check(d.controllers[2]?.presentingViewController != nil, "case2: B not presented")
        host.events.removeAll()
        d.close(1)
    }
    steps.append {
        check(d.controllers[1]?.presentingViewController == nil, "case2: controllerA stuck on screen after close(A)")
        check(d.controllers[2]?.presentingViewController == nil, "case2: controllerB stuck on screen after close(A)")
        check(host.events.filter({ $0.1 == .close }).map(\.0) == [2, 1], "case2: expected Close for [2, 1], got \(host.events)")
    }
#endif

    func runStep(_ index: Int) {
        guard index < steps.count else { done(failures); return }
        var cur: UIViewController? = controller
        var animating = d.moving
        while let p = cur?.presentedViewController {
            if p.isBeingPresented || p.isBeingDismissed { animating = true }
            cur = p
        }
        if animating {
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.02) { runStep(index) }
            return
        }
        steps[index]()
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.08) { runStep(index + 1) }
    }
    runStep(0)
}

@main final class AppDelegate: UIResponder, UIApplicationDelegate {
    func application(_ app: UIApplication, configurationForConnecting s: UISceneSession, options: UIScene.ConnectionOptions) -> UISceneConfiguration {
        let cfg = UISceneConfiguration(name: "Exact", sessionRole: s.role)
        cfg.delegateClass = SceneDelegate.self
        return cfg
    }
}
final class SceneDelegate: UIResponder, UIWindowSceneDelegate {
    var window: UIWindow?
    func scene(_ scene: UIScene, willConnectTo session: UISceneSession, options: UIScene.ConnectionOptions) {
        guard let ws = scene as? UIWindowScene else { return }
        let vc = UIViewController()
        vc.view.backgroundColor = .systemBackground
        let w = UIWindow(windowScene: ws)
        w.rootViewController = vc
        self.window = w
        w.makeKeyAndVisible()
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.1) {
            runChecks(vc) { failures in
                let docs = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
                let data = try! JSONSerialization.data(withJSONObject: ["failures": failures])
                try! data.write(to: docs.appendingPathComponent("result.json"), options: .atomic)
            }
        }
    }
}
"#;

    fs::write(dir.join("DialogProbe.h"), bridge_h).map_err(|e| e.to_string())?;
    fs::write(dir.join("stubs.c"), stubs_c).map_err(|e| e.to_string())?;
    fs::write(dir.join("ProbeApp.swift"), swift_probe).map_err(|e| e.to_string())?;

    let sdk = exact_apple_tool::sdk_tool(
        "xcrun",
        &exact_apple_tool::strings(&["--sdk", "iphonesimulator", "--show-sdk-path"]),
    )?;
    let triple = "arm64-apple-ios16.0-simulator";
    let stub_obj = dir.join("stubs.o");
    exact_apple_tool::run(
        "xcrun",
        &[
            "clang".into(),
            "-isysroot".into(),
            sdk.clone(),
            "-target".into(),
            triple.into(),
            "-c".into(),
            dir.join("stubs.c").display().to_string(),
            "-I".into(),
            dir.display().to_string(),
            "-I".into(),
            root().join("apple/include").display().to_string(),
            "-o".into(),
            stub_obj.display().to_string(),
        ],
    )?;

    let mut device = Simulator::named(&format!("dialog-host-probe-{}", std::process::id()))?;
    let outcome = (|| -> Result<()> {
        for (variant, dialog_commands) in [("with-commands", true), ("without-commands", false)] {
            let bundle = dir.join(format!("DialogProbe-{variant}.app"));
            fs::create_dir_all(&bundle).map_err(|e| e.to_string())?;
            let id = format!("org.exact.dialog-probe.{variant}");
            let plist = format!(
                r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>DialogProbe</string>
<key>CFBundleIdentifier</key><string>{id}</string>
<key>CFBundleName</key><string>DialogProbe</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>1.0</string>
<key>CFBundleVersion</key><string>1</string>
<key>MinimumOSVersion</key><string>16.0</string><key>UIDeviceFamily</key><array><integer>1</integer><integer>2</integer></array>
<key>UILaunchScreen</key><dict/>
<key>UIApplicationSceneManifest</key><dict>
  <key>UIApplicationSupportsMultipleScenes</key><false/>
  <key>UISceneConfigurations</key><dict>
    <key>UIWindowSceneSessionRoleApplication</key><array><dict>
      <key>UISceneConfigurationName</key><string>Exact</string>
      <key>UISceneClassName</key><string>UIWindowScene</string>
      <key>UISceneDelegateClassName</key><string>Probe.SceneDelegate</string>
    </dict></array>
  </dict>
</dict>
</dict></plist>"#
            );
            fs::write(bundle.join("Info.plist"), plist).map_err(|e| e.to_string())?;
            let executable = bundle.join("DialogProbe");
            let mut args = vec![
                "swiftc".into(),
                "-sdk".into(),
                sdk.clone(),
                "-target".into(),
                triple.into(),
                "-swift-version".into(),
                "5".into(),
                "-module-name".into(),
                "Probe".into(),
                "-D".into(),
                "ALERTS".into(),
                "-D".into(),
                "DEVELOPMENT".into(),
            ];
            if dialog_commands {
                args.extend(["-D".into(), "DIALOG_COMMANDS".into()]);
            }
            let applier_src = fs::read_to_string(root().join("apple/swift/Applier.swift"))
                .map_err(|e| e.to_string())?;
            let anim_path = dir.join("AnimHelpers.swift");
            fs::write(
                &anim_path,
                applier_helpers::extract_applier_animation_helpers(&applier_src),
            )
            .map_err(|e| e.to_string())?;
            args.extend([
                "-import-objc-header".into(),
                dir.join("DialogProbe.h").display().to_string(),
                "-I".into(),
                dir.display().to_string(),
                "-I".into(),
                root().join("apple/include").display().to_string(),
                dir.join("SceneReader.swift").display().to_string(),
                anim_path.display().to_string(),
                root()
                    .join("apple/swift/Dialogs.swift")
                    .display()
                    .to_string(),
                dir.join("ProbeApp.swift").display().to_string(),
                stub_obj.display().to_string(),
                "-o".into(),
                executable.display().to_string(),
            ]);
            exact_apple_tool::run_swift(&args, &dir)?;
            exact_apple_tool::run(
                "/usr/bin/codesign",
                &[
                    "--force".into(),
                    "--sign".into(),
                    "-".into(),
                    bundle.display().to_string(),
                ],
            )?;
            let product = exact_apple_tool::build::Product {
                bundle: bundle.clone(),
                executable,
                identifier: id,
                executable_bytes: 0,
                bundle_bytes: 0,
                ledger: Default::default(),
            };
            device.install(&product)?;
            let _ = fs::remove_file(device.documents(&product)?.join("result.json"));
            let pid = device.start(&product, &[])?;
            let record = device.tree(&product, "result.json", pid);
            device.stop(pid)?;
            let record = record?;
            let failures = record["failures"].as_array().ok_or("missing failures")?;
            assert!(
                failures.is_empty(),
                "DialogHost probe ({variant}) failed: {failures:?}"
            );
            eprintln!("DialogHost probe ({variant}): OK");
        }
        Ok(())
    })();
    let deleted = device.delete();
    let _ = fs::remove_dir_all(&dir);
    outcome?;
    deleted
}
