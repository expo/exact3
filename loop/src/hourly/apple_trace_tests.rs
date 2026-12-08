use super::{apple_trace, commands_in, jobs_for, schedule, unit_for, Tier};
use crate::units::{Platform, Units};
use std::{collections::BTreeMap, path::Path};

type Observed = (usize, apple_trace::Observation);

fn schedule_and_trace(root: &Path) -> (Vec<schedule::Job>, Vec<Observed>, Vec<String>) {
    let units = Units::load(root, None).unwrap();
    // The all-tier run schedules every traced row, hourly and daily, together.
    let commands = commands_in(&units, Platform::Macos, Tier::All);
    let mut jobs = jobs_for(&units, &commands);
    let mut indices = BTreeMap::new();
    for (job, command) in jobs.iter_mut().zip(&commands) {
        if let Some(unit) = unit_for(&units, command) {
            job.command.clone_from(&unit.check);
        }
    }
    for (i, command) in commands.iter().enumerate() {
        indices.extend(command.units.iter().map(|id| (id.as_str(), i)));
    }
    let rows = apple_trace::parse(&std::fs::read(root.join(apple_trace::FILE)).unwrap()).unwrap();
    let hourly = apple_trace::macos_identities(&units);
    let mut stale = Vec::new();
    let mut observations = Vec::new();
    for row in rows {
        if row.provisional {
            stale.push(format!("provisional: {}", apple_trace::stale(&row.id)));
        } else if let Some(identity) = hourly.get(row.id.as_str()) {
            if row.recorded_for(identity) {
                observations.push((indices[row.id.as_str()], row));
            } else {
                stale.push(apple_trace::stale(&row.id));
            }
        } else {
            stale.push(apple_trace::orphan(&row.id));
        }
    }
    (jobs, observations, stale)
}

fn follows(jobs: &[schedule::Job], reader: usize, writer: usize) -> bool {
    jobs[reader].after.iter().any(|&parent| parent == writer || follows(jobs, parent, writer))
}

fn conflicts(jobs: &[schedule::Job], observations: &[Observed]) -> Vec<String> {
    let mut errors = Vec::new();
    let mut writers = BTreeMap::<&str, Vec<usize>>::new();
    for (i, row) in observations {
        let i = *i;
        for path in &row.writes {
            let previous = writers.entry(path).or_default();
            for &j in previous.iter() {
                if i != j
                    && !follows(jobs, i, j)
                    && !follows(jobs, j, i)
                    && schedule::next(jobs, &[i], &[j]).is_some()
                    && schedule::next(jobs, &[j], &[i]).is_some()
                {
                    errors.push(format!(
                        "{path}: {:?} can write beside {:?}",
                        jobs[i].command, jobs[j].command
                    ));
                }
            }
            previous.push(i);
        }
    }
    errors
}

pub(crate) fn shared_products(root: &Path) {
    let (mut jobs, observations, mut problems) = schedule_and_trace(root);
    problems.extend(conflicts(&jobs, &observations));
    assert!(problems.is_empty(), "{}", problems.join("\n"));
    for row in &mut jobs {
        if row.command.contains("--test accessibility") {
            row.exclusive.retain(|r| r != "target/skelios/device-hello-release");
        }
    }
    let failures = conflicts(&jobs, &observations);
    assert!(
        failures.iter().any(|error| error.contains("device-hello-release/Bridge.h")
            && error.contains("--test accessibility")
            && error.contains("--test carrier")),
        "{failures:?}"
    );
}

fn unreserved_devices(jobs: &[schedule::Job], rows: &[usize]) -> Vec<String> {
    rows.iter()
        .map(|&i| &jobs[i])
        .filter(|job| job.reserved_simulator_slots().is_none())
        .map(|job| job.command.clone())
        .collect()
}

fn undersized_slots(jobs: &[schedule::Job], observations: &[Observed]) -> Vec<String> {
    observations
        .iter()
        .filter_map(|(i, row)| Some((&jobs[*i], row.slots?)))
        .filter(|(job, slots)| job.reserved_simulator_slots().unwrap_or(0) < *slots)
        .map(|(job, slots)| format!("{} needs {slots} simulator slots", job.command))
        .collect()
}

#[test]
fn an_already_booted_simulator_still_needs_a_reservation() {
    let mut jobs = [schedule::Job {
        command: "test using an already booted simulator".into(),
        exclusive: vec!["simulator".into()],
        ..schedule::Job::default()
    }];
    let row = serde_json::from_value(serde_json::json!({
        "id": "simulator-fixture", "command": jobs[0].command, "writes": [],
        "simctl": ["list"], "slots": 1,
    }))
    .unwrap();
    let observed = [(0, row)];
    assert!(undersized_slots(&jobs, &observed).is_empty());

    jobs[0].exclusive.clear();
    assert_eq!(
        undersized_slots(&jobs, &observed),
        [format!("{} needs 1 simulator slots", jobs[0].command)],
    );
}

pub(crate) fn simulator_resources(root: &Path) {
    let (mut jobs, observed, mut problems) = schedule_and_trace(root);
    problems.extend(undersized_slots(&jobs, &observed));
    let devices: Vec<_> = observed
        .iter()
        .filter(|(_, row)| {
            row.simctl.iter().flatten().any(|call| matches!(call.as_str(), "create" | "boot"))
        })
        .map(|(i, _)| *i)
        .collect();
    let unreserved = unreserved_devices(&jobs, &devices);
    problems.extend(
        unreserved
            .into_iter()
            .map(|check| format!("{check}: simctl create or boot without simulator")),
    );
    assert!(problems.is_empty(), "{}", problems.join("\n"));
    for (i, slots) in observed.iter().filter_map(|(i, row)| Some((*i, row.slots?))) {
        let mut seed = jobs.clone();
        seed[i].simulator_slots = slots - 1;
        assert_eq!(
            undersized_slots(&seed, &observed),
            [format!("{} needs {slots} simulator slots", jobs[i].command)]
        );
    }
    let seed = observed
        .iter()
        .find(|(_, row)| row.id == "apple-tool-images-resident")
        .map(|(i, _)| *i)
        .unwrap_or(devices[0]);
    jobs[seed].exclusive.retain(|r| r != "simulator");
    assert_eq!(unreserved_devices(&jobs, &devices), [jobs[seed].command.clone()]);
}

#[test]
fn both_table_checks_name_every_provisional_row() {
    let repo = crate::tests::Repo::new();
    let rows = ["apple-first", "apple-second"];
    for id in rows {
        repo.write(
            &format!("loop/tables/units/{id}.toml"),
            &format!("check = 'true # {id}'\ngate = false\npaths = ['leaf']\n"),
        );
    }
    let entries = rows.map(|id| {
        serde_json::json!({
            "id": id, "command": format!("true # {id}"), "provisional": true, "writes": [],
        })
    });
    repo.write(apple_trace::FILE, &serde_json::to_string(&entries).unwrap());
    let problems = [shared_products as fn(&Path), simulator_resources].map(|check| {
        let failure = std::panic::catch_unwind(|| check(repo.directory.path())).unwrap_err();
        failure.downcast::<String>().unwrap()
    });
    for problem in problems {
        for id in rows {
            assert!(problem.contains(&apple_trace::refresh_command(id)), "{problem}");
        }
    }
}

#[test]
#[cfg(target_os = "macos")]
fn real_simctl_guard_refuses_unreserved_creation_and_boot() {
    let root = std::env::temp_dir();
    let mut guard = super::artifacts::Guard::new(&root, &root, false, 1).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    let create = "xcrun simctl create slot-seed invalid-device-type invalid-runtime";
    let boot = "xcrun simctl boot 00000000-0000-0000-0000-000000000000";
    for command in [create, boot] {
        let seed = guard.shell(command, deadline).unwrap();
        assert_eq!(seed.code, Some(125));
        assert!(seed.log.contains("simulator-unreserved"), "{}", seed.log);
    }
    guard.simulator = true;
    let control = guard.shell("xcrun simctl list runtimes -j", deadline).unwrap();
    assert!(control.success, "{}", control.log);
    for command in [create, boot] {
        let refused = guard.shell(command, deadline).unwrap();
        assert!(
            !refused.success && !refused.log.contains("simulator-unreserved"),
            "{}",
            refused.log
        );
    }
}

#[test]
fn guarded_rows_never_borrow_the_callers_simulator() {
    // Rows share the simulator pool, so a device borrowed from the caller's environment
    // would be one device under several rows; each row creates its own instead.
    const NAME: &str = "hourly::apple_trace_tests::guarded_rows_never_borrow_the_callers_simulator";
    let root = std::env::temp_dir();
    let guard = super::artifacts::Guard::new(&root, &root, false, 1).unwrap();
    let mut command = guard.shell_command(
        "test -z \"${EXACT_TEST_BOOTED_SIMULATOR+set}\" && echo unborrowed || echo borrowed",
    );
    let removed = command
        .get_envs()
        .any(|(key, value)| key == "EXACT_TEST_BOOTED_SIMULATOR" && value.is_none());
    assert!(removed, "the guard must remove EXACT_TEST_BOOTED_SIMULATOR");
    let output = command.output().unwrap();
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "unborrowed");
    if std::env::var_os("EXACT_TEST_BOOTED_SIMULATOR").is_none() {
        // The same test in a process whose own environment exports a device.
        let exported = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", NAME, "--test-threads=1"])
            .env("EXACT_TEST_BOOTED_SIMULATOR", "seed-device")
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&exported.stdout);
        assert!(exported.status.success() && text.contains("1 passed"), "{text}");
    }
}
