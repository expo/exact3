//! The pinned rustfmt refuses a hunk that overlaps a line the change adds, and only that.
use super::*;
use crate::test_environment::command;
use crate::Finding;

const ABSENT: &str = "absent-fixture-toolchain";

pub(super) fn git(repo: &Repo, args: &[&str]) -> String {
    let output = command("git").args(args).current_dir(repo.directory.path()).output();
    String::from_utf8(output.unwrap().stdout).unwrap().trim().into()
}

/// A fixture pinned to `channel`, whose crates hold old drift (their one-line functions).
fn pinned(channel: &str) -> Repo {
    let repo = Repo::new();
    repo.write("rust-toolchain.toml", &format!("[toolchain]\nchannel = \"{channel}\"\n"));
    repo.write("leaf/src/shift.rs", "pub fn a() {}\n\npub fn b() {}\n");
    repo.write("leaf/src/gone.rs", "pub fn gone() {}\n");
    repo.commit();
    repo
}

pub(super) fn channel() -> String {
    let pin = Path::new(env!("CARGO_MANIFEST_DIR")).join("../rust-toolchain.toml");
    let pin: toml::Value = toml::from_str(&fs::read_to_string(pin).unwrap()).unwrap();
    pin["toolchain"]["channel"].as_str().unwrap().into()
}

/// The gate's revision-check failures for `change`, committed over the fixture's head.
pub(super) fn revision_refusals(repo: &Repo, change: impl FnOnce(&Repo)) -> Vec<Finding> {
    revision_refusals_with_work(repo, change, std::rc::Rc::default())
}

pub(super) fn revision_refusals_with_work(
    repo: &Repo,
    change: impl FnOnce(&Repo),
    work: std::rc::Rc<crate::work::Work>,
) -> Vec<Finding> {
    let base = git(repo, &["rev-parse", "HEAD"]);
    change(repo);
    repo.commit();
    let tree = git(repo, &["rev-parse", "HEAD^{tree}"]);
    let changed = git(repo, &["diff-tree", "-r", "--name-only", "--no-renames", &base, &tree]);
    let changed: Vec<_> = changed.lines().map(str::to_string).collect();
    let root = repo.directory.path().canonicalize().unwrap();
    let units = Units::load(&root, None).unwrap();
    let change = (base.as_str(), tree.as_str());
    let (_, failures) = for_gate(
        &root,
        "main..HEAD",
        change,
        &changed,
        &None,
        repo.cache.path(),
        Some(&units),
        None,
        None,
        work,
    );
    failures
}

fn refusals(repo: &Repo, change: impl FnOnce(&Repo)) -> Vec<Finding> {
    let failures = revision_refusals(repo, change);
    let ours = |f: &Finding| f.unit == "revision:rustfmt" || f.unit == "revision:discovery";
    failures.into_iter().filter(ours).collect()
}

#[test]
fn the_gate_refuses_an_added_misformatted_line_beside_old_drift() {
    // Seed: skipping a file whose old lines already differ lets this line through.
    let repo = pinned(&channel());
    fs::write(
        repo.directory.path().join("leaf/src/lib.rs"),
        "pub fn value() -> u8 { 1 }\n#[test] fn valid() { assert_eq!(value(), 1); }\nfn added( ) {}\n",
    )
    .unwrap();
    let verdict = crate::tests::gate(&repo.options());
    let found: Vec<_> = verdict.failures.iter().filter(|f| f.unit == "revision:rustfmt").collect();
    assert_eq!(found.len(), 1, "{:?}", verdict.failures);
    let fix = format!("rustfmt +{} --edition 2021 leaf/src/lib.rs", channel());
    assert!(found[0].reason.contains("leaf/src/lib.rs:3:"), "{}", found[0].reason);
    assert!(found[0].reason.contains(&fix), "{}", found[0].reason);
}

#[test]
fn added_formatted_lines_pass_beside_old_drift() {
    let repo = pinned(&channel());
    let refused = refusals(&repo, |repo| {
        let lib = fs::read_to_string(repo.directory.path().join("leaf/src/lib.rs")).unwrap();
        repo.write("leaf/src/lib.rs", &format!("{lib}\npub fn added() -> u8 {{\n    2\n}}\n"));
    });
    assert!(refused.is_empty(), "{refused:?}");
}

#[test]
fn non_utf8_diff_does_not_abort_revision_checks_or_format_findings() {
    let repo = pinned(&channel());
    let failures = revision_refusals(&repo, |repo| {
        // Non-UTF-8 Latin-1 fixture beside a misformatted Rust addition.
        fs::write(repo.directory.path().join("leaf/latin1.txt"), b"caf\xe9\n").unwrap();
        let lib = fs::read_to_string(repo.directory.path().join("leaf/src/lib.rs")).unwrap();
        repo.write("leaf/src/lib.rs", &format!("{lib}\nfn added( ) {{}}\n"));
    });
    assert!(
        !failures.iter().any(|f| f.unit == "revision:discovery"),
        "non-UTF-8 diff must not abort CheckReport with revision:discovery: {failures:?}"
    );
    assert!(
        failures
            .iter()
            .any(|f| f.unit == "revision:rustfmt" && f.reason.contains("leaf/src/lib.rs")),
        "format finding must still be reported alongside non-UTF-8 diff: {failures:?}"
    );
}

#[test]
fn seeded_overlap_is_read_in_the_new_files_line_numbers() {
    // Seed: the old file's numbers put this hunk at line 3, which is unchanged.
    let repo = pinned(&channel());
    let refused = refusals(&repo, |repo| {
        let text = "pub fn x() {}\n\npub fn y() {}\n\npub fn a() {}\n\npub fn b() {}\nfn z( ) {}\n";
        repo.write("leaf/src/shift.rs", text);
    });
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert!(refused[0].reason.contains("leaf/src/shift.rs:8:"), "{}", refused[0].reason);
}

#[test]
fn each_file_is_formatted_with_its_crates_edition() {
    let repo = pinned(&channel());
    repo.write(
        "spare/Cargo.toml",
        "[package]\nname = \"spare\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    );
    repo.commit();
    // The 2021 style accepts this order; the 2024 style sorts by version.
    let refused = refusals(&repo, |repo| repo.write("spare/src/order.rs", "use std::{u16, u8};\n"));
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert!(refused[0].reason.contains("--edition 2024 spare/src/order.rs"), "{refused:?}");
}

#[test]
fn a_change_without_rust_files_runs_no_formatter() {
    let repo = pinned(ABSENT);
    let refused = refusals(&repo, |repo| repo.write("leaf/notes.txt", "fn z( ) {}\n"));
    assert!(refused.is_empty(), "{refused:?}");
}

#[test]
fn seeded_formatter_is_the_pinned_toolchains() {
    // Seed: a formatter found on the path formats this, and the absent pin goes unnoticed.
    let repo = pinned(ABSENT);
    let refused = refusals(&repo, |repo| repo.write("leaf/src/new.rs", "pub fn new() {}\n"));
    assert_eq!(refused.len(), 1, "{refused:?}");
    let fix = format!("rustup toolchain install {ABSENT} --component rustfmt");
    assert!(refused[0].reason.contains(&fix), "{}", refused[0].reason);
}

#[test]
fn deleted_and_renamed_files_do_not_break_it() {
    let repo = pinned(&channel());
    let refused = refusals(&repo, |repo| {
        repo.command(&["git", "rm", "-q", "leaf/src/gone.rs"]);
        repo.command(&["git", "mv", "leaf/src/shift.rs", "leaf/src/moved.rs"]);
    });
    assert!(refused.is_empty(), "{refused:?}");
}

#[test]
fn a_file_rustfmt_cannot_parse_is_refused_saying_so() {
    let repo = pinned(&channel());
    let refused =
        refusals(&repo, |repo| repo.write("leaf/src/broken.rs", "pub fn a() {}\nfn b( {\n"));
    assert_eq!(refused.len(), 1, "{refused:?}");
    let reason = &refused[0].reason;
    assert!(
        reason.contains("leaf/src/broken.rs:2:") && reason.contains("cannot parse"),
        "{reason}"
    );
}

#[test]
fn a_formatter_in_the_source_directory_uses_the_explicit_fixture_toolchain() {
    let repo = pinned(&channel());
    let base = git(&repo, &["rev-parse", "HEAD"]);
    repo.write("leaf/src/new.rs", "pub fn formatted() {}\n");
    repo.commit();
    let tree = git(&repo, &["rev-parse", "HEAD^{tree}"]);
    let root = repo.directory.path().canonicalize().unwrap();
    let units = Units::load(&root, None).unwrap();
    let inputs = inputs::inventory(&root, None).unwrap();
    let fixture = tempfile::tempdir().unwrap();
    crate::test_environment::isolate_cargo(fixture.path());
    let cargo = crate::test_environment::cargo_home(fixture.path());
    let rustup = cargo.join("rustup");
    let absent = tempfile::tempdir().unwrap();
    for (home, installed) in [(rustup.as_path(), true), (absent.path(), false)] {
        let findings = super::super::format::refusals(
            &root,
            (&base, &tree),
            &units,
            &inputs,
            Some(Instant::now() + crate::tests::FIXTURE_WAIT),
            &crate::work::Work::default(),
            &[("CARGO_HOME", &cargo), ("RUSTUP_HOME", home)],
        )
        .unwrap();
        if installed {
            assert!(findings.is_empty(), "{findings:?}");
        } else {
            assert_eq!(findings.len(), 1, "{findings:?}");
            let (file, _, category, reason) = &findings[0];
            assert_eq!(file, "leaf/src/new.rs");
            assert_eq!(*category, "rustfmt");
            assert!(reason.contains("did not run"), "{reason}");
            println!("{reason}");
        }
    }
}

#[test]
fn the_formatter_writes_plain_hunks_under_a_colour_terminal() {
    // Seed: without `--color never` each hunk line starts with an escape sequence and none is read.
    let directory = tempfile::tempdir().unwrap();
    fs::write(directory.path().join("a.rs"), "fn added( ) {}\n").unwrap();
    let mut rustfmt = command("sh");
    rustfmt.args(["-c", super::super::format::SCRIPT, &channel(), "2021", "a.rs"]);
    let output = rustfmt.env("TERM", "xterm").current_dir(directory.path()).output().unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.lines().any(|line| line == "-fn added( ) {}"), "{text:?}");
}

/// A host's own swift-format, or none.
fn swift_format_installed() -> bool {
    let probe = "command -v swift-format || xcrun --find swift-format";
    command("sh").args(["-c", probe]).output().is_ok_and(|o| o.status.success())
}

/// A swift-format that spaces each `=`, first on the path, for a host that has none.
fn spacing_swift_format() -> (tempfile::TempDir, PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let tools = tempfile::tempdir().unwrap();
    let tool = tools.path().join("swift-format");
    fs::write(&tool, "#!/bin/sh\nexec sed 's/=/ = /g' \"$2\"\n").unwrap();
    fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", tools.path().display(), std::env::var("PATH").unwrap());
    (tools, path.into())
}

#[test]
fn the_gate_refuses_added_code_golfed_swift_beside_old_drift() {
    // Seed: skipping Swift files lets semicolon-packed, space-stripped lines pass the gate.
    let repo = pinned(&channel());
    repo.write("apple/a.swift", "let old=1;let older=2\n");
    repo.commit();
    let golfed = "let old=1;let older=2\nif let x=Optional(1){let y=x+1;_=y}\n";
    let fix = "xcrun swift-format format -i apple/a.swift";
    if !swift_format_installed() {
        // The same check through a stand-in formatter, so a host without Swift runs it too.
        let base = git(&repo, &["rev-parse", "HEAD"]);
        repo.write("apple/a.swift", golfed);
        repo.commit();
        let (_tools, path) = spacing_swift_format();
        let wait = std::time::Duration::from_secs(60);
        let refused: Vec<_> = checked(&repo, &base, None, &path, wait)
            .unwrap()
            .into_iter()
            .filter(|(_, _, category, _)| *category == "swift-format")
            .collect();
        assert_eq!(refused.len(), 1, "{refused:?}");
        assert_eq!((refused[0].0.as_str(), refused[0].1), ("apple/a.swift", 2), "{refused:?}");
        assert!(refused[0].3.contains(fix), "{refused:?}");
        return;
    }
    let refused: Vec<_> = revision_refusals(&repo, |repo| repo.write("apple/a.swift", golfed))
        .into_iter()
        .filter(|f| f.unit == "revision:swift-format")
        .collect();
    assert_eq!(refused.len(), 1, "{refused:?}");
    assert!(refused[0].reason.contains("apple/a.swift:2:"), "{}", refused[0].reason);
    assert!(refused[0].reason.contains(fix), "{}", refused[0].reason);
}

#[test]
fn added_formatted_swift_passes_beside_old_drift() {
    let repo = pinned(&channel());
    repo.write("apple/a.swift", "let old=1;let older=2\n");
    repo.commit();
    let refused: Vec<_> = revision_refusals(&repo, |repo| {
        repo.write(
            "apple/a.swift",
            "let old=1;let older=2\n\nfunc clean(_ value: Int) -> Int {\n  return value + 1\n}\n",
        );
    })
    .into_iter()
    .filter(|f| f.unit == "revision:swift-format")
    .collect();
    assert!(refused.is_empty(), "{refused:?}");
}

/// Stands first on the path. Its `rustfmt` and `swift-format` wait until two of them run at
/// once, or `met` exists, and write the number running to `met`. Then the first runs the pinned
/// rustfmt; the second spaces each `=`, fails on `broken`, does not return on `stall` and on
/// `held` waits while the file `held` stands. Each writes its batch's directory to `scratch`.
const COUNTING: &str = r#"#!/bin/sh
here=${0%/*}
: > "$here/running/$$"
echo "$EXACT_LOOP_SCRATCH" > "$here/scratch"
tries=0
until [ -e "$here/met" ]; do
    count=$(ls "$here/running" | wc -l)
    if [ "$count" -ge 2 ] || [ "$tries" -ge 2000 ]; then echo "$count" >> "$here/met"; fi
    tries=$((tries + 1))
    sleep 0.01
done
if [ "${0##*/}" = rustfmt ]; then
    PATH=${PATH#*:}
    export PATH
    rustfmt "$@"
else
    case $(cat "$2") in
    *stall*) sleep 600 ;;
    *held*) while [ -e "$here/held" ]; do sleep 0.01; done ;;
    *broken*) echo 'fixture: unreadable' >&2 && false ;;
    *) sed 's/\([^ ]\)=\([^ ]\)/\1 = \2/g' "$2" ;;
    esac
fi
status=$?
rm "$here/running/$$"
exit $status
"#;

/// The counting formatters and the path that finds them first; `met` leaves none waiting.
fn counting(met: bool) -> (tempfile::TempDir, PathBuf) {
    use std::os::unix::fs::PermissionsExt;
    let tools = tempfile::tempdir().unwrap();
    fs::create_dir(tools.path().join("running")).unwrap();
    for name in ["rustfmt", "swift-format"] {
        fs::write(tools.path().join(name), COUNTING).unwrap();
        fs::set_permissions(tools.path().join(name), fs::Permissions::from_mode(0o755)).unwrap();
    }
    if met {
        fs::write(tools.path().join("met"), "").unwrap();
    }
    let path = std::env::var("PATH").unwrap();
    let path = format!("{}:{path}", tools.path().display()).into();
    (tools, path)
}

/// The change from the fixture's head to its committed tree, checked through `workers`
/// formatters at once, or through as many as the gate runs.
fn checked(
    repo: &Repo,
    base: &str,
    workers: Option<usize>,
    path: &Path,
    wait: std::time::Duration,
) -> Result<Vec<(String, usize, &'static str, String)>, String> {
    checked_within(repo, base, workers, &[("PATH", path)], Some(wait))
}

/// `checked` with these `tools`, with a deadline `wait` from the check's start or with none.
fn checked_within(
    repo: &Repo,
    base: &str,
    workers: Option<usize>,
    tools: &[(&str, &Path)],
    wait: Option<std::time::Duration>,
) -> Result<Vec<(String, usize, &'static str, String)>, String> {
    use super::super::format::{refusals, refusals_with};
    let tree = git(repo, &["rev-parse", "HEAD^{tree}"]);
    let root = repo.directory.path().canonicalize().unwrap();
    let units = Units::load(&root, None).unwrap();
    let inputs = inputs::inventory(&root, None).unwrap();
    let (change, deadline) = ((base, tree.as_str()), wait.map(|wait| Instant::now() + wait));
    let work = crate::work::Work::default();
    match workers {
        Some(n) => refusals_with(n, &root, change, &units, &inputs, deadline, &work, tools),
        None => refusals(&root, change, &units, &inputs, deadline, &work, tools),
    }
}

#[test]
fn many_files_are_refused_as_one_at_a_time_while_their_formatters_overlap() {
    // Seed: results kept as the formatters finish, or against another file, reorder the refusals;
    // with one worker no formatter meets a second.
    let (_alone, one_path) = counting(true);
    let (together, path) = counting(false);
    let repo = pinned(&channel());
    let base = git(&repo, &["rev-parse", "HEAD"]);
    for i in 0..15 {
        let (rust, swift) = match i % 3 {
            0 => ("pub fn ok() {}\n".into(), "let a = 1\n"),
            1 => (format!("{}fn z( ) {{}}\n", "pub fn ok() {}\n\n".repeat(i)), "let a=1\n"),
            _ => (format!("{}fn b( {{\n", "pub fn ok() {}\n".repeat(i)), "broken\n"),
        };
        repo.write(&format!("leaf/src/many/f{i:02}.rs"), &rust);
        repo.write(&format!("apple/many/f{i:02}.swift"), swift);
    }
    repo.commit();
    let one = checked(&repo, &base, Some(1), &one_path, crate::tests::FIXTURE_WAIT).unwrap();
    let found = checked(&repo, &base, None, &path, crate::tests::FIXTURE_WAIT).unwrap();
    assert_eq!(found, one);
    for text in [
        "swift-format changes it",
        "swift-format failed on",
        "rustfmt changes it",
        "rustfmt cannot parse it",
    ] {
        assert_eq!(found.iter().filter(|f| f.3.contains(text)).count(), 5, "{text}: {found:?}");
    }
    let refused = |at: &'static str| {
        (0..15).filter(|i| i % 3 != 0).map(move |i| at.replace('N', &format!("{i:02}")))
    };
    let files: Vec<_> =
        refused("apple/many/fN.swift").chain(refused("leaf/src/many/fN.rs")).collect();
    assert_eq!(found.iter().map(|f| f.0.as_str()).collect::<Vec<_>>(), files);
    assert!(found.iter().all(|f| f.3.contains(&f.0) || f.3.contains("cannot parse")), "{found:?}");
    assert!(found.iter().any(|f| f.0 == "leaf/src/many/f07.rs" && f.1 == 15), "{found:?}");
    let offered = std::thread::available_parallelism().map_or(1, usize::from);
    let met = fs::read_to_string(together.path().join("met")).unwrap();
    let fewest = met.lines().map(|count| count.trim().parse::<usize>().unwrap()).min();
    assert!(fewest >= Some(offered.min(2)), "formatters running at once: {met:?}");
}

#[test]
fn the_first_stop_in_file_order_is_the_one_returned() {
    // Seed: the last stop in file order names f06.
    let (_tools, path) = counting(true);
    let repo = pinned(&channel());
    let base = git(&repo, &["rev-parse", "HEAD"]);
    for i in 0..12 {
        let text = if i % 6 == 0 { "stall\n" } else { "let a=1\n" };
        repo.write(&format!("apple/stop/f{i:02}.swift"), text);
    }
    repo.commit();
    for workers in [Some(1), None] {
        let stop =
            checked(&repo, &base, workers, &path, std::time::Duration::from_secs(2)).unwrap_err();
        assert!(stop.starts_with("budget-exceeded: sh -c "), "{stop}");
        assert!(stop.ends_with(" f00.swift was stopped with its process group"), "{stop}");
    }
}

/// Whether this process runs `test` alone, where a lowered limit reaches no other test; if not,
/// one that does is started and held to passing.
#[cfg(unix)]
fn alone(test: &str) -> bool {
    const ALONE: &str = "EXACT_LOOP_FORMAT_ALONE";
    if std::env::var_os(ALONE).is_some() {
        return true;
    }
    let groups = crate::tests::FixtureGroups::new();
    let mut launch = command(std::env::current_exe().unwrap());
    launch
        .args(["--exact", &format!("checks::tests::format::{test}"), "--nocapture"])
        .env(ALONE, "1")
        .env("EXACT_LOOP_FIXTURE_GROUPS", groups.path());
    let wait = Instant::now() + crate::tests::FIXTURE_WAIT;
    let output = crate::process::program(launch, wait).unwrap();
    assert!(output.success && output.log.contains("1 passed; 0 failed"), "{}", output.log);
    false
}

/// Sets this process's soft open-file limit and returns the one it replaces.
#[cfg(unix)]
fn open_files(limit: libc::rlim_t) -> libc::rlim_t {
    let mut limits: libc::rlimit = unsafe { std::mem::zeroed() };
    assert_eq!(unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut limits) }, 0);
    let was = std::mem::replace(&mut limits.rlim_cur, limit);
    assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &limits) }, 0);
    was
}

/// A check with no deadline, stopped while f00's formatter runs: f01's waits until the limit
/// leaves three descriptors, where a capture opens four and removing a directory one, then
/// ends, and its worker meets the limit at f02. The stop, the process groups of the two
/// formatters that ran, and what is left in their temporary directory and their batch's.
#[cfg(unix)]
fn stopped_while_running() -> (String, Vec<String>, Vec<String>) {
    use std::os::fd::AsRawFd;
    let (tools, path) = counting(true);
    let repo = pinned(&channel());
    let base = git(&repo, &["rev-parse", "HEAD"]);
    for (i, text) in ["stall\n", "held\n", "let a=1\n"].iter().enumerate() {
        repo.write(&format!("apple/stop/f{i:02}.swift"), text);
    }
    repo.commit();
    let records = PathBuf::from(std::env::var_os("EXACT_LOOP_FIXTURE_GROUPS").unwrap());
    let (running, held) = (tools.path().join("running"), tools.path().join("held"));
    fs::write(&held, "").unwrap();
    let names = |directory: &Path| -> Vec<String> {
        let names = fs::read_dir(directory).into_iter().flatten();
        names.map(|name| name.unwrap().file_name().into_string().unwrap()).collect()
    };
    let given = tempfile::tempdir().unwrap();
    let free = fs::File::open("/dev/null").unwrap().as_raw_fd() as libc::rlim_t;
    let tools_given = [("PATH", path.as_path()), ("TMPDIR", given.path())];
    let (stop, (groups, limit)) = std::thread::scope(|scope| {
        let lowered = scope.spawn(|| {
            while names(&running).len() < 2 || names(&records).len() < 2 {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            let groups = names(&records);
            let limit = open_files(free + 3);
            fs::remove_file(&held).unwrap();
            (groups, limit)
        });
        let stop = checked_within(&repo, &base, Some(2), &tools_given, None);
        (stop, lowered.join().unwrap())
    });
    open_files(limit);
    assert_eq!((groups.len(), names(&records).len()), (2, 0), "{groups:?}");
    let scratch = fs::read_to_string(tools.path().join("scratch")).unwrap();
    let left = names(given.path()).into_iter().chain(names(Path::new(scratch.trim())));
    (stop.unwrap_err(), groups, left.collect())
}

#[test]
#[cfg(unix)]
fn a_stop_reaps_a_formatter_that_is_running() {
    // Seed: a stop read only before a formatter starts leaves f00's running, and the check
    // waits for it.
    if !alone("a_stop_reaps_a_formatter_that_is_running") {
        return;
    }
    let (stop, groups, _) = stopped_while_running();
    assert!(stop.starts_with("machine-limit: open-file limit reached at "), "{stop}");
    // A group's last member is gone once the process that inherits it has reaped it.
    let wait = Instant::now() + std::time::Duration::from_secs(10);
    for group in groups.iter().map(|group| group.parse::<i32>().unwrap()) {
        assert_ne!(unsafe { libc::kill(group, 0) }, 0, "group {group} kept its leader");
        while unsafe { libc::kill(-group, 0) } == 0 {
            assert!(Instant::now() < wait, "group {group} is still running");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
}

#[test]
#[cfg(unix)]
fn a_stopped_formatter_leaves_no_temporary_file() {
    // Seed: killed with its group, the Swift script removes nothing, and a copy kept in the
    // temporary directory, or in a batch's directory that stays, is left.
    if !alone("a_stopped_formatter_leaves_no_temporary_file") {
        return;
    }
    let (_, _, left) = stopped_while_running();
    assert!(left.is_empty(), "{left:?}");
}

#[test]
#[cfg(unix)]
fn a_low_open_file_limit_is_met_with_one_formatter_at_a_time() {
    // Seed: reported as sixteen formatters met it, the limit refuses a change that one
    // formatter at a time passes.
    use std::os::fd::AsRawFd;
    if !alone("a_low_open_file_limit_is_met_with_one_formatter_at_a_time") {
        return;
    }
    let (_tools, path) = counting(true);
    let repo = pinned(&channel());
    let base = git(&repo, &["rev-parse", "HEAD"]);
    for i in 0..32 {
        let text = if i % 2 == 0 { "let a=1\n" } else { "let a = 1\n" };
        repo.write(&format!("apple/limit/f{i:02}.swift"), text);
    }
    repo.commit();
    let one = checked(&repo, &base, Some(1), &path, crate::tests::FIXTURE_WAIT).unwrap();
    assert_eq!(one.len(), 16, "{one:?}");
    // Sixteen descriptors above the lowest free one hold a capture's four, and not the two
    // that each of sixteen running captures keeps.
    let free = fs::File::open("/dev/null").unwrap().as_raw_fd() as libc::rlim_t;
    let limit = open_files(free + 16);
    let found = checked(&repo, &base, Some(16), &path, crate::tests::FIXTURE_WAIT);
    open_files(limit);
    assert_eq!(found, Ok(one));
}

#[test]
#[cfg(target_os = "linux")]
fn a_thread_the_machine_refuses_leaves_its_files_to_the_calling_thread() {
    // Seed: a worker that must be a new thread panics where there is no room for its stack.
    if !alone("a_thread_the_machine_refuses_leaves_its_files_to_the_calling_thread") {
        return;
    }
    let (_tools, path) = counting(true);
    let repo = pinned(&channel());
    let base = git(&repo, &["rev-parse", "HEAD"]);
    for i in 0..4 {
        repo.write(&format!("apple/refused/f{i:02}.swift"), "let a=1\n");
    }
    repo.commit();
    let one = checked(&repo, &base, Some(1), &path, crate::tests::FIXTURE_WAIT).unwrap();
    assert_eq!(one.len(), 4, "{one:?}");
    // The address space this process has and a megabyte and a half: a thread's stack is two.
    let pages = fs::read_to_string("/proc/self/statm").unwrap();
    let pages: libc::rlim_t = pages.split(' ').next().unwrap().parse().unwrap();
    let size = pages * unsafe { libc::sysconf(libc::_SC_PAGESIZE) } as libc::rlim_t;
    let mut limits: libc::rlimit = unsafe { std::mem::zeroed() };
    assert_eq!(unsafe { libc::getrlimit(libc::RLIMIT_AS, &mut limits) }, 0);
    let all = std::mem::replace(&mut limits.rlim_cur, size + (3 << 19));
    assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_AS, &limits) }, 0);
    let found = checked(&repo, &base, Some(4), &path, crate::tests::FIXTURE_WAIT);
    limits.rlim_cur = all;
    assert_eq!(unsafe { libc::setrlimit(libc::RLIMIT_AS, &limits) }, 0);
    assert_eq!(found, Ok(one));
}
