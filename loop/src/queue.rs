//! Squashed three-way integration under a single-writer lease (LLP 1172.025 B1, B5).
use crate::gate::{integrated_gate, BudgetMiss, Cost};
use crate::hourly::timings::RECORD_PATHS;
use crate::lease::Lease;
use crate::owners::Owners;
use crate::pieces::{replay_bounds, REPLAY_PATHS};
use crate::process::{capture, Interrupts};
use crate::tree::digest;
use crate::{write_json, Finding, GateOptions, GateReport};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

pub struct SubmitOptions {
    pub root: PathBuf,
    pub branch: String,
    pub message: String,
    pub owner: String,
    pub owner_override: Option<String>,
    pub cache: PathBuf,
    pub deny: Option<PathBuf>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct QueueVerdict {
    pub schema: u32,
    pub passed: bool,
    #[serde(default)]
    pub wall_ms: u64,
    #[serde(default)]
    pub phase_seconds: std::collections::BTreeMap<String, f64>,
    pub landed: Option<String>,
    pub qualification: Option<String>,
    pub failures: Vec<Finding>,
    pub authorized_rows: Vec<String>,
    pub budget_misses: Vec<BudgetMiss>,
    /// The gate on the integrated tree, its revision checks included.
    pub gate: Option<GateReport>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gate_not_run: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checks_not_run: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cleanup: Option<Cleanup>,
    pub cost: Cost,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Cleanup {
    pub worktree: PathBuf,
    pub reason: String,
}

pub fn submit(options: &SubmitOptions) -> QueueVerdict {
    run(options, Mode::Submit, integrated_gate)
}

pub fn check(options: &SubmitOptions, use_tip_message: bool) -> QueueVerdict {
    run(options, Mode::Check { use_tip_message, admission: false }, integrated_gate)
}

pub fn check_admission(options: &SubmitOptions, use_tip_message: bool) -> QueueVerdict {
    run(options, Mode::Check { use_tip_message, admission: true }, integrated_gate)
}

#[derive(Clone, Copy)]
enum Mode {
    Submit,
    Check { use_tip_message: bool, admission: bool },
}

impl Mode {
    fn admission(self) -> bool {
        matches!(self, Self::Check { admission: true, .. })
    }
}

#[cfg(test)]
fn submit_with(
    options: &SubmitOptions,
    mut run_gate: impl FnMut(&GateOptions, &str) -> GateReport,
) -> QueueVerdict {
    run(options, Mode::Submit, |options, submitted, _, _, _| run_gate(options, submitted))
}

fn run(
    options: &SubmitOptions,
    mode: Mode,
    mut run_gate: impl FnMut(&GateOptions, &str, bool, Option<&str>, bool) -> GateReport,
) -> QueueVerdict {
    let started = Instant::now();
    let mut verdict = QueueVerdict { schema: 1, ..QueueVerdict::default() };
    let mut refusals = Vec::new();
    if let Err(reason) = integrate(options, mode, &mut verdict, &mut refusals, &mut run_gate) {
        refusals.push(reason);
    }
    if verdict.gate.is_none() {
        verdict.gate_not_run = refusal_summary(&refusals);
    }
    let verb = if matches!(mode, Mode::Submit) { "submit" } else { "check" };
    let flag = if mode.admission() { " --admission" } else { "" };
    verdict.failures = refusals
        .into_iter()
        .map(|reason| Finding {
            unit: "queue".into(),
            append: None,
            command: format!(
                "scripts/queue {verb} {} --owner {} --message-file <message>{flag}",
                options.branch, options.owner
            ),
            reason: if refusal_kind(&reason).is_some() {
                reason
            } else {
                format!("check-failed: {reason}")
            },
        })
        .collect();
    verdict.wall_ms = started.elapsed().as_millis() as u64;
    verdict.passed = verdict.failures.is_empty();
    verdict
}

fn refusal_kind(reason: &str) -> Option<&str> {
    ["ownership", "merge-conflict", "message", "check-failed", "interrupted", "table-schema"]
        .into_iter()
        .find(|kind| reason.strip_prefix(kind).is_some_and(|rest| rest.starts_with(':')))
}

fn refusal_summary(refusals: &[String]) -> Option<String> {
    let kinds = refusals
        .iter()
        .map(|reason| refusal_kind(reason).unwrap_or("check-failed"))
        .collect::<std::collections::BTreeSet<_>>();
    (!kinds.is_empty()).then(|| {
        format!("queue admission refused ({})", kinds.into_iter().collect::<Vec<_>>().join(", "))
    })
}

fn git(root: &Path, args: &[&str]) -> Result<String, String> {
    let command: Vec<_> = std::iter::once("git").chain(args.iter().copied()).collect();
    capture(root, &command, &[], None).map(|s| s.trim_end().to_string())
}

fn integrate(
    options: &SubmitOptions,
    mode: Mode,
    verdict: &mut QueueVerdict,
    refusals: &mut Vec<String>,
    run_gate: &mut impl FnMut(&GateOptions, &str, bool, Option<&str>, bool) -> GateReport,
) -> Result<(), String> {
    let interrupts = Interrupts::new().map_err(|e| format!("monitor signals: {e}"))?;
    let start = Instant::now();
    let deny = options.deny.as_ref().map(std::path::absolute).transpose().map_err(|e| {
        format!("cannot resolve the privacy deny-list from the invoking directory: {e}")
    })?;
    if options.owner.trim().is_empty() {
        refusals.push("ownership: supply a nonempty --owner or use a lane/<owner> branch".into());
    }
    if options.owner_override.as_ref().is_some_and(|r| r.trim().is_empty()) {
        refusals.push("ownership: --owner-override needs a reason".into());
    }
    let dry = matches!(mode, Mode::Check { .. });
    let use_tip_message = matches!(mode, Mode::Check { use_tip_message: true, .. });
    if !use_tip_message {
        refusals.extend(message_failure(&options.message, deny.as_deref()));
    }
    if !dry && !refusals.is_empty() {
        return Ok(());
    }
    let root = options.root.canonicalize().map_err(|e| e.to_string())?;
    let common =
        PathBuf::from(git(&root, &["rev-parse", "--path-format=absolute", "--git-common-dir"])?);
    let lease = (!dry)
        .then(|| Lease::acquire(&common.join("exact3-queue.lock"), Duration::from_secs(1320)))
        .transpose()?;
    let main = git(&root, &["rev-parse", "--verify", "refs/heads/main^{commit}"])?;
    // Updating a checked-out branch would leave its index and files behind its ref.
    let worktrees = git(&root, &["worktree", "list", "--porcelain"])?;
    if worktrees.lines().any(|line| line == "branch refs/heads/main") {
        refusals.push("main is checked out; detach that checkout before submitting so its files cannot lag the ref".into());
    }
    git(&root, &["check-ref-format", &format!("refs/heads/{}", options.branch)])?;
    let submitted = git(
        &root,
        &["rev-parse", "--verify", &format!("refs/heads/{}^{{commit}}", options.branch)],
    )?;
    let tip_message;
    let message = if use_tip_message {
        tip_message = git(&root, &["show", "-s", "--format=%B", &submitted])?;
        refusals.extend(message_failure(&tip_message, deny.as_deref()));
        &tip_message
    } else {
        &options.message
    };
    let base = git(&root, &["merge-base", &main, &submitted])?;
    let phase = Instant::now();
    let paths = changed_paths(&root, &base, &submitted)?;
    if paths.is_empty() {
        return Err("submission changes no paths; submit a branch with a change".into());
    }
    // Read main's attributes even if the caller edits or removes its copy.
    let mut merge = Command::new("git");
    merge.current_dir(&root).env("GIT_ATTR_SOURCE", &main).args([
        "merge-tree",
        "--write-tree",
        &main,
        &submitted,
    ]);
    let merged = crate::process::run_until(merge, || false, false)?;
    if merged.code == Some(1) {
        refusals.push(format!(
            "merge-conflict: resolve the named paths on the submission and retry: {}",
            merged.log.trim()
        ));
        verdict.checks_not_run = [
            "union preservation",
            "replay bounds",
            "table schema",
            "ownership",
            "integrated source privacy",
            "ownership coverage",
            "piece growth",
            "declared inputs and blocking budgets",
            "hourly timing",
            "added-line formatting",
            "conflict markers",
            "generated files",
            "unit gate",
        ]
        .map(String::from)
        .into();
        verdict.phase_seconds.insert("merge".into(), phase.elapsed().as_secs_f64());
        interrupts.check()?;
        return Ok(());
    }
    if !merged.success {
        return Err(format!(
            "git merge-tree failed; fix the Git diagnostic: {}",
            merged.log.trim()
        ));
    }
    let tree =
        merged.log.lines().next().ok_or("git merge-tree returned no tree; retry the merge")?;
    check_union(&root, &paths, [&base, &main, &submitted, tree], refusals)?;
    if paths.iter().any(|p| REPLAY_PATHS.0.contains(&p.as_str())) {
        let bound = REPLAY_PATHS.in_revision(&root, tree, true, &Default::default(), None);
        if let Err(reason) = bound.and_then(|(path, text)| replay_bounds(path, &text)) {
            if !refusals.contains(&reason) {
                refusals.push(reason);
            }
        }
    }
    verdict.phase_seconds.insert("merge".into(), phase.elapsed().as_secs_f64());
    let phase = Instant::now();
    let mut denied = Vec::new();
    authorize(
        &root,
        [&main, tree, &submitted],
        &options.owner,
        &mut verdict.authorized_rows,
        &mut denied,
        refusals,
    )?;
    interrupts.check()?;
    if options.owner_override.as_ref().is_none_or(|r| r.trim().is_empty()) {
        refusals.extend(denied.iter().map(|row| format!(
            "ownership: {row}; ask the row's owner to submit, or provide --owner-override with a reason"
        )));
    }
    if !dry && !refusals.is_empty() {
        return Ok(());
    }
    verdict.phase_seconds.insert("authorization".into(), phase.elapsed().as_secs_f64());
    let candidate = git(
        &root,
        &["-c", "commit.gpgsign=false", "commit-tree", tree, "-p", &main, "-m", message],
    )?;
    let phase = Instant::now();
    fs::create_dir_all(&options.cache).map_err(|e| e.to_string())?;
    let cache = options.cache.canonicalize().map_err(|e| e.to_string())?;
    let temporary =
        if dry { Some(tempfile::tempdir_in(&cache).map_err(|e| e.to_string())?) } else { None };
    let view = if let Some(directory) = &temporary {
        let view = directory.path().join("integration");
        add_view(&root, &view, &candidate)?;
        view
    } else {
        integration(&root, &common, &cache, &candidate)?
    };
    verdict.phase_seconds.insert("integration".into(), phase.elapsed().as_secs_f64());
    // The revision checks run inside the gate and cover the squash message.
    let gate_options = GateOptions {
        root: view.clone(),
        base: main.clone(),
        cache: cache.clone(),
        build_budget: Duration::from_secs(1200),
        budget: Duration::from_secs(30),
        deny,
        all: false,
        remeasure: None,
        build_files: crate::gate::BUILD_FILES,
    };
    let phase = Instant::now();
    let before_gate = refusal_summary(refusals);
    let report = run_gate(&gate_options, &submitted, dry, before_gate.as_deref(), mode.admission());
    let verified = verify_gate(verdict, report, phase, &view, tree);
    if let Some(directory) = temporary {
        let remove = || git(&root, &["worktree", "remove", "--force", view.to_str().unwrap()]);
        if let Err(reason) = remove().or_else(|_| remove()) {
            let _ = directory.keep();
            verdict.cleanup = Some(Cleanup { worktree: view, reason });
        }
    }
    verified?;
    interrupts.check()?;
    let Some(lease) = lease else {
        return Ok(());
    };
    lease.check()?;
    let records = cache.join("qualifications");
    fs::create_dir_all(&records).map_err(|e| e.to_string())?;
    let record_path = records.join(format!("{candidate}.json"));
    let record = serde_json::json!({
        "schema": 1, "revision": candidate, "parent": main,
        "submitted": submitted, "owner": options.owner,
        "owner_override": options.owner_override, "overridden_rows": denied,
        "authorized_rows": verdict.authorized_rows, "budget_misses": verdict.budget_misses,
        "host_os": std::env::consts::OS,
        "host_arch": std::env::consts::ARCH, "scope": "default-features/current-host",
        "gate": verdict.gate, "cost": verdict.cost, "phase_seconds": verdict.phase_seconds, "wall_ms": start.elapsed().as_millis() as u64,
    });
    write_json(&record_path, &record)?;
    // Updating main is the last fallible action; a concurrent move bounces.
    let phase = Instant::now();
    let publish = || {
        interrupts.check()?;
        let output = Command::new("git")
            .current_dir(&root)
            .args(["update-ref", "refs/heads/main", &candidate, &main])
            .output()
            .map_err(|e| format!("git update-ref: {e}"))?;
        if !output.status.success() {
            interrupts.check()?;
            return Err(format!(
                "git update-ref: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        Ok(())
    };
    if let Err(error) = publish() {
        let _ = fs::remove_file(&record_path);
        return Err(error);
    }
    verdict.phase_seconds.insert("ref_update".into(), phase.elapsed().as_secs_f64());
    verdict.qualification = Some(record_path.to_string_lossy().into());
    verdict.landed = Some(candidate);
    Ok(())
}

fn message_failure(message: &str, deny: Option<&Path>) -> Option<String> {
    if message.trim().is_empty() {
        return Some("message: supply a nonempty --message or --message-file".into());
    }
    crate::checks::submission_message(message, deny).err()
}

fn authorize(
    root: &Path,
    [main, tree, submitted]: [&str; 3],
    owner: &str,
    authorized: &mut Vec<String>,
    denied: &mut Vec<String>,
    refusals: &mut Vec<String>,
) -> Result<(), String> {
    let paths = changed_paths(root, main, tree)?;
    use crate::{checks, units};
    for path in &paths {
        let check = match path.as_str() {
            checks::REVISION_TABLE | checks::PRIVACY_EXEMPTIONS => checks::check_schema,
            units::SETTINGS => units::check_schema,
            _ if units::file_unit(path).is_some()
                || path.starts_with("copied/") && path.ends_with(".toml") =>
            {
                units::check_schema
            }
            _ => continue,
        };
        let result = revision_text(root, tree, path).and_then(|text| {
            if text.is_empty() {
                Ok(())
            } else {
                check(path, &text)
            }
        });
        if let Err(reason) = result {
            if reason.starts_with("interrupted:") {
                return Err(reason);
            }
            refusals.push(reason);
        }
    }
    let read_owners = |revision| {
        let text = git(root, &["show", &format!("{revision}:owners.toml")])?;
        Owners::parse(&text)
    };
    let owners = match read_owners(main) {
        Ok(owners) => owners,
        Err(reason) if reason.starts_with("interrupted:") => return Err(reason),
        Err(reason) => {
            refusals.push(reason);
            return Ok(());
        }
    };
    let merged = read_owners(tree).map_err(|reason| refusals.push(reason)).ok();
    let packages = if paths.iter().any(|p| units::file_unit(p).is_some()) {
        [revision_packages(root, main, refusals)?, revision_packages(root, tree, refusals)?]
    } else {
        Default::default()
    };
    for path in &paths {
        let read = |revision| revision_text(root, revision, path);
        let texts = if owners.shared_file(path) {
            [read(main), read(tree)]
        } else {
            [Ok(String::new()), Ok(String::new())]
        };
        let rows = owners.authorize(
            path,
            texts,
            merged.as_ref(),
            || read(submitted),
            |name, old| packages[usize::from(!old)].get(name)?.clone(),
        );
        for row in rows {
            match row {
                Ok((row, allowed)) if allowed == owner => authorized.push(row),
                Ok((row, _)) => denied.push(format!("{row}, submission owner is {owner}")),
                Err(reason) if reason.starts_with("interrupted:") => return Err(reason),
                Err(reason) => refusals.push(reason),
            }
        }
    }
    Ok(())
}

fn verify_gate(
    verdict: &mut QueueVerdict,
    report: GateReport,
    phase: Instant,
    view: &Path,
    tree: &str,
) -> Result<(), String> {
    verdict.phase_seconds.insert("gate".into(), phase.elapsed().as_secs_f64());
    verdict.budget_misses = report.verdict.budget_misses.clone();
    verdict.cost = report.verdict.cost.clone();
    let gate = verdict.gate.insert(report);
    if let Some(reason) = gate.interruption() {
        return Err(reason.into());
    }
    let result = &gate.verdict;
    let unchecked = result.checks.as_ref().map_or(&[][..], |checks| checks.unchecked.as_slice());
    if result.passed && result.checks.is_none() {
        return Err("check-failed: the integrated gate returned no revision checks; run scripts/gate and resubmit".into());
    }
    if !unchecked.is_empty() {
        return Err(format!("check-failed: privacy categories were unchecked ({}); configure the external deny-list and resubmit", unchecked.join(", ")));
    }
    if !result.passed {
        if let Some(skipped) = result.not_run.as_deref().filter(|_| result.failures.is_empty()) {
            return Err(format!("check-failed: gate units were not run because {skipped}; fix the findings and retry"));
        }
        return Err("check-failed: the integrated gate failed; run the reproducing commands in gate.failures and resubmit".into());
    }
    for (kind, actual) in [
        ("worktree", gate.verdict.tree.as_deref().unwrap_or_default()),
        ("index", gate.index.as_str()),
    ] {
        if actual != tree {
            let deadline = Some(Instant::now() + Duration::from_secs(30));
            let paths = crate::gate::tree_difference(view, tree, actual, deadline);
            return Err(format!("integration-tree-mismatch: verified {kind} tree {actual} differs from merge tree {tree}; remove or commit the differing inputs: {paths}"));
        }
    }
    Ok(())
}

fn changed_paths(root: &Path, before: &str, after: &str) -> Result<Vec<String>, String> {
    let output = git(root, &["diff", "--name-only", "--no-renames", "-z", before, after, "--"])?;
    Ok(output.split_terminator('\0').map(str::to_string).collect())
}

fn check_union(
    root: &Path,
    paths: &[String],
    revisions: [&str; 4],
    refusals: &mut Vec<String>,
) -> Result<(), String> {
    let mut args = vec!["check-attr", "--source", revisions[1], "-z", "merge", "--"];
    args.extend(paths.iter().map(String::as_str));
    let attributes = git(root, &args)?;
    let mut fields = attributes.split_terminator('\0');
    let mut checked = BTreeSet::new();
    let work = Default::default();
    while let (Some(path), Some(_), Some(driver)) = (fields.next(), fields.next(), fields.next()) {
        if driver == "union" {
            let aliases =
                [RECORD_PATHS, REPLAY_PATHS].into_iter().find(|paths| paths.0.contains(&path));
            let [base, main, submitted, output] = if let Some(paths) = aliases {
                if !checked.insert(paths.0[0]) {
                    continue;
                }
                revisions.map(|revision| {
                    paths.in_revision(root, revision, false, &work, None).map(|(_, text)| text)
                })
            } else {
                revisions.map(|r| revision_text(root, r, path))
            };
            let read = || -> Result<_, String> { Ok([base?, main?, submitted?, output?]) };
            let [base, main, submitted, output] = match read() {
                Ok(texts) => texts,
                Err(reason) => {
                    refusals.push(reason);
                    continue;
                }
            };
            if let Err(reason) = check_union_lines(&base, &main, &submitted, &output) {
                refusals
                    .push(format!("merge-conflict: {path}: {reason}; repeat the edit atop main"));
            } else if aliases.is_some_and(|p| p.0 == RECORD_PATHS.0)
                && base != main
                && base != submitted
            {
                for reason in crate::hourly::timings::concurrent_conflicts(
                    &base, &main, &submitted, &output, path,
                ) {
                    refusals.push(format!(
                        "merge-conflict: {path}: {reason}; repeat the edit atop main"
                    ));
                }
            }
        }
    }
    Ok(())
}

fn check_union_lines(base: &str, main: &str, submitted: &str, output: &str) -> Result<(), String> {
    let concurrent = base != main && base != submitted;
    for (reason, old, new, required) in [
        ("main changes base lines", base, main, concurrent),
        ("submission changes base lines", base, submitted, concurrent),
        ("loses main lines", main, output, main != base || submitted == base),
        ("loses submission lines", submitted, output, submitted != base),
    ] {
        let mut remaining = new.split_inclusive('\n');
        let old = if required { old } else { "" };
        for (index, line) in old.split_inclusive('\n').enumerate() {
            if !remaining.any(|candidate| candidate == line) {
                return Err(format!("{reason}: line {} {line:?}", index + 1));
            }
        }
    }
    let mut counts = BTreeMap::<_, i64>::new();
    for (text, delta) in [(main, 1), (submitted, 1), (base, -1), (output, -1)] {
        for line in text.split_inclusive('\n') {
            *counts.entry(line).or_default() += delta;
        }
    }
    if let Some((line, delta)) = counts.into_iter().find(|(_, count)| *count != 0) {
        return Err(format!("changes line counts by {delta} for {line:?}"));
    }
    Ok(())
}

fn revision_text(root: &Path, revision: &str, path: &str) -> Result<String, String> {
    if git(root, &["ls-tree", revision, "--", path])?.is_empty() {
        return Ok(String::new());
    }
    capture(root, &["git", "show", &format!("{revision}:{path}")], &[], None)
}

type PackageDirectories = BTreeMap<String, Option<String>>;

/// Package directories come from the manifests in the authorized revision.
fn revision_packages(
    root: &Path,
    revision: &str,
    refusals: &mut Vec<String>,
) -> Result<PackageDirectories, String> {
    let mut packages = PackageDirectories::new();
    let listing = git(root, &["ls-tree", "-r", "--name-only", "-z", revision])?;
    for file in
        listing.split_terminator('\0').filter(|p| *p == "Cargo.toml" || p.ends_with("/Cargo.toml"))
    {
        let manifest = git(root, &["show", &format!("{revision}:{file}")]).and_then(|text| {
            toml::from_str::<toml::Value>(&text)
                .map_err(|e| format!("Cargo metadata: {file} in {revision}: {e}"))
        });
        let table = match manifest {
            Ok(table) => table,
            Err(reason) if reason.starts_with("interrupted:") => return Err(reason),
            Err(reason) => {
                refusals.push(reason);
                continue;
            }
        };
        if let Some(name) =
            table.get("package").and_then(|p| p.get("name")).and_then(|n| n.as_str())
        {
            let directory = file.strip_suffix("/Cargo.toml").unwrap_or(".").to_string();
            packages.entry(name.to_string()).and_modify(|p| *p = None).or_insert(Some(directory));
        }
    }
    Ok(packages)
}

/// The integration worktree persists in the cache, one per repository, so
/// its build state stays warm; each submission checks out the candidate once.
fn integration(root: &Path, common: &Path, cache: &Path, main: &str) -> Result<PathBuf, String> {
    let path = cache
        .join("queue")
        .join(&digest([common.to_string_lossy().as_bytes()])[..16])
        .join("integration");
    if path.join(".git").exists() {
        git(&path, &["-c", "core.hooksPath=/dev/null", "checkout", "--detach", "-f", main])?;
        git(
            &path,
            &[
                "clean",
                "-ffdxq",
                "-e",
                "/target",
                "-e",
                "/game/target",
                "-e",
                "/gpu/target",
                "-e",
                "/node_modules",
            ],
        )?;
    } else {
        if path.exists() {
            fs::remove_dir_all(&path).map_err(|e| e.to_string())?;
        }
        fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
        add_view(root, &path, main)?;
    }
    Ok(path)
}

fn add_view(root: &Path, path: &Path, candidate: &str) -> Result<(), String> {
    let path = path.to_str().ok_or("non UTF-8 worktree path")?;
    git(root, &["-c", "core.hooksPath=/dev/null", "worktree", "add", "--detach", path, candidate])?;
    Ok(())
}

#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) use tests::submit as submit_fixture;

#[cfg(test)]
#[path = "queue/merge_tests.rs"]
mod merge_cases;

#[cfg(test)]
#[path = "queue/owner_coverage_tests.rs"]
mod owner_coverage;
