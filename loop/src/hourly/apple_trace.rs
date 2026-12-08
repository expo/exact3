use super::{
    artifacts::Guard, commands_in, dispatch, jobs_with_timings, timings, Command, Dispatch,
    ProcessorClass, Tier,
};
use crate::{
    tree::Inputs,
    units::{Platform, Unit, Units},
    work::Work,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime};

pub(crate) const FILE: &str = "loop/src/hourly/apple-trace.json";
pub(crate) const REFRESH: &str = "scripts/hourly refresh-apple-trace";

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct Observation {
    pub id: String,
    pub command: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build_prepare: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub recording: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub provisional: bool,
    pub writes: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub simctl: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slots: Option<usize>,
}

impl Observation {
    pub(crate) fn recording(&self) -> String {
        let bytes = serde_json::to_vec(&(self.identity(), &self.writes, &self.simctl, self.slots))
            .expect("serializable Apple trace");
        crate::tree::digest([bytes.as_slice()])
    }

    fn identity(&self) -> (&str, Option<&str>) {
        (&self.command, self.build_prepare.as_deref())
    }

    pub(super) fn recorded_for(&self, (command, prepare): &(String, Option<&str>)) -> bool {
        self.identity() == (command.as_str(), *prepare) && self.recording == self.recording()
    }
}

pub(super) fn parse(bytes: &[u8]) -> Result<Vec<Observation>, String> {
    let observations: Vec<Observation> =
        serde_json::from_slice(bytes).map_err(|e| format!("{FILE}: {e}"))?;
    let mut ids = BTreeSet::new();
    for row in &observations {
        if row.id.is_empty() {
            return Err(format!("{FILE}: trace entry is missing id; record it by unit id"));
        }
        if !ids.insert(&row.id) {
            return Err(format!("{FILE}: {} has two trace entries; keep one", row.id));
        }
    }
    Ok(observations)
}

pub(super) fn refresh_command(id: &str) -> String {
    let argument = shlex::try_quote(id).expect("unit id can be quoted");
    format!("{REFRESH} {argument}")
}

pub(super) fn orphan(id: &str) -> String {
    format!("{id}: no hourly unit of the Mac has this id; remove its Apple trace entry")
}

pub(super) fn stale(id: &str) -> String {
    format!("{id}: Apple trace is stale or missing; run {}", refresh_command(id))
}

fn macos_hourly_units(units: &Units) -> impl Iterator<Item = &Unit> {
    units.units.iter().filter(|unit| !unit.gate() && unit.hourly_host() == Platform::Macos)
}

pub(super) fn coverage(
    root: &Path,
    units: &Units,
    include: impl Fn(&Unit) -> bool,
) -> Result<(Vec<String>, usize), String> {
    let rows = crate::units::read(root, FILE)?
        .map(|text| parse(text.as_bytes()))
        .transpose()?
        .unwrap_or_default();
    let traced: BTreeMap<_, _> =
        rows.iter().map(|row| (row.id.as_str(), row.provisional)).collect();
    let mut provisional = Vec::new();
    let mut untraced = 0;
    for unit in macos_hourly_units(units).filter(|unit| include(unit)) {
        match traced.get(unit.id.as_str()) {
            Some(true) => provisional.push(unit.id.clone()),
            None if unit.exclusive.iter().any(|r| r == "simulator") => untraced += 1,
            _ => {}
        }
    }
    Ok((provisional, untraced))
}

pub(super) fn macos_identities(units: &Units) -> BTreeMap<&str, (String, Option<&str>)> {
    macos_hourly_units(units)
        .map(|unit| (unit.id.as_str(), timings::identity(crate::gate::text(unit), Some(unit))))
        .collect()
}

pub(crate) fn refusals(
    units: &Units,
    inputs: &Inputs,
    changed: &[String],
    previous: impl FnOnce() -> Result<String, String>,
    work: &Work,
) -> Result<Vec<String>, String> {
    let edited = changed.iter().any(|path| path == FILE);
    if !edited && !changed.iter().any(|path| super::timings::unit_file(path)) {
        return Ok(vec![]);
    }
    let read = |bytes: &[u8]| {
        work.add(|counts| counts.apple_trace_files += 1);
        let rows = parse(bytes)?;
        work.add(|counts| counts.apple_trace_rows += rows.len() as u64);
        Ok::<_, String>(rows)
    };
    let rows = match inputs.get(FILE).map(|input| read(input.bytes()?)).transpose() {
        Ok(rows) => rows.unwrap_or_default(),
        Err(reason) => return Ok(vec![reason]),
    };
    if rows.is_empty() && !edited {
        return Ok(vec![]);
    }
    let commands = macos_identities(units);
    let mut failures = BTreeSet::new();
    let present: BTreeSet<_> = rows.iter().map(|row| row.id.as_str()).collect();
    let mut removed = Vec::new();
    for row in &rows {
        match commands.get(row.id.as_str()) {
            Some(identity) if !row.provisional && !row.recorded_for(identity) => {
                failures.insert(stale(&row.id));
            }
            None => removed.push(row),
            _ => {}
        }
    }
    let base;
    if edited {
        let text = previous()?;
        match if text.is_empty() { Ok(vec![]) } else { read(text.as_bytes()) } {
            Ok(entries) => {
                base = entries;
                for row in &base {
                    if !commands.contains_key(row.id.as_str()) {
                        removed.push(row);
                    } else if !present.contains(row.id.as_str()) {
                        failures.insert(stale(&row.id));
                    }
                }
            }
            Err(error) => {
                failures.insert(format!("{FILE}: cannot read base trace: {error}"));
            }
        }
    }
    if !removed.is_empty() {
        let mut replacements = BTreeMap::new();
        for (&id, (command, prepare)) in &commands {
            work.add(|counts| counts.apple_trace_rename_visits += 1);
            let candidate = replacements.entry((command.as_str(), *prepare)).or_insert(id);
            if present.contains(id) {
                *candidate = id;
            }
        }
        for row in removed {
            work.add(|counts| counts.apple_trace_rename_visits += 1);
            let identity = row.identity();
            let replacement = replacements.get(&identity);
            #[cfg(test)]
            let replacement = if work.seed_apple_trace_scans {
                replacements
                    .iter()
                    .filter_map(|(key, id)| {
                        work.add(|counts| counts.apple_trace_rename_visits += 1);
                        (*key == identity).then_some(id)
                    })
                    .last()
            } else {
                replacement
            };
            let here = present.contains(row.id.as_str());
            match replacement {
                Some(&id) if here || !present.contains(id) => {
                    failures.insert(format!(
                        "{}: move the Apple trace to {id}; {}",
                        row.id,
                        stale(id),
                    ));
                }
                None if here => {
                    failures.insert(orphan(&row.id));
                }
                _ => {}
            }
        }
    }
    Ok(failures.into_iter().collect())
}

type Snapshot = BTreeMap<String, (SystemTime, u64)>;

fn snapshot(root: &Path, scratch: &Path, id: &str) -> Result<Snapshot, String> {
    let mut files = BTreeMap::new();
    let mut dirs = vec![root.join("target")];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))? {
            let entry = entry.map_err(|e| e.to_string())?;
            let path = entry.path();
            let inside = path.strip_prefix(scratch).ok();
            if inside.is_some_and(|p| !p.as_os_str().is_empty() && !p.starts_with("products")) {
                continue;
            }
            let metadata = entry.metadata().map_err(|e| format!("{}: {e}", path.display()))?;
            if metadata.is_dir() {
                dirs.push(path);
            } else {
                let name = match inside {
                    Some(path) => format!("target/hourly/row-{id}/{}", path.display()),
                    None => path.strip_prefix(root).unwrap().to_string_lossy().into_owned(),
                };
                let modified = metadata.modified().map_err(|e| e.to_string())?;
                files.insert(name, (modified, metadata.len()));
            }
        }
    }
    Ok(files)
}

pub(super) struct Capture {
    row: Observation,
    scratch: PathBuf,
    before: Snapshot,
}

impl Capture {
    pub fn begin(
        root: &Path,
        guard: &mut Guard,
        id: String,
        (command, build_prepare): (String, Option<&str>),
    ) -> Result<Self, String> {
        let scratch = guard.directory().to_path_buf();
        let events = scratch.join("simctl-trace");
        fs::File::create(&events).map_err(|e| e.to_string())?;
        guard.simctl_trace = Some(events);
        let before = snapshot(root, &scratch, &id)?;
        let row = Observation {
            id,
            command,
            build_prepare: build_prepare.map(str::to_owned),
            recording: String::new(),
            provisional: false,
            writes: vec![],
            simctl: None,
            slots: None,
        };
        Ok(Self { row, scratch, before })
    }

    pub fn finish(mut self, root: &Path, reserved: Option<usize>) -> Result<Observation, String> {
        let after = snapshot(root, &self.scratch, &self.row.id)?;
        self.row.writes = self
            .before
            .keys()
            .chain(after.keys())
            .filter(|path| self.before.get(*path) != after.get(*path))
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let events =
            fs::read_to_string(self.scratch.join("simctl-trace")).map_err(|e| e.to_string())?;
        let mut verbs = BTreeSet::new();
        let mut booted = BTreeSet::new();
        let mut peak = 0;
        for (verb, device) in events.lines().filter_map(|line| line.split_once(' ')) {
            verbs.insert(verb.to_owned());
            match verb {
                "boot" => {
                    booted.insert(device);
                }
                "shutdown" | "delete" => {
                    booted.remove(device);
                }
                _ => {}
            }
            peak = peak.max(booted.len());
        }
        // A lease can use a simulator that was already booted.
        self.row.slots = reserved.map(|slots| slots.max(peak)).or((peak > 0).then_some(peak));
        self.row.simctl = (!verbs.is_empty()).then(|| verbs.into_iter().collect());
        self.row.recording = self.row.recording();
        Ok(self.row)
    }
}

/// The command of each requested row, marked to capture its trace.
pub(super) fn request(
    units: &Units,
    commands: &mut [Command],
    ids: &[String],
) -> Result<Vec<usize>, String> {
    let mut requested = Vec::new();
    for id in ids {
        let i = macos_hourly_units(units)
            .any(|u| &u.id == id)
            .then(|| commands.iter().position(|c| c.units.contains(id)))
            .flatten()
            .ok_or_else(|| format!("{id}: name an existing macOS hourly unit"))?;
        if commands[i].apple_trace_request.replace(id.clone()).is_some() {
            return Err(format!("{id}: request each hourly command once"));
        }
        requested.push(i);
    }
    Ok(requested)
}

pub fn refresh_apple_trace(root: &Path, ids: &[String]) -> Result<Value, String> {
    if ids.is_empty() || !cfg!(target_os = "macos") {
        return Err(format!("run {REFRESH} ROW... on macOS"));
    }
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    #[cfg(unix)]
    let _lock = super::storage::lock(&root)?;
    let path = root.join(FILE);
    let text = crate::units::read(&root, FILE)?;
    let mut observations =
        text.as_ref().map(|text| parse(text.as_bytes())).transpose()?.unwrap_or_default();
    let units = Units::load(&root, None)?;
    // A trace belongs to a row of either tier.
    let mut commands = commands_in(&units, Platform::Macos, Tier::All);
    let recorded = timings::Timings::load(&root)?;
    let jobs = jobs_with_timings(&units, &commands, &recorded);
    let mut requested = request(&units, &mut commands, ids)?;
    let mut needed = BTreeSet::new();
    while let Some(i) = requested.pop() {
        if needed.insert(i) {
            requested.extend(&jobs[i].after);
        }
    }
    let mut commands: Vec<_> = commands
        .into_iter()
        .enumerate()
        .filter(|(i, _)| needed.contains(i))
        .map(|(_, mut command)| {
            command.status = "not_started".into();
            command
        })
        .collect();
    let start = Instant::now();
    let layout = Dispatch::with_timings(&root, &units, &commands, recorded);
    dispatch(&root, &units, &mut commands, start, (1, 1), ProcessorClass::Uncalibrated, layout);
    let mut failures = Vec::new();
    let mut refreshed = Vec::new();
    for command in commands {
        if command.status != "passed" {
            failures.push(json!({
                "unit": command.units.join(", "), "command": command.command,
                "reason": command.log_tail.unwrap_or(command.status),
            }));
        } else if let Some(row) = command.apple_trace {
            refreshed.push(json!({
                "id": row.id, "writes": row.writes.len(), "simctl": row.simctl, "slots": row.slots,
                "seconds": command.seconds, "build_seconds": command.build_seconds,
                "processor_seconds": command.processor_seconds,
            }));
            if let Some(existing) = observations.iter_mut().find(|existing| existing.id == row.id) {
                *existing = row;
            } else {
                observations.push(row);
            }
        } else if let Some(id) = command.apple_trace_request {
            failures.push(json!({
                "unit": id, "command": command.command,
                "reason": "capture did not run; refresh a row that runs in an hourly worker",
            }));
        }
    }
    if failures.is_empty() {
        if crate::units::read(&root, FILE)? != text {
            return Err(format!("{FILE}: changed during the refresh; rerun {REFRESH} ROW..."));
        }
        let mut file =
            tempfile::NamedTempFile::new_in(path.parent().unwrap()).map_err(|e| e.to_string())?;
        serde_json::to_writer_pretty(&mut file, &observations).map_err(|e| e.to_string())?;
        file.write_all(b"\n").map_err(|e| e.to_string())?;
        file.persist(&path).map_err(|e| e.to_string())?;
    }
    Ok(json!({
        "schema": 1, "passed": failures.is_empty(), "failures": failures,
        "seconds": start.elapsed().as_secs_f64(), "observations": refreshed,
    }))
}
