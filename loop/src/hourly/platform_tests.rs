use super::{commands_for, Command, Platform, Units};

const MAIN_WORKSPACE: [&str; 3] = [
    "cargo test --workspace --no-fail-fast",
    "cargo clippy --workspace --all-targets --keep-going",
    "cargo fmt --all -- --check",
];

#[test]
fn only_rows_that_declare_linux_leave_the_real_macos_command_list() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let units = Units::load(root, None).unwrap();
    let linux = commands_for(&units, Platform::Linux);
    let macos = commands_for(&units, Platform::Macos);
    let mut expected = super::commands(&units);
    let scheduled: Vec<&str> = expected.iter().flat_map(|c| &c.units).map(String::as_str).collect();
    let declared: std::collections::BTreeSet<&str> = units
        .units
        .iter()
        .filter(|u| u.platform == Some(Platform::Linux) && !u.daily)
        .filter(|u| scheduled.contains(&u.id.as_str()))
        .map(|u| u.id.as_str())
        .collect();
    let moved: std::collections::BTreeSet<&str> =
        linux.iter().flat_map(|c| &c.units).map(String::as_str).collect();
    assert_eq!(moved, declared);
    let mut index = 0;
    expected.retain_mut(|command| {
        command.units.retain(|id| {
            !declared.contains(id.as_str()) && units.units.iter().any(|u| u.id == *id && !u.daily)
        });
        index += 1;
        index <= MAIN_WORKSPACE.len() || !command.units.is_empty()
    });
    assert_eq!(ordered(&macos), ordered(&expected));
    let rows: usize = macos.iter().map(|command| command.units.len()).sum();
    println!("macOS: {} commands, {rows} declared rows; Linux: {} rows", macos.len(), moved.len());
    for (host, commands) in [("macOS", &macos), ("Linux", &linux)] {
        println!("{host}");
        super::Dispatch::new(root, &units, commands).announce(&units, commands);
    }
}

#[test]
fn a_hostless_row_runs_on_macos_and_linux_refuses_apple_rows_and_unbudgeted_timing() {
    let repo = crate::tests::Repo::new();
    let row = |platform: &str, holds: &str| {
        format!("---\ncheck = \"true # row\"\ngate = false\n{platform}paths = [\"leaf\"]\n{holds}")
    };
    let linux = "platform = \"linux\"\n";
    let apple = "row-000: a row that holds the simulator or an Apple cache runs on macOS; remove platform = \"linux\"";
    for holds in [
        "exclusive = [\"simulator\"]\n",
        "exclusive = [\"simulator\"]\nsimulator_slots = 1\n",
        "exclusive = [\"cache:apple-fixture\"]\n",
    ] {
        repo.write_units(&row(linux, holds));
        let error = Units::load(repo.directory.path(), None).err();
        assert_eq!(error.as_deref(), Some(apple), "{holds}");
        for platform in ["", "platform = \"macos\"\n"] {
            repo.write_units(&row(platform, holds));
            let units = Units::load(repo.directory.path(), None).unwrap();
            assert_eq!(units.units[0].hourly_host(), Platform::Macos, "{platform}{holds}");
        }
    }
    // A timed row is judged by the budget of the host it runs on, whichever way it got there.
    let budget =
        "row-000: set a positive linux_budget_ms before assigning a timed or quiet row to Linux";
    for timed in ["budget_ms = 500\n", "measured_ms = 200\n", "quiet = true\n"] {
        repo.write_units(&row("", timed));
        let units = Units::load(repo.directory.path(), None).unwrap();
        assert_eq!(units.units[0].hourly_host(), Platform::Macos);
        assert!(commands_for(&units, Platform::Linux).iter().all(|c| c.units.is_empty()));
        repo.write_units(&row(linux, timed));
        assert_eq!(Units::load(repo.directory.path(), None).err().as_deref(), Some(budget));
        repo.write_units(&row(linux, &format!("{timed}linux_budget_ms = 100\n")));
        let units = Units::load(repo.directory.path(), None).unwrap();
        assert_eq!(units.units[0].hourly_host(), Platform::Linux);
    }
}

#[test]
fn publisher_and_reader_need_the_same_hourly_platform() {
    let repo = crate::tests::Repo::new();
    repo.write_units(
        r#"
---
check = "cargo test -p leaf"
gate = false
paths = ["leaf"]
exclusive = ["cache:fixture"]
publishes = "cache:fixture"
---
check = "cargo test -p leaf -- read_fixture"
gate = false
platform = "linux"
paths = ["leaf"]
prebuilt = ["cache:fixture"]
"#,
    );
    let error = Units::load(repo.directory.path(), None).err().unwrap();
    assert!(error.contains("publisher on the same platform"), "{error}");
}

#[test]
fn hourly_partition_keeps_the_order_of_commands_and_grouped_rows() {
    let repo = crate::tests::Repo::new();
    repo.write_units(
        r#"
---
check = "true # grouped"
gate = false
platform = "linux"
paths = ["leaf"]
---
check = "true # second"
gate = false
paths = ["leaf"]
---
check = "true # grouped"
gate = false
platform = "macos"
package = "leaf"
---
check = "true # grouped"
gate = false
package = "app"
---
check = "true # linux second"
gate = false
platform = "linux"
paths = ["leaf"]
---
check = "true # grouped"
gate = false
platform = "linux"
package = "spare"
"#,
    );
    let units = Units::load(repo.directory.path(), None).unwrap();
    let macos = commands_for(&units, Platform::Macos);
    let linux = commands_for(&units, Platform::Linux);
    let macos_expected = [
        (MAIN_WORKSPACE[0], vec![]),
        (MAIN_WORKSPACE[1], vec![]),
        (MAIN_WORKSPACE[2], vec![]),
        ("true # grouped", vec!["row-002", "row-003"]),
        ("true # second", vec!["row-001"]),
    ];
    let linux_expected =
        [("true # grouped", vec!["row-000", "row-005"]), ("true # linux second", vec!["row-004"])];
    assert_eq!(first_difference(&macos, &macos_expected), None);
    assert_eq!(first_difference(&linux, &linux_expected), None);

    let refuses_at = |commands: &[Command], expected: &[Selection<'_>], index, name| {
        let actual = ordered(commands);
        assert_eq!(first_difference(commands, expected), Some(index), "{name}");
        println!("{name}: expected {:?}, got {:?}", expected[index], actual[index]);
    };
    let mut leaked = macos.clone();
    leaked[3].units.insert(0, "row-000".into());
    refuses_at(&leaked, &macos_expected, 3, "Linux row left in a Mac group");

    let mut workspace_on_linux = linux;
    workspace_on_linux.insert(0, macos[0].clone());
    refuses_at(&workspace_on_linux, &linux_expected, 0, "workspace command due on Linux");

    let mut swapped = macos;
    swapped.swap(3, 4);
    refuses_at(&swapped, &macos_expected, 3, "two groups swapped");
}

type Selection<'a> = (&'a str, Vec<&'a str>);

fn ordered(commands: &[Command]) -> Vec<Selection<'_>> {
    commands
        .iter()
        .map(|c| (c.command.as_str(), c.units.iter().map(String::as_str).collect()))
        .collect()
}

fn first_difference(commands: &[Command], expected: &[Selection<'_>]) -> Option<usize> {
    let actual = ordered(commands);
    (0..actual.len().max(expected.len())).find(|&i| actual.get(i) != expected.get(i))
}

#[test]
fn a_linux_row_needs_its_own_processor_budget() {
    let repo = crate::tests::Repo::new();
    for (path, header, id) in [
        ("loop/tables/units/timed.toml", "", "timed"),
        ("copied/timed.toml", "[[verification]]\n", "copied/timed.toml#verification[0]"),
    ] {
        for field in ["budget_ms = 500", "quiet = true", "measured_ms = 400"] {
            let row = format!(
                "{header}check = 'true'\ngate = false\nplatform = 'linux'\npaths = ['leaf']\n{field}\n"
            );
            repo.write(path, &row);
            let error = Units::load(repo.directory.path(), None).err().expect(field);
            assert_eq!(
                error,
                format!("{id}: set a positive linux_budget_ms before assigning a timed or quiet row to Linux")
            );
            println!("{id} with {field}: {error}");
            repo.write(path, &format!("{row}linux_budget_ms = 0\n"));
            assert_eq!(Units::load(repo.directory.path(), None).err().unwrap(), error);
            repo.write(path, &(row + "linux_budget_ms = 50\n"));
            let units = Units::load(repo.directory.path(), None).unwrap();
            let unit = units.units.iter().find(|u| u.id == id).unwrap();
            assert_eq!(unit.linux_budget_ms, Some(50));
        }
        std::fs::remove_file(repo.directory.path().join(path)).unwrap();
    }
}

#[test]
fn linux_quiet_readings_use_the_strictest_declared_budget_in_a_group() {
    let repo = crate::tests::Repo::new();
    repo.write_units(
        r#"
---
check = "true"
gate = false
platform = "linux"
paths = ["leaf"]
budget_ms = 500
linux_budget_ms = 50
quiet = true
---
check = "true"
gate = false
platform = "linux"
package = "leaf"
linux_budget_ms = 100
"#,
    );
    let root = repo.directory.path();
    let units = Units::load(root, None).unwrap();
    let mut command = commands_for(&units, Platform::Linux).pop().unwrap();
    assert_eq!(command.units, ["row-000", "row-001"]);
    let unit = super::unit_for(&units, &command).unwrap();
    assert!(!super::run_one(
        root,
        &mut command,
        (&units, Some(unit)),
        super::Deadline::new(super::Instant::now(), super::Duration::from_secs(10)),
        Some(super::ProcessorClass::Uncalibrated),
        true,
        |_, _, _| Ok(crate::process::Output {
            success: true,
            code: Some(0),
            cpu_ms: 51,
            ..Default::default()
        }),
    ));
    assert!(command.budget_judged);
    assert_eq!(command.readings_ms, [51; 3]);
    assert_eq!(command.status, "failed");
    assert!(command.log_tail.as_deref().unwrap().contains("budget 50 ms"));
    command.readings_ms.clear();
    assert!(!super::run_one(
        root,
        &mut command,
        (&units, Some(unit)),
        super::Deadline::new(super::Instant::now(), super::Duration::from_secs(10)),
        None,
        true,
        crate::process::shell,
    ));
    assert_eq!(command.status, "passed");
    assert_eq!(command.readings_ms.len(), 1);
    assert!(!command.budget_judged);
}

#[test]
fn a_linux_row_is_ordered_by_its_recorded_reading_as_a_macos_row_is() {
    let repo = crate::tests::Repo::new();
    let row = |name: &str, platform: &str| {
        format!("---\ncheck = \"true # {name}\"\ngate = false\nplatform = \"{platform}\"\npaths = [\"leaf\"]\n")
    };
    let rows = ["short", "long", "budgeted"];
    for platform in [Platform::Linux, Platform::Macos] {
        let name = if platform == Platform::Linux { "linux" } else { "macos" };
        let budgeted = format!("{}linux_budget_ms = 7000\n", row("budgeted", name));
        repo.write_units(&format!("{}{}{budgeted}", row("short", name), row("long", name)));
        let units = Units::load(repo.directory.path(), None).unwrap();
        let commands: Vec<_> = commands_for(&units, platform)
            .into_iter()
            .filter(|c| rows.iter().any(|r| c.command == format!("true # {r}")))
            .collect();
        let reading = |r: &str, s: f64| {
            format!("{{\"command\":\"true # {r}\",\"seconds\":{s},\"build_seconds\":0.0}}\n")
        };
        let text =
            [reading("short", 5.0), reading("long", 50.0), reading("budgeted", 1.0)].concat();
        let recorded = super::timings::Timings::parse_at("fixture.jsonl", &text, || {}).unwrap();
        let seconds = |commands: &[Command]| -> Vec<(String, f64)> {
            super::layout::jobs_with_timings(&units, commands, &recorded)
                .into_iter()
                .zip(commands)
                .map(|(job, c)| (c.command.clone(), job.seconds))
                .collect()
        };
        // A Linux row's budget, where it has one, orders it; otherwise its reading does.
        let budget = if platform == Platform::Linux { 7.0 } else { 1.0 };
        let mut got = seconds(&commands);
        got.sort_by(|a, b| a.0.cmp(&b.0));
        let expected = [("true # budgeted", budget), ("true # long", 50.0), ("true # short", 5.0)];
        let expected: Vec<_> = expected.iter().map(|(c, s)| (c.to_string(), *s)).collect();
        assert_eq!(got, expected, "{platform:?}");
    }
}
