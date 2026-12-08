//! The web JS target's half (`--js`): the second implementation of Contract
//! (host/web-js, LLP 1071), run headless by `js/drive.mjs` under Bun and
//! compared with the runner line for line.
//!
//! Each case's program is compiled by `exact-web-js` (the build's own
//! compiler), its module bundled with the runtime and run in a fresh VM
//! context over a small DOM. Its data sources answer from the runner's
//! oracle transcript, synchronously as the runner's do, so a call the JS
//! target makes that the runner did not is a divergence. A program
//! `exact-web-js` refuses is outside the JS target, not a failure.

#[path = "../../../tools/browser/cargo.rs"]
mod tools;
use crate::oracle::Oracle;
use crate::script::{Case, Event};
use crate::{compile, observe};
use exact_plan::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

/// How one case ended on the JS target.
#[derive(Debug, Clone)]
pub enum JsVerdict {
    /// The JS target printed the runner's observation.
    Agree {
        /// The JS observation, retained for property checks.
        js: Vec<String>,
    },
    /// The compiler refused the program (the runner never ran it).
    Refused(String),
    /// `exact-web-js` refused it: outside the JS target.
    Outside(String),
    /// The observations differ at line `at` (0-based, `#` lines skipped).
    Diverge {
        /// Index of the first difference.
        at: usize,
        /// The runner's observation (with its `#` commentary).
        rust: Vec<String>,
        /// The JS target's (with its `#` commentary).
        js: Vec<String>,
    },
    /// The driver failed on the case.
    Error(String),
}

/// `exact-web-js`, built once (as `leanrun::build` builds the semantics).
pub fn build() -> Result<PathBuf, String> {
    tools::try_tool(
        &repo(),
        "exact-web-js",
        &["-q", "-p", "exact-web-js", "--bin", "exact-web-js"],
    )
}

fn repo() -> PathBuf {
    crate::leanrun::project()
        .parent()
        .expect("the repository")
        .to_path_buf()
}

/// `bun`, from `BUN`, `PATH`, or its installer's default place.
pub fn bun() -> PathBuf {
    if let Some(b) = std::env::var_os("BUN") {
        return PathBuf::from(b);
    }
    if let Some(home) = std::env::var_os("HOME") {
        let b = Path::new(&home).join(".bun/bin/bun");
        if b.is_file() {
            return b;
        }
    }
    PathBuf::from("bun")
}

/// A number as the batch carries it: its bits, which JSON cannot lose.
fn number(n: f64) -> String {
    format!("{{\"$\":\"{:016x}\"}}", n.to_bits())
}

fn string(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A value as the JS runtime holds it (rt.js `value_`): lists and records
/// are arrays, unit and `none` null, `some(v)` v.
fn value(v: &Value) -> String {
    match v {
        Value::Number(n) => number(*n),
        Value::Bool(b) => b.to_string(),
        v if v.is_str() => string(v.as_str().unwrap_or_default()),
        Value::Option(Some(inner)) => value(inner),
        Value::List(items) | Value::Record(items) => {
            let parts: Vec<String> = items.iter().map(value).collect();
            format!("[{}]", parts.join(","))
        }
        _ => "null".into(),
    }
}

fn event(e: &Event) -> String {
    match e {
        Event::Tap(t) => format!("{{\"tap\":{}}}", string(t)),
        Event::Type(t, s) => format!("{{\"type\":[{},{}]}}", string(t), string(s)),
        Event::Clock(ms) | Event::TestClock(ms) => format!("{{\"clock\":{}}}", number(*ms)),
        Event::Land | Event::InputLand => "{\"land\":true}".into(),
    }
}

/// A case run on the runner, ready for the driver.
struct Ready {
    rust: Vec<String>,
    json: String,
    /// The runner's `sin` and `cos` of each input the JS target asked for,
    /// by `sin:`/`cos:` and the input's bits, as the driver keys them.
    trig: BTreeMap<String, String>,
}

impl Ready {
    /// The case's line of the driver's batch, with its `trig` answers.
    fn line(&self) -> String {
        let answers: Vec<String> = self
            .trig
            .iter()
            .map(|(k, v)| format!("{}:{}", string(k), string(v)))
            .collect();
        let open = self.json.strip_suffix('}').expect("the case is an object");
        format!("{open},\"trig\":{{{}}}}}", answers.join(","))
    }
}

/// Run `case` on the runner and write its half of a batch; the program goes
/// to `dir` unless it is its own file, unchanged (its `use`s resolve there).
fn prepare(case: &Case, dir: &Path, index: usize) -> Result<Ready, JsVerdict> {
    if case.prerendered {
        return Err(JsVerdict::Outside(
            "a prerendered page: the driver boots the agent's way, every tab panel waiting".into(),
        ));
    }
    let plan = compile(case).map_err(JsVerdict::Refused)?;
    let (rust, data) = observe::run(plan.clone(), Oracle::for_case(&plan, case), &case.events);
    let data = data.expect("the oracle comes back");
    let file = match &case.path {
        Some(p) if std::fs::read_to_string(p).ok().as_deref() == Some(case.source.as_str()) => {
            p.clone()
        }
        _ => {
            let f = dir.join(format!("case-{index}.contract"));
            std::fs::write(&f, &case.source)
                .map_err(|e| JsVerdict::Error(format!("{}: {e}", f.display())))?;
            f
        }
    };
    let answers: Vec<String> = data
        .transcript
        .borrow()
        .iter()
        .map(|c| {
            let args: Vec<String> = c.args.iter().map(|(_, a)| value(a)).collect();
            format!(
                "[{},[{}],{}]",
                string(&c.source),
                args.join(","),
                value(&c.answer.1)
            )
        })
        .collect();
    let facts: Vec<String> = data
        .facts
        .borrow()
        .iter()
        .map(|(name, _, v)| format!("{}:{}", string(name), value(v)))
        .collect();
    let events: Vec<String> = case.events.iter().map(event).collect();
    // The device's store at launch, and the persisted states whose `store`
    // lines follow the slots (LLP 1116 D5).
    let stored: Vec<String> = data
        .snapshot()
        .iter()
        // Persisted states, which are text
        .map(|(k, v)| format!("{}:{}", string(k), string(&String::from_utf8_lossy(v))))
        .collect();
    let persisted: Vec<String> = plan
        .slots
        .iter()
        .filter(|s| s.persist)
        .map(|s| string(plan.str(s.name)))
        .collect();
    let hosts: Vec<String> = data.host_sources().into_iter().map(string).collect();
    let json = format!(
        "{{\"hostSources\":[{}],\"file\":{},\"events\":[{}],\"answers\":[{}],\"facts\":{{{}}},\"stored\":{{{}}},\"persisted\":[{}]}}",
        hosts.join(","),
        string(&file.display().to_string()),
        events.join(","),
        answers.join(","),
        facts.join(","),
        stored.join(","),
        persisted.join(",")
    );
    Ok(Ready {
        rust,
        json,
        trig: BTreeMap::new(),
    })
}

/// One driver process over `ready`; each case's result line.
fn drive(compiler: &Path, dir: &Path, ready: &[&Ready]) -> Result<Vec<String>, String> {
    let cases: Vec<String> = ready.iter().map(|r| r.line()).collect();
    let batch = format!(
        "{{\"compiler\":{},\"work\":{},\"cases\":[{}]}}",
        string(&compiler.display().to_string()),
        string(&dir.join("runtime").display().to_string()),
        cases.join(",\n")
    );
    let file = dir.join("batch.json");
    std::fs::write(&file, batch).map_err(|e| format!("{}: {e}", file.display()))?;
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("js/drive.mjs");
    let out = Command::new(bun())
        .arg(&script)
        .arg(&file)
        .output()
        .map_err(|e| format!("bun {}: {e} (is Bun installed?)", script.display()))?;
    let lines: Vec<String> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::to_string)
        .collect();
    if !out.status.success() || lines.len() != ready.len() {
        return Err(format!(
            "{}: the driver printed {} of {} cases:\n{}",
            file.display(),
            lines.len(),
            ready.len(),
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    Ok(lines)
}

/// A driver line's field `name`: its strings (`lines`), or its one string
/// (`outside`, `error`).
fn field(line: &serde_json::Value, name: &str) -> Option<Vec<String>> {
    match line.get(name)? {
        serde_json::Value::String(s) => Some(vec![s.clone()]),
        serde_json::Value::Array(items) => Some(
            items
                .iter()
                .map(|i| i.as_str().unwrap_or_default().to_string())
                .collect(),
        ),
        _ => None,
    }
}

fn verdict(rust: Vec<String>, text: &str) -> JsVerdict {
    // The JS module exposes no commit trace. Compare configurations and
    // outcomes, omitting `ran` lines on both sides (LLP 1148 D3).
    let rust: Vec<String> = rust
        .into_iter()
        .filter(|l| !l.starts_with("ran "))
        .collect();
    let line: serde_json::Value = match serde_json::from_str(text) {
        Ok(l) => l,
        Err(e) => return JsVerdict::Error(format!("{e}: {text}")),
    };
    let line = &line;
    if let Some(why) = field(line, "outside") {
        return JsVerdict::Outside(why.concat());
    }
    let Some(js) = field(line, "lines") else {
        return JsVerdict::Error(
            field(line, "error").map_or_else(|| text.to_string(), |e| e.concat()),
        );
    };
    let js: Vec<String> = js.into_iter().filter(|l| !l.starts_with("ran ")).collect();
    let (r, j) = (normalized(&rust), normalized(&js));
    // A question the runner never asked shows as a `#` note; it counts only
    // where the lines differ (inside a commit both refuse, the order of
    // what each evaluates before refusing is not observable).
    let at = r.iter().zip(&j).position(|(a, b)| a != b);
    match at {
        None if r.len() == j.len() => JsVerdict::Agree { js },
        None => JsVerdict::Diverge {
            at: r.len().min(j.len()),
            rust,
            js,
        },
        Some(at) => JsVerdict::Diverge { at, rust, js },
    }
}

/// The `sin:`/`cos:` inputs a driver line says the JS target asked for and
/// the harness has not answered.
fn asked(text: &str) -> Vec<String> {
    serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .and_then(|l| field(&l, "asked"))
        .unwrap_or_default()
}

/// The runner's answer for a driver's `sin:<bits>` or `cos:<bits>` key, as
/// its bits: `exact_motion::math`, the runner's pinned libm.
fn libm(key: &str) -> Option<String> {
    let (f, bits) = key.split_once(':')?;
    let x = f64::from_bits(u64::from_str_radix(bits, 16).ok()?);
    let y = match f {
        "sin" => exact_motion::math::sin(x),
        "cos" => exact_motion::math::cos(x),
        _ => return None,
    };
    Some(format!("{:016x}", y.to_bits()))
}

/// How many times a case is driven at most while it asks for `sin` or
/// `cos` of inputs not yet answered: each drive answers the inputs the one
/// before it reached, so a chain of `n` trig results takes `n + 1`. A case
/// still asking after the last is a driver error, never scored.
const TRIG_ROUNDS: usize = 32;

/// Run `cases` on the runner and the JS target, `batch` cases per driver
/// process, the processes side by side (`DIFFTEST_JOBS`, as [`crate::check`]).
pub fn check(
    compiler: &Path,
    cases: &[Case],
    batch: usize,
    tag: &str,
) -> Result<Vec<JsVerdict>, String> {
    let root = crate::work_dir()
        .join("js")
        .join(format!("{tag}-{}", std::process::id()));
    let chunks: Vec<&[Case]> = cases.chunks(batch.max(1)).collect();
    let jobs = std::env::var("DIFFTEST_JOBS")
        .ok()
        .and_then(|j| j.parse::<usize>().ok())
        .unwrap_or_else(|| {
            std::thread::available_parallelism().map_or(2, |n| (n.get() / 2).max(1))
        });
    let next = std::sync::atomic::AtomicUsize::new(0);
    type Done = Result<Vec<JsVerdict>, String>;
    let results: Vec<std::sync::Mutex<Option<Done>>> =
        chunks.iter().map(|_| std::sync::Mutex::new(None)).collect();
    std::thread::scope(|scope| {
        for _ in 0..jobs.min(chunks.len()) {
            scope.spawn(|| loop {
                let b = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let Some(chunk) = chunks.get(b) else { break };
                let r = run_chunk(compiler, chunk, &root.join(b.to_string()));
                *results[b].lock().expect("result slot") = Some(r);
            });
        }
    });
    let mut out = Vec::new();
    for r in results {
        out.extend(
            r.into_inner()
                .expect("result slot")
                .expect("every batch ran")?,
        );
    }
    Ok(out)
}

fn run_chunk(compiler: &Path, chunk: &[Case], dir: &Path) -> Result<Vec<JsVerdict>, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let prepared: Vec<Result<Ready, JsVerdict>> = chunk
        .iter()
        .enumerate()
        .map(|(i, c)| prepare(c, dir, i))
        .collect();
    let mut ready: Vec<Ready> = Vec::new();
    let mut slots: Vec<Result<usize, JsVerdict>> = Vec::new();
    for p in prepared {
        slots.push(p.map(|r| {
            ready.push(r);
            ready.len() - 1
        }));
    }
    // Drive every case, then again each that asked for `sin` or `cos` of an
    // input the harness had not answered, with those answered.
    let mut lines: Vec<String> = vec![String::new(); ready.len()];
    let mut pending: Vec<usize> = (0..ready.len()).collect();
    for _ in 0..TRIG_ROUNDS {
        if pending.is_empty() {
            break;
        }
        let batch: Vec<&Ready> = pending.iter().map(|&i| &ready[i]).collect();
        let driven = drive(compiler, dir, &batch)?;
        let mut again = Vec::new();
        for (&i, line) in pending.iter().zip(driven) {
            let keys = asked(&line);
            lines[i] = line;
            if keys.is_empty() {
                continue;
            }
            for k in keys {
                if let Some(v) = libm(&k) {
                    ready[i].trig.insert(k, v);
                }
            }
            again.push(i);
        }
        pending = again;
    }
    let mut ready: Vec<Option<Ready>> = ready.into_iter().map(Some).collect();
    Ok(slots
        .into_iter()
        .map(|s| match s {
            Ok(i) if pending.contains(&i) => JsVerdict::Error(format!(
                "sin or cos inputs still unanswered after {TRIG_ROUNDS} drives: {}",
                asked(&lines[i]).join(" ")
            )),
            Ok(i) => {
                let r = ready[i].take().expect("each case once");
                verdict(r.rust, &lines[i])
            }
            Err(v) => v,
        })
        .collect())
}

/// Shrink a case diverging on the JS target: drop events while it still
/// diverges, one driver process per round.
pub fn shrink(compiler: &Path, case: &Case, tag: &str) -> Result<Case, String> {
    let mut best = case.clone();
    loop {
        if best.events.is_empty() {
            return Ok(best);
        }
        let candidates: Vec<Case> = (0..best.events.len())
            .map(|i| {
                let mut c = best.clone();
                c.events.remove(i);
                c
            })
            .collect();
        let verdicts = check(compiler, &candidates, usize::MAX, tag)?;
        match candidates
            .into_iter()
            .zip(verdicts)
            .find(|(_, v)| matches!(v, JsVerdict::Diverge { .. }))
        {
            Some((c, _)) => best = c,
            None => return Ok(best),
        }
    }
}

/// The `js-differences.toml` law that names `case` with this first differing
/// pair (the runner's line, the JS target's), if any.
fn declared(
    case: &str,
    at: usize,
    rust: &[String],
    js: &[String],
) -> Result<Option<String>, String> {
    let table: toml::Value =
        toml::from_str(include_str!("../js-differences.toml")).map_err(|e| e.to_string())?;
    let laws = table
        .get("law")
        .and_then(toml::Value::as_array)
        .ok_or("js-differences.toml: expected law rows")?;
    Ok(declared_in(laws, case, at, rust, js))
}

fn declared_in(
    laws: &[toml::Value],
    case: &str,
    at: usize,
    rust: &[String],
    js: &[String],
) -> Option<String> {
    let runner = line_at(rust, at);
    let js_line = line_at(js, at);
    laws.iter()
        .find(|law| {
            law.get("runner").and_then(toml::Value::as_str) == Some(runner.as_str())
                && law.get("js").and_then(toml::Value::as_str) == Some(js_line.as_str())
                && follows_schedule(law, rust, js)
                && law
                    .get("cases")
                    .and_then(toml::Value::as_array)
                    .is_some_and(|c| c.iter().any(|v| v.as_str() == Some(case)))
        })
        .and_then(|law| law.get("name")?.as_str().map(str::to_owned))
}

/// A scheduled exception accounts for every changed line and checks the
/// eventual result. Journal commentary is already outside the comparison.
fn follows_schedule(law: &toml::Value, runner: &[String], js: &[String]) -> bool {
    let Some(changes) = law.get("changes") else {
        return true;
    };
    let Some(changes) = changes.as_array() else {
        return false;
    };
    let runner = normalized(runner);
    let js = normalized(js);
    if runner.len() != js.len() {
        return false;
    }
    let mut step = "";
    let mut actual = Vec::new();
    for (r, j) in runner.iter().zip(&js) {
        if r.starts_with("== ") {
            step = r;
        }
        if r != j {
            actual.push([step, r, j]);
        }
    }
    let expected = changes
        .iter()
        .map(|row| {
            let [step, r, j] = row.as_array()?.as_slice() else {
                return None;
            };
            Some([step.as_str()?, r.as_str()?, j.as_str()?])
        })
        .collect::<Option<Vec<_>>>();
    if expected.as_ref() != Some(&actual) {
        return false;
    }
    let Some(settled) = law.get("settled") else {
        return true;
    };
    let Some((label, facts)) = settled.as_array().and_then(|lines| lines.split_first()) else {
        return false;
    };
    let Some(start) = js.iter().position(|line| Some(*line) == label.as_str()) else {
        return false;
    };
    let block: Vec<_> = js[start + 1..]
        .iter()
        .take_while(|l| !l.starts_with("== "))
        .copied()
        .collect();
    facts
        .iter()
        .all(|fact| fact.as_str().is_some_and(|line| block.contains(&line)))
}

fn normalized(lines: &[String]) -> Vec<&str> {
    lines
        .iter()
        .map(String::as_str)
        .filter(|l| !l.starts_with('#'))
        .collect()
}

/// The observation's `at`th line, `#` commentary skipped.
fn line_at(v: &[String], at: usize) -> String {
    v.iter()
        .filter(|l| !l.starts_with('#'))
        .nth(at)
        .cloned()
        .unwrap_or_else(|| "<end>".into())
}

/// Print every case the JS target did not agree on, keeping a reproduction
/// (shrunk first when `shrinking`), and the summary; whether the run passed.
/// `lean` says, by case, whether the semantics agreed with the runner.
pub fn report(
    compiler: &Path,
    cases: &[Case],
    verdicts: &[JsVerdict],
    lean: Option<&[bool]>,
    shrinking: bool,
    verbose_outside: bool,
    strict_refusals: bool,
) -> Result<bool, String> {
    let (mut agree, mut diverge, mut outside, mut refused, mut errors) = (0, 0, 0, 0, 0);
    let mut declarations = 0;
    let dir = crate::work_dir().join("failures");
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for (i, (case, v)) in cases.iter().zip(verdicts).enumerate() {
        match v {
            JsVerdict::Agree { .. } => agree += 1,
            JsVerdict::Refused(e) => {
                refused += 1;
                if strict_refusals {
                    println!("REFUSED {}: {e}", case.name);
                }
            }
            JsVerdict::Outside(why) => {
                outside += 1;
                if verbose_outside {
                    println!(
                        "OUTSIDE-JS {}: {}",
                        case.name,
                        why.lines().next().unwrap_or_default()
                    );
                }
            }
            JsVerdict::Error(e) => {
                errors += 1;
                println!("ERROR-JS {}: {e}", case.name);
            }
            JsVerdict::Diverge { at, rust, js } => {
                if let Some(law) = declared(&case.name, *at, rust, js)? {
                    declarations += 1;
                    println!("DECLARED-JS {}: {law}", case.name);
                    continue;
                }
                diverge += 1;
                let (case, rust, js, at) = if shrinking {
                    let c = shrink(compiler, case, &format!("shrink-{i}"))?;
                    match check(
                        compiler,
                        std::slice::from_ref(&c),
                        1,
                        &format!("shrunk-{i}"),
                    )?
                    .pop()
                    {
                        Some(JsVerdict::Diverge { at, rust, js }) => (c, rust, js, at),
                        _ => (case.clone(), rust.clone(), js.clone(), *at),
                    }
                } else {
                    (case.clone(), rust.clone(), js.clone(), *at)
                };
                let stem = dir.join(format!("{}-js-{i}", std::process::id()));
                let events: Vec<String> = case.events.iter().map(Event::label).collect();
                let _ = std::fs::write(stem.with_extension("contract"), &case.source);
                let _ = std::fs::write(stem.with_extension("events"), events.join("\n"));
                let _ = std::fs::write(stem.with_extension("rust.txt"), rust.join("\n"));
                let _ = std::fs::write(stem.with_extension("js.txt"), js.join("\n"));
                let why: String = js
                    .iter()
                    .filter(|l| l.starts_with('#'))
                    .take(3)
                    .map(|l| format!("\n  js {l}"))
                    .collect();
                let semantics = match lean.map(|l| l[i]) {
                    Some(true) => "\n  lean: agrees with the runner",
                    Some(false) => "\n  lean: does not agree with the runner either",
                    None => "",
                };
                println!(
                    "DIVERGE-JS {} at line {at}:\n  rust: {}\n  js:   {}{why}{semantics}\n  kept: {}.{{contract,events,rust.txt,js.txt}}",
                    case.name,
                    line_at(&rust, at),
                    line_at(&js, at),
                    stem.display()
                );
            }
        }
    }
    println!(
        "difftest js: {} cases: {agree} agree, {diverge} diverge, {declarations} declared, {outside} outside the JS target, {refused} refused by the compiler, {errors} driver errors",
        cases.len()
    );
    Ok(diverge == 0 && errors == 0 && (!strict_refusals || refused == 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strict_refusals_fail_js_report_while_non_strict_allows_them() {
        let case = Case {
            name: "corpus/broken.contract:test".into(),
            seed: None,
            path: None,
            source: String::new(),
            events: Vec::new(),
            stored: false,
            launch: Default::default(),
            prerendered: false,
        };
        let verdicts = [JsVerdict::Refused("syntax error".into())];
        assert_eq!(
            report(
                Path::new("/unused"),
                std::slice::from_ref(&case),
                &verdicts,
                None,
                false,
                true,
                true,
            )
            .unwrap(),
            false
        );
        assert_eq!(
            report(
                Path::new("/unused"),
                std::slice::from_ref(&case),
                &verdicts,
                None,
                false,
                true,
                false,
            )
            .unwrap(),
            true
        );
    }

    #[test]
    fn agreeing_js_observations_are_retained_for_always_checks() {
        let lines = vec![
            "== boot".into(),
            "outcome ok".into(),
            "slot ready true".into(),
            "== tap \"go\"".into(),
            "ran handler go ok".into(),
            "outcome ok".into(),
            "slot ready false".into(),
        ];
        let json = serde_json::json!({ "lines": lines.iter().filter(|l: &&String| !l.starts_with("ran ")).collect::<Vec<_>>() });
        let JsVerdict::Agree { js } = verdict(lines, &json.to_string()) else {
            panic!("configurations agree")
        };
        let properties =
            contract::properties("always \"ready stays\"\n  expect state ready stays true\n")
                .unwrap();
        let report = crate::property::evaluate(&properties, &js);
        assert_eq!(report.failures.len(), 1);
        assert_eq!(report.failures[0].step, 1);
    }

    #[test]
    #[ignore = "needs Bun and the web JS compiler"]
    fn a_press_that_reaches_an_ancestor_is_outside_direct_dispatch() {
        let path = crate::leanrun::project().join("corpus/views/press-on-child.contract");
        let cases = crate::corpus(&[path])
            .unwrap()
            .0
            .into_iter()
            .map(|s| s.case)
            .collect::<Vec<_>>();
        assert_eq!(cases.len(), 1);
        let verdicts = check(&build().unwrap(), &cases, 1, "press-on-child").unwrap();
        assert!(
            matches!(&verdicts[..], [JsVerdict::Outside(reason)] if reason.contains("ancestor")),
            "expected an outside verdict for a press that bubbles, got {verdicts:?}"
        );
    }

    /// A named case passes only with its law's first differing pair; another
    /// pair on it, or the same pair on a case not named, is a divergence.
    #[test]
    fn a_declared_divergence_is_its_named_case_and_pair_only() {
        let case = "corpus/fixture.contract: named case";
        let law = toml::from_str(
            r#"
            name = "fixture-law"
            runner = "outcome refused"
            js = "outcome poisoned"
            cases = ["corpus/fixture.contract: named case"]
        "#,
        )
        .unwrap();
        let laws = [law];
        assert_eq!(
            declared_in(
                &laws,
                case,
                0,
                &["outcome refused".into()],
                &["outcome poisoned".into()]
            ),
            Some("fixture-law".into())
        );
        for (case, runner, js) in [
            (case, "outcome refused", "outcome ok"),
            (case, "slot k n0000000000000000", "slot k n3ff0000000000000"),
            (
                "corpus/fixture.contract: another case",
                "outcome refused",
                "outcome poisoned",
            ),
        ] {
            assert_eq!(
                declared_in(&laws, case, 0, &[runner.into()], &[js.into()]),
                None,
                "{case}: {js}"
            );
        }
    }

    #[test]
    #[ignore = "needs Bun and the web JS compiler"]
    fn the_due_send_comparison_refuses_a_lost_send() {
        let path = crate::leanrun::project().join("corpus/routes/refused-continuation.contract");
        let cases = crate::corpus(&[path])
            .unwrap()
            .0
            .into_iter()
            .map(|s| s.case)
            .collect::<Vec<_>>();
        assert_eq!(cases.len(), 1);
        let compiler = build().unwrap();
        let actual = check(&compiler, &cases, 1, "retained-send").unwrap();
        assert!(report(&compiler, &cases, &actual, None, false, false, false).unwrap());
        let JsVerdict::Agree { js } = actual.into_iter().next().unwrap() else {
            panic!("both executors drain the queued sends before the press");
        };
        for (before, after) in [
            ("queued saved 0", "queued saved 1"),
            ("slot saved some(true)", "slot saved some(false)"),
        ] {
            let mut lost = js.clone();
            let press = lost
                .iter()
                .position(|line| line == "== tap \"open\"")
                .unwrap();
            let changed = lost
                .iter()
                .enumerate()
                .skip(press + 1)
                .take_while(|(_, line)| !line.starts_with("== "))
                .find_map(|(index, line)| (line == before).then_some(index))
                .unwrap();
            lost[changed] = after.into();
            let seeded = verdict(
                js.clone(),
                &serde_json::json!({ "lines": lost }).to_string(),
            );
            assert!(
                matches!(&seeded, JsVerdict::Diverge { at, .. } if *at == normalized(&js[..changed]).len())
            );
            assert!(!report(&compiler, &cases, &[seeded], None, false, false, false).unwrap());
        }
    }

    /// The driver's key for `sin(4)` answers the runner's bits, which
    /// JavaScriptCore's `Math.sin` misses by one unit in the last place.
    #[test]
    fn a_trig_key_answers_the_runners_bits() {
        let key = format!("sin:{:016x}", 4f64.to_bits());
        assert_eq!(libm(&key).as_deref(), Some("bfe837b9dddc1eae"));
        assert_eq!(libm("tan:3fe0000000000000"), None);
        let ready = Ready {
            rust: Vec::new(),
            json: "{\"file\":\"a\"}".into(),
            trig: BTreeMap::from([(key, "bfe837b9dddc1eae".to_string())]),
        };
        assert_eq!(
            ready.line(),
            "{\"file\":\"a\",\"trig\":{\"sin:4010000000000000\":\"bfe837b9dddc1eae\"}}"
        );
    }
}
