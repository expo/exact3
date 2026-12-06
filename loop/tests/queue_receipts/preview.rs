use super::*;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

#[test]
fn stale_processor_readings_print_at_admission_and_stay_in_the_reused_verdict() {
    let fixture = LandingFixture::with_inputs(COUNTED_ROW, |_| {});
    fixture.write("app/src/lib.rs", "pub fn value() -> u8 { 2 }\n");
    fixture.commit(fixture.root());
    assert_eq!(fixture.qualify()["cost"]["units_run"], 1);
    let path = provenance_path(&fixture);
    let mut qualification: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let message =
        "app-check used 1501 ms processor time (declared 500 ms). Run scripts/gate measure app-check";
    for observed in [1500, 1501] {
        qualification["processor_confirmations"] = serde_json::json!([{
            "unit": "app-check", "observed_ms": observed, "measured_ms": 500, "budget_ms": 1000
        }]);
        fs::write(&path, serde_json::to_vec(&qualification).unwrap()).unwrap();
        let (output, verdict) = run_preview_message(&fixture, "The fixture qualifies.", true);
        assert!(output.status.success(), "{verdict}");
        assert_eq!(verdict["budget_misses"][0]["observed_ms"], observed);
        let expected = if observed == 1500 { "" } else { message };
        assert_eq!(String::from_utf8_lossy(&output.stderr).trim(), expected);
    }
    let output = fixture.output(
        &fixture.submit_root(),
        &["queue", "submit", "lane/fixture", "--message", "The fixture qualifies."],
        |_| {},
    );
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
    let verdict: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(verdict["cost"]["units_reused"], 1);
    assert_eq!(verdict["budget_misses"][0]["observed_ms"], 1501);
    let text = String::from_utf8_lossy(&output.stderr);
    assert_eq!(text.lines().count(), 1, "{text}");
    assert!(text.starts_with("landed: ") && text.contains("1 budget misses"), "{text}");
    assert_eq!(fixture.unit_executions(), 1);
}

#[test]
fn queue_check_reports_independent_refusals_in_one_verdict() {
    let fixture = LandingFixture::with_inputs(COUNTED_ROW, |_| {});
    fixture.add_owner(".gitattributes", "fixture");
    fixture.write(".gitattributes", "growth merge=union\n");
    fixture.write("growth", "base\n");
    let owners = fs::read_to_string(fixture.root().join("owners.toml")).unwrap();
    fixture.write(
        "owners.toml",
        &format!("{owners}[[owner]]\npath='growth'\nowner='fixture'\n[[owner]]\npath='app/left'\nowner='foreign'\n[[owner]]\npath='data/right'\nowner='foreign'\n"),
    );
    let base = fixture.commit(fixture.root());
    git(fixture.root(), &["update-ref", "refs/heads/main", &base]);
    let main = fixture.advance("growth", "main replaced the base\n");
    fixture.write("growth", "base\nlane appended\n");
    fixture.write("app/left", "left\n");
    fixture.write("data/right", "right\n");
    fixture.write("app/private.txt", "fixture-denied-text");
    fixture.commit(fixture.root());
    fixture.write("target/deny.txt", "fixture-private\tfixture-denied-text\n");

    fixture.write(
        "loop/tables/revision.toml",
        r#"[[generator]]
name = "fixture-marker"
command = ["sh", "-c", 'printf g >> "$EXACT_LOOP_FIXTURE_MARKER"']
outputs = ["app/src/lib.rs"]
"#,
    );
    fixture.commit(fixture.root());
    for admission in [false, true] {
        let before = PreviewState::read(&fixture);
        let (output, verdict) = run_preview_message(&fixture, "fixture-denied-text", admission);
        assert!(!output.status.success());
        assert_eq!(verdict["passed"], false, "{verdict}");
        assert_eq!(fixture.unit_executions(), 0, "a refused preview executed a command");
        let after = PreviewState::read(&fixture);
        if admission {
            assert_eq!(verdict["gate"]["not_run"], "admission only", "{verdict}");
            after.assert_admission_state(&before);
        } else {
            after.assert_after(&before, 0, true);
            let stopped = verdict["gate"]["not_run"].as_str().expect("units were not run");
            for kind in ["ownership", "merge-conflict", "message", "revision checks"] {
                assert!(stopped.contains(kind), "{verdict}");
            }
        }
        assert_independent_refusals(&verdict);
    }
    assert_eq!(git(fixture.root(), &["rev-parse", "main"]), main);
}

fn assert_independent_refusals(verdict: &serde_json::Value) {
    let failures = verdict["failures"].as_array().unwrap();
    assert_eq!(
        failures.iter().filter(|f| f["reason"].as_str().unwrap().starts_with("ownership:")).count(),
        2,
        "{verdict}"
    );
    for (path, reason) in [
        ("growth", "main changes base lines"),
        ("app/left", "ownership:"),
        ("data/right", "ownership:"),
    ] {
        assert!(
            failures.iter().any(|f| {
                let text = f["reason"].as_str().unwrap();
                text.contains(path) && text.contains(reason)
            }),
            "{verdict}"
        );
    }
    assert!(
        failures
            .iter()
            .any(|f| f["reason"].as_str().unwrap().starts_with("message: fixture-private")),
        "{verdict}"
    );
    let gate = &verdict["gate"];
    assert_eq!(gate["passed"], false, "{verdict}");
    assert_private_source(gate);
}

#[test]
fn each_preview_admission_refusal_stops_a_clean_gate() {
    for kind in ["ownership", "merge-conflict", "message"] {
        let fixture = LandingFixture::with_inputs(COUNTED_ROW, |_| {});
        let message = if kind == "message" {
            ["See issue ", "37"].concat()
        } else {
            "The fixture holds.".into()
        };
        match kind {
            "ownership" => {
                fixture.add_owner("app/src", "other");
                fixture.base_at_tip();
            }
            "merge-conflict" => {
                fixture.add_owner(".gitattributes", "fixture");
                fixture.add_owner("growth", "fixture");
                fixture.write(".gitattributes", "growth merge=union\n");
                fixture.write("growth", "base\n");
                fixture.base_at_tip();
                fixture.advance("growth", "main replaced the base\n");
                fixture.write("growth", "base\nlane appended\n");
            }
            _ => {}
        }
        fixture.write("app/src/lib.rs", "pub fn value() -> u8 { 2 }\n");
        fixture.commit(fixture.root());
        let mut command = fixture.command(
            &fixture.submit_root(),
            &["queue", "check", "lane/fixture", "--message", &message],
        );
        let output = watch_preview(&fixture, &mut command, |_| {});
        assert!(!output.status.success());
        assert_eq!(fixture.unit_executions(), 0, "{kind} let a unit start");
        let verdict: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(verdict["gate"]["checks"]["passed"], kind != "message", "{verdict}");
        assert!(verdict["gate"]["not_run"].as_str().unwrap().contains(kind), "{verdict}");
    }
}

#[test]
fn conflicted_merge_names_the_checks_awaiting_a_resolved_tree() {
    let fixture = LandingFixture::with_path_inputs();
    let main = fixture.advance("app/src/lib.rs", "pub fn value() -> u8 { 3 }\n");
    fixture.write("app/src/lib.rs", "pub fn value() -> u8 { 2 }\n");
    fixture.commit(fixture.root());

    for verb in ["check", "submit"] {
        let verdict = fixture.refuse(verb);
        assert!(
            queue_reasons(&verdict)
                .iter()
                .any(|reason| reason.starts_with("merge-conflict:")
                    && reason.contains("app/src/lib.rs")),
            "{verdict}"
        );
        let skipped = verdict["checks_not_run"]
            .as_array()
            .unwrap_or_else(|| panic!("no checks named after conflict: {verdict}"));
        for name in [
            "table schema",
            "ownership",
            "integrated source privacy",
            "generated files",
            "added-line formatting",
            "unit gate",
        ] {
            assert!(skipped.iter().any(|check| check == name), "{name}: {verdict}");
        }
        assert!(verdict["gate"].is_null(), "{verdict}");
        assert_eq!(verdict["authorized_rows"], serde_json::json!([]), "{verdict}");
        assert!(!fixture.cache().join("revision-checks").exists());
        assert_eq!(git(fixture.root(), &["rev-parse", "main"]), main);
    }
}

#[test]
fn queue_reports_schema_with_ownership_and_union_refusals() {
    let fixture = LandingFixture::with_path_inputs();
    fixture.write(".gitattributes", "growth merge=union\n");
    fixture.write("growth", "base\n");
    fixture.add_owner("growth", "fixture");
    fixture.add_owner("app/foreign", "other");
    fixture.base_at_tip();
    fixture.advance("growth", "main replaced the base\n");

    fixture.write("growth", "base\nlane appended\n");
    fixture.write("app/foreign", "The lane changes another owner's input.\n");
    fixture.write(APP_UNIT, &format!("{PATH_ROW}new_field = true\n"));
    let other = "loop/tables/units/new-kind.toml";
    fixture.write(other, &replace_once(PATH_ROW, "gate = true", "gate = 'deferred'"));
    let awaited = "loop/tables/units/new-awaited-field.toml";
    fixture.write(
        awaited,
        &format!(
            "{}[awaited]\nreason = 'Await an input'\nnew_until = 'Input arrives'\n",
            replace_once(PATH_ROW, "gate = true", "gate = false")
        ),
    );
    fixture.commit(fixture.root());

    for verb in ["check", "submit"] {
        let verdict = fixture.refuse(verb);
        let failures = queue_reasons(&verdict);
        for (path, field) in [(APP_UNIT, "new_field"), (other, "gate"), (awaited, "new_until")] {
            assert!(
                failures.iter().any(|s| {
                    s.starts_with("table-schema:")
                        && s.contains(path)
                        && s.contains(field)
                        && s.contains("line ")
                        && if field == "gate" {
                            s.contains("expected a boolean")
                        } else {
                            s.contains("expected")
                                && s.contains("If this field is a deliberate extension")
                        }
                }),
                "{verdict}"
            );
        }
        assert!(
            failures.iter().any(|s| s.starts_with("ownership:") && s.contains("app/foreign")),
            "{verdict}"
        );
        assert!(
            failures.iter().any(|s| s.starts_with("merge-conflict:") && s.contains("growth")),
            "{verdict}"
        );
    }
}

#[test]
fn queue_keeps_the_unit_parsers_typo_diagnostic() {
    let row = replace_once(PATH_ROW, "measured_ms", "mesured_ms");
    assert_unit_diagnostic(
        &row,
        &[
            "unknown field `mesured_ms`",
            "`measured_ms`",
            "expected one of",
            "If this field is a deliberate extension",
        ],
    );
}

#[test]
fn queue_keeps_the_unit_parsers_type_diagnostic() {
    let row = format!("{PATH_ROW}requires = \"tool\"\n");
    assert_unit_diagnostic(&row, &["requires", "expected a sequence"]);
}

fn assert_unit_diagnostic(row: &str, expected: &[&str]) {
    let fixture = LandingFixture::with_path_inputs();
    fixture.write(APP_UNIT, row);
    fixture.commit(fixture.root());

    for verb in ["check", "submit"] {
        let verdict = fixture.refuse(verb);
        let failures = queue_reasons(&verdict);
        assert!(
            failures.iter().any(|reason| {
                reason.starts_with("table-schema:")
                    && reason.contains(APP_UNIT)
                    && reason.contains("line ")
                    && expected.iter().all(|part| reason.contains(part))
            }),
            "{verdict}"
        );
    }
}

#[test]
fn queue_submit_propagates_an_interrupted_schema_read() {
    let fixture = LandingFixture::with_path_inputs();
    fixture.write(APP_UNIT, &format!("{PATH_ROW}# Changed unit row.\n"));
    fixture.commit(fixture.root());
    let main = git(fixture.root(), &["rev-parse", "main"]);
    let ready = fixture.root().join("target/schema-read");
    let path = tool_wrapper(
        fixture.root(),
        "git",
        r#"#!/bin/sh
case "$1:$2" in
    show:*:loop/tables/units/app-check.toml)
        if [ ! -e "$EXACT_LOOP_FIXTURE_READY" ]; then
            : > "$EXACT_LOOP_FIXTURE_READY"
            exec sleep 20
        fi ;;
esac
PATH=${PATH#*:} exec git "$@"
"#,
    );
    let mut command = fixture.command(
        &fixture.submit_root(),
        &["queue", "submit", "lane/fixture", "--message", "The fixture qualifies."],
    );
    command.env("PATH", path).env("EXACT_LOOP_FIXTURE_READY", &ready);
    let mut signalled = false;
    let output = fixture_output_while(&mut command, |pid| {
        if !signalled && ready.is_file() {
            assert_eq!(unsafe { libc::kill(pid as i32, libc::SIGTERM) }, 0);
            signalled = true;
        }
    });
    assert!(signalled, "the schema preflight did not read the unit row");
    let verdict: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(git(fixture.root(), &["rev-parse", "main"]), main, "{verdict}");
    assert!(!output.status.success(), "{verdict}");
    assert!(queue_reasons(&verdict).iter().any(|reason| reason.starts_with("interrupted:")));
    assert!(verdict["gate"].is_null() && verdict["qualification"].is_null(), "{verdict}");
}

#[test]
fn queue_reports_a_broken_manifest_and_judges_the_unrelated_package_unit() {
    let fixture = foreign_package_fixture();
    fixture.add_owner("aaa", "fixture");
    let row = replace_once(APP_ROW, "package = \"app\"", "package = 'owned'");
    fixture.base_at_tip();

    fixture.write("aaa/Cargo.toml", "[package\n");
    fixture.write(APP_UNIT, &row);
    fixture.commit(fixture.root());

    for verb in ["check", "submit"] {
        let verdict = fixture.refuse(verb);
        let failures = queue_reasons(&verdict);
        assert!(
            failures.iter().any(
                |reason| reason.contains("Cargo metadata") && reason.contains("aaa/Cargo.toml")
            ),
            "{verdict}"
        );
        assert_package_judged(&verdict);
    }
}

#[test]
fn queue_judges_the_valid_side_when_the_other_unit_package_is_missing() {
    for missing_on_main in [false, true] {
        let fixture = foreign_package_fixture();
        let row = |missing| {
            replace_once(
                APP_ROW,
                "package = \"app\"",
                if missing { "package = 'missing'" } else { "package = 'owned'" },
            )
        };
        fixture.write(APP_UNIT, &row(missing_on_main));
        fixture.base_at_tip();
        fixture.write(APP_UNIT, &row(!missing_on_main));
        fixture.commit(fixture.root());

        for verb in ["check", "submit"] {
            let verdict = fixture.refuse(verb);
            let unresolved = if missing_on_main { "main" } else { "merged" };
            assert!(
                queue_reasons(&verdict).iter().any(|reason| {
                    reason.contains(APP_UNIT)
                        && reason
                            .contains(&format!("package missing does not resolve in {unresolved}"))
                }),
                "{verdict}"
            );
            assert_package_judged(&verdict);
        }
    }
}

fn foreign_package_fixture() -> LandingFixture {
    let fixture = LandingFixture::new();
    fixture.add_owner("data/owned", "other");
    fixture.write(
        "data/owned/Cargo.toml",
        "[package]\nname = 'owned'\nversion = '0.1.0'\n[workspace]\n",
    );
    fixture.write("data/owned/src/lib.rs", "pub fn owned() {}\n");
    fixture
}

fn assert_package_judged(verdict: &serde_json::Value) {
    assert!(
        queue_reasons(verdict).iter().any(|reason| {
            reason.starts_with("ownership:")
                && reason.contains(APP_UNIT)
                && reason.contains("owners.toml row data/owned allows other")
        }),
        "{verdict}"
    );
}

fn queue_reasons(verdict: &serde_json::Value) -> Vec<&str> {
    verdict["failures"].as_array().unwrap().iter().map(|f| f["reason"].as_str().unwrap()).collect()
}

#[test]
fn queue_preview_preserves_state_on_success_and_refusal() {
    let fixture = LandingFixture::with_inputs(COUNTED_ROW, |_| {});
    fixture.write("app/src/lib.rs", "pub fn value() -> u8 { 2 }\n");
    fixture.commit(fixture.root());
    assert_eq!(fixture.qualify()["passed"], true);
    assert_eq!(fixture.unit_executions(), 1);

    fixture.write("app/src/lib.rs", "pub fn value() -> u8 { 3 }\n");
    fixture.commit(fixture.root());
    let before = PreviewState::read(&fixture);
    let (output, preview) = run_preview(&fixture);
    assert!(output.status.success(), "{preview}");
    assert_eq!(fixture.unit_executions(), 2);
    assert!(preview["landed"].is_null() && preview["qualification"].is_null(), "{preview}");
    let key = preview["gate"]["passed_units"][0]["key"]["hash"].as_str().unwrap();
    let name = PathBuf::from(format!("{key}.json"));
    let after = PreviewState::read(&fixture);
    assert!(after.receipts.as_ref().unwrap().contains_key(&name));
    after.assert_after(&before, 1, true);

    fixture.write("app/src/lib.rs", "");
    fixture.commit(fixture.root());
    let before = PreviewState::read(&fixture);
    let (output, preview) = run_preview(&fixture);
    assert!(!output.status.success(), "{preview}");
    assert_eq!(preview["gate"]["failures"][0]["unit"], "app-check", "{preview}");
    assert!(preview["gate"]["failures"][0]["reason"].as_str().unwrap().starts_with("unit-failed:"));
    assert_eq!(fixture.unit_executions(), 3);
    PreviewState::read(&fixture).assert_after(&before, 0, true);
}

#[test]
fn queue_admission_and_full_preview_at_one_and_eight_units() {
    for count in [1, 8] {
        let fixture = LandingFixture::with_inputs(COUNTED_ROW, |fixture| {
            fixture.write(
                "loop/tables/revision.toml",
                r#"[[generator]]
name = "fixture-generator"
command = ["sh", "-c", 'printf g >> "${EXACT_LOOP_FIXTURE_MARKER}.generator"']
outputs = ["app/src/lib.rs"]
"#,
            );
            for index in 1..count {
                fixture.write(
                    &format!("loop/tables/units/extra-{index}.toml"),
                    &replace_once(COUNTED_ROW, "^counted:0:", &format!("^counted:{index}:")),
                );
            }
        });
        fixture.write("app/src/lib.rs", "pub fn value() -> u8 { 2 }\n");
        fixture.commit(fixture.root());

        let before = PreviewState::read(&fixture);
        let generator_marker = fixture.marker().with_extension("generator");
        let commands_skipped = || !fixture.marker().exists() && !generator_marker.exists();
        let start = Instant::now();
        let (output, admission) = run_preview_message(&fixture, "The fixture qualifies.", true);
        let admission_ms = start.elapsed().as_millis();
        assert!(commands_skipped(), "admission started a command: {admission}");
        assert!(output.status.success(), "{admission}");
        assert_eq!(admission["passed"], true, "{admission}");
        assert_eq!(admission["gate"]["passed"], true, "{admission}");
        assert_eq!(admission["gate"]["checks"]["passed"], true, "{admission}");
        assert_eq!(admission["gate"]["not_run"], "admission only", "{admission}");
        assert_eq!(admission["gate"]["cost"]["units_run"], 0, "{admission}");
        assert_eq!(admission["gate"]["cost"]["units_reused"], 0, "{admission}");
        assert_eq!(admission["gate"]["checks"]["generators_checked"], 0, "{admission}");
        PreviewState::read(&fixture).assert_admission_state(&before);

        let start = Instant::now();
        let (output, preview) = run_preview(&fixture);
        let check_ms = start.elapsed().as_millis();
        assert!(output.status.success(), "{preview}");
        assert!(!commands_skipped(), "the full preview must fail the admission command bound");
        assert_eq!(fixture.unit_executions(), count);
        assert_eq!(fs::read(&generator_marker).unwrap(), b"g");
        assert_eq!(preview["gate"]["passed_units"].as_array().unwrap().len(), count);
        assert_eq!(admission["gate"]["tree"], preview["gate"]["tree"]);

        let start = Instant::now();
        let landed = fixture.submit();
        let submit_ms = start.elapsed().as_millis();
        assert_eq!(fixture.unit_executions(), count, "submission reran a preview command");
        assert_eq!(preview["gate"]["tree"], landed["gate"]["tree"]);
        let units = landed["gate"]["passed_units"].as_array().unwrap();
        assert_eq!(units.len(), count);
        assert!(units.iter().all(|unit| unit["reused"] == true), "{landed}");
        println!("{count} units: admission {admission_ms} ms, check {check_ms} ms, submit {submit_ms} ms wall");
    }
}

#[test]
fn preview_receipts_are_missed_when_the_submitted_inputs_differ_on_the_same_branch() {
    assert_preview_receipt_miss("lane/fixture");
}

#[test]
fn preview_receipts_are_missed_when_the_submitted_inputs_differ_on_another_branch() {
    assert_preview_receipt_miss("lane/other");
}

fn assert_preview_receipt_miss(branch: &str) {
    let fixture = LandingFixture::with_inputs(COUNTED_ROW, |_| {});
    fixture.write("app/src/lib.rs", "pub fn value() -> u8 { 2 }\n");
    let preview_tip = fixture.commit(fixture.root());
    let (output, preview) = run_preview(&fixture);
    assert!(output.status.success(), "{preview}");
    assert_eq!(fixture.unit_executions(), 1);
    let preview_unit = &preview["gate"]["passed_units"][0];
    assert_eq!(preview_unit["reused"], false, "{preview}");

    let caller = fixture.submit_root();
    let changed = if branch == "lane/fixture" { fixture.root() } else { &caller };
    fs::write(changed.join("app/src/lib.rs"), "pub fn value() -> u8 { 3 }\n").unwrap();
    let changed_tip = fixture.commit(changed);
    if branch == "lane/other" {
        git(fixture.root(), &["branch", branch, &changed_tip]);
        assert_eq!(git(fixture.root(), &["rev-parse", "lane/fixture"]), preview_tip);
    }
    let landed = fixture.run(
        &caller,
        &["queue", "submit", branch, "--owner", "fixture", "--message", "The fixture qualifies."],
    );
    assert_eq!(fixture.unit_executions(), 2, "{branch} reused the preview: {landed}");
    let unit = &landed["gate"]["passed_units"][0];
    assert_eq!(unit["unit"], preview_unit["unit"]);
    assert_eq!(unit["reused"], false, "{landed}");
    assert_ne!(unit["key"]["inputs"], preview_unit["key"]["inputs"]);
}

#[test]
fn passing_preview_reports_a_locked_worktree_as_cleanup() {
    let fixture = LandingFixture::with_path_inputs();
    fixture.write("app/src/lib.rs", "pub fn value() -> u8 { 2 }\n");
    fixture.commit(fixture.root());
    let removals = fixture.root().join("target/removals");
    let path = tool_wrapper(
        fixture.root(),
        "git",
        r#"#!/bin/sh
PATH=${PATH#*:}
export PATH
if [ "$1:$2" = worktree:remove ]; then
    if [ ! -e "$EXACT_LOOP_FIXTURE_REMOVALS" ]; then git worktree lock "$4" || exit; fi
    printf . >> "$EXACT_LOOP_FIXTURE_REMOVALS"
fi
exec git "$@"
"#,
    );
    let mut command = fixture.command(&fixture.submit_root(), &["queue", "check", "lane/fixture"]);
    command.env("PATH", path).env("EXACT_LOOP_FIXTURE_REMOVALS", &removals);
    let output = watch_preview(&fixture, &mut command, |_| {});
    let verdict: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(output.status.success(), "{verdict}");
    assert_eq!(verdict["passed"], true, "{verdict}");
    assert_eq!(verdict["gate"]["passed"], true, "{verdict}");
    assert!(queue_reasons(&verdict).is_empty(), "{verdict}");
    assert_eq!(fs::read(&removals).unwrap(), b"..");
    let worktree = verdict["cleanup"]["worktree"].as_str().unwrap();
    assert!(Path::new(worktree).join(".git").is_file(), "{verdict}");
    assert!(verdict["cleanup"]["reason"].as_str().unwrap().contains("locked"), "{verdict}");
    assert!(git(fixture.root(), &["worktree", "list", "--porcelain"]).contains(worktree));
}

fn run_preview(fixture: &LandingFixture) -> (std::process::Output, serde_json::Value) {
    let mut command = fixture.command(&fixture.submit_root(), &["queue", "check", "lane/fixture"]);
    let output = watch_preview(fixture, &mut command, |_| {});
    let verdict = serde_json::from_slice(&output.stdout).unwrap();
    (output, verdict)
}

fn run_preview_message(
    fixture: &LandingFixture,
    message: &str,
    admission: bool,
) -> (std::process::Output, serde_json::Value) {
    let message_path = fixture.root().join("target/message");
    fs::write(&message_path, message).unwrap();
    let mut command = fixture.command(
        &fixture.submit_root(),
        &[
            "queue",
            "check",
            "lane/fixture",
            "--owner",
            "fixture",
            "--message-file",
            message_path.to_str().unwrap(),
        ],
    );
    if admission {
        command.arg("--admission");
    }
    let output = watch_preview(fixture, &mut command, |_| {});
    let verdict = serde_json::from_slice(&output.stdout).unwrap();
    (output, verdict)
}

fn watch_preview(
    fixture: &LandingFixture,
    command: &mut std::process::Command,
    mut observe: impl FnMut(u32),
) -> std::process::Output {
    let git = fixture.root().join(".git");
    let paths = ["exact3-queue.lock", "exact3-queue.holder.json"].map(|file| git.join(file));
    let mut lease_seen = false;
    let output = fixture_output_while(command, |pid| {
        lease_seen |= paths.iter().any(|path| path.exists());
        observe(pid);
    });
    assert!(!lease_seen, "a preview acquired the submission lease");
    output
}

struct PreviewState {
    worktrees: String,
    heads: [String; 2],
    refs: String,
    receipts: Option<CacheFiles>,
    qualifications: [Option<CacheFiles>; 3],
    revision_checks: Option<CacheFiles>,
    unreferenced_objects: BTreeSet<String>,
}

type CacheFiles = BTreeMap<PathBuf, Vec<u8>>;

impl PreviewState {
    fn read(fixture: &LandingFixture) -> Self {
        let root = fixture.root();
        let cache = fixture.cache();
        Self {
            worktrees: git(root, &["worktree", "list", "--porcelain"]),
            heads: [root, &fixture.submit_root()].map(|root| git(root, &["rev-parse", "HEAD"])),
            refs: git(root, &["for-each-ref", "--format=%(refname) %(objectname) %(symref)"]),
            receipts: cache_files(&cache.join("receipts")),
            qualifications: ["qualification-inputs", "qualifications", "failed-qualifications"]
                .map(|name| cache_files(&cache.join(name))),
            revision_checks: cache_files(&cache.join("revision-checks")),
            unreferenced_objects: git(
                root,
                &["fsck", "--unreachable", "--no-reflogs", "--no-progress"],
            )
            .lines()
            .map(String::from)
            .collect(),
        }
    }

    fn assert_admission_state(&self, before: &Self) {
        assert_eq!(self.worktrees, before.worktrees);
        self.assert_unpublished(before);
        assert_eq!(self.receipts, before.receipts);
    }

    fn assert_unpublished(&self, before: &Self) {
        assert_eq!(self.heads, before.heads);
        assert_eq!(self.refs, before.refs);
        assert_eq!(self.qualifications, before.qualifications);
    }

    fn assert_after(&self, before: &Self, receipts: usize, preview: bool) {
        if preview {
            assert_eq!(self.worktrees, before.worktrees);
        } else {
            let count = |listing: &str| {
                listing.lines().filter(|line| line.starts_with("worktree ")).count()
            };
            assert_eq!(count(&self.worktrees), count(&before.worktrees) + 1);
        }
        self.assert_unpublished(before);
        assert_cache_additions(&before.receipts, &self.receipts, receipts);
        assert_cache_additions(&before.revision_checks, &self.revision_checks, 1);
        assert!(self.unreferenced_objects.is_superset(&before.unreferenced_objects));
        let new_commits = self
            .unreferenced_objects
            .difference(&before.unreferenced_objects)
            .filter(|object| object.starts_with("unreachable commit "))
            .count();
        assert_eq!(new_commits, usize::from(preview), "unexpected unreferenced commits");
    }
}

fn assert_cache_additions(before: &Option<CacheFiles>, after: &Option<CacheFiles>, count: usize) {
    if count == 0 {
        assert_eq!(before, after);
        return;
    }
    let after = after.as_ref().expect("the run wrote cache records");
    assert_eq!(after.len(), before.as_ref().map_or(0, BTreeMap::len) + count);
    assert!(before.iter().flatten().all(|(name, bytes)| after.get(name) == Some(bytes)));
}

fn cache_files(directory: &Path) -> Option<CacheFiles> {
    match fs::read_dir(directory) {
        Ok(entries) => Some(
            entries
                .map(|entry| {
                    let entry = entry.unwrap();
                    (PathBuf::from(entry.file_name()), fs::read(entry.path()).unwrap())
                })
                .collect(),
        ),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => panic!("{error}"),
    }
}

#[test]
fn trusted_queue_does_not_build_a_candidate_gate() {
    let fixture = LandingFixture::with_path_inputs();
    fixture.write(
        "loop/Cargo.toml",
        "[package]\nname = 'exact-loop'\nversion = '0.1.0'\nedition = '2021'\n",
    );
    fixture.write(
        "loop/Cargo.lock",
        "version = 4\n\n[[package]]\nname = 'exact-loop'\nversion = '0.1.0'\n",
    );
    fixture.write(
        "loop/src/bin/exact-loop.rs",
        "compile_error!(\"The candidate gate must remain unbuilt.\");\n",
    );
    fixture.write("app/src/lib.rs", "pub fn value() -> u8 { 2 }\n");
    fixture.commit(fixture.root());

    let builds = fixture.root().join("target/candidate-builds");
    let path = tool_wrapper(
        fixture.root(),
        "cargo",
        r#"#!/bin/sh
if [ "$1" = build ]; then printf . >> "$EXACT_LOOP_FIXTURE_BUILDS"; fi
PATH=${PATH#*:} exec cargo "$@"
"#,
    );
    let configure = |command: &mut std::process::Command| {
        command.env("PATH", &path).env("EXACT_LOOP_FIXTURE_BUILDS", &builds);
    };
    let mut control = fixture_command("cargo", fixture.root());
    control
        .args(["build", "--offline", "--manifest-path", "loop/Cargo.toml", "--bin", "exact-loop"])
        .arg("--target-dir")
        .arg(fixture.root().join("target/candidate"));
    configure(&mut control);
    let output = fixture_output(&mut control);
    assert!(!output.status.success());
    assert_eq!(fs::read(&builds).unwrap(), b".");
    let error = String::from_utf8_lossy(&output.stderr);
    assert!(error.contains("The candidate gate must remain unbuilt"), "{error}");

    for verb in ["check", "submit"] {
        let output = fixture.output(
            &fixture.submit_root(),
            &["queue", verb, "lane/fixture", "--message", "The fixture qualifies."],
            configure,
        );
        assert_eq!(fs::read(&builds).unwrap(), b".", "{verb} built the candidate gate");
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
        let verdict: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(verdict["gate"]["passed"], true, "{verdict}");
        assert_eq!(verdict["gate"]["checks"]["passed"], true, "{verdict}");
    }
}

#[test]
fn queue_cancellation_reaps_a_group_that_ignores_termination() {
    let script = r#"
trap '' TERM
printf . >> "$EXACT_LOOP_FIXTURE_MARKER"
sh -c '
    echo "$$" > "$EXACT_LOOP_FIXTURE_GROUP/child"
    while [ ! -f "$EXACT_LOOP_FIXTURE_GROUP/signal" ]; do sleep 0.02; done
    : > "$EXACT_LOOP_FIXTURE_GROUP/child-survived"
    exec sleep 60
' &
echo "$$" > "$EXACT_LOOP_FIXTURE_GROUP/parent"
while [ ! -f "$EXACT_LOOP_FIXTURE_GROUP/signal" ]; do sleep 0.02; done
: > "$EXACT_LOOP_FIXTURE_GROUP/parent-survived"
wait "$!"
"#;
    for verb in ["check", "submit"] {
        let fixture = LandingFixture::with_path_inputs();
        fixture.write("app/src/lib.rs", "pub fn value() -> u8 { 2 }\n");
        fixture.commit(fixture.root());
        assert_eq!(fixture.qualify()["passed"], true);
        let row = replace_once(PATH_ROW, "^app:nonempty:", "^readiness:");
        fixture.write(APP_UNIT, &row);
        fixture.commit(fixture.root());

        let before = PreviewState::read(&fixture);
        let group = fixture.root().join("target/unit-group");
        fs::create_dir(&group).unwrap();
        let read_pid = |name| fs::read_to_string(group.join(name)).ok()?.trim().parse::<i32>().ok();
        let mut members = None;
        let mut cancelled = false;
        let deadline = Instant::now() + Duration::from_secs(45);
        let mut command = fixture.command(
            &fixture.submit_root(),
            &["queue", verb, "lane/fixture", "--message", "The fixture waits."],
        );
        let bun = std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|dir| dir.join("bun"))
            .find(|path| path.is_file())
            .expect("Bun on the fixture tool path");
        let bun = bun.to_str().unwrap().replace('\'', "'\\''");
        let path = tool_wrapper(
            fixture.root(),
            "bun",
            &format!("#!/bin/sh\nif [ \"$1\" = test ]; then\n{script}\nexit $?\nfi\nexec '{bun}' \"$@\"\n"),
        );
        command.env("PATH", path);
        command.env("EXACT_LOOP_FIXTURE_GROUP", &group);
        let observe = |pid| {
            if cancelled {
                return;
            }
            if members.is_none() {
                if let Some((parent, child)) = read_pid("parent").zip(read_pid("child")) {
                    assert_ne!(parent, child);
                    let group_id = unsafe { libc::getpgid(parent) };
                    assert!(group_id > 0);
                    assert_eq!(unsafe { libc::getpgid(child) }, group_id);
                    for member in [parent, child] {
                        assert_eq!(unsafe { libc::kill(member, libc::SIGTERM) }, 0);
                    }
                    fs::File::create(group.join("signal")).unwrap();
                    members = Some([parent, child]);
                }
            }
            if Instant::now() >= deadline
                || ["parent-survived", "child-survived"]
                    .iter()
                    .all(|name| group.join(name).is_file())
            {
                cancelled = true;
                assert_eq!(unsafe { libc::kill(pid as i32, libc::SIGTERM) }, 0);
            }
        };
        let output = if verb == "check" {
            watch_preview(&fixture, &mut command, observe)
        } else {
            fixture_output_while(&mut command, observe)
        };
        let members = members.unwrap_or_else(|| {
            panic!(
                "{verb} returned before both processes published readiness: {}",
                String::from_utf8_lossy(&output.stdout)
            )
        });
        let remaining = members
            .into_iter()
            .filter(|pid| unsafe { libc::kill(*pid, 0) } == 0)
            .collect::<Vec<_>>();
        for pid in &remaining {
            unsafe { libc::kill(*pid, libc::SIGKILL) };
        }
        for name in ["parent-survived", "child-survived"] {
            assert!(
                group.join(name).is_file(),
                "{verb}: {name} did not record survival of SIGTERM"
            );
        }
        assert!(remaining.is_empty(), "{verb} returned with live unit processes {remaining:?}");
        assert_eq!(fixture.unit_executions(), 1);
        let verdict: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert!(!output.status.success(), "{verdict}");
        assert!(queue_reasons(&verdict).iter().any(|reason| reason.starts_with("interrupted:")));
        assert!(verdict["landed"].is_null() && verdict["qualification"].is_null(), "{verdict}");
        PreviewState::read(&fixture).assert_after(&before, 0, verb == "check");
        assert!(!fixture.root().join(".git/exact3-queue.holder.json").exists());
    }
}

#[test]
fn relative_privacy_rules_refuse_sources_and_messages_before_units() {
    let fixture = LandingFixture::with_inputs(COUNTED_ROW, |_| {});
    fixture.write("target/deny.txt", "fixture-private\tfixture-denied-text\n");
    fixture.write("app/private.txt", "fixture-denied-text");
    fixture.commit(fixture.root());

    for (verb, message) in [
        ("check", "fixture-denied-text"),
        ("check", "The fixture holds."),
        ("submit", "The fixture holds."),
    ] {
        let root = fixture.submit_root();
        let output = fixture_output(
            fixture_command(env!("CARGO_BIN_EXE_exact-loop"), &root)
                .args(["queue", verb, "lane/fixture", "--message", message])
                .arg("--cache")
                .arg(fixture.cache())
                .env("EXACT3_PRIVACY_DENY", "../deny.txt")
                .env("EXACT_LOOP_FIXTURE_MARKER", fixture.marker()),
        );
        assert!(!output.status.success());
        let verdict: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        if message == "fixture-denied-text" {
            assert!(
                queue_reasons(&verdict)
                    .iter()
                    .any(|reason| reason.starts_with("message: fixture-private")),
                "{verdict}"
            );
        }
        assert_private_source(&verdict["gate"]);
        assert!(
            verdict["gate"]["not_run"].as_str().unwrap().contains("revision checks"),
            "{verdict}"
        );
        assert_eq!(fixture.unit_executions(), 0);
    }
}

fn assert_private_source(gate: &serde_json::Value) {
    assert_eq!(gate["checks"]["unchecked"].as_array().unwrap().len(), 0, "{gate}");
    assert!(
        gate["checks"]["findings"].as_array().unwrap().iter().any(|finding| {
            finding["category"] == "fixture-private"
                && finding["file"] == "app/private.txt"
                && finding["command"].as_str().unwrap().ends_with("--deny <path>")
        }),
        "{gate}"
    );
}

#[test]
fn trusted_gate_refuses_a_stale_branch_under_mains_new_rule() {
    let fixture = stale_branch();
    assert_eq!(fixture.qualify()["passed"], true);
    let main = main_adds_rule(&fixture);
    for verb in ["check", "submit"] {
        assert_main_rule_refused(&fixture, verb, &main);
    }
}

#[test]
fn a_passing_preview_is_reevaluated_after_main_adds_a_rule() {
    let fixture = stale_branch();
    let preview = fixture.run(&fixture.submit_root(), &["queue", "check", "lane/fixture"]);
    assert_eq!(preview["passed"], true, "{preview}");
    assert_eq!(preview["gate"]["passed_units"].as_array().unwrap().len(), 1, "{preview}");
    let main = main_adds_rule(&fixture);
    assert_main_rule_refused(&fixture, "submit", &main);
}

fn stale_branch() -> LandingFixture {
    let fixture = LandingFixture::with_path_inputs();
    fixture.write("app/forbidden", "The lane adds an input.\n");
    fixture.commit(fixture.root());
    fixture
}

fn main_adds_rule(fixture: &LandingFixture) -> String {
    fixture.advance(
        "loop/tables/units/main-rule.toml",
        r#"check = 'bun test ./app/queue.test.mjs --test-name-pattern ^permitted:'
gate = true
paths = ['app']
budget_ms = 1000
measured_ms = 500
"#,
    )
}

fn assert_main_rule_refused(fixture: &LandingFixture, verb: &str, main: &str) {
    let verdict = fixture.refuse(verb);
    assert!(
        verdict["gate"]["failures"].as_array().unwrap().iter().any(|f| {
            f["unit"] == "main-rule"
                && f["reason"].as_str().unwrap().contains("remove the forbidden fixture input")
        }),
        "{verdict}"
    );
    assert_eq!(git(fixture.root(), &["rev-parse", "main"]), main);
    assert!(verdict["landed"].is_null() && verdict["qualification"].is_null(), "{verdict}");
}

fn replace_once(text: &str, anchor: &str, replacement: &str) -> String {
    assert_eq!(text.matches(anchor).count(), 1, "{anchor}");
    text.replacen(anchor, replacement, 1)
}
