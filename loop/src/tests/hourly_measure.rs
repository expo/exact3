//! Complete tier comparisons use the declared commands in the real working tree.
use super::*;

#[test]
#[ignore = "runs the repository hourly tier four times for dispatcher qualification"]
fn compare_real_rows() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let directory = root.join("target/hourly-dispatch-measurements");
    std::fs::create_dir_all(&directory).unwrap();
    let cache = directory.join("cache");
    let mut incomplete = Vec::new();
    for (name, workers, legacy) in [
        ("serial", 1, true),
        ("previous-parallel", 4, true),
        ("parallel-1", 4, false),
        ("parallel-2", 4, false),
    ] {
        let host = Platform::host().unwrap();
        let (record, _) = hourly_run_on(
            host,
            root,
            &cache,
            (workers, 1),
            |root, units, commands, start, class| {
                if legacy {
                    previous(root, units, commands, start, workers)
                } else {
                    parallel(root, units, commands, start, workers, 1, class)
                }
            },
        )
        .unwrap();
        crate::write_json(&directory.join(format!("{name}.json")), &record).unwrap();
        if record.status != "complete" || !record.not_started.is_empty() {
            incomplete.push(name);
        }
        println!("{name}: makespan {:.3} summed rows {:.3} processor {:.3} passed {} failed {} skipped {}", record.makespan_seconds, record.commands.iter().map(|c| c.seconds).sum::<f64>(), record.processor_seconds, record.passed_count, record.failed_count, record.skipped_count);
    }
    assert!(incomplete.is_empty(), "incomplete measurement phases: {incomplete:?}");
}

fn previous_seconds(
    recorded: &timings::Timings,
    command: &Command,
    unit: Option<&crate::units::Unit>,
) -> f64 {
    recorded.get(timings::identity(command.command.as_str(), unit)).map_or_else(
        || unit.and_then(|u| u.measured_ms).unwrap_or(0) as f64 / 1000.0,
        |t| t.seconds,
    )
}

#[test]
fn historical_dispatcher_priority_is_keyed_by_command_and_preparation() {
    let records = r#"{"command":"true","build_prepare":"setup-a","seconds":2,"build_seconds":0}
{"command":"true","build_prepare":"setup-b","seconds":5,"build_seconds":0}"#;
    let recorded = timings::Timings::parse(records, || {}).unwrap();
    let command = Command { command: "true".into(), ..Command::default() };
    let mut unit = crate::units::Unit::default();
    unit.build_prepare = Some("setup-b".into());
    unit.measured_ms = Some(1000);
    assert_eq!(previous_seconds(&recorded, &command, Some(&unit)), 5.0);
    unit.build_prepare = None;
    assert_eq!(previous_seconds(&recorded, &command, Some(&unit)), 1.0);
}

fn previous(
    root: &std::path::Path,
    units: &Units,
    commands: &mut [Command],
    start: Instant,
    workers: usize,
) -> bool {
    let storage = tempfile::tempdir_in(root.join("target")).unwrap();
    let baseline = capture(root, &["git", "merge-base", "HEAD", "main"], &[], None).unwrap();
    let mut original = Vec::new();
    let files = capture(
        root,
        &[
            "git",
            "ls-tree",
            "-r",
            "--name-only",
            baseline.trim(),
            "--",
            "loop/tables/units.toml",
            "loop/tables/units",
            "copied",
        ],
        &[],
        None,
    )
    .unwrap();
    for file in files.lines().filter(|f| f.ends_with(".toml")) {
        let raw =
            capture(root, &["git", "show", &format!("{}:{file}", baseline.trim())], &[], None)
                .unwrap();
        collect(&toml::from_str::<toml::Value>(&raw).unwrap(), &mut original);
    }
    let recorded =
        timings::Timings::parse(include_str!("../hourly/dispatcher-baseline.jsonl"), || {})
            .unwrap();
    let jobs: Vec<_> = commands
        .iter()
        .map(|c| {
            let mut job = schedule::Job {
                command: c.command.clone(),
                seconds: previous_seconds(&recorded, c, unit_for(units, c)),
                ..Default::default()
            };
            for u in &original {
                if u["check"].as_str()
                    == unit_for(units, c).map(|u| u.check.as_str()).or(Some(c.command.as_str()))
                {
                    job.quiet |= u.get("quiet").and_then(|v| v.as_bool()).unwrap_or(false);
                    job.exclusive.extend(
                        u.get("exclusive")
                            .and_then(|v| v.as_array())
                            .into_iter()
                            .flatten()
                            .filter_map(|v| v.as_str().map(str::to_string)),
                    );
                }
            }
            job
        })
        .collect();
    let run = |command: &mut Command| {
        let begun = Instant::now();
        command.start_offset_seconds = begun.duration_since(start).as_secs_f64();
        command.execution = "previous-cargo".into();
        let guard = artifacts::Guard::new(root, storage.path(), true, 1).unwrap();
        let unit = unit_for(units, command);
        let deadline = Deadline::new(begun, Limits::for_row(command, unit, &recorded).run);
        let interrupted = run_one(
            root,
            command,
            (units, unit),
            deadline,
            Some(ProcessorClass::PerformanceMajority),
            false,
            |_, text, deadline| guard.shell(text, deadline),
        );
        command.seconds = begun.elapsed().as_secs_f64();
        #[cfg(debug_assertions)]
        {
            let (builds, denied) = guard.counts();
            command.dispatch_work.shared_builds = builds;
            command.dispatch_work.denied_builds = denied;
        }
        interrupted
    };
    for command in commands.iter_mut().filter(|c| unit_for(units, c).is_some_and(|u| u.warm)) {
        if run(command) {
            return true;
        }
    }
    let mut pending: Vec<_> = commands
        .iter()
        .enumerate()
        .filter_map(|(i, c)| (c.status == "not_started").then_some(i))
        .collect();
    let mut active = Vec::new();
    let mut stopped = false;
    std::thread::scope(|scope| {
        let (send, receive) = std::sync::mpsc::channel();
        while !pending.is_empty() || !active.is_empty() {
            while !stopped && active.len() < workers {
                let Some(i) = schedule::next(&jobs, &pending, &active) else { break };
                pending.retain(|&p| p != i);
                active.push(i);
                let mut command = commands[i].clone();
                let send = send.clone();
                let run = &run;
                scope.spawn(move || {
                    let interrupted = run(&mut command);
                    send.send((i, command, interrupted)).unwrap();
                });
            }
            if active.is_empty() {
                break;
            }
            let (i, command, interrupted) = receive.recv().unwrap();
            commands[i] = command;
            stopped |= interrupted;
            active.retain(|&j| j != i);
        }
    });
    stopped
}

fn collect(value: &toml::Value, rows: &mut Vec<toml::Value>) {
    match value {
        toml::Value::Table(table) => {
            if table.get("check").and_then(|c| c.as_str()).is_some() {
                rows.push(value.clone());
            }
            for value in table.values() {
                collect(value, rows);
            }
        }
        toml::Value::Array(values) => {
            for value in values {
                collect(value, rows);
            }
        }
        _ => {}
    }
}

#[test]
#[ignore = "runs selected declared rows in the real working tree"]
fn selected_real_rows() {
    let selected: Vec<String> = serde_json::from_str(
        &std::env::var("EXACT_LOOP_ROWS").expect("name the declared commands as JSON"),
    )
    .unwrap();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let directory = root.join("target/hourly-selected-dispatch");
    std::fs::create_dir_all(&directory).unwrap();
    let units = Units::load(root, None).unwrap();
    let mut commands: Vec<_> = commands_for(&units, Platform::host().unwrap())
        .into_iter()
        .filter(|c| selected.contains(&c.command))
        .collect();
    assert_eq!(commands.len(), selected.len(), "every requested row is declared on this host");
    for c in &mut commands {
        c.status = "not_started".into();
    }
    parallel(root, &units, &mut commands, Instant::now(), 2, 6, ProcessorClass::detect(root));
    crate::write_json(&directory.join("selected.json"), &commands).unwrap();
    for row in commands {
        #[cfg(debug_assertions)]
        println!(
            "{}: {} builds={} admissions={:?}",
            row.command, row.status, row.dispatch_work.build_requests, row.shared_resources
        );
        #[cfg(not(debug_assertions))]
        println!("{}: {} admissions={:?}", row.command, row.status, row.shared_resources);
        assert_eq!(row.status, "passed", "{row:?}");
    }
}
