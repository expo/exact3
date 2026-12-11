//! Selected commands run in place, with receipts for declared inputs (LLP 1172.025 B1).
use crate::checks::{self, CheckReport};
use crate::owners::Owners;
use crate::process::{capture, shell, tail, Output};
use crate::receipt::history::{Cause, History};
use crate::receipt::{
    changed_tools, component, qualification_path, Key, Qualification, ToolDigests,
};
use crate::units::{Selection, Unit, Units};
use crate::{read_json, write_json};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub struct GateOptions {
    pub root: PathBuf,
    pub base: String,
    /// Receipts and timings, shared by worktrees.
    pub cache: PathBuf,
    pub budget: Duration,
    pub build_budget: Duration,
    pub deny: Option<PathBuf>,
    /// Select every gate unit, whatever changed.
    pub all: bool,
    /// Ignore matching receipts to obtain fresh processor readings.
    pub remeasure: Option<String>,
    /// A dependency directory with more entries is removed before units run ([`BUILD_FILES`]).
    pub build_files: usize,
}

/// Every compiler a check starts lists its whole dependency directory, about 2 µs of
/// processor per entry; past this, a fresh build's 10,000 grows the doctest rows past budget.
pub const BUILD_FILES: usize = 40_000;
const PROCESSOR_LOAD: &str = "machine-load: more than three commands exceeded the hard processor bound on the first reading; each needs a reading in isolation";

fn discovery_allowance(budget: Duration) -> Duration {
    budget.clamp(Duration::from_secs(30), Duration::from_secs(300))
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Verdict {
    pub schema: u32,
    pub passed: bool,
    pub wall_ms: u64,
    pub budget_ms: u64,
    pub build_budget_ms: u64,
    #[serde(default)]
    pub build_budget_exceeded: bool,
    pub base: String,
    pub tree: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub record: Option<String>,
    pub changed: Vec<String>,
    pub widened: Option<String>,
    /// Always empty: no exception widens a budget. Schema-1 readers require the field.
    #[serde(default)]
    pub exceptions: Vec<String>,
    pub passed_units: Vec<Pass>,
    pub failures: Vec<Finding>,
    pub not_started: Vec<Finding>,
    pub hourly: Vec<Finding>,
    pub skipped: Vec<Finding>,
    #[cfg(debug_assertions)]
    #[serde(default)]
    pub work_counts: crate::work::Counts,
    pub overhead_seconds: BTreeMap<String, f64>,
    pub checks: Option<CheckReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub not_run: Option<String>,
    pub cost: Cost,
    pub unit_times: Vec<UnitTime>,
    #[serde(default)]
    pub budget_misses: Vec<BudgetMiss>,
}

impl Verdict {
    fn timed<T>(&mut self, stage: &str, run: impl FnOnce() -> T) -> T {
        let start = Instant::now();
        let result = run();
        *self.overhead_seconds.entry(stage.into()).or_default() += start.elapsed().as_secs_f64();
        result
    }
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct GateReport {
    #[serde(flatten)]
    pub verdict: Verdict,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reruns: Vec<Rerun>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub diagnostics: Vec<String>,
    #[serde(skip)]
    pub(crate) index: String,
}

impl GateReport {
    pub(crate) fn interruption(&self) -> Option<&str> {
        self.verdict.failures.iter().find_map(|failure| {
            failure.reason.starts_with("interrupted:").then_some(failure.reason.as_str())
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BudgetMiss {
    pub unit: String,
    pub observed_ms: u64,
    pub measured_ms: u64,
    pub budget_ms: u64,
    #[serde(default)]
    pub deps_files: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmation: Option<ProcessorConfirmation>,
}

impl BudgetMiss {
    pub fn stale_declaration(&self) -> bool {
        !self.unit.starts_with("default:") && self.observed_ms > self.measured_ms.saturating_mul(3)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessorConfirmation {
    pub observed_ms: u64,
    pub deps_files: usize,
    pub reason: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Cost {
    pub build_seconds: f64,
    pub test_seconds: f64,
    pub units_run: usize,
    pub units_reused: usize,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct UnitTime {
    pub unit: String,
    pub build_seconds: f64,
    pub test_seconds: f64,
    #[serde(default)]
    pub prerequisite_steps_ms: u64,
    #[serde(default)]
    pub estimated_waiting_ms: u64,
    #[serde(default)]
    pub measured_ms: u64,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Rerun {
    pub unit: String,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub changed_tools: Vec<String>,
    pub qualified: Option<Key>,
    pub integrated: Key,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub causes: Vec<Cause>,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Finding {
    pub unit: String,
    pub command: String,
    pub reason: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub append: Option<AppendLine>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppendLine {
    pub file: String,
    pub line: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pass {
    pub unit: String,
    pub reused: bool,
    pub key: Key,
}

#[derive(Serialize, Deserialize)]
struct Receipt {
    key: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    completed_tests: bool,
}

/// One verdict, whatever fails. Revision checks and units both always run.
pub fn gate(options: &GateOptions) -> Verdict {
    gate_report(options).verdict
}

pub fn gate_report(options: &GateOptions) -> GateReport {
    evaluate(options, Invocation::Qualification, false, Default::default())
}

pub(crate) fn integrated_gate(
    options: &GateOptions,
    revision: &str,
    dry: bool,
    refused: Option<&str>,
    admission: bool,
) -> GateReport {
    evaluate(
        options,
        Invocation::Integration { revision, refused, admission },
        dry,
        Default::default(),
    )
}

#[derive(Clone, Copy)]
pub(crate) enum Invocation<'a> {
    Qualification,
    Integration {
        revision: &'a str,
        refused: Option<&'a str>,
        admission: bool,
    },
    #[cfg(test)]
    Fixture,
}

pub(crate) fn evaluate(
    options: &GateOptions,
    invocation: Invocation<'_>,
    dry: bool,
    work: std::rc::Rc<crate::work::Work>,
) -> GateReport {
    let execute = |root: &Path,
                   command: &str,
                   budget,
                   environment: Option<&crate::process::BlockingEnvironment>| {
        let deadline = Instant::now() + budget;
        match environment {
            Some(environment) => environment.shell(root, command, deadline),
            None => shell(root, command, deadline),
        }
    };
    let mut report = run_gate(options, execute, work, invocation);
    if !report.verdict.passed {
        let paths = regex::Regex::new(
            r#"(?m)(^|[\s"'\x60=(:,\[<>])(?:https?://[^\s"'\x60<>]+|(?:file://)?(?:[a-zA-Z]:[\\/]|\\\\|/+|~[^/\s]*/)[^\s"'\x60<>()\[\]{},;:]*)"#,
        )
        .unwrap();
        let mut value = serde_json::to_value(&report).unwrap();
        remove_absolute_paths(&mut value, &paths);
        report = serde_json::from_value(value).unwrap();
        let cancelled =
            matches!(invocation, Invocation::Integration { .. }) && report.interruption().is_some();
        if let Err(error) =
            if dry || cancelled { Ok(()) } else { save_failure(&options.cache, &mut report) }
        {
            report.verdict.record = None;
            report.verdict.failures.push(Finding {
                unit: "qualification-record".into(),
                append: None,
                command: format!("scripts/gate --base {}", report.verdict.base),
                reason: format!("check-failed: cannot save the gate verdict in failed-qualifications: {}; make the gate cache writable and retry", relative_diagnostic(&error.to_string(), &paths)),
            });
        }
    }
    report
}

fn remember_qualification(
    options: &GateOptions,
    base: String,
    tree: String,
    tools: ToolDigests,
    verdict: &Verdict,
) -> Result<(), String> {
    let deadline = Some(Instant::now() + discovery_allowance(options.budget));
    let head_and_tree = git(&options.root, &["rev-parse", "HEAD", "HEAD^{tree}"], deadline)?;
    let (head, committed_tree) = head_and_tree.split_once('\n').ok_or("missing HEAD tree")?;
    if committed_tree != tree {
        return Ok(());
    }
    let path = qualification_path(&options.cache, head);
    fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
    let keys =
        verdict.passed_units.iter().map(|pass| (pass.unit.clone(), pass.key.clone())).collect();
    let processor_misses = verdict
        .budget_misses
        .iter()
        .filter(|miss| miss.confirmation.is_some() || miss.stale_declaration())
        .cloned()
        .collect();
    write_json(&path, &Qualification { base, tree, keys, tools, processor_misses })
}

fn relative_diagnostic(text: &str, paths: &regex::Regex) -> String {
    paths
        .replace_all(text, |hit: &regex::Captures<'_>| {
            let token = &hit[0][hit[1].len()..];
            if token.starts_with("https://") || token.starts_with("http://") {
                hit[0].to_string()
            } else {
                format!("{}<path>", &hit[1])
            }
        })
        .into_owned()
}

fn remove_absolute_paths(value: &mut serde_json::Value, paths: &regex::Regex) {
    match value {
        serde_json::Value::String(s) => *s = relative_diagnostic(s, paths),
        serde_json::Value::Array(items) => {
            items.iter_mut().for_each(|item| remove_absolute_paths(item, paths))
        }
        serde_json::Value::Object(fields) => {
            for (key, value) in fields {
                // The append payload is a file record, so its bytes must survive the verdict.
                if key != "append" {
                    remove_absolute_paths(value, paths);
                }
            }
        }
        _ => {}
    }
}

fn save_failure(cache: &Path, report: &mut GateReport) -> std::io::Result<()> {
    const DIRECTORY: &str = "failed-qualifications";
    const LIMIT: usize = 8;
    let directory = cache.join(DIRECTORY);
    fs::create_dir_all(&directory)?;
    let lock = open_lock(&directory.join(".lock"))?;
    lock.lock()?;
    let mut records = Vec::new();
    for entry in fs::read_dir(&directory)? {
        let entry = entry?;
        let name = entry.file_name();
        if name.to_str().is_some_and(|n| n.starts_with("gate-") && n.ends_with(".json"))
            && entry.file_type()?.is_file()
        {
            records.push((entry.metadata()?.modified()?, entry.path()));
        }
    }
    let mut file = tempfile::Builder::new().prefix("gate-").tempfile_in(&directory)?;
    let path = file.path().with_extension("json");
    report.verdict.record =
        Some(format!("{DIRECTORY}/{}", path.file_name().unwrap().to_string_lossy()));
    serde_json::to_writer(&mut file, report)?;
    records.sort_unstable();
    for (_, path) in records.iter().take((records.len() + 1).saturating_sub(LIMIT)) {
        fs::remove_file(path)?;
    }
    file.persist_noclobber(path)?;
    Ok(())
}

#[cfg(test)]
pub(crate) use crate::tests::{gate_with, gate_with_work};

pub(crate) fn run_gate(
    options: &GateOptions,
    mut execute: impl FnMut(
        &Path,
        &str,
        Duration,
        Option<&crate::process::BlockingEnvironment>,
    ) -> Result<Output, String>,
    work: std::rc::Rc<crate::work::Work>,
    invocation: Invocation<'_>,
) -> GateReport {
    let start = Instant::now();
    let mut report = GateReport {
        verdict: Verdict {
            schema: 1,
            budget_ms: options.budget.as_millis() as u64,
            build_budget_ms: options.build_budget.as_millis() as u64,
            base: options.base.clone(),
            ..Verdict::default()
        },
        ..GateReport::default()
    };
    let mut pending = None;
    let result = run(options, &mut execute, &mut report, work.clone(), &mut pending, invocation);
    let discovering = pending.is_none() && !options.budget.is_zero();
    let verdict = &mut report.verdict;
    if let Err(reason) = result {
        if let Some((units, selection)) = pending {
            let reported: HashSet<_> = verdict
                .passed_units
                .iter()
                .map(|unit| unit.unit.as_str())
                .chain(
                    [&verdict.failures, &verdict.not_started, &verdict.hourly, &verdict.skipped]
                        .into_iter()
                        .flatten()
                        .map(|unit| unit.unit.as_str()),
                )
                .collect();
            let unreported = selection
                .gate
                .into_iter()
                .chain(selection.hourly.into_iter().map(|(i, _)| i))
                .map(|i| &units.units[i])
                .filter(|u| !reported.contains(u.id.as_str()))
                .map(|u| finding(u, format!("gate stopped before recording this unit: {reason}")))
                .collect::<Vec<_>>();
            verdict.not_started.extend(unreported);
        }
        let command = format!("scripts/gate --base {}", options.base);
        verdict.failures.push(Finding { unit: "discovery".into(), command, reason, append: None });
    }
    #[cfg(debug_assertions)]
    {
        verdict.work_counts = work.counts();
    }
    verdict.wall_ms = start.elapsed().as_millis() as u64;
    for f in &mut verdict.failures {
        let kinds =
            "budget-exceeded: unit-budget-exceeded: unit-failed: check-failed: interrupted:";
        if f.reason.starts_with(crate::process::MACHINE_LIMIT) {
            f.unit = "machine".into();
        } else if (discovering && f.unit == "discovery" || f.unit == "revision:discovery")
            && f.reason.starts_with("budget-exceeded:")
        {
            let seconds = discovery_allowance(options.budget).as_secs_f64();
            f.reason = format!("budget-exceeded: discovery ran out of time after {seconds} s; retry when the machine is less busy");
        } else if !f.reason.starts_with(crate::TABLE_SCHEMA)
            && !kinds.split_whitespace().any(|kind| f.reason.starts_with(kind))
        {
            f.reason = format!("check-failed: {}", f.reason);
        }
    }
    let admitted =
        matches!(invocation, Invocation::Integration { admission: true, refused: None, .. })
            && verdict.checks.as_ref().is_some_and(|checks| checks.unchecked.is_empty());
    verdict.passed = verdict.failures.is_empty() && (verdict.not_run.is_none() || admitted);
    report
}

fn run(
    options: &GateOptions,
    execute: &mut impl FnMut(
        &Path,
        &str,
        Duration,
        Option<&crate::process::BlockingEnvironment>,
    ) -> Result<Output, String>,
    report: &mut GateReport,
    work: std::rc::Rc<crate::work::Work>,
    pending: &mut Option<(Units, Selection)>,
    invocation: Invocation<'_>,
) -> Result<(), String> {
    let verdict = &mut report.verdict;
    if options.budget.is_zero() {
        return Err("budget-exceeded: set a positive run allowance".into());
    }
    let allowance = discovery_allowance(options.budget);
    let discovery = Instant::now();
    #[cfg(test)]
    let discovery = discovery - work.discovery_elapsed.min(allowance);
    let deadline = discovery + allowance;
    let lock_deadline = discovery + Duration::from_secs(30);
    let root = options.root.canonicalize().map_err(|e| e.to_string())?;
    let lock = crate::units::read(&root, "Cargo.lock")?;
    let discover = Units::load_blocking;
    #[cfg(test)]
    let discover = if matches!(invocation, Invocation::Fixture) || work.fixture_unit_commands {
        Units::load
    } else {
        discover
    };
    let units = discover(&root, Some(deadline));
    let after_lock = crate::units::read(&root, "Cargo.lock")?;
    work.add(|c| {
        c.file_content_reads += u64::from(lock.is_some()) + u64::from(after_lock.is_some())
    });
    if lock != after_lock {
        return Err("Cargo metadata changed Cargo.lock; regenerate and commit the lockfile before running the gate".into());
    }
    let discovered = discovery.elapsed().as_secs_f64();
    let (snapshot, before) = verdict.timed("tree_id", || {
        let mut snapshot = Snapshot::new(&root, Some(deadline), lock_deadline, work.clone())?;
        if let Ok(units) = &units {
            snapshot.extra = units
                .units
                .iter()
                .filter(|u| u.gate())
                .flat_map(|u| {
                    units.receipt_paths(u).map(String::as_str).chain(
                        units
                            .selection_packages(u)
                            .filter_map(|p| units.packages.get(p))
                            .map(|p| p.directory.as_str()),
                    )
                })
                .filter(|p| !p.is_empty() && *p != ".")
                .map(str::to_string)
                .collect();
        }
        snapshot.read(&root, Some(deadline)).map(|trees| (snapshot, trees))
    })?;
    let start = Instant::now();
    verdict.tree = Some(before.working.clone());
    work.add(|c| c.git_subprocesses += 2);
    let base = format!("{}^{{commit}}", options.base);
    let base = git(&root, &["rev-parse", "--verify", &base], Some(deadline))
        .map_err(|e| format!("{e}; pass an existing --base revision"))?;
    let diff = git(
        &root,
        &["diff-tree", "-r", "-z", "--name-only", "--no-renames", &base, &before.working],
        Some(deadline),
    )?;
    let changed: Vec<_> = diff.split('\0').filter(|p| !p.is_empty()).map(str::to_string).collect();
    verdict.overhead_seconds.insert("discovery".into(), discovered + start.elapsed().as_secs_f64());
    if let Ok(units) = &units {
        verdict.overhead_seconds.insert("cargo_metadata".into(), units.metadata_seconds);
    }
    let range = format!("{}..HEAD", options.base);
    let (landing, admission) = match invocation {
        Invocation::Integration { refused, admission, .. } => (Some(refused), admission),
        _ => (None, false),
    };
    let (checks, failures) = verdict.timed("revision_checks", || {
        checks::for_gate(
            &root,
            &range,
            (&base, &before.working),
            &changed,
            &options.deny,
            &options.cache,
            units.as_ref().ok(),
            landing.map(|refused| !admission && refused.is_none() && units.is_ok()),
            Some(deadline),
            work.clone(),
        )
    });
    if admission {
        verdict.not_run = Some("admission only".into());
    } else if let Some(refused) = landing {
        let mut reasons = refused.into_iter().collect::<Vec<_>>();
        if !failures.is_empty() {
            reasons.push("integrated revision checks refused");
        }
        if checks.as_ref().is_some_and(|report| !report.unchecked.is_empty()) {
            reasons.push("privacy categories were unchecked");
        }
        if units.is_err() {
            reasons.push("unit discovery refused");
        }
        if !reasons.is_empty() {
            verdict.not_run = Some(reasons.join("; "));
        }
    }
    verdict.changed = changed;
    verdict.checks = checks;
    verdict.failures.extend(failures);
    if verdict.failures.iter().any(|f| f.reason.starts_with("interrupted")) {
        return Err("interrupted: completed receipts remain; retry scripts/gate".into());
    }
    let units = units?;
    let verify = |verdict| unchanged(&snapshot, &root, &before, "scripts/gate", verdict, allowance);
    if verdict.not_run.is_some() {
        if let Invocation::Integration { revision, admission: true, .. } = invocation {
            if verify(verdict)? {
                if let Ok(Some(qualified)) =
                    read_json::<Qualification>(&qualification_path(&options.cache, revision))
                {
                    if qualified.base == base && qualified.tree == before.working {
                        verdict.budget_misses = qualified.processor_misses;
                        if verdict.budget_misses.iter().filter(|m| m.confirmation.is_some()).count()
                            > 3
                        {
                            report.diagnostics.push(PROCESSOR_LOAD.into());
                        }
                    }
                }
            }
            report.index = before.indexed;
        }
        return Ok(());
    }
    if let Some(id) = options.remeasure.as_ref().filter(|id| id.contains("units.toml#unit[")) {
        return Err(format!("{id}: use the stem of the unit file instead of its old position"));
    }
    let owners =
        crate::units::read(&root, "owners.toml")?.map(|text| Owners::parse(&text)).transpose()?;
    let prose = |path: &str| {
        let row = owners.as_ref().map(|o| o.row(path));
        path.ends_with(".md") || row.is_some_and(|r| r.is_ok_and(|r| r.prose))
    };
    let (mut inputs, controls) = verdict.timed("receipt_inputs", || {
        let inputs = crate::receipt::Inputs::load_with(
            &root,
            (&before.receipt, &before.indexed),
            &before.ignored,
            &before.ignored_links,
            deadline,
            &base,
            &work,
        )?;
        let controls = inputs.changed_readers(&units);
        Ok::<_, String>((inputs, controls))
    })?;
    let selection = units.select(
        &verdict.changed.iter().cloned().collect(),
        prose,
        options.all,
        Some(&controls),
    );
    let (units, selection) = &*pending.insert((units, selection));
    let budget = options.budget;
    verdict.widened = selection.widened.clone();
    for (index, reason) in &selection.hourly {
        let unit = &units.units[*index];
        match unit.missing_requirements(|step| shell(&root, step, deadline))? {
            Some(reason) => verdict.skipped.push(finding(unit, reason)),
            None => verdict.hourly.push(finding(unit, reason.clone())),
        }
    }
    let mut selected: Vec<&Unit> = selection.gate.iter().map(|&i| &units.units[i]).collect();
    let receipts = options.cache.join("receipts");
    fs::create_dir_all(&receipts).map_err(|e| {
        format!(
            "cannot create the receipt directory {}: {e}; make the gate cache writable",
            receipts.display()
        )
    })?;
    selected.sort_by_key(|u| (u.price(), &u.id));
    let (tools, tool_digests) =
        verdict.timed("tools", || tools(&root, Some(deadline), units.environment.as_ref()))?;
    let configuration = tool_digests["cargo-config"].clone();
    let prior: Option<Qualification> = if let Invocation::Integration { revision, .. } = invocation
    {
        read_json(&qualification_path(&options.cache, revision)).unwrap_or_else(|_| {
            report.diagnostics.push("qualification-provenance-read: cannot read qualification inputs; remove the cache entry and qualify again".into());
            None
        })
    } else {
        None
    };
    let changed_tools =
        prior.as_ref().map_or_else(Vec::new, |q| changed_tools(&q.tools, &tool_digests));
    let retained: BTreeMap<_, _> = prior
        .iter()
        .filter(|q| q.base == base && q.tree == before.working)
        .flat_map(|q| {
            q.processor_misses
                .iter()
                .filter_map(|miss| q.keys.get(&miss.unit).map(|key| (&miss.unit, (key, miss))))
        })
        .collect();
    let mut retained_count = 0;
    let mut outcomes = BTreeMap::<String, Result<(), (String, String)>>::new();
    let mut stopped: Option<String> = None;
    let mut changed = false;
    let mut history = None;
    let mut initial = selected.into_iter().map(|unit| (unit, None));
    let mut confirmations = VecDeque::new();
    let mut awaiting = BTreeMap::<String, usize>::new();
    while let Some((unit, confirmation)) = initial.next().or_else(|| confirmations.pop_front()) {
        if changed || stopped.is_some() || verdict.cost.test_seconds >= budget.as_secs_f64() {
            let reason =
                stopped.as_deref().unwrap_or("the tree changed or the budget ran out first");
            verdict.not_started.push(finding(unit, reason.into()));
            continue;
        }
        let command = text(unit);
        let key = match inputs.key(units, unit, &command, &tools, &prose) {
            Ok(key) => key,
            Err(reason) => {
                verdict.failures.push(finding(unit, reason));
                continue;
            }
        };
        let receipt_path = receipts.join(format!("{}.json", key.hash));
        if confirmation.is_none() {
            if let Some(receipt) = read_json::<Receipt>(&receipt_path)?.filter(|receipt| {
                (receipt.completed_tests
                    || !crate::hourly::artifacts::needs_test_evidence(&unit.check))
                    && !options.remeasure.as_ref().is_some_and(|r| {
                        r == "all"
                            || unit.id == *r
                            || units.command_packages(unit).contains(r.as_str())
                    })
            }) {
                if receipt.key != key.hash {
                    return Err(format!(
                        "{receipt_path:?}: receipt does not match its key; remove it"
                    ));
                }
                if let Some((qualified, miss)) = retained.get(&unit.id) {
                    if **qualified == key {
                        verdict.budget_misses.push((*miss).clone());
                        retained_count += usize::from(miss.confirmation.is_some());
                    }
                }
                pass(verdict, unit, true, key);
                continue;
            }
        }
        if let Some(outcome) = outcomes.get(&command) {
            match outcome {
                Ok(()) => record_pass(verdict, unit, &receipt_path, key, true),
                Err((command, reason)) => verdict
                    .failures
                    .push(Finding { command: command.clone(), ..finding(unit, reason.clone()) }),
            }
            continue;
        }
        if let Some(&miss) = awaiting.get(&command).filter(|_| confirmation.is_none()) {
            confirmations.push_back((unit, Some(miss)));
            continue;
        }
        if verdict.cost.units_run == 0 {
            if let Err(reason) = verdict.timed("build_directory", || {
                deps_files(&units.build, options.build_files, lock_deadline)
            }) {
                verdict.skipped.push(Finding {
                    unit: "build-directory".into(),
                    append: None,
                    command: "scripts/gate".into(),
                    reason,
                });
            }
        }
        if confirmation.is_none() && matches!(invocation, Invocation::Integration { .. }) {
            let mut rerun = crate::receipt::rerun(prior.as_ref(), unit, &key, &changed_tools);
            if let Some(prior) = prior.as_ref().filter(|q| {
                q.base != base
                    && q.tree != before.working
                    && key.inputs_changed(rerun.qualified.as_ref())
            }) {
                if history.is_none() {
                    let compared = (prior, base.as_str(), before.working.as_str());
                    let diagnostics = &mut report.diagnostics;
                    let loaded = History::load(&root, compared, &mut inputs, &work, diagnostics);
                    history = Some(match loaded {
                        Ok(history) => history,
                        Err(error) if error.starts_with("interrupted:") => return Err(error),
                        Err(error) => {
                            let diagnostic = if error.starts_with("budget-exceeded:") {
                                "qualification-history-timeout: main history took over one second"
                            } else {
                                "qualification-history-unavailable: cannot read main history or its objects"
                            };
                            diagnostics.push(diagnostic.into());
                            History::default()
                        }
                    });
                }
                rerun.causes =
                    history.as_ref().unwrap().causes(&inputs, units, unit, &prose, &work);
            }
            report.reruns.push(rerun);
        }
        let (build_before, test_before) = (verdict.cost.build_seconds, verdict.cost.test_seconds);
        let (mut unit_ms, mut unit_wall_ms) = (0, 0);
        let (mut prerequisite_steps_ms, mut estimated_waiting_ms) = (0, 0);
        let mut step = unit.check.clone();
        let mut build_stop = None;
        // receipt compatibility: command limits
        let mut ran_step = false;
        let mut phase = "test";
        let output = crate::measure::reading(&units.targets, unit, |command, building, last| {
            step = command.into();
            phase = if building { "build" } else { "test" };
            let (limit, charged) = if building {
                (options.build_budget, &mut verdict.cost.build_seconds)
            } else {
                (budget, &mut verdict.cost.test_seconds)
            };
            let remaining = limit.saturating_sub(Duration::from_secs_f64(*charged));
            if remaining.is_zero() {
                if building {
                    build_stop = Some("before starting the build of");
                    return Ok(Output { timed_out: true, ..Output::default() });
                }
                return Err("budget-exceeded: no time to start a command".into());
            }
            let allowance = if building {
                remaining
            } else {
                remaining.min(Duration::from_millis(120000_u64.saturating_sub(unit_wall_ms)))
            };
            let mut output = crate::process::command_output(execute(
                &root,
                command,
                allowance,
                units.environment.as_ref(),
            ))?;
            ran_step = true;
            *charged += output.elapsed_ms as f64 / 1000.0;
            estimated_waiting_ms += output.elapsed_ms.saturating_sub(output.cpu_ms);
            if building {
                if !last {
                    prerequisite_steps_ms += output.elapsed_ms;
                }
                output.timed_out |=
                    output.success && Duration::from_millis(output.elapsed_ms) > allowance;
                if output.timed_out {
                    build_stop = Some("while building");
                }
            } else {
                unit_ms += output.cpu_ms;
                unit_wall_ms += output.elapsed_ms;
                output.timed_out |= verdict.cost.test_seconds >= budget.as_secs_f64();
            }
            output.success &= !unit.hard_over(0, unit_wall_ms) && !output.timed_out;
            Ok(output)
        });
        // end receipt compatibility: command limits
        verdict.build_budget_exceeded |= build_stop.is_some();
        let build_seconds = verdict.cost.build_seconds - build_before;
        let test_seconds = verdict.cost.test_seconds - test_before;
        let machine_stop =
            output.as_ref().is_err_and(|reason| reason.starts_with(crate::process::MACHINE_LIMIT));
        if ran_step || !machine_stop {
            verdict.cost.units_run += 1;
            verdict.unit_times.push(UnitTime {
                unit: unit.id.clone(),
                build_seconds,
                test_seconds,
                prerequisite_steps_ms,
                estimated_waiting_ms,
                measured_ms: unit_ms,
            });
        }
        let output = match output {
            Ok(output) => output,
            Err(reason) if machine_stop => {
                let unstarted = if ran_step {
                    format!("{phase} step unstarted: {reason}")
                } else {
                    reason.clone()
                };
                verdict.not_started.push(Finding { command: step, ..finding(unit, unstarted) });
                return Err(reason);
            }
            Err(reason) => {
                verdict
                    .failures
                    .push(Finding { command: step.clone(), ..finding(unit, reason.clone()) });
                stopped = Some(reason);
                continue;
            }
        };
        // receipt compatibility: processor confirmation
        let judge_processor = !cfg!(target_os = "linux");
        #[cfg(test)]
        let judge_processor = judge_processor
            || work.fixture_processor_bounds
            || matches!(invocation, Invocation::Fixture);
        let over = judge_processor && unit.hard_over(unit_ms, 0);
        #[cfg(test)]
        let over = over || (work.seed_extra_confirmations && confirmation.is_none());
        let over_wall = unit.hard_over(0, unit_wall_ms);
        let budget_ms = unit.budget_ms.unwrap();
        let files = if confirmation.is_some() || over || over_wall || unit_ms > budget_ms {
            deps_files(&units.build, usize::MAX, deadline)?
        } else {
            0
        };
        let mut failure = if over_wall {
            Some(format!("unit-budget-exceeded: observed {unit_ms} ms processor, {unit_wall_ms} ms wall, beside {files} files in the fullest dependency directory; hard bound is over 120000 ms wall; reduce this unit"))
        } else if output.timed_out {
            let reason = if let Some(activity) = build_stop {
                let allowance = options.build_budget.as_millis();
                let elapsed = (verdict.cost.build_seconds * 1000.0).round() as u64;
                format!("budget-exceeded: shared build budget of {allowance} ms exhausted after {elapsed} ms of build time {activity} {}; test result unavailable; increase --build-budget-ms or reduce this build", unit.id)
            } else {
                format!("budget-exceeded: the command exhausted its budget after {unit_ms} ms processor and {unit_wall_ms} ms wall; reduce this step or declare an hourly suite with a blocking subset")
            };
            Some(reason)
        } else if !output.success {
            Some("unit-failed: command exited nonzero:".into())
        } else {
            None
        };
        let mut defer = None;
        if let Some(index) = confirmation {
            let miss = &mut verdict.budget_misses[index];
            let status = if failure.is_some() {
                "the confirmation failed"
            } else if over {
                "both readings exceed the hard processor bound"
            } else {
                "the confirmation is within the hard processor bound"
            };
            let reason = format!(
                "first reading: {} ms processor beside {} files; confirmation: {unit_ms} ms processor beside {files} files; {status}",
                miss.observed_ms, miss.deps_files
            );
            if let Some(failure) = failure.as_mut() {
                failure.push('\n');
                failure.push_str(&reason);
            } else if over {
                failure = Some(format!("unit-budget-exceeded: {reason}; hard bound is ten times measured and over 5000 ms processor; reduce this unit"));
            }
            miss.confirmation =
                Some(ProcessorConfirmation { observed_ms: unit_ms, deps_files: files, reason });
        } else if unit_ms > budget_ms || unit_ms > unit.price().saturating_mul(3) || over {
            if over && failure.is_none() {
                defer = Some(verdict.budget_misses.len());
            }
            verdict.budget_misses.push(BudgetMiss {
                unit: unit.id.clone(),
                observed_ms: unit_ms,
                measured_ms: unit.measured_ms.unwrap_or(budget_ms),
                budget_ms,
                deps_files: files,
                confirmation: None,
            });
        }
        // end receipt compatibility: processor confirmation
        let failure = failure.map(|mut reason| {
            if unit_wall_ms > 120000 || (output.timed_out && build_stop.is_none()) {
                reason.push_str(
                    "\nThe processor figure excludes children still running at the wall bound.",
                );
            }
            let log = tail(&output.log, 12000);
            if log.is_empty() {
                reason
            } else {
                format!("{reason}\n{log}")
            }
        });
        if let Some(reason) = &failure {
            outcomes.insert(command.clone(), Err((step.clone(), reason.clone())));
            verdict
                .failures
                .push(Finding { command: step.clone(), ..finding(unit, reason.clone()) });
        }
        if output.timed_out || verdict.cost.test_seconds >= budget.as_secs_f64() {
            stopped = failure.clone();
        }
        // Verification must finish even after a timeout, to retain earlier true passes.
        // receipt compatibility: receipt admission
        changed = !unchanged(&snapshot, &root, &before, &unit.check, verdict, allowance)?;
        if !changed && component(&crate::process::cargo_configuration(&root)?) != configuration {
            changed = true;
            let reason =
                "the Cargo configuration outside the tree changed; keep it stable during the gate";
            verdict.failures.push(Finding {
                unit: "tree-changed".into(),
                append: None,
                command: unit.check.clone(),
                reason: reason.into(),
            });
        }
        if changed {
            continue;
        }
        if let Some(miss) = defer {
            awaiting.insert(command, miss);
            confirmations.push_back((unit, Some(miss)));
            if awaiting.len() == 4 {
                report.diagnostics.push(PROCESSOR_LOAD.into());
            }
        } else if failure.is_none() {
            outcomes.insert(command, Ok(()));
            record_pass(verdict, unit, &receipt_path, key, false);
        }
        // end receipt compatibility: receipt admission
    }
    if retained_count > 3 && awaiting.len() <= 3 {
        report.diagnostics.push(PROCESSOR_LOAD.into());
    }
    if !changed {
        changed = !verify(verdict)?;
    }
    report.index = before.indexed;
    if matches!(invocation, Invocation::Qualification)
        && !changed
        && stopped.is_none()
        && before.working == report.index
        && (verdict.failures.is_empty()
            || verdict.budget_misses.iter().any(|miss| miss.confirmation.is_some()))
    {
        let saved = remember_qualification(options, base, before.working, tool_digests, verdict);
        report.diagnostics.extend(saved.err().map(|reason| {
            if reason.starts_with("budget-exceeded:") {
                return format!("qualification-provenance-timeout: HEAD read exceeded its {} s allowance; qualify again", allowance.as_secs_f64());
            }
            "qualification-provenance-save: cannot save qualification inputs; make the gate cache writable and qualify again".into()
        }));
    }
    Ok(())
}

fn unchanged(
    snapshot: &Snapshot,
    root: &Path,
    before: &SnapshotTrees,
    command: &str,
    verdict: &mut Verdict,
    allowance: Duration,
) -> Result<bool, String> {
    let deadline = Some(Instant::now() + allowance);
    let after = verdict.timed("verification", || snapshot.read(root, deadline))?;
    if after == *before {
        return Ok(true);
    }
    let files = BTreeSet::from([
        (&before.working, &after.working),
        (&before.indexed, &after.indexed),
        (&before.receipt, &after.receipt),
    ])
    .into_iter()
    .filter(|(old, new)| old != new)
    .flat_map(|(old, new)| {
        tree_difference(root, old, new, deadline).lines().map(str::to_string).collect::<Vec<_>>()
    })
    .chain(
        before
            .ignored_links
            .keys()
            .chain(after.ignored_links.keys())
            .filter(|p| before.ignored_links.get(*p) != after.ignored_links.get(*p))
            .cloned(),
    )
    .collect::<BTreeSet<_>>()
    .into_iter()
    .collect::<Vec<_>>()
    .join("\n");
    verdict.failures.push(Finding {
        unit: "tree-changed".into(),
        append: None,
        command: command.into(),
        reason: format!(
            "the tree, index or declared inputs changed; keep them stable during the gate: {files}"
        ),
    });
    Ok(false)
}

/// Entries of the fullest `<build>/<profile>/deps`. Each past `limit` is removed first, under
/// Cargo's build lock; the next preparation rebuilds what the selected units link.
const LOCK: &str = ".cargo-build-lock";
pub(crate) fn deps_files(build: &Path, limit: usize, deadline: Instant) -> Result<usize, String> {
    deps_files_with(build, limit, deadline, |_| {})
}

pub(crate) fn deps_files_with(
    build: &Path,
    limit: usize,
    deadline: Instant,
    mut before_lock: impl FnMut(&Path),
) -> Result<usize, String> {
    let count_entries = |deps: &Path| {
        std::fs::read_dir(deps).map_or(0, |d| d.take(limit.saturating_add(1)).count())
    };
    let mut fullest = 0;
    for profile in std::fs::read_dir(build).into_iter().flatten().flatten().map(|p| p.path()) {
        if profile.file_name().is_some_and(|name| name == crate::hourly::STORAGE_NAME) {
            continue;
        }
        let deps = profile.join("deps");
        let mut count = count_entries(&deps);
        if count > limit {
            before_lock(&profile);
            let name = profile.file_name().unwrap().to_string_lossy();
            let refusal = |reason| {
                format!("prune-refused: {name}/{LOCK}: {reason}; retry when Cargo is idle")
            };
            let lock = open_lock(&profile.join(LOCK)).map_err(|e| refusal(e.to_string()))?;
            lock_until(&lock, deadline).map_err(|e| refusal(e.to_string()))?;
            count = count_entries(&deps);
            if count > limit {
                match fs::remove_dir_all(&deps) {
                    Ok(()) => count = 0,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => count = 0,
                    Err(e) => return Err(refusal(format!("cannot remove {name}/deps: {e}"))),
                }
            }
        }
        fullest = fullest.max(count);
    }
    Ok(fullest)
}

fn open_lock(path: &Path) -> std::io::Result<fs::File> {
    fs::File::options().append(true).create(true).open(path)
}

fn lock_until(file: &fs::File, deadline: Instant) -> std::io::Result<()> {
    while let Err(error) = file.try_lock() {
        if let fs::TryLockError::Error(error) = error {
            return Err(error);
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        std::thread::sleep(remaining.min(Duration::from_millis(20)));
        if Instant::now() >= deadline {
            use std::io::{Error, ErrorKind};
            return Err(Error::new(ErrorKind::TimedOut, "lock is busy at the discovery deadline"));
        }
    }
    Ok(())
}

/// Cargo preparation preserves each command and omits test harness arguments.
pub(crate) fn build_command(check: &str) -> Option<String> {
    if check.contains(" && ") {
        return check
            .split(" && ")
            .map(build_command)
            .collect::<Option<Vec<_>>>()
            .map(|v| v.join(" && "));
    }
    if !check.bytes().all(|b| b.is_ascii_alphanumeric() || b" \t_-./:=,+".contains(&b)) {
        return None;
    }
    let words: Vec<_> = check.split_whitespace().collect();
    match words.get(..2) {
        Some(["cargo", "build"]) => return Some(check.into()),
        Some(["cargo", "test"]) => {}
        _ => return None,
    }
    let separator = regex::Regex::new(r"\s+--(?:\s|$)").unwrap();
    let cargo = separator.find(check).map_or(check, |m| &check[..m.start()]);
    let words: Vec<_> = cargo.split_whitespace().filter(|w| *w != "--doc").collect();
    if words.iter().any(|w| matches!(*w, "--no-run" | "--help" | "-h" | "--list")) {
        return None;
    }
    // A documentation row prepares the library and dev-dependencies its examples link.
    Some(words.join(" ") + " --no-run")
}

pub(crate) fn prepare_part_only_builds(part: &str) -> bool {
    let Some(words) = shlex::split(part) else { return false };
    // A word of shell control joins another command, whose flags are not Cargo's.
    if words.iter().any(|word| matches!(word.as_str(), "||" | "|" | ";" | "&")) {
        return false;
    }
    let mut words = words.iter().map(String::as_str);
    let command = match words.next() {
        Some("env") => {
            words.find(|word| word.split_once('=').is_none_or(|(name, _)| name.is_empty()))
        }
        command => command,
    };
    match (command, words.next()) {
        (Some("cargo"), Some("build")) => true,
        (Some("cargo"), Some("test")) => {
            words.take_while(|word| *word != "--").any(|word| word == "--no-run")
        }
        _ => false,
    }
}

pub(crate) fn text(unit: &Unit) -> String {
    match &unit.prepare {
        Some(prepare) => format!("prepare: {prepare}\ncheck: {}", unit.check),
        None => unit.check.clone(),
    }
}

fn finding(unit: &Unit, reason: String) -> Finding {
    Finding { unit: unit.id.clone(), command: unit.check.clone(), reason, append: None }
}

fn pass(verdict: &mut Verdict, unit: &Unit, reused: bool, key: Key) {
    verdict.cost.units_reused += usize::from(reused);
    verdict.passed_units.push(Pass { unit: unit.id.clone(), reused, key });
}

fn record_pass(verdict: &mut Verdict, unit: &Unit, path: &Path, key: Key, reused: bool) {
    let receipt = Receipt {
        key: key.hash.clone(),
        completed_tests: crate::hourly::artifacts::needs_test_evidence(&unit.check),
    };
    match write_json(path, &receipt) {
        Ok(()) => pass(verdict, unit, reused, key),
        Err(error) => verdict.failures.push(finding(unit, format!("check-failed: cannot write receipt: {error}; make the gate cache writable and retry"))),
    }
}

pub(crate) fn tree_difference(
    root: &Path,
    old: &str,
    new: &str,
    deadline: Option<Instant>,
) -> String {
    git(root, &["diff-tree", "-r", "--name-only", "--no-renames", old, new], deadline)
        .unwrap_or_else(|error| format!("paths unavailable: {error}"))
}

fn git(root: &Path, args: &[&str], deadline: Option<Instant>) -> Result<String, String> {
    let args: Vec<&str> = ["git"].iter().chain(args).copied().collect();
    Ok(capture(root, &args, &[], deadline)?.trim().to_string())
}

fn private_index(
    directory: &Path,
    deadline: Instant,
) -> std::io::Result<(tempfile::TempDir, fs::File)> {
    fs::create_dir_all(directory)?;
    let sweep = open_lock(&directory.join("sweep"))?;
    lock_until(&sweep, deadline)?;
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        if !entry.file_name().as_encoded_bytes().starts_with(b"run-")
            || !entry.file_type()?.is_dir()
        {
            continue;
        }
        let path = entry.path();
        let live = match fs::File::options().append(true).open(path.join("live")) {
            Ok(file) => Some(file),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(e),
        };
        // The sweep lock covers creation. A directory without a live file never finished starting.
        if let Some(file) = &live {
            match file.try_lock() {
                Ok(()) => {}
                Err(fs::TryLockError::WouldBlock) => continue,
                Err(fs::TryLockError::Error(e)) => return Err(e),
            }
        }
        if let Err(e) = fs::remove_dir_all(path) {
            if e.kind() != std::io::ErrorKind::NotFound {
                return Err(e);
            }
        }
    }
    let temporary = tempfile::Builder::new().prefix("run-").tempdir_in(directory)?;
    let live = open_lock(&temporary.path().join("live"))?;
    live.try_lock().map_err(std::io::Error::from)?;
    Ok((temporary, live))
}

/// A private index keeps Git's full stat validation between verification reads.
/// Trust ctime and every stat field even if repository configuration weakens them.
/// Untracked unignored files and tracked ignored files retain their input meaning.
pub(crate) struct Snapshot {
    temporary: tempfile::TempDir,
    _live: fs::File,
    source_index: PathBuf,
    extra: BTreeSet<String>,
    pub(crate) work: std::rc::Rc<crate::work::Work>,
}

#[derive(PartialEq, Eq)]
struct SnapshotTrees {
    working: String,
    indexed: String,
    receipt: String,
    ignored: BTreeSet<String>,
    ignored_links: crate::tree::LinkTargets,
}

impl Snapshot {
    pub(crate) fn new(
        root: &Path,
        deadline: Option<Instant>,
        lock_deadline: Instant,
        work: std::rc::Rc<crate::work::Work>,
    ) -> Result<Self, String> {
        let paths = work.capture(
            root,
            &["git", "rev-parse", "--git-path", "index", "--git-path", "exact3-indexes"],
            &[],
            deadline,
        )?;
        let (index, directory) = paths
            .trim_end()
            .split_once('\n')
            .ok_or("Git did not report the private index directory")?;
        let directory = root.join(directory);
        let (temporary, _live) = private_index(&directory, lock_deadline)
            .map_err(|e| format!("private index directory {}: {e}", directory.display()))?;
        Ok(Self { temporary, _live, source_index: root.join(index), work, extra: BTreeSet::new() })
    }

    fn index_git(
        &self,
        root: &Path,
        index: &Path,
        args: &[&str],
        deadline: Option<Instant>,
    ) -> Result<String, String> {
        let command: Vec<_> = ["git", "-c", "core.splitIndex=false"]
            .into_iter()
            .chain(args.iter().copied())
            .collect();
        self.work.capture(root, &command, &[("GIT_INDEX_FILE", index)], deadline)
    }

    fn read(&self, root: &Path, deadline: Option<Instant>) -> Result<SnapshotTrees, String> {
        let sparse = ["git", "config", "--bool", "--default=false", "--get", "core.sparseCheckout"];
        if self.work.capture(root, &sparse, &[], deadline)?.trim() == "true" {
            return Err("sparse checkout hides inputs; run git sparse-checkout disable".into());
        }
        let staged = self.temporary.path().join("staged");
        match fs::File::open(&self.source_index) {
            Ok(mut source) => {
                let mut copy = fs::File::create(&staged).map_err(|e| e.to_string())?;
                std::io::copy(&mut source, &mut copy).map_err(|e| e.to_string())?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.index_git(root, &staged, &["read-tree", "--empty"], deadline)?;
            }
            Err(e) => return Err(e.to_string()),
        }
        let flags = self.index_git(root, &staged, &["ls-files", "-v", "-z"], deadline)?;
        let hidden: Vec<_> = flags
            .split('\0')
            .filter(|p| p.as_bytes().first().is_some_and(|b| b.is_ascii_lowercase() || *b == b'S'))
            .map(|p| {
                let path = &p[2..];
                format!(
                    "{path}: git update-index --no-assume-unchanged --no-skip-worktree -- {path:?}"
                )
            })
            .collect();
        if !hidden.is_empty() {
            return Err(format!("index flags hide inputs; clear them: {}", hidden.join("; ")));
        }
        let indexed = self
            .index_git(root, &staged, &["write-tree"], deadline)
            .map(|s| s.trim().to_string())
            .map_err(|e| {
                if e.starts_with(crate::process::MACHINE_LIMIT) {
                    e
                } else {
                    format!("{e}; resolve the unmerged index and git add the resolved paths")
                }
            })?;
        let index = self.temporary.path().join("index");
        if !index.exists() {
            // The initial working scan and staged identity read the same index bytes.
            fs::copy(&staged, &index).map_err(|e| e.to_string())?;
        }
        let mut ignored = BTreeSet::new();
        if !self.extra.is_empty() {
            let mut args = vec![
                "--literal-pathspecs",
                "ls-files",
                "--others",
                "--ignored",
                "--exclude-standard",
                "-z",
                "--",
            ];
            args.extend(self.extra.iter().map(String::as_str));
            // The ordinary index supplies ignore status even after the receipt index caches these files.
            ignored.extend(
                self.index_git(root, &staged, &args, deadline)?
                    .split_terminator('\0')
                    .map(str::to_string),
            );
        }
        // Git builds may ignore subsecond stat fields. Compare them ourselves before
        // trusting any cached object id, including when mtime was restored by a writer.
        let listing = self.index_git(root, &index, &["ls-files", "--debug", "-z"], deadline)?;
        let dirty = crate::tree::stat_changes(root, &listing, ignored.clone())?;
        if !dirty.is_empty() {
            let mut args = vec!["update-index", "--force-remove", "--"];
            args.extend(dirty.iter().map(String::as_str));
            self.index_git(root, &index, &args, deadline)?;
            let names: String = dirty
                .iter()
                .filter(|p| root.join(p).symlink_metadata().is_ok())
                .map(|p| format!("{p}\0"))
                .collect();
            if !names.is_empty() {
                let list = self.temporary.path().join("dirty");
                std::fs::write(&list, names).map_err(|e| e.to_string())?;
                self.index_git(
                    root,
                    &index,
                    &[
                        "-c",
                        "core.filemode=true",
                        "--literal-pathspecs",
                        "add",
                        "-f",
                        "--pathspec-from-file",
                        list.to_str().ok_or("non UTF-8 temporary path")?,
                        "--pathspec-file-nul",
                    ],
                    deadline,
                )?;
            }
            self.hash_counts(root, dirty.iter().map(String::as_str));
        }
        let others = self.index_git(
            root,
            &index,
            &["ls-files", "--others", "--exclude-standard", "-z"],
            deadline,
        )?;
        self.hash_counts(root, others.split_terminator('\0'));
        self.index_git(
            root,
            &index,
            &[
                "-c",
                "core.filemode=true",
                "-c",
                "core.fsmonitor=false",
                "-c",
                "core.ignorestat=false",
                "add",
                "-A",
                "--",
                ".",
            ],
            deadline,
        )?;
        let receipt = self.index_git(root, &index, &["write-tree"], deadline)?.trim().to_string();
        let working = if ignored.is_empty() {
            receipt.clone()
        } else {
            fs::copy(&index, &staged).map_err(|e| e.to_string())?;
            let mut args = vec!["update-index", "--force-remove", "--"];
            args.extend(ignored.iter().map(String::as_str));
            self.index_git(root, &staged, &args, deadline)?;
            self.index_git(root, &staged, &["write-tree"], deadline)?.trim().to_string()
        };
        // Use the receipt tree listing (shared via Work::listing cache) so every tracked,
        // unignored, and declared ignored symlink (120000) resolves its target without
        // adding extra git subprocesses on verification reads.
        let links: crate::tree::LinkTargets = self
            .work
            .listing(root, &receipt, deadline)?
            .split('\0')
            .filter(|e| e.starts_with("120000 "))
            .filter_map(|e| e.split_once('\t').map(|(_, name)| name))
            .map(|name| (name.to_string(), crate::tree::resolve_link(root, name)))
            .collect();
        Ok(SnapshotTrees { working, indexed, receipt, ignored, ignored_links: links })
    }
    fn hash_counts<'a>(&self, root: &Path, paths: impl IntoIterator<Item = &'a str>) {
        self.work.add(|c| {
            for name in paths {
                if let Ok(m) = root.join(name).symlink_metadata() {
                    c.file_content_reads += 1;
                    c.bytes_hashed += m.len();
                }
            }
        });
    }
}
pub(crate) fn tree_id(root: &Path, deadline: Option<Instant>) -> Result<(String, String), String> {
    let lock_deadline = Instant::now() + Duration::from_secs(30);
    let lock_deadline = deadline.map_or(lock_deadline, |end| end.min(lock_deadline));
    let trees = Snapshot::new(root, deadline, lock_deadline, std::rc::Rc::default())?
        .read(root, deadline)?;
    Ok((trees.working, trees.indexed))
}

fn tools(
    root: &Path,
    deadline: Option<Instant>,
    environment: Option<&crate::process::BlockingEnvironment>,
) -> Result<(String, ToolDigests), String> {
    let (os, arch) = (std::env::consts::OS, std::env::consts::ARCH);
    let mac = cfg!(target_os = "macos");
    let commands = [
        (&["rustc", "-V"][..], false),
        (&["bun", "--version"][..], true),
        (if mac { &["sw_vers", "-productVersion"][..] } else { &["uname", "-r"][..] }, false),
    ];
    let mut versions = vec![("os", os.into()), ("arch", arch.into())];
    for (args, optional) in
        commands.into_iter().chain(mac.then_some((&["xcodebuild", "-version"][..], true)))
    {
        let (name, retry) = (args[0], args.join(" "));
        let failure =
            |kind| format!("{kind}: {name} version probe failed; run {retry} to diagnose it");
        let version = match crate::process::capture_blocking(root, args, deadline, environment) {
            Ok(version) => version.trim().to_string(),
            Err(error) if error.starts_with(crate::process::MACHINE_LIMIT) => return Err(error),
            Err(error) if crate::process::stopped(&error) => {
                return Err(failure(error.split(':').next().unwrap()));
            }
            Err(_) if !optional => return Err(failure("check-failed")),
            Err(_) => "absent".into(),
        };
        versions.push((args[0], version));
    }
    versions.push(("cargo-config", crate::process::cargo_configuration(root)?));
    let raw =
        versions.iter().map(|(_, v): &(&str, String)| v.as_str()).collect::<Vec<_>>().join("\n");
    Ok((raw, versions.into_iter().map(|(name, v)| (name.into(), component(&v))).collect()))
}
