use serde_json::Value;
use std::{
    fs,
    os::unix::process::CommandExt,
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

const ID: &str = "retired-web-chrome";
const WITNESS: &str = "seed refused: stale reply :: retired owner stayed retired";
const SLEEPER: &str = "sleep 300 & echo $! > target/sleeper.pid; wait";

struct Fixture(tempfile::TempDir);

impl Fixture {
    fn new(check: &str, expect: &str) -> Self {
        let unit = format!(
            "prepare = '''mkdir -p target && touch target/prepared && printf '%s\\n' '{WITNESS}' '''\ncheck = '''test -f target/prepared || exit 9\n{check}\n'''\ngate = false\npaths = ['defects']\n"
        );
        Self::with_unit(&unit, expect)
    }

    fn with_unit(unit: &str, expect: &str) -> Self {
        let fixture = Self(tempfile::tempdir().unwrap());
        fixture
            .write("Cargo.toml", "[package]\nname = 'fixture'\nversion = '0.1.0'\n\n[workspace]\n");
        fixture.write("src/lib.rs", "");
        fixture.write(".gitignore", "/target/\n");
        fs::create_dir(fixture.0.path().join("target")).unwrap();
        fixture.write(
            "defects/defects.toml",
            &format!(
                "[[defect]]\nid = '{ID}'\nclass = 'retired'\nplatform = 'web-chrome'\nunit = 'fixture'\nseed = 'stale reply'\nexpect = '{expect}'\n"
            ),
        );
        fixture.write("loop/tables/units/fixture.toml", unit);
        fixture.write("loop/tables/recorded.jsonl", "");
        let output = Command::new("cargo")
            .current_dir(fixture.root())
            .args(["generate-lockfile", "--offline"])
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        fixture.git(&["init", "-q"]);
        fixture.commit();
        fixture
    }

    fn root(&self) -> &Path {
        self.0.path()
    }

    fn write(&self, path: &str, text: &str) {
        let path = self.root().join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    fn git(&self, args: &[&str]) -> String {
        let output = Command::new("git").current_dir(self.root()).args(args).output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        String::from_utf8(output.stdout).unwrap().trim().into()
    }

    /// Commits every table edit, since witnesses are recorded only for a committed tree.
    fn commit(&self) {
        self.git(&["add", "."]);
        self.git(&[
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=fixture@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "-qm",
            "Declare fixture commands.",
        ]);
    }

    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_exact-loop"));
        command.current_dir(self.root()).arg("defects").args(args);
        // Under an hourly row, leave its guard so the fixture builds with plain Cargo.
        if let Some(cargo) = std::env::var_os("CARGO").filter(|_| supervised()) {
            let guard = Path::new(&cargo).parent().map(Path::to_path_buf);
            let path = std::env::var_os("PATH").unwrap_or_default();
            let path = std::env::split_paths(&path).filter(|entry| Some(entry) != guard.as_ref());
            command.env("PATH", std::env::join_paths(path).unwrap());
        }
        for (key, _) in std::env::vars_os() {
            let key = key.to_string_lossy();
            let target = ["CARGO", "CARGO_TARGET_DIR", "CARGO_BUILD_TARGET_DIR"].contains(&&*key);
            if key.starts_with("EXACT_HOURLY_") || target {
                command.env_remove(&*key);
            }
        }
        command
    }

    fn run_with_code(&self, args: &[&str], code: i32) -> Value {
        let output = self.command(args).output().unwrap();
        let text = String::from_utf8(output.stdout).unwrap();
        assert_eq!(output.status.code(), Some(code), "{text}");
        serde_json::from_str(&text).unwrap()
    }

    fn run(&self, args: &[&str], passes: bool) -> Value {
        self.run_with_code(args, if passes { 0 } else { 1 })
    }

    fn refusal(&self, args: &[&str], reason: &str) -> Value {
        let verdict = self.run(args, false);
        assert_eq!(verdict["failures"][0]["id"], ID, "{verdict}");
        assert!(verdict["failures"][0]["reason"].as_str().unwrap().contains(reason), "{verdict}");
        verdict
    }

    fn operation_refusal(&self, args: &[&str], reason: &str) {
        let verdict = self.run(args, false);
        assert_eq!(verdict["failures"][0]["unit"], "operation", "{verdict}");
        assert!(verdict["failures"][0]["reason"].as_str().unwrap().contains(reason), "{verdict}");
    }

    fn records(&self, name: &str) -> Vec<Value> {
        fs::read_to_string(self.root().join("target/defects").join(name))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect()
    }

    fn sleeper(&self) -> i32 {
        let path = self.root().join("target/sleeper.pid");
        let until = Instant::now() + Duration::from_secs(120);
        loop {
            if let Some(pid) = fs::read_to_string(&path).ok().and_then(|t| t.trim().parse().ok()) {
                return pid;
            }
            assert!(Instant::now() < until, "the candidate never started its sleeper");
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

fn supervised() -> bool {
    std::env::var_os("EXACT_HOURLY_GUARD_ROOT").is_some()
}

/// Whether the process still runs; an exited process waiting to be reaped does not.
fn alive(pid: i32) -> bool {
    let output = Command::new("ps").args(["-o", "stat=", "-p", &pid.to_string()]).output().unwrap();
    let state = String::from_utf8_lossy(&output.stdout);
    !state.trim().is_empty() && !state.trim().starts_with('Z')
}

fn ends_within(pid: i32, limit: Duration) -> bool {
    let until = Instant::now() + limit;
    while alive(pid) {
        if Instant::now() >= until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    true
}

fn sole(records: &[Value]) -> &Value {
    assert_eq!(records.len(), 1, "{records:?}");
    &records[0]
}

#[test]
fn seeded_command_without_witness_is_refused() {
    let fixture = Fixture::new("echo clean", "retired owner");
    fixture.refusal(&["--id", ID], "no witness for seed");
    let records = fixture.records("candidate.jsonl");
    let record = sole(&records);
    assert_eq!((&record["exit"], &record["status"]), (&0.into(), &"refused".into()));
    assert!(record["witness"].is_null());
}

#[test]
fn seeded_command_with_another_seeds_witness_is_refused() {
    let fixture =
        Fixture::new("echo 'seed refused: another reply :: retired owner'", "retired owner");
    fixture.refusal(&["--id", ID], "no witness for seed");
}

#[test]
fn seeded_nonzero_command_with_witness_is_refused() {
    let fixture = Fixture::new(&format!("echo '{WITNESS}'; exit 7"), "retired owner");
    fixture.refusal(&["--id", ID], "exited 7");
    let records = fixture.records("candidate.jsonl");
    let record = sole(&records);
    assert_eq!((&record["exit"], &record["witness"]), (&7.into(), &WITNESS.into()));
}

#[test]
fn seeded_active_row_without_record_fails_the_hourly_command() {
    let fixture = Fixture::new(&format!("echo '{WITNESS}'"), "retired owner");
    fixture.write("target/defects", "prevents publication");
    fixture.operation_refusal(&["--platform", "web-chrome"], "write defect record");
    assert_eq!(
        fs::read_to_string(fixture.root().join("target/defects")).unwrap(),
        "prevents publication"
    );
}

#[test]
fn seeded_active_row_with_wrong_diagnostic_is_refused() {
    let fixture = Fixture::new(&format!("echo '{WITNESS}'"), "a different assertion");
    fixture.refusal(&["--platform", "web-chrome"], "witness does not contain");
}

#[test]
fn records_the_check_output_and_revision() {
    use sha2::{Digest, Sha256};

    let captured = [
        b"seed refused: stale reply :: a different diagnostic\n".as_slice(),
        WITNESS.as_bytes(),
        b"  \n\xff\n",
    ]
    .concat();
    let fixture = Fixture::new(
        &format!("echo 'seed refused: stale reply :: a different diagnostic'; printf '%s  \\n' '{WITNESS}' >&2; printf '\\377\\n'"),
        "retired owner",
    );
    fixture.run(&["--platform", "web-chrome", "--record", "target/result.jsonl"], true);
    let text = fs::read_to_string(fixture.root().join("target/result.jsonl")).unwrap();
    fixture.run(&["--platform", "web-chrome"], true);
    assert_eq!(
        fs::read_to_string(fixture.root().join("target/defects/web-chrome.jsonl")).unwrap(),
        text
    );
    assert_eq!(text.lines().count(), 1);
    let record: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        record,
        serde_json::json!({
            "id": ID, "unit": "fixture", "seed": "stale reply", "platform": "web-chrome",
            "status": "qualified", "witness": format!("{WITNESS}  "), "exit": 0,
            "revision": fixture.git(&["rev-parse", "HEAD"]),
            "tree": fixture.git(&["rev-parse", "HEAD^{tree}"]),
            "output_sha256": format!("{:x}", Sha256::digest(captured)),
        })
    );
}

#[test]
fn shared_unit_runs_once_and_records_each_seed() {
    let fixture = Fixture::new(
        "echo x >> target/runs; echo 'seed refused: first seed :: caught first'; echo 'seed refused: second seed :: caught second'",
        "caught first",
    );
    fixture.write(
        "defects/defects.toml",
        "[[defect]]\nid = 'first-ios-simulator'\nclass = 'first'\nplatform = 'ios-simulator'\nunit = 'fixture'\nseed = 'first seed'\nexpect = 'caught first'\n\n[[defect]]\nid = 'second-ios-simulator'\nclass = 'second'\nplatform = 'ios-simulator'\nunit = 'fixture'\nseed = 'second seed'\nexpect = 'caught second'\n",
    );
    fixture.commit();
    let verdict = fixture.run(&["--platform", "ios-simulator"], true);
    assert_eq!(verdict["records"], 2);
    assert_eq!(fs::read_to_string(fixture.root().join("target/runs")).unwrap().lines().count(), 1);
    let lines = fixture.records("ios-simulator.jsonl");
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0]["witness"], "seed refused: first seed :: caught first");
    assert_eq!(lines[1]["witness"], "seed refused: second seed :: caught second");
    assert_eq!(lines[0]["output_sha256"], lines[1]["output_sha256"]);
}

#[test]
fn each_platform_runs_a_shared_unit_with_its_name() {
    let fixture = Fixture::new(
        "echo x >> target/runs; echo \"seed refused: $EXACT_DEFECTS_PLATFORM :: caught on $EXACT_DEFECTS_PLATFORM\"",
        "caught on web-chrome",
    );
    let row = |platform: &str| {
        format!("[[defect]]\nid = 'shared-{platform}'\nclass = 'shared'\nplatform = '{platform}'\nunit = 'fixture'\nseed = '{platform}'\nexpect = 'caught on {platform}'\n")
    };
    fixture.write("defects/defects.toml", &(row("web-chrome") + "\n" + &row("web-firefox")));
    fixture.commit();
    let verdict = fixture.run(&[], true);
    assert_eq!(verdict["records"], 2, "{verdict}");
    assert_eq!(fs::read_to_string(fixture.root().join("target/runs")).unwrap().lines().count(), 2);
    let lines = fixture.records("active.jsonl");
    let witnesses: Vec<_> = lines.iter().map(|line| line["witness"].as_str().unwrap()).collect();
    assert_eq!(
        witnesses,
        [
            "seed refused: web-chrome :: caught on web-chrome",
            "seed refused: web-firefox :: caught on web-firefox"
        ]
    );
}

#[test]
fn seeded_estimate_beyond_a_duration_is_capped() {
    let unit = format!("check = '''echo '{WITNESS}' '''\ngate = false\nhourly_seconds = 1e20\npaths = ['defects']\n");
    let fixture = Fixture::with_unit(&unit, "retired owner");
    let verdict = fixture.run(&["--platform", "web-chrome"], true);
    assert_eq!(verdict["records"], 1, "{verdict}");
}

#[test]
fn seeded_dirty_tree_is_refused() {
    let fixture = Fixture::new(&format!("echo '{WITNESS}'"), "retired owner");
    fixture.write("src/lib.rs", "// An uncommitted edit.\n");
    fixture.operation_refusal(&["--platform", "web-chrome"], "working tree differs");
    fixture.git(&["checkout", "--", "src/lib.rs"]);
    fixture.write("notes.txt", "An untracked input.\n");
    fixture.operation_refusal(&["--id", ID], "working tree differs");
    fs::remove_file(fixture.root().join("notes.txt")).unwrap();
    fixture.run(&["--platform", "web-chrome"], true);
}

#[test]
fn seeded_build_preparation_failure_is_refused() {
    let unit = format!("build_prepare = 'exit 7'\nbuilds = 'The fixture prepares nothing.'\ncheck = '''echo '{WITNESS}' '''\ngate = false\npaths = ['defects']\n");
    let fixture = Fixture::with_unit(&unit, "retired owner");
    fixture.refusal(&["--platform", "web-chrome"], "build preparation exited 7");
    let records = fixture.records("web-chrome.jsonl");
    let record = sole(&records);
    assert_eq!(record["status"], "refused");
    for field in ["exit", "witness", "output_sha256"] {
        assert!(record[field].is_null(), "{record}");
    }
}

#[test]
fn tool_build_exports_the_tool_map_to_the_check() {
    let check = format!("case \"$EXACT_TEST_TOOLS\" in *probe*) echo '{WITNESS}';; esac");
    let unit = format!("tool_build = 'cargo build -p fixture --bins'\nbuilds = 'The check reads the probe executable.'\ncheck = '''{check}'''\ngate = false\npaths = ['defects']\n");
    let fixture = Fixture::with_unit(&unit, "retired owner");
    fixture.write("src/bin/probe.rs", "fn main() {}\n");
    fixture.commit();
    fixture.run(&["--platform", "web-chrome"], true);
}

#[test]
fn build_preparation_shares_products_directory_with_check() {
    let unit = format!(
        "build_prepare = '''mkdir -p \"$EXACT_HOURLY_PRODUCTS\" && printf '%s\\n' '{WITNESS}' > \"$EXACT_HOURLY_PRODUCTS/product\"'''\nbuilds = 'The fixture writes a product into its guard directory.'\ncheck = '''cat \"$EXACT_HOURLY_PRODUCTS/product\"'''\ngate = false\npaths = ['defects']\n"
    );
    let fixture = Fixture::with_unit(&unit, "retired owner");
    let outer_products = tempfile::tempdir().unwrap();
    let output = fixture
        .command(&["--platform", "web-chrome"])
        .env("EXACT_HOURLY_PRODUCTS", outer_products.path())
        .output()
        .unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    assert_eq!(output.status.code(), Some(0), "{text}");
    assert!(!outer_products.path().join("product").exists());
    let records = fixture.records("web-chrome.jsonl");
    let record = sole(&records);
    assert_eq!(record["status"], "qualified", "{record}");
}

#[test]
fn seeded_row_shapes_fail_closed() {
    let fixture = Fixture::new(&format!("echo '{WITNESS}'"), "");
    for args in [["--platform", "web-chrome"], ["--id", ID]] {
        fixture.operation_refusal(&args, "active rows need a unit, seed and witness diagnostic");
    }
    let table = fs::read_to_string(fixture.root().join("defects/defects.toml")).unwrap();
    fixture.write(
        "defects/defects.toml",
        &table.replace("expect = ''", "expect = 'retired owner'\nawaited = 'Still owed.'"),
    );
    fixture.commit();
    for args in [["--platform", "web-chrome"], ["--id", ID]] {
        fixture.operation_refusal(&args, "awaited rows need a reason, no witness");
    }
}

#[test]
fn seeded_seed_shared_across_platforms_is_refused() {
    let fixture = Fixture::new(&format!("echo '{WITNESS}'"), "retired owner");
    let table = fs::read_to_string(fixture.root().join("defects/defects.toml")).unwrap();
    let firefox = table.replace(ID, "retired-web-firefox").replace("web-chrome", "web-firefox");
    fixture.write("defects/defects.toml", &format!("{table}\n{firefox}"));
    fixture.commit();
    for args in [["--platform", "web-firefox"], ["--id", ID]] {
        fixture.operation_refusal(&args, "also name retired-web-chrome on web-chrome");
    }
}

fn two_units(first: &str) -> Fixture {
    let fixture = Fixture::new(first, "retired owner");
    fixture.write("loop/tables/units/second.toml", "check = '''touch target/second; echo 'seed refused: second seed :: caught' '''\ngate = false\npaths = ['defects']\n");
    fs::OpenOptions::new()
        .append(true)
        .open(fixture.root().join("defects/defects.toml"))
        .and_then(|mut table| {
            use std::io::Write;
            table.write_all(b"\n[[defect]]\nid = 'second-web-chrome'\nclass = 'second'\nplatform = 'web-chrome'\nunit = 'second'\nseed = 'second seed'\nexpect = 'caught'\n")
        })
        .unwrap();
    fixture.commit();
    fixture
}

fn start_with_groups(fixture: &Fixture, supervised: bool, groups: Option<&Path>) -> Child {
    let mut command = fixture.command(&["--platform", "web-chrome"]);
    if supervised {
        command.env("EXACT_HOURLY_GUARD_ROOT", fixture.root());
    }
    if let Some(dir) = groups {
        command.env("EXACT_HOURLY_CHILD_GROUPS", dir);
    }
    command.stdout(Stdio::piped()).stderr(Stdio::null()).process_group(0).spawn().unwrap()
}

fn start(fixture: &Fixture, supervised: bool) -> Child {
    start_with_groups(fixture, supervised, None)
}

#[test]
fn interruption_reaps_the_candidate_and_starts_no_further_unit() {
    let fixture = two_units(SLEEPER);
    let runner = start(&fixture, false);
    let sleeper = fixture.sleeper();
    assert_eq!(unsafe { libc::kill(runner.id() as i32, libc::SIGTERM) }, 0);
    let output = runner.wait_with_output().unwrap();
    assert!(ends_within(sleeper, Duration::from_secs(5)), "the stopped candidate outlived its run");
    assert_eq!(output.status.code(), Some(1));
    let verdict: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(verdict["interrupted"], true, "{verdict}");
    assert!(!fixture.root().join("target/second").exists(), "a unit started after interruption");
    let records = fixture.records("web-chrome.jsonl");
    let states: Vec<_> = records.iter().map(|r| r["status"].as_str().unwrap()).collect();
    assert_eq!(states, ["interrupted", "not-started"]);
    // Preparation printed the witness and exited zero; neither belongs to the stopped check.
    for record in &records {
        for field in ["exit", "witness", "output_sha256"] {
            assert!(record[field].is_null(), "{record}");
        }
    }
}

#[test]
fn interrupted_run_refuses_to_publish_a_qualified_record_on_a_dirty_tree() {
    let fixture = Fixture::new(&format!("echo '{WITNESS}'"), "retired owner");
    fixture.write(
        "loop/tables/units/second.toml",
        &format!("check = '''{SLEEPER}'''\ngate = false\npaths = ['defects']\n"),
    );
    fs::OpenOptions::new()
        .append(true)
        .open(fixture.root().join("defects/defects.toml"))
        .and_then(|mut table| {
            use std::io::Write;
            table.write_all(b"\n[[defect]]\nid = 'second-web-chrome'\nclass = 'second'\nplatform = 'web-chrome'\nunit = 'second'\nseed = 'second seed'\nexpect = 'caught'\n")
        })
        .unwrap();
    fixture.commit();
    let runner = start(&fixture, false);
    let sleeper = fixture.sleeper();
    fixture.write("src/lib.rs", "// Modified after candidate 1 qualified.\n");
    assert_eq!(unsafe { libc::kill(runner.id() as i32, libc::SIGTERM) }, 0);
    let output = runner.wait_with_output().unwrap();
    assert!(ends_within(sleeper, Duration::from_secs(5)), "the stopped candidate outlived its run");
    assert_eq!(output.status.code(), Some(1));
    let verdict: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(verdict["failures"][0]["unit"], "operation", "{verdict}");
    assert!(
        verdict["failures"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("changed the revision or working tree"),
        "{verdict}"
    );
    assert!(
        !fixture.root().join("target/defects/web-chrome.jsonl").exists(),
        "dirty-tree witness was published on interruption"
    );
}

#[test]
fn pending_interrupt_between_preparation_and_check_never_runs_check() {
    let unit = format!(
        "prepare = 'kill -TERM $PPID'\ncheck = '''touch target/check-ran; echo '{WITNESS}' '''\ngate = false\npaths = ['defects']\n"
    );
    let fixture = Fixture::with_unit(&unit, "retired owner");
    let verdict = fixture.run(&["--platform", "web-chrome"], false);
    assert_eq!(verdict["interrupted"], true, "{verdict}");
    assert!(!fixture.root().join("target/check-ran").exists(), "check ran after pending interrupt");
    let records = fixture.records("web-chrome.jsonl");
    let record = sole(&records);
    assert_eq!(record["status"], "interrupted", "{record}");
    for field in ["exit", "witness", "output_sha256"] {
        assert!(record[field].is_null(), "{record}");
    }
}

/// Kill only a fixture sleeper that is confirmed still running our `sleep 300` command.
fn kill_surviving_sleeper(pid: i32) {
    let output = Command::new("ps").args(["-o", "args=", "-p", &pid.to_string()]).output().unwrap();
    let args = String::from_utf8_lossy(&output.stdout);
    if args.contains("sleep 300") {
        unsafe { libc::kill(pid, libc::SIGKILL) };
        let _ = ends_within(pid, Duration::from_secs(5));
    }
}

/// Whether the candidate's sleeper outlives a kill of the runner's process group, as hourly
/// stops a row.
fn outlives_an_hourly_kill(supervised: bool) -> bool {
    let fixture = two_units(SLEEPER);
    let groups = supervised.then(|| tempfile::tempdir().unwrap());
    let mut runner = start_with_groups(&fixture, supervised, groups.as_ref().map(|d| d.path()));
    let sleeper = fixture.sleeper();
    assert_eq!(unsafe { libc::kill(-(runner.id() as i32), libc::SIGKILL) }, 0);
    runner.wait().unwrap();
    if let Some(groups) = &groups {
        exact_loop::reap_child_groups(groups.path()).unwrap();
        return alive(sleeper);
    }
    let survived = !ends_within(sleeper, Duration::from_secs(2));
    if survived {
        kill_surviving_sleeper(sleeper);
    }
    survived
}

#[test]
fn an_hourly_kill_reaps_nested_candidates() {
    assert!(!outlives_an_hourly_kill(true), "a candidate outlived the hourly row that ran it");
}

#[test]
fn an_hourly_kill_at_candidate_start_leaves_no_process_before_reservation_reuse() {
    // Launch a detached child in its own PGID (as `cdpBrowser()` launches Chromium on macOS)
    // and register it under EXACT_HOURLY_CHILD_GROUPS, then kill the runner once it starts.
    let detached_check = r#"python3 -c '
import os, subprocess, sys
dir = os.environ["EXACT_HOURLY_CHILD_GROUPS"]
child = subprocess.Popen(["sleep", "300"], start_new_session=False, preexec_fn=os.setpgrp)
lstart = subprocess.check_output(["ps", "-o", "lstart=", "-p", str(child.pid)], text=True).strip()
with open(os.path.join(dir, str(child.pid)), "w") as f:
    f.write(f"sleep 300\t{lstart}\n")
with open("target/detached.pid", "w") as f:
    f.write(f"{child.pid}\n")
with open("target/sleeper.pid", "w") as f:
    f.write(f"{os.getpid()}\n")
child.wait()
'"#;
    let fixture = two_units(detached_check);
    let groups = tempfile::tempdir().unwrap();
    let mut runner = start_with_groups(&fixture, true, Some(groups.path()));
    let sleeper = fixture.sleeper();
    let detached: i32 = fs::read_to_string(fixture.root().join("target/detached.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert_eq!(unsafe { libc::kill(-(runner.id() as i32), libc::SIGKILL) }, 0);
    runner.wait().unwrap();
    exact_loop::reap_child_groups(groups.path()).unwrap();
    assert!(!alive(sleeper), "candidate {sleeper} survived past production cleanup");
    assert!(!alive(detached), "detached child {detached} survived past production cleanup");
    assert_ne!(
        unsafe { libc::kill(-detached, 0) },
        0,
        "detached child group {detached} survived past production cleanup"
    );
}

#[test]
fn seeded_unwatched_candidate_outlives_an_hourly_kill() {
    assert!(outlives_an_hourly_kill(false), "the kill check cannot see an escaped candidate");
}

#[test]
fn unavailable_candidates_exit_with_their_code() {
    let unavailable = "unavailable_exit = 77\n";
    let fixture = two_units("echo 'occupied by another checkout'; exit 77");
    let unit = fs::read_to_string(fixture.root().join("loop/tables/units/fixture.toml")).unwrap();
    fixture.write("loop/tables/units/fixture.toml", &format!("{unit}{unavailable}"));
    fixture.write(
        "loop/tables/units/second.toml",
        &format!("check = 'exit 77'\ngate = false\npaths = ['defects']\n{unavailable}"),
    );
    fixture.commit();
    let verdict = fixture.run_with_code(&["--platform", "web-chrome"], 77);
    assert_eq!(verdict["unavailable_exit"], 77, "{verdict}");
    let records = fixture.records("web-chrome.jsonl");
    assert!(records.iter().all(|r| r["status"] == "unavailable" && r["exit"] == 77), "{records:?}");
    // Publication failure must return exit 1, never the candidates' unavailable code 77.
    fixture.write("target/existing.jsonl", "already present\n");
    fixture.operation_refusal(
        &["--platform", "web-chrome", "--record", "target/existing.jsonl"],
        "write defect record",
    );
    // A candidate that ran to any other end keeps the ordinary failure.
    fixture.write("loop/tables/units/second.toml", "check = '''echo 'seed refused: second seed :: caught' '''\ngate = false\npaths = ['defects']\n");
    fixture.commit();
    let verdict = fixture.run(&["--platform", "web-chrome"], false);
    assert!(verdict["unavailable_exit"].is_null(), "{verdict}");
}
