//! Early rows build in a bounded pool of private targets, and pooled settings refuse zero.
use super::layout::{early_target, row_directory};
use super::schedule::{EARLY_TARGET, EARLY_TARGETS};
use super::{dispatch, hourly_run, unit_for, Dispatch, Record};
use crate::tests::Repo;
use crate::units::Units;
use std::collections::BTreeSet;

const ROWS: usize = 8;
// More workers than early target slots, so a fifth early row could run if the pool let it.
const WORKERS: usize = 6;

fn early_fixture() -> Repo {
    let repo = Repo::new();
    let cases: String = (0..ROWS)
        .map(|i| {
            format!(
                r#"
#[test]
fn case_{i}() {{
    let Ok(row) = std::env::var("CASE_ROW") else {{ return }};
    let target = std::env::var("EXACT_HOURLY_PRIVATE_TARGET").unwrap();
    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/seen");
    std::fs::create_dir_all(&out).unwrap();
    std::fs::write(out.join(row), target).unwrap();
}}
"#
            )
        })
        .collect();
    repo.write("leaf/src/lib.rs", &cases);
    let table: String = (0..ROWS)
        .map(|i| {
            format!(
                "---\ncheck = \"CASE_ROW={i} cargo test --offline -p leaf --lib -- --exact case_{i}\"\ngate = false\npaths = [\"leaf\"]\nbuilds = \"The row builds in a private target.\"\nexclusive = [\"independent-{i}\"]\n"
            )
        })
        .collect();
    repo.write_units(&table);
    repo.command(&["cargo", "fmt", "--all"]);
    repo.commit();
    repo
}

#[derive(Clone, Copy, PartialEq)]
enum Seed {
    None,
    /// Each row its own directory, as before the pool.
    PerRow,
    /// Every row in the first slot's directory at once.
    OneShared,
    /// The pool admits as many early rows as there are workers.
    Unbounded,
}

/// Runs every early row through the real dispatcher with the layout a seed changes.
fn run(repo: &Repo, seed: Seed) -> (Record, BTreeSet<String>) {
    let root = repo.directory.path();
    let _ = std::fs::remove_dir_all(root.join("target/hourly"));
    let _ = std::fs::remove_dir_all(root.join("target/seen"));
    let (record, _) =
        hourly_run(root, repo.cache.path(), WORKERS, 1, |root, units, commands, start, class| {
            let mut layout = Dispatch::new(root, units, commands);
            for (i, job) in layout.jobs.iter_mut().enumerate() {
                if seed == Seed::Unbounded {
                    job.pools.early_target = WORKERS;
                } else if seed != Seed::None && job.exclusive.iter().any(|r| r == EARLY_TARGET) {
                    job.exclusive.retain(|r| r != EARLY_TARGET);
                    layout.targets[i] = Some(match seed {
                        Seed::PerRow => row_directory(&commands[i], unit_for(units, &commands[i])),
                        _ => early_target(0),
                    });
                }
            }
            dispatch(root, units, commands, start, (WORKERS, 1), class, layout)
        })
        .unwrap();
    let directories = std::fs::read_dir(root.join("target/hourly"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.len() == 64)
        .collect();
    (record, directories)
}

/// Every early row ran in a private target no other row held meanwhile, and the run made at
/// most `limit` of them.
fn bounded(
    repo: &Repo,
    (record, directories): &(Record, BTreeSet<String>),
    limit: usize,
) -> Result<(), String> {
    let mut held = Vec::new();
    for i in 0..ROWS {
        let row = record.commands.iter().find(|c| c.command.ends_with(&format!("case_{i}")));
        let row = row.filter(|c| c.status == "passed").ok_or(format!("case_{i} must pass"))?;
        let path = repo.directory.path().join(format!("target/seen/{i}"));
        let target = std::fs::read_to_string(path).map_err(|e| format!("case_{i}: {e}"))?;
        // A row prepared at admission holds its target from its build; others from their start.
        let prepared = row.build_seconds > 0.0;
        let start =
            if prepared { row.build_start_offset_seconds } else { row.start_offset_seconds };
        held.push((target, start, row.start_offset_seconds + row.seconds));
    }
    for (i, (target, start, end)) in held.iter().enumerate() {
        if held[..i].iter().any(|(other, a, b)| other == target && a < end && start < b) {
            return Err(format!("case_{i} shared {target} with a running row"));
        }
    }
    let seen: BTreeSet<_> = held.into_iter().map(|(target, ..)| target).collect();
    if seen.len() > limit || directories.len() > limit {
        return Err(format!(
            "{} targets used and {} directories made exceed {limit}",
            seen.len(),
            directories.len()
        ));
    }
    Ok(())
}

#[test]
fn many_early_cargo_rows_build_in_a_bounded_target_pool() {
    let repo = early_fixture();
    let units = Units::load(repo.directory.path(), None).unwrap();
    let commands = super::commands_for(&units, crate::units::Platform::Macos);
    let layout = Dispatch::new(repo.directory.path(), &units, &commands);
    // The fixture's package rows are early Cargo rows too.
    let pooled: Vec<_> =
        layout.jobs.iter().map(|j| j.exclusive.iter().any(|r| r == EARLY_TARGET)).collect();
    assert_eq!(pooled, layout.early, "each early Cargo row holds one pool slot");
    let early = pooled.iter().filter(|p| **p).count();
    assert!(early >= ROWS);
    assert_eq!(layout.early_targets().len(), EARLY_TARGETS);
    // Workers outnumber slots, so the pool alone holds a fifth early row back.
    let limit = EARLY_TARGETS;
    assert!(limit < WORKERS - 1 && WORKERS < ROWS);
    let pooled = run(&repo, Seed::None);
    bounded(&repo, &pooled, limit).unwrap();
    assert_eq!(pooled.1.len(), limit, "the run must fill the pool: {:?}", pooled.1);
    let live: BTreeSet<_> = layout.live_targets().into_iter().collect();
    assert!(pooled.1.is_subset(&live), "{:?} outside the pool {live:?}", pooled.1);
    let refusal = bounded(&repo, &run(&repo, Seed::PerRow), limit).unwrap_err();
    assert!(refusal.contains(&format!("{early} directories made")), "{refusal}");
    let refusal = bounded(&repo, &run(&repo, Seed::OneShared), limit).unwrap_err();
    assert!(refusal.contains("with a running row"), "{refusal}");
    let refusal = bounded(&repo, &run(&repo, Seed::Unbounded), limit).unwrap_err();
    assert!(refusal.contains(&format!("exceed {limit}")), "{refusal}");
}

/// Runs the early fixture with one early target slot, panicking either the shared compilation
/// of the first non-early row or the worker of the first early row; returns that row's index.
fn run_panicking(repo: &Repo, compilation: bool) -> (Record, BTreeSet<String>, usize) {
    let root = repo.directory.path();
    let _ = std::fs::remove_dir_all(root.join("target/hourly"));
    let mut panicked = 0;
    let (record, _) =
        hourly_run(root, repo.cache.path(), WORKERS, 1, |root, units, commands, start, class| {
            let mut layout = Dispatch::new(root, units, commands);
            for job in &mut layout.jobs {
                job.pools.early_target = 1;
            }
            // An allowance past the clock's range panics where the deadline is computed.
            let past = std::time::Duration::from_secs(i64::MAX as u64);
            panicked = layout.early.iter().position(|&early| early != compilation).unwrap();
            if compilation {
                layout.limits[panicked].prepare = past;
            } else {
                layout.limits[panicked].run = past;
            }
            dispatch(root, units, commands, start, (WORKERS, 1), class, layout)
        })
        .unwrap();
    let directories = std::fs::read_dir(root.join("target/hourly"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.len() == 64)
        .collect();
    (record, directories, panicked)
}

#[test]
fn a_panicking_worker_or_compilation_fails_its_rows_and_frees_its_slot() {
    let repo = std::sync::Arc::new(early_fixture());
    for (compilation, during) in [(false, "hourly worker"), (true, "shared compilation")] {
        let (send, receive) = std::sync::mpsc::channel();
        let fixture = repo.clone();
        std::thread::spawn(move || {
            let _ = send.send(run_panicking(&fixture, compilation));
        });
        let (record, directories, panicked) = receive
            .recv_timeout(std::time::Duration::from_secs(600))
            .unwrap_or_else(|e| panic!("{during}: a panic left dispatch waiting ({e})"));
        let row = &record.commands[panicked];
        let log = row.log_tail.as_deref().unwrap_or_default();
        assert_eq!(row.status, "failed", "{row:?}");
        assert!(log.starts_with(&format!("hourly-panic: {during} panicked: ")), "{log}");
        // Every other early row ran, in the one slot a panicking early row held.
        let early: Vec<_> = record
            .commands
            .iter()
            .enumerate()
            .filter(|(i, c)| *i != panicked && c.resources.iter().any(|r| r == EARLY_TARGET))
            .collect();
        assert!(early.len() >= ROWS, "{early:?}");
        for (_, row) in &early {
            assert_eq!(row.status, "passed", "{row:?}");
        }
        assert_eq!(directories, BTreeSet::from([early_target(0)]));
    }
}

#[test]
fn pooled_limits_refuse_zero_and_default_to_their_settings() {
    let repo = Repo::new();
    let row = "---\ncheck = \"true\"\ngate = false\npaths = [\"leaf\"]\n";
    for (settings, expected) in [
        ("[settings]\nbrowser_limit = 0\n", Err("settings.browser_limit must be positive")),
        ("[settings]\nsimulator_limit = 0\n", Err("settings.simulator_limit must be positive")),
        ("[settings]\nbrowser_limit = 1\n", Ok((2, 1))),
        ("[settings]\nsimulator_limit = 4\nbrowser_limit = 4\n", Ok((4, 4))),
        ("", Ok((2, 4))),
    ] {
        repo.write_units(&format!("{settings}{row}"));
        let loaded = Units::load(repo.directory.path(), None)
            .map(|units| (units.pools.simulator, units.pools.browser));
        assert_eq!(loaded, expected.map_err(str::to_string), "{settings}");
    }
}

#[test]
fn the_early_target_pool_name_is_reserved() {
    let repo = Repo::new();
    let row = "---\ncheck = \"true\"\ngate = false\npaths = [\"leaf\"]\n";
    let reserved = "which the hourly loop reserves for its early target pool";
    for (resource, refused) in [(EARLY_TARGET, true), ("independent", false)] {
        let declared = format!("{row}exclusive = [\"{resource}\"]\n");
        let configured =
            format!("[settings]\nhourly_resources = {{ \"true\" = [\"{resource}\"] }}\n{row}");
        for (fixture, refusal) in [
            (declared, "row-000: exclusive names \"early-target\", "),
            (configured, "settings.hourly_resources: \"true\" names \"early-target\", "),
        ] {
            repo.write_units(&fixture);
            match Units::load(repo.directory.path(), None) {
                Err(error) if refused => {
                    assert!(error.starts_with(refusal) && error.contains(reserved), "{error}")
                }
                Ok(_) if !refused => {}
                loaded => panic!("{fixture}: {:?}", loaded.map(|_| ())),
            }
        }
    }
}

#[test]
fn a_record_from_before_the_browser_pool_reads_as_one_browser() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/hourly-main-record.json");
    let mut record: serde_json::Value =
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    // The fixture's processor class is a placeholder no record decodes.
    record.as_object_mut().unwrap().remove("processor_class");
    let limit = |record: &serde_json::Value| {
        serde_json::from_value::<Record>(record.clone()).unwrap().browser_limit
    };
    assert_eq!(limit(&record), 4);
    record.as_object_mut().unwrap().remove("browser_limit");
    assert_eq!(limit(&record), 1, "an old record ran browser rows one at a time");
}
