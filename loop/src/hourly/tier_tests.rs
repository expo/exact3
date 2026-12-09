//! The daily tier: nonblocking rows it runs instead of the hourly loop, and nothing else.
use super::{commands_in, hourly_on, Command, Pruning, Tier, Timings, WORKSPACE};
use crate::tests::Repo;
use crate::units::{Platform, Units};

const ROWS: &str = r#"
---
check = "touch target/ran-hourly"
gate = false
platform = "linux"
paths = ["leaf"]
---
check = "touch target/ran-daily"
gate = false
daily = true
platform = "linux"
paths = ["leaf"]
---
check = "cargo test --offline -p leaf --lib"
gate = false
daily = true
paths = ["leaf"]
"#;

#[test]
fn a_blocking_daily_unit_is_refused() {
    let repo = Repo::new();
    let row = "---\ncheck = \"cargo test -p leaf\"\ngate = GATE\nbudget_ms = 1000\npackage = \"leaf\"\ndaily = true\n";
    repo.write_units(&row.replace("GATE", "true"));
    let refusal = Units::load(repo.directory.path(), None).err().unwrap();
    assert_eq!(
        refusal,
        "row-000: a blocking unit may not be daily; drop daily or declare gate = false"
    );
    repo.write_units(&row.replace("GATE", "false"));
    let units = Units::load(repo.directory.path(), None).unwrap();
    assert!(units.units.iter().any(|u| u.id == "row-000" && u.daily));
}

/// A tier's commands are exactly its units on the host, with the workspace commands hourly.
fn selects_its_rows(
    units: &Units,
    platform: Platform,
    tier: Tier,
    commands: &[Command],
) -> Result<(), String> {
    let mut expected: Vec<_> = units
        .units
        .iter()
        .filter(|u| u.hourly_host() == platform && tier.runs(Some(u)))
        .map(|u| u.id.as_str())
        .collect();
    let mut selected: Vec<_> =
        commands.iter().flat_map(|c| c.units.iter().map(String::as_str)).collect();
    expected.sort_unstable();
    selected.sort_unstable();
    let workspace = commands.iter().filter(|c| c.units.is_empty()).count();
    let workspace_due =
        if platform == Platform::Macos && tier != Tier::Daily { WORKSPACE.len() } else { 0 };
    if selected != expected || workspace != workspace_due {
        return Err(format!(
            "{tier:?} on {platform:?} selected {selected:?} and {workspace} workspace commands; expected {expected:?} and {workspace_due}"
        ));
    }
    Ok(())
}

#[test]
fn each_tier_selects_its_rows_and_a_selection_ignoring_the_tier_is_refused() {
    let repo = Repo::new();
    repo.write_units(ROWS);
    let units = Units::load(repo.directory.path(), None).unwrap();
    for platform in [Platform::Linux, Platform::Macos] {
        for tier in [Tier::Hourly, Tier::Daily, Tier::All] {
            let commands = commands_in(&units, platform, tier);
            selects_its_rows(&units, platform, tier, &commands).unwrap();
        }
        // The seed ignores --tier: every tier gets every row.
        let ignored = commands_in(&units, platform, Tier::All);
        for tier in [Tier::Hourly, Tier::Daily] {
            assert!(selects_its_rows(&units, platform, tier, &ignored).is_err(), "{tier:?}");
        }
    }
    let daily = commands_in(&units, Platform::Linux, Tier::Daily);
    assert_eq!(
        daily.iter().map(|c| c.command.as_str()).collect::<Vec<_>>(),
        ["touch target/ran-daily"]
    );
}

#[cfg(unix)]
#[test]
fn a_run_takes_only_its_tier_and_records_it() {
    let repo = Repo::new();
    repo.write_units(ROWS);
    repo.commit();
    let root = repo.directory.path();
    let run = |tier, only: &[String]| {
        hourly_on(root, repo.cache.path(), Platform::Linux, Pruning::Skip, 0, (tier, only), |_| {
            Ok(Timings::default())
        })
    };
    for (tier, ran, directory) in [
        (Tier::Hourly, &["ran-hourly"][..], "hourly"),
        (Tier::Daily, &["ran-daily"][..], "daily"),
        (Tier::All, &["ran-hourly", "ran-daily"][..], "all-tiers"),
    ] {
        for marker in ["ran-hourly", "ran-daily"] {
            let _ = std::fs::remove_file(root.join("target").join(marker));
        }
        let (record, path) = run(tier, &[]).unwrap().unwrap();
        assert!(record.passed, "{record:?}");
        assert_eq!(record.tier, tier);
        assert_eq!(record.commands.len(), ran.len(), "{:?}", record.commands);
        assert!(path.starts_with(repo.cache.path().join(directory)), "{path:?}");
        for marker in ["ran-hourly", "ran-daily"] {
            let ran_here = root.join("target").join(marker).exists();
            assert_eq!(ran_here, ran.contains(&marker), "{tier:?} {marker}");
        }
        let saved: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["tier"], tier.name());
    }
    let refusal = run(Tier::Hourly, &["row-001".into()]).unwrap_err();
    assert!(refusal.contains("row-001: daily unit (use --tier daily or --tier all)"), "{refusal}");
    let (subset, path) = run(Tier::Daily, &["row-001".into()]).unwrap().unwrap();
    assert_eq!(subset.subset.unwrap().flags, ["--only", "row-001", "--tier", "daily"]);
    assert!(path.starts_with(repo.cache.path().join("daily-subset")), "{path:?}");
}

#[test]
fn a_daily_reader_runs_its_hourly_publisher_and_an_hourly_reader_refuses_a_daily_one() {
    let repo = Repo::new();
    let rows = |publisher: bool, reader: bool| {
        format!(
            r#"
---
check = "cargo test -p leaf"
gate = false
paths = ["leaf"]
exclusive = ["cache:fixture"]
publishes = "cache:fixture"
daily = {publisher}
---
check = "cargo test -p leaf -- read_fixture"
gate = false
paths = ["leaf"]
prebuilt = ["cache:fixture"]
daily = {reader}
"#
        )
    };
    let refusal = "row-001: prebuilt cache cache:fixture is published by row-000 in the daily tier but read in the hourly tier; declare the publisher hourly";
    for (publisher, reader, expected) in [
        (true, false, Some(refusal.to_string())),
        (false, true, None),
        (false, false, None),
        (true, true, None),
    ] {
        repo.write_units(&rows(publisher, reader));
        let loaded = Units::load(repo.directory.path(), None);
        assert_eq!(
            loaded.as_ref().err(),
            expected.as_ref(),
            "publisher daily {publisher}, reader daily {reader}"
        );
        let Ok(units) = loaded else { continue };
        // A daily reader's run publishes the cache it reads; the hourly run keeps its publisher.
        for tier in [Tier::Hourly, Tier::Daily, Tier::All] {
            reads_are_published(&units, &commands_in(&units, Platform::Macos, tier)).unwrap();
        }
        if !publisher && reader {
            // Seed: the daily run takes only daily rows and leaves the hourly publisher out.
            let mut seed = commands_in(&units, Platform::Macos, Tier::Daily);
            for command in &mut seed {
                command.units.retain(|id| units.units.iter().any(|u| u.id == *id && u.daily));
            }
            seed.retain(|command| !command.units.is_empty());
            assert_eq!(
                reads_are_published(&units, &seed),
                Err("row-001 reads cache:fixture, which no row of the run publishes".into())
            );
        }
        let hourly = [(!publisher, "row-000"), (!reader, "row-001")];
        let daily = [(publisher || reader, "row-000"), (reader, "row-001")];
        for (tier, rows) in [(Tier::Hourly, hourly), (Tier::Daily, daily)] {
            let ids: Vec<&str> = rows.into_iter().filter(|r| r.0).map(|r| r.1).collect();
            let selected: Vec<_> = commands_in(&units, Platform::Macos, tier)
                .into_iter()
                .flat_map(|c| c.units)
                .filter(|id| id.starts_with("row-"))
                .collect();
            assert_eq!(
                selected, ids,
                "{tier:?}: publisher daily {publisher}, reader daily {reader}"
            );
        }
    }
}

#[test]
fn a_publisher_reads_no_cache_so_one_step_pulls_every_publisher() {
    let repo = Repo::new();
    let chain = |second: &str| {
        format!(
            r#"
---
check = "cargo test -p leaf -- first"
gate = false
paths = ["leaf"]
exclusive = ["cache:first"]
publishes = "cache:first"
---
check = "cargo test -p leaf -- second"
gate = false
paths = ["leaf"]
exclusive = ["cache:second"]
publishes = "cache:second"
{second}
---
check = "cargo test -p leaf -- read"
gate = false
daily = true
paths = ["leaf"]
prebuilt = ["cache:second"]
"#
        )
    };
    repo.write_units(&chain("prebuilt = [\"cache:first\"]"));
    assert_eq!(
        Units::load(repo.directory.path(), None).err().as_deref(),
        Some("row-001: publish cache:second with one exclusive builder and no prebuilt inputs")
    );
    repo.write_units(&chain(""));
    let units = Units::load(repo.directory.path(), None).unwrap();
    let daily: Vec<_> = commands_in(&units, Platform::Macos, Tier::Daily)
        .into_iter()
        .flat_map(|c| c.units)
        .collect();
    assert_eq!(daily, ["row-001", "row-002"]);
}

/// Each cache a row of the run reads is published by a row of the same run.
fn reads_are_published(units: &Units, commands: &[Command]) -> Result<(), String> {
    let ran = |id: &String| commands.iter().any(|c| c.units.contains(id));
    let publishes = |u: &crate::units::Unit, cache: &String| u.publishes.as_ref() == Some(cache);
    let missing: Vec<_> = units
        .units
        .iter()
        .filter(|u| ran(&u.id))
        .flat_map(|u| u.prebuilt.iter().map(move |cache| (u, cache)))
        .filter(|(_, cache)| units.units.iter().any(|p| publishes(p, cache)))
        .filter(|(_, cache)| !units.units.iter().any(|p| publishes(p, cache) && ran(&p.id)))
        .map(|(u, cache)| format!("{} reads {cache}, which no row of the run publishes", u.id))
        .collect();
    if missing.is_empty() {
        Ok(())
    } else {
        Err(missing.join("; "))
    }
}

/// A reader declared before its publisher and a publisher that writes its product a second
/// into its run, so a reader that does not wait for it reads nothing.
const PUBLISHED: &str = r#"
#[test]
#[ignore]
fn publish() {
    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target");
    std::thread::sleep(std::time::Duration::from_secs(1));
    std::fs::write(out.join("product"), "published").unwrap();
}
#[test]
#[ignore]
fn read() {
    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target");
    assert_eq!(std::fs::read_to_string(out.join("product")).unwrap(), "published");
}
"#;

fn published_rows(publisher_daily: bool, reader_prebuilt: &str) -> String {
    format!(
        r#"
---
check = "cargo test --offline -p leaf --lib -- --ignored --exact read"
gate = false
daily = true
paths = ["leaf"]
{reader_prebuilt}
---
check = "cargo test --offline -p leaf --lib -- --ignored --exact publish"
gate = false
daily = {publisher_daily}
paths = ["leaf"]
exclusive = ["cache:fixture"]
publishes = "cache:fixture"
"#
    )
}

#[cfg(unix)]
#[test]
fn a_daily_run_publishes_the_hourly_cache_its_reader_reads_before_the_reader() {
    let repo = Repo::new();
    repo.write("leaf/src/lib.rs", PUBLISHED);
    repo.command(&["cargo", "fmt", "--all"]);
    let daily = |rows: &str| {
        repo.write_units(rows);
        repo.commit();
        std::fs::remove_file(repo.directory.path().join("target/product")).ok();
        let run = (Tier::Daily, &[][..]);
        hourly_on(
            repo.directory.path(),
            repo.cache.path(),
            Platform::Macos,
            Pruning::Skip,
            0,
            run,
            |_| Ok(Timings::default()),
        )
        .unwrap()
        .unwrap()
        .0
    };
    let record = daily(&published_rows(false, "prebuilt = [\"cache:fixture\"]"));
    assert!(record.passed, "{:?}", record.commands);
    let mut ran: Vec<_> = record.commands.iter().map(|c| (c.units.clone(), &c.status)).collect();
    ran.sort();
    assert_eq!(
        ran,
        [
            (vec!["row-000".to_string()], &"passed".into()),
            (vec!["row-001".into()], &"passed".into())
        ]
    );
    // Seed: the same two rows in the daily run without the reader's edge to its publisher.
    let seed = daily(&published_rows(true, ""));
    assert!(!seed.passed, "{:?}", seed.commands);
    let reader = seed.commands.iter().find(|c| c.units == ["row-000"]).unwrap();
    assert_eq!(reader.status, "failed", "{reader:?}");
}

#[cfg(unix)]
#[test]
fn a_record_advertises_its_own_tier_apple_traces_and_a_refresh_finds_a_daily_row() {
    use super::apple_trace;
    let repo = Repo::new();
    let mac = "---\ncheck = \"true # mac hourly\"\ngate = false\npaths = [\"leaf\"]\n";
    repo.write_units(&format!("{ROWS}{mac}"));
    let trace = |id: &str| serde_json::json!({ "id": id, "command": "true", "provisional": true, "writes": [] });
    let traces = serde_json::to_string(&[trace("row-002"), trace("row-003")]).unwrap();
    repo.write(apple_trace::FILE, &traces);
    repo.commit();
    let root = repo.directory.path();
    for (tier, expected) in [
        (Tier::Hourly, &["row-003"][..]),
        (Tier::Daily, &["row-002"][..]),
        (Tier::All, &["row-002", "row-003"][..]),
    ] {
        let rows = (tier, &[][..]);
        let (record, _) =
            hourly_on(root, repo.cache.path(), Platform::Linux, Pruning::Skip, 0, rows, |_| {
                Ok(Timings::default())
            })
            .unwrap()
            .unwrap();
        assert_eq!(record.provisional_apple_traces, expected, "{tier:?}");
    }
    let units = Units::load(root, None).unwrap();
    // The seed ignores the tier, so an hourly record would advertise the daily row's trace.
    let (ignored, _) = apple_trace::coverage(root, &units, |_| true).unwrap();
    assert_ne!(ignored, ["row-003"]);
    let daily = ["row-002".to_string()];
    let mut every = commands_in(&units, Platform::Macos, Tier::All);
    let requested = apple_trace::request(&units, &mut every, &daily).unwrap();
    assert_eq!(every[requested[0]].units, daily);
    assert_eq!(every[requested[0]].apple_trace_request.as_deref(), Some("row-002"));
    // The seed looks only among hourly commands, as the refresh did before.
    let mut hourly = commands_in(&units, Platform::Macos, Tier::Hourly);
    let refusal = apple_trace::request(&units, &mut hourly, &daily).unwrap_err();
    assert_eq!(refusal, "row-002: name an existing macOS hourly unit");
}

#[cfg(unix)]
#[test]
fn a_daily_run_advertises_the_trace_of_the_hourly_publisher_it_pulls() {
    use super::apple_trace;
    let repo = Repo::new();
    repo.write_units(
        r#"
---
check = "cargo build --offline -p leaf --lib"
gate = false
warm = true
paths = ["leaf"]
exclusive = ["cache:fixture"]
publishes = "cache:fixture"
---
check = "true # reader"
gate = false
daily = true
paths = ["leaf"]
prebuilt = ["cache:fixture"]
"#,
    );
    let trace = serde_json::json!({ "id": "row-000", "command": "true", "provisional": true, "writes": [] });
    repo.write(apple_trace::FILE, &serde_json::to_string(&[trace]).unwrap());
    repo.commit();
    let run = (Tier::Daily, &[][..]);
    let (record, _) = hourly_on(
        repo.directory.path(),
        repo.cache.path(),
        Platform::Macos,
        Pruning::Skip,
        0,
        run,
        |_| Ok(Timings::default()),
    )
    .unwrap()
    .unwrap();
    // Seed: a record that advertises only its tier's rows leaves the pulled publisher's out.
    let ran: Vec<_> = record.commands.iter().flat_map(|c| c.units.clone()).collect();
    assert_eq!(ran, ["row-000", "row-001"]);
    assert_eq!(record.provisional_apple_traces, ["row-000"]);
}

#[test]
fn a_daily_macos_row_never_joins_a_built_in_workspace_command() {
    let repo = Repo::new();
    let command = WORKSPACE[2];
    repo.write_units(&format!(
        "---\ncheck = \"{command}\"\ngate = false\ndaily = true\npaths = [\"leaf\"]\n"
    ));
    let units = Units::load(repo.directory.path(), None).unwrap();
    let entries = |tier| {
        commands_in(&units, Platform::Macos, tier)
            .into_iter()
            .filter(|c| c.command == command)
            .map(|c| c.units)
            .collect::<Vec<_>>()
    };
    assert_eq!(entries(Tier::Hourly), vec![Vec::<String>::new()]);
    assert_eq!(entries(Tier::Daily), vec![vec!["row-000".to_string()]]);
    assert_eq!(entries(Tier::All), vec![Vec::<String>::new(), vec!["row-000".to_string()]]);
    assert!(selects_its_rows(
        &units,
        Platform::Macos,
        Tier::All,
        &commands_in(&units, Platform::Macos, Tier::All)
    )
    .is_ok());
}
