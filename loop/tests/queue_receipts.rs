#[path = "queue_receipts/landing_timing.rs"]
mod landing_timing;
#[path = "queue_receipts/preview.rs"]
mod preview;
#[allow(dead_code)]
mod support;
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

fn fixture_command(program: &str, root: &Path) -> std::process::Command {
    let home = root
        .ancestors()
        .map(support::cargo_home)
        .find(|path| path.is_dir())
        .expect("isolated fixture Cargo home");
    let scratch = home.join("tmp");
    fs::create_dir_all(&scratch).unwrap();
    let mut command = support::command_in(program, root);
    command
        .env("HOME", home)
        .env("TMPDIR", scratch)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null");
    command
}

fn fixture_output(command: &mut std::process::Command) -> std::process::Output {
    fixture_output_while(command, |_| {})
}

fn fixture_output_while(
    command: &mut std::process::Command,
    mut observe: impl FnMut(u32),
) -> std::process::Output {
    use std::io::{Read, Seek};
    use std::os::unix::process::CommandExt;
    use std::time::{Duration, Instant};

    let scratch = command.get_envs().find(|(key, _)| *key == "TMPDIR").unwrap().1.unwrap();
    let mut stdout = tempfile::tempfile_in(scratch).unwrap();
    let mut stderr = tempfile::tempfile_in(scratch).unwrap();
    let mut child = command
        .stdout(stdout.try_clone().unwrap())
        .stderr(stderr.try_clone().unwrap())
        .process_group(0)
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(120);
    let status = loop {
        observe(child.id());
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            // Let the CLI reap any separate groups it started.
            unsafe { libc::kill(-(child.id() as i32), libc::SIGTERM) };
            let cleanup = Instant::now() + Duration::from_secs(5);
            while child.try_wait().unwrap().is_none() {
                if Instant::now() >= cleanup {
                    unsafe { libc::kill(-(child.id() as i32), libc::SIGKILL) };
                    child.wait().unwrap();
                    break;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
            panic!("fixture command did not exit before its deadline: {command:?}");
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let read = |file: &mut fs::File| {
        let mut bytes = Vec::new();
        file.rewind().unwrap();
        file.read_to_end(&mut bytes).unwrap();
        bytes
    };
    std::process::Output { status, stdout: read(&mut stdout), stderr: read(&mut stderr) }
}

fn git(root: &Path, args: &[&str]) -> String {
    let output = fixture_output(fixture_command("git", root).args(args));
    assert!(output.status.success(), "{args:?}: {}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

#[test]
fn a_failed_qualification_prints_the_saved_unit_verdict() {
    let repo = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    let root = repo.path();
    support::isolate_cargo(root);
    fs::create_dir_all(root.join("loop/tables/units")).unwrap();
    fs::write(root.join(".gitignore"), "target/\n").unwrap();
    fs::write(root.join("input"), "before\n").unwrap();
    fs::write(
        root.join("owners.toml"),
        [".gitignore", "input", "loop", "owners.toml"]
            .iter()
            .map(|p| format!("[[owner]]\npath = {p:?}\nowner = 'fixture'\n"))
            .collect::<String>(),
    )
    .unwrap();
    for (file, body) in [
        ("passing", "test('fixture-passing-command', () => {});"),
        ("first", "test('first-fixture-failure', () => { throw new Error('first-fixture-failure ' + process.cwd() + '/input'); });"),
        ("second", "test('second-fixture-failure', () => { throw new Error('second-fixture-failure ' + process.env.HOME + '/private-fixture'); });"),
    ] {
        fs::write(root.join(format!("loop/{file}.test.mjs")), format!("import {{ test }} from 'bun:test';\n{body}\n")).unwrap();
    }
    let rows = [
        "bun test ./loop/passing.test.mjs --test-name-pattern fixture-passing-command",
        "bun test ./loop/first.test.mjs --test-name-pattern first-fixture-failure",
        "bun test ./loop/second.test.mjs --test-name-pattern second-fixture-failure",
    ];
    for (i, check) in rows.iter().enumerate() {
        let test = &check.split(' ').nth(2).unwrap()[2..];
        fs::write(root.join(format!("loop/tables/units/row-{i}.toml")),
            format!("check = {check:?}\ngate = true\npaths = ['input', {test:?}]\nbudget_ms = 100\nmeasured_ms = 50\n"),
        ).unwrap();
    }
    let deny = cache.path().join("deny.txt");
    fs::write(&deny, "# fixture rules\n").unwrap();
    git(root, &["init", "-q", "-b", "main"]);
    git(root, &["config", "user.name", "Fixture"]);
    git(root, &["config", "user.email", "fixture.invalid"]);
    git(root, &["add", "."]);
    git(root, &["-c", "commit.gpgsign=false", "commit", "-qm", "The fixture holds."]);
    let before = git(root, &["rev-parse", "main"]);
    git(root, &["checkout", "-qb", "lane/fixture"]);
    fs::write(root.join("input"), "changed\n").unwrap();
    git(root, &["-c", "commit.gpgsign=false", "commit", "-qam", "The input changes."]);
    #[cfg(unix)]
    let tools = version_wrapper(root, required_host_probe().0, 0);
    let run = |args: &[&str], cache: &Path| {
        let mut command = fixture_command(env!("CARGO_BIN_EXE_exact-loop"), root);
        #[cfg(unix)]
        command.env("PATH", &tools);
        let output =
            fixture_output(command.args(args).arg("--cache").arg(cache).arg("--deny").arg(&deny));
        assert!(!output.status.success());
        let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let gate = value.get("gate").unwrap_or(&value);
        assert_eq!(gate["passed"], false, "{value}");
        let path = gate["record"].as_str().expect("the failed gate names its saved verdict");
        assert_eq!(Path::new(path).parent(), Some(Path::new("failed-qualifications")), "{path}");
        assert!(!Path::new(path).is_absolute(), "{path}");
        let stdout = String::from_utf8(output.stdout).unwrap();
        let stderr = String::from_utf8(output.stderr).unwrap();
        assert_eq!(stderr.lines().last().unwrap(), format!("failed qualification record: {path}"));
        let body = fs::read_to_string(cache.join(path)).unwrap();
        for text in [&stdout, &stderr, &body] {
            assert!(
                !text.contains("fixture-private-version"),
                "probe output reached a failing verdict"
            );
            if gate["passed_units"].as_array().is_some_and(|units| !units.is_empty()) {
                assert!(
                    !text.contains("fixture-passing-command"),
                    "literal passed command reached a failing verdict"
                );
            }
            assert!(!text.contains(root.to_str().unwrap()), "{text}");
            assert!(!text.contains(cache.to_str().unwrap()), "{text}");
            let emitted = support::cargo_home(root).join("private-fixture");
            assert!(!text.contains(emitted.to_str().unwrap()), "{text}");
        }
        let record: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(&record, gate);
        record
    };
    let mut previous = None;
    for args in
        [&["gate"][..], &["queue", "submit", "lane/fixture", "--message", "The input holds."]]
    {
        let record = run(args, cache.path());
        let path = record["record"].as_str().unwrap();
        assert_ne!(previous.as_deref(), Some(path));
        previous = Some(path.to_string());
        assert_eq!(record["passed_units"].as_array().unwrap().len(), 1);
        assert!(record["passed_units"][0]["command"].is_null());
        let failures = record["failures"].as_array().unwrap();
        assert_eq!(failures.len(), 2, "{record}");
        for (failure, (command, reason)) in failures
            .iter()
            .zip(rows[1..].iter().zip(["first-fixture-failure", "second-fixture-failure"]))
        {
            assert_eq!(failure["command"], *command);
            assert!(failure["reason"].as_str().unwrap().contains(reason), "{failure}");
        }
    }
    assert_eq!(git(root, &["rev-parse", "main"]), before);
    let blocked = cache.path().join("blocked");
    fs::create_dir(&blocked).unwrap();
    fs::write(blocked.join("receipts"), "file in place of the receipts directory").unwrap();
    let record = run(&["gate"], &blocked);
    assert_eq!(record["failures"][0]["unit"], "discovery");
    let unrecorded = record["not_started"].as_array().unwrap();
    assert_eq!(unrecorded.len(), rows.len(), "{record}");
    for (unit, command) in unrecorded.iter().zip(rows) {
        assert_eq!(unit["command"], command);
        assert!(unit["reason"].as_str().unwrap().contains("before recording this unit"));
    }
}

#[test]
fn blocking_queue_unmoved_main_reuses_the_worktree_pass() {
    let fixture = LandingFixture::with_path_inputs();
    fixture.write("app/src/lib.rs", "pub fn value() -> u8 { 2 }\n");
    fixture.commit(fixture.root());
    let passed = fixture.qualify();
    assert_eq!(passed["cost"]["units_run"], 1);
    let output = fixture.output(
        &fixture.submit_root(),
        &["queue", "submit", "lane/fixture", "--message", "The input holds."],
        |_| {},
    );
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
    let landed: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert_eq!(passed["tree"], landed["gate"]["tree"]);
    assert_eq!(passed["passed_units"][0]["key"], landed["gate"]["passed_units"][0]["key"]);
    #[cfg(debug_assertions)]
    assert_eq!(landed["gate"]["work_counts"]["main_history_calls"], 0);
    assert_eq!(landed["cost"]["units_run"], 0);
    assert_eq!(landed["cost"]["units_reused"], 1);
    let summary: Vec<_> = stderr.lines().filter(|l| l.starts_with("landed:")).collect();
    assert_eq!(summary.len(), 1, "{stderr}");
    assert!(summary[0].starts_with(&format!(
        "landed: {} ms, 0 units run, 1 units reused, 0 budget misses (gate and integration ",
        landed["wall_ms"]
    )));
    assert_eq!(git(fixture.root(), &["rev-parse", "main"]), landed["landed"].as_str().unwrap());
    let record: serde_json::Value =
        serde_json::from_slice(&fs::read(landed["qualification"].as_str().unwrap()).unwrap())
            .unwrap();
    assert_eq!(record["cost"]["units_run"], 0);
    #[cfg(debug_assertions)]
    assert!(record["gate"]["work_counts"]["git_subprocesses"].as_u64().unwrap() > 0);
    for verdict in [&record, &landed] {
        assert!(verdict["wall_ms"].is_u64());
        for phase in ["authorization", "merge", "integration", "gate"] {
            assert!(verdict["phase_seconds"][phase].is_number(), "{verdict}");
        }
    }
    assert!(landed["phase_seconds"]["ref_update"].is_number());
}

fn assert_queue_timing(record: &serde_json::Value, landed: &serde_json::Value) {
    assert_eq!(queue_timing(record, landed), Ok(()));
    for bad in [serde_json::json!(0), serde_json::json!(-1), serde_json::Value::Null] {
        let mut seed = record.clone();
        seed["phase_seconds"]["gate"] = bad;
        assert_eq!(queue_timing(&seed, landed), Err("record gate duration".into()));
    }
    let mut seed = landed.clone();
    seed["phase_seconds"]["ref_update"] = serde_json::json!(0);
    assert_eq!(queue_timing(record, &seed), Err("verdict ref_update duration".into()));
    let mut seed = record.clone();
    seed["wall_ms"] = serde_json::json!(landed["wall_ms"].as_u64().unwrap() + 1);
    assert_eq!(queue_timing(&seed, landed), Err("record exceeds verdict wall time".into()));
}

fn queue_timing(record: &serde_json::Value, verdict: &serde_json::Value) -> Result<(), String> {
    let phases = ["authorization", "merge", "integration", "gate"];
    for (name, timing, ref_update) in [("record", record, false), ("verdict", verdict, true)] {
        let check = |phase: &str, seconds: &serde_json::Value| {
            if seconds.as_f64().is_some_and(|n| n.is_finite() && n > 0.0) {
                Ok(())
            } else {
                Err(format!("{name} {phase} duration"))
            }
        };
        for phase in phases {
            check(phase, &timing["phase_seconds"][phase])?;
        }
        if ref_update {
            check("ref_update", &timing["phase_seconds"]["ref_update"])?;
        }
        for (phase, duration) in timing["phase_seconds"].as_object().unwrap() {
            check(phase, duration)?;
        }
    }
    let stored = record["wall_ms"].as_u64().ok_or("record wall time")?;
    let elapsed = verdict["wall_ms"].as_u64().ok_or("verdict wall time")?;
    if stored > elapsed {
        return Err("record exceeds verdict wall time".into());
    }
    Ok(())
}

const APP_UNIT: &str = "loop/tables/units/app-check.toml";
const APP_CHECK: &str = "bun test ./app/queue.test.mjs --test-name-pattern ^app:nonempty:";
const COUNTED_ROW: &str = r#"check = 'bun test ./app/queue.test.mjs --test-name-pattern ^counted:0:'
gate = true
budget_ms = 1000
measured_ms = 500
paths = ['app']
"#;

const PATH_ROW: &str = r#"check = 'bun test ./app/queue.test.mjs --test-name-pattern ^app:nonempty:'
gate = true
budget_ms = 1000
measured_ms = 500
paths = ['app/src/lib.rs', 'app/queue.test.mjs']
"#;

const APP_ROW: &str = r#"check = 'bun test ./app/queue.test.mjs --test-name-pattern ^app:nonempty:'
gate = true
budget_ms = 1000
measured_ms = 500
package = "app"
"#;

const LOOP_ROW: &str = r#"check = 'bun test ./loop/queue.test.mjs --test-name-pattern ^loop:nonempty:'
gate = true
budget_ms = 1000
measured_ms = 500
package = "fixture-loop"
"#;

const CHECKS: &str = r#"
import { appendFileSync, existsSync, readFileSync, writeFileSync } from 'node:fs';
import { expect, test } from 'bun:test';

const app = 'app/src/lib.rs';
const nonempty = (path) => expect(readFileSync(path).length).toBeGreaterThan(0);
test('app:nonempty:', () => nonempty(app));
test('app:readable:', () => { readFileSync(app); });
test('loop:nonempty:', () => nonempty('loop/src/lib.rs'));
test('marked:', () => {
    nonempty(app);
    writeFileSync('target/unit-ran', '.');
});
test('generated:', () => {
    expect(readFileSync('node_modules/pkg/installed.txt', 'utf8').split('\n')).toContain('fixture');
});
test('permitted:', () => {
    if (existsSync('app/forbidden')) {
        throw new Error('remove the forbidden fixture input');
    }
});
for (let index = 0; index < 8; index++) {
    test('counted:' + index + ':', () => {
        appendFileSync(process.env.EXACT_LOOP_FIXTURE_MARKER, '.');
        nonempty(app);
    });
}
for (let index = 0; index < 64; index++) {
    test('data:' + index + ':', () => nonempty('data/input-' + index));
}
"#;

const FIXTURE_LOCK: &str = r#"# This file is automatically @generated by Cargo.
# It is not intended for manual editing.
version = 4

[[package]]
name = "app"
version = "0.1.0"

[[package]]
name = "fixture-loop"
version = "0.1.0"
"#;

struct LandingFixture {
    directory: tempfile::TempDir,
}

impl LandingFixture {
    fn new() -> Self {
        Self::with_inputs(APP_ROW, |fixture| {
            fixture.write("loop/tables/units/loop-check.toml", LOOP_ROW);
            fixture.write("loop/queue.test.mjs", CHECKS);
            fixture.write("Cargo.toml", "[workspace]\nmembers = ['app', 'loop']\nresolver = '2'\n");
            fixture.write("Cargo.lock", FIXTURE_LOCK);
            for (directory, package) in [("app", "app"), ("loop", "fixture-loop")] {
                fixture.write(
                    &format!("{directory}/Cargo.toml"),
                    &format!(
                        "[package]\nname = {package:?}\nversion = '0.1.0'\nedition = '2021'\n"
                    ),
                );
            }
            fixture.write("loop/src/lib.rs", "pub fn value() -> u8 { 1 }\n");
        })
    }

    fn with_path_inputs() -> Self {
        Self::with_inputs(PATH_ROW, |_| {})
    }

    fn with_inputs(row: &str, write_inputs: impl FnOnce(&Self)) -> Self {
        let fixture = Self { directory: tempfile::tempdir().unwrap() };
        let root = fixture.root();
        support::isolate_cargo(root);
        fixture.write(".gitignore", "target/\n");
        fixture.write(APP_UNIT, row);
        fixture.write("app/src/lib.rs", "pub fn value() -> u8 { 1 }\n");
        fixture.write("app/queue.test.mjs", CHECKS);
        write_inputs(&fixture);
        fixture.write(
            "owners.toml",
            &[".gitignore", "Cargo.toml", "Cargo.lock", "app", "data", "loop", "owners.toml"]
                .iter()
                .map(|path| format!("[[owner]]\npath = {path:?}\nowner = 'fixture'\n"))
                .collect::<String>(),
        );
        fs::write(fixture.directory.path().join("target/deny.txt"), "# fixture rules\n").unwrap();
        git(root, &["init", "-q", "-b", "main"]);
        git(root, &["config", "user.name", "Fixture"]);
        git(root, &["config", "user.email", "fixture.invalid"]);
        fixture.commit(root);
        git(root, &["checkout", "-qb", "lane/fixture"]);
        git(
            root,
            &["worktree", "add", "--detach", fixture.submit_root().to_str().unwrap(), "main"],
        );
        fixture
    }

    fn root(&self) -> &Path {
        self.directory.path()
    }

    fn submit_root(&self) -> std::path::PathBuf {
        self.root().join("target/submit")
    }

    fn cache(&self) -> std::path::PathBuf {
        self.root().join("target/cache")
    }

    fn marker(&self) -> std::path::PathBuf {
        self.root().join("target/unit-executions")
    }

    fn unit_executions(&self) -> usize {
        match fs::read(self.marker()) {
            Ok(bytes) => bytes.len(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => 0,
            Err(error) => panic!("{error}"),
        }
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.root().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn add_owner(&self, path: &str, owner: &str) {
        let current = fs::read_to_string(self.root().join("owners.toml")).unwrap();
        self.write(
            "owners.toml",
            &format!("{current}[[owner]]\npath = {path:?}\nowner = {owner:?}\n"),
        );
    }

    fn base_at_tip(&self) {
        let base = self.commit(self.root());
        git(self.root(), &["update-ref", "refs/heads/main", &base]);
    }

    fn refuse(&self, verb: &str) -> serde_json::Value {
        let output = self.output(
            &self.submit_root(),
            &["queue", verb, "lane/fixture", "--message", "The fixture qualifies."],
            |_| {},
        );
        assert!(!output.status.success(), "{}", String::from_utf8_lossy(&output.stdout));
        serde_json::from_slice(&output.stdout).unwrap()
    }

    fn commit(&self, root: &Path) -> String {
        git(root, &["add", "."]);
        git(root, &["-c", "commit.gpgsign=false", "commit", "-qm", "The fixture input holds."]);
        git(root, &["rev-parse", "HEAD"])
    }

    fn run(&self, root: &Path, args: &[&str]) -> serde_json::Value {
        self.run_with(root, args, |_| {})
    }

    fn run_with(
        &self,
        root: &Path,
        args: &[&str],
        configure: impl FnOnce(&mut std::process::Command),
    ) -> serde_json::Value {
        let output = self.output(root, args, configure);
        assert!(
            output.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }

    fn output(
        &self,
        root: &Path,
        args: &[&str],
        configure: impl FnOnce(&mut std::process::Command),
    ) -> std::process::Output {
        let mut command = self.command(root, args);
        configure(&mut command);
        fixture_output(&mut command)
    }

    fn command(&self, root: &Path, args: &[&str]) -> std::process::Command {
        let mut command = fixture_command(env!("CARGO_BIN_EXE_exact-loop"), root);
        command
            .args(args)
            .arg("--cache")
            .arg(self.cache())
            .arg("--deny")
            .arg(self.root().join("target/deny.txt"))
            .env("CARGO_TARGET_DIR", root.join("target"))
            .env("EXACT_LOOP_FIXTURE_MARKER", self.marker());
        command
    }

    fn qualify(&self) -> serde_json::Value {
        self.run(self.root(), &["gate", "--base", "main", "--budget-ms", "3600000"])
    }

    fn submit(&self) -> serde_json::Value {
        self.run(
            &self.submit_root(),
            &["queue", "submit", "lane/fixture", "--message", "The fixture qualifies."],
        )
    }

    fn advance(&self, path: &str, text: &str) -> String {
        let root = self.submit_root();
        let previous = git(&root, &["rev-parse", "main"]);
        git(&root, &["checkout", "--detach", &previous]);
        fs::write(root.join(path), text).unwrap();
        let next = self.commit(&root);
        git(&root, &["update-ref", "refs/heads/main", &next, &previous]);
        next
    }
}

#[test]
fn qualification_reuses_each_kind_of_same_tree_edit() {
    let mut mismatches = Vec::new();
    for (case, path, text, selected) in [
        ("crate", "app/src/lib.rs", "pub fn value() -> u8 { 2 }\n".to_string(), 1),
        ("loop", "loop/src/lib.rs", "pub fn value() -> u8 { 2 }\n".to_string(), 1),
        ("unit file", APP_UNIT, APP_ROW.replace("1000", "1200"), 1),
        (
            "workspace",
            "Cargo.toml",
            "[workspace]\nmembers = ['app', 'loop']\nresolver = '2'\n[profile.dev]\ndebug = 1\n"
                .to_string(),
            2,
        ),
    ] {
        let fixture = LandingFixture::new();
        fixture.write(path, &text);
        fixture.commit(fixture.root());
        let qualified = fixture.qualify();
        let landed = fixture.submit();
        if case == "crate" {
            let record: serde_json::Value = serde_json::from_slice(
                &fs::read(landed["qualification"].as_str().unwrap()).unwrap(),
            )
            .unwrap();
            assert_queue_timing(&record, &landed);
        }
        let integrated = &landed["gate"];
        assert_eq!(qualified["tree"], integrated["tree"]);
        assert_eq!(qualified["cost"]["units_run"], selected);
        #[cfg(debug_assertions)]
        assert_eq!(integrated["work_counts"]["main_history_calls"], 0);
        println!(
            "{case}: selected {selected}, queue ran {}, {} ms",
            landed["cost"]["units_run"], landed["wall_ms"]
        );
        if landed["cost"]["units_run"] != 0 || landed["cost"]["units_reused"] != selected {
            mismatches.push(format!("{case}: qualified {qualified}, integrated {integrated}"));
        }
        for (before, after) in qualified["passed_units"]
            .as_array()
            .unwrap()
            .iter()
            .zip(integrated["passed_units"].as_array().unwrap())
        {
            let (before, after) = (&before["key"], &after["key"]);
            if !before.is_object() || before != after {
                mismatches.push(format!("{case}: qualification key {before}, queue key {after}"));
            }
        }
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}

fn assert_reruns(landed: &serde_json::Value, expected: &[(&str, &str)]) {
    assert_eq!(landed["cost"]["units_run"], expected.len(), "{landed}");
    let reruns = landed["gate"]["reruns"].as_array().expect("queue lists its actual reruns");
    assert_eq!(reruns.len(), expected.len(), "{reruns:?}");
    for (run, (unit, reason)) in reruns.iter().zip(expected) {
        assert_eq!(run["unit"], *unit, "{run}");
        assert_eq!(run["reason"], *reason, "{run}");
        assert_ne!(run["qualified"]["hash"], run["integrated"]["hash"], "{run}");
        println!("{run}");
    }
}

#[test]
fn qualification_refuses_receipts_for_changed_inputs_and_commands() {
    assert_eq!(APP_ROW.matches("^app:nonempty:").count(), 1);
    for (path, text, command, reason) in [
        (
            "app/src/lib.rs",
            "pub fn value() -> u8 { 3 }\n".to_string(),
            "app-check",
            "re-run: inputs",
        ),
        (
            APP_UNIT,
            APP_ROW.replace("^app:nonempty:", "^app:readable:"),
            "app-check",
            "re-run: command, inputs",
        ),
    ] {
        let fixture = LandingFixture::new();
        fixture.write(
            "Cargo.toml",
            "[workspace]\nmembers = ['app', 'loop']\nresolver = '2'\n[profile.dev]\ndebug = 1\n",
        );
        fixture.commit(fixture.root());
        assert_eq!(fixture.qualify()["cost"]["units_run"], 2);
        let commit = fixture.advance(path, &text);
        let landed = fixture.submit();
        assert_reruns(&landed, &[(command, reason)]);
        assert_eq!(
            landed["gate"]["reruns"][0]["causes"],
            serde_json::json!([{
                "commit": commit, "path": path
            }])
        );
    }
}

fn landing_work(
    landed: &serde_json::Value,
    selected: usize,
    expected: &[&str],
) -> Result<(), String> {
    let gate = &landed["gate"];
    let passed = gate["passed_units"].as_array().unwrap();
    let executed: BTreeSet<_> = passed
        .iter()
        .filter(|u| u["reused"] == false)
        .map(|u| u["unit"].as_str().unwrap())
        .collect();
    let reruns = gate["reruns"].as_array().unwrap();
    let explained: BTreeSet<_> = reruns.iter().map(|u| u["unit"].as_str().unwrap()).collect();
    let expected: BTreeSet<_> = expected.iter().copied().collect();
    if executed != expected
        || explained != expected
        || reruns.len() != expected.len()
        || landed["cost"]["units_run"] != expected.len()
        || landed["cost"]["units_reused"] != selected - expected.len()
    {
        return Err(format!("expected {expected:?} out of {selected}, executed {executed:?}, explained {explained:?}"));
    }
    Ok(())
}

#[test]
fn queue_work_after_main_moves_is_bounded_by_changed_inputs() {
    let affected = "data-0";
    let second = "data-1";
    let substituted = "data-2";
    for (selected, seed) in [(8, None), (64, None), (8, Some(second)), (8, Some(substituted))] {
        let fixture = LandingFixture::new();
        for index in 0..selected - 2 {
            let path = format!("data/input-{index}");
            let test = format!("{path}.test.mjs");
            fixture.write(&path, "original\n");
            fixture.write(&test, CHECKS);
            fixture.write(&format!("loop/tables/units/data-{index}.toml"), &format!(
                "check = 'bun test ./{test} --test-name-pattern ^data:{index}:'\ngate = true\npaths = [{path:?}, {test:?}]\nbudget_ms = 1000\nmeasured_ms = 500\n"
            ));
        }
        let base = fixture.commit(fixture.root());
        git(fixture.root(), &["update-ref", "refs/heads/main", &base]);
        fixture.write(
            "Cargo.toml",
            "[workspace]\nmembers = ['app', 'loop']\nresolver = '2'\n[profile.dev]\ndebug = 1\n",
        );
        fixture.commit(fixture.root());
        let qualified = fixture.qualify();
        assert_eq!(qualified["cost"]["units_run"], selected);
        assert_eq!(qualified["passed_units"].as_array().unwrap().len(), selected);
        let path = "data/input-0";
        let commit = fixture.advance(path, "main change\n");
        if let Some(seed) = seed {
            // Invalidate the receipt for an input that main did not touch.
            let other = qualified["passed_units"]
                .as_array()
                .unwrap()
                .iter()
                .find(|unit| unit["unit"] == seed)
                .unwrap();
            let hash = other["key"]["hash"].as_str().unwrap();
            fs::remove_file(fixture.cache().join("receipts").join(format!("{hash}.json"))).unwrap();
        }
        let landed = fixture.submit();
        println!(
            "{selected} selected, seed {seed:?}, queue ran {}, reused {}, {} ms",
            landed["cost"]["units_run"], landed["cost"]["units_reused"], landed["wall_ms"]
        );
        #[cfg(debug_assertions)]
        {
            let counts = &landed["gate"]["work_counts"];
            assert_eq!(counts["main_history_calls"], 2, "{counts}");
            assert_eq!(counts["changed_input_projections"], 2, "{counts}");
            println!("two history calls, two changed input projections");
        }
        if let Some(seed) = seed {
            assert!(landing_work(&landed, selected, &[affected]).is_err());
            assert_eq!(
                landing_work(&landed, selected, &[affected, second]).is_ok(),
                seed == second,
            );
            landing_work(&landed, selected, &[affected, seed]).unwrap();
        } else {
            landing_work(&landed, selected, &[affected]).unwrap();
            assert_eq!(
                landed["gate"]["reruns"][0]["causes"],
                serde_json::json!([{
                    "commit": commit, "path": path
                }])
            );
        }
    }
}

#[cfg(unix)]
fn tool_wrapper(root: &Path, tool: &str, script: &str) -> std::ffi::OsString {
    use std::os::unix::fs::PermissionsExt;

    let bin = root.join("target/test-tools");
    fs::create_dir_all(&bin).unwrap();
    let wrapper = bin.join(tool);
    fs::write(&wrapper, script).unwrap();
    fs::set_permissions(wrapper, fs::Permissions::from_mode(0o755)).unwrap();
    let mut path = vec![bin];
    path.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
    std::env::join_paths(path).unwrap()
}

#[cfg(unix)]
fn required_host_probe() -> (&'static str, &'static str) {
    if cfg!(target_os = "macos") {
        ("sw_vers", "-productVersion")
    } else {
        ("uname", "-r")
    }
}

#[cfg(unix)]
fn version_wrapper(root: &Path, tool: &str, exit: u8) -> std::ffi::OsString {
    tool_wrapper(root, tool, &format!("#!/bin/sh\nprintf '%s\n' /hom''e/fixture-private-version/bin fixture-private-version\nexit {exit}\n"))
}

#[cfg(unix)]
#[test]
fn qualification_refuses_a_receipt_for_a_different_tool_version() {
    let fixture = LandingFixture::new();
    fixture.write("app/src/lib.rs", "pub fn value() -> u8 { 2 }\n");
    fixture.commit(fixture.root());
    let tool = required_host_probe().0;
    let path = version_wrapper(fixture.root(), tool, 0);
    let qualified = fixture.run_with(fixture.root(), &["gate"], |command| {
        command.env("PATH", path);
    });
    assert_eq!(qualified["cost"]["units_run"], 1);
    let landed = fixture.submit();
    assert_eq!(qualified["tree"], landed["gate"]["tree"]);
    for value in [&qualified, &landed] {
        let output = value.to_string();
        assert!(!output.contains("fixture-private-version"), "probe output reached stdout");
        assert!(!output.contains(APP_CHECK), "literal command reached stdout");
    }
    for directory in ["qualification-inputs", "qualifications", "receipts"] {
        let records = fs::read_dir(fixture.cache().join(directory)).unwrap();
        for record in records {
            let body = fs::read_to_string(record.unwrap().path()).unwrap();
            assert!(!body.contains("fixture-private-version"), "probe output reached {directory}");
            assert!(!body.contains(APP_CHECK), "literal command reached {directory}");
        }
    }
    let rerun = &landed["gate"]["reruns"][0];
    assert_eq!(rerun["reason"], "re-run: tools");
    assert_eq!(rerun["changed_tools"], serde_json::json!([tool]));
    for side in ["qualified", "integrated"] {
        for component in ["tools", "command", "inputs", "budget", "gate_version"] {
            let digest = rerun[side][component].as_str().unwrap();
            assert!(digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_hexdigit()));
        }
    }
}

#[cfg(unix)]
#[test]
fn a_failed_required_tool_probe_names_the_tool_without_its_output() {
    let fixture = LandingFixture::new();
    let tool = required_host_probe().0;
    let output = fixture_output(
        fixture_command(env!("CARGO_BIN_EXE_exact-loop"), fixture.root())
            .args(["gate", "--cache"])
            .arg(fixture.cache())
            .env("PATH", version_wrapper(fixture.root(), tool, 1)),
    );
    assert!(!output.status.success());
    let verdict: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(verdict["failures"][0]["reason"].as_str().unwrap().contains(tool), "{verdict}");
    let record = fixture.cache().join(verdict["record"].as_str().unwrap());
    for text in [output.stdout, output.stderr, fs::read(record).unwrap()] {
        assert!(!String::from_utf8(text).unwrap().contains("fixture-private-version"));
    }
}

#[test]
fn invalid_base_keeps_its_git_error_when_its_name_mentions_a_lock_deadline() {
    let fixture = LandingFixture::new();
    let base = "lock is busy at the discovery deadline";
    let output = fixture.output(fixture.root(), &["gate", "--base", base], |_| {});
    assert!(!output.status.success());
    let verdict: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let reason = verdict["failures"][0]["reason"].as_str().unwrap();
    assert!(reason.contains("git rev-parse --verify") && reason.contains(base), "{reason}");
    assert!(reason.ends_with("pass an existing --base revision"), "{reason}");
}

#[cfg(unix)]
#[test]
fn a_timed_out_required_probe_keeps_its_retry_command() {
    let fixture = LandingFixture::new();
    assert_eq!(fixture.qualify()["passed"], true);
    let (tool, option) = required_host_probe();
    let path = tool_wrapper(
        fixture.root(),
        tool,
        "#!/bin/sh\nprintf 'fixture-private-version\n'\nexec sleep 35\n",
    );
    let output = fixture.output(fixture.root(), &["gate"], |command| {
        command.env("PATH", path);
    });
    assert!(!output.status.success());
    let verdict: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        verdict["failures"][0]["reason"],
        format!("budget-exceeded: {tool} version probe failed; run {tool} {option} to diagnose it")
    );
    let record = fixture.cache().join(verdict["record"].as_str().unwrap());
    for text in [output.stdout, output.stderr, fs::read(record).unwrap()] {
        assert!(!String::from_utf8(text).unwrap().contains("fixture-private-version"));
    }
}

fn qualify_before_main_moves() -> LandingFixture {
    let fixture = LandingFixture::new();
    fixture.write(
        "Cargo.toml",
        "[workspace]\nmembers = ['app', 'loop']\nresolver = '2'\n[profile.dev]\ndebug = 1\n",
    );
    fixture.commit(fixture.root());
    assert_eq!(fixture.qualify()["cost"]["units_run"], 2);
    fixture.advance("app/src/lib.rs", "pub fn value() -> u8 { 3 }\n");
    fixture
}

fn provenance_path(fixture: &LandingFixture) -> std::path::PathBuf {
    let head = git(fixture.root(), &["rev-parse", "HEAD"]);
    fixture.cache().join("qualification-inputs").join(format!("{head}.json"))
}

fn assert_diagnostic(result: &serde_json::Value, kind: &str) {
    assert_eq!(result["passed"], true, "{result}");
    let gate = result.get("gate").unwrap_or(result);
    let diagnostics = gate["diagnostics"].as_array().expect("gate reports explaining failures");
    assert_eq!(diagnostics.len(), 1, "{result}");
    assert!(diagnostics[0].as_str().unwrap().starts_with(kind), "{result}");
}

#[test]
fn provenance_write_failure_keeps_the_pass_and_receipts() {
    let fixture = LandingFixture::new();
    fixture.write("app/src/lib.rs", "pub fn value() -> u8 { 2 }\n");
    fixture.commit(fixture.root());
    fs::create_dir_all(fixture.cache()).unwrap();
    fs::write(fixture.cache().join("qualification-inputs"), "blocked").unwrap();
    assert_diagnostic(&fixture.qualify(), "qualification-provenance-save:");
    let again = fixture.qualify();
    assert_eq!(again["cost"]["units_reused"], 1, "{again}");
    assert_diagnostic(&again, "qualification-provenance-save:");
    let verdict: exact_loop::Verdict = serde_json::from_value(again).unwrap();
    let decision = serde_json::to_value(verdict).unwrap();
    assert!(decision.get("diagnostics").is_none(), "the verdict retained explanation state");
}

#[test]
fn truncated_provenance_does_not_bounce() {
    let fixture = qualify_before_main_moves();
    fs::write(provenance_path(&fixture), "{").unwrap();
    assert_damaged_provenance_lands(&fixture);
}

#[test]
fn unreadable_provenance_does_not_bounce() {
    let fixture = qualify_before_main_moves();
    let path = provenance_path(&fixture);
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    assert_damaged_provenance_lands(&fixture);
}

fn assert_damaged_provenance_lands(fixture: &LandingFixture) {
    let landed = fixture.submit();
    assert_diagnostic(&landed, "qualification-provenance-read:");
    assert_eq!(landed["cost"]["units_run"], 1, "{landed}");
    assert_eq!(landed["cost"]["units_reused"], 1, "{landed}");
}

#[test]
fn missing_history_object_does_not_bounce() {
    let fixture = qualify_before_main_moves();
    let path = provenance_path(&fixture);
    let mut stored: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    stored["tree"] = "f".repeat(40).into();
    fs::write(path, stored.to_string()).unwrap();
    let landed = fixture.submit();
    assert_diagnostic(&landed, "qualification-history-unavailable:");
    assert_eq!(landed["cost"]["units_run"], 1, "{landed}");
}

#[cfg(unix)]
#[test]
fn a_qualification_head_timeout_preserves_the_verdict_and_names_the_read() {
    let fixture = LandingFixture::new();
    fixture.write("app/src/lib.rs", "pub fn value() -> u8 { 2 }\n");
    fixture.commit(fixture.root());
    let clean = fixture.qualify();
    assert_eq!(clean["cost"]["units_run"], 1);
    let provenance = provenance_path(&fixture);
    fs::remove_file(&provenance).unwrap();
    let path = tool_wrapper(
        fixture.root(),
        "git",
        r#"#!/bin/sh
if [ "$*" = "rev-parse HEAD HEAD^{tree}" ]; then exec sleep 35; fi
PATH=${PATH#*:} exec git "$@"
"#,
    );
    let qualified = fixture.run_with(fixture.root(), &["gate"], |command| {
        command.env("PATH", path);
    });
    assert_eq!(qualified["passed"], true);
    assert_eq!(qualified["cost"]["units_reused"], 1);
    assert!(!provenance.exists());
    assert_diagnostic(
        &qualified,
        "qualification-provenance-timeout: HEAD read exceeded its 30 s allowance",
    );
}

#[cfg(unix)]
#[test]
fn a_sixty_second_allowance_reaches_both_later_reads() {
    let fixture = LandingFixture::new();
    assert_eq!(APP_ROW.matches("^app:nonempty:").count(), 1);
    fixture.write(APP_UNIT, &APP_ROW.replace("^app:nonempty:", "^marked:"));
    fixture.write("app/src/lib.rs", "pub fn value() -> u8 { 2 }\n");
    fixture.commit(fixture.root());
    let path = tool_wrapper(
        fixture.root(),
        "git",
        r#"#!/bin/sh
if [ "$*" = "-c core.splitIndex=false write-tree" ] && [ -f target/unit-ran ] && [ ! -f target/tree-read ]; then
    touch target/tree-read
    sleep 32
elif [ "$*" = "rev-parse HEAD HEAD^{tree}" ]; then
    sleep 32
    touch target/head-read
fi
PATH=${PATH#*:} exec git "$@"
"#,
    );
    let qualified = fixture.run_with(
        fixture.root(),
        &["gate", "--base", "main", "--budget-ms", "60000"],
        |command| {
            command.env("PATH", path);
        },
    );
    assert_eq!(qualified["passed"], true);
    assert_eq!(qualified["cost"]["units_run"], 1);
    assert!(qualified["overhead_seconds"]["verification"].as_f64().unwrap() >= 32.0, "{qualified}");
    assert!(fixture.root().join("target/head-read").is_file());
    assert!(provenance_path(&fixture).is_file());
}

#[cfg(unix)]
#[test]
fn a_history_timeout_does_not_bounce() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = qualify_before_main_moves();
    let bin = fixture.root().join("target/history-tools");
    let wrapper = bin.join("git");
    fs::create_dir(&bin).unwrap();
    fs::write(&wrapper, "#!/bin/sh\nif [ \"$1\" = diff-tree ] && [ \"$2\" = --no-commit-id ]; then sleep 35; fi\nPATH=${PATH#*:} exec git \"$@\"\n").unwrap();
    fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();
    let mut path = vec![bin];
    path.extend(std::env::split_paths(&std::env::var_os("PATH").unwrap()));
    let landed = fixture.run_with(
        &fixture.submit_root(),
        &["queue", "submit", "lane/fixture", "--message", "The fixture qualifies."],
        |command| {
            command.env("PATH", std::env::join_paths(path).unwrap());
        },
    );
    assert_diagnostic(&landed, "qualification-history-timeout:");
    assert_eq!(landed["cost"]["units_run"], 1, "{landed}");
}

#[test]
fn blocking_queue_verified_tree_excludes_an_ignored_input() {
    let fixture = LandingFixture::with_path_inputs();
    fixture.write(".gitignore", "target/\nnode_modules/\napp/generated.txt\n");
    fixture.commit(fixture.root());
    fixture.submit();
    let integration = fs::read_dir(fixture.cache().join("queue"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path()
        .join("integration");
    // A preserved ignored build/install cache under `/node_modules` survives integration reset
    // while staying excluded from the candidate's verified Git tree; an ignored leak outside
    // preserved caches (`app/generated.txt`) is purged on reset.
    fs::create_dir_all(integration.join("node_modules/pkg")).unwrap();
    fs::write(integration.join("node_modules/pkg/installed.txt"), "fixture\n").unwrap();
    fs::write(integration.join("app/generated.txt"), "leaked\n").unwrap();
    fixture.write(
        "loop/tables/units/generated.toml",
        "check = 'bun test ./app/queue.test.mjs --test-name-pattern ^generated:'\ngate = true\nbudget_ms = 1000\nmeasured_ms = 500\npaths = ['app/queue.test.mjs', 'node_modules/pkg/installed.txt']\n",
    );
    fixture.write("app/src/lib.rs", "pub fn value() -> u8 { 2 }\n");
    fixture.commit(fixture.root());
    let verdict = fixture.submit();
    assert_eq!(verdict["gate"]["passed"], true, "{verdict}");
    assert!(!integration.join("app/generated.txt").exists(), "leaked ignored file must be purged");
    assert_eq!(verdict["landed"], git(fixture.root(), &["rev-parse", "main"]));
    assert_eq!(verdict["gate"]["tree"], git(fixture.root(), &["rev-parse", "main^{tree}"]));
    assert_eq!(
        verdict["gate"]["changed"],
        serde_json::json!(["app/src/lib.rs", "loop/tables/units/generated.toml"])
    );
    assert_eq!(fs::read_dir(fixture.cache().join("qualifications")).unwrap().count(), 2);
}

#[test]
fn a_changed_path_without_a_history_match_is_reported() {
    let fixture = qualify_before_main_moves();
    let future_base = git(
        fixture.root(),
        &["commit-tree", "main^{tree}", "-p", "main", "-m", "The fixture has a later base."],
    );
    let qualified = fixture.run(fixture.root(), &["gate", "--base", &future_base, "--all"]);
    assert_eq!(qualified["cost"]["units_reused"], 2, "{qualified}");
    let landed = fixture.submit();
    assert_diagnostic(&landed, "cause not found: app/src/lib.rs");
    assert_eq!(landed["cost"]["units_run"], 1, "{landed}");
    let recorded: serde_json::Value =
        serde_json::from_slice(&fs::read(landed["qualification"].as_str().unwrap()).unwrap())
            .unwrap();
    assert_eq!(recorded["gate"]["diagnostics"], landed["gate"]["diagnostics"]);
}

#[test]
fn an_hourly_ignored_input_keys_only_a_blocking_row_that_declares_it() {
    for (shared, declared) in [(false, false), (true, false), (true, true)] {
        let fixture = LandingFixture::new();
        fixture.write(".gitignore", "target/\ndata/trial/generated.txt\n");
        fixture.write("data/trial/source.txt", "source\n");
        fixture.write("data/trial/generated.txt", "hourly preparation\n");
        let package = if shared { "package = 'app'\n" } else { "" };
        fixture.write(
            "loop/tables/units/trial.toml",
            &format!("check = 'true'\ngate = false\npaths = ['data/trial']\n{package}"),
        );
        if declared {
            fixture.write(APP_UNIT, &format!("{APP_ROW}paths = ['data/trial']\n"));
        }
        fixture.base_at_tip();
        fixture.write("app/src/lib.rs", "pub fn value() -> u8 { 2 }\n");
        fixture.commit(fixture.root());
        let committed = git(fixture.root(), &["rev-parse", "HEAD^{tree}"]);
        let qualified = fixture.qualify();
        assert_eq!(qualified["tree"], committed, "{qualified}");
        assert_eq!(qualified["cost"]["units_run"], 1, "{qualified}");

        fixture.write("data/trial/generated.txt", "revised preparation\n");
        let reread = fixture.qualify();
        assert_eq!(reread["tree"], committed, "{reread}");
        assert_eq!(reread["cost"]["units_run"], usize::from(declared), "{reread}");
        assert_eq!(reread["cost"]["units_reused"], usize::from(!declared), "{reread}");
    }
}
