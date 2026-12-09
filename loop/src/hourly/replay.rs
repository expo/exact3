use super::layout::early_rows;
use super::{artifact_key, compilation_job, jobs_with_timings, product_phase, unit_for};
use super::{schedule, timings, Command};
use crate::units::Units;
use crate::work::Work;

pub(super) type Run = (usize, f64, f64);
pub(super) const WORKERS: usize = 18;

pub(super) fn estimate(
    units: &Units,
    commands: &[Command],
    recorded: &timings::Timings,
    jobs: &[schedule::Job],
) -> Result<f64, String> {
    let fallback: Vec<_> = jobs
        .iter()
        .map(|job| timings::Timing {
            command: String::new(),
            build_prepare: None,
            seconds: job.seconds,
            build_seconds: 0.0,
            evidence: timings::Evidence::Apportioned,
        })
        .collect();
    let rows: Vec<_> = commands
        .iter()
        .zip(&fallback)
        .map(|(command, fallback)| {
            recorded
                .get(timings::identity(command.command.as_str(), unit_for(units, command)))
                .unwrap_or(fallback)
        })
        .collect();
    let (early, [cold, _]) = Projection::from_record(units, commands, recorded, &rows);
    simulate(&cold.jobs, &cold.durations(true), &early, &Work::default(), |_| {})
}

pub(super) fn simulate(
    jobs: &[schedule::Job],
    durations: &[f64],
    early: &[bool],
    work: &Work,
    record: impl FnMut(Run),
) -> Result<f64, String> {
    let rows = jobs.len() as u64;
    let edges = jobs.iter().map(|job| job.after.len() as u64).sum::<u64>();
    // Each waiting row can be probed at most twice per row ahead of it, including
    // the synthetic compilation. Each probe can check eligibility and admission.
    let limit = rows.saturating_mul(rows.saturating_add(edges)).saturating_mul(2).min(u64::MAX - 1);
    let mut visits = Visits { used: 0, limit };
    let reading = run_schedule(jobs, durations, early, work, &mut visits, record);
    work.add(|counts| counts.replay_admission_visits += visits.used);
    reading.ok_or_else(|| {
        if visits.exceeded() {
            format!("{} admission visits exceed the {limit} visit limit; repair the replay admission scan", visits.used)
        } else {
            "no job can start; repair the replay prerequisites or resource limits".into()
        }
    })
}

struct Visits {
    used: u64,
    limit: u64,
}

impl Visits {
    fn probe(&mut self) -> bool {
        self.used += 1;
        !self.exceeded()
    }

    fn exceeded(&self) -> bool {
        self.used > self.limit
    }
}

fn run_schedule(
    jobs: &[schedule::Job],
    durations: &[f64],
    early: &[bool],
    _work: &Work,
    visits: &mut Visits,
    mut record: impl FnMut(Run),
) -> Option<f64> {
    #[cfg(not(test))]
    let (workers, seed_excess) = (WORKERS, false);
    #[cfg(test)]
    let (workers, seed_excess) = (_work.replay_workers.unwrap_or(WORKERS), _work.seed_replay_scans);
    let compilation = jobs.len() - 1;
    let compile = durations[compilation];
    let mut pending: Vec<_> = (0..compilation).collect();
    let mut active = vec![(compilation, compile)];
    record((compilation, 0.0, compile));
    let mut completed = vec![false; jobs.len()];
    let mut eligible = Vec::with_capacity(compilation);
    let mut indices = Vec::with_capacity(workers);
    let mut now = 0.0;
    while !pending.is_empty() || !active.is_empty() {
        while active.len() < workers {
            let building = !completed[compilation];
            eligible.clear();
            for &i in &pending {
                if !visits.probe() {
                    return None;
                }
                if (early[i] || !building)
                    && jobs[i]
                        .after
                        .iter()
                        .all(|&p| visits.probe() && completed.get(p) == Some(&true))
                {
                    eligible.push(i);
                }
                if visits.exceeded() {
                    return None;
                }
            }
            indices.clear();
            indices.extend(active.iter().map(|r| r.0));
            let next =
                schedule::next_counted(jobs, &eligible, &indices, seed_excess, || visits.probe());
            if visits.exceeded() {
                return None;
            }
            let Some(i) = next else { break };
            pending.retain(|&j| j != i);
            let end = now + durations[i];
            record((i, now, end));
            active.push((i, end));
        }
        now = active.iter().map(|r| r.1).min_by(f64::total_cmp)?;
        for &(i, end) in &active {
            completed[i] |= end <= now;
        }
        active.retain(|r| r.1 > now);
    }
    Some(now)
}

pub(super) struct Projection {
    pub jobs: Vec<schedule::Job>,
    seconds: Vec<f64>,
    compile: f64,
}

impl Projection {
    pub(super) fn from_record(
        units: &Units,
        commands: &[Command],
        timings: &timings::Timings,
        rows: &[&timings::Timing],
    ) -> (Vec<bool>, [Self; 2]) {
        let mut jobs = jobs_with_timings(units, commands, timings);
        let early = early_rows(units, commands, &mut jobs);
        let mut seconds = Vec::with_capacity(jobs.len());
        let (mut compile, mut measured_compile) = (0.0, 0.0);
        for (((command, job), timing), &starts_early) in
            commands.iter().zip(&mut jobs).zip(rows).zip(&early)
        {
            let unit = unit_for(units, command);
            if !starts_early
                && !unit.is_some_and(|u| product_phase(u) || u.workspaces.check.is_some())
                && artifact_key(unit, unit.map_or(command.command.as_str(), |u| &u.check)).is_some()
            {
                job.reads.push("build-directory".into());
            }
            let in_compile = !starts_early && unit.is_none_or(|u| u.build_prepare.is_none());
            if in_compile {
                compile += timing.build_seconds;
                if timing.evidence == timings::Evidence::Measured {
                    measured_compile += timing.build_seconds;
                }
            }
            // Warm tool exports subdivide work already inside other recorded commands.
            let runtime = if unit.is_some_and(|u| u.warm) {
                0.0
            } else {
                timing.seconds + if in_compile { 0.0 } else { timing.build_seconds }
            };
            seconds.push(runtime);
        }
        let compilation = compilation_job(units, commands, &jobs, &early);
        jobs.push(schedule::Job {
            #[cfg(test)]
            command: "shared Cargo compilation".into(),
            ..compilation
        });
        let mut measured =
            Self { jobs: jobs.clone(), seconds: seconds.clone(), compile: measured_compile };
        for (i, timing) in rows.iter().enumerate() {
            if timing.evidence == timings::Evidence::Apportioned {
                measured.jobs[i].seconds = 0.0;
                measured.seconds[i] = 0.0;
            }
        }
        (early, [Self { jobs, seconds, compile }, measured])
    }

    pub(super) fn durations(&self, cold: bool) -> Vec<f64> {
        let mut seconds = self.seconds.clone();
        seconds.push(if cold { self.compile } else { 0.0 });
        seconds
    }

    pub(super) fn shared_writers(&self) -> impl Iterator<Item = &schedule::Job> {
        self.jobs[..self.seconds.len()]
            .iter()
            .filter(|job| job.exclusive.iter().any(|resource| resource == "build-directory"))
    }

    pub(super) fn overrun(
        &self,
        early: &[bool],
        section: &str,
        limit: usize,
        work: &Work,
    ) -> Option<String> {
        let mut peak = (0.0, "warm");
        for (cold, temperature) in [(false, "warm"), (true, "cold")] {
            match simulate(&self.jobs, &self.durations(cold), early, work, |_| {}) {
                Ok(reading) if reading >= peak.0 => peak = (reading, temperature),
                Ok(_) => {}
                Err(reason) => return Some(format!("[{section}] {temperature} replay: {reason}")),
            }
        }
        let (reading, temperature) = peak;
        (reading > limit as f64).then(|| {
            let growth = reading.ceil() as usize - limit;
            format!(
                "[{section}] {temperature} replay reads {reading:.3} s above the {limit} s ceiling; append [{growth}, \"Name the rows that extend the critical path\"] to [{section}].grow"
            )
        })
    }
}
