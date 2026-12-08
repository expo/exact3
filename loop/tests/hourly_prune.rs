#![cfg(unix)]

#[allow(dead_code)]
mod support;

use exact_loop::{hourly::planned_private_targets, units::Platform};
use serde_json::Value;
use std::collections::BTreeSet;
use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Output;

struct Fixture {
    root: tempfile::TempDir,
    cache: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        let fixture =
            Self { root: tempfile::tempdir().unwrap(), cache: tempfile::tempdir().unwrap() };
        fs::write(fixture.root.path().join(".gitignore"), "/target/\n").unwrap();
        fixture.git(&["init", "-q"]);
        let tables = fixture.root.path().join("loop/tables");
        fs::create_dir_all(&tables).unwrap();
        fs::write(tables.join("recorded.jsonl"), "").unwrap();
        fixture
    }

    fn git(&self, args: &[&str]) {
        let output = support::command_in("git", self.root.path()).args(args).output().unwrap();
        assert!(output.status.success(), "{output:?}");
    }

    fn row(&self, id: &str, fields: &str) {
        let units = self.root.path().join("loop/tables/units");
        fs::create_dir_all(&units).unwrap();
        fs::write(
            units.join(format!("{id}.toml")),
            format!("gate = false\npaths = ['.']\n{fields}\n"),
        )
        .unwrap();
    }

    fn commit(&self) {
        self.git(&["add", "."]);
        self.git(&[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture.invalid",
            "commit",
            "-qm",
            "Fixture inputs hold.",
        ]);
    }

    fn hourly(&self) -> PathBuf {
        self.root.path().join("target/hourly")
    }

    fn with_cargo() -> Self {
        let fixture = Self::new();
        let root = fixture.root.path();
        fs::write(
            root.join("Cargo.toml"),
            "[package]\nname = 'hourly-fixture'\nversion = '0.1.0'\nedition = '2021'\n",
        )
        .unwrap();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("src/lib.rs"), "#[test]\nfn first() {}\n#[test]\nfn second() {}\n")
            .unwrap();
        support::isolate_cargo(root);
        let command = support::command_in("cargo", root)
            .args(["generate-lockfile", "--offline"])
            .output()
            .unwrap();
        assert!(command.status.success(), "{command:?}");
        fixture
    }

    fn cargo_row(&self, check: &str) {
        self.row(
            "fixture",
            &format!(
                "platform = '{}'\npackage = 'hourly-fixture'\ncheck = '{check}'\nbuilds = 'Private fixture'\nexclusive = ['fixture']",
                std::env::consts::OS,
            ),
        );
        self.commit();
    }

    fn command(&self) -> std::process::Command {
        let mut command = support::command_in(env!("CARGO_BIN_EXE_exact-loop"), self.root.path());
        command.args(["hourly", "--cache"]).arg(self.cache.path());
        command.env("EXACT_HOURLY_WORKERS", "2").env("EXACT_HOURLY_TEST_THREADS", "1");
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command().args(args).output().unwrap()
    }
}

fn result(output: &Output) -> Value {
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
    serde_json::from_slice(&output.stdout).unwrap()
}

fn refused(output: &Output, reason: &str) {
    assert!(!output.status.success(), "{output:?}");
    let failure: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(failure["failures"][0]["command"], "scripts/hourly");
    let actual = failure["failures"][0]["reason"].as_str().unwrap();
    assert!(actual.contains(reason), "{actual:?} does not contain {reason:?}");
}

fn stderr(output: &Output) -> &str {
    std::str::from_utf8(&output.stderr).unwrap()
}

fn row_targets(hourly: &Path) -> BTreeSet<PathBuf> {
    fs::read_dir(hourly)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.join("debug").is_dir())
        .collect()
}

/// An early Cargo row plans the whole early target pool.
const EARLY_TARGETS: usize = 4;

fn planned_targets(fixture: &Fixture) -> BTreeSet<PathBuf> {
    let platform = if cfg!(target_os = "macos") { Platform::Macos } else { Platform::Linux };
    planned_private_targets(fixture.root.path(), platform)
        .unwrap()
        .into_iter()
        .filter(|(_, units)| !units.is_empty())
        .map(|(name, _)| fixture.hourly().join(name))
        .collect()
}

#[test]
fn cargo_fixture_has_no_implicit_package_row_on_macos() {
    let fixture = Fixture::with_cargo();
    fixture.cargo_row("cargo test -p hourly-fixture -- first");
    let plan = planned_private_targets(fixture.root.path(), Platform::Macos).unwrap();
    assert!(plan.values().flatten().all(|id| id != "default:hourly-fixture"), "{plan:?}");
}

#[test]
fn timing_paths_ignore_a_directory_at_an_alias_in_hourly() {
    for (record, archive) in [
        ("loop/tables/recorded.jsonl", "loop/src/hourly/recorded.jsonl"),
        ("loop/src/hourly/recorded.jsonl", "loop/tables/recorded.jsonl"),
    ] {
        let fixture = Fixture::with_cargo();
        fixture.cargo_row("cargo test -p hourly-fixture -- first");
        let root = fixture.root.path();
        fs::remove_file(root.join("loop/tables/recorded.jsonl")).unwrap();
        fs::create_dir_all(root.join(record).parent().unwrap()).unwrap();
        fs::write(root.join(record), "").unwrap();
        fs::create_dir_all(root.join(archive)).unwrap();
        fs::write(root.join(archive).join("archive.md"), "An archive.\n").unwrap();
        fixture.commit();
        let result = result(&fixture.run(&["--no-prune"]));
        assert!(
            result["commands"].as_array().unwrap().iter().any(|row| {
                row["units"] == serde_json::json!(["fixture"]) && row["status"] == "passed"
            }),
            "{result}"
        );
    }
}

#[test]
fn timing_paths_prune_without_parsing_dispatch_timings() {
    let fixture = Fixture::with_cargo();
    fixture.cargo_row("cargo test -p hourly-fixture -- first");
    let live = planned_targets(&fixture);
    assert_eq!(live.len(), EARLY_TARGETS);
    let live_target = live.first().unwrap();
    let (stale, _) = protected_paths(&fixture);
    fs::create_dir(live_target).unwrap();
    fs::write(live_target.join("payload"), "live").unwrap();
    fs::write(fixture.root.path().join("loop/tables/recorded.jsonl"), "malformed\n").unwrap();
    fixture.commit();

    let pruned = fixture.run(&["--prune-only"]);
    assert!(pruned.status.success() && pruned.stdout.is_empty(), "{pruned:?}");
    assert!(!stale.exists(), "stale target survived pruning");
    assert_eq!(fs::read_to_string(live_target.join("payload")).unwrap(), "live");
    refused(&fixture.run(&["--no-prune"]), "loop/tables/recorded.jsonl:1:");
}

#[test]
fn timing_paths_plan_private_targets_without_parsing_dispatch_timings() {
    let fixture = Fixture::with_cargo();
    fixture.cargo_row("cargo test -p hourly-fixture -- first");
    let live = planned_targets(&fixture);
    assert_eq!(live.len(), EARLY_TARGETS);
    fs::write(fixture.root.path().join("loop/tables/recorded.jsonl"), "malformed\n").unwrap();
    fixture.commit();
    assert_eq!(planned_targets(&fixture), live);
}

#[test]
fn hourly_command_identity_survives_reordering_and_changes_with_the_check() {
    let fixture = Fixture::with_cargo();
    fixture.cargo_row("cargo test -p hourly-fixture -- first");
    result(&fixture.run(&[]));
    let original = planned_targets(&fixture);
    assert_eq!(original.len(), EARLY_TARGETS);
    let built = row_targets(&fixture.hourly());
    assert!(built.len() == 1 && built.is_subset(&original), "{built:?}");

    fixture.row("earlier", &format!("platform = '{}'\ncheck = 'true'", std::env::consts::OS));
    fixture.commit();
    result(&fixture.run(&[]));
    assert_eq!(planned_targets(&fixture), original, "inserting a row changed the key");
    assert_eq!(row_targets(&fixture.hourly()), built);

    // An early row's changed check reuses its warm pool slot rather than a new directory.
    fixture.cargo_row("cargo test -p hourly-fixture -- second");
    result(&fixture.run(&[]));
    assert_eq!(planned_targets(&fixture), original);
    assert_eq!(row_targets(&fixture.hourly()), built);

    // A row with its own target is keyed by its command.
    let publisher = |filter: &str| {
        fixture.row(
            "fixture",
            &format!(
                "platform = '{}'\npackage = 'hourly-fixture'\ncheck = 'cargo test -p hourly-fixture -- {filter}'\npublishes = 'cache:fixture'\nexclusive = ['cache:fixture']",
                std::env::consts::OS,
            ),
        );
        fixture.commit();
        planned_targets(&fixture)
    };
    let first = publisher("first");
    assert_eq!(first.len(), 1);
    assert!(first.is_disjoint(&original));
    assert_eq!(planned_targets(&fixture), first);
    assert!(publisher("second").is_disjoint(&first), "changed check reused the old key");
}

#[test]
fn hourly_pruning_keeps_live_targets_and_retires_a_changed_command() {
    let fixture = Fixture::with_cargo();
    fixture.cargo_row("cargo test -p hourly-fixture -- first");
    result(&fixture.run(&[]));
    let pool = planned_targets(&fixture);
    let old = row_targets(&fixture.hourly());
    assert!(old.len() == 1 && old.is_subset(&pool), "{old:?}");
    let stale = fixture.hourly().join("1".repeat(64));
    fs::create_dir(&stale).unwrap();
    for target in &old {
        fs::write(target.join("payload"), b"live payload").unwrap();
    }
    let pruned = fixture.run(&["--prune-only"]);
    for target in &old {
        assert_eq!(fs::read(target.join("payload")).unwrap(), b"live payload");
    }
    assert!(pruned.status.success(), "{pruned:?}");
    assert!(pruned.stdout.is_empty());
    assert!(!stale.exists());
    assert_eq!(row_targets(&fixture.hourly()), old);
    assert!(stderr(&pruned).contains("1 directories removed, free space "));
    assert!(stderr(&pruned).contains("bytes (change about "));

    // A changed early command keeps building in the pool, which pruning keeps.
    fixture.cargo_row("cargo test -p hourly-fixture -- second");
    result(&fixture.run(&["--no-prune"]));
    assert_eq!(planned_targets(&fixture), pool);
    assert_eq!(row_targets(&fixture.hourly()), old);
    let pruned = fixture.run(&["--prune-only"]);
    assert!(pruned.status.success(), "{pruned:?}");
    assert_eq!(row_targets(&fixture.hourly()), old);
}

/// Whether a prune kept the daily row's private target and the daily records, and removed
/// the stale target.
fn kept_daily(daily: &Path, records: &Path, stale: &Path) -> Result<(), String> {
    match (fs::read(daily.join("payload")), fs::read(records.join("record.json"))) {
        (Ok(target), Ok(record)) if target == b"daily" && record == b"{}" && !stale.exists() => {
            Ok(())
        }
        (target, record) => Err(format!(
            "daily target {target:?}, daily record {record:?}, stale target left {}",
            stale.exists()
        )),
    }
}

#[test]
fn an_hourly_prune_keeps_the_daily_rows_target_and_records() {
    let fixture = Fixture::with_cargo();
    let root = fixture.root.path();
    fixture.row(
        "daily",
        &format!(
            "platform = '{}'\npackage = 'hourly-fixture'\ncheck = 'cargo test -p hourly-fixture -- second'\npublishes = 'cache:daily'\nexclusive = ['cache:daily']\ndaily = true",
            std::env::consts::OS,
        ),
    );
    fixture.cargo_row("cargo test -p hourly-fixture -- first");
    let host = if cfg!(target_os = "macos") { Platform::Macos } else { Platform::Linux };
    let plan = planned_private_targets(root, host).unwrap();
    let (daily, _) = plan.iter().find(|(_, ids)| ids.as_slice() == ["daily"]).unwrap();
    let daily = fixture.hourly().join(daily);
    let records = fixture.cache.path().join("daily");
    let prepare = || {
        let (stale, _) = protected_paths(&fixture);
        for (directory, file, bytes) in
            [(&daily, "payload", "daily"), (&records, "record.json", "{}")]
        {
            fs::create_dir_all(directory).unwrap();
            fs::write(directory.join(file), bytes).unwrap();
        }
        stale
    };
    let stale = prepare();
    let pruned = fixture.run(&["--prune-only"]);
    assert!(pruned.status.success(), "{pruned:?}");
    kept_daily(&daily, &records, &stale).unwrap();
}

#[test]
fn hourly_pruning_preserves_shared_workspace_and_foreign_payloads() {
    let fixture = Fixture::with_cargo();
    fixture.cargo_row("cargo test --workspace -- first");
    let live = planned_targets(&fixture);
    assert!(!live.is_empty());
    let (stale, _) = protected_paths(&fixture);
    let shared = fixture.hourly().join("prebuilt-artifacts");
    let foreign = fixture.hourly().join("row-products");
    for (directory, bytes) in live
        .iter()
        .map(|path| (path, b"workspace payload".as_slice()))
        .chain([(&shared, b"shared payload".as_slice()), (&foreign, b"foreign payload".as_slice())])
    {
        fs::create_dir(directory).unwrap();
        fs::write(directory.join("payload"), bytes).unwrap();
    }

    let pruned = fixture.run(&["--prune-only"]);
    assert!(pruned.status.success(), "{pruned:?}");
    assert!(!stale.exists());
    for path in live {
        assert!(!path.join("debug").exists());
        assert_eq!(
            fs::read(path.join("payload")).as_deref().ok(),
            Some(b"workspace payload".as_slice()),
            "the workspace payload must survive pruning"
        );
    }
    assert_eq!(
        fs::read(shared.join("payload")).as_deref().ok(),
        Some(b"shared payload".as_slice()),
        "the shared payload must survive pruning"
    );
    assert_eq!(
        fs::read(foreign.join("payload")).as_deref().ok(),
        Some(b"foreign payload".as_slice()),
        "the foreign payload must survive pruning"
    );
}

#[test]
fn hourly_pruning_unlinks_live_workspace_links_and_removes_stale_workspace_targets() {
    let fixture = Fixture::with_cargo();
    let root = fixture.root.path();
    let platform = std::env::consts::OS;
    for workspace in ["live", "stale"] {
        fs::create_dir_all(root.join(workspace).join("src")).unwrap();
        fs::write(
            root.join(workspace).join("Cargo.toml"),
            format!("[package]\nname = '{workspace}'\nversion = '0.1.0'\nedition = '2021'\n[workspace]\n"),
        ).unwrap();
        fs::write(root.join(workspace).join("src/lib.rs"), "#[test] fn fixture() {}").unwrap();
        let output = support::command_in("cargo", root)
            .args([
                "generate-lockfile",
                "--offline",
                "--manifest-path",
                &format!("{workspace}/Cargo.toml"),
            ])
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        fixture.row(workspace, &format!("platform = '{platform}'\ncheck = 'cargo test --offline --manifest-path {workspace}/Cargo.toml --lib fixture'"));
    }
    fixture.commit();
    let host = if cfg!(target_os = "macos") { Platform::Macos } else { Platform::Linux };
    let targets = planned_private_targets(root, host).unwrap();
    let target = |id: &str| {
        let (name, _) = targets.iter().find(|(_, ids)| ids.iter().any(|row| row == id)).unwrap();
        fixture.hourly().join(name)
    };
    let (live, stale) = (target("live"), target("stale"));
    assert_ne!(live, stale);
    fs::remove_file(root.join("loop/tables/units/stale.toml")).unwrap();
    fixture.commit();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("payload"), b"outside").unwrap();
    fs::create_dir_all(&stale).unwrap();
    fs::write(stale.join("payload"), b"stale").unwrap();
    symlink(outside.path(), &live).unwrap();

    let output = fixture.run(&[]);
    assert!(
        !live.is_symlink() && !stale.exists(),
        "pruning kept a live symlink or stale workspace directory: link={} stale={}",
        live.is_symlink(),
        stale.exists()
    );
    let record = result(&output);
    let live_row = record["commands"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["units"].as_array().unwrap().contains(&Value::from("live")))
        .unwrap();
    assert_eq!(live_row["status"], "passed", "{live_row}");
    assert!(!live.is_symlink() && live.join("debug").is_dir(), "live target: {live:?}");
    assert!(!stale.exists(), "stale target: {stale:?}");
    assert_eq!(fs::read(outside.path().join("payload")).unwrap(), b"outside");
    assert!(!outside.path().join("debug").exists(), "Cargo followed the live symlink");
}

#[test]
fn hourly_pruning_unlinks_links_and_reports_foreign_names() {
    let fixture = Fixture::with_cargo();
    fixture.cargo_row("cargo test -p hourly-fixture -- first");
    let hourly = fixture.hourly();
    fs::create_dir_all(&hourly).unwrap();
    let outside = tempfile::tempdir().unwrap();
    let survivor = outside.path().join("2".repeat(64));
    fs::create_dir(&survivor).unwrap();
    fs::write(survivor.join("payload"), b"outside").unwrap();
    let link = hourly.join("2".repeat(64));
    let stale = hourly.join("3".repeat(64));
    let shared = hourly.join("prebuilt-artifacts");
    let foreign = hourly.join("foreign");
    fs::create_dir(&stale).unwrap();
    fs::create_dir(&shared).unwrap();
    symlink(outside.path(), &link).unwrap();
    symlink(outside.path(), stale.join("nested-link")).unwrap();
    symlink(outside.path(), &foreign).unwrap();
    let output = fixture.run(&["--prune-only"]);
    assert_eq!(fs::read(survivor.join("payload")).unwrap(), b"outside");
    assert!(output.status.success(), "{output:?}");
    assert!(link.symlink_metadata().is_err());
    assert!(!stale.exists());
    assert!(shared.is_dir());
    assert!(foreign.is_symlink());
    let summary = stderr(&output);
    assert_eq!(summary.lines().count(), 1, "{summary:?}");
    assert!(summary.contains("1 directories removed") && summary.contains("1 entries left alone"));
    assert!(summary.contains("\"foreign\""));
}

#[test]
fn hourly_refuses_symlinks_at_target_and_hourly() {
    for link_target in [true, false] {
        let fixture = Fixture::with_cargo();
        fixture.cargo_row("cargo test -p hourly-fixture -- first");
        let outside = tempfile::tempdir().unwrap();
        let hourly = fixture.hourly();
        let (link, destination) = if link_target {
            let target = hourly.parent().unwrap();
            let moved = outside.path().join("target");
            fs::rename(target, &moved).unwrap();
            (target, moved)
        } else {
            (hourly.as_path(), outside.path().to_owned())
        };
        let keep_root = if link_target { destination.join("hourly") } else { destination.clone() };
        let keep = keep_root.join("4".repeat(64));
        fs::create_dir_all(&keep).unwrap();
        fs::write(keep.join("payload"), b"outside").unwrap();
        symlink(&destination, link).unwrap();
        let output = fixture.run(&["--prune-only"]);
        assert_eq!(fs::read(keep.join("payload")).unwrap(), b"outside");
        refused(&output, "target/hourly");
        assert!(link.is_symlink());
    }
}

#[test]
fn hourly_finishes_an_interrupted_prune_and_dispatches() {
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    let fixture = Fixture::with_cargo();
    fixture.cargo_row("cargo test -p hourly-fixture -- first");
    let stale = fixture.hourly().join("5".repeat(64));
    fs::create_dir_all(&stale).unwrap();
    for index in 0..8192 {
        fs::write(stale.join(index.to_string()), b"stale").unwrap();
    }
    let files: Vec<_> =
        fs::read_dir(&stale).unwrap().map(|entry| entry.unwrap().file_name()).collect();
    let first = stale.join(files.first().unwrap());
    let last = stale.join(files.last().unwrap());
    let mut prune = fixture.command().arg("--prune-only").stderr(Stdio::null()).spawn().unwrap();
    let pid = prune.id() as libc::pid_t;
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut interrupted = false;
    while Instant::now() < deadline && prune.try_wait().unwrap().is_none() {
        if !first.exists() && last.is_file() {
            assert_eq!(unsafe { libc::kill(pid, libc::SIGSTOP) }, 0);
            let busy = fixture.run(&["--prune-only"]);
            let partial = !first.exists() && last.is_file();
            prune.kill().unwrap();
            prune.wait().unwrap();
            refused(&busy, "hourly-lock-busy");
            interrupted = partial;
            break;
        }
        std::thread::sleep(Duration::from_micros(100));
    }
    if prune.try_wait().unwrap().is_none() {
        prune.kill().unwrap();
        prune.wait().unwrap();
    }
    assert!(interrupted, "the original stale name must contain the remaining entries");
    assert_eq!(result(&fixture.run(&[]))["passed"], true);
    assert!(!stale.exists());
}

#[test]
fn hourly_holds_one_checkout_lock_from_prune_through_publication() {
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    let fixture = Fixture::with_cargo();
    fixture.cargo_row("cargo test -p hourly-fixture -- first");
    fixture.row(
        "waiting",
        &format!(
            "platform = '{}'\ncheck = 'touch .git/started; while test ! -f .git/release; do sleep 0.02; done'",
            std::env::consts::OS
        ),
    );
    fixture.commit();
    let stale = fixture.hourly().join("7".repeat(64));
    fs::create_dir_all(&stale).unwrap();
    let child = fixture.command().stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let git = fixture.root.path().join(".git");
    let deadline = Instant::now() + Duration::from_secs(30);
    while !git.join("started").exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    let started = git.join("started").exists();
    let pruned_before_dispatch = !stale.exists();
    let unpublished = !fixture.cache.path().join("hourly").exists();
    let busy = fixture.run(&["--prune-only"]);
    fs::write(git.join("release"), "").unwrap();
    let dispatched = child.wait_with_output().unwrap();
    assert!(started, "the hourly row did not start: {dispatched:?}");
    assert!(pruned_before_dispatch);
    assert!(unpublished);
    refused(&busy, "hourly-lock-busy");
    let record = result(&dispatched);
    assert_eq!(record["passed"], true);
    assert!(Path::new(record["path"].as_str().unwrap()).is_file());
}

fn mask_fields(record: &mut Value, names: &[&str], replacement: Value) {
    for name in names {
        let field = record.get_mut(name).unwrap_or_else(|| panic!("missing record field {name}"));
        assert_eq!(std::mem::discriminant(field), std::mem::discriminant(&replacement), "{name}");
        *field = replacement.clone();
    }
}

fn assert_main_record(run: &Output) {
    let path = result(run)["path"].as_str().unwrap().to_owned();
    let bytes = fs::read(path).unwrap();
    assert!(!std::str::from_utf8(&bytes).unwrap().contains("hourly prune:"));
    let mut record: Value = serde_json::from_slice(&bytes).unwrap();
    let mut expected: Value =
        serde_json::from_str(include_str!("fixtures/hourly-main-record.json")).unwrap();
    assert_eq!(record["host_os"], std::env::consts::OS);
    assert_eq!(record["host_arch"], std::env::consts::ARCH);
    mask_fields(
        &mut record,
        &[
            "load_before",
            "load_after",
            "host_os",
            "host_arch",
            "processor_class",
            "revision",
            "tree",
        ],
        "".into(),
    );
    mask_fields(
        &mut record,
        &["makespan_seconds", "processor_seconds", "quiet_seconds"],
        0.0.into(),
    );
    let commands = record["commands"].as_array_mut().unwrap();
    let workspace: Vec<_> =
        commands.extract_if(.., |row| row["units"].as_array().unwrap().is_empty()).collect();
    let implicit_passes = workspace.iter().filter(|row| row["status"] == "passed").count() as u64;
    record["passed_count"] = (record["passed_count"].as_u64().unwrap() - implicit_passes).into();
    let command = &mut record["commands"][0];
    mask_fields(
        command,
        &[
            "build_seconds",
            "build_start_offset_seconds",
            "seconds",
            "start_offset_seconds",
            "processor_seconds",
        ],
        0.0.into(),
    );
    if cfg!(debug_assertions) {
        mask_fields(&mut command["dispatch_work"], &["scheduler_visits"], 0.into());
        let work = record["dispatch_work"].as_object_mut().unwrap();
        for (key, total) in work {
            let count = total.as_u64().unwrap();
            *total = if key == "scheduler_visits" {
                0.into()
            } else {
                (count
                    - workspace
                        .iter()
                        .map(|row| row["dispatch_work"][key].as_u64().unwrap())
                        .sum::<u64>())
                .into()
            };
        }
    } else {
        expected.as_object_mut().unwrap().remove("dispatch_work");
        let row = expected["commands"][0].as_object_mut().unwrap();
        row.remove("dispatch_work");
        row.remove("test_cases");
    }
    assert_eq!(record, expected);
}

#[test]
fn hourly_no_prune_keeps_entries_and_records_match_main() {
    let fixture = Fixture::with_cargo();
    fixture.cargo_row("cargo test -p hourly-fixture -- first");
    let stale = fixture.hourly().join("6".repeat(64));
    fs::create_dir_all(&stale).unwrap();
    let run = |args: &[&str]| {
        fixture.command().env("EXACT_HOURLY_WORKERS", "1").args(args).output().unwrap()
    };
    let skipped = run(&["--no-prune"]);
    assert!(stale.is_dir());
    assert!(!stderr(&skipped).contains("hourly prune:"));
    assert_main_record(&skipped);
    let pruned = run(&[]);
    assert!(!stale.exists());
    assert!(stderr(&pruned).contains("hourly prune:"));
    assert_main_record(&pruned);
}

#[test]
fn hourly_summary_counts_untraced_apple_simulator_rows() {
    let fixture = Fixture::with_cargo();
    let simulator = |id| {
        fixture.row(
            id,
            &format!("check = 'true # {id}'\nplatform = 'macos'\nexclusive = ['simulator']"),
        );
    };
    simulator("untraced-existing");
    fixture.cargo_row("cargo test -p hourly-fixture -- first");
    simulator("untraced-new");
    simulator("traced");
    fixture.row("non-simulator", "check = 'true # non-simulator'");
    let trace = fixture.root.path().join("loop/src/hourly/apple-trace.json");
    fs::create_dir_all(trace.parent().unwrap()).unwrap();
    fs::write(
        trace,
        r#"[{"id":"traced","command":"true # traced","provisional":true,"writes":[]}]"#,
    )
    .unwrap();
    fixture.commit();

    let output = fixture.run(&["--no-prune"]);
    result(&output);
    let summary = stderr(&output);
    assert!(summary.contains("hourly: 2 Apple simulator rows have no trace entry"), "{summary}");
    assert!(
        summary.contains(
            "provisional Apple trace for traced; run scripts/hourly refresh-apple-trace traced"
        ),
        "{summary}"
    );
}

#[test]
fn hourly_refuses_pruning_from_a_subdirectory_of_the_worktree() {
    let fixture = Fixture::new();
    let subdirectory = fixture.root.path().join("nested");
    let stale = subdirectory.join("target/hourly").join("d".repeat(64));
    fs::create_dir_all(&stale).unwrap();
    fs::write(stale.join("payload"), b"keep").unwrap();
    refused(
        &fixture.command().args(["--prune-only", "--root"]).arg(&subdirectory).output().unwrap(),
        "hourly-root",
    );
    assert_eq!(fs::read(stale.join("payload")).unwrap(), b"keep");
}

#[cfg(target_os = "linux")]
#[test]
fn hourly_keeps_digests_with_only_mac_rows_on_linux() {
    no_private_targets(Some("platform = 'macos'\ncheck = 'exit 1'"), false);
}

#[cfg(target_os = "linux")]
#[test]
fn hourly_keeps_digests_with_only_shell_rows() {
    no_private_targets(Some("platform = 'linux'\ncheck = 'true'"), true);
}

#[cfg(target_os = "linux")]
#[test]
fn hourly_keeps_digests_without_declared_rows() {
    no_private_targets(None, false);
}

#[cfg(target_os = "linux")]
fn no_private_targets(fields: Option<&str>, dispatches: bool) {
    let fixture = Fixture::new();
    if let Some(fields) = fields {
        fixture.row("host", fields);
    }
    fixture.commit();
    let (stale, other) = protected_paths(&fixture);
    let only = fixture.run(&["--prune-only"]);
    let ordinary = fixture.run(&[]);
    for output in [&only, &ordinary] {
        assert!(output.status.success(), "{output:?}");
        assert_eq!(
            stderr(output).lines().next(),
            Some("hourly prune: skipped because no private targets are live")
        );
    }
    assert!(only.stdout.is_empty());
    if dispatches {
        assert_eq!(result(&ordinary)["commands"].as_array().unwrap().len(), 1);
    } else {
        assert_eq!(ordinary.stdout, b"hourly: no commands are due on Linux\n");
        assert!(!fixture.cache.path().join("hourly").exists());
    }
    for path in [stale, other] {
        assert_eq!(fs::read(path.join("payload")).unwrap(), b"keep");
    }
}

fn protected_paths(fixture: &Fixture) -> (PathBuf, PathBuf) {
    let first = fixture.hourly().join("a".repeat(64));
    let second = fixture.hourly().join("b".repeat(64));
    for path in [&first, &second] {
        fs::create_dir_all(path).unwrap();
        fs::write(path.join("payload"), b"keep").unwrap();
    }
    (first, second)
}

#[test]
fn hourly_refuses_a_stale_cargo_target_from_the_environment() {
    let fixture = Fixture::with_cargo();
    fixture.cargo_row("cargo test -p hourly-fixture -- first");
    let (protected, other) = protected_paths(&fixture);
    let run = fixture
        .command()
        .env("CARGO_TARGET_DIR", protected.join("uncreated-target"))
        .args(["--prune-only"])
        .output()
        .unwrap();
    refused(&run, "Cargo target directory");
    for path in [protected, other] {
        assert_eq!(fs::read(path.join("payload")).unwrap(), b"keep");
    }
}

#[test]
fn hourly_refuses_a_stale_cargo_target_from_config() {
    let fixture = Fixture::with_cargo();
    fixture.cargo_row("cargo test -p hourly-fixture -- first");
    let (protected, _) = protected_paths(&fixture);
    let root = fixture.root.path();
    fs::create_dir_all(root.join(".cargo")).unwrap();
    symlink(protected.join("uncreated-target"), root.join("alias")).unwrap();
    fs::write(
        root.join(".cargo/config.toml"),
        "[build]\ntarget-dir = 'alias'\nbuild-dir = 'other'\n",
    )
    .unwrap();
    refused(&fixture.run(&["--prune-only"]), "Cargo target directory");
    assert_eq!(fs::read(protected.join("payload")).unwrap(), b"keep");
}

#[test]
fn hourly_refuses_a_stale_cache_and_shared_preparation_directory() {
    let fixture = Fixture::with_cargo();
    fixture.cargo_row("cargo test -p hourly-fixture -- first");
    let (protected, other) = protected_paths(&fixture);
    let cache_path = protected.join("uncreated-cache");
    let output =
        fixture.command().args(["--prune-only", "--cache"]).arg(&cache_path).output().unwrap();
    refused(&output, "hourly record directory");
    for path in [&protected, &other] {
        assert_eq!(fs::read(path.join("payload")).unwrap(), b"keep");
    }
    symlink(&protected, fixture.hourly().join("prebuilt-artifacts")).unwrap();
    refused(&fixture.run(&["--prune-only"]), "shared preparation directory");
    for path in [protected, other] {
        assert_eq!(fs::read(path.join("payload")).unwrap(), b"keep");
    }
}

#[test]
fn hourly_protects_joined_cache_destinations() {
    for child in [
        "hourly",
        "hourly-subset",
        "daily",
        "daily-subset",
        "all-tiers",
        "all-tiers-subset",
        "receipts",
        "qualifications",
        "qualification-inputs",
        "failed-qualifications",
    ] {
        let fixture = Fixture::with_cargo();
        fixture.cargo_row("cargo test -p hourly-fixture -- first");
        let (stale, other) = protected_paths(&fixture);
        let nested = stale.join("nested");
        fs::create_dir(&nested).unwrap();
        symlink(&nested, fixture.cache.path().join(child)).unwrap();
        let output = fixture.run(&[]);
        refused(&output, "uses an hourly entry due for pruning");
        assert!(String::from_utf8_lossy(&output.stdout).contains(child));
        for path in [stale, other] {
            assert_eq!(fs::read(path.join("payload")).unwrap(), b"keep");
        }
        assert!(fs::read_dir(&nested).unwrap().next().is_none());
    }
}

#[test]
fn hourly_accepts_configured_paths_under_foreign_names() {
    let fixture = Fixture::with_cargo();
    fixture.cargo_row("cargo test -p hourly-fixture -- first");
    let (stale, _) = protected_paths(&fixture);
    let foreign = fixture.hourly().join("row-products");
    fs::create_dir(&foreign).unwrap();
    fs::write(foreign.join("payload"), b"keep").unwrap();
    let output =
        fixture.command().args(["--prune-only", "--cache"]).arg(&foreign).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert!(!stale.exists());
    assert_eq!(fs::read(foreign.join("payload")).unwrap(), b"keep");
}

#[test]
fn hourly_protects_a_case_alias_on_a_case_insensitive_volume() {
    let fixture = Fixture::with_cargo();
    fixture.cargo_row("cargo test -p hourly-fixture -- first");
    let (stale, other) = protected_paths(&fixture);
    let alias = fixture.hourly().join("A".repeat(64));
    if alias.exists() {
        let output = fixture
            .command()
            .env("CARGO_TARGET_DIR", alias.join("new"))
            .args(["--prune-only"])
            .output()
            .unwrap();
        refused(&output, "Cargo target directory");
        for path in [stale, other] {
            assert_eq!(fs::read(path.join("payload")).unwrap(), b"keep");
        }
    }
}

#[test]
fn hourly_refuses_every_duplicate_final_unit_id() {
    let fixture = Fixture::new();
    let root = fixture.root.path();
    fs::create_dir(root.join("copied")).unwrap();
    fs::write(
        root.join("copied/fixture.toml"),
        r#"
["a.b"]
check = "true"
gate = false
paths = ["."]
[a.b]
check = "true"
gate = false
paths = ["."]
["c.d"]
check = "true"
gate = false
paths = ["."]
[c.d]
check = "true"
gate = false
paths = ["."]
"#,
    )
    .unwrap();
    let (stale, _) = protected_paths(&fixture);
    let output = fixture.run(&["--prune-only"]);
    for duplicate in ["copied/fixture.toml#a.b", "copied/fixture.toml#c.d"] {
        refused(&output, duplicate);
    }
    assert_eq!(fs::read(stale.join("payload")).unwrap(), b"keep");
}
