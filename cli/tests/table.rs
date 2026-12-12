//! The operation table's own checks: its budgets (P17), its generated
//! reference page (P15), and every verb's passing envelope against the
//! schema generated from its row.

mod support;

use exact_cli::table::{BUDGET, OPERATIONS};
use exact_op::{Envelope, Verdict};
use support::{generated, validate, Scratch, GOVERNED_DOC};

type Files<'a> = &'a [(&'a str, &'a [u8])];

fn run(line: &str, files: &[(&str, &[u8])]) -> (Envelope, Scratch) {
    let scratch = Scratch::new(files);
    let args: Vec<String> = line.split_whitespace().skip(1).map(String::from).collect();
    (exact_cli::run(&args, &scratch.0), scratch)
}

#[test]
fn migration_checklist_inspects_the_named_project_without_writing() {
    let old = b"shape Entry\n  id: string\n\ncomponent App\n  view\n    text \"Hello\"\n";
    let (out, dir) = run(
        "exact migrate port --from-exact2",
        &[
            ("port/views/welcome.contract", old),
            ("port/broken.contract", b"component :\n"),
            (
                "port/current.contract",
                b"component App:\n  view:\n    text \"Hi\"\n",
            ),
            ("port/node_modules/old.contract", old),
            ("outside.contract", old),
        ],
    );
    let steps = out.result["checklist"].as_array().unwrap();
    let steps = steps
        .iter()
        .map(|s| s.as_str().unwrap())
        .collect::<Vec<_>>()
        .join("\n");
    assert!(steps.contains("views/welcome.contract: ready"), "{steps}");
    assert!(steps.contains("broken.contract:1:"), "{steps}");
    for absent in ["current.contract", "outside.contract", "node_modules"] {
        assert!(!steps.contains(absent), "{steps}");
    }
    assert_eq!(
        std::fs::read(dir.0.join("port/views/welcome.contract")).unwrap(),
        old
    );
}

#[test]
fn ios_flags_overflow_wrap_only_on_the_unsupported_node() {
    let app = b"component App:\n  view:\n    column:\n      input aria-label=\"Name\" value=\"\" overflow-wrap=\"anywhere\"\n      text \"Blocked\" overflow-wrap=\"anywhere\"\n";
    let (checked, _) = run("exact check ios", &[("app.contract", app)]);
    assert_eq!(checked.verdict, Verdict::Findings);
    assert_eq!(checked.findings.len(), 1);
    assert_eq!(checked.findings[0].range.as_ref().unwrap().line, 5);
}

#[test]
fn verbs_and_help_bytes_are_within_their_budget() {
    let verbs = OPERATIONS.len();
    let bytes = exact_cli::help::total_bytes();
    println!(
        "verbs: {verbs} of {}; help bytes: {bytes} of {}",
        BUDGET.verbs, BUDGET.help_bytes
    );
    assert!(
        verbs <= BUDGET.verbs,
        "{verbs} verbs exceed the budget of {} in cli/tables/operations.toml",
        BUDGET.verbs
    );
    assert!(
        bytes <= BUDGET.help_bytes,
        "help is {bytes} bytes, over the budget of {} in cli/tables/operations.toml; shorten it, or raise \
         the budget there with the reason",
        BUDGET.help_bytes
    );
}

#[test]
fn the_reference_page_is_current() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("REFERENCE.md");
    generated(
        &path,
        &exact_cli::reference::page(),
        "cargo test -p exact-cli --test table",
    );
}

#[test]
fn the_reopen_schema_admits_scoped_text_verification() {
    let (ops, _) = run("exact ops reopen", &[]);
    let schema = &ops.result["operations"][0]["output_schema"];
    for verified in [false, true] {
        let result = serde_json::json!({
            "checkpoint": "1.0000000000000001", "url": "/", "text_verified": verified
        });
        let mut errors = vec![];
        support::check(
            schema,
            &schema["properties"]["result"],
            &result,
            "$.result",
            &mut errors,
        );
        assert!(errors.is_empty(), "{errors:?}");
    }
}

const RECORDS_WITH_AN_EDIT: &str = r#"{
  "findings": [{
    "id": "example.rename", "class": "finding", "severity": "error", "message": "m",
    "range": null, "lost": null, "expected": null, "actual": null, "related": [], "host_fact": null,
    "fixes": [{ "title": "Make it green", "applicability": "machine-applicable", "action": { "kind": "edit",
      "files": [{ "file": "notes.txt", "revision": "REV", "replacements": [{ "start": 9, "end": 13, "text": "green" }] }] } }],
    "doc": "d", "consequences": []
  }, {
    "id": "example.step", "class": "finding", "severity": "warning", "message": "m",
    "range": null, "lost": null, "expected": null, "actual": null, "related": [], "host_fact": null,
    "fixes": [{ "title": "Look", "applicability": "none", "action": { "kind": "command", "argv": ["exact", "help"] } }],
    "doc": "d", "consequences": []
  }],
  "receipt": { "argv": ["exact", "check"] }
}"#;

fn records(content: &str) -> String {
    RECORDS_WITH_AN_EDIT.replace("REV", &exact_diag::revision(content.as_bytes()))
}

#[test]
fn every_verb_passes_with_an_envelope_its_schema_accepts() {
    let fix_records = records("colour = blue\n");
    let fix_files: &[(&str, &[u8])] = &[
        ("notes.txt", b"colour = blue\n"),
        ("records.json", fix_records.as_bytes()),
    ];
    let governed: &[(&str, &[u8])] = &[
        ("llp/1177-exact3.rfc.md", GOVERNED_DOC.as_bytes()),
        ("src/lib.rs", b"//! The library (LLP 1177 \xc2\xa72).\n"),
    ];
    let cases: &[(&str, Files)] = &[
        ("exact help", &[]),
        ("exact help fix", &[]),
        ("exact fix --help", &[]),
        ("exact --help", &[]),
        ("exact version", &[]),
        ("exact ops", &[]),
        ("exact ops explain", &[]),
        ("exact explain", &[]),
        ("exact explain fix.stale-revision", &[]),
        ("exact fix records.json --dry-run", fix_files),
        ("exact fix records.json", fix_files),
        ("exact governs src", governed),
        (
            "exact fmt app.contract --check",
            &[("app.contract", b"component Example\n  view\n    text \"hi\"\n")],
        ),
        (
            "exact check app.contract",
            &[("app.contract", b"component Example\n  view\n    text \"hi\"\n")],
        ),
        ("exact check --grammar-textmate", &[]),
        ("exact check --grammar-treesitter", &[]),
        ("exact setup --check", &[]),
        (
            "exact build web --release --profile direct",
            &[
                (
                    "app.contract",
                    b"component Example:\n  view:\n    text \"Hello\"\n",
                ),
                (
                    "app.json",
                    b"{\"name\":\"Example\",\"app\":{\"id\":\"com.exact.example\",\"name\":\"Example\"}}\n",
                ),
            ],
        ),
        ("exact push --profile app-store", &[]),
        (
            "exact symbolicate fault.json --symbols symbols.json",
            &[
                (
                    "fault.json",
                    br#"{"identity":{"release_id":"r1","binary_digest":"b1","bundle_digest":"u1","platform":"ios","target_arch":"aarch64-apple-ios"},"timestamp_ms":1,"fault":{"kind":"contract-plan-site","site_id":1,"refusal_code":"E"}}"#,
                ),
                (
                    "symbols.json",
                    br#"{"bundle_digest":"u1","binary_digest":"b1","plan_sites":{"1":{"file":"app.contract","line":1,"column":1,"symbol":null}},"ibex_offsets":{},"rust_files":{},"game_sites":{}}"#,
                ),
            ],
        ),
        ("exact migrate --from-exact2", &[]),
        ("exact migrate --stability-inventory", &[]),
        ("exact feedback status", &[]),
        (
            "exact test",
            &[
                (
                    "app.contract",
                    b"component Example
  view
    text \"Hello\" testId=\"greeting\"
",
                ),
                (
                    "app.test.contract",
                    b"test \"greeting\"
  expect tree has \"greeting\"
",
                ),
            ],
        ),
        (
            "exact dev --once",
            &[
                (
                    "app.contract",
                    b"component Example
  view
    text \"Hello\" testId=\"greeting\"
",
                ),
                (
                    "app.json",
                    b"{\"name\":\"Example\",\"app\":{\"id\":\"com.exact.example\",\"name\":\"Example\"}}\n",
                ),
            ],
        ),
    ];
    let mut covered = std::collections::BTreeSet::new();
    let mut failures = Vec::new();
    for (line, files) in cases {
        let (envelope, _scratch) = run(line, files);
        let verb = envelope.verb.clone().unwrap();
        covered.insert(verb.clone());
        if envelope.verdict != Verdict::Pass || envelope.exit_code != 0 {
            failures.push(format!(
                "`{line}`: {:?}\n{:#?}",
                envelope.verdict, envelope.findings
            ));
        }
        let schema = exact_cli::schema::output(exact_cli::operation(&verb).unwrap());
        let json = serde_json::to_value(&envelope).unwrap();
        for e in validate(&schema, &json) {
            failures.push(format!("`{line}`: {e}"));
        }
        let input = exact_cli::schema::input(exact_cli::operation(&verb).unwrap());
        for e in validate(&input, &envelope.receipt.input) {
            failures.push(format!("`{line}` input: {e}"));
        }
    }
    // A verb that reaches a session runs through the built binary, against a running
    // session, in session/tests/notes_cli.rs, with its envelope checked by these schemas.
    let session =
        |op: &exact_cli::spec::OpSpec| op.refusals.iter().any(|id| id.name.starts_with("session."));
    // The update envelope comes from the built command and a signed origin
    // in toolchain/tests/publish_test.py.
    for op in OPERATIONS
        .iter()
        .filter(|op| !session(op) && op.verb != "update")
    {
        if !covered.contains(op.verb) {
            failures.push(format!("no case runs `{}`", op.verb));
        }
    }
    assert!(failures.is_empty(), "\n{}", failures.join("\n"));
}

#[test]
fn fix_writes_the_edit_and_lists_the_rest_as_next() {
    let content = records("colour = blue\n");
    let files: &[(&str, &[u8])] = &[
        ("notes.txt", b"colour = blue\n"),
        ("records.json", content.as_bytes()),
    ];

    let (dry, scratch) = run("exact fix records.json --dry-run", files);
    assert_eq!(
        std::fs::read_to_string(scratch.0.join("notes.txt")).unwrap(),
        "colour = blue\n"
    );
    assert!(dry.artifacts.is_empty());
    assert_eq!(dry.result["files"][0]["outcome"], "would-apply");
    assert_eq!(dry.verdict, Verdict::Pass);

    let (done, scratch) = run("exact fix records.json", files);
    assert_eq!(
        std::fs::read_to_string(scratch.0.join("notes.txt")).unwrap(),
        "colour = green\n"
    );
    assert_eq!(
        done.artifacts[0].revision,
        exact_diag::revision(b"colour = green\n")
    );
    assert_eq!(done.result["items"][0]["record"], "example.rename");
    assert_eq!(done.result["items"][0]["outcome"], "applied");
    assert_eq!(done.result["items"].as_array().unwrap().len(), 1);
    assert_eq!(done.next[0].argv, ["exact", "help"]);
    assert_eq!(done.verdict, Verdict::Pass);
    assert_eq!(
        std::fs::read_dir(&scratch.0).unwrap().count(),
        2,
        "no temporary file is left"
    );
}

#[test]
fn a_stale_envelope_suggests_the_command_that_produced_it() {
    let content = records("colour = red\n");
    let files: &[(&str, &[u8])] = &[
        ("notes.txt", b"colour = blue\n"),
        ("records.json", content.as_bytes()),
    ];
    let (envelope, scratch) = run("exact fix records.json", files);
    assert_eq!(
        std::fs::read_to_string(scratch.0.join("notes.txt")).unwrap(),
        "colour = blue\n"
    );
    assert_eq!(envelope.findings[0].id, "fix.stale-revision");
    let rerun = envelope.next.iter().find(|n| n.argv == ["exact", "check"]);
    assert_eq!(
        rerun.map(|n| n.applicability),
        Some(exact_diag::Applicability::PossiblyWrong)
    );
    assert_eq!(
        (envelope.verdict, envelope.exit_code),
        (Verdict::Findings, 1)
    );
}

/// The schema of `fix`'s output, and so the reference page, states the
/// result's model in the words `exact explain fix.io-failed` prints.
#[test]
fn fix_states_its_model_in_the_same_words_in_its_schema_and_its_rule() {
    let words = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let schema = exact_cli::schema::output(exact_cli::operation("fix").unwrap());
    let said = schema["properties"]["result"]["anyOf"][1]["description"].as_str();
    let said = said.expect("the result schema has a description");
    let rule = exact_diag::catalog::find("fix.io-failed").unwrap().rule;
    assert_eq!(words(said), words(rule));
}

#[test]
fn dev_refuses_unsupported_registered_host_without_session_engine_wording() {
    let (envelope, _) = run("exact dev android", &[]);
    assert_eq!(envelope.verdict, Verdict::Usage);
    assert_eq!(envelope.findings[0].id, "cli.host-unsupported");
    let rendered = exact_cli::render::envelope(&envelope);
    assert!(
        !rendered.contains("session's engine"),
        "non-engine host_optional verb must not suggest session's engine:\n{rendered}"
    );
}

#[test]
fn build_macos_dmg_and_sign_identity_refusal_matrix_and_plan_contract() {
    let app: &[(&str, &[u8])] = &[("app.contract", b"component App\n  view\n    text \"hi\"\n")];

    // `--dmg` on non-macos host is refused loudly.
    let (web_dmg, _) = run("exact build web --release --dmg", app);
    assert_eq!(web_dmg.verdict, Verdict::Usage);
    assert_eq!(web_dmg.findings[0].id, "cli.host-unsupported");

    // `--sign-identity` on non-macos host is refused loudly.
    let (ios_sign, _) = run("exact build ios --release --sign-identity DevID", app);
    assert_eq!(ios_sign.verdict, Verdict::Usage);
    assert_eq!(ios_sign.findings[0].id, "cli.host-unsupported");

    // `--dmg` without `--release` on macOS is refused loudly.
    let (dev_dmg, _) = run("exact build macos --dmg", app);
    assert_eq!(dev_dmg.verdict, Verdict::Usage);
    assert_eq!(dev_dmg.findings[0].id, "cli.argument-malformed");

    // `--sign-identity` without `--release` on macOS is refused loudly.
    let (dev_sign, _) = run("exact build macos --sign-identity DevID", app);
    assert_eq!(dev_sign.verdict, Verdict::Usage);
    assert_eq!(dev_sign.findings[0].id, "cli.argument-malformed");

    // `--sign-identity` combined with `--unsigned` is refused loudly.
    let (both, _) = run(
        "exact build macos --release --unsigned --sign-identity DevID",
        app,
    );
    assert_eq!(both.verdict, Verdict::Usage);
    assert_eq!(both.findings[0].id, "cli.argument-malformed");

    // `--plan` dry-run with `--dmg` passes with schema-valid null packaging fields and `distributable: false`.
    let (plan, _) = run("exact build macos --release --dmg --plan", app);
    assert_eq!(plan.verdict, Verdict::Pass, "{:#?}", plan.findings);
    assert_eq!(plan.result["dmg"], serde_json::Value::Null);
    assert_eq!(plan.result["dsym_archive"], serde_json::Value::Null);
    assert_eq!(plan.result["symbol_archive"], serde_json::Value::Null);
    assert_eq!(plan.result["distributable"], serde_json::json!(false));

    // `exact dev macos --pick` is refused loudly.
    let (pick_mac, _) = run("exact dev macos --pick --once", app);
    assert_eq!(pick_mac.verdict, Verdict::Environment);
    assert_eq!(pick_mac.findings[0].id, "dev.refused");

    // `exact check <host>` reports plan-admission refusals with source ranges across ios/macos/android.
    let unsupported: &[(&str, &[u8])] = &[(
        "app.contract",
        b"component App:\n  view:\n    text \"Hello\" user-select=\"text\"\n",
    )];
    for cmd in [
        "exact check ios app.contract",
        "exact check macos app.contract",
        "exact check android app.contract",
    ] {
        let (checked, _) = run(cmd, unsupported);
        assert_eq!(checked.verdict, Verdict::Findings, "{cmd}: {checked:?}");
        let finding = checked
            .findings
            .iter()
            .find(|f| f.actual.as_deref() == Some("value.style.user_select"))
            .unwrap_or_else(|| {
                panic!(
                    "{cmd} missing value.style.user_select: {:?}",
                    checked.findings
                )
            });
        let range = finding
            .range
            .as_ref()
            .unwrap_or_else(|| panic!("{cmd} finding must carry a source range: {finding:?}"));
        assert_eq!(range.line, 3, "{cmd}: {range:?}");
    }
}

#[test]
fn build_macos_notarization_requires_an_explicit_direct_release_identity() {
    let app: &[(&str, &[u8])] = &[(
        "app.contract",
        b"component App:\n  view:\n    text \"hi\"\n",
    )];
    for bad in [
        "web --release --sign-identity Example",
        "macos --release",
        "macos --release --unsigned --sign-identity Example",
        "macos --release --profile app-store --sign-identity Example",
        "macos --sign-identity Example",
        "macos --release --sign-identity -",
    ] {
        let cmd = format!("exact build {bad} --plan --notary-profile Local");
        let (refusal, _) = run(&cmd, app);
        assert_eq!(refusal.verdict, Verdict::Usage, "{cmd}");
    }
    let (preview, _) = run(
        "exact build macos --release --sign-identity Example --notary-profile Local --dmg --plan",
        app,
    );
    assert_eq!(preview.verdict, Verdict::Pass, "{:?}", preview.findings);
    assert_eq!(preview.result["notarized"], false);
    assert_eq!(preview.result["distributable"], false);
}

#[test]
fn mac_host_packs_require_one_pinned_release_operation() {
    for bad in [
        "ios --release --export-host-pack",
        "macos --export-host-pack",
        "macos --host-pack Pack",
        "macos --release --host-pack Pack --allow-unpinned-host-pack",
        "macos --release --host-pack Pack --export-host-pack",
    ] {
        let cmd = format!("exact build {bad} --plan");
        let (refusal, _) = run(&cmd, &[]);
        assert_eq!(refusal.verdict, Verdict::Usage, "{cmd}");
    }
    for flags in ["--host-pack Pack", "--export-host-pack"] {
        let cmd = format!("exact build macos --release --plan {flags}");
        let (preview, _) = run(&cmd, &[]);
        assert_eq!(
            preview.verdict,
            Verdict::Pass,
            "{cmd}: {:?}",
            preview.findings
        );
        assert!(preview.result["macos_host_pack"].is_null());
    }
}

#[test]
fn ios_collection_preflight_selects_the_standalone_product() {
    let source = include_bytes!("../../apps/notebook-auth/app.contract").as_slice();
    let manifest = include_bytes!("../../apps/notebook-auth/app.json").as_slice();
    let unsigned = include_bytes!("../../apps/notebook/app.json").as_slice();
    let local = include_bytes!("../../apps/notebook/app.contract").as_slice();
    let account = [("app.contract", source), ("app.json", manifest)];
    let bundled = [account[0], account[1], ("app.ibc", &b"fixture"[..])];
    let local_app = [("app.contract", local), ("app.json", unsigned)];
    for (files, reason) in [
        (
            local_app.as_slice(),
            "Ordinary Apple builds do not yet carry origin collections",
        ),
        (bundled.as_slice(), "bundled `app.ibc`"),
    ] {
        let (out, _) = run("exact check ios", files);
        let finding = out
            .findings
            .iter()
            .find(|d| d.message.contains(reason))
            .unwrap_or_else(|| panic!("{reason}: {:?}", out.findings));
        assert_eq!(out.verdict, Verdict::Findings);
        let range = finding.range.as_ref().unwrap();
        assert_eq!(range.file, "app.contract");
        assert!(files[0].1[range.start..].starts_with(b"collection notes"));
    }
    let (supported, _) = run("exact check ios", &account);
    assert_eq!(supported.verdict, Verdict::Pass, "{supported:?}");
}

#[test]
fn ios_geometry_refusal_shows_the_release_only_gesture() {
    let photo = r#"component App
  state value = 0
  action receive(x: number, y: number, scale: number, vx: number, vy: number, vs: number)
    value = 1
  action geometry(bw: number, bh: number, pw: number, ph: number)
    value = 2
  view
    column overflow="hidden"
      column id="photo" width="100%" height="100%" box-sizing="border-box""#;
    let check = |suffix: &str| {
        let src = format!("{photo}{suffix}\n");
        let app = [("app.contract", src.as_bytes())];
        run("exact check ios app.contract", &app).0
    };
    let handle = check("\n        column transformDragFor=\"photo\" transformrelease=receive transformgeometry=geometry");
    assert_eq!(handle.verdict, Verdict::Findings);
    let gesture = r#"gesture="photo-transform()""#;
    assert!(handle.findings[0].message.contains(gesture));
    let release = check(&format!(" {gesture} transformrelease=receive"));
    assert_eq!(release.verdict, Verdict::Pass);
}

#[cfg(target_os = "macos")]
#[test]
fn macos_reader_refusals_are_findings_in_check_and_build() {
    let files: Files = &[(
        "app.contract",
        b"component App:\n  view:\n    iframe \"https://example.invalid\" sandbox=\"\"\n",
    )];
    let (check, _) = run("exact check macos --strict", files);
    let (build, _) = run("exact build macos --release --profile direct", files);
    assert_eq!(check.verdict, Verdict::Findings);
    assert_eq!(build.verdict, check.verdict);
    assert_eq!(build.findings[0].message, check.findings[0].message);
    assert!(check.findings[0].message.contains("iframe"));
}

#[test]
fn ios_and_web_admit_one_height_drag_in_a_keyed_route_stack() {
    let app = [
        (
            "app.json",
            br#"{"name":"Sheets","app":{"id":"dev.exact.sheets","name":"Sheets"}}"#.as_slice(),
        ),
        (
            "app.contract",
            br#"routes nav:
  tab home "/" render=build:
    detail "/detail" render=build
  notfound render=build
component App:
  state sheetPx = 320
  action follow(url: string):
    nav = go(nav, url)
  action goBack:
    nav = back(nav)
  action openSheet:
    nav = push(nav, "/detail")
  action release(height: number, velocity: number):
    sheetPx = height < 300 ? 200 : 400
  view:
    column navigationKey=`${top(nav).id}` navigationBack="back" navigate=follow:
      button "Back" id="back" press=goBack
      button "Open" press=openSheet
      for tab in nav.tabs key=tab.name:
        for entry in tab.stack key=entry.id:
          column navigationKey=`${entry.id}`:
            if entry.name == "detail":
              column id="sheet" width=160 height=sheetPx:
                column heightDragFor="sheet" heightrelease=release height=40 width=160
"#
            .as_slice(),
        ),
    ];
    for command in [
        "exact check ios app.contract",
        "exact check web app.contract",
    ] {
        let (result, _) = run(command, &app);
        assert_eq!(
            result.verdict,
            Verdict::Pass,
            "{command}: {:?}",
            result.findings
        );
    }
}
