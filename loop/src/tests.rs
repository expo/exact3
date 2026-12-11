use super::*;
use crate::test_environment::{command, command_in, isolate_cargo};
use crate::units::Units;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::time::{Duration, Instant};

pub(crate) fn fixture_commands(mut work: crate::work::Work) -> std::rc::Rc<crate::work::Work> {
    work.fixture_unit_commands = true;
    std::rc::Rc::new(work)
}

pub(crate) fn gate(options: &GateOptions) -> Verdict {
    crate::gate::evaluate(
        options,
        crate::gate::Invocation::Qualification,
        false,
        fixture_commands(Default::default()),
    )
    .verdict
}

pub(crate) fn gate_with(
    options: &GateOptions,
    execute: impl FnMut(&Path, &str, Duration) -> Result<process::Output, String>,
) -> Verdict {
    gate_with_work(options, execute, std::rc::Rc::default())
}
pub(crate) fn gate_with_work(
    options: &GateOptions,
    mut execute: impl FnMut(&Path, &str, Duration) -> Result<process::Output, String>,
    work: std::rc::Rc<crate::work::Work>,
) -> Verdict {
    crate::gate::run_gate(
        options,
        |root, step, budget, _| execute(root, step, budget),
        work,
        crate::gate::Invocation::Fixture,
    )
    .verdict
}

/// A temporary repository with three small crates; `app` depends on `leaf`.
pub(crate) struct Repo {
    pub(crate) directory: tempfile::TempDir,
    pub(crate) cache: tempfile::TempDir,
}

/// Keep Cargo's workspace inventory in a fixture even when the test reads real unit declarations.
pub(crate) fn metadata_fixture(
    root: &std::path::Path,
    deadline: Option<Instant>,
) -> Result<Option<(tempfile::TempDir, std::path::PathBuf)>, String> {
    let checkout = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    if checkout.canonicalize().map_err(|e| e.to_string())? != root {
        return Ok(None);
    }
    let storage = tempfile::tempdir().map_err(|e| e.to_string())?;
    isolate_cargo(storage.path());
    crate::test_environment::link_registry(storage.path()).map_err(|e| e.to_string())?;
    let paths = crate::process::capture(
        root,
        &["git", "ls-files", "-z", "--cached", "--others", "--exclude-standard", "--deduplicate"],
        &[],
        deadline,
    )?;
    for relative in paths.split_terminator('\0') {
        let source = root.join(relative);
        let manifest = matches!(
            source.file_name().and_then(|n| n.to_str()),
            Some("Cargo.toml" | "Cargo.lock")
        );
        if !source.is_file()
            || !(manifest || relative.ends_with(".rs") || relative.starts_with(".cargo/"))
        {
            continue;
        }
        let destination = storage.path().join(relative);
        fs::create_dir_all(destination.parent().unwrap()).map_err(|e| e.to_string())?;
        if manifest {
            fs::copy(source, destination).map_err(|e| e.to_string())?;
        } else {
            std::os::unix::fs::symlink(source, destination).map_err(|e| e.to_string())?;
        }
    }
    let canonical = storage.path().canonicalize().map_err(|e| e.to_string())?;
    Ok(Some((storage, canonical)))
}

pub(crate) const FIXTURE_WAIT: Duration = Duration::from_secs(120);

fn shell_until_ready(
    root: &std::path::Path,
    command: &str,
    ready: &std::path::Path,
    event: &str,
    bound: Duration,
) -> Result<process::Output, String> {
    let deadline = Instant::now() + bound;
    let output =
        process::shell_until(root, command, || ready.exists() || Instant::now() >= deadline)?;
    if !ready.exists() {
        return Err(format!(
            "{event} was not published before command exit or the {bound:?} deadline"
        ));
    }
    Ok(output)
}

// The parent owns this directory. A subprocess records each separate group until it reaps it.
pub(crate) struct FixtureGroups(tempfile::TempDir);

impl FixtureGroups {
    pub(crate) fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    pub(crate) fn path(&self) -> &std::path::Path {
        self.0.path()
    }

    pub(crate) fn reap_abandoned(&self) -> usize {
        let mut count = 0;
        for entry in fs::read_dir(self.path()).unwrap().flatten() {
            let pid: i32 = entry.file_name().to_str().unwrap().parse().unwrap();
            count += usize::from(unsafe { libc::kill(-pid, libc::SIGKILL) } == 0);
            fs::remove_file(entry.path()).unwrap();
        }
        count
    }
}

impl Drop for FixtureGroups {
    fn drop(&mut self) {
        self.reap_abandoned();
    }
}

const PASSING: &str =
    "pub fn value() -> u8 { 1 }\n#[test] fn valid() { assert_eq!(value(), 1); }\n";
const FAILING: &str =
    "pub fn value() -> u8 { 1 }\n#[test] fn valid() { assert_eq!(value(), 2, \"fixture failure\"); }\n";

impl Repo {
    pub(crate) fn new() -> Self {
        let repo =
            Self { directory: tempfile::tempdir().unwrap(), cache: tempfile::tempdir().unwrap() };
        fs::write(repo.cache.path().join("deny.txt"), "# fixture categories\n").unwrap();
        repo.write(".gitignore", "target/\n");
        isolate_cargo(repo.directory.path());
        isolate_cargo(repo.cache.path());
        repo.write(
            "Cargo.toml",
            "[workspace]\nmembers = [\"leaf\", \"app\", \"spare\"]\nresolver = \"2\"\n",
        );
        for name in ["leaf", "app", "spare"] {
            let dependency =
                if name == "app" { "[dependencies]\nleaf = { path = \"../leaf\" }\n" } else { "" };
            repo.write(
                &format!("{name}/Cargo.toml"),
                &format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n{dependency}"),
            );
            repo.write(&format!("{name}/src/lib.rs"), PASSING);
        }
        repo.command(&["git", "init", "-q", "-b", "main"]);
        repo.command(&["git", "config", "user.name", "Fixture"]);
        repo.command(&["git", "config", "user.email", "fixture.invalid"]);
        repo.command(&["cargo", "generate-lockfile", "--offline"]);
        repo.commit();
        repo
    }

    pub(crate) fn write(&self, path: &str, value: &str) {
        let path = self.directory.path().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let value = if path.extension().is_some_and(|e| e == "toml") {
            value
                .split("[[")
                .map(|part| {
                    if regex::Regex::new(r"(?m)^check\s*=").unwrap().is_match(part)
                        && !part.contains("measured_ms")
                    {
                        regex::Regex::new(r"(?m)^budget_ms\s*=\s*([0-9]+)$")
                            .unwrap()
                            .replace_all(part, "budget_ms = $1\nmeasured_ms = $1")
                            .into_owned()
                    } else {
                        part.into()
                    }
                })
                .collect::<Vec<_>>()
                .join("[[")
        } else {
            value.into()
        };
        fs::write(path, value).unwrap();
    }

    pub(crate) fn write_units(&self, fixture: &str) {
        self.write_unit_fixture(fixture, true);
    }

    pub(crate) fn write_unit_fixture(&self, fixture: &str, infer_readings: bool) {
        let root = self.directory.path();
        let directory = root.join("loop/tables/units");
        if directory.exists() {
            for entry in fs::read_dir(&directory).unwrap() {
                fs::remove_file(entry.unwrap().path()).unwrap();
            }
        }
        let mut parts = fixture.split("---\n");
        let settings = parts.next().unwrap().trim();
        if !settings.is_empty() || root.join("loop/tables/units.toml").exists() {
            self.write("loop/tables/units.toml", settings);
        }
        for (index, row) in parts.enumerate() {
            let path = format!("loop/tables/units/row-{index:03}.toml");
            if infer_readings {
                self.write(&path, row);
            } else {
                fs::create_dir_all(&directory).unwrap();
                fs::write(root.join(path), row).unwrap();
            }
        }
    }

    pub(crate) fn units_text(&self) -> String {
        let root = self.directory.path();
        let mut text = fs::read_to_string(root.join("loop/tables/units.toml")).unwrap_or_default();
        if !text.is_empty() {
            text.push('\n');
        }
        let mut paths: Vec<_> = fs::read_dir(root.join("loop/tables/units"))
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect();
        paths.sort();
        for path in paths {
            text.push_str("---\n");
            text.push_str(&fs::read_to_string(path).unwrap());
        }
        text
    }

    pub(crate) fn command(&self, args: &[&str]) {
        let mut command = command_in(args[0], self.directory.path());
        command
            .args(&args[1..])
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("CARGO_NET_OFFLINE", "true");
        let output = process::program(command, Instant::now() + FIXTURE_WAIT).unwrap();
        assert!(!output.timed_out, "{args:?} did not exit within {FIXTURE_WAIT:?}");
        assert!(output.success, "{args:?}: {}", output.log);
    }

    pub(crate) fn commit(&self) {
        self.command(&["git", "add", "."]);
        self.command(&[
            "git",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "Fixture inputs hold.",
        ]);
    }

    pub(crate) fn options(&self) -> GateOptions {
        GateOptions {
            root: self.directory.path().into(),
            cache: self.cache.path().into(),
            base: "main".into(),
            build_budget: Duration::from_secs(1200),
            budget: Duration::from_secs(60),
            deny: Some(self.cache.path().join("deny.txt")),
            all: false,
            remeasure: None,
            build_files: crate::gate::BUILD_FILES,
        }
    }

    fn gate(&self) -> Verdict {
        gate(&self.options())
    }

    fn units(&self) -> Units {
        Units::load(&self.directory.path().canonicalize().unwrap(), None).unwrap()
    }

    pub(crate) fn receipts(&self) -> usize {
        fs::read_dir(self.cache.path().join("receipts")).map_or(0, |d| d.count())
    }
}

fn ran(verdict: &Verdict) -> Vec<(&str, bool)> {
    verdict.passed_units.iter().map(|p| (p.unit.as_str(), p.reused)).collect()
}

fn failed(verdict: &Verdict) -> Vec<&str> {
    verdict.failures.iter().map(|f| f.unit.as_str()).collect()
}

fn selected(units: &Units, changed: &[&str]) -> (Vec<String>, Vec<String>, bool) {
    let changed: BTreeSet<String> = changed.iter().map(|s| s.to_string()).collect();
    let selection =
        units.select(&changed, |p| p.ends_with(".md") || p.starts_with("prose/"), false, None);
    let name = |i: &usize| units.units[*i].id.clone();
    (
        selection.gate.iter().map(name).collect(),
        selection.hourly.iter().map(|(i, _)| name(i)).collect(),
        selection.widened.is_some(),
    )
}

#[test]
fn an_hourly_path_selects_only_its_declaring_row() {
    let repo = Repo::new();
    repo.write("hourly/check.rs", "// Hourly fixture.\n");
    repo.write_units(
        r#"---
check = "true # blocking"
gate = true
budget_ms = 1000
package = "leaf"
---
check = "true # hourly"
gate = false
package = "leaf"
paths = ["hourly/check.rs"]
"#,
    );
    let accepts = |units: &Units| {
        selected(units, &["hourly/check.rs"]) == (vec![], vec!["row-001".into()], false)
    };
    let mut units = Units::load(repo.directory.path(), None).unwrap();
    assert!(accepts(&units), "an hourly path reached a blocking row");
    let blocking = units.units.iter().position(|u| u.id == "row-000").unwrap();
    units.units[blocking].paths.extend(units.inputs["leaf"].iter().cloned());
    assert!(!accepts(&units), "pooling the package paths must fail selection");
    units.units[blocking].paths.clear();
    let (gate, hourly, widened) = selected(&units, &["leaf/src/lib.rs"]);
    assert_eq!(gate, ["row-000"]);
    assert!(hourly.contains(&"row-001".into()));
    assert!(!widened);
}

#[test]
fn a_failing_test_fails_the_gate_and_earns_no_receipt() {
    let repo = Repo::new();
    repo.write("leaf/src/lib.rs", FAILING);
    for _ in 0..2 {
        let verdict = repo.gate();
        assert!(!verdict.passed);
        assert_eq!(failed(&verdict), ["default:leaf"], "{verdict:?}");
        assert!(verdict.failures[0].reason.contains("fixture failure"));
        assert_eq!(verdict.hourly[0].unit, "default:app");
        assert_eq!(repo.receipts(), 0);
    }
}

#[test]
fn a_pass_is_reused_until_its_package_input_changes() {
    let repo = Repo::new();
    repo.write("leaf/src/lib.rs", &format!("{PASSING}// edited\n"));
    let first = repo.gate();
    assert!(first.passed, "{first:?}");
    assert_eq!(ran(&first), [("default:leaf", false)]);
    assert_eq!(repo.receipts(), 1);
    let second = repo.gate();
    assert_eq!(ran(&second), [("default:leaf", true)]);
    repo.write("leaf/notes.txt", "untracked\n");
    let third = repo.gate();
    assert!(third.passed, "{third:?}");
    let mut units = ran(&third);
    units.sort();
    assert_eq!(units, [("default:leaf", false)]);
}

#[test]
fn a_unit_that_writes_into_the_tree_fails_the_run() {
    let repo = Repo::new();
    repo.write_units("---\ncheck = \"printf '// written' >> leaf/src/lib.rs\"\ngate = true\nbudget_ms = 1000\npackage = \"leaf\"\npaths = [\"leaf\"]\n",
    );
    repo.commit();
    repo.write("leaf/src/lib.rs", &format!("{PASSING}// edited\n"));
    let verdict = repo.gate();
    assert!(failed(&verdict).contains(&"tree-changed"), "{verdict:?}");
    let reason = &verdict.failures.iter().find(|f| f.unit == "tree-changed").unwrap().reason;
    assert!(reason.contains("leaf/src/lib.rs"), "{reason}");
    assert_eq!(repo.receipts(), 0);
}

#[test]
fn a_revision_failure_does_not_stop_the_units() {
    let repo = Repo::new();
    repo.write("leaf/src/lib.rs", FAILING);
    repo.write("leaf/notes.txt", &["/", "Users/fixture/notes\n"].concat());
    let verdict = repo.gate();
    let units = failed(&verdict);
    assert!(units.contains(&"revision:home-path"), "{verdict:?}");
    assert!(units.contains(&"default:leaf"), "{verdict:?}");
}

#[test]
fn an_overrun_stops_the_group_and_writes_no_receipt() {
    let repo = Repo::new();
    let ready = repo.cache.path().join("ready");
    use std::io::Read;
    use std::os::unix::{ffi::OsStrExt, fs::OpenOptionsExt};
    let pipe = repo.cache.path().join("descendant");
    let name = std::ffi::CString::new(pipe.as_os_str().as_bytes()).unwrap();
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    let mut reader =
        fs::OpenOptions::new().read(true).custom_flags(libc::O_NONBLOCK).open(&pipe).unwrap();
    let keeper = fs::OpenOptions::new().write(true).open(&pipe).unwrap();
    let check = format!(
        "( touch '{}' && sleep 30 && echo survived ) > '{}' & wait",
        ready.display(),
        pipe.display()
    );
    repo.write_units(&format!(
            "---\ncheck = {check:?}\ngate = true\nbudget_ms = 1000\npaths = [\"data\"]\n---\ncheck = \"true\"\ngate = true\nbudget_ms = 1000\npaths = [\"data\"]\n",
        ),
    );
    repo.write("data/table.txt", "rows\n");
    repo.commit();
    repo.write("data/table.txt", "changed rows\n");
    let mut options = repo.options();
    options.budget = Duration::from_millis(10);
    let mut calls = 0;
    let verdict = crate::gate::gate_with(&options, |root, command, allowance| {
        calls += 1;
        assert_eq!(allowance, options.budget);
        let mut output = shell_until_ready(root, command, &ready, "unit readiness", FIXTURE_WAIT)?;
        assert!(output.timed_out);
        assert_eq!(output.code, None);
        output.elapsed_ms = 10;
        Ok(output)
    });
    assert_eq!(calls, 1);
    assert!(
        verdict.failures.iter().any(|f| f.reason.starts_with("budget-exceeded:")),
        "{verdict:?}"
    );
    assert!(!verdict.not_started.is_empty(), "{verdict:?}");
    assert_eq!(repo.receipts(), 0);
    drop(keeper);
    let deadline = Instant::now() + FIXTURE_WAIT;
    let mut byte = [0];
    loop {
        match reader.read(&mut byte) {
            Ok(0) => break,
            Ok(_) => panic!("background command ran after cancellation"),
            Err(error)
                if error.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(5))
            }
            Err(error) => panic!("descendant pipe did not close after cancellation: {error}"),
        }
    }
}

#[test]
fn copy_tables_accept_measurements_and_refuse_a_check_without_a_tier() {
    let repo = Repo::new();
    repo.write(
        "copied/fixture.toml",
        "[[copy]]\npath = \"leaf\"\nfrom = \"fixture\"\noracle = \"fixture\"\ncheck = \"cargo test -p leaf\"\ngate = true\nbudget_ms = 1000\npackage = \"leaf\"\nmeasured_seconds = 1.5\n[copy.timing]\nwarm = [1, 2]\n",
    );
    let units = repo.units();
    let ids: Vec<_> = units.units.iter().map(|u| u.id.as_str()).collect();
    assert_eq!(ids, ["copied/fixture.toml#copy[0]", "default:app", "default:spare"]);
    repo.write("copied/fixture.toml", "[[copy]]\npath = \"leaf\"\ncheck = \"true\"\n");
    let error = Units::load(repo.directory.path(), None).err().unwrap();
    assert!(error.contains("copied/fixture.toml#copy[0]") && error.contains("no gate"), "{error}");
    repo.write(
        "copied/fixture.toml",
        "[[copy]]\npath = \"leaf\"\ncheck = \"true\"\ngate = true\nbudget_ms = 1000\n",
    );
    let error = Units::load(repo.directory.path(), None).err().unwrap();
    assert!(error.contains("needs paths or package"), "{error}");
    repo.write_units("---\ncheck = \"true\"\ngate = false\ntier = 1\n");
    repo.write("copied/fixture.toml", "");
    let error = Units::load(repo.directory.path(), None).err().unwrap();
    assert!(error.contains("unknown field `tier`"), "{error}");
    let verdict = repo.gate();
    assert_eq!(failed(&verdict), ["discovery"], "{verdict:?}");
}

#[test]
fn selection_follows_paths_and_widens_on_what_is_unknown() {
    let repo = Repo::new();
    repo.write(
        "copied/fixture.toml",
        "[[copy]]\npath = \"spare\"\ncheck = \"cargo test -p spare --lib\"\ngate = false\npackage = \"spare\"\n",
    );
    repo.write_units("---\ncheck = \"cargo test -p app\"\ngate = true\nbudget_ms = 1000\npackage = \"app\"\nblock_on_dependency_change = true\n---\ncheck = \"true\"\ngate = true\nbudget_ms = 1000\npaths = [\"data\"]\n",
    );
    repo.write("data/table.txt", "rows\n");
    let units = repo.units();
    let app = "row-000";
    let data = "row-001";
    let spare = "copied/fixture.toml#copy[0]";
    assert_eq!(selected(&units, &[]), (vec![], vec![], false));
    assert_eq!(
        selected(&units, &["leaf/src/lib.rs"]),
        (vec![app.into(), "default:leaf".into()], vec![], false)
    );
    assert_eq!(selected(&units, &["data/table.txt"]), (vec![data.into()], vec![], false));
    assert_eq!(selected(&units, &["spare/src/lib.rs"]), (vec![], vec![spare.into()], false));
    assert_eq!(selected(&units, &["copied/fixture.toml"]), (vec![], vec![spare.into()], false));
    assert_eq!(selected(&units, &["notes.md", "prose/plan.txt"]), (vec![], vec![], false));
    assert_eq!(selected(&units, &["scripts/AGENTS.md"]), (vec![], vec![], false));
    for unknown in ["Cargo.lock", "scripts/gate", "elsewhere/file.txt", ".gitignore"] {
        let (gate, _, widened) = selected(&units, &[unknown]);
        assert!(widened, "{unknown}");
        assert_eq!(gate, [app, data, "default:leaf"], "{unknown}");
    }
    // Without a blocking declaration the dependent is listed hourly, not run.
    repo.write_units("");
    repo.write("copied/fixture.toml", "");
    let units = repo.units();
    assert_eq!(
        selected(&units, &["leaf/src/lib.rs"]),
        (vec!["default:leaf".into()], vec!["default:app".into()], false)
    );
}

#[test]
fn undeclared_rust_and_build_inputs_are_revision_findings() {
    let repo = Repo::new();
    repo.write("spare/data.txt", "data\n");
    repo.write(
        "leaf/src/lib.rs",
        &format!("{PASSING}pub const DATA: &str = include_str!(\"../../spare/data.txt\");\n"),
    );
    repo.write("app/build.rs", "fn main() {}\n");
    let options =
        checks::CheckOptions { root: repo.directory.path().into(), range: None, deny: None };
    let report = checks::check_fixture(&options).unwrap();
    let found: Vec<_> = report
        .findings
        .iter()
        .filter(|f| f.category == "undeclared-input")
        .map(|f| (f.file.as_str(), f.line))
        .collect();
    assert_eq!(found, [("app/build.rs", 1), ("leaf/src/lib.rs", 3)], "{report:?}");
    repo.write_units("---\ncheck = \"cargo test -p leaf\"\ngate = true\nbudget_ms = 1000\npackage = \"leaf\"\npaths = [\"spare/data.txt\"]\n---\ncheck = \"cargo test -p app\"\ngate = true\nbudget_ms = 1000\npackage = \"app\"\npaths = [\"app\"]\n",
    );
    let report = checks::check_fixture(&options).unwrap();
    assert!(
        report
            .findings
            .iter()
            .any(|f| f.file == "app/build.rs" && f.category == "undeclared-input"),
        "{report:?}"
    );
    let table = repo.units_text();
    for outside in ["spare/data.txt", "."] {
        repo.write_units(&table.replace("paths = [\"app\"]", &format!("paths = [{outside:?}]")));
        let report = checks::check_fixture(&options).unwrap();
        assert!(!report.findings.iter().any(|f| f.category == "undeclared-input"), "{report:?}");
    }
    // The declared input now selects the unit that reads it.
    let (gate, _, _) = selected(&repo.units(), &["spare/data.txt"]);
    assert!(gate.contains(&"row-000".to_string()), "{gate:?}");
}

#[test]
fn hourly_paths_cannot_silence_undeclared_input_for_blocking_units() {
    let repo = Repo::new();
    repo.write("spare/shared.txt", "data\n");
    repo.write(
        "leaf/src/lib.rs",
        &format!("{PASSING}pub const DATA: &str = include_str!(\"../../spare/shared.txt\");\n"),
    );
    // Hourly unit declares `spare/shared.txt`, blocking unit for `leaf` does not!
    repo.write_units(
        r#"---
check = "cargo test -p leaf --lib"
gate = true
budget_ms = 1000
package = "leaf"
---
check = "cargo test -p leaf"
gate = false
package = "leaf"
paths = ["spare/shared.txt"]
"#,
    );
    let options =
        checks::CheckOptions { root: repo.directory.path().into(), range: None, deny: None };
    let report = checks::check_fixture(&options).unwrap();
    assert!(
        report.findings.iter().any(|f| {
            f.category == "undeclared-input"
                && f.file == "leaf/src/lib.rs"
                && f.fix.as_deref().is_some_and(|s| s.contains("row-000"))
        }),
        "hourly paths silenced undeclared-input for blocking unit: {report:?}"
    );
    // Declaring the path on the blocking unit resolves the finding.
    repo.write_units(
        r#"---
check = "cargo test -p leaf --lib"
gate = true
budget_ms = 1000
package = "leaf"
paths = ["spare/shared.txt"]
---
check = "cargo test -p leaf"
gate = false
package = "leaf"
paths = ["spare/shared.txt"]
"#,
    );
    let resolved = checks::check_fixture(&options).unwrap();
    assert!(!resolved.findings.iter().any(|f| f.category == "undeclared-input"), "{resolved:?}");
}

#[test]
fn the_cheapest_measured_unit_runs_first() {
    let repo = Repo::new();
    repo.write_units("---\ncheck = \"true # slower\"\ngate = true\nbudget_ms = 1000\nmeasured_ms = 1000\npaths = [\"leaf\"]\n---\ncheck = \"true\"\ngate = true\nbudget_ms = 1000\nmeasured_ms = 100\npaths = [\"leaf\"]\n",
    );
    repo.write("leaf/src/lib.rs", &format!("{PASSING}// edited\n"));
    let mut options = repo.options();
    options.budget = Duration::from_millis(60_000);
    assert!(
        crate::gate::gate_with(&options, |_, command, _| Ok(process::Output {
            success: true,
            timed_out: false,
            code: Some(0),
            log: String::new(),
            elapsed_ms: if command == "true" { 1 } else { 100 },
            cpu_ms: if command == "true" { 1 } else { 100 },
        }))
        .passed
    );
    repo.write("leaf/src/lib.rs", &format!("{PASSING}// edited again\n"));
    let verdict = gate(&options);
    let order: Vec<_> = verdict.passed_units.iter().map(|p| p.key.command.as_str()).collect();
    assert_eq!(order[0], crate::receipt::component("true"), "{verdict:?}");
}

#[test]
fn hourly_runs_everything_and_records_each_exit() {
    let repo = Repo::new();
    repo.write("Cargo.toml", "[workspace]\nmembers = [\"leaf\"]\nresolver = \"2\"\n");
    repo.write_units("---\ncheck = \"exit 3\"\ngate = false\npaths = [\"leaf\"]\n");
    repo.commit();
    let (record, path) = hourly::hourly_fixture(repo.directory.path(), repo.cache.path()).unwrap();
    assert!(path.exists());
    assert!(!record.passed);
    let exits: Vec<_> = record.commands.iter().map(|c| (c.command.as_str(), c.exit_code)).collect();
    assert_eq!(exits[0], ("cargo test --workspace --no-fail-fast", Some(0)));
    assert!(exits.contains(&("exit 3", Some(3))), "{exits:?}");
    assert!(exits.contains(&("cargo test -p leaf", Some(0))), "{exits:?}");
}

mod day_two;
pub(crate) mod seeded;

#[test]
fn a_tree_change_stops_before_a_consumer_or_restorer_and_keeps_prior_receipts() {
    let repo = Repo::new();
    repo.write_units(
        r#"---
check = "true"
gate = true
budget_ms = 1000
package = "leaf"
paths = ["leaf"]
---
check = "printf '// changed' >> leaf/src/lib.rs"
gate = true
budget_ms = 1000
package = "leaf"
paths = ["leaf"]
---
check = "test -s leaf/src/lib.rs"
gate = true
budget_ms = 1000
package = "leaf"
paths = ["leaf"]
---
check = "git restore leaf/src/lib.rs"
gate = true
budget_ms = 1000
package = "leaf"
paths = ["leaf"]
"#,
    );
    repo.commit();
    repo.write("leaf/note.txt", "edit\n");
    let verdict = repo.gate();
    assert!(failed(&verdict).contains(&"tree-changed"), "{verdict:?}");
    assert_eq!(verdict.not_started.len(), 2, "{verdict:?}");
    assert_eq!(repo.receipts(), 1);
}

#[test]
fn index_flags_and_sparse_checkout_are_refused_with_fixes() {
    for (flag, clear) in
        [("--assume-unchanged", "--no-assume-unchanged"), ("--skip-worktree", "--no-skip-worktree")]
    {
        let repo = Repo::new();
        repo.command(&["git", "update-index", flag, "leaf/src/lib.rs"]);
        repo.write("leaf/src/lib.rs", FAILING);
        let verdict = repo.gate();
        assert!(!verdict.passed, "{flag}: {verdict:?}");
        assert!(
            verdict
                .failures
                .iter()
                .any(|f| f.reason.contains(clear) && f.reason.contains("leaf/src/lib.rs")),
            "{verdict:?}"
        );
        assert_eq!(repo.receipts(), 0);
    }
    let repo = Repo::new();
    repo.command(&["git", "config", "core.sparseCheckout", "true"]);
    let verdict = repo.gate();
    assert!(
        verdict.failures.iter().any(|f| f.reason.contains("git sparse-checkout disable")),
        "{verdict:?}"
    );
}

#[test]
fn staging_identical_inputs_invalidates_a_receipt_and_an_unmerged_index_refuses() {
    let repo = Repo::new();
    repo.write_units(
        r#"---
check = "! git ls-files --error-unmatch leaf/untracked.txt 2>/dev/null"
gate = true
budget_ms = 1000
package = "leaf"
"#,
    );
    repo.commit();
    repo.write("leaf/untracked.txt", "input\n");
    let first = repo.gate();
    assert!(first.passed, "{first:?}");
    assert!(repo.gate().passed_units[0].reused);
    repo.command(&["git", "add", "leaf/untracked.txt"]);
    let staged = repo.gate();
    assert!(!staged.passed && staged.cost.units_run == 1, "{staged:?}");
    assert_eq!(failed(&staged), ["row-000"], "{staged:?}");
    // Construct an unmerged index without touching the working bytes.
    let root = repo.directory.path();
    let blob =
        crate::process::capture(root, &["git", "rev-parse", "HEAD:leaf/src/lib.rs"], &[], None)
            .unwrap();
    let info = repo.cache.path().join("index-info");
    fs::write(
        &info,
        format!(
            "0 {}\tleaf/src/lib.rs\n100644 {} 1\tleaf/src/lib.rs\n",
            "0".repeat(40),
            blob.trim()
        ),
    )
    .unwrap();
    repo.command(&["sh", "-c", &format!("git update-index --index-info < {}", info.display())]);
    let conflicted = repo.gate();
    assert!(!conflicted.passed, "{conflicted:?}");
    assert!(
        conflicted
            .failures
            .iter()
            .any(|f| f.reason.contains("unmerged") || f.reason.contains("merge")),
        "{conflicted:?}"
    );
}

#[test]
fn hourly_prepare_exit_zero_cannot_skip_the_check() {
    let repo = Repo::new();
    repo.write("Cargo.toml", "[workspace]\nmembers = [\"leaf\"]\nresolver = \"2\"\n");
    repo.write_units(
        "---\nprepare = \"exit 0\"\ncheck = \"exit 7\"\ngate = false\npaths = [\"leaf\"]\n",
    );
    repo.commit();
    let (record, _) = hourly::hourly_fixture(repo.directory.path(), repo.cache.path()).unwrap();
    assert!(!record.passed, "{record:?}");
    assert!(
        record.commands.iter().any(|c| !c.units.is_empty() && c.exit_code == Some(7)),
        "{record:?}"
    );
}

#[test]
fn multiline_includes_report_the_macro_line() {
    let repo = Repo::new();
    repo.write("spare/data.txt", "input\n");
    for macro_name in ["include_str", "include_bytes", "include"] {
        repo.write(
            "leaf/src/lib.rs",
            &format!("// input\n{macro_name}!(\n    \"../../spare/data.txt\"\n);\n"),
        );
        let report = checks::check_fixture(&checks::CheckOptions {
            root: repo.directory.path().into(),
            range: None,
            deny: None,
        })
        .unwrap();
        assert!(
            report.findings.iter().any(|f| f.category == "undeclared-input"
                && f.file == "leaf/src/lib.rs"
                && f.line == 2),
            "{macro_name}: {report:?}"
        );
    }
}

#[test]
fn discovery_and_revision_helpers_are_outside_the_test_budget() {
    let repo = Repo::new();
    repo.write("generated.txt", "ok\n");
    repo.write(
        "loop/tables/revision.toml",
        "[[generator]]\nname = \"same\"\ncommand = [\"true\"]\noutputs = [\"generated.txt\"]\n",
    );
    repo.write_units("---\ncheck = \"true\"\ngate = true\nbudget_ms = 1000\npackage = \"leaf\"\n");
    repo.commit();
    repo.write("leaf/edit.txt", "edit\n");
    let mut options = repo.options();
    options.budget = Duration::from_millis(2);
    let verdict = crate::gate::gate_with(&options, |_, _, budget| {
        assert_eq!(budget, Duration::from_millis(2));
        Ok(process::Output {
            success: true,
            timed_out: false,
            code: Some(0),
            log: String::new(),
            elapsed_ms: 1,
            cpu_ms: 1,
        })
    });
    assert!(verdict.passed, "{verdict:?}");
    assert_eq!(verdict.cost.test_seconds, 0.001);
    for phase in ["tree_id", "discovery", "cargo_metadata", "revision_checks", "verification"] {
        assert!(verdict.overhead_seconds.contains_key(phase), "{verdict:?}");
    }
}

#[test]
fn discovery_uses_the_requested_allowance_with_a_floor_and_cap() {
    let repo = Repo::new();
    let run = |budget, elapsed| {
        let options = GateOptions { budget: Duration::from_secs(budget), ..repo.options() };
        let mut work = crate::work::Work::default();
        work.discovery_elapsed = Duration::from_secs(elapsed);
        let verdict = crate::gate::gate_with_work(
            &options,
            |root, command, budget| process::shell(root, command, Instant::now() + budget),
            work.into(),
        );
        println!(
            "{budget}s with {elapsed}s elapsed: pass={}, {:?}",
            verdict.passed, verdict.failures
        );
        verdict
    };
    let before = run(60, 20); // the run then takes real time: leave it room
    let after = run(60, 62);
    let long = run(3600, 31);
    let short = run(30, 31);
    let capped = run(3600, 301);
    assert!(before.passed && before.overhead_seconds.contains_key("verification"), "{before:?}");
    assert!(long.passed, "{:?}", long.failures);
    for (verdict, limit) in [(short, 30), (after, 60), (capped, 300)] {
        assert!(!verdict.passed);
        let finding = &verdict.failures[0];
        assert_eq!(finding.unit, "discovery");
        assert!(
            finding.reason.starts_with(&format!(
                "budget-exceeded: discovery ran out of time after {limit} s"
            )),
            "{finding:?}"
        );
    }
    assert!(run(1, 2).passed);
}

#[test]
fn even_an_empty_or_reused_run_cannot_pass_after_its_budget() {
    let repo = Repo::new();
    repo.write("leaf/src/lib.rs", &format!("{PASSING}// edited\n"));
    assert!(repo.gate().passed);
    let mut options = repo.options();
    options.budget = Duration::ZERO;
    let verdict = gate(&options);
    assert!(
        !verdict.passed
            && verdict
                .failures
                .iter()
                .any(|f| f.reason.starts_with("budget-exceeded: set a positive run allowance")),
        "{verdict:?}"
    );
}

#[test]
#[ignore = "subprocess entry for signal cleanup"]
fn signal_child_gate() {
    let root = std::env::var_os("LOOP_SIGNAL_ROOT").unwrap().into();
    let cache = PathBuf::from(std::env::var_os("LOOP_SIGNAL_CACHE").unwrap());
    let verdict = gate(&GateOptions {
        root,
        base: "main".into(),
        deny: Some(cache.join("deny.txt")),
        cache,
        build_budget: Duration::from_secs(1200),
        budget: Duration::from_secs(60),
        all: false,
        remeasure: None,
        build_files: crate::gate::BUILD_FILES,
    });
    println!("{}", serde_json::to_string(&verdict).unwrap());
    std::process::exit(if verdict.passed { 0 } else { 1 });
}

#[test]
fn interrupt_and_terminate_reap_the_active_group_without_receipts() {
    signal_cleanup(true, &[libc::SIGINT, libc::SIGTERM, libc::SIGKILL]);
}

#[test]
fn a_gate_that_never_publishes_its_group_names_the_missing_event() {
    signal_cleanup(false, &[libc::SIGTERM]);
}

fn private_index_runs(root: &std::path::Path) -> usize {
    fs::read_dir(root.join(".git/exact3-indexes"))
        .into_iter()
        .flatten()
        .filter(|entry| entry.as_ref().unwrap().file_name().to_string_lossy().starts_with("run-"))
        .count()
}

#[test]
fn a_private_index_sweep_keeps_its_lock_deadline_under_an_hour_allowance() {
    let repo = Repo::new();
    let directory = repo.directory.path().join(".git/exact3-indexes");
    fs::create_dir_all(&directory).unwrap();
    std::thread::scope(|scope| {
        let (ready, locked) = std::sync::mpsc::channel();
        let (unlock, release) = std::sync::mpsc::channel();
        scope.spawn(move || {
            let file = fs::File::create(directory.join("sweep")).unwrap();
            file.try_lock().unwrap();
            ready.send(()).unwrap();
            let _ = release.recv_timeout(Duration::from_secs(3));
        });
        locked.recv_timeout(FIXTURE_WAIT).unwrap();
        let options = GateOptions { budget: Duration::from_secs(3600), ..repo.options() };
        let mut work = crate::work::Work::default();
        work.discovery_elapsed = Duration::from_secs(31);
        let verdict = crate::gate::gate_with_work(
            &options,
            |_, _, _| panic!("a failed sweep admitted a unit"),
            work.into(),
        );
        let _ = unlock.send(());
        assert_eq!(failed(&verdict), ["discovery"], "{verdict:?}");
        let reason = &verdict.failures[0].reason;
        assert!(
            reason.contains("private index directory")
                && reason.ends_with("lock is busy at the discovery deadline"),
            "{reason}"
        );
        assert!(verdict.tree.is_none(), "{verdict:?}");
    });
}

#[test]
fn discovery_sweeps_an_abandoned_index_with_no_live_lock() {
    let repo = Repo::new();
    let root = repo.directory.path();
    for abandoned in [1, 8] {
        for i in 0..abandoned {
            let stale = root.join(".git/exact3-indexes").join(format!("run-{i}"));
            fs::create_dir_all(&stale).unwrap();
            fs::write(stale.join("index"), "abandoned").unwrap();
            if i % 2 == 0 {
                fs::write(stale.join("live"), "").unwrap();
            }
        }
        assert_eq!(private_index_runs(root), abandoned);
        crate::gate::tree_id(root, Some(Instant::now() + FIXTURE_WAIT)).unwrap();
        assert_eq!(private_index_runs(root), 0, "an abandoned private index survived discovery");
    }
}

fn signal_cleanup(publish: bool, signals: &[i32]) {
    use std::os::unix::process::CommandExt;
    for revision in [false, true] {
        for &signal in signals {
            let repo = Repo::new();
            let pid = repo.cache.path().join("group.pid");
            let staged = pid.with_extension("pending");
            let started = pid.with_extension("started");
            let script = if publish {
                format!(
                    "echo $$ > '{}' && mv '{}' '{}' && sleep 60 & wait",
                    staged.display(),
                    staged.display(),
                    pid.display()
                )
            } else {
                format!("touch '{}' && sleep 60", started.display())
            };
            repo.write_units(&format!(
                "---\ncheck = {:?}\ngate = true\nbudget_ms = 1000\npackage = \"leaf\"\n",
                if revision { "true" } else { &script }
            ));
            if revision {
                repo.write("generated.txt", "output\n");
                repo.write("loop/tables/revision.toml", &format!(
                    "[[generator]]\nname = \"interrupt\"\ncommand = [\"sh\", \"-c\", {script:?}]\noutputs = [\"generated.txt\"]\n"
                ));
            }
            repo.commit();
            repo.write("leaf/edit.txt", "edit\n");
            let groups = FixtureGroups::new();
            let mut child = command(std::env::current_exe().unwrap())
                .args(["--ignored", "--exact", "tests::signal_child_gate", "--nocapture"])
                .env("LOOP_SIGNAL_ROOT", repo.directory.path())
                .env("LOOP_SIGNAL_CACHE", repo.cache.path())
                .env("EXACT_LOOP_FIXTURE_GROUPS", groups.path())
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .process_group(0)
                .spawn()
                .unwrap();
            if !publish {
                let seeded = until_child(&mut child, Instant::now() + FIXTURE_WAIT, || {
                    started.exists().then_some(())
                });
                if let Err(status) = seeded {
                    if status.is_none() {
                        unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
                        finish_signal_child(&mut child);
                    }
                    panic!("silent gate fixture did not reach the unit");
                }
            }
            let bound = if publish { FIXTURE_WAIT } else { Duration::from_secs(2) };
            let result =
                until_child(&mut child, Instant::now() + bound, || fs::read_to_string(&pid).ok());
            let group = match result {
                Ok(published) => published.trim().parse::<i32>().unwrap(),
                Err(status) => {
                    if status.is_none() {
                        unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
                        finish_signal_child(&mut child);
                    }
                    assert!(!publish, "process group was not published before child exit or the {bound:?} deadline");
                    println!("process group was not published before child exit or the {bound:?} deadline");
                    assert_eq!(groups.reap_abandoned(), 0, "a silent child abandoned a group");
                    assert_eq!(repo.receipts(), 0);
                    return;
                }
            };
            assert!(publish, "the seed published process group {group}");
            let root = repo.directory.path();
            let active = private_index_runs(root);
            let discovery = crate::gate::tree_id(root, Some(Instant::now() + FIXTURE_WAIT));
            let after_discovery = private_index_runs(root);
            unsafe { libc::kill(child.id() as i32, signal) };
            assert!(!finish_signal_child(&mut child).success());
            let abandoned = groups.reap_abandoned();
            if signal == libc::SIGKILL {
                assert_eq!(abandoned, 1, "the killed gate did not leave its recorded group");
                assert_eq!(
                    private_index_runs(root),
                    1,
                    "the killed gate has no private index to sweep"
                );
                crate::gate::tree_id(root, Some(Instant::now() + FIXTURE_WAIT)).unwrap();
            } else {
                assert_eq!(abandoned, 0, "signal {signal} abandoned a group");
                assert_ne!(
                    unsafe { libc::kill(group, 0) },
                    0,
                    "signal {signal} left the group leader"
                );
            }
            assert_eq!(
                active, 1,
                "the running gate did not own a private index in Git's directory"
            );
            discovery.unwrap();
            assert_eq!(after_discovery, 1, "discovery removed a live gate's private index");
            assert_eq!(private_index_runs(root), 0, "a private index survived abort or sweep");
            assert_eq!(repo.receipts(), 0);
        }
    }
}

fn until_child<T>(
    child: &mut std::process::Child,
    deadline: Instant,
    mut event: impl FnMut() -> Option<T>,
) -> Result<T, Option<std::process::ExitStatus>> {
    loop {
        if let Some(value) = event() {
            return Ok(value);
        }
        let status = child.try_wait().unwrap();
        if status.is_some() || Instant::now() >= deadline {
            return Err(status);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn finish_signal_child(child: &mut std::process::Child) -> std::process::ExitStatus {
    match until_child::<()>(child, Instant::now() + Duration::from_secs(15), || None) {
        Err(Some(status)) => status,
        _ => {
            unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
            let _ = child.wait();
            panic!("gate child did not exit after the signal");
        }
    }
}

#[test]
fn failing_prepare_reports_its_command_even_when_shared() {
    let repo = Repo::new();
    let row = "---\nprepare = \"exit 7\"\ncheck = \"exit 0\"\ngate = true\nbudget_ms = 1000\npaths = [\"leaf\"]\n";
    repo.write_units(&format!("{row}{row}package = 'leaf'\n"));
    let verdict = repo.gate();
    let failures: Vec<_> = verdict.failures.iter().filter(|f| f.unit.contains("row-")).collect();
    assert_eq!(failures.len(), 2, "{verdict:?}");
    assert!(failures.iter().all(|f| f.command == "exit 7"), "{verdict:?}");
}

mod followup;

mod lock;

mod budgets;
pub(crate) mod receipts;

mod controls;

#[cfg(unix)]
mod subset;

mod build_directory;

#[cfg(debug_assertions)]
mod work_law;

mod environment;
