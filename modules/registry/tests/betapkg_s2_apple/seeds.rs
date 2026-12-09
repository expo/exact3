//! The probes and seeds, by package group; each group's file holds its packages' tables.

use crate::harness::{Probe, Seed};

#[path = "identity.rs"]
mod identity;
#[path = "surfaces.rs"]
mod surfaces;
#[path = "system.rs"]
mod system;

/// Every probe and every seed, when no filter is set.
pub const PROBE_COUNT: usize = 16;
pub const SEED_COUNT: usize = 77;

const FILTER: &str = "EXACT_BETAPKG_APPLE_PROBES";

/// The probe names `EXACT_BETAPKG_APPLE_PROBES` lists (comma-separated) while a probe is being
/// written, or `None` when it is unset. A set filter that names no probe is refused.
fn filter() -> Option<Vec<String>> {
    let names = std::env::var(FILTER).ok()?;
    let names: Vec<String> = names
        .split(',')
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .map(String::from)
        .collect();
    let all = all_probes();
    let unknown: Vec<&String> = names
        .iter()
        .filter(|n| !all.iter().any(|p| p.name == n.as_str()))
        .collect();
    assert!(
        !names.is_empty() && unknown.is_empty(),
        "{FILTER} names no probe {unknown:?}; unset it to run all {PROBE_COUNT}"
    );
    Some(names)
}

/// Every probe, unconditionally (the daily qualification entry point runs all 16).
pub fn all_probes() -> Vec<&'static Probe> {
    [identity::PROBES, surfaces::PROBES, system::PROBES]
        .into_iter()
        .flatten()
        .collect()
}

/// Every seed, unconditionally (the daily qualification entry point runs all 77).
pub fn all_seeds() -> Vec<&'static Seed> {
    [identity::SEEDS, surfaces::SEEDS, system::SEEDS]
        .into_iter()
        .flatten()
        .collect()
}

/// Every probe, or the filter's (for local development only); never none.
#[allow(dead_code)]
pub fn probes() -> Vec<&'static Probe> {
    let all = all_probes();
    let Some(names) = filter() else {
        assert_eq!(all.len(), PROBE_COUNT, "the probe tables changed size");
        return all;
    };
    all.into_iter()
        .filter(|p| names.iter().any(|n| n == p.name))
        .collect()
}

/// Every seed, or the seeds of the filter's probes (for local development only); never none.
#[allow(dead_code)]
pub fn seeds() -> Vec<&'static Seed> {
    let all = all_seeds();
    let Some(names) = filter() else {
        assert_eq!(all.len(), SEED_COUNT, "the seed tables changed size");
        return all;
    };
    let chosen: Vec<&Seed> = all
        .into_iter()
        .filter(|s| names.iter().any(|n| n == s.probe))
        .collect();
    assert!(!chosen.is_empty(), "{FILTER}={names:?} selects no seed");
    chosen
}

/// The probe a seed runs against.
pub fn probe_of(seed: &Seed) -> &'static Probe {
    all_probes()
        .into_iter()
        .find(|p| p.name == seed.probe)
        .unwrap_or_else(|| panic!("{}: no probe {}", seed.tag, seed.probe))
}

#[test]
fn every_seed_names_a_probe_and_the_tables_hold_their_counts() {
    assert_eq!(all_probes().len(), PROBE_COUNT);
    assert_eq!(all_seeds().len(), SEED_COUNT);
    for seed in all_seeds() {
        probe_of(seed);
    }
    let mut tags: Vec<&str> = all_seeds().iter().map(|s| s.tag).collect();
    tags.sort_unstable();
    tags.dedup();
    assert_eq!(tags.len(), SEED_COUNT, "two seeds share a tag");
}
