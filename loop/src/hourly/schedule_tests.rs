#[cfg(test)]
mod tests {
    use super::super::*;
    fn simulate(jobs: &[Job], workers: usize) -> Vec<(usize, f64, f64)> {
        let mut pending: Vec<_> = (0..jobs.len()).collect();
        let mut running: Vec<(usize, f64)> = vec![];
        let mut done = vec![];
        let mut now = 0.0_f64;
        while !pending.is_empty() || !running.is_empty() {
            while running.len() < workers {
                let active: Vec<_> = running.iter().map(|r| r.0).collect();
                let Some(i) = next(jobs, &pending, &active) else { break };
                pending.retain(|&p| p != i);
                let end = now + jobs[i].seconds;
                done.push((i, now, end));
                running.push((i, end));
            }
            now = running.iter().map(|r| r.1).min_by(f64::total_cmp).unwrap();
            running.retain(|r| r.1 > now);
        }
        done
    }
    fn accepts(jobs: &[Job], runs: &[(usize, f64, f64)], ceiling: f64) -> bool {
        let once = (0..jobs.len()).all(|i| runs.iter().filter(|r| r.0 == i).count() == 1);
        once && runs.iter().all(|&(i, start, end)| {
            end <= ceiling
                && end >= start
                && runs.iter().all(|&(j, other_start, other_end)| {
                    i == j
                        || start >= other_end
                        || other_start >= end
                        || (!jobs[i].quiet
                            && !jobs[j].quiet
                            && !jobs[i].exclusive.iter().any(|r| jobs[j].exclusive.contains(r)))
                })
        })
    }
    #[test]
    fn quiet_rows_exclude_every_other_job() {
        let jobs = vec![
            Job { seconds: 3.0, quiet: true, ..Job::default() },
            Job { seconds: 2.0, ..Job::default() },
        ];
        assert!(accepts(&jobs, &simulate(&jobs, 2), 5.0));
        let mut checkout = jobs;
        checkout[0].quiet = false;
        checkout[0].exclusive.push("checkout".into());
        assert_eq!(simulate(&checkout, 2).iter().map(|r| r.2).max_by(f64::total_cmp), Some(5.0));
    }
}

#[cfg(test)]
mod platform_tests {
    use crate::{hourly, tests::Repo};

    #[test]
    fn real_shell_resources_quiet_failure_and_tree_writes_use_the_same_runner() {
        let repo = Repo::new();
        repo.write(crate::hourly::timings::FILE, "");
        repo.write_units(
            r#"
---
check = "mkdir -p target && mkdir target/held && rmdir target/held && exit 7"
gate = false
paths = ["leaf"]
exclusive = ["cache:held"]
---
check = "mkdir -p target && mkdir target/held && rmdir target/held && touch target/completed"
gate = false
paths = ["leaf"]
exclusive = ["cache:held"]
quiet = true
---
check = "mkdir -p target && mkdir target/held && rmdir target/held && touch target/completed"
gate = false
paths = ["leaf"]
package = "leaf"
exclusive = ["cache:second"]
---
check = "test ! -d target/held"
gate = false
paths = ["leaf"]
quiet = true
"#,
        );
        repo.command(&["cargo", "fmt", "--all"]);
        repo.commit();
        let (record, _) = hourly::hourly_fixture(repo.directory.path(), repo.cache.path()).unwrap();
        assert!(repo.directory.path().join("target/completed").exists());
        assert_eq!(record.failed_count, 1, "{record:?}");
        let runs: Vec<_> =
            record.commands.iter().filter(|c| c.command.contains("target/held")).collect();
        assert_eq!(runs.len(), 3);
        assert_eq!(runs.iter().filter(|c| c.exit_code == Some(7)).count(), 1);
        assert_eq!(
            record
                .commands
                .iter()
                .filter(|c| c.command.ends_with("touch target/completed"))
                .count(),
            1
        );
        assert_eq!(
            record
                .commands
                .iter()
                .find(|c| c.command.ends_with("touch target/completed"))
                .unwrap()
                .units
                .len(),
            2
        );
        assert!(record.processor_seconds > 0.0);
        let platform = std::env::consts::OS;
        repo.write_units(&format!(
            r#"
---
check = "echo changed >> leaf/src/lib.rs"
gate = false
paths = ["leaf"]
platform = "{platform}"
quiet = true
linux_budget_ms = 1000
"#
        ));
        let (record, path) =
            hourly::hourly(repo.directory.path(), repo.cache.path()).unwrap().unwrap();
        assert!(record.commands.iter().any(|c| c.status == "failed"
            && c.log_tail.as_deref().is_some_and(|s| s.contains("working-tree-changed"))));
        assert_eq!(record.status, "complete");
        assert!(!record.passed);
        let saved: hourly::Record = crate::read_json(&path).unwrap().unwrap();
        assert_eq!(saved.failed_count, record.failed_count);
    }
}

#[cfg(test)]
mod warm_tests {
    use crate::{hourly, tests::Repo};
    #[test]
    fn missing_processor_queries_are_refused() {
        assert!(hourly::worker_count(Err(std::io::Error::other("seeded query failure"))).is_err());
    }
    #[test]
    fn warm_builds_precede_checks_and_a_failed_warm_build_does_not_stop_them() {
        let repo = Repo::new();
        repo.write("leaf/Cargo.toml", "[package]\nname='leaf'\nversion='0.1.0'\nedition='2021'\n[[bin]]\nname='warm-tool'\npath='src/main.rs'\ntest=false\n");
        repo.write(
            "leaf/src/main.rs",
            "fn main() { std::fs::write(\"target/warm-observed\", \"ready\").unwrap(); }\n",
        );
        repo.write_units(
            r#"
---
check = "cargo build --offline --workspace --bins --tests"
gate = false
paths = ["."]
quiet = true
warm = true
---
check = "target/debug/warm-tool"
gate = false
paths = ["leaf"]
"#,
        );
        repo.command(&["cargo", "fmt", "--all"]);
        repo.commit();
        let (record, _) = hourly::hourly_fixture(repo.directory.path(), repo.cache.path()).unwrap();
        assert!(record.passed, "{record:?}");
        assert!(repo.directory.path().join("target/warm-observed").exists());
        assert_eq!(record.commands.iter().filter(|c| c.command.ends_with("/warm-tool")).count(), 1);
        repo.write_units(
            r#"
---
check = "cargo build --offline --manifest-path absent/Cargo.toml"
gate = false
paths = ["."]
quiet = true
warm = true
---
check = "touch target/continued"
gate = false
paths = ["leaf"]
"#,
        );
        let (record, _) = hourly::hourly_fixture(repo.directory.path(), repo.cache.path()).unwrap();
        assert_eq!(record.failed_count, 1, "{record:?}");
        assert!(record.not_started.is_empty());
        assert!(repo.directory.path().join("target/continued").exists());
    }
}

#[cfg(test)]
mod resource_tests {
    use super::super::*;
    use crate::hourly::{commands_for, compilation_job, jobs_for, layout::early_row, schedule};
    use crate::{hourly, tests::Repo, units::Units};

    #[test]
    fn simulator_capacity_and_shared_readers_use_named_resources() {
        let jobs = vec![
            Job { exclusive: vec!["simulator".into()], ..Default::default() },
            Job { exclusive: vec!["simulator".into()], ..Default::default() },
            Job { exclusive: vec!["simulator".into()], ..Default::default() },
            Job { reads: vec!["build-directory".into()], ..Default::default() },
            Job { exclusive: vec!["build-directory".into()], ..Default::default() },
        ];
        assert_eq!(next(&jobs, &[1], &[0]), Some(1));
        assert_eq!(next(&jobs, &[2], &[0, 1]), None);
        assert_eq!(next(&jobs, &[4], &[3]), None);
        assert_eq!(next(&jobs, &[3], &[4]), None);
        let mut seed = jobs.clone();
        seed[1].pools.simulator = 1;
        assert_eq!(next(&seed, &[1], &[0]), None, "single-device seed changes admission");
        seed[1].pools.simulator = 2;
        seed[1].simulator_slots = 2;
        assert_eq!(next(&seed, &[1], &[0]), None, "a two-device check owns both slots");
        assert_eq!(next(&seed, &[1], &[]), Some(1));
    }

    #[test]
    fn a_ready_publisher_precedes_a_reader_of_its_write_resource() {
        let repo = Repo::new();
        repo.write_units(
            r#"
---
check = "cargo test --offline -p leaf --lib -- --exact archive"
gate = false
paths = ["leaf"]
publishes = "cache:archive"
exclusive = ["cache:archive"]
---
check = "cargo test --offline -p leaf --lib -- --exact resident"
gate = false
paths = ["leaf"]
publishes = "cache:resident"
exclusive = ["cache:archive", "cache:resident"]
---
check = "cargo test --offline -p leaf --lib -- --exact use_archive"
gate = false
paths = ["leaf"]
prebuilt = ["cache:archive"]
hourly_seconds = 100.0
"#,
        );
        let units = crate::units::Units::load(repo.directory.path(), None).unwrap();
        let commands = hourly::commands_for(&units, crate::units::Platform::Macos);
        let indices = ["--exact resident", "--exact use_archive"]
            .map(|suffix| commands.iter().position(|c| c.command.ends_with(suffix)).unwrap());
        let jobs = hourly::jobs_for(&units, &commands);
        assert_eq!(
            next(&jobs, &indices, &[]),
            Some(indices[0]),
            "ready publication precedes the conflicting archive reader"
        );
        let mut seed = jobs;
        seed[indices[0]].publishes = false;
        assert_eq!(
            next(&seed, &indices, &[]),
            Some(indices[1]),
            "the duration-only seed holds the write resource away from the publisher"
        );
    }

    #[test]
    fn a_prebuilt_cache_is_published_once_and_failure_refuses_its_readers() {
        let repo = Repo::new();
        repo.write(
            "leaf/src/lib.rs",
            r#"
#[test]
#[ignore]
fn publish() {
    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target");
    std::fs::write(out.join("product"), "ready").unwrap();
    if out.join("refuse-publisher").exists() { panic!("seeded publication failure"); }
}
#[test]
#[ignore]
fn read() {
    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target");
    assert_eq!(std::fs::read_to_string(out.join("product")).unwrap(), "ready");
    assert_eq!(std::env::var("EXACT_HOURLY_PREBUILT").unwrap(), "cache:fixture");
    std::fs::write(out.join("read"), "done").unwrap();
}
#[test]
#[ignore]
fn read_again() {
    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target");
    assert_eq!(std::fs::read_to_string(out.join("product")).unwrap(), "ready");
    assert_eq!(std::env::var("EXACT_HOURLY_PREBUILT").unwrap(), "cache:fixture");
}
"#,
        );
        repo.write_units(
            r#"
---
check = "cargo test --offline -p leaf --lib -- --ignored --exact publish"
gate = false
paths = ["leaf"]
exclusive = ["cache:fixture"]
publishes = "cache:fixture"
---
check = "cargo test --offline -p leaf --lib -- --ignored --exact read"
gate = false
paths = ["leaf"]
prebuilt = ["cache:fixture"]
---
check = "cargo test --offline -p leaf --lib -- --ignored --exact read_again"
gate = false
paths = ["leaf"]
prebuilt = ["cache:fixture"]
"#,
        );
        repo.command(&["cargo", "fmt", "--all"]);
        repo.commit();
        let run = || {
            hourly::hourly_run(
                repo.directory.path(),
                repo.cache.path(),
                3,
                1,
                |root, units, commands, start, class| {
                    hourly::parallel(root, units, commands, start, 3, 1, class)
                },
            )
            .unwrap()
            .0
        };
        let record = run();
        assert!(record.passed, "{record:?}");
        let root = repo.directory.path();
        assert!(root.join("target/read").exists());
        let publisher =
            record.commands.iter().find(|c| c.command.ends_with("--exact publish")).unwrap();
        #[cfg(debug_assertions)]
        assert_eq!(publisher.test_cases, 1);
        for reader in record.commands.iter().filter(|c| {
            c.command.ends_with("--exact read") || c.command.ends_with("--exact read_again")
        }) {
            assert_eq!(reader.shared_resources, ["cache:fixture"]);
            assert!(
                publisher.start_offset_seconds + publisher.seconds <= reader.start_offset_seconds
            );
        }
        std::fs::remove_file(root.join("target/read")).unwrap();
        std::fs::write(root.join("target/refuse-publisher"), "").unwrap();
        let record = run();
        assert!(record.commands.iter().any(|c| c
            .log_tail
            .as_deref()
            .is_some_and(|log| log.contains("seeded publication failure"))));
        assert_eq!(record.failed_count, 1, "only the publisher failed");
        assert_eq!(record.refused_count, 2);
        assert!(record.not_started.is_empty(), "refused readers have a verdict");
        let publisher = "cargo test --offline -p leaf --lib -- --ignored --exact publish";
        assert_eq!(
            record.refused_by_publisher,
            std::collections::BTreeMap::from([(publisher.into(), 2)])
        );
        for reader in record.commands.iter().filter(|c| c.status == "refused") {
            assert_eq!(reader.refused_by.as_deref(), Some(publisher));
            let expected = format!("refused: publisher {publisher} failed");
            assert!(reader.log_tail.as_deref().unwrap().starts_with(&expected));
            assert!(reader.exit_code.is_none(), "a refused reader ran");
        }
        assert!(!root.join("target/read").exists(), "stale product used after publication failed");

        let leaf = std::fs::read_to_string(root.join("leaf/src/lib.rs")).unwrap();
        assert_eq!(leaf.matches("fn publish()").count(), 1);
        repo.write("leaf/src/lib.rs", &leaf.replace("fn publish()", "fn renamed_publish()"));
        repo.commit();
        let no_tests = run();
        let publisher =
            no_tests.commands.iter().find(|c| c.command.ends_with("--exact publish")).unwrap();
        assert_eq!(publisher.status, "failed", "{publisher:?}");
        assert_eq!(no_tests.failed_count, 1);
        assert_eq!(no_tests.refused_count, 2);
        assert!(publisher.log_tail.as_deref().is_some_and(|log| log.contains("test-filter-empty")));
        assert!(!root.join("target/read").exists(), "a zero-test publisher admitted its reader");
    }

    #[test]
    fn an_independent_resource_starts_beside_real_compilation() {
        let repo = Repo::new();
        repo.write(
            "leaf/build.rs",
            r#"fn main() {
    std::fs::write("../target/compiler-ran", "ready").unwrap();
}
"#,
        );
        repo.write(
            "spare/src/main.rs",
            r#"fn main() {
    std::fs::write("target/early-ready", "ready").unwrap();
}
"#,
        );
        let table = r#"
---
check = "cargo run --offline -p spare --bin spare"
gate = false
paths = ["leaf"]
builds = "This resource builds without the shared build directory."
exclusive = ["independent-product"]
"#;
        repo.write_units(table);
        repo.command(&["cargo", "fmt", "--all"]);
        repo.commit();
        let check = "cargo run --offline -p spare --bin spare";
        let admitted = || {
            let units = Units::load(repo.directory.path(), None).unwrap();
            let commands = commands_for(&units, crate::units::Platform::Macos);
            let mut jobs = jobs_for(&units, &commands);
            let early: Vec<_> =
                jobs.iter().zip(&commands).map(|(job, c)| early_row(&units, c, job)).collect();
            let compilation = jobs.len();
            jobs.push(compilation_job(&units, &commands, &jobs, &early));
            let eligible: Vec<_> =
                (0..compilation).filter(|&i| early[i] && commands[i].command == check).collect();
            schedule::next(&jobs, &eligible, &[compilation]).map(|i| commands[i].command.clone())
        };
        assert_eq!(admitted().as_deref(), Some(check));
        let (record, _) = hourly::hourly_run(
            repo.directory.path(),
            repo.cache.path(),
            2,
            1,
            |root, units, commands, start, class| {
                hourly::parallel(root, units, commands, start, 2, 1, class)
            },
        )
        .unwrap();
        assert!(record.passed, "{record:?}");
        assert_eq!(record.commands.iter().filter(|c| c.command == check).count(), 1);
        for marker in ["compiler-ran", "early-ready"] {
            assert_eq!(
                std::fs::read_to_string(repo.directory.path().join("target").join(marker)).unwrap(),
                "ready"
            );
        }
        repo.write_units(&table.replace("independent-product", "build-directory"));
        assert_eq!(admitted(), None, "a shared resource cannot start during compilation");
    }
}

#[path = "replay_tests.rs"]
mod replay;

pub(crate) fn resource_replay_acceptance() {
    replay::acceptance();
}
