//! Each row's job, its early admission and its target directory, fixed before dispatch.
use super::schedule::{self, EARLY_TARGET};
use super::{
    artifacts, shared_preparation, timings, unit_for, Command, Limits, Platform, Timings, Units,
    STORAGE_NAME,
};
use std::path::Path;

pub(super) fn row_directory(command: &Command, unit: Option<&crate::units::Unit>) -> String {
    let build_prepare = unit.and_then(|u| u.build_prepare.as_deref());
    let tool_build = unit.and_then(|u| u.tool_build.as_deref());
    crate::tree::digest(
        [
            command.command.as_str(),
            build_prepare.unwrap_or_default(),
            tool_build.unwrap_or_default(),
        ]
        .into_iter()
        .chain(command.units.iter().map(String::as_str))
        .map(str::as_bytes),
    )
}

#[cfg(test)]
pub(super) fn jobs_for(units: &Units, commands: &[Command]) -> Vec<schedule::Job> {
    jobs_with_timings(units, commands, &timings::Timings::checkout())
}

pub(super) fn jobs_with_timings(
    units: &Units,
    commands: &[Command],
    recorded: &timings::Timings,
) -> Vec<schedule::Job> {
    let after = schedule::publisher_dependencies(commands.iter().map(|c| unit_for(units, c)));
    commands
        .iter()
        .zip(after)
        .map(|(c, after)| {
            let unit = unit_for(units, c);
            schedule::Job {
                #[cfg(test)]
                command: c.command.clone(),
                pools: units.pools,
                reads: unit.map_or_else(Vec::new, |u| u.prebuilt.clone()),
                publishes: unit.is_some_and(|u| u.publishes.is_some()),
                after,
                simulator_slots: unit.and_then(|u| u.simulator_slots).unwrap_or(1),
                // A row without an estimate is ordered by its host's budget, then by its
                // recorded reading, then by its measured processor time.
                seconds: unit.and_then(|u| u.hourly_seconds).unwrap_or_else(|| {
                    let linux = unit.is_some_and(|u| u.hourly_host() == Platform::Linux);
                    let budget = unit.and_then(|u| u.linux_budget_ms).filter(|_| linux);
                    let reading = recorded.get(timings::identity(c.command.as_str(), unit));
                    let measured = unit.and_then(|u| u.measured_ms).filter(|_| !linux);
                    match (budget, reading) {
                        (Some(ms), _) => ms as f64 / 1000.0,
                        (None, Some(j)) => j.seconds,
                        (None, None) => measured.unwrap_or(0) as f64 / 1000.0,
                    }
                }),
                exclusive: units
                    .units
                    .iter()
                    .filter(|u| c.units.contains(&u.id))
                    .flat_map(|u| u.exclusive.clone())
                    .chain(
                        unit.filter(|u| artifacts::undeclared(u)).map(|_| "build-directory".into()),
                    )
                    .collect(),
                quiet: unit_for(units, c).is_some_and(artifacts::undeclared)
                    || units.units.iter().any(|u| c.units.contains(&u.id) && u.quiet),
            }
        })
        .collect()
}

pub(super) fn early_row(units: &Units, c: &Command, j: &schedule::Job) -> bool {
    !j.quiet
        && !j.exclusive.iter().any(|r| r == "build-directory")
        && unit_for(units, c).is_some_and(|u| {
            u.workspaces.check.is_none()
                && !product_phase(u)
                && (u.builds.is_some() || artifact_key(Some(u), &u.check).is_some())
        })
}

pub(super) fn product_phase(unit: &crate::units::Unit) -> bool {
    unit.publishes.is_some() || !unit.prebuilt.is_empty()
}

pub(super) fn artifact_key(unit: Option<&crate::units::Unit>, check: &str) -> Option<String> {
    unit.map_or_else(|| artifacts::Plan::key(check, None), artifacts::check_key).filter(|_| {
        unit.is_none_or(|u| {
            u.prepare.is_none()
                && !artifacts::undeclared(u)
                && (u.workspaces.check.is_some()
                    || u.builds.is_none()
                    || u.build_prepare.is_some()
                    || u.tool_build.is_some()
                    || product_phase(u))
        })
    })
}

pub(super) fn compilation_job(
    units: &Units,
    commands: &[Command],
    jobs: &[schedule::Job],
    early: &[bool],
) -> schedule::Job {
    schedule::Job {
        exclusive: std::iter::once("build-directory".into())
            .chain(
                jobs.iter()
                    .enumerate()
                    .filter(|(i, _)| {
                        let unit = unit_for(units, &commands[*i]);
                        shared_preparation(unit, early[*i])
                            && !unit.is_some_and(product_phase)
                            && artifact_key(
                                unit,
                                unit.map_or(commands[*i].command.as_str(), |u| &u.check),
                            )
                            .is_some()
                    })
                    .flat_map(|(_, j)| j.exclusive.clone()),
            )
            .collect(),
        ..Default::default()
    }
}

pub(super) struct Dispatch {
    pub jobs: Vec<schedule::Job>,
    pub early: Vec<bool>,
    /// A row's own target directory; an early target is chosen from the pool at admission.
    pub targets: Vec<Option<String>>,
    pub limits: Vec<Limits>,
    pub recorded: timings::Timings,
    pub label: String,
}

impl Dispatch {
    #[cfg(test)]
    pub(super) fn new(root: &Path, units: &Units, commands: &[Command]) -> Self {
        Self::with_timings(root, units, commands, Timings::checkout())
    }

    pub(super) fn with_timings(
        root: &Path,
        units: &Units,
        commands: &[Command],
        recorded: Timings,
    ) -> Self {
        let mut jobs = jobs_with_timings(units, commands, &recorded);
        let early = early_rows(units, commands, &mut jobs);
        let limits = Limits::for_all(root, units, commands, &recorded);
        let mut names = std::collections::HashSet::new();
        let targets = commands
            .iter()
            .zip(&jobs)
            .zip(&early)
            .map(|((command, job), &early)| {
                if job.exclusive.iter().any(|r| r == EARLY_TARGET) {
                    return None;
                }
                let unit = unit_for(units, command);
                let check = unit.map_or(command.command.as_str(), |u| &u.check);
                let declared =
                    unit.is_some_and(|u| u.builds.is_some() && !artifacts::undeclared(u));
                let private = unit.is_some_and(|u| product_phase(u) && u.prepare.is_none())
                    || unit.is_some_and(|u| u.workspaces.shell_prepare.is_some())
                    || early && unit.is_some_and(|u| artifacts::check_key(u).is_some())
                    || !declared
                        && shared_preparation(unit, early)
                        && artifact_key(unit, check).is_some();
                let workspace = unit
                    .and_then(|u| u.workspaces.check.as_deref())
                    .filter(|_| artifact_key(unit, check).is_some());
                workspace.map(artifacts::workspace_directory).or_else(|| {
                    private.then(|| {
                        let name = row_directory(command, unit);
                        assert!(
                            names.insert(name.clone()),
                            "duplicate hourly target directory {name}"
                        );
                        name
                    })
                })
            })
            .collect();
        Self { jobs, early, targets, limits, recorded, label: STORAGE_NAME.into() }
    }

    /// The early target directories this layout's rows can build in, by pool slot.
    pub(super) fn early_targets(&self) -> Vec<String> {
        let pooled = self.jobs.iter().find(|job| job.exclusive.iter().any(|r| r == EARLY_TARGET));
        (0..pooled.map_or(0, |job| job.pools.early_target)).map(early_target).collect()
    }

    /// The directory a row builds in when admitted first: its own, or the pool's first slot.
    #[cfg(test)]
    pub(super) fn first_target(&self, i: usize) -> Option<String> {
        let pooled = self.jobs[i].exclusive.iter().any(|r| r == EARLY_TARGET);
        self.targets[i].clone().or_else(|| pooled.then(|| early_target(0)))
    }

    /// Every target directory under `target/hourly` a run of this layout keeps.
    pub(super) fn live_targets(&self) -> Vec<String> {
        self.targets.iter().flatten().cloned().chain(self.early_targets()).collect()
    }
}

/// An early row building in a private target holds one slot of the bounded early target pool,
/// so a run keeps at most that many such directories however many rows it schedules.
pub(super) fn early_rows(
    units: &Units,
    commands: &[Command],
    jobs: &mut [schedule::Job],
) -> Vec<bool> {
    commands
        .iter()
        .zip(jobs)
        .map(|(command, job)| {
            let early = early_row(units, command, job);
            let private = unit_for(units, command).is_some_and(|u| {
                artifacts::check_key(u).is_some() || u.workspaces.shell_prepare.is_some()
            });
            if early && private {
                job.exclusive.push(EARLY_TARGET.into());
            }
            early
        })
        .collect()
}

/// The directory name of one early target slot, in the digest form pruning manages.
pub(super) fn early_target(slot: usize) -> String {
    crate::tree::digest([EARLY_TARGET.as_bytes(), slot.to_string().as_bytes()])
}
