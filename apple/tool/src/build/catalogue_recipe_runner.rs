use super::*;
use std::{
    cmp::Reverse,
    env::VarError,
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        Mutex,
    },
    thread,
};

/// The Cargo call for one recipe, held to its share of the publisher's jobs.
pub(super) fn cargo(jobs: Option<usize>) -> std::process::Command {
    let mut cargo = crate::tool_command("cargo");
    if let Some(jobs) = jobs {
        cargo.env("CARGO_BUILD_JOBS", jobs.to_string());
    }
    cargo
}

/// The publisher's whole job budget: the machine's cores, or fewer when `CARGO_BUILD_JOBS` says so.
/// A `build.jobs` in a Cargo configuration file is not read; the variable is the way to bound a prebuild.
pub(super) fn job_limit() -> Result<usize> {
    let cores = thread::available_parallelism()
        .map_err(|error| Failure::environment(format!("cannot count Apple build cores: {error}")))?
        .get();
    match std::env::var("CARGO_BUILD_JOBS") {
        Ok(value) => jobs_for(cores, &value),
        Err(VarError::NotPresent) => Ok(cores),
        Err(VarError::NotUnicode(_)) => Err(invalid_jobs()),
    }
}

pub(super) fn jobs_for(cores: usize, value: &str) -> Result<usize> {
    if value == "default" {
        return Ok(cores);
    }
    match value.parse::<i32>() {
        Ok(jobs) if jobs > 0 => Ok(cores.min(jobs as usize)),
        Ok(jobs) if jobs < 0 => Ok(cores.saturating_sub(jobs.unsigned_abs() as usize).max(1)),
        _ => Err(invalid_jobs()),
    }
}

fn invalid_jobs() -> Failure {
    Failure::environment("set CARGO_BUILD_JOBS to a nonzero integer or default")
}

pub(super) fn run<T: Send>(
    entries: &[Entry],
    jobs: usize,
    execute: impl Fn(&Entry, usize) -> Result<T> + Sync,
) -> Result<Vec<T>> {
    if jobs == 1 || entries.len() <= 1 {
        return entries.iter().map(|entry| execute(entry, jobs)).collect();
    }
    let mut by_directory = BTreeMap::new();
    let mut groups = Vec::<Vec<&Entry>>::new();
    for entry in entries {
        let index = *by_directory
            .entry(entry.recipe_directory()?)
            .or_insert_with(|| {
                groups.push(Vec::new());
                groups.len() - 1
            });
        groups[index].push(entry);
    }
    if groups.len() == 1 {
        return entries.iter().map(|entry| execute(entry, jobs)).collect();
    }
    // Cargo serializes calls into one target directory. Its fingerprints can reuse
    // dependencies there, so keep those calls in their declared order.
    groups.sort_by_key(|group| Reverse(group.len()));
    let workers = jobs.min(groups.len());
    let pending = Mutex::new(groups.into_iter());
    let failed = AtomicBool::new(false);
    thread::scope(|scope| {
        let threads: Vec<_> = (0..workers)
            .map(|worker| {
                let jobs = jobs / workers + usize::from(worker < jobs % workers);
                let (pending, failed, execute) = (&pending, &failed, &execute);
                scope.spawn(move || -> Result<Vec<T>> {
                    let mut results = Vec::new();
                    loop {
                        let Some(group) = pending.lock().unwrap().next() else {
                            return Ok(results);
                        };
                        for entry in group {
                            if failed.load(Relaxed) {
                                return Ok(results);
                            }
                            execute(entry, jobs)
                                .map(|result| results.push(result))
                                .inspect_err(|_| failed.store(true, Relaxed))?;
                        }
                    }
                })
            })
            .collect();
        let mut results = Vec::new();
        for worker in threads {
            results.extend(worker.join().unwrap()?);
        }
        Ok(results)
    })
}
