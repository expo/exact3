use super::super::super::{self as hourly, schedule, Command};
use crate::hourly::timings::HOSTS;
use crate::units::{Platform, Units};
use std::collections::BTreeSet;

use crate::hourly::replay::{simulate, Projection, Run};
use crate::hourly::schedule::{EARLY_TARGET, EARLY_TARGETS};
use crate::hourly::timings::{Evidence, Timing, Timings, FILE, RECORD_PATHS};
use crate::pieces::{REPLAY, REPLAY_PATHS};
use crate::work::Work;

const FOLD_MARGIN_SECONDS: f64 = 60.0;

fn replay(jobs: &[schedule::Job], durations: &[f64], early: &[bool]) -> Vec<Run> {
    let work = Work::default();
    let mut runs = Vec::with_capacity(jobs.len());
    simulate(jobs, durations, early, &work, |run| runs.push(run)).unwrap();
    #[cfg(debug_assertions)]
    println!("REPLAY_WORK rows={} visits={}", jobs.len(), work.counts().replay_admission_visits);
    runs
}

#[test]
#[cfg(debug_assertions)]
fn replay_admission_bounds_candidate_visits() {
    for rows in [8, 64] {
        let real = rows - 1;
        let job = schedule::Job {
            exclusive: vec!["fixture".into()],
            after: vec![real],
            ..Default::default()
        };
        let mut jobs = vec![job; real];
        jobs.push(schedule::Job::default());
        let durations = vec![1.0; rows];
        let early = vec![true; rows];
        let work = Work::default();
        let mut admitted = 0;
        let start = std::time::Instant::now();
        assert_eq!(simulate(&jobs, &durations, &early, &work, |_| admitted += 1), Ok(rows as f64));
        let elapsed = start.elapsed().as_micros();
        assert_eq!(admitted, rows);
        let visits = work.counts().replay_admission_visits;
        let limit = (2 * rows * (rows + real)) as u64;
        // Compilation initially blocks every prerequisite. Serial admission
        // then checks eligibility, the prerequisite and ownership on each probe.
        assert_eq!(visits, (2 * real + 3 * real * real) as u64);
        assert!(visits <= limit);

        let mut seed = Work::default();
        seed.seed_replay_scans = true;
        let mut seeded_admissions = 0;
        let start = std::time::Instant::now();
        let reason =
            simulate(&jobs, &durations, &early, &seed, |_| seeded_admissions += 1).unwrap_err();
        let seed_elapsed = start.elapsed().as_micros();
        let refused = seed.counts().replay_admission_visits;
        assert_eq!(seeded_admissions, 1, "only synthetic compilation was admitted");
        assert_eq!(refused, limit + 1);
        assert!(
            reason.contains(&format!("{refused} admission visits exceed the {limit} visit limit")),
            "{reason}"
        );
        println!(
            "REPLAY_ADMISSION rows={rows} edges={real} visits={visits} limit={limit} refused={refused} elapsed_us={elapsed} seed_us={seed_elapsed}"
        );
    }
}

#[test]
fn replay_refuses_an_unsatisfiable_prerequisite_list() {
    let waiting = schedule::Job { after: vec![0], ..Default::default() };
    let jobs = [waiting, schedule::Job::default()];
    let reason = simulate(&jobs, &[1.0, 1.0], &[true], &Work::default(), |_| {}).unwrap_err();
    assert!(reason.contains("no job can start; repair the replay prerequisites"), "{reason}");
}

fn finish(runs: &[Run]) -> f64 {
    runs.iter().map(|r| r.2).max_by(f64::total_cmp).unwrap()
}

fn accepts(
    jobs: &[schedule::Job],
    durations: &[f64],
    runs: &[Run],
    early: &[bool],
    ceiling: f64,
) -> bool {
    let candidates: Vec<_> =
        early.iter().enumerate().filter(|(_, e)| **e).map(|(i, _)| i).collect();
    schedule::next(jobs, &candidates, &[jobs.len() - 1]).is_some()
        && runs.len() == jobs.len()
        && (0..jobs.len()).all(|i| runs.iter().filter(|r| r.0 == i).count() == 1)
        && runs.iter().all(|&(i, start, end)| {
            end <= ceiling
                && (end - start - durations[i]).abs() < 0.000001
                && end >= start
                && jobs[i].after.iter().all(|p| runs.iter().any(|r| r.0 == *p && r.2 <= start))
                && runs.iter().all(|&(j, a, b)| {
                    i == j
                        || start >= b
                        || a >= end
                        || !jobs[i].quiet
                            && !jobs[j].quiet
                            && !jobs[i].exclusive.iter().any(|r| jobs[j].reads.contains(r))
                            && !jobs[j].exclusive.iter().any(|r| jobs[i].reads.contains(r))
                            && !jobs[i].exclusive.iter().any(|r| r == "checkout")
                            && !jobs[j].exclusive.iter().any(|r| r == "checkout")
                })
                && jobs[i].exclusive.iter().all(|resource| {
                    runs.iter()
                        .filter(|&&(j, a, b)| {
                            a <= start && start < b && jobs[j].exclusive.contains(resource)
                        })
                        .map(|&(j, _, _)| jobs[j].slots(resource))
                        .sum::<usize>()
                        <= jobs[i].pools.limit(resource).unwrap_or(1)
                })
        })
}

fn simulator_chain(jobs: &[schedule::Job], durations: &[f64]) -> (f64, f64) {
    let (mut jobs, mut durations): (Vec<_>, Vec<_>) = jobs
        .iter()
        .zip(durations)
        .filter(|(job, _)| job.exclusive.iter().any(|r| r == "simulator"))
        .map(|(job, &duration)| {
            let mut job = job.clone();
            job.after.clear();
            (job, duration)
        })
        .unzip();
    let sum = durations.iter().sum();
    jobs.push(schedule::Job::default());
    durations.push(0.0);
    let runs = replay(&jobs, &durations, &vec![true; jobs.len()]);
    (finish(&runs), sum)
}

fn accepts_simulator_chain(jobs: &[schedule::Job], durations: &[f64]) -> Result<(), String> {
    let (chain, sum) = simulator_chain(jobs, durations);
    println!("SIMULATOR_CHAIN chain={chain:.3}s sum={sum:.3}s share={:.2}%", 100.0 * chain / sum);
    if sum > 0.0 && chain <= 0.55 * sum {
        Ok(())
    } else {
        Err(format!("simulator chain {chain:.3}s exceeds 55% of {sum:.3}s"))
    }
}

fn print_critical_paths(jobs: &[schedule::Job], runs: &[Run], durations: &[f64], cold: bool) {
    let mut endpoints: Vec<_> = runs.iter().copied().filter(|r| durations[r.0] > 0.0).collect();
    endpoints.sort_by(|a, b| b.2.total_cmp(&a.2));
    let mut reported = std::collections::BTreeSet::new();
    let mut chains = 0;
    for (last, start, stop) in endpoints {
        if reported.contains(&last) {
            continue;
        }
        let mut current = last;
        let mut end = start;
        let mut chain = vec![(start, stop, durations[last], jobs[last].command.as_str())];
        reported.insert(last);
        while let Some(&(i, start, stop)) = runs
            .iter()
            .filter(|r| (r.2 - end).abs() < 0.000001 && durations[r.0] > 0.0)
            .max_by(|a, b| {
                let blocks = |i: usize| {
                    i == jobs.len() - 1
                        || jobs[i].quiet
                        || jobs[current].quiet
                        || jobs[i].exclusive.iter().any(|resource| {
                            jobs[current].exclusive.contains(resource)
                                || jobs[current].reads.contains(resource)
                        })
                        || jobs[i]
                            .reads
                            .iter()
                            .any(|resource| jobs[current].exclusive.contains(resource))
                };
                blocks(a.0)
                    .cmp(&blocks(b.0))
                    .then_with(|| durations[a.0].total_cmp(&durations[b.0]))
            })
        {
            chain.push((start, stop, durations[i], jobs[i].command.as_str()));
            end = start;
            current = i;
            reported.insert(i);
        }
        chain.reverse();
        println!(
            "CRITICAL_PATH {} {} {stop:.6} {}",
            if cold { "cold" } else { "warm" },
            chains + 1,
            serde_json::to_string(&chain).unwrap()
        );
        chains += 1;
        if chains == 3 {
            break;
        }
    }
}

pub(super) fn acceptance() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let readings = std::env::args().any(|arg| arg == "--nocapture" || arg == "--no-capture");
    acceptance_at(root, readings);
}

fn acceptance_at(root: &std::path::Path, readings: bool) {
    let units = Units::load(root, None).unwrap();
    let (record_path, records) = RECORD_PATHS.read(root).unwrap();
    let (ceiling_path, ceilings) = REPLAY_PATHS.read(root).unwrap();
    check_replay(&units, (record_path, &records), (ceiling_path, &ceilings), readings);
}

/// Linux's live hourly run held the native parts row past an hour in an early target and the
/// link-map row behind the shared build directory. Verify the declared tables pass, then assert
/// each placement regression preserves resource admission while breaching the Linux makespan
/// ceiling against fixed baseline timings.
#[test]
fn seeded_linux_rows_measured_past_the_ceiling_are_refused_back_in_place() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let (record_path, records) = RECORD_PATHS.read(root).unwrap();
    let (ceiling_path, ceilings) = REPLAY_PATHS.read(root).unwrap();
    let mut base_units = Units::load(root, None).unwrap();
    check_replay(&base_units, (record_path, &records), (ceiling_path, &ceilings), false);

    let timings = Timings::parse_at(record_path, &records, || {}).unwrap();
    let [ceiling, _, _] = crate::pieces::replay_bounds(ceiling_path, &ceilings).unwrap();
    let ceiling = ceiling as f64;
    let linux_cold = |units: &Units, extra_shared_seconds: Option<f64>| {
        let commands = hourly::commands_for(units, Platform::Linux);
        let rows: Vec<_> = commands
            .iter()
            .map(|c| {
                let id = hourly::timings::identity(c.command.as_str(), hourly::unit_for(units, c));
                timings.get(id).unwrap()
            })
            .collect();
        let (early, [full, _]) = Projection::from_record(units, &commands, &timings, &rows);
        let mut durations = full.durations(true);
        if let Some(non_link_floor) = extra_shared_seconds {
            // Pin a fixed floor on the non-link-map build-directory chain so the seed fails
            // strictly because link-map joins build-directory, not because unrelated writers
            // stay slow or because the floor alone exceeds the ceiling.
            let other_shared_sum: f64 = full
                .jobs
                .iter()
                .zip(&durations)
                .filter(|(j, _)| {
                    j.exclusive.iter().any(|r| r == "build-directory")
                        && !j.command.contains("exact-core-link")
                })
                .map(|(_, &d)| d)
                .sum();
            if other_shared_sum < non_link_floor {
                let anchor = full
                    .jobs
                    .iter()
                    .position(|j| {
                        j.exclusive.iter().any(|r| r == "build-directory")
                            && !j.command.contains("exact-core-link")
                    })
                    .unwrap();
                durations[anchor] += non_link_floor - other_shared_sum;
            }
        }
        let runs = replay(&full.jobs, &durations, &early);
        assert!(
            accepts(&full.jobs, &durations, &runs, &early, f64::INFINITY),
            "seeded schedule must satisfy resource admission before judging makespan"
        );
        (finish(&runs), accepts(&full.jobs, &durations, &runs, &early, ceiling))
    };

    let (clean_makespan, clean_ok) = linux_cold(&base_units, None);
    assert!(clean_ok && clean_makespan <= ceiling, "clean Linux cold {clean_makespan:.1}s");

    let parts_idx =
        base_units.units.iter().position(|u| u.id == "store-native-parts-daily").unwrap();
    base_units.units[parts_idx].daily = false;
    let (parts_makespan, parts_ok) = linux_cold(&base_units, None);
    base_units.units[parts_idx].daily = true;
    assert!(
        !parts_ok && parts_makespan > ceiling,
        "store-native-parts-daily returned to hourly must exceed {ceiling:.1}s (got {parts_makespan:.1}s)"
    );

    // Confirm a 2,100 s non-link-map build-directory floor alone still passes with link-map
    // off build-directory, then prove returning link-map to build-directory breaches the ceiling.
    let (padded_clean, padded_clean_ok) = linux_cold(&base_units, Some(2_100.0));
    assert!(
        padded_clean_ok && padded_clean <= ceiling,
        "2,100 s non-link-map floor alone must stay <= {ceiling:.1}s (got {padded_clean:.1}s)"
    );
    let link_idx = base_units.units.iter().position(|u| u.id == "core-link-map-hourly").unwrap();
    base_units.units[link_idx].exclusive.push("build-directory".into());
    let (link_makespan, link_ok) = linux_cold(&base_units, Some(2_100.0));
    base_units.units[link_idx].exclusive.pop();
    assert!(
        !link_ok && link_makespan > ceiling,
        "core-link-map-hourly on build-directory must exceed {ceiling:.1}s (got {link_makespan:.1}s)"
    );
}

#[test]
fn timing_paths_replay_names_the_relocated_input_on_parse_errors() {
    let repo = crate::tests::Repo::new();
    let root = repo.directory.path();
    let (record, ceiling) = (RECORD_PATHS.0[1], REPLAY_PATHS.0[1]);
    repo.write(ceiling, "");
    for (text, diagnostic) in [
        ("malformed\n", format!("{record}:1: expected value")),
        ("", format!("{ceiling}#seconds: retain this bound table")),
    ] {
        repo.write(record, text);
        let failure = std::panic::catch_unwind(|| acceptance_at(root, false)).unwrap_err();
        let reason = failure.downcast::<String>().unwrap();
        assert!(reason.contains(&diagnostic), "{reason}");
    }
}

fn check_replay(
    units: &Units,
    (record_path, records): (&str, &str),
    (ceiling_path, ceilings): (&str, &str),
    readings: bool,
) -> BTreeSet<(String, Option<String>)> {
    let every: Vec<Command> = HOSTS
        .into_iter()
        .flat_map(|host| hourly::commands_in(units, host, hourly::Tier::All))
        .collect();
    let collisions = hourly::timings::collisions(units, &every);
    assert!(collisions.is_empty(), "{}", collisions.join("\n"));
    let timings = Timings::parse_at(record_path, records, || {}).unwrap();
    let bounds = crate::pieces::replay_bounds(ceiling_path, ceilings).unwrap();
    let mut seeded = BTreeSet::new();
    let provisional = HOSTS
        .into_iter()
        .flat_map(|host| check_host(units, host, &timings, bounds, readings, &mut seeded))
        .collect();
    // Each pool's over-limit seed runs on a host that fills the pool.
    assert_eq!(seeded, BTreeSet::from(["browser", "early-target", "reader", "simulator"]));
    provisional
}

fn check_host(
    units: &Units,
    host: Platform,
    timings: &Timings,
    [ceiling, writers, measured_ceiling]: [usize; 3],
    readings: bool,
    seeded: &mut BTreeSet<&'static str>,
) -> BTreeSet<(String, Option<String>)> {
    let commands: Vec<Command> = hourly::commands_for(units, host);
    let (ceiling, measured_ceiling) = (ceiling as f64, measured_ceiling as f64);
    let rows: Vec<_> = commands
        .iter()
        .map(|c| {
            let identity = hourly::timings::identity(c.command.as_str(), hourly::unit_for(units, c));
            timings.get(identity).unwrap_or_else(|| {
                panic!("missing replay timing for {identity:?}; run scripts/gate against the revision that changed the declaration")
            })
        })
        .collect();
    let provisional: BTreeSet<_> = rows
        .iter()
        .filter(|t| t.evidence == Evidence::Apportioned)
        .map(|t| (t.command.clone(), t.build_prepare.clone()))
        .collect();
    let (early, [full, measured_only]) = Projection::from_record(units, &commands, timings, &rows);
    let jobs = &full.jobs;
    // The hourly readers of prebuilt caches run on macOS.
    assert!(
        host == Platform::Linux || jobs.iter().any(|j| !j.reads.is_empty()),
        "the real replay must protect readers"
    );
    let shared_writers: Vec<_> = full.shared_writers().map(|j| &j.command).collect();
    assert!(
        shared_writers.len() <= writers,
        "{} shared writers exceed the ceiling of {writers}",
        shared_writers.len()
    );
    if readings {
        println!("APPORTIONED_ROWS {}", serde_json::to_string(&provisional).unwrap());
        println!("SHARED_WRITERS {}", serde_json::to_string(&shared_writers).unwrap());
        println!(
            "SHARED_READERS {}",
            serde_json::to_string(
                &jobs
                    .iter()
                    .filter(|j| !j.reads.is_empty())
                    .map(|j| &j.command)
                    .collect::<Vec<_>>()
            )
            .unwrap()
        );
    }
    for cold in [false, true] {
        let durations = full.durations(cold);
        let compile = durations[rows.len()];
        let runs = replay(jobs, &durations, &early);
        let temperature = if cold { "cold" } else { "warm" };
        let measured_jobs = &measured_only.jobs;
        let measured = measured_only.durations(cold);
        let measured_runs = replay(measured_jobs, &measured, &early);
        // Both time ceilings round up the greater of the warm and cold replays.
        println!("REPLAY_MAKESPAN {host:?} {temperature} {:.6}", finish(&runs));
        println!(
            "MEASURED_REPLAY {host:?} {temperature} {:.6} apportioned={}",
            finish(&measured_runs),
            provisional.len()
        );
        assert!(
            accepts(jobs, &durations, &runs, &early, ceiling),
            "{temperature} replay must satisfy resource admission and the {ceiling:.3}s ceiling"
        );
        assert!(
            accepts(measured_jobs, &measured, &measured_runs, &early, measured_ceiling),
            "measured {temperature} replay must satisfy resource admission and the {measured_ceiling:.3}s ceiling"
        );
        let simulator: Vec<_> = jobs
            .iter()
            .enumerate()
            .filter(|(_, j)| j.exclusive.iter().any(|r| r == "simulator"))
            .take(units.pools.simulator + 1)
            .map(|(i, _)| i)
            .collect();
        // The simulator runs on macOS only.
        assert_eq!(simulator.is_empty(), host == Platform::Linux);
        if !simulator.is_empty() {
            accepts_simulator_chain(measured_jobs, &measured).unwrap();
        }
        let makespan = finish(&runs);
        if ceiling - makespan > FOLD_MARGIN_SECONDS {
            println!("REPLAY_FOLD replay-ceilings.toml {ceiling}s exceeds the {makespan:.3}s reading by more than {FOLD_MARGIN_SECONDS}s");
        }
        assert!(jobs
            .iter()
            .enumerate()
            .all(|(i, j)| early.get(i) != Some(&true)
                || !j.reads.iter().any(|r| r == "build-directory")));
        if !simulator.is_empty() {
            let mut restored = measured_jobs.clone();
            for job in restored.iter_mut().filter(|j| j.exclusive.iter().any(|r| r == "simulator"))
            {
                job.exclusive.push("serial-simulator-builds".into());
            }
            let refusal = accepts_simulator_chain(&restored, &measured).unwrap_err();
            assert!(refusal.contains("exceeds 55%"), "restoring serial build ownership: {refusal}");
        }
        if readings {
            print_critical_paths(jobs, &runs, &durations, cold);
        }
        println!("REAL_REPLAY {host:?} {} rows={} readers={} shared-writers={} early={} compile={compile:.3}s makespan={makespan:.3}s",
            if cold { "cold" } else { "warm" }, rows.len(), jobs.iter().filter(|j| !j.reads.is_empty()).count(),
            shared_writers.len(), early.iter().filter(|&&e| e).count());
        assert!(!accepts(jobs, &durations, &runs[1..], &early, ceiling), "omitted row seed");
        if !simulator.is_empty() {
            assert_eq!(simulator.len(), units.pools.simulator + 1);
            let mut third = runs.clone();
            for row in &mut third {
                if simulator.contains(&row.0) {
                    row.1 = 0.0;
                    row.2 = durations[row.0];
                }
            }
            assert!(
                !accepts(jobs, &durations, &third, &early, ceiling),
                "third simulator holder seed"
            );
            seeded.insert("simulator");
        }
        for (resource, limit) in [("browser", units.pools.browser), (EARLY_TARGET, EARLY_TARGETS)] {
            let holders: Vec<_> = (0..rows.len())
                .filter(|&i| durations[i] > 0.0 && jobs[i].exclusive.iter().any(|r| r == resource))
                .take(limit + 1)
                .collect();
            if holders.len() <= limit {
                continue;
            }
            seeded.insert(if resource == "browser" { "browser" } else { EARLY_TARGET });
            let mut over = runs.clone();
            for row in over.iter_mut().filter(|row| holders.contains(&row.0)) {
                (row.1, row.2) = (0.0, durations[row.0]);
            }
            assert!(
                !accepts(jobs, &durations, &over, &early, ceiling),
                "{resource} over its limit seed"
            );
            println!(
                "POOL_PEAK {temperature} {resource} {} of {limit}",
                peak(jobs, &runs, resource)
            );
        }
        let writers: Vec<_> = jobs
            .iter()
            .enumerate()
            .filter(|(i, job)| {
                durations[*i] > 0.0
                    && job.exclusive.iter().any(|r| r == "build-directory")
                    && job.reads.is_empty()
                    && !job.quiet
            })
            .take(2)
            .map(|(i, _)| i)
            .collect();
        assert_eq!(writers.len(), 2);
        let mut concurrent_writers = runs.clone();
        for row in &mut concurrent_writers {
            if writers.contains(&row.0) {
                row.1 = 0.0;
                row.2 = durations[row.0];
            }
        }
        assert!(
            !accepts(jobs, &durations, &concurrent_writers, &early, ceiling),
            "two writers of build-directory must be refused"
        );
        // The overlap seed runs on a host with a timed reader.
        let reader =
            jobs.iter().enumerate().position(|(i, j)| !j.reads.is_empty() && durations[i] > 0.0);
        if let Some(reader) = reader {
            let writer = jobs
                .iter()
                .enumerate()
                .find(|(i, j)| {
                    *i != reader
                        && j.exclusive.iter().any(|r| r == "build-directory")
                        && durations[*i] > 0.0
                })
                .unwrap()
                .0;
            let mut overlap = runs.clone();
            for row in &mut overlap {
                if row.0 == reader || row.0 == writer {
                    row.1 = 0.0;
                    row.2 = durations[row.0];
                }
            }
            assert!(
                !accepts(jobs, &durations, &overlap, &early, ceiling),
                "reader overlaps writer seed"
            );
            seeded.insert("reader");
        }
        let mut serial = jobs.clone();
        for (i, job) in serial.iter_mut().enumerate() {
            if early.get(i) == Some(&true) || !job.exclusive.is_empty() {
                job.exclusive.push("all-builders".into());
            }
        }
        let serialized = replay(&serial, &durations, &early);
        println!(
            "SERIAL_BUILDERS_SEED {} {:.3}s",
            if cold { "cold" } else { "warm" },
            finish(&serialized)
        );
        assert!(!accepts(&serial, &durations, &serialized, &early, ceiling), "global builder serialization refuses the declared early admission even when makespan is unchanged");
    }
    provisional
}

#[test]
fn replay_records_merge_both_ways() {
    merge_records(false);
}

#[test]
fn replay_refuses_the_old_array_and_restated_scalars_by_path() {
    merge_records(true);
}

fn merge_records(legacy: bool) {
    use std::fs;
    use std::time::Instant;

    let repo = crate::tests::Repo::new();
    let root = repo.directory.path();
    let timing = if legacy { "loop/src/hourly/recorded-additions.json" } else { FILE };
    let ceiling = if legacy { "loop/src/hourly/replay_tests.rs" } else { REPLAY };
    let units = "loop/tables/units.toml";
    let readme = "loop/README.md";
    let checkout = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let attributes = fs::read_to_string(checkout.join(".gitattributes")).unwrap();
    let (path, text) = REPLAY_PATHS.checkout();
    let [base_seconds, base_writers, base_measured] =
        crate::pieces::replay_bounds(path, &text).unwrap();
    repo.write(".gitattributes", if legacy { "pieces.toml merge=union\n" } else { &attributes });
    let row = |branch: &str, tier: &str, seconds: u64, evidence: Evidence| {
        serde_json::json!({
            "command": format!("cargo test -p leaf --lib merge_{tier}_{branch}"),
            "seconds": seconds,
            "build_seconds": 0,
            "evidence": evidence,
        })
        .to_string()
    };
    let first = row("base", "hourly", 0, Evidence::Measured);
    let old_unit =
        |branch: &str| format!("check = 'true # {branch}'\ngate = false\npaths = ['leaf']\n");
    let write = |addition: Option<(&str, u64)>| {
        if legacy {
            let extra = addition.map_or(String::new(), |(b, s)| {
                format!(",\n{}", row(b, "hourly", s, Evidence::Measured))
            });
            repo.write(timing, &format!("[\n{first}{extra}\n]\n"));
            let (branch, seconds) = addition.unwrap_or(("base", 0));
            repo.write(ceiling, &format!("let ceiling = {}.0;\n", 7346 + seconds));
            repo.write(
                units,
                &(old_unit("base") + &addition.map_or(String::new(), |_| old_unit(branch))),
            );
            let readme = root.join(readme);
            fs::write(
                readme,
                format!(
                    "The recorded replay has {} commands and {} shared writers.\n",
                    267 + u64::from(addition.is_some()),
                    100 + seconds
                ),
            )
            .unwrap();
        } else {
            let extra = addition.map_or(String::new(), |(b, s)| {
                let mut records = format!(
                    "{}\n{}\n",
                    row(b, "hourly", s, Evidence::Apportioned),
                    row(b, "blocking", 1, Evidence::Measured)
                );
                if b == "lane" {
                    records.push_str(&row("main", "hourly", 2, Evidence::Measured));
                    records.push('\n');
                }
                records
            });
            repo.write(timing, &format!("{}{extra}", RECORD_PATHS.checkout().1));
            let (seconds, writers) = addition.map_or_else(Default::default, |(b, s)| {
                (format!("  [{}, '{b} duration'],\n", s + 10), format!("  [2, '{b} writers'],\n"))
            });
            repo.write(ceiling, &format!(
                "[seconds]\nceiling = {base_seconds}\ngrow = [\n{seconds}]\n\n[shared_writers]\nceiling = {base_writers}\ngrow = [\n{writers}]\n\n[measured_seconds]\nceiling = {base_measured}\ngrow = []\n"
            ));
            if let Some((branch, measured)) = addition {
                for (tier, blocking) in [("hourly", false), ("blocking", true)] {
                    let price = if blocking {
                        format!("measured_ms = {measured}\nbudget_ms = 100\n")
                    } else {
                        String::new()
                    };
                    repo.write(&format!("loop/tables/units/{branch}-{tier}.toml"), &format!(
                        "check = 'cargo test -p leaf --lib merge_{tier}_{branch}'\ngate = {blocking}\npaths = ['leaf']\n{price}"));
                }
            }
            repo.write(readme, include_str!("../../README.md"));
        }
    };
    write(None);
    repo.commit();
    repo.command(&["git", "branch", "lane"]);
    for (branch, seconds) in [("main", 2), ("lane", 3)] {
        repo.command(&["git", "checkout", "-q", branch]);
        write(Some((branch, seconds)));
        repo.commit();
    }
    let git = |args: &[&str]| {
        let mut cmd = crate::test_environment::command_in("git", root);
        cmd.args(args).env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_NOSYSTEM", "1");
        crate::process::program(cmd, Instant::now() + crate::tests::FIXTURE_WAIT).unwrap()
    };
    let queue = git(&["merge-tree", "--write-tree", "lane", "main"]);
    let merge = git(&["-c", "commit.gpgsign=false", "merge", "--no-edit", "main"]);
    if legacy {
        for result in [queue, merge] {
            assert!(!result.success, "old records merged unexpectedly");
            for path in [timing, ceiling, units, readme] {
                assert!(
                    result.log.contains(&format!("Merge conflict in {path}")),
                    "missing conflict for {path}: {}",
                    result.log
                );
            }
        }
        return;
    }
    assert!(queue.success && merge.success, "queue: {}\nmerge: {}", queue.log, merge.log);
    let merged = git(&["rev-parse", "HEAD^{tree}"]);
    assert_eq!(queue.log.trim(), merged.log.trim(), "the merges must produce the same tree");
    let mut actual = Units::load(checkout, None).unwrap();
    let fixture = Units::load(root, None).unwrap();
    let rows: Vec<_> = fixture
        .units
        .into_iter()
        .filter(|unit| unit.check.starts_with("cargo test -p leaf --lib merge_"))
        .collect();
    assert_eq!(rows.len(), 4);
    assert_eq!(rows.iter().filter(|row| !row.gate()).count(), 2);
    assert_eq!(rows.iter().filter(|row| row.gate()).map(|row| row.price()).sum::<u64>(), 5);
    assert_eq!(rows.iter().filter_map(|row| row.budget_ms).sum::<u64>(), 200);
    actual.units.extend(rows);
    let ceilings = fs::read_to_string(root.join(ceiling)).unwrap();
    let [seconds, writers, _] = crate::pieces::replay_bounds(ceiling, &ceilings).unwrap();
    assert_eq!((seconds, writers), (base_seconds + 25, base_writers + 4));
    let records = fs::read_to_string(root.join(timing)).unwrap();
    let provisional = check_replay(&actual, (timing, &records), (ceiling, &ceilings), false);
    let fixture_rows: Vec<_> = provisional
        .into_iter()
        .filter(|(command, _)| command.starts_with("cargo test -p leaf --lib merge_"))
        .collect();
    assert_eq!(fixture_rows, [("cargo test -p leaf --lib merge_hourly_lane".into(), None)]);
}

#[test]
fn replay_timing_index_bounds_work_and_keeps_the_last_reading_of_each_kind() {
    use std::time::Instant;
    for retained in [8, 64] {
        let start = Instant::now();
        let mut rows: Vec<_> = (0..retained)
            .map(|i| format!(r#"{{"command":"test {i}","seconds":1,"build_seconds":2}}"#))
            .collect();
        let replacement = r#"{"command":"test 0","seconds":5,"build_seconds":1}"#;
        let mut visits = 0;
        let timings = Timings::parse(&rows.join("\n"), || visits += 1).unwrap();
        assert_eq!(timings.values().count(), retained);
        assert_eq!(visits, retained);
        let again = Timings::parse(&format!("{}\n{replacement}", rows.join("\n")), || {}).unwrap();
        let chosen = again.get(("test 0", None)).unwrap();
        assert_eq!((chosen.seconds, again.values().count()), (5.0, retained));
        let mut repeated = 0;
        for _ in 0..2 {
            Timings::parse(&rows.join("\n"), || repeated += 1).unwrap();
        }
        assert_ne!(repeated, retained, "rebuilding the index repeats work");
        rows[0] = replacement.into();
        let timings = Timings::parse(&rows.join("\n"), || {}).unwrap();
        let chosen = timings.get(("test 0", None)).unwrap();
        assert_eq!((chosen.seconds, chosen.build_seconds), (5.0, 1.0));
        let provisional =
            r#"{"command":"test 0","seconds":9,"build_seconds":0,"evidence":"apportioned"}"#;
        rows[0] = provisional.into();
        let draft = rows.join("\n");
        for merged in [format!("{draft}\n{replacement}"), format!("{replacement}\n{draft}")] {
            let measured = Timings::parse(&merged, || {}).unwrap();
            let chosen = measured.get(("test 0", None)).unwrap();
            assert!(chosen.evidence == Evidence::Measured);
            assert_eq!((chosen.seconds, chosen.build_seconds), (5.0, 1.0));
            assert_eq!(measured.values().count(), retained);
            // A later apportioned reading replaces the earlier one and still yields to a
            // measurement, unless the measurement read no run seconds.
            let reread = provisional.replace(":9,", ":7,");
            let later = Timings::parse(&format!("{merged}\n{reread}"), || {}).unwrap();
            assert_eq!(later.get(("test 0", None)).unwrap().seconds, 5.0);
            let alone = Timings::parse(&format!("{draft}\n{reread}"), || {}).unwrap();
            assert_eq!(alone.get(("test 0", None)).unwrap().seconds, 7.0);
            let skipped = replacement.replace(":5,", ":0,");
            for text in [format!("{draft}\n{skipped}"), format!("{skipped}\n{draft}")] {
                let chosen = Timings::parse(&text, || {}).unwrap();
                let chosen = chosen.get(("test 0", None)).unwrap();
                assert!(chosen.evidence == Evidence::Apportioned && chosen.seconds == 9.0);
            }
        }
        println!(
            "REPLAY_TIMINGS retained={retained} visits={visits} elapsed_us={}",
            start.elapsed().as_micros()
        );
    }
}

#[test]
#[should_panic(expected = "share hourly timing identity")]
fn replay_refuses_distinct_jobs_with_one_reading() {
    let repo = crate::tests::Repo::new();
    repo.write(
        "copied/duplicate.toml",
        "[[copy]]\ncheck = 'true # duplicate'\ngate = false\npaths = ['leaf']\n\
         [[copy]]\ncheck = 'true # duplicate'\nrequires = ['true']\ngate = false\npaths = ['leaf']\n",
    );
    let units = Units::load(repo.directory.path(), None).unwrap();
    let (ceiling, ceilings) = REPLAY_PATHS.checkout();
    check_replay(&units, (FILE, ""), (ceiling, &ceilings), false);
}

#[test]
fn a_prepared_hourly_harness_applies_the_blocking_tier() {
    use std::time::{Duration, Instant};

    let repo = crate::tests::Repo::new();
    let root = repo.directory.path();
    let table = "---\ncheck = 'cargo test -p leaf --lib selected -- --exact'\ngate = true\npackage = 'leaf'\nmeasured_ms = 100\nbudget_ms = 200\n";
    for (blocking, ignored, status) in
        [(true, false, "passed"), (true, true, "failed"), (false, true, "passed")]
    {
        repo.write_units(&table.replace("gate = true", &format!("gate = {blocking}")));
        let units = Units::load(root, None).unwrap();
        let unit = units.units.iter().find(|u| u.check.contains("selected")).unwrap();
        let test =
            if ignored { "#[test] #[ignore] fn selected() {}" } else { "#[test] fn selected() {}" };
        repo.write("leaf/src/lib.rs", test);
        let mut command = hourly::commands_for(&units, unit.hourly_host())
            .into_iter()
            .find(|job| job.units.contains(&unit.id))
            .unwrap();
        let limit = hourly::Deadline::new(Instant::now(), Duration::from_secs(30));
        hourly::run_one(
            root,
            &mut command,
            (&units, Some(unit)),
            limit,
            None,
            true,
            crate::process::shell,
        );
        assert_eq!(command.status, status, "{command:?}");
        if status == "failed" {
            let log = command.log_tail.as_deref().unwrap();
            assert!(
                log.contains("test-filter-empty") && log.contains("0 passed; 0 failed; 1 ignored"),
                "{log}"
            );
        }
    }
}

/// The most rows holding `resource` at any one start of a replay.
fn peak(jobs: &[schedule::Job], runs: &[Run], resource: &str) -> usize {
    let holds = |j: usize| jobs[j].exclusive.iter().any(|r| r == resource);
    runs.iter()
        .filter(|run| holds(run.0))
        .map(|&(_, start, _)| {
            runs.iter().filter(|&&(j, a, b)| holds(j) && a <= start && start < b).count()
        })
        .max()
        .unwrap_or(0)
}

/// Enough waiting rows of a pooled resource overlap up to its limit.
fn overlaps_to(
    jobs: &[schedule::Job],
    runs: &[Run],
    resource: &str,
    limit: usize,
) -> Result<(), String> {
    match peak(jobs, runs, resource) {
        peak if peak == limit => Ok(()),
        peak => Err(format!("{resource} peaks at {peak} of {limit}")),
    }
}

#[test]
fn browser_rows_overlap_up_to_the_browser_limit_and_no_further() {
    let limit = schedule::default_browsers();
    let browser = schedule::Job { exclusive: vec!["browser".into()], ..Default::default() };
    let mut jobs = vec![browser; 6];
    jobs.push(schedule::Job::default());
    let mut durations = vec![10.0; 6];
    durations.push(0.0);
    let early = vec![true; 6];
    assert_eq!(schedule::next(&jobs, &[4], &[0, 1, 2]), Some(4));
    assert_eq!(schedule::next(&jobs, &[4], &[0, 1, 2, 3]), None);
    let runs = replay(&jobs, &durations, &early);
    assert!(accepts(&jobs, &durations, &runs, &early, 20.0));
    overlaps_to(&jobs, &runs, "browser", limit).unwrap();
    assert_eq!(finish(&runs), 20.0);
    let mut five = runs.clone();
    for row in five.iter_mut().filter(|row| row.0 < 5) {
        (row.1, row.2) = (0.0, 10.0);
    }
    assert!(!accepts(&jobs, &durations, &five, &early, 20.0), "five browsers at once seed");
    let mut clamped = jobs.clone();
    for job in &mut clamped {
        job.pools.browser = 1;
    }
    let serial = replay(&clamped, &durations, &early);
    let refusal = overlaps_to(&clamped, &serial, "browser", limit);
    assert_eq!(refusal, Err(format!("browser peaks at 1 of {limit}")), "browsers clamped seed");
    assert_eq!(finish(&serial), 60.0);
}

#[test]
fn replay_holds_early_rows_to_the_target_pool_the_dispatcher_assigns() {
    let repo = crate::tests::Repo::new();
    let rows = 10;
    let table: String = (0..rows)
        .map(|i| {
            format!(
                "---\ncheck = \"cargo test --offline -p leaf --lib -- --exact case_{i}\"\ngate = false\nplatform = \"linux\"\npaths = [\"leaf\"]\nbuilds = \"The row builds in a private target.\"\nexclusive = [\"independent-{i}\"]\nhourly_seconds = 10.0\n"
            )
        })
        .collect();
    repo.write_units(&table);
    let mut units = Units::load(repo.directory.path(), None).unwrap();
    let commands = hourly::commands_for(&units, crate::units::Platform::Linux);
    let layout = hourly::Dispatch::new(repo.directory.path(), &units, &commands);
    let projection = |units: &Units| {
        let timings: Vec<_> = layout
            .jobs
            .iter()
            .map(|job| Timing {
                command: String::new(),
                build_prepare: None,
                seconds: job.seconds,
                build_seconds: 0.0,
                evidence: Evidence::Measured,
            })
            .collect();
        let timings: Vec<_> = timings.iter().collect();
        let (early, [full, _]) =
            Projection::from_record(units, &commands, &Timings::default(), &timings);
        (early, full)
    };
    let (early, full) = projection(&units);
    assert_eq!(early, layout.early);
    assert_eq!(early.iter().filter(|e| **e).count(), rows);
    for (dispatched, projected) in layout.jobs.iter().zip(&full.jobs) {
        assert_eq!(dispatched.exclusive, projected.exclusive, "the replay holds the same slots");
    }
    let durations = full.durations(true);
    let runs = replay(&full.jobs, &durations, &early);
    assert!(accepts(&full.jobs, &durations, &runs, &early, 30.0));
    overlaps_to(&full.jobs, &runs, EARLY_TARGET, EARLY_TARGETS).unwrap();
    assert_eq!(finish(&runs), 30.0, "ten rows in four slots take three turns");
    units.pools.early_target = rows;
    let (_, unbounded) = projection(&units);
    let seeded = replay(&unbounded.jobs, &durations, &early);
    assert_eq!(finish(&seeded), 10.0);
    assert!(!accepts(&full.jobs, &durations, &seeded, &early, 30.0), "a replay ignoring the pool");
}
