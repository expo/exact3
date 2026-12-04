//! The driver an engine's binary calls: `verify`, `run`, `sample` and the
//! internal `worker`.
//!
//! `run` hands tests one at a time to worker processes, one per two cores, so a
//! test that crashes its process or outruns [`TIMEOUT`] ends in its own state
//! and the worker is replaced.
use crate::meta;
use crate::run::{execute, judge, Runs, State};
use crate::suite::{self, Dir};
use crate::totals::Totals;
use crate::Engine;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// The wall-clock bound on one test file, past which it is timed out.
pub const TIMEOUT: Duration = Duration::from_secs(20);
/// The stack each test runs on.
pub const STACK: usize = 256 << 20;

/// The checked-in ledger of `engine`.
pub fn ledger_path(engine: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("ledger")
        .join(format!("{engine}.txt"))
}

/// The checked-in sample ledger of `engine`.
pub fn sample_ledger_path(engine: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/sample")
        .join(format!("ledger-{engine}.txt"))
}

pub fn main_for<E: Engine>(engine: &E) {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("verify") => suite::root().and_then(|root| {
            let tests = suite::verify(&root)?;
            println!(
                "test262 {} at {}: {} tests selected",
                suite::manifest().commit,
                root.display(),
                tests.len()
            );
            Ok(())
        }),
        Some("run") => run(engine, &args[1..]),
        Some("run-sample") => run_sample(engine, &args[1..]),
        Some("worker") => worker(engine, Path::new(&args[1])),
        Some("sample") => sample(Path::new(args.get(1).map_or("", String::as_str))),
        _ => Err(
            "usage: verify | run [--jobs N] [--records FILE] [--write-ledger] | run-sample [--jobs N] [--records FILE] [--write-ledger] | sample OUT".into(),
        ),
    };
    if let Err(e) = result {
        eprintln!("test262: {e}");
        std::process::exit(1);
    }
}

/// Run one test on a thread of its own with a large stack.
pub fn one<E: Engine>(engine: &E, files: &Dir, path: &str, judge: crate::run::Judge) -> State {
    crate::run::verdict(execute_one(engine, files, path), judge)
}

/// Every run of one test, on a thread of its own with a large stack.
pub fn execute_one<E: Engine>(engine: &E, files: &Dir, path: &str) -> Runs {
    let source = match std::fs::read_to_string(files.0.join(path)) {
        Ok(s) => s,
        Err(e) => return Err(State::Failed(format!("read {path}: {e}"))),
    };
    std::thread::scope(|s| {
        std::thread::Builder::new()
            .stack_size(STACK)
            .spawn_scoped(s, || execute(engine, files, path, &source))
            .expect("spawn a test thread")
            .join()
            .unwrap_or_else(|_| Err(State::Trapped("panic".into())))
    })
}

fn worker<E: Engine>(engine: &E, root: &Path) -> Result<(), String> {
    std::panic::set_hook(Box::new(|_| {}));
    let files = Dir(root.to_path_buf());
    let mut out = std::io::stdout().lock();
    for line in std::io::stdin().lock().lines() {
        let path = line.map_err(|e| e.to_string())?;
        let state = one(engine, &files, &path, judge);
        writeln!(out, "{}", reply(&path, &state))
            .and_then(|_| out.flush())
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn flat(s: &str) -> String {
    s.chars()
        .map(|c| {
            if c == '\t' || c == '\n' || c == '\r' {
                ' '
            } else {
                c
            }
        })
        .collect()
}

/// A worker's answer for the test at `path`: the path, a tab, the state.
pub fn reply(path: &str, state: &State) -> String {
    format!("{path}\t{}", encode(state))
}

/// The state a worker's `line` gives the test at `path`. A line that names
/// another test, or none, is a trap for this one and never its result.
pub fn read_reply(path: &str, line: &str) -> Result<State, State> {
    match line.split_once('\t') {
        Some((p, rest)) if p == path => Ok(decode(rest)),
        _ => Err(State::Trapped(format!(
            "worker answered {line:?} for {path}"
        ))),
    }
}

fn encode(state: &State) -> String {
    match state {
        State::Passed => "passed".into(),
        State::PassedStrict => "passed-strict".into(),
        State::Failed(d) => format!("failed\t{}", flat(d)),
        State::Refused(c, d) => format!("refused\t{}\t{}", flat(c), flat(d)),
        State::Trapped(d) => format!("trapped\t{}", flat(d)),
        State::TimedOut => "timed-out".into(),
        State::Unsupported(f) => format!("unsupported\t{}", flat(f)),
    }
}

fn decode(line: &str) -> State {
    let mut p = line.splitn(3, '\t');
    let (kind, a, b) = (
        p.next().unwrap_or(""),
        p.next().unwrap_or(""),
        p.next().unwrap_or(""),
    );
    match kind {
        "passed" => State::Passed,
        "passed-strict" => State::PassedStrict,
        "failed" => State::Failed(a.into()),
        "refused" => State::Refused(a.into(), b.into()),
        "trapped" => State::Trapped(a.into()),
        "timed-out" => State::TimedOut,
        "unsupported" => State::Unsupported(a.into()),
        _ => State::Trapped(format!("worker wrote {line:?}")),
    }
}

struct Worker {
    child: Child,
    stdin: ChildStdin,
    lines: Receiver<String>,
}

fn spawn(exe: &Path, root: &Path) -> Result<Worker, String> {
    let mut child = Command::new(exe)
        .arg("worker")
        .arg(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| format!("spawn a worker: {e}"))?;
    let stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let (tx, lines) = channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    Ok(Worker {
        child,
        stdin,
        lines,
    })
}

/// The tests' states from `jobs` worker processes of `exe`, each test
/// bounded by `timeout`; a worker that crashes or times out is replaced.
pub fn run_workers(
    exe: &Path,
    root: &Path,
    tests: &[String],
    jobs: usize,
    timeout: Duration,
) -> Result<Vec<State>, String> {
    let next = AtomicUsize::new(0);
    let states = Mutex::new(vec![None; tests.len()]);
    let drive = || drive(exe, root, tests, timeout, &next, &states);
    std::thread::scope(|s| {
        let handles: Vec<_> = (0..jobs.max(1)).map(|_| s.spawn(drive)).collect();
        handles.into_iter().try_for_each(|h| h.join().unwrap())
    })?;
    let states = states.into_inner().unwrap();
    Ok(states
        .into_iter()
        .map(|s| s.expect("every test ran"))
        .collect())
}

fn drive(
    exe: &Path,
    root: &Path,
    tests: &[String],
    timeout: Duration,
    next: &AtomicUsize,
    states: &Mutex<Vec<Option<State>>>,
) -> Result<(), String> {
    let mut current: Option<Worker> = None;
    loop {
        let i = next.fetch_add(1, Ordering::Relaxed);
        if i >= tests.len() {
            break;
        }
        let w = match current.as_mut() {
            Some(w) => w,
            None => current.insert(spawn(exe, root)?),
        };
        writeln!(w.stdin, "{}", tests[i])
            .and_then(|_| w.stdin.flush())
            .ok();
        let state = match w.lines.recv_timeout(timeout) {
            Ok(line) => match read_reply(&tests[i], &line) {
                Ok(state) => state,
                Err(trap) => {
                    // The stream is out of step: no later line can be trusted.
                    let mut w = current.take().unwrap();
                    let _ = w.child.kill();
                    let _ = w.child.wait();
                    trap
                }
            },
            Err(RecvTimeoutError::Timeout) => {
                let mut w = current.take().unwrap();
                let _ = w.child.kill();
                let _ = w.child.wait();
                State::TimedOut
            }
            Err(RecvTimeoutError::Disconnected) => {
                let mut w = current.take().unwrap();
                let status = w.child.wait().map(|s| s.to_string()).unwrap_or_default();
                State::Trapped(format!("crash: {status}"))
            }
        };
        states.lock().unwrap()[i] = Some(state);
    }
    if let Some(w) = current {
        drop(w.stdin);
        let mut child = w.child;
        let _ = child.wait();
    }
    Ok(())
}

fn run<E: Engine>(engine: &E, args: &[String]) -> Result<(), String> {
    let root = suite::root()?;
    let tests = suite::verify(&root)?;
    let label = format!("test262 {}", suite::manifest().commit);
    run_suite(
        engine,
        &root,
        &tests,
        &label,
        &ledger_path(engine.name()),
        args,
    )
}

fn run_sample<E: Engine>(engine: &E, args: &[String]) -> Result<(), String> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/sample");
    let tests = suite::tests_in(&root)?;
    let label = format!("test262 sample ({})", suite::manifest().commit);
    run_suite(
        engine,
        &root,
        &tests,
        &label,
        &sample_ledger_path(engine.name()),
        args,
    )
}

fn run_suite<E: Engine>(
    engine: &E,
    root: &Path,
    tests: &[String],
    label: &str,
    ledger: &Path,
    args: &[String],
) -> Result<(), String> {
    let value = |name: &str| {
        args.iter()
            .position(|a| a == name)
            .and_then(|i| args.get(i + 1))
    };
    let jobs = value("--jobs")
        .and_then(|j| j.parse().ok())
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(1, |n| n.get().div_ceil(2)));
    let started = Instant::now();
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let states = run_workers(&exe, root, tests, jobs, TIMEOUT)?;
    let elapsed = started.elapsed();
    let mut totals = Totals::default();
    let mut features: BTreeMap<String, [usize; 3]> = BTreeMap::new();
    let mut records = String::new();
    for (path, state) in tests.iter().zip(&states) {
        totals.add(path, state);
        let source = std::fs::read_to_string(root.join(path)).unwrap_or_default();
        for f in meta::parse(&source).map(|m| m.features).unwrap_or_default() {
            features.entry(f).or_default()[state.index().min(2)] += 1;
        }
        records.push_str(&format!("{path}\t{}\n", encode(state)));
    }
    if let Some(file) = value("--records") {
        std::fs::write(file, records).map_err(|e| format!("{file}: {e}"))?;
    }
    println!(
        "{} on {label}: {} tests in {:.1} s with {jobs} workers\n",
        engine.name(),
        tests.len(),
        elapsed.as_secs_f64()
    );
    println!("{}", Totals::table(&totals.areas()));
    println!("{}", Totals::table(&totals.dirs));
    println!("| First reason | Tests |\n|---|---:|");
    for (r, n) in totals.ranked().iter().take(60) {
        println!("| {} | {n} |", r.replace('|', "\\|"));
    }
    println!(
        "\n{} distinct first reasons\n\n| Feature | Passed | Passed strict | Not passed |\n|---|---:|---:|---:|",
        totals.reasons.len()
    );
    let mut by_fail: Vec<_> = features.iter().collect();
    by_fail.sort_by(|a, b| b.1[2].cmp(&a.1[2]));
    for (f, [p, s, n]) in by_fail.iter().take(40) {
        println!("| {f} | {p} | {s} | {n} |");
    }
    if totals.counted() != tests.len() {
        return Err(format!(
            "{} states for {} selected tests",
            totals.counted(),
            tests.len()
        ));
    }
    if args.iter().any(|a| a == "--write-ledger") {
        return std::fs::write(ledger, totals.ledger(engine.name())).map_err(|e| e.to_string());
    }
    let want = std::fs::read_to_string(ledger).map_err(|e| format!("{}: {e}", ledger.display()))?;
    let diffs = totals.compare(&want);
    if diffs.is_empty() {
        return Ok(());
    }
    Err(format!(
        "{} directories differ from {} (rerun with --write-ledger once a rise is intended):\n{}",
        diffs.len(),
        ledger.display(),
        diffs.join("\n")
    ))
}

/// Copy the sample, the harness files it names, the module fixtures beside
/// it and the suite's licence from the checkout into `out`. A metadata
/// block's `author` line is dropped; the copyright and licence lines stay.
fn sample(out: &Path) -> Result<(), String> {
    let root = suite::root()?;
    let tests = suite::verify(&root)?;
    let copy = |rel: &str| -> Result<(), String> {
        let to = out.join(rel);
        std::fs::create_dir_all(to.parent().unwrap()).map_err(|e| e.to_string())?;
        let text = std::fs::read_to_string(root.join(rel)).map_err(|e| format!("{rel}: {e}"))?;
        let kept: String = text
            .split_inclusive('\n')
            .filter(|l| !l.starts_with("author:"))
            .collect();
        std::fs::write(&to, kept).map_err(|e| format!("{rel}: {e}"))
    };
    copy("LICENSE")?;
    let mut harness = vec![
        "assert.js".to_string(),
        "sta.js".into(),
        "doneprintHandle.js".into(),
    ];
    for test in suite::sample(&root, &tests) {
        copy(&test)?;
        let source = std::fs::read_to_string(root.join(&test)).map_err(|e| e.to_string())?;
        harness.extend(meta::parse(&source).map(|m| m.includes).unwrap_or_default());
        let dir = Path::new(&test).parent().unwrap();
        for entry in std::fs::read_dir(root.join(dir)).map_err(|e| e.to_string())? {
            let name = entry
                .map_err(|e| e.to_string())?
                .file_name()
                .to_string_lossy()
                .into_owned();
            if name.contains("_FIXTURE") && source.contains(&name) {
                copy(&format!("{}/{name}", dir.display()))?;
            }
        }
    }
    harness.sort();
    harness.dedup();
    for h in harness {
        copy(&format!("harness/{h}"))?;
    }
    Ok(())
}
