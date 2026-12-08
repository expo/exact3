use super::{commands_for, replay::Projection, unit_for, Command};
use crate::pieces::{replay_bounds, REPLAY_PATHS, REPLAY_SECTIONS};
use crate::tree::Inputs;
use crate::units::{Unit, Units};
use crate::work::Work;
use crate::AppendLine;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind;
use std::path::Path;
use std::time::Instant;

pub(crate) const FILE: &str = "loop/src/hourly/recorded.jsonl";
pub(crate) const RECORD_PATHS: Locations = Locations([FILE, "loop/tables/recorded.jsonl"]);
pub(crate) const AUDIT_SOURCE: &str = "loop/src/hourly/timings.rs";
pub(super) const MAX_PHASE_SECONDS: f64 = 86_400.0;
// Leave room for rounding the sum to an integer in both the ceiling and TOML growth types.
const MAX_RECORD_SECONDS: f64 = (1_u64 << if usize::BITS < 64 { 31 } else { 52 }) as f64;

#[derive(Clone, Copy)]
pub(crate) struct Locations(pub [&'static str; 2]);

impl Locations {
    fn resolve<T>(
        self,
        [old, new]: [Option<T>; 2],
        required: bool,
    ) -> Result<Option<(&'static str, T)>, String> {
        let [a, b] = self.0;
        let problem = match (old, new) {
            (Some(value), None) => return Ok(Some((a, value))),
            (None, Some(value)) => return Ok(Some((b, value))),
            (None, None) if !required => return Ok(None),
            (None, None) => "neither exists",
            (Some(_), Some(_)) => "both exist",
        };
        Err(format!("keep exactly one of {a} and {b}; {problem}"))
    }

    pub(crate) fn read(self, root: &Path) -> Result<(&'static str, String), String> {
        let [a, b] = self.0;
        let regular_file = |path| match root.join(path).symlink_metadata() {
            Ok(metadata) => Ok(metadata.is_file().then_some(())),
            Err(error)
                if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) =>
            {
                Ok(None)
            }
            Err(error) => Err(format!("{path}: {error}")),
        };
        let present = [regular_file(a)?, regular_file(b)?];
        let (file, ()) = self.resolve(present, true)?.unwrap();
        std::fs::read_to_string(root.join(file))
            .map(|text| (file, text))
            .map_err(|error| format!("{file}: {error}"))
    }

    pub(crate) fn in_revision(
        self,
        root: &Path,
        revision: &str,
        required: bool,
        work: &Work,
        deadline: Option<Instant>,
    ) -> Result<(&'static str, String), String> {
        let [a, b] = self.0;
        let args = ["git", "ls-tree", "-z", revision, "--", a, b];
        let listing = work.capture(root, &args, &[], deadline)?;
        let present = self.0.map(|path| {
            listing.split_terminator('\0').find(|entry| {
                entry.split_once('\t').is_some_and(|(header, name)| {
                    name == path
                        && (header.starts_with("100644 blob ")
                            || header.starts_with("100755 blob "))
                })
            })
        });
        let Some((path, _)) = self.resolve(present, required)? else {
            return Ok((a, String::new()));
        };
        let args = ["git", "show", &format!("{revision}:{path}")];
        Ok((path, work.capture(root, &args, &[], deadline)?))
    }

    #[cfg(test)]
    pub(crate) fn checkout(self) -> (&'static str, String) {
        self.read(Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap()).unwrap()
    }
}

#[derive(Clone, Copy, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Evidence {
    #[default]
    Measured,
    Apportioned,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Timing {
    pub command: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub build_prepare: Option<String>,
    pub seconds: f64,
    pub build_seconds: f64,
    #[serde(default)]
    pub evidence: Evidence,
}

type Identity = (String, Option<String>);
#[derive(Default)]
pub(crate) struct Timings(BTreeMap<Identity, Readings>);

#[derive(Default)]
struct Readings {
    measured: Option<Timing>,
    apportioned: Option<Timing>,
}

impl Readings {
    /// A measurement outranks an apportioned reading, unless it read no run seconds: that run
    /// did not execute its check.
    fn effective(&self) -> Option<&Timing> {
        let measured = self.measured.as_ref();
        measured.filter(|timing| timing.seconds > 0.0).or(self.apportioned.as_ref()).or(measured)
    }
}

pub(super) fn identity<T>(command: T, unit: Option<&Unit>) -> (T, Option<&str>) {
    (command, unit.and_then(|u| u.build_prepare.as_deref().or(u.tool_build.as_deref())))
}

pub(super) fn collisions(units: &Units, commands: &[Command]) -> Vec<String> {
    let declarations = |command: &Command| {
        if command.units.is_empty() {
            return "loop/src/hourly.rs WORKSPACE".into();
        }
        command
            .units
            .iter()
            .map(|id| {
                let unit = units.units.iter().find(|u| u.id == *id).unwrap();
                unit.source.as_deref().filter(|file| !id.starts_with(file)).unwrap_or(id)
            })
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut first: BTreeMap<_, &Command> = BTreeMap::new();
    let mut failures = Vec::new();
    for command in commands {
        let id = identity(command.command.as_str(), unit_for(units, command));
        if let Some(prior) = first.get(&id) {
            failures.push(format!(
                "{} and {} share hourly timing identity {id:?}; distinguish their commands or group the declarations",
                declarations(prior),
                declarations(command),
            ));
        } else {
            first.insert(id, command);
        }
    }
    failures
}

pub(super) fn unit_file(path: &str) -> bool {
    path == crate::units::SETTINGS
        || crate::units::file_unit(path).is_some()
        || path
            .strip_prefix("copied/")
            .is_some_and(|file| file.ends_with(".toml") && !file.contains('/'))
}

pub(crate) const DATA: [&str; 4] =
    [RECORD_PATHS.0[1], REPLAY_PATHS.0[1], RECORD_PATHS.0[0], REPLAY_PATHS.0[0]];

pub(crate) fn is_data(path: &str) -> bool {
    DATA.contains(&path)
}

fn changes_replay_input(path: &str) -> bool {
    is_data(path)
        || matches!(
            path,
            "loop/src/hourly.rs"
                | "loop/src/hourly/artifacts.rs"
                | "loop/src/hourly/artifacts/workspaces.rs"
                | "loop/src/hourly/layout.rs"
                | "loop/src/hourly/subset.rs"
                | "loop/src/hourly/replay.rs"
                | "loop/src/hourly/schedule.rs"
                | AUDIT_SOURCE
                | "loop/src/gate.rs"
                | "loop/src/units.rs"
                | "loop/src/pieces.rs"
                | "piece-table/src/lib.rs"
        )
        || matches!(path.rsplit('/').next(), Some("Cargo.toml" | "Cargo.lock"))
        || unit_file(path)
}

pub(crate) struct Refusal<'a> {
    pub file: &'a str,
    pub reason: String,
    pub append: Option<AppendLine>,
}

pub(crate) fn refusals<'a>(
    units: &'a Units,
    inputs: &Inputs,
    changed: &[String],
    previous: impl FnOnce() -> Result<String, String>,
    work: &Work,
) -> Result<Vec<Refusal<'a>>, String> {
    let audit = changed.iter().any(|p| changes_replay_input(p));
    // A repository can omit the loop and its replay entirely.
    let has_audit = inputs.contains_key(AUDIT_SOURCE);
    let present = |locations: Locations| {
        locations.0.map(|path| inputs.get(path).filter(|input| input.link.is_none()))
    };
    let replay_configured = present(REPLAY_PATHS).iter().any(Option::is_some);
    let edited = |locations: Locations| changed.iter().any(|p| locations.0.contains(&p.as_str()));
    let mut refusals = Vec::new();
    let [record, ceilings] =
        [(RECORD_PATHS, has_audit || replay_configured), (REPLAY_PATHS, has_audit)].map(
            |(locations, required)| {
                locations.resolve(present(locations), required || edited(locations)).unwrap_or_else(
                    |reason| {
                        refusals.push(Refusal { file: locations.0[0], reason, append: None });
                        None
                    },
                )
            },
        );
    if !audit || (record.is_none() && ceilings.is_none()) {
        return Ok(refusals);
    }
    let bounds = ceilings.and_then(|(file, input)| {
        let result = input
            .bytes()
            .and_then(|bytes| std::str::from_utf8(bytes).map_err(|error| error.to_string()))
            .and_then(|text| replay_bounds(file, text));
        match result {
            Ok(bounds) => Some((file, bounds)),
            Err(reason) => {
                refusals.push(Refusal { file, reason, append: None });
                None
            }
        }
    });
    let file = record.map_or(FILE, |(path, _)| path);
    let refusal = |reason| Refusal { file, reason, append: None };
    // Every tier's rows on both hosts share one timing record, so a daily row, or a
    // command split across hosts, may not collide either.
    let every: Vec<_> = HOSTS
        .into_iter()
        .flat_map(|host| super::commands_in(units, host, super::Tier::All))
        .collect();
    refusals.extend(collisions(units, &every).into_iter().map(refusal));
    let Some((_, input)) = record else {
        return Ok(refusals);
    };
    let text = match std::str::from_utf8(input.bytes()?) {
        Ok(text) => text,
        Err(error) => {
            refusals.push(refusal(format!("{file}: {error}")));
            return Ok(refusals);
        }
    };
    if edited(RECORD_PATHS) {
        let previous = previous()?;
        refusals.extend(appended(&previous, text, file).into_iter().map(refusal));
    }
    let timings = match Timings::parse_at(file, text, || {
        work.add(|counts| counts.replay_timing_lines += 1)
    }) {
        Ok(timings) => timings,
        Err(reason) => {
            refusals.push(refusal(reason));
            return Ok(refusals);
        }
    };
    let mut missing = BTreeSet::new();
    let hosts = HOSTS.map(|host| (host, commands_for(units, host)));
    let mut rows = [Vec::new(), Vec::new()];
    let scheduled = hosts.iter().enumerate().flat_map(|(i, (_, c))| c.iter().map(move |c| (i, c)));
    for (host, scheduled) in scheduled {
        let unit = unit_for(units, scheduled);
        let id = identity(scheduled.command.as_str(), unit);
        if let Some(timing) = timings.get(id) {
            if bounds.is_some() {
                rows[host].push(timing);
            }
            continue;
        }
        if !missing.insert(id) {
            continue;
        }
        let (command, build_prepare) = id;
        let timing = Timing {
            command: command.into(),
            build_prepare: build_prepare.map(str::to_string),
            seconds: unit.map_or(0.0, |unit| {
                unit.hourly_seconds.unwrap_or(unit.measured_ms.unwrap_or(0) as f64 / 1000.0)
            }),
            build_seconds: 0.0,
            evidence: Evidence::Apportioned,
        };
        refusals.push(Refusal {
            file: unit.and_then(|u| u.source.as_deref()).unwrap_or(file),
            reason: "missing hourly reading; append the printed line".into(),
            append: Some(AppendLine {
                file: file.into(),
                line: serde_json::to_string(&timing).expect("serialize provisional timing"),
            }),
        });
    }
    let Some((file, [full_limit, writer_limit, measured_limit])) =
        bounds.filter(|_| refusals.is_empty())
    else {
        return Ok(refusals);
    };
    // Each host's hourly replay is held to the same bounds.
    for ((host, commands), rows) in hosts.iter().zip(&rows) {
        let (early, [full, measured]) = Projection::from_record(units, commands, &timings, rows);
        let [full_section, writer_section, measured_section] = REPLAY_SECTIONS;
        let writers = full.shared_writers().count();
        let writer_overrun = (writers > writer_limit).then(|| {
            let growth = writers - writer_limit;
            format!("[{writer_section}] {writers} shared writers above the {writer_limit} writer ceiling; append [{growth}, \"Name the rows that add shared writers\"] to [{writer_section}].grow")
        });
        refusals.extend(
            full.overrun(&early, full_section, full_limit, work)
                .into_iter()
                .chain(writer_overrun)
                .chain(measured.overrun(&early, measured_section, measured_limit, work))
                .map(|reason| Refusal { file, reason: format!("{host:?} {reason}"), append: None }),
        );
    }
    Ok(refusals)
}

/// What a change to the record may not do: drop, edit, or insert before any base line, or append
/// two readings of one kind for one identity, which a merge of two changes that each read it
/// would also do.
pub(crate) fn appended(previous: &str, text: &str, file: &str) -> Vec<String> {
    let prev_lines: Vec<&str> = previous.split_terminator('\n').collect();
    let curr_lines: Vec<&str> = text.split_terminator('\n').collect();
    let mut failures = Vec::new();
    if let Some(i) = prev_lines
        .iter()
        .enumerate()
        .find_map(|(i, line)| (curr_lines.get(i) != Some(line)).then_some(i))
    {
        failures.push(format!(
            "restore base timing line {}; retain every existing line as a prefix",
            i + 1
        ));
        return failures;
    }
    let mut first = BTreeMap::new();
    for (offset, line) in curr_lines[prev_lines.len()..].iter().enumerate() {
        let n = prev_lines.len() + offset + 1;
        // A line that does not parse is named by the parse that follows.
        let Ok(timing) = serde_json::from_str::<Timing>(line) else { continue };
        let kind = timing.evidence == Evidence::Measured;
        if let Some(prev) = first.insert((timing.command.clone(), timing.build_prepare, kind), n) {
            let reason = "append one reading of each evidence kind for an identity";
            failures.push(format!("{file}:{prev} and {file}:{n}: {reason} ({:?})", timing.command));
        }
    }
    failures
}

/// Refuses concurrent branches that both append a reading of the same `(command, build_prepare,
/// evidence kind)` identity atop their common ancestor `base`, without rejecting unrelated
/// appends when `main` legitimately remeasured another identity across multiple sequential commits.
pub(crate) fn concurrent_conflicts(
    base: &str,
    main: &str,
    submitted: &str,
    output: &str,
    file: &str,
) -> Vec<String> {
    let base_len = base.split_terminator('\n').count();
    let keys_after = |text: &str| -> BTreeSet<(String, Option<String>, bool)> {
        text.split_terminator('\n')
            .skip(base_len)
            .filter_map(|line| serde_json::from_str::<Timing>(line).ok())
            .map(|t| (t.command, t.build_prepare, t.evidence == Evidence::Measured))
            .collect()
    };
    let main_keys = keys_after(main);
    let sub_keys = keys_after(submitted);
    let overlap: BTreeSet<_> = main_keys.intersection(&sub_keys).cloned().collect();
    if overlap.is_empty() {
        return Vec::new();
    }
    let mut first = BTreeMap::new();
    let mut failures = Vec::new();
    for (offset, line) in output.split_terminator('\n').skip(base_len).enumerate() {
        let n = base_len + offset + 1;
        let Ok(timing) = serde_json::from_str::<Timing>(line) else { continue };
        let key =
            (timing.command.clone(), timing.build_prepare, timing.evidence == Evidence::Measured);
        if !overlap.contains(&key) {
            continue;
        }
        if let Some(prev) = first.insert(key, n) {
            let reason = "append one reading of each evidence kind for an identity";
            failures.push(format!("{file}:{prev} and {file}:{n}: {reason} ({:?})", timing.command));
        }
    }
    failures
}

/// The hosts whose hourly tiers the timing record and its replay cover.
pub(crate) const HOSTS: [crate::units::Platform; 2] =
    [crate::units::Platform::Macos, crate::units::Platform::Linux];

impl Timings {
    pub(crate) fn load(root: &Path) -> Result<Self, String> {
        let (file, text) = RECORD_PATHS.read(root)?;
        Self::parse_at(file, &text, || {})
    }

    #[cfg(test)]
    pub(super) fn checkout() -> Self {
        let (file, text) = RECORD_PATHS.checkout();
        Self::parse_at(file, &text, || {}).unwrap()
    }

    #[cfg(test)]
    pub(crate) fn parse(text: &str, count: impl FnMut()) -> Result<Self, String> {
        Self::parse_at(FILE, text, count)
    }

    pub(super) fn parse_at(
        file: &str,
        text: &str,
        mut count: impl FnMut(),
    ) -> Result<Self, String> {
        let mut rows = BTreeMap::<_, Readings>::new();
        let mut total = 0.0;
        for (i, line) in text.lines().enumerate() {
            count();
            let n = i + 1;
            let timing: Timing =
                serde_json::from_str(line).map_err(|e| format!("{file}:{n}: {e}"))?;
            for (phase, seconds) in
                [("seconds", timing.seconds), ("build_seconds", timing.build_seconds)]
            {
                if !(0.0..=MAX_PHASE_SECONDS).contains(&seconds) {
                    return Err(format!("{file}:{n}: record finite {phase} from 0 through {MAX_PHASE_SECONDS} seconds, got {seconds}"));
                }
                total += seconds;
            }
            if total > MAX_RECORD_SECONDS {
                return Err(format!("{file}:{n}: phase totals exceed {MAX_RECORD_SECONDS} seconds and cannot be used for replay growth; check the timing values"));
            }
            let id = (timing.command.clone(), timing.build_prepare.clone());
            let readings = rows.entry(id).or_default();
            // A later reading of one kind reads the identity again.
            let slot = match timing.evidence {
                Evidence::Measured => &mut readings.measured,
                Evidence::Apportioned => &mut readings.apportioned,
            };
            *slot = Some(timing);
        }
        Ok(Self(rows))
    }

    pub(super) fn get(&self, (command, prepare): (&str, Option<&str>)) -> Option<&Timing> {
        self.0.get(&(command.into(), prepare.map(String::from))).and_then(Readings::effective)
    }

    #[cfg(test)]
    pub(super) fn values(&self) -> impl Iterator<Item = &Timing> {
        self.0.values().filter_map(Readings::effective)
    }
}
