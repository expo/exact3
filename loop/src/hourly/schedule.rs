//! Admission is longest first; exclusive resources, pooled resources and quiet rows bound
//! overlap.
use crate::units::Unit;
use std::collections::BTreeMap;

pub(super) fn publisher_dependencies<'a>(
    rows: impl Iterator<Item = Option<&'a Unit>> + Clone,
) -> Vec<Vec<usize>> {
    let publishers: BTreeMap<_, _> = rows
        .clone()
        .enumerate()
        .filter_map(|(i, unit)| Some((unit?.publishes.as_deref()?, i)))
        .collect();
    rows.map(|unit| {
        unit.into_iter().flat_map(|u| &u.prebuilt).map(|name| publishers[name.as_str()]).collect()
    })
    .collect()
}

#[derive(Clone)]
pub(super) struct Job {
    #[cfg(test)]
    pub command: String,
    pub seconds: f64,
    pub exclusive: Vec<String>,
    pub quiet: bool,
    pub reads: Vec<String>,
    pub after: Vec<usize>,
    pub publishes: bool,
    pub simulator_slots: usize,
    pub pools: Pools,
}

/// The private Cargo target directories early rows build in, one row at a time each.
pub(crate) const EARLY_TARGET: &str = "early-target";
pub(super) const EARLY_TARGETS: usize = 4;

/// Resources several rows hold at once, up to a limit: devices, browsers and early targets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Pools {
    pub simulator: usize,
    pub browser: usize,
    pub early_target: usize,
}

impl Default for Pools {
    fn default() -> Self {
        Self {
            simulator: default_simulators(),
            browser: default_browsers(),
            early_target: EARLY_TARGETS,
        }
    }
}

impl Pools {
    pub(super) fn limit(&self, resource: &str) -> Option<usize> {
        match resource {
            "simulator" => Some(self.simulator),
            "browser" => Some(self.browser),
            EARLY_TARGET => Some(self.early_target),
            _ => None,
        }
    }
}

impl Job {
    pub(super) fn reserved_simulator_slots(&self) -> Option<usize> {
        self.exclusive.iter().any(|r| r == "simulator").then_some(self.simulator_slots)
    }

    /// The share of a pooled resource this row holds; one unless it owns several devices.
    pub(super) fn slots(&self, resource: &str) -> usize {
        if resource == "simulator" {
            self.simulator_slots
        } else {
            1
        }
    }
}

impl Default for Job {
    fn default() -> Self {
        Self {
            #[cfg(test)]
            command: String::new(),
            seconds: 0.0,
            exclusive: vec![],
            reads: vec![],
            after: vec![],
            publishes: false,
            simulator_slots: one_simulator(),
            quiet: false,
            pools: Pools::default(),
        }
    }
}
pub(crate) fn default_simulators() -> usize {
    2
}

pub(crate) fn default_browsers() -> usize {
    4
}

fn one_simulator() -> usize {
    1
}

#[cfg(test)]
pub(super) fn next(jobs: &[Job], pending: &[usize], active: &[usize]) -> Option<usize> {
    next_counted(jobs, pending, active, false, || true)
}
pub(super) fn next_counted(
    jobs: &[Job],
    pending: &[usize],
    active: &[usize],
    _seed_excess: bool,
    mut visit: impl FnMut() -> bool,
) -> Option<usize> {
    let alone = |i: usize| jobs[i].quiet || jobs[i].exclusive.iter().any(|r| r == "checkout");
    if active.iter().any(|&i| alone(i)) {
        return None;
    }
    let mut cancelled = false;
    let mut probe = || {
        cancelled = !visit();
        !cancelled
    };
    let selected = pending
        .iter()
        .copied()
        .take_while(|_| {
            if !probe() {
                return false;
            }
            #[cfg(debug_assertions)]
            if _seed_excess {
                for _ in 0..100 {
                    for job in jobs {
                        if !probe() {
                            return false;
                        }
                        std::hint::black_box(job);
                    }
                }
            }
            true
        })
        .filter(|&i| {
            (!alone(i) || active.is_empty())
                && active.iter().all(|&j| {
                    !jobs[i].exclusive.iter().any(|r| jobs[j].reads.contains(r))
                        && !jobs[j].exclusive.iter().any(|r| jobs[i].reads.contains(r))
                })
                && jobs[i].exclusive.iter().all(|r| {
                    let holders = active.iter().filter(|&&j| jobs[j].exclusive.contains(r));
                    match jobs[i].pools.limit(r) {
                        Some(limit) => {
                            jobs[i].slots(r) + holders.map(|&j| jobs[j].slots(r)).sum::<usize>()
                                <= limit
                        }
                        None => holders.count() == 0,
                    }
                })
        })
        .max_by(|&a, &b| {
            jobs[a]
                .publishes
                .cmp(&jobs[b].publishes)
                .then_with(|| jobs[a].seconds.total_cmp(&jobs[b].seconds))
                .then_with(|| b.cmp(&a))
        });
    if cancelled {
        None
    } else {
        selected
    }
}

#[cfg(test)]
#[path = "schedule_tests.rs"]
pub(crate) mod checks;
