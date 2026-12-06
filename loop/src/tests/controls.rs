use super::*;

const TABLE: &str = "---\ncheck = 'true # leaf'\ngate = true\nbudget_ms = 1000\npackage = 'leaf'\n---\ncheck = 'true # app'\ngate = true\nbudget_ms = 1000\npackage = 'app'\n---\ncheck = 'true # tables'\nwhole_tables = true\ngate = true\nbudget_ms = 1000\npaths = ['loop/tables', 'copied', 'Cargo.toml']\n";

fn fixture() -> Repo {
    let repo = Repo::new();
    repo.write_units(TABLE);
    repo.write("copied/empty.toml", "");
    repo.commit();
    let mut options = repo.options();
    options.all = true;
    assert!(gate(&options).passed);
    repo
}

fn check(repo: &Repo, selected: &[&str], rerun: &[&str]) {
    let result = repo.gate();
    assert!(result.passed, "{result:?}");
    assert!(result.passed_units.iter().all(|p| !p.reused), "stale receipt accepted: {result:?}");
    let actual: BTreeSet<_> = result.passed_units.iter().map(|p| p.key.command.clone()).collect();
    assert_eq!(
        actual,
        selected.iter().map(|cmd| crate::receipt::component(cmd)).collect(),
        "{result:?}"
    );
    let mut options = repo.options();
    options.all = true;
    let result = gate(&options);
    assert!(result.passed, "{result:?}");
    let stale: BTreeSet<_> =
        result.passed_units.iter().filter(|p| !p.reused).map(|p| p.key.command.as_str()).collect();
    // Selection just ran these; all other receipts must still be reusable.
    assert!(stale.is_empty(), "unexpected invalidation: {result:?}");
    for command in rerun {
        assert!(actual.contains(&crate::receipt::component(command)), "{result:?}");
    }
}

#[test]
fn row_addition_budget_and_command_changes_only_read_the_changed_row() {
    let repo = fixture();
    for (edit, own) in [
        (
            format!("{TABLE}---\ncheck = 'true # spare'\ngate = true\nbudget_ms = 1000\npackage = 'spare'\n"),
            "true # spare",
        ),
        (TABLE.replacen("budget_ms = 1000", "budget_ms = 1100", 1), "true # leaf"),
        (TABLE.replace("true # leaf", "true # changed"), "true # changed"),
    ] {
        repo.write_units(&edit);
        check(&repo, &[own, "true # tables"], &[own]);
    }
}

#[test]
fn new_workspace_member_does_not_invalidate_existing_members() {
    let repo = fixture();
    repo.write("new/Cargo.toml", "[package]\nname = 'new'\nversion = '0.1.0'\nedition = '2021'\n");
    repo.write("new/src/lib.rs", PASSING);
    repo.write(
        "Cargo.toml",
        "[workspace]\nmembers = ['leaf', 'app', 'spare', 'new']\nresolver = '2'\n",
    );
    repo.command(&["cargo", "generate-lockfile", "--offline"]);
    check(&repo, &["cargo test -p new", "true # tables"], &["cargo test -p new"]);
}

#[test]
fn workspace_dependency_entry_selects_its_users_and_their_closure() {
    let repo = fixture();
    repo.write("leaf/Cargo.toml", "[package]\nname = 'leaf'\nversion = '0.1.0'\nedition = '2021'\n[dependencies]\nspare.workspace = true\n");
    repo.write("Cargo.toml", "[workspace]\nmembers = ['leaf', 'app', 'spare']\nresolver = '2'\n[workspace.dependencies]\nspare = { path = 'spare' }\n");
    repo.command(&["cargo", "generate-lockfile", "--offline"]);
    check(&repo, &["true # leaf", "true # app", "true # tables"], &["true # leaf", "true # app"]);
}

#[test]
fn profile_and_global_setting_changes_refuse_every_old_receipt() {
    let repo = fixture();
    repo.write("Cargo.toml", "[workspace]\nmembers = ['leaf', 'app', 'spare']\nresolver = '2'\n[profile.test]\nopt-level = 1\n");
    let result = repo.gate();
    assert!(result.passed, "{result:?}");
    assert_eq!(result.cost.units_reused, 0, "{result:?}");
    assert_eq!(result.passed_units.len(), 4, "{result:?}");
}

#[test]
fn copied_rows_and_explicit_control_readers_keep_unrelated_receipts() {
    let repo = fixture();
    repo.write("pieces.toml", "# pieces\n");
    repo.write(
        "owners.toml",
        &[
            ".gitignore",
            "Cargo.toml",
            "Cargo.lock",
            "leaf",
            "app",
            "spare",
            "loop",
            "copied",
            "pieces.toml",
            "owners.toml",
        ]
        .iter()
        .map(|p| format!("[[owner]]\npath = {p:?}\nowner = 'fixture'\n"))
        .collect::<String>(),
    );
    repo.write(
        "copied/empty.toml",
        "[[copy]]\ncheck = 'true # copy'\npackage = 'leaf'\ngate = true\nbudget_ms = 1000\n",
    );
    check(&repo, &["true # copy", "true # tables"], &["true # copy"]);
    let table = fs::read_to_string(repo.directory.path().join("copied/empty.toml")).unwrap();
    repo.write(
        "copied/empty.toml",
        &format!("[[copy]]\ncheck = 'true # unrelated'\npackage = 'spare'\ngate = false\n{table}"),
    );
    let result = repo.gate();
    assert!(result.passed, "{result:?}");
    assert_eq!(result.passed_units.len(), 2, "{result:?}");
    assert!(result
        .passed_units
        .iter()
        .any(|p| p.key.command == crate::receipt::component("true # copy") && p.reused));
}

#[test]
fn an_obsolete_loop_exception_cannot_change_pricing_or_the_deadline() {
    let repo = Repo::new();
    repo.write_units("---\ncheck = 'true # first'\ngate = true\nbudget_ms = 32000\nmeasured_ms = 16000\npaths = ['loop']\n---\ncheck = 'true # second'\ngate = true\nbudget_ms = 30000\nmeasured_ms = 15000\npaths = ['loop']\n");
    let mut options = repo.options();
    options.budget = Duration::from_secs(30);
    let price = || repo.units().budget_report().1;
    let ordinary = price();
    assert!(ordinary.iter().any(|e| e.starts_with("loop: blocking measurements sum to 31000 ms")));
    repo.write("loop/tables/loop-exception.toml", "name = 'fixture'\nmeasured_ms = 31000\nheadroom_percent = 15\nreason = 'Fixture would lift the bound.'\n");
    assert_eq!(price(), ordinary);
    let result =
        gate_with(&options, |_, _, _| Ok(process::Output { success: true, ..Default::default() }));
    assert_eq!(result.budget_ms, 30000, "{result:?}");
    assert!(!result.passed, "{result:?}");
}

#[test]
fn a_row_every_path_runs_takes_at_most_a_tenth_of_the_path_bound() {
    let repo = Repo::new();
    let row = |ms: u64| {
        format!("---\ncheck = 'true # everywhere'\ngate = true\nbudget_ms = {}\nmeasured_ms = {ms}\npaths = ['.']\n", ms * 2)
    };
    repo.write_units(&row(3000));
    assert_eq!(repo.units().budget_report().1, Vec::<String>::new());
    repo.write_units(&row(24000));
    let errors = repo.units().budget_report().1;
    assert!(
        errors.iter().any(|e| e.contains("true # everywhere") && e.contains("3000 ms")),
        "{errors:?}"
    );
    let split = "---\ncheck = 'true # whole'\ngate = false\npaths = ['.']\n";
    repo.write_units(&format!("{split}{}", row(1000)));
    assert_eq!(
        repo.units().budget_report().1,
        Vec::<String>::new(),
        "an hourly whole with a blocking subset"
    );
}

#[test]
fn changing_prepare_refuses_the_old_receipt_and_reports_the_failure() {
    let repo = fixture();
    repo.write_units(&TABLE.replacen(
        "check = 'true # leaf'",
        "check = 'true # leaf'\nprepare = 'exit 7'",
        1,
    ));
    let result = repo.gate();
    assert!(!result.passed, "{result:?}");
    assert!(result.failures.iter().any(|f| f.command == "exit 7"));
    assert_eq!(result.cost.units_reused, 0);
}

#[test]
fn a_deleted_base_only_input_does_not_change_identical_tree_receipts() {
    let repo = fixture();
    repo.write("leaf/removed", "old input\n");
    repo.commit();
    fs::remove_file(repo.directory.path().join("leaf/removed")).unwrap();
    repo.commit();
    let mut options = repo.options();
    options.base = "main^".into();
    options.all = true;
    let first = gate(&options);
    assert!(first.passed, "{first:?}");
    let current = super::receipts::all(&repo);
    assert!(current.passed_units.iter().all(|p| p.reused), "{current:?}");
}

#[test]
fn hourly_settings_select_the_policy_without_invalidating_blocking_checks() {
    for settings in [
        "[settings]\nsimulator_limit = 1\n",
        "[settings.hourly_builds]\n\"true # leaf\" = 'The hourly hook may compile.'\n",
        "[settings.hourly_resources]\n\"true # leaf\" = ['build-directory']\n",
    ] {
        let repo = fixture();
        let table = repo.units_text();
        repo.write_units(&(settings.to_string() + &table));
        let result = repo.gate();
        assert!(result.passed, "{result:?}");
        let commands: Vec<_> = result.passed_units.iter().map(|u| u.key.command.as_str()).collect();
        assert_eq!(
            commands,
            [crate::receipt::component("true # tables")],
            "hourly metadata widened the blocking selection"
        );
    }
    let repo = fixture();
    let table = repo.units_text();
    repo.write_units(&("[settings]\nselection_margin_ms = 20000\n".to_string() + &table));
    let result = repo.gate();
    assert!(result.passed, "{result:?}");
    assert!(
        result
            .passed_units
            .iter()
            .any(|u| u.key.command == crate::receipt::component("true # leaf")),
        "blocking-setting seed must still widen"
    );
}

#[test]
fn direct_unit_directory_readers_follow_edits_without_widening_other_units() {
    let repo = fixture();
    repo.write(
        "loop/tables/units/shard-coverage.toml",
        "check = 'true # shard coverage'\ngate = true\nbudget_ms = 1000\npaths = ['loop/tables/units']\n",
    );
    repo.commit();
    super::receipts::all(&repo);
    let file = "loop/tables/units/row-000.toml";
    let row = fs::read_to_string(repo.directory.path().join(file)).unwrap();
    repo.write(file, &format!("{row}reason = 'An added case.'\n"));
    check(
        &repo,
        &["true # leaf", "true # tables", "true # shard coverage"],
        &["true # shard coverage"],
    );
}

#[test]
fn an_explicit_unit_file_input_selects_its_reader_and_invalidates_its_receipt() {
    let repo = fixture();
    let target = "loop/tables/units/inspected.toml";
    let reader = "loop/tables/units/reader.toml";
    let inspected = "check = 'true # inspected'\ngate = false\npaths = ['spare']\n";
    repo.write(target, inspected);
    repo.write(reader, &format!("check = 'true # explicit reader'\ngate = true\nbudget_ms = 1000\nmeasured_ms = 1\npaths = ['{target}']\n"));
    repo.commit();
    let mut all = repo.options();
    all.all = true;
    let command = "true # explicit reader";
    let key = crate::receipt::component(command);
    let first = gate(&all);
    assert!(first.passed, "{first:?}");
    assert!(first.passed_units.iter().any(|p| p.key.command == key && !p.reused), "{first:?}");
    let warm = gate(&all);
    assert!(warm.passed_units.iter().any(|p| p.key.command == key && p.reused), "{warm:?}");

    repo.write(target, &format!("{inspected}reason = 'The inspected input changed.'\n"));
    check(&repo, &[command, "true # tables"], &[command]);
}

#[test]
fn schema_one_verdicts_keep_the_exceptions_list_readers_require() {
    #[derive(serde::Deserialize)]
    struct Reader {
        schema: u32,
        exceptions: Vec<String>,
    }
    let repo = fixture();
    let text = serde_json::to_string(&repo.gate()).unwrap();
    let verdict: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(verdict["exceptions"], serde_json::json!([]), "{text}");
    let read: Reader = serde_json::from_str(&text).unwrap();
    assert_eq!((read.schema, read.exceptions.len()), (1, 0));
}

#[test]
fn measuring_an_hourly_row_reads_a_shared_blocking_command_under_blocking_rules() {
    let repo = Repo::new();
    // The output names Bun's command but carries no Bun summary: hourly rules pass it, and
    // blocking completion rules refuse it.
    let check = "echo bun test ./leaf/fixture.test.mjs";
    let table = |gate: bool| {
        format!("---\ncheck = '{check}'\ngate = false\npackage = 'leaf'\n---\ncheck = '{check}'\ngate = {gate}\npackage = 'app'\nmeasured_ms = 1\nbudget_ms = 100\n")
    };
    repo.write_units(&table(true));
    let root = repo.directory.path();
    let before = repo.units_text();
    let report = crate::measure::measure(root, &["row-000".into()], false).unwrap();
    assert_eq!(report["passed"], false, "{report}");
    let failure = report["failures"][0].as_str().unwrap();
    assert!(failure.contains("test-filter-empty"), "{report}");
    assert_eq!(repo.units_text(), before, "an unqualified reading reached the blocking row");
    repo.write_units(&table(false));
    let report = crate::measure::measure(root, &["row-000".into()], true).unwrap();
    assert_eq!(report["passed"], true, "hourly rules refused the control: {report}");
    assert_eq!(report["measurements"].as_array().unwrap().len(), 2, "{report}");
}
