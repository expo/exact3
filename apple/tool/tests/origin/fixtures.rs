use exact_apple_tool::{root, Result};
use std::{fs, path::PathBuf};

pub const CASES: &[&str] = &[
    "counted",
    "lost-wake",
    "lost-wake-without-deadline",
    "retired-callback",
    "uncertified-ready",
    "main-thread-open",
    "excess-drains",
    "late-drain-mark",
    "visible-before-ready",
    "stale-viewport",
    "busy-timer-only",
    "busy-without-limit",
    "no-later-retry",
    "duplicate-retry-actions",
    "combined-refusal",
];

fn change(source: &mut String, at: &str, to: &str) -> Result<()> {
    let count = source.matches(at).count();
    if count != 1 {
        return Err(format!("origin probe expected one anchor {at:?}, found {count}").into());
    }
    *source = source.replacen(at, to, 1);
    Ok(())
}

pub fn source(case: &str) -> Result<String> {
    let file = root().join("apple/swift/OriginStartup.swift");
    let mut source = fs::read_to_string(file).map_err(|e| e.to_string())?;
    let lost = case.starts_with("lost-wake");
    let early = case == "uncertified-ready";
    let edit = "        host.open(\"exact3:///\", launching: true)";
    if case == "withheld-covering-reads" {
        // A presenter that never acknowledges is unqualified: Collecting::acknowledge in engine/interim/origin/src/lib.rs needs a typed receipt through engine/api/src/collections.rs to Runner::origin_answer in runner/src/runner/origin/answers.rs.
        change(
            &mut source,
            edit,
            &format!("        exact_origin_probe_hold_covering_reads(session, true)\n{edit}"),
        )?;
    }
    if case == "other-directory" {
        change(
            &mut source,
            r#"support.appendingPathComponent("Origin").path"#,
            r#"support.appendingPathComponent("AlternateOrigin").path"#,
        )?;
    }
    if case == "counted" || case == "background-edit" {
        let pump = "      exact_origin_session_pump(raw)";
        change(
            &mut source,
            pump,
            &format!("{pump}\n      originStartupWitness(self, \"pumped\")"),
        )?;
    }
    if case == "counted" {
        change(
            &mut source,
            r#"support.appendingPathComponent("Origin").path"#,
            r#"support.appendingPathComponent(originSampleDirectory()).path"#,
        )?;
        source.push_str(
            r#"
private func originSampleDirectory() -> String {
  if CommandLine.arguments.contains("--origin-order-reuse") { return "OriginOrder" }
  guard let sample = argument("--origin-sample"), let group = Int(sample), (1...4).contains(group)
  else { return "Origin" }
  return "OriginSample-\(group)"
}
"#,
        );
    }
    if case == "late-drain-mark" {
        change(
            &mut source,
            "      let attempt = self.pending.withLock { state -> Int? in
        state.queued = false",
            "      defer { self.pending.withLock { $0.queued = false } }
      let attempt = self.pending.withLock { state -> Int? in",
        )?;
    }
    if case == "stale-viewport" {
        change(
            &mut source,
            "        let changed = ",
            "        let changed = false && (",
        )?;
        change(
            &mut source,
            "font != openingViewport.font
",
            "font != openingViewport.font)
",
        )?;
    }
    if case == "busy-timer-only" {
        change(
            &mut source,
            "      retryAutomatically(token)",
            "      pump(token)",
        )?;
    }
    if case == "busy-without-limit" {
        change(&mut source, " && !usedAutomaticRetry", "")?;
    }
    if case == "no-later-retry" {
        change(
            &mut source,
            "if mounted == nil && (retry == ExactOriginLater",
            "if attempt == 1 && mounted == nil && (retry == ExactOriginLater",
        )?;
    }
    if case == "duplicate-retry-actions" {
        change(
            &mut source,
            "    retryButton.removeAction(identifiedBy: action, for: .touchUpInside)
",
            "",
        )?;
        // Different identifiers keep both actions attached.
        change(
            &mut source,
            r#"UIAction.Identifier("origin.retry")"#,
            r#"UIAction.Identifier("origin.retry.\(token)")"#,
        )?;
    }
    if case == "combined-refusal" {
        change(
            &mut source,
            "    label.text = message",
            "    label.text = nil",
        )?;
        change(
            &mut source,
            r#"retryButton.setTitle("Retry", for: .normal)"#,
            r#"retryButton.setTitle(message + "\n\nRetry", for: .normal)"#,
        )?;
    }
    if case == "visible-before-ready" {
        change(
            &mut source,
            r#"        originStartupWitness(self, "ready")"#,
            r#"        waitingMarker?.removeFromSuperview()
        originStartupWitness(self, "ready")"#,
        )?;
    }
    let mark = "  private let pending = OSAllocatedUnfairLock(";
    change(
        &mut source,
        mark,
        &format!("  fileprivate let probe = OriginDispatchProbe()\n{mark}"),
    )?;
    let report = "  func signal(_ attempt: Int) {";
    change(
        &mut source,
        report,
        &format!(
            "{report}\n    let report = probe.report()\n    defer {{ probe.completed() }}\n{}",
            if lost {
                "    if report == 2 { return }"
            } else {
                "    _ = report"
            }
        ),
    )?;
    let enqueue = "    guard enqueue else { return }\n    DispatchQueue.main.async {";
    change(
        &mut source,
        enqueue,
        "    guard enqueue else { return }\n    probe.enqueue()\n    DispatchQueue.main.async {\n      self.probe.dequeue()",
    )?;
    if case == "excess-drains" {
        let enqueue = "    probe.enqueue()";
        change(
            &mut source,
            enqueue,
            "    probe.enqueue()\n    DispatchQueue.main.async {\n      self.probe.dequeue()\n      self.drain(attempt)\n    }\n    probe.enqueue()",
        )?;
    }
    let owner = "  var window: UIWindow?";
    change(
        &mut source,
        owner,
        &format!(
            "{owner}\n  private var lastStore = ExactOriginProbe()\n  private var starts = 0\n  private var waitingMarker: UIView?\n  private var extraDrain: Int?\n  private var busyTimerFirings = 0\n  private var deadlineFirings = 0\n  private var stalePumps = 0"
        ),
    )?;
    let begin = "    attempt = wake.advance()";
    change(&mut source, begin, &format!("{begin}\n    starts += 1"))?;
    let first = "      pump(attempt)";
    let preparation = if lost {
        "      exact_origin_probe_hold_open(start!, true)\n"
    } else if early {
        "      originStartupWitness(self, \"ready\")\n"
    } else if case == "main-thread-open" {
        "      exact_origin_probe_open_main(start!, support.appendingPathComponent(\"Origin\").path)\n"
    } else {
        "      if CommandLine.arguments.contains(\"--origin-coalescing\") || CommandLine.arguments.contains(\"--origin-waiting\") { exact_origin_probe_hold_open(start!, true) }\n"
    };
    change(&mut source, first, &format!("{preparation}{first}"))?;
    if case == "visible-before-ready" {
        change(
            &mut source,
            first,
            "      let marker = UILabel(frame: CGRect(x: 0, y: 80, width: 200, height: 60))
      marker.text = \"Opening…\"
      view.addSubview(marker)
      waitingMarker = marker
      pump(attempt)",
        )?;
    }
    let refusal = "        let message = String(cString: exact_origin_message(start))";
    change(
        &mut source,
        refusal,
        &format!("{refusal}\n        exact_origin_probe_attempt(start, &lastStore)"),
    )?;
    let busy_timer =
        "      let timer = DispatchWorkItem { [weak self] in self?.retryAutomatically(token) }";
    change(
        &mut source,
        busy_timer,
        "      let timer = DispatchWorkItem { [weak self] in
        guard let self, token == self.attempt else { return }
        self.busyTimerFirings += 1
        self.retryAutomatically(token)
      }",
    )?;
    let guard = "  private func pump(_ token: Int) {\n    guard token == attempt else { return }";
    let keep = if case == "retired-callback" {
        "  private func pump(_ token: Int) {"
    } else {
        guard
    };
    change(
        &mut source,
        guard,
        &format!("{keep}\n    if attempt < 0 {{ stalePumps += 1 }}"),
    )?;
    let wake = "  private lazy var wake = OriginWake { [weak self] in self?.woke($0) }";
    if lost {
        change(
            &mut source,
            wake,
            "  private lazy var wake = OriginWake { [weak self] token in
    guard let self else { return }
    self.woke(token)
    if let start = self.start { exact_origin_probe_hold_open(start, false) }
  }",
        )?;
    } else {
        change(
            &mut source,
            wake,
            "  private lazy var wake = OriginWake { [weak self] in self?.probeWake($0) }",
        )?;
    }
    let timer = "        let work = DispatchWorkItem { [weak self] in self?.pump(token) }";
    change(
        &mut source,
        timer,
        "        let work = DispatchWorkItem { [weak self] in\n          guard let self, token == self.attempt else { return }\n          self.deadlineFirings += 1\n          self.pump(token)\n        }",
    )?;
    if case == "lost-wake-without-deadline" {
        change(
            &mut source,
            "        DispatchQueue.main.asyncAfter(\n          deadline: .now() + .nanoseconds(Int(exact_origin_deadline_ns(start))), execute: work)",
            "        _ = work",
        )?;
    }
    source.push_str(include_str!("Probe.swift"));
    source.push_str(if case == "drop-last-character" {
        r#"
@MainActor func originProbeDraft(_ app: SessionView, _ draft: UITextField) {
  draft.removeTarget(app, action: #selector(SessionView.edit(_:)), for: .editingChanged)
  draft.addAction(UIAction { [weak app, weak draft] _ in
    guard let app, let draft else { return }
    draft.text = String((draft.text ?? "").dropLast())
    app.edit(draft)
  }, for: .editingChanged)
}
"#
    } else {
        "\n@MainActor func originProbeDraft(_ app: SessionView, _ draft: UITextField) {}\n"
    });
    source.push_str(if case == "background-edit" {
        r#"
@MainActor func originProbeTouch(_ app: SessionView, _ name: String) {
  if name == "save", let session = app.session {
    exact_origin_probe_hold_edit(session, true)
  }
}
@MainActor func originProbeBackground(_ app: SessionView) {
  if CommandLine.arguments.contains("--origin-background-ack"), let session = app.session {
    exact_origin_probe_hold_edit(session, false)
  }
}
"#
    } else if case == "withheld-covering-reads" {
        r#"
@MainActor func originProbeTouch(_ app: SessionView, _ name: String) {}
@MainActor func originProbeBackground(_ app: SessionView) {
  if let session = app.session {
    exact_origin_probe_hold_covering_reads(session, false)
  }
}
"#
    } else if case == "edit-store-on-main" {
        r#"
@MainActor func originProbeTouch(_ app: SessionView, _ name: String) {
  guard name == "add", let session = app.session else { return }
  let support = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
  let path = support.appendingPathComponent("Origin").path
  path.withCString { exact_origin_probe_store_on_edit(session, $0) }
}
@MainActor func originProbeBackground(_ app: SessionView) {}
"#
    } else {
        "\n@MainActor func originProbeTouch(_ app: SessionView, _ name: String) {}\n@MainActor func originProbeBackground(_ app: SessionView) {}\n"
    });
    Ok(source)
}

pub fn stage(case: &str) -> Result<PathBuf> {
    let source = source(case)?;
    let directory = root().join(format!("target/origin-probe/{case}"));
    fs::create_dir_all(&directory).map_err(|error| error.to_string())?;
    let file = directory.join("OriginStartup.swift");
    fs::write(&file, source).map_err(|error| error.to_string())?;
    Ok(file)
}
