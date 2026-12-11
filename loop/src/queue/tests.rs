use super::*;
use crate::tests::Repo;

fn integrated_gate(
    options: &GateOptions,
    revision: &str,
    dry: bool,
    refused: Option<&str>,
    admission: bool,
) -> GateReport {
    crate::gate::evaluate(
        options,
        crate::gate::Invocation::Integration { revision, refused, admission },
        dry,
        crate::tests::fixture_commands(Default::default()),
    )
}

pub(crate) fn submit(options: &SubmitOptions) -> QueueVerdict {
    run(options, Mode::Submit, integrated_gate)
}

fn check(options: &SubmitOptions, use_tip_message: bool) -> QueueVerdict {
    run(options, Mode::Check { use_tip_message, admission: false }, integrated_gate)
}

fn check_admission(options: &SubmitOptions, use_tip_message: bool) -> QueueVerdict {
    run(options, Mode::Check { use_tip_message, admission: true }, integrated_gate)
}

pub(super) fn setup() -> (Repo, SubmitOptions, String) {
    let repo = Repo::new();
    let table = [
        ".gitignore",
        "Cargo.toml",
        "Cargo.lock",
        "leaf",
        "app",
        "spare",
        "owners.toml",
        "copied",
        "loop",
    ]
    .iter()
    .map(|p| format!("[[owner]]\npath = {p:?}\nowner = \"fixture\"\n"))
    .collect::<String>();
    repo.write("owners.toml", &table);
    repo.commit();
    let before = git(repo.directory.path(), &["rev-parse", "main"]).unwrap();
    repo.command(&["git", "checkout", "-qb", "lane/fixture"]);
    repo.write("leaf/src/lib.rs", "pub fn value() -> u8 { 2 }\n");
    repo.commit();
    let deny = repo.cache.path().join("deny.txt");
    fs::write(&deny, "# no additional fixture rules\n").unwrap();
    let options = SubmitOptions {
        root: repo.directory.path().into(),
        branch: "lane/fixture".into(),
        message: "The fixture returns its new value.".into(),
        owner: "fixture".into(),
        owner_override: None,
        cache: repo.cache.path().into(),
        deny: Some(deny),
    };
    (repo, options, before)
}

#[test]
fn admission_preview_shows_the_qualified_processor_verdict_for_the_same_tree() {
    let (repo, queue_options, _) = setup();
    let fixture_command = "mkdir -p target; printf x >> target/runs";
    repo.write_units(&format!(
        "---\ncheck = {fixture_command:?}\ngate = true\npackage = 'leaf'\nmeasured_ms = 100\nbudget_ms = 500\n"
    ));
    repo.commit();
    let mut options = repo.options();
    options.remeasure = Some("all".into());
    assert!(check_admission(&queue_options, false).budget_misses.is_empty());
    let mut calls = 0;
    let soft = crate::gate::run_gate(
        &options,
        |root, command, allowance, _| {
            let mut output = crate::process::shell(root, command, Instant::now() + allowance)?;
            if command == fixture_command {
                calls += 1;
                output.cpu_ms = 301;
            }
            Ok(output)
        },
        crate::tests::fixture_commands(Default::default()),
        crate::gate::Invocation::Qualification,
    );
    assert!(soft.verdict.passed, "{soft:?}");
    assert_eq!(calls, 1);
    assert_eq!(soft.verdict.budget_misses.first().map(|miss| miss.observed_ms), Some(301));
    let preview = check_admission(&queue_options, false);
    assert_eq!(preview.budget_misses.len(), 1, "{preview:?}");
    assert_eq!(preview.budget_misses[0].observed_ms, 301);
    assert_eq!(preview.gate.unwrap().verdict.cost.units_run, 0);
    for (second_ms, passes) in [(6_500, false), (50, true)] {
        let mut calls = 0;
        let mut work = crate::work::Work::default();
        work.fixture_processor_bounds = true;
        let qualified = crate::gate::run_gate(
            &options,
            |root, command, allowance, _| {
                let mut output = crate::process::shell(root, command, Instant::now() + allowance)?;
                if command == fixture_command {
                    calls += 1;
                    output.cpu_ms = if calls == 1 { 6_000 } else { second_ms };
                }
                Ok(output)
            },
            crate::tests::fixture_commands(work),
            crate::gate::Invocation::Qualification,
        );
        let admission = check_admission(&queue_options, false);
        let gate = admission.gate.as_ref().unwrap();
        let preview = serde_json::to_value(&admission.budget_misses).unwrap();
        let recorded = serde_json::to_value(&qualified.verdict.budget_misses).unwrap();
        assert_eq!(preview, recorded, "{admission:?}");
        assert_eq!(recorded[0]["confirmation"]["observed_ms"], second_ms);
        assert!(recorded[0]["confirmation"]["reason"].as_str().unwrap().contains("6000 ms"));
        assert_eq!(qualified.verdict.passed, passes, "{qualified:?}");
        assert_eq!(gate.verdict.tree, qualified.verdict.tree);
        assert!(admission.passed, "{admission:?}");
        assert_eq!(gate.verdict.not_run.as_deref(), Some("admission only"));
        assert_eq!(gate.verdict.cost.units_run, 0);
        assert_eq!(calls, 2);
        if passes {
            let preview = check(&queue_options, false);
            assert!(preview.passed, "{preview:?}");
            assert_eq!(preview.cost.units_run, 0);
            assert_eq!(preview.cost.units_reused, 1);
            assert_eq!(serde_json::to_value(&preview.budget_misses).unwrap(), recorded);
            let landing = submit(&queue_options);
            assert!(landing.passed, "{landing:?}");
            assert_eq!(landing.cost.units_run, 0);
            let path = landing.qualification.unwrap();
            let landed: serde_json::Value = crate::read_json(Path::new(&path)).unwrap().unwrap();
            assert_eq!(landed["budget_misses"], recorded);
            assert_eq!(landed["gate"]["budget_misses"], recorded);
        }
    }
    repo.write("leaf/src/lib.rs", "pub fn value() -> u8 { 3 }\n");
    repo.commit();
    assert!(check_admission(&queue_options, false).budget_misses.is_empty());
}

#[test]
fn blank_separated_own_row_appends_without_override() {
    shared_rows("append");
}

#[test]
fn blank_separated_own_row_inserts_without_override() {
    shared_rows("insert");
}

#[test]
fn blank_separated_own_row_removes_without_override() {
    shared_rows("remove");
}

#[test]
fn blank_separated_own_row_removes_at_end_without_override() {
    shared_rows("remove-end");
}

#[test]
fn papercut_rows_own() {
    shared_rows("own");
}

#[test]
fn papercut_rows_foreign() {
    shared_rows("foreign");
}

#[test]
fn papercut_rows_reorder() {
    shared_rows("reorder");
}

#[test]
fn papercut_rows_ceiling() {
    shared_rows("ceiling");
}

fn shared_rows(change: &str) {
    let (repo, options, _) = setup();
    let owners = fs::read_to_string(repo.directory.path().join("owners.toml")).unwrap();
    let owners = owners
        .replace("path = \"loop\"\nowner = \"fixture\"", "path = \"loop\"\nowner = \"table\"");
    repo.write("owners.toml", &format!("{owners}\n[[owner]]\npath = 'pieces.toml'\nowner = 'table'\n[[shared]]\nfile = 'pieces.toml'\narray = 'piece'\nkey = 'path'\n"));
    let a = "[[piece]]\npath = 'leaf'\n# Room for the interface.\nceiling = 3\n";
    let b = "[[piece]]\npath = 'loop'\nceiling = 4\n";
    let c = "[[piece]]\npath = 'app'\nexception = 'data'\nreason = 'A fixture.'\n";
    let d = "[[piece]]\npath = 'loop/other'\nceiling = 4\n";
    let before = match change {
        "append" => b.to_string(),
        "insert" => format!("{b}{d}"),
        "remove" => format!("{b}\n{c}\n{d}"),
        "remove-end" => format!("{b}\n{c}"),
        _ => format!("{a}{b}"),
    };
    repo.write("pieces.toml", &before);
    repo.commit();
    let base = git(repo.directory.path(), &["rev-parse", "HEAD"]).unwrap();
    repo.command(&["git", "update-ref", "refs/heads/main", &base]);
    match change {
        "append" => repo.write("pieces.toml", &format!("{b}\n{c}")),
        "insert" => repo.write("pieces.toml", &format!("{b}\n{c}\n{d}")),
        "remove" => repo.write("pieces.toml", &format!("{b}{d}")),
        "remove-end" => repo.write("pieces.toml", b),
        "own" => {
            repo.write("pieces.toml", &format!("{a}{b}[[piece]]\npath = 'app'\nceiling = 2\n"));
            repo.write(
                "loop/tables/units/leaf-test.toml",
                "package = 'leaf'\ncheck = 'cargo test -p leaf'\ngate = true\nbudget_ms = 1000\n",
            );
        }
        "foreign" => repo.write("pieces.toml", &format!("{a}{}", b.replace("4", "5"))),
        "reorder" => repo.write("pieces.toml", &format!("{b}{a}")),
        _ => repo.write(
            "pieces.toml",
            &format!(
                "{}{b}",
                a.replace(
                    "ceiling = 3",
                    "ceiling = 3\ngrow = [[3, 'The interface carries another field.']]"
                )
                .replace("Room for the interface.", "The interface carries another field.")
            ),
        ),
    }
    repo.commit();
    let result = submit(&options);
    if matches!(change, "remove" | "remove-end") {
        assert!(!result.passed, "{result:?}");
        assert!(result.landed.is_none(), "{result:?}");
        assert_eq!(git(repo.directory.path(), &["rev-parse", "main"]).unwrap(), base);
        let failures = result.gate.unwrap().verdict.failures;
        assert!(
            failures.iter().any(|finding| finding
                .reason
                .contains("piece[app]: retain the row or name a covering parent")),
            "{failures:?}"
        );
        return;
    }
    assert_eq!(
        result.passed,
        matches!(change, "own" | "ceiling" | "append" | "insert"),
        "{change}: {result:?}"
    );
    if result.passed {
        let record = fs::read_to_string(result.qualification.unwrap()).unwrap();
        let record: serde_json::Value = serde_json::from_str(&record).unwrap();
        let expected = if change == "own" {
            vec![
                "pieces.toml#piece[app]: owners.toml row app allows fixture",
                "loop/tables/units/leaf-test.toml: owners.toml row leaf allows fixture",
            ]
        } else if change == "ceiling" {
            vec!["pieces.toml#piece[leaf]: owners.toml row leaf allows fixture"]
        } else {
            vec!["pieces.toml#piece[app]: owners.toml row app allows fixture"]
        };
        for row in expected {
            assert!(
                record["authorized_rows"].as_array().unwrap().iter().any(|r| r == row),
                "{record}"
            );
        }
    } else {
        assert!(result.failures[0].reason.starts_with("ownership:"), "{result:?}");
        assert!(result.failures[0].reason.contains(if change == "foreign" {
            "piece[loop]"
        } else {
            "pieces.toml"
        }));
    }
}

#[test]
fn budget_misses_land_once_with_a_record_and_hard_failures_never_retry() {
    for (cpu, success, lands) in [(1001, true, true), (10001, true, false), (1001, false, false)] {
        let (repo, options, before) = setup();
        let mut calls = 0;
        let result = submit_with(&options, |o, _| {
            calls += 1;
            crate::gate::run_gate(
                o,
                |_, command, _, _| {
                    let build = command.ends_with("--no-run");
                    Ok(crate::process::Output {
                        success: build || success,
                        timed_out: false,
                        code: Some(if build || success { 0 } else { 7 }),
                        log: String::new(),
                        elapsed_ms: if build { 1 } else { cpu },
                        cpu_ms: if build { 1 } else { cpu },
                    })
                },
                std::rc::Rc::default(),
                crate::gate::Invocation::Fixture,
            )
        });
        assert_eq!(result.passed, lands, "{result:?}");
        assert_eq!(calls, 1);
        if lands {
            let record: serde_json::Value =
                serde_json::from_slice(&fs::read(result.qualification.unwrap()).unwrap()).unwrap();
            assert_eq!(record["budget_misses"][0]["unit"], "default:leaf");
            assert_eq!(record["budget_misses"][0]["observed_ms"], cpu);
            assert_eq!(record["budget_misses"][0]["measured_ms"], 1000);
            assert_eq!(record["budget_misses"][0]["budget_ms"], 1000);
        } else {
            assert_eq!(git(repo.directory.path(), &["rev-parse", "main"]).unwrap(), before);
        }
    }
}

#[test]
fn squash_preserves_main_only_paths_and_records_qualification() {
    let (repo, options, before) = setup();
    // Move main independently without switching this checkout.
    let other = tempfile::tempdir().unwrap();
    repo.command(&["git", "worktree", "add", "--detach", other.path().to_str().unwrap(), "main"]);
    fs::write(other.path().join("spare/main-only.txt"), "keep\n").unwrap();
    git(other.path(), &["add", "."]).unwrap();
    git(
        other.path(),
        &["-c", "commit.gpgsign=false", "commit", "-qm", "An unrelated input holds."],
    )
    .unwrap();
    let parent = git(other.path(), &["rev-parse", "HEAD"]).unwrap();
    repo.command(&["git", "update-ref", "refs/heads/main", &parent, &before]);
    repo.command(&["git", "worktree", "remove", other.path().to_str().unwrap()]);
    let result = submit(&options);
    assert!(result.passed, "{result:?}");
    let stdout = serde_json::to_value(&result).unwrap();
    let landed = result.landed.unwrap();
    assert_eq!(git(repo.directory.path(), &["rev-parse", "main^"]).unwrap(), parent);
    assert_eq!(git(repo.directory.path(), &["show", "main:spare/main-only.txt"]).unwrap(), "keep");
    assert_eq!(
        git(repo.directory.path(), &["show", "-s", "--format=%B", "main"]).unwrap(),
        options.message
    );
    let record: serde_json::Value =
        serde_json::from_slice(&fs::read(result.qualification.unwrap()).unwrap()).unwrap();
    assert_eq!(record["revision"], landed);
    assert!(record["gate"]["passed"].as_bool().unwrap());
    // Seconds are floats: a value read back from JSON may differ in its last digit.
    for key in ["build_seconds", "test_seconds"] {
        let (a, b) = (stdout["cost"][key].as_f64().unwrap(), record["cost"][key].as_f64().unwrap());
        assert!((a - b).abs() < 1e-9, "{key}: {a} and {b}");
    }
    assert_eq!(record["cost"]["units_run"], result.cost.units_run);
    assert_eq!(record["cost"]["units_reused"], result.cost.units_reused);
}

#[test]
fn ownership_bounce_leaves_main_and_worktree_unchanged_and_override_records_reason() {
    let (repo, mut options, before) = setup();
    options.owner = "different".into();
    let denied = submit(&options);
    assert!(!denied.passed);
    assert!(denied.failures[0].reason.contains("row leaf allows fixture"));
    assert_eq!(git(repo.directory.path(), &["rev-parse", "main"]).unwrap(), before);
    options.owner_override = Some("The path owner delegated this change.".into());
    let accepted = submit(&options);
    assert!(accepted.passed, "{accepted:?}");
    let record: serde_json::Value =
        serde_json::from_slice(&fs::read(accepted.qualification.unwrap()).unwrap()).unwrap();
    assert_eq!(record["owner_override"], options.owner_override.unwrap());
}

#[test]
fn a_message_failure_starts_no_gate_and_main_stays() {
    let (repo, mut options, before) = setup();
    options.message = ["See issue ", "37"].concat();
    repo.write("leaf/src/lib.rs", "#[test] fn refuses() { panic!(\"deliberate\"); }\n");
    repo.commit();
    let result = submit(&options);
    assert!(!result.passed, "{result:?}");
    assert!(result.gate.is_none());
    assert!(result.failures[0].reason.contains("message: issue-reference"), "{result:?}");
    assert_eq!(git(repo.directory.path(), &["rev-parse", "main"]).unwrap(), before);
}

#[test]
fn lock_excludes_second_writer_and_releases_on_drop() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("queue.lock");
    let first = Lease::acquire(&path, Duration::from_secs(30)).unwrap();
    assert!(Lease::acquire(&path, Duration::from_secs(30)).err().unwrap().contains("holder PID"));
    drop(first);
    assert!(Lease::acquire(&path, Duration::from_secs(30)).is_ok());
}

#[test]
fn expired_lease_refuses_landing_and_cannot_be_stolen_while_live() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("queue.lock");
    let lease = Lease::acquire(&path, Duration::ZERO).unwrap();
    assert!(lease.check().unwrap_err().contains("expired"));
    assert!(Lease::acquire(&path, Duration::from_secs(30)).is_err());
    drop(lease);
    assert!(Lease::acquire(&path, Duration::from_secs(30)).is_ok());
}

fn advance_main(repo: &Repo, base: &str, content: &str) -> String {
    let blob = repo.cache.path().join("main-file");
    fs::write(&blob, content).unwrap();
    let hash = git(repo.directory.path(), &["hash-object", "-w", blob.to_str().unwrap()]).unwrap();
    let index = repo.cache.path().join("main-index");
    let env = [("GIT_INDEX_FILE", index.as_path())];
    capture(repo.directory.path(), &["git", "read-tree", base], &env, None).unwrap();
    capture(
        repo.directory.path(),
        &["git", "update-index", "--cacheinfo", "100644", &hash, "leaf/src/lib.rs"],
        &env,
        None,
    )
    .unwrap();
    let tree = capture(repo.directory.path(), &["git", "write-tree"], &env, None).unwrap();
    let parent = git(
        repo.directory.path(),
        &["commit-tree", tree.trim(), "-p", base, "-m", "The main input holds."],
    )
    .unwrap();
    repo.command(&["git", "update-ref", "refs/heads/main", &parent, base]);
    parent
}

#[test]
fn three_way_merge_preserves_both_edits_in_one_file() {
    let (repo, options, _) = setup();
    // Separate functions give Git an unchanged context between the edits.
    let original = "pub fn first() -> u8 { 1 }\n\n// separator\n\npub fn last() -> u8 { 1 }\n";
    repo.write("leaf/src/lib.rs", original);
    repo.commit();
    let base = git(repo.directory.path(), &["rev-parse", "HEAD"]).unwrap();
    repo.command(&["git", "update-ref", "refs/heads/main", &base]);
    repo.write("leaf/src/lib.rs", &original.replace("first() -> u8 { 1 }", "first() -> u8 { 2 }"));
    repo.commit();
    let parent =
        advance_main(&repo, &base, &original.replace("last() -> u8 { 1 }", "last() -> u8 { 3 }"));
    let result = submit(&options);
    assert!(result.passed, "{result:?}");
    let merged = git(repo.directory.path(), &["show", "main:leaf/src/lib.rs"]).unwrap();
    assert!(
        merged.contains("first() -> u8 { 2 }") && merged.contains("last() -> u8 { 3 }"),
        "{merged}"
    );
    assert_eq!(
        git(repo.directory.path(), &["rev-list", "--parents", "-1", "main"])
            .unwrap()
            .split_whitespace()
            .count(),
        2
    );
    assert_eq!(git(repo.directory.path(), &["rev-parse", "main^"]).unwrap(), parent);
}

#[test]
fn three_way_merge_bounces_overlap_and_delete_modify_by_path() {
    for delete in [false, true] {
        let (repo, options, base) = setup();
        if delete {
            repo.command(&["git", "rm", "leaf/src/lib.rs"]);
            repo.commit();
        }
        let parent = advance_main(&repo, &base, "pub fn value() -> u8 { 3 }\n");
        let result = submit(&options);
        assert!(!result.passed, "{result:?}");
        assert!(
            result.failures[0].reason.contains("conflict")
                && result.failures[0].reason.contains("leaf/src/lib.rs"),
            "{result:?}"
        );
        assert!(result.gate.is_none(), "{result:?}");
        assert_eq!(git(repo.directory.path(), &["rev-parse", "main"]).unwrap(), parent);
    }
}

#[test]
fn papercut_row_boundaries_duplicates_and_unknown_keys_fall_back_to_the_file_owner() {
    let owners = Owners::parse("[[owner]]\npath='p'\nowner='piece'\n[[owner]]\npath='pieces.toml'\nowner='table'\n[[owner]]\npath='owners.toml'\nowner='table'\n[[shared]]\nfile='pieces.toml'\narray='piece'\nkey='path'\n[[shared]]\nfile='owners.toml'\narray='owner'\nkey='path'\n").unwrap();
    let a = "[[piece]]\npath='p'\nceiling=2\n";
    let b = "[[piece]]\npath='p'\nceiling=3\n";
    for (before, after, expected) in [
        (a.to_string(), String::new(), "piece"),
        (a.to_string(), format!("{a}{a}"), "piece"),
        ("[[piece]]\npath='p/a'\n# first\nceiling=2\n[[piece]]\npath='p/b'\n# second\nceiling=3\n".into(), "[[piece]]\npath='p/b'\n# changed formatting\nceiling=3\n[[piece]]\npath='p/a'\n# changed comment\nceiling=2\n".into(), "table"),
        (format!("# outside\n{a}"), a.to_string(), "table"),
        (a.to_string(), format!("{a}unknown=1\n"), "table"),
        (format!("{a}{b}"), format!("{b}{a}"), "table"),
    ] {
        let rows = owners.authorize("pieces.toml", [Ok(before), Ok(after)], Some(&owners), || unreachable!(), |_, _| None);
        assert_eq!(rows[0].as_ref().unwrap().1, expected, "{rows:?}");
    }
    let base = "[[shared]]\nfile='pieces.toml'\narray='piece'\nkey='path'\n[[owner]]\npath='p'\nowner='piece'\n";
    let rows = owners.authorize(
        "owners.toml",
        [Ok(base.into()), Ok(format!("{base}[[owner]]\npath='p/sub'\nowner='piece'\n"))],
        Some(&owners),
        || unreachable!(),
        |_, _| None,
    );
    assert_eq!(rows[0].as_ref().unwrap().1, "piece", "{rows:?}");
}

mod regressions;

mod growth;

#[test]
fn ownership_and_message_refusals_precede_discovery_and_select_no_units() {
    let (repo, mut options, _) = setup();
    for wrong_owner in [true, false] {
        options.owner = if wrong_owner { "wrong" } else { "fixture" }.into();
        options.message = if wrong_owner {
            "The fixture returns its value.".into()
        } else {
            ["See issue ", "37"].concat()
        };
        let mut gate_calls = 0;
        // A scheduling delay before submission must leave this a zero-work refusal.
        if std::env::var_os("EXACT_LOOP_SEED_REFUSAL_DELAY").is_some() {
            std::thread::sleep(Duration::from_millis(1100));
        }
        let result = submit_with(&options, |_, _| {
            gate_calls += 1;
            GateReport::default()
        });
        assert_eq!(gate_calls, 0);
        assert_eq!(result.cost.units_run, 0);
        assert!(result.gate.is_none());
        assert!(!result.failures.is_empty());
        assert!(
            result.failures[0].reason.contains(if wrong_owner { "ownership:" } else { "message:" }),
            "{result:?}"
        );
    }
    assert!(!repo.cache.path().join("queue").exists());
}

#[test]
fn ignored_declarations_cannot_hide_a_failing_default_check() {
    let mut missed = Vec::new();
    for (path, row) in [
        (
            "loop/tables/units/local.toml",
            "check = 'true'\ngate = false\npackage = 'leaf'\n",
        ),
        (
            "copied/local.toml",
            "[[copy]]\npath = 'leaf'\nfrom = 'fixture'\noracle = 'fixture'\ncheck = 'true'\ngate = false\npackage = 'leaf'\n",
        ),
        ("loop/tables/units.toml", "[settings]\nsimulator_limit = 0\n"),
    ] {
        let (repo, options, main) = setup();
        repo.write(".gitignore", &format!("target/\n/{path}\n"));
        repo.write(
            "leaf/src/lib.rs",
            "#[test] fn validates_leaf() { assert_eq!(1, 2, \"fixture failure\"); }\n",
        );
        repo.commit();

        let result = submit_with(&options, |gate, revision| {
            let file = gate.root.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, row).unwrap();
            integrated_gate(gate, revision, false, None, false)
        });
        let gate = &result.gate.as_ref().expect("integrated gate verdict").verdict;
        let refused_leaf = gate.failures.iter().any(|failure| {
            failure.unit == "default:leaf" && failure.reason.contains("fixture failure")
        });
        let unchanged_main = git(repo.directory.path(), &["rev-parse", "main"]).unwrap() == main;
        if !refused_leaf || !unchanged_main || result.landed.is_some() {
            missed.push(format!(
                "{path}: default check refused = {refused_leaf}, main unchanged = {unchanged_main}, landed = {:?}, failures = {:?}",
                result.landed, gate.failures
            ));
        }
    }
    assert!(missed.is_empty(), "{}", missed.join("\n"));
}

#[test]
fn a_verified_tree_with_an_unignored_untracked_file_cannot_land() {
    let (repo, options, main) = setup();
    let path = "leaf/untracked.txt";
    let result = submit_with(&options, |gate, revision| {
        fs::write(gate.root.join(path), "untracked\n").unwrap();
        integrated_gate(gate, revision, false, None, false)
    });
    assert!(result.gate.as_ref().is_some_and(|gate| gate.verdict.passed), "{result:?}");
    assert!(!result.passed && result.landed.is_none(), "{result:?}");
    let reason = &result.failures[0].reason;
    assert!(reason.contains("integration-tree-mismatch") && reason.contains(path), "{reason}");
    assert_eq!(git(repo.directory.path(), &["rev-parse", "main"]).unwrap(), main);
}

#[test]
fn a_gate_pass_without_revision_checks_cannot_land() {
    let (repo, options, main) = setup();
    let result = submit_with(&options, |o, _| {
        let (tree, index) = crate::gate::tree_id(&o.root, None).unwrap();
        GateReport {
            verdict: crate::Verdict { passed: true, tree: Some(tree), ..Default::default() },
            index,
            ..Default::default()
        }
    });
    assert!(!result.passed && result.landed.is_none(), "{result:?}");
    assert!(result.failures[0].reason.contains("no revision checks"), "{result:?}");
    assert_eq!(git(repo.directory.path(), &["rev-parse", "main"]).unwrap(), main);
}

#[test]
fn integration_worktree_reset_purges_leaked_ignored_files_while_keeping_target() {
    let (repo, options, _) = setup();
    repo.command(&["git", "checkout", "-q", "main"]);
    repo.write(".gitignore", "target/\nleaf/leaked.tmp\n");
    repo.write_units(
        "---\ncheck = 'test ! -e leaf/leaked.tmp'\ngate = true\nbudget_ms = 1000\npackage = 'leaf'\n---\ncheck = 'true'\ngate = false\npackage = 'app'\n---\ncheck = 'true'\ngate = false\npackage = 'spare'\n",
    );
    repo.commit();

    // Branch 1's unit writes an ignored file inside `leaf/` (caught by tree-changed and rejected).
    repo.command(&["git", "checkout", "-qb", "lane/poison"]);
    repo.write_units(
        "---\ncheck = 'printf poison > leaf/leaked.tmp'\ngate = true\nbudget_ms = 1000\npackage = 'leaf'\n---\ncheck = 'true'\ngate = false\npackage = 'app'\n---\ncheck = 'true'\ngate = false\npackage = 'spare'\n",
    );
    repo.commit();
    let mut opts = options;
    opts.branch = "lane/poison".into();
    let rejected = submit(&opts);
    assert!(!rejected.passed, "{rejected:?}");

    // Seed a build cache marker under /target in the integration worktree to ensure it survives reset.
    let common = git(repo.directory.path(), &["rev-parse", "--git-common-dir"]).unwrap();
    let common = repo.directory.path().join(common.trim()).canonicalize().unwrap();
    let worktree = opts
        .cache
        .join("queue")
        .join(&digest([common.to_string_lossy().as_bytes()])[..16])
        .join("integration");
    assert!(worktree.join("leaf/leaked.tmp").exists(), "rejected submission created leaked file");
    fs::create_dir_all(worktree.join("target")).unwrap();
    fs::write(worktree.join("target/cache-marker"), "warm\n").unwrap();

    // Branch 2 is clean and expects `leaf/leaked.tmp` to be absent; reset must purge it.
    repo.command(&["git", "checkout", "-q", "main"]);
    repo.command(&["git", "checkout", "-qb", "lane/clean"]);
    repo.write("leaf/src/lib.rs", "pub fn value() -> u8 { 3 }\n");
    repo.commit();
    opts.branch = "lane/clean".into();
    let landed = submit(&opts);
    assert!(landed.passed, "leaked ignored file poisoned clean submission: {landed:?}");
    assert!(!worktree.join("leaf/leaked.tmp").exists());
    assert!(worktree.join("target/cache-marker").exists(), "target build cache must stay warm");
}
