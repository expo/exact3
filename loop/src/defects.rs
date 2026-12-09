//! Execute seeded checks and record the witnesses their checks actually print.
//! A candidate runs as hourly runs its row: requirements, then its declared build preparation
//! (exporting the tool map), then preparation, the derived Cargo build and the check, under
//! hourly's deadlines. Only the check's own exit and output qualify a witness.
use super::{
    artifacts::{guard_declared, Guard},
    timings::{self, Timings},
    worker_settings, Limits, PhaseError, HELPER_LIMIT,
};
use crate::{
    measure::reading,
    process::{capture, observed, run_unless, shell_command, tail, Interrupts, Output},
    units::{Unit, Units},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::Write,
    path::Path,
    time::{Duration, Instant},
};

pub const TABLE: &str = "defects/defects.toml";
/// Names the platform whose witnesses a candidate's run is read for, so a unit that serves
/// several platforms can run that platform's leg alone. Each platform's rows get their own run.
pub const PLATFORM_VARIABLE: &str = "EXACT_DEFECTS_PLATFORM";
pub const PLATFORMS: [&str; 6] =
    ["web-chrome", "web-safari", "web-firefox", "ios-simulator", "iphone", "android"];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Table {
    pub defect: Vec<Defect>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Defect {
    pub id: String,
    pub class: String,
    pub platform: String,
    pub unit: String,
    pub seed: String,
    pub expect: String,
    pub awaited: Option<String>,
}

impl Defect {
    pub fn active(&self) -> bool {
        self.awaited.is_none()
    }

    pub fn witness_prefix(&self) -> String {
        format!("seed refused: {} :: ", self.seed)
    }

    /// Why the row's fields cannot stand together, if they cannot.
    pub fn misshapen(&self) -> Option<&'static str> {
        let empty = |s: &str| s.trim().is_empty();
        let single_line = |field: &str| !empty(field) && !field.contains(['\n', '\r']);
        let named = single_line(&self.unit) && single_line(&self.seed);
        match &self.awaited {
            Some(reason)
                if empty(reason)
                    || !empty(&self.expect)
                    || !(named || empty(&self.unit) && empty(&self.seed)) =>
            {
                Some("awaited rows need a reason, no witness, and both candidate unit and seed if either is named")
            }
            None if !named || !single_line(&self.expect) => {
                Some("active rows need a unit, seed and witness diagnostic")
            }
            _ => None,
        }
    }
}

/// Row findings that hold for the whole table, read before any row is selected.
pub fn shape(table: &Table) -> Vec<String> {
    let mut findings = Vec::new();
    let mut ids = BTreeSet::new();
    let mut seeds = BTreeMap::new();
    for row in &table.defect {
        let at = format!("{TABLE}: {}", row.id);
        if row.id.trim().is_empty() || !ids.insert(row.id.as_str()) {
            findings.push(format!("{at}: give each row a unique nonempty id"));
        }
        if let Some(reason) = row.misshapen() {
            findings.push(format!("{at}: {reason}"));
        }
        if row.seed.trim().is_empty() {
            continue;
        }
        // One run of a unit prints every seed it holds, so a witness names one cell only
        // while its unit and seed name one platform.
        let first = seeds.entry((row.unit.as_str(), row.seed.as_str())).or_insert(row);
        if first.platform != row.platform {
            findings.push(format!(
                "{at}: unit {:?} and seed {:?} also name {} on {}; give each platform its own seed",
                row.unit, row.seed, first.id, first.platform
            ));
        }
    }
    findings
}

/// One selected row's observation. `exit`, `witness` and `output_sha256` come from the
/// check's own process; each is null when the check did not run or was stopped.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Record {
    pub id: String,
    pub unit: String,
    pub seed: String,
    pub platform: String,
    pub status: String,
    pub witness: Option<String>,
    pub exit: Option<i32>,
    pub revision: String,
    pub tree: String,
    pub output_sha256: Option<String>,
}

pub const QUALIFIED: &str = "qualified";
pub(super) const WRAPPER_OVERHEAD: Duration = Duration::from_secs(600);

/// Minimum run allowance for a platform's `defects-<platform>` wrapper: the sum of its
/// distinct active candidates' effective phase allowances plus wrapper startup, table-load
/// and identity-check overhead.
pub(super) fn wrapper_run_allowance(
    root: &Path,
    units: &Units,
    platform: &str,
    recorded: &Timings,
) -> Option<Duration> {
    let data = fs::read_to_string(root.join(TABLE)).ok()?;
    let table: Table = toml::from_str(&data).ok()?;
    let mut candidates = BTreeSet::new();
    for row in &table.defect {
        if row.active() && row.platform == platform && !row.unit.trim().is_empty() {
            candidates.insert(row.unit.as_str());
        }
    }
    if candidates.is_empty() {
        return None;
    }
    let mut total = WRAPPER_OVERHEAD;
    for name in candidates {
        let Some(unit) = units.units.iter().find(|u| u.id == name && !u.id.starts_with("default:"))
        else {
            continue;
        };
        let command = super::Command {
            units: vec![unit.id.clone()],
            command: crate::gate::text(unit),
            ..super::Command::default()
        };
        let limits = Limits::for_row(&command, Some(unit), recorded);
        total += limits.run;
        if !unit.requires.is_empty() || timings::identity((), Some(unit)).1.is_some() {
            total += limits.prepare;
        }
    }
    Some(total)
}

pub fn run(root: &Path, args: &[String]) -> Result<Value, String> {
    let mut platform = None;
    let mut id = None;
    let mut record = None;
    let mut pairs = args.chunks_exact(2);
    for pair in &mut pairs {
        let option = match pair[0].as_str() {
            "--platform" => &mut platform,
            "--id" => &mut id,
            "--record" => &mut record,
            arg => return Err(format!("unknown defects option {arg}")),
        };
        if option.replace(pair[1].as_str()).is_some() || pair[1].starts_with("--") {
            return Err(format!("{} takes one value", pair[0]));
        }
    }
    if let Some(arg) = pairs.remainder().first() {
        return Err(format!("{arg} needs a value"));
    }
    if let Some(name) = platform.filter(|p| !PLATFORMS.contains(p)) {
        return Err(format!("unknown defects platform {name}"));
    }
    // Held for the whole run, so a signal between two commands still stops the next one.
    let interrupts = Interrupts::new().map_err(|e| format!("monitor signals: {e}"))?;
    let data = fs::read_to_string(root.join(TABLE)).map_err(|e| format!("{TABLE}: {e}"))?;
    let table: Table = toml::from_str(&data).map_err(|e| format!("{TABLE}: {e}"))?;
    let problems = shape(&table);
    if !problems.is_empty() {
        return Err(format!("correct the table before selecting rows: {}", problems.join("; ")));
    }
    let rows: Vec<_> = table
        .defect
        .iter()
        .filter(|row| platform.is_none_or(|p| p == row.platform))
        .filter(|row| id.map_or_else(|| row.active(), |id| id == row.id))
        .collect();
    if rows.is_empty() && (id.is_some() || platform.is_some()) {
        return Err("no selected defect rows; use --id to run an awaited candidate".into());
    }
    let (revision, tree) = identity(root)?;
    let units = Units::load(root, Some(Instant::now() + Duration::from_secs(300)))?;
    let recorded = Timings::load(root)?;
    let mut executed: BTreeMap<(&str, &str), UnitRun> = BTreeMap::new();
    let mut records = Vec::new();
    let mut failures = Vec::new();
    let mut interrupted = false;
    for row in rows {
        let key = (row.unit.as_str(), row.platform.as_str());
        let (status, run, refusal) = if interrupted && !executed.contains_key(&key) {
            ("not-started", None, Some("not started: the run was interrupted".to_string()))
        } else {
            match candidate(&units, row) {
                Err(reason) => ("refused", None, Some(reason)),
                Ok(unit) => {
                    let run = executed.entry(key).or_insert_with(|| {
                        let command = super::Command {
                            units: vec![unit.id.clone()],
                            command: crate::gate::text(unit),
                            ..super::Command::default()
                        };
                        let limits = Limits::for_row(&command, Some(unit), &recorded);
                        execute_unit(root, &units.targets, unit, &row.platform, limits, &interrupts)
                    });
                    interrupted |= run.interrupted;
                    let (status, refusal) = judge(row, run);
                    (status, Some(&*run), refusal)
                }
            }
        };
        let prefix = row.witness_prefix();
        records.push(Record {
            id: row.id.clone(),
            unit: row.unit.clone(),
            seed: row.seed.clone(),
            platform: row.platform.clone(),
            status: status.into(),
            witness: run.and_then(|run| witness(run.check_bytes.as_deref()?, &prefix, &row.expect)),
            exit: run.and_then(|run| run.exit),
            revision: revision.clone(),
            tree: tree.clone(),
            output_sha256: run.and_then(|run| run.digest.clone()),
        });
        if let Some(reason) = refusal {
            failures
                .push(json!({"id": row.id, "unit": row.unit, "status": status, "reason": reason}));
        }
    }
    if (!interrupted || records.iter().any(|row| row.status == QUALIFIED))
        && identity_unchecked(root)? != (revision.clone(), tree.clone())
    {
        return Err(
            "defect checks changed the revision or working tree; rerun on a stable tree".into()
        );
    }
    let path = record.map_or_else(
        || {
            let name = if id.is_some() { "candidate" } else { platform.unwrap_or("active") };
            root.join("target/defects").join(format!("{name}.jsonl"))
        },
        |path| root.join(path),
    );
    write_records(&path, &records, record.is_none())?;
    // Hourly skips a row whose every candidate found its host occupied, by the code they share.
    let codes: BTreeSet<_> = executed.values().map(|run| run.unavailable).collect();
    let unavailable = match codes.into_iter().collect::<Vec<_>>()[..] {
        [Some(code)] if records.iter().all(|r| r.status == "unavailable") => Some(code),
        _ => None,
    };
    Ok(json!({"passed": failures.is_empty(), "records": records.len(),
        "record_path": path, "interrupted": interrupted, "unavailable_exit": unavailable,
        "failures": failures}))
}

fn candidate<'a>(units: &'a Units, row: &Defect) -> Result<&'a Unit, String> {
    let unit = units
        .units
        .iter()
        .find(|u| u.id == row.unit && !u.id.starts_with("default:"))
        .ok_or_else(|| format!("name a declared candidate unit instead of {:?}", row.unit))?;
    if PLATFORMS.iter().any(|p| unit.id == format!("defects-{p}")) {
        return Err("name the seeded unit instead of its defects runner".into());
    }
    Ok(unit)
}

fn judge(row: &Defect, run: &UnitRun) -> (&'static str, Option<String>) {
    let prefix = row.witness_prefix();
    if let Some(reason) = &run.failure {
        let status = if run.interrupted {
            "interrupted"
        } else if run.unavailable.is_some() {
            "unavailable"
        } else {
            "refused"
        };
        return (status, Some(reason.clone()));
    }
    match run.check_bytes.as_deref().and_then(|bytes| witness(bytes, &prefix, &row.expect)) {
        None => ("refused", Some(format!("check printed no witness for seed {:?}", row.seed))),
        Some(line) if !line[prefix.len()..].contains(&row.expect) => {
            ("refused", Some(format!("witness does not contain {:?}: {line}", row.expect)))
        }
        Some(_) => (QUALIFIED, None),
    }
}

/// The revision and the working tree's identity, refused unless the tree is the revision's.
fn identity(root: &Path) -> Result<(String, String), String> {
    let (revision, tree) = identity_unchecked(root)?;
    let until = Some(Instant::now() + HELPER_LIMIT);
    let committed = capture(root, &["git", "rev-parse", "HEAD^{tree}"], &[], until)?;
    if tree != committed.trim() {
        return Err(format!("the working tree differs from {revision}; commit or remove the changes so witnesses name the tree that printed them"));
    }
    Ok((revision, tree))
}

fn identity_unchecked(root: &Path) -> Result<(String, String), String> {
    let until = Instant::now() + HELPER_LIMIT;
    let revision = capture(root, &["git", "rev-parse", "HEAD"], &[], Some(until))?;
    let (tree, _) = crate::gate::tree_id(root, Some(until))?;
    Ok((revision.trim().to_owned(), tree))
}

#[derive(Default)]
struct UnitRun {
    exit: Option<i32>,
    digest: Option<String>,
    check_bytes: Option<Vec<u8>>,
    failure: Option<String>,
    unavailable: Option<i32>,
    interrupted: bool,
}

fn execute_unit(
    root: &Path,
    targets: &super::artifacts::Targets,
    unit: &Unit,
    platform: &str,
    limits: Limits,
    interrupts: &Interrupts,
) -> UnitRun {
    let (mut phase, mut check_bytes) = ("requirements", None);
    let mut guard = None;
    let output = (|| {
        let until = Instant::now() + limits.prepare;
        interrupts.check()?;
        if let Some(reason) = unit.missing_requirements(|step| {
            run_unless(
                shell_command(root, step),
                || Instant::now() >= until,
                || interrupts.check().err(),
                true,
            )
        })? {
            return Err(reason);
        }
        if let (_, Some(step)) = timings::identity((), Some(unit)) {
            interrupts.check()?;
            phase = "build preparation";
            let (prepared, output) = build_preparation(root, unit, step, until)?;
            guard = Some(prepared);
            if !output.success {
                return Ok(output);
            }
        }
        let until = Instant::now() + limits.run;
        reading(targets, unit, |step, _, last| {
            phase = if last { "check" } else { "preparation" };
            let mut command = match &guard {
                Some(guard) => guard.shell_command(step),
                None => shell_command(root, step),
            };
            command.env(PLATFORM_VARIABLE, platform);
            observed(
                command,
                until,
                || interrupts.check().err(),
                |bytes| {
                    check_bytes = last.then(|| bytes.to_vec());
                },
            )
        })
    })();
    let mut cleanup_error = guard.take().and_then(|guard| guard.finish().err());
    if cleanup_error.is_none() {
        if let Some(dir) = std::env::var_os(crate::process::HOURLY_CHILD_GROUPS) {
            cleanup_error = crate::process::reap_child_groups(Path::new(&dir)).err();
        }
    }
    let mut run = classify_run(phase, unit, output, check_bytes, interrupts.check().is_err());
    if let Some(reason) = cleanup_error {
        run.interrupted = true;
        run.unavailable = None;
        run.failure = Some(match run.failure {
            Some(existing) => format!("{existing}; {reason}"),
            None => reason,
        });
    }
    run
}

fn classify_run(
    phase: &str,
    unit: &Unit,
    output: Result<Output, String>,
    check_bytes: Option<Vec<u8>>,
    interrupted: bool,
) -> UnitRun {
    match output {
        Err(reason) => UnitRun {
            interrupted: reason.starts_with("interrupted") || interrupted,
            failure: Some(format!("{phase}: {reason}")),
            ..UnitRun::default()
        },
        Ok(output) if output.timed_out => UnitRun {
            failure: Some(format!("{phase} timed out: {}", tail(&output.log, 2000))),
            ..UnitRun::default()
        },
        Ok(output) => {
            let mut run = UnitRun {
                digest: check_bytes.as_deref().map(|bytes| format!("{:x}", Sha256::digest(bytes))),
                check_bytes,
                // The judged output, after an empty test filter or format drift has failed it.
                exit: output.code.filter(|_| phase == "check"),
                ..UnitRun::default()
            };
            if !output.success {
                let status = output.code.map_or_else(
                    || "did not exit normally".into(),
                    |code| format!("exited {code}"),
                );
                run.failure = Some(format!("{phase} {status}: {}", tail(&output.log, 2000)));
                run.unavailable = unit.unavailable_exit.filter(|code| output.code == Some(*code));
            }
            run
        }
    }
}

/// Hourly's admitted preparation: a simple Cargo build exports its executables as the tool
/// map, and any other command runs under the row's guard.
fn build_preparation(
    root: &Path,
    unit: &Unit,
    step: &str,
    until: Instant,
) -> Result<(Guard, Output), String> {
    let shared_build = unit.exclusive.iter().any(|r| r == "build-directory");
    let private_target = (!shared_build)
        .then(|| std::env::var_os("EXACT_HOURLY_PRIVATE_TARGET").map(std::path::PathBuf::from))
        .flatten();
    let storage = match &private_target {
        Some(target) => target.join("defects"),
        None => root.join("target/defects"),
    };
    fs::create_dir_all(&storage).map_err(|e| format!("{}: {e}", storage.display()))?;
    let mut guard = Guard::new(root, &storage, guard_declared(unit), worker_settings()?.1)?;
    if let Some(target) = &private_target {
        guard.own_target(target);
    }
    guard.simulator = unit.simulator_slots.is_some();
    guard.shared_build_directory = shared_build;
    guard.reserve_caches(Some(unit), &unit.exclusive);
    guard.prebuilt = unit.prebuilt.clone();
    guard.publishes = unit.publishes.clone();
    let output = match guard.prepare(step, until) {
        Ok(output) => output,
        Err(PhaseError::TimedOut(log, _)) => Output { timed_out: true, log, ..Output::default() },
        Err(PhaseError::Failure(reason, _)) => return Err(reason),
    };
    Ok((guard, output))
}

fn witness(bytes: &[u8], prefix: &str, expect: &str) -> Option<String> {
    let mut witnesses = bytes
        .split(|byte| *byte == b'\n')
        .filter_map(|line| std::str::from_utf8(line.strip_suffix(b"\r").unwrap_or(line)).ok())
        .filter_map(|line| {
            let text = line.strip_prefix(prefix)?;
            (!text.trim().is_empty()).then_some((line, text))
        });
    let first = witnesses.next()?;
    let (line, _) = if first.1.contains(expect) {
        first
    } else {
        witnesses.find(|(_, text)| text.contains(expect)).unwrap_or(first)
    };
    Some(line.to_owned())
}

fn write_records(path: &Path, records: &[Record], default_path: bool) -> Result<(), String> {
    let result = (|| -> Result<(), Box<dyn std::error::Error>> {
        let parent = path.parent().ok_or("choose a file path")?;
        if default_path {
            fs::create_dir_all(parent)?;
        }
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        for row in records {
            serde_json::to_writer(&mut file, row)?;
            file.write_all(b"\n")?;
        }
        if default_path {
            file.persist(path)?;
        } else {
            file.persist_noclobber(path)?;
        }
        Ok(())
    })();
    result.map_err(|e| {
        format!("write defect record {}: {e}; use a fresh --record file", path.display())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defects_wrapper_deadlines_cover_every_candidate_phase_allowance() {
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let units = Units::load(workspace, None).unwrap();
        let recorded = Timings::checkout();
        let table: Table =
            toml::from_str(&fs::read_to_string(workspace.join(TABLE)).unwrap()).unwrap();
        let active_platforms: BTreeSet<&str> = table
            .defect
            .iter()
            .filter(|row| row.active())
            .map(|row| row.platform.as_str())
            .collect();
        assert!(!active_platforms.is_empty(), "expected active defect platforms");
        for platform in active_platforms {
            let wrapper_id = format!("defects-{platform}");
            let wrapper_unit = units
                .units
                .iter()
                .find(|u| u.id == wrapper_id)
                .unwrap_or_else(|| panic!("missing wrapper unit {wrapper_id}"));
            let wrapper_cmd = super::super::Command {
                units: vec![wrapper_unit.id.clone()],
                command: crate::gate::text(wrapper_unit),
                ..Default::default()
            };
            let wrapper_limits = Limits::for_dispatch(
                workspace,
                &units,
                &wrapper_cmd,
                Some(wrapper_unit),
                &recorded,
            );
            let distinct_candidates: BTreeSet<&str> = table
                .defect
                .iter()
                .filter(|row| row.active() && row.platform == platform)
                .map(|row| row.unit.as_str())
                .collect();
            let mut expected = WRAPPER_OVERHEAD;
            for name in &distinct_candidates {
                let unit = units.units.iter().find(|u| u.id == *name).unwrap();
                let cmd = super::super::Command {
                    units: vec![unit.id.clone()],
                    command: crate::gate::text(unit),
                    ..Default::default()
                };
                let limits = Limits::for_row(&cmd, Some(unit), &recorded);
                expected += limits.run;
                if !unit.requires.is_empty() || timings::identity((), Some(unit)).1.is_some() {
                    expected += limits.prepare;
                }
            }
            assert!(
                wrapper_limits.run >= expected,
                "{wrapper_id} run deadline {}s < required {}s for {:?}",
                wrapper_limits.run.as_secs(),
                expected.as_secs(),
                distinct_candidates
            );
            if distinct_candidates.len() >= 2 {
                assert!(
                    wrapper_limits.run >= Duration::from_secs(2 * 3600) + WRAPPER_OVERHEAD,
                    "{wrapper_id} could truncate two 2000s candidates: {}s",
                    wrapper_limits.run.as_secs()
                );
            }
        }

        // Synthetic two-candidate fixture verifies exact phase sum with the 3,600s floor.
        let repo = crate::tests::Repo::new();
        repo.write(
            "loop/tables/units/cand-a.toml",
            "check = 'true # a'\ngate = false\nhourly_seconds = 10.0\nrequires = ['true']\npaths = ['leaf']\n",
        );
        repo.write(
            "loop/tables/units/cand-b.toml",
            "check = 'true # b'\ngate = false\nhourly_seconds = 10.0\npaths = ['leaf']\n",
        );
        repo.write(
            "loop/tables/units/defects-web-chrome.toml",
            "check = 'cargo run --offline --quiet -p exact-loop --bin exact-loop -- defects --platform web-chrome'\ngate = false\nhourly_seconds = 20.0\npaths = ['leaf']\n",
        );
        repo.write(
            TABLE,
            "[[defect]]\nid = 'a'\nclass = 'c1'\nplatform = 'web-chrome'\nunit = 'cand-a'\nseed = 's1'\nexpect = 'e1'\n\n[[defect]]\nid = 'b'\nclass = 'c2'\nplatform = 'web-chrome'\nunit = 'cand-b'\nseed = 's2'\nexpect = 'e2'\n",
        );
        let units = Units::load(repo.directory.path(), None).unwrap();
        let wrapper = units.units.iter().find(|u| u.id == "defects-web-chrome").unwrap();
        let cmd = super::super::Command {
            units: vec![wrapper.id.clone()],
            command: crate::gate::text(wrapper),
            ..Default::default()
        };
        let limits = Limits::for_dispatch(
            repo.directory.path(),
            &units,
            &cmd,
            Some(wrapper),
            &Timings::default(),
        );
        assert_eq!(limits.run, Duration::from_secs(3600 + 3600 + 3600) + WRAPPER_OVERHEAD);
    }

    /// What each platform's runner must hold, read from its active candidates: their exclusive
    /// resources and prebuilt caches, the shared build directory when a candidate's build
    /// preparation runs (its guard builds in the checkout's `target/`), and the most simulator
    /// slots one candidate takes, since the runner runs its candidates one at a time.
    fn wrapper_holding_problems(table: &Table, units: &Units) -> Vec<String> {
        let find = |id: &str| units.units.iter().find(|u| u.id == id);
        let mut problems = Vec::new();
        for platform in PLATFORMS {
            let candidates: BTreeSet<&str> = table
                .defect
                .iter()
                .filter(|row| row.active() && row.platform == platform)
                .map(|row| row.unit.as_str())
                .collect();
            if candidates.is_empty() {
                continue;
            }
            let id = format!("defects-{platform}");
            let Some(wrapper) = find(&id) else {
                problems.push(format!("{id}: declare the runner of {candidates:?}"));
                continue;
            };
            let (mut exclusive, mut prebuilt, mut slots, mut quiet) =
                (BTreeSet::new(), BTreeSet::new(), None, false);
            for name in &candidates {
                let unit = find(name).unwrap();
                exclusive.extend(unit.exclusive.iter().map(String::as_str));
                if timings::identity((), Some(unit))
                    .1
                    .is_some_and(|step| !Guard::is_private_workspace_build(step))
                {
                    exclusive.insert("build-directory");
                }
                prebuilt.extend(unit.prebuilt.iter().map(String::as_str));
                slots = slots.max(unit.simulator_slots);
                quiet |= unit.quiet;
            }
            let held: BTreeSet<&str> = wrapper.exclusive.iter().map(String::as_str).collect();
            let read: BTreeSet<&str> = wrapper.prebuilt.iter().map(String::as_str).collect();
            if held != exclusive {
                problems.push(format!("{id}: exclusive {held:?} must be {exclusive:?}"));
            }
            if read != prebuilt {
                problems.push(format!("{id}: prebuilt {read:?} must be {prebuilt:?}"));
            }
            if wrapper.simulator_slots != slots {
                problems.push(format!(
                    "{id}: simulator_slots {:?} must be {slots:?}",
                    wrapper.simulator_slots
                ));
            }
            if wrapper.quiet != quiet {
                problems.push(format!("{id}: quiet {} must be {quiet}", wrapper.quiet));
            }
        }
        problems
    }

    #[test]
    fn defects_runners_hold_what_their_candidates_hold() {
        let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let mut units = Units::load(workspace, None).unwrap();
        let table: Table =
            toml::from_str(&fs::read_to_string(workspace.join(TABLE)).unwrap()).unwrap();
        assert_eq!(wrapper_holding_problems(&table, &units), Vec::<String>::new());
        let position = |units: &Units, id: &str| units.units.iter().position(|u| u.id == id);
        // Seed: the iOS runner over-claims the shared build directory its candidates never use.
        let ios = position(&units, "defects-ios-simulator").unwrap();
        units.units[ios].exclusive.push("build-directory".into());
        let refused = wrapper_holding_problems(&table, &units);
        assert_eq!(refused.len(), 1, "{refused:?}");
        assert!(refused[0].starts_with("defects-ios-simulator: exclusive"), "{refused:?}");
        units.units[ios].exclusive.retain(|r| r != "build-directory");
        // A root-workspace cargo build preparation stays in the wrapper's private target and
        // requires no shared build-directory reservation; a non-workspace/shell writer does.
        let candidate = table
            .defect
            .iter()
            .find(|row| row.active() && row.platform == "ios-simulator")
            .unwrap();
        let index = position(&units, &candidate.unit).unwrap();
        units.units[index].build_prepare = Some("cargo build -p exact-session-ios".into());
        assert_eq!(wrapper_holding_problems(&table, &units), Vec::<String>::new());
        // Seed: a candidate gains a genuine shared-directory writer (external manifest build).
        units.units[index].build_prepare =
            Some("cargo build --manifest-path game/Cargo.toml -p exact-game-core".into());
        let refused = wrapper_holding_problems(&table, &units);
        assert_eq!(refused.len(), 1, "{refused:?}");
        assert!(refused[0].contains("\"build-directory\""), "{refused:?}");
        units.units[index].build_prepare = None;
        // Seed: the runner omits a prebuilt cache its candidate reads.
        let dropped_cache = units.units[ios].prebuilt.pop().unwrap();
        let refused = wrapper_holding_problems(&table, &units);
        assert_eq!(refused.len(), 1, "{refused:?}");
        assert!(refused[0].starts_with("defects-ios-simulator: prebuilt"), "{refused:?}");
        units.units[ios].prebuilt.push(dropped_cache);
        // Seed: a candidate requires quiet admission, which the runner does not declare.
        units.units[index].quiet = true;
        let refused = wrapper_holding_problems(&table, &units);
        assert_eq!(refused, ["defects-ios-simulator: quiet false must be true"]);
        units.units[index].quiet = false;
        // Seed: the runner takes fewer simulator slots than its widest candidate.
        units.units[ios].simulator_slots = Some(1);
        let refused = wrapper_holding_problems(&table, &units);
        assert_eq!(refused, ["defects-ios-simulator: simulator_slots Some(1) must be Some(2)"]);
    }

    #[test]
    fn private_candidate_preparation_keeps_wrappers_private_target() {
        let dir = tempfile::tempdir().unwrap();
        let private = dir.path().join("private-target");
        let trace = dir.path().join("target-seen.txt");
        if std::env::var_os("EXACT_DEFECTS_PRIVATE_PREP_CHILD").is_some() {
            let unit: Unit = toml::from_str(
                "check = 'true'\nbuild_prepare = 'printf %s \"$CARGO_TARGET_DIR\" > target-seen.txt'\ngate = false\n",
            )
            .unwrap();
            let (guard, output) = build_preparation(
                dir.path(),
                &unit,
                unit.build_prepare.as_deref().unwrap(),
                Instant::now() + Duration::from_secs(30),
            )
            .unwrap();
            assert!(output.success, "{}", output.log);
            let cmd = guard.shell_command("true");
            let envs: Vec<_> = cmd.get_envs().collect();
            let private_env = std::env::var_os("EXACT_HOURLY_PRIVATE_TARGET").unwrap();
            assert!(
                envs.iter()
                    .any(|(k, v)| *k == "CARGO_TARGET_DIR" && *v == Some(private_env.as_os_str())),
                "guard dropped private CARGO_TARGET_DIR: {envs:?}"
            );
            guard.finish().unwrap();
            return;
        }
        let exe = std::env::current_exe().unwrap();
        let status = std::process::Command::new(exe)
            .args([
                "--exact",
                "hourly::defects::tests::private_candidate_preparation_keeps_wrappers_private_target",
                "--nocapture",
            ])
            .env("EXACT_DEFECTS_PRIVATE_PREP_CHILD", "1")
            .env("CARGO_TARGET_DIR", &private)
            .env("EXACT_HOURLY_PRIVATE_TARGET", &private)
            .status()
            .unwrap();
        assert!(status.success(), "child process failed: {status}");
        let _ = trace;
    }

    #[test]
    fn timeout_with_unavailable_exit_code_records_null_exit_and_is_not_unavailable() {
        let mut unit: Unit =
            toml::from_str("check = 'exit 77'\ngate = false\nunavailable_exit = 77\n").unwrap();
        unit.id = "sim".into();
        let row = Defect {
            id: "row-ios".into(),
            class: "c".into(),
            platform: "ios-simulator".into(),
            unit: "sim".into(),
            seed: "s".into(),
            expect: "e".into(),
            awaited: None,
        };
        let output = Output {
            success: false,
            timed_out: true,
            code: Some(77),
            log: "occupied".into(),
            elapsed_ms: 100,
            cpu_ms: 1,
        };
        let run = classify_run(
            "check",
            &unit,
            Ok(output),
            Some(b"seed refused: s :: e\n".to_vec()),
            false,
        );
        assert_eq!(run.exit, None);
        assert_eq!(run.unavailable, None);
        assert_eq!(run.check_bytes, None);
        assert_eq!(run.digest, None);
        let (status, reason) = judge(&row, &run);
        assert_eq!(status, "refused");
        assert!(reason.unwrap().contains("timed out"));
    }
}
