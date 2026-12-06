use super::{
    admitted_preparation, artifact_key, defects, failure_log, record_error, replay,
    shared_preparation, timings, unit_for, Command, Dispatch,
};
use crate::{
    process::Output,
    units::{Unit, Units},
};
use serde::{Deserialize, Serialize};
use std::{
    path::Path,
    time::{Duration, Instant},
};

pub(super) const HELPER_LIMIT: Duration = Duration::from_secs(30);

impl Dispatch {
    pub(super) fn announce(&self, units: &Units, commands: &[Command]) {
        let mut phases = Duration::ZERO;
        let mut helpers = HELPER_LIMIT; // Read the load after dispatch.
        for ((command, limits), &early) in commands.iter().zip(&self.limits).zip(&self.early) {
            let unit = unit_for(units, command);
            let check = unit.map_or(command.command.as_str(), |u| u.check.as_str());
            let shared = shared_preparation(unit, early);
            let admitted = admitted_preparation(unit, early);
            phases += limits.run;
            if admitted
                || shared
                    && (unit.is_some_and(|u| !u.requires.is_empty())
                        || artifact_key(unit, check).is_some())
            {
                phases += limits.prepare;
            }
            // Resolve Cargo once, plus two source inventories per phase.
            helpers += HELPER_LIMIT * (3 + 2 * u32::from(shared || admitted));
        }
        let bound = (phases + helpers).as_secs_f64().ceil();
        let estimate = match replay::estimate(units, commands, &self.recorded, &self.jobs) {
            Ok(seconds) => format!("{seconds:.3} s ({} workers)", replay::WORKERS),
            Err(reason) => format!("unavailable ({reason})"),
        };
        eprintln!(
            "{}: dispatch deadline bound {bound:.0} s ({:.0} s for commands plus helper waits); cold replay estimate {estimate}",
            self.label, phases.as_secs_f64().ceil(),
        );
    }
}

#[derive(Clone, Copy)]
pub(super) struct Limits {
    pub prepare: Duration,
    pub run: Duration,
}

impl Limits {
    pub(super) fn for_row(
        command: &Command,
        unit: Option<&Unit>,
        recorded: &timings::Timings,
    ) -> Self {
        let timing = recorded.get(timings::identity(command.command.as_str(), unit));
        let measured = timing.filter(|t| t.evidence == timings::Evidence::Measured);
        let estimate = unit
            .and_then(|u| u.hourly_seconds)
            .unwrap_or_default()
            .max(measured.map_or(0.0, |t| t.seconds));
        let scaled =
            |seconds: f64| Duration::from_secs_f64(4.0 * seconds.min(timings::MAX_PHASE_SECONDS));
        // A deadline ends a hang. It is no budget: beside the tier's other workers a check
        // has taken twelve times its quiet reading.
        let floor = Duration::from_secs(60 * 60);
        let mut run = scaled(estimate).max(floor);
        let mut prepare = scaled(measured.map_or(0.0, |t| t.build_seconds)).max(floor);
        let cold_catalogue = Duration::from_secs(90 * 60);
        if unit.is_some_and(|u| u.publishes.is_some()) {
            run = run.max(cold_catalogue);
        }
        if unit.is_some_and(|u| u.exclusive.iter().any(|r| r == "build:apple-catalogue")) {
            prepare = prepare.max(cold_catalogue);
        }
        Self { prepare, run }
    }

    pub(super) fn for_dispatch(
        root: &Path,
        units: &Units,
        command: &Command,
        unit: Option<&Unit>,
        recorded: &timings::Timings,
    ) -> Self {
        let mut limits = Self::for_row(command, unit, recorded);
        if let Some(platform) = unit
            .and_then(|u| u.id.strip_prefix("defects-"))
            .filter(|platform| defects::PLATFORMS.contains(platform))
        {
            if let Some(allowance) = defects::wrapper_run_allowance(root, units, platform, recorded)
            {
                limits.run = limits.run.max(allowance);
            }
        }
        limits
    }

    pub(super) fn for_all(
        root: &Path,
        units: &Units,
        commands: &[Command],
        recorded: &timings::Timings,
    ) -> Vec<Self> {
        commands
            .iter()
            .map(|command| {
                Self::for_dispatch(root, units, command, unit_for(units, command), recorded)
            })
            .collect()
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Timeout {
    pub phase: Phase,
    pub deadline_seconds: f64,
    pub elapsed_seconds: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Phase {
    Preparation,
    Run,
}

pub(super) enum PhaseError {
    Failure(String, Option<String>),
    TimedOut(String, &'static str),
}

impl PhaseError {
    pub(super) fn failed_output(log: String, prefix: &str) -> Self {
        Self::Failure(failure_log(&log, prefix), Some(log))
    }

    pub(super) fn output(output: Output) -> Result<Output, Self> {
        if output.timed_out {
            Err(Self::TimedOut(output.log, ""))
        } else {
            Ok(output)
        }
    }

    pub(super) fn interrupted(&self) -> bool {
        matches!(self, Self::Failure(reason, _) if reason.starts_with("interrupted"))
    }
}

impl From<String> for PhaseError {
    fn from(reason: String) -> Self {
        if reason.starts_with("budget-exceeded:") {
            Self::TimedOut(reason, "")
        } else {
            Self::Failure(reason, None)
        }
    }
}

impl From<&str> for PhaseError {
    fn from(reason: &str) -> Self {
        Self::from(reason.to_owned())
    }
}

#[derive(Clone, Copy)]
pub(super) struct Deadline {
    began: Instant,
    allowance: Duration,
}

impl Deadline {
    pub(super) fn new(began: Instant, allowance: Duration) -> Self {
        Self { began, allowance }
    }

    pub(super) fn end(self) -> Instant {
        self.began + self.allowance
    }

    pub(super) fn record_failure(
        self,
        command: &mut Command,
        phase: Phase,
        error: PhaseError,
    ) -> bool {
        match error {
            PhaseError::Failure(reason, log) => {
                if let Some(log) = log {
                    command.capture.save(&log);
                }
                record_error(command, reason)
            }
            PhaseError::TimedOut(log, prefix) => {
                command.status = "timed-out".into();
                command.exit_code = None;
                command.budget_judged = false;
                command.timeout = Some(Timeout {
                    phase,
                    deadline_seconds: self.allowance.as_secs_f64(),
                    elapsed_seconds: self.began.elapsed().as_secs_f64(),
                });
                command.log_tail = Some(failure_log(&log, prefix));
                command.capture.save(&log);
                false
            }
        }
    }
}

pub(super) fn setting(
    name: &str,
    default: impl FnOnce() -> Result<usize, String>,
) -> Result<usize, String> {
    match std::env::var(name) {
        Ok(value) => value
            .parse::<usize>()
            .ok()
            .filter(|v| *v > 0)
            .ok_or_else(|| format!("{name} needs a positive integer")),
        Err(std::env::VarError::NotPresent) => default(),
        Err(e) => Err(format!("{name}: {e}")),
    }
}
