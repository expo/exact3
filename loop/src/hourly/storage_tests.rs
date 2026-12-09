use super::super::{hourly_on, Platform, Pruning};
use super::{directory, open, prune, Pruned};
use crate::tests::Repo;
use std::fs;

#[test]
fn free_space_floor_refuses_before_dispatch_and_keeps_the_record() {
    let repo = Repo::new();
    let root = repo.directory.path();
    let cache = repo.cache.path();
    repo.write(crate::hourly::timings::FILE, "");
    repo.write_units(
        r#"
---
check = "printf x >> target/dispatched"
gate = false
platform = "linux"
paths = ["leaf"]
"#,
    );
    repo.commit();
    let run = |pruning, floor| {
        hourly_on(
            root,
            cache,
            Platform::Linux,
            pruning,
            floor,
            (crate::hourly::Tier::Hourly, &[]),
            crate::hourly::timings::Timings::load,
        )
    };
    let (record, record_path) = run(Pruning::Skip, 0).unwrap().unwrap();
    assert!(record.passed);
    assert_eq!(record.commands.len(), 1);
    let before = fs::read(&record_path).unwrap();
    let marker = root.join("target/dispatched");
    assert_eq!(fs::read(&marker).unwrap(), b"x");

    let refused = run(Pruning::Skip, u64::MAX).unwrap_err();
    let bytes = refused.strip_prefix("hourly-disk-space: ").unwrap();
    let (available, _) = bytes.split_once(" bytes available").unwrap();
    assert!(available.parse::<u64>().unwrap() < u64::MAX);
    assert!(refused.contains(&u64::MAX.to_string()), "{refused}");
    assert!(refused.contains("free disk space"), "{refused}");
    assert!(run(Pruning::Only, u64::MAX).unwrap().is_none());
    assert_eq!(fs::read(marker).unwrap(), b"x");
    assert_eq!(fs::read(record_path).unwrap(), before);
}

#[test]
fn pruning_lists_only_the_root_and_the_removed_directories() {
    use rustix::fs::CWD;
    use std::collections::HashSet;
    use std::time::Instant;

    for width in [8, 64] {
        let repo = tempfile::tempdir().unwrap();
        let hourly = repo.path().join("target/hourly");
        let names: Vec<_> = (0..width).map(|i| format!("{i:064x}")).collect();
        let live: HashSet<_> = names.iter().step_by(2).map(String::as_str).collect();
        for name in &names {
            let dir = hourly.join(name);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("payload"), "fixture").unwrap();
        }

        let removed = width / 2;
        let ceiling = [1 + removed, width + removed, 2 * removed];
        let law = |report: &Pruned| {
            let work = report.work;
            if work == ceiling {
                Ok(work)
            } else {
                Err(format!(
                    "prune work {work:?} exceeds or misses the required counts {ceiling:?}"
                ))
            }
        };
        let start = Instant::now();
        let mut report = prune(open(repo.path()).unwrap().unwrap(), &live, &[]).unwrap();
        let elapsed = start.elapsed();
        assert_eq!(law(&report).unwrap(), ceiling);
        assert_eq!(report.directories, removed);
        println!(
            "{width} entries: {:?} listings/visits/unlinks, {} us",
            report.work,
            elapsed.as_micros()
        );

        // The excess-work seed scans the retained targets using the production walker.
        for name in live {
            report.scan(directory(CWD, hourly.join(name)).unwrap()).unwrap();
        }
        let refusal = law(&report).unwrap_err();
        assert_eq!(report.work, [1 + width, 2 * width, 2 * removed]);
        println!("{width} entries with retained-target scans: {refusal}");
    }
}

#[cfg(target_os = "linux")]
#[test]
fn directory_descent_refuses_a_real_mount_boundary() {
    use rustix::fd::AsFd;
    use rustix::fs::{fstat, CWD};

    let dev = directory(CWD, "/dev").unwrap();
    let shm = directory(CWD, "/dev/shm").unwrap();
    assert_ne!(fstat(&dev).unwrap().st_dev, fstat(&shm).unwrap().st_dev);
    assert_eq!(super::descent(dev.as_fd(), "shm").unwrap_err(), rustix::io::Errno::XDEV);
    let output = super::dispatch_volume(dev, "shm").unwrap();
    assert_eq!(fstat(output).unwrap().st_dev, fstat(shm).unwrap().st_dev);
}

#[test]
#[should_panic(expected = "duplicate hourly target directory")]
fn dispatcher_refuses_two_commands_with_the_same_private_target() {
    use super::super::{commands_for, Dispatch};
    use crate::units::Units;

    let repo = Repo::new();
    repo.write_units(
        r#"
---
package = "leaf"
check = "cargo test -p leaf -- test"
gate = false
platform = "linux"
publishes = "cache:fixture"
exclusive = ["cache:fixture"]
paths = ["leaf"]
"#,
    );
    let units = Units::load(repo.directory.path(), None).unwrap();
    let commands = commands_for(&units, Platform::Linux);
    assert_eq!(commands.len(), 1);
    assert!(Dispatch::new(repo.directory.path(), &units, &commands).targets[0].is_some());
    Dispatch::new(repo.directory.path(), &units, &[commands[0].clone(), commands[0].clone()]);
}

#[test]
fn free_space_floor_reads_hourly_when_present_and_refuses_an_unreadable_volume() {
    let fixture = tempfile::tempdir().unwrap();
    let target = fixture.path().join("target");
    fs::create_dir(&target).unwrap();
    assert!(super::check_free_space(fixture.path(), 0).is_ok());
    assert!(super::check_free_space(fixture.path(), u64::MAX).is_err());
    fs::write(target.join("hourly"), b"not a directory").unwrap();
    let error = super::check_free_space(fixture.path(), 0).unwrap_err();
    assert!(error.contains("hourly-disk-space") && error.contains("target/hourly"), "{error}");
    fs::remove_file(target.join("hourly")).unwrap();
    fs::create_dir(target.join("hourly")).unwrap();
    assert!(super::check_free_space(fixture.path(), 0).is_ok());
    assert!(super::check_free_space(fixture.path(), u64::MAX).is_err());
}

#[test]
fn boundary_stops_one_stale_tree_and_prunes_the_other() {
    let repo = tempfile::tempdir().unwrap();
    let hourly = repo.path().join("target/hourly");
    let stale = hourly.join("a".repeat(64));
    let other = hourly.join("b".repeat(64));
    let nested = stale.join("nested");
    fs::create_dir_all(&nested).unwrap();
    fs::create_dir(&other).unwrap();
    for i in 0..3 {
        let child = nested.join(i.to_string());
        fs::create_dir(&child).unwrap();
        fs::write(child.join("payload"), b"keep").unwrap();
    }
    let names: Vec<_> =
        fs::read_dir(&nested).unwrap().map(|entry| entry.unwrap().file_name()).collect();
    fs::write(nested.join(&names[1]).join("boundary"), b"").unwrap();
    let session = open(repo.path()).unwrap().unwrap();
    let report = super::prune_with(session, &Default::default(), &[], |parent, name| {
        use std::os::unix::ffi::OsStrExt;
        let path = std::path::Path::new(std::ffi::OsStr::from_bytes(name.to_bytes()));
        if rustix::fs::statat(parent, path.join("boundary"), rustix::fs::AtFlags::empty()).is_ok() {
            return Err(rustix::io::Errno::XDEV);
        }
        super::descent(parent, name)
    })
    .unwrap();
    assert!(!nested.join(&names[0]).exists());
    for name in &names[1..] {
        assert_eq!(fs::read(nested.join(name).join("payload")).unwrap(), b"keep");
    }
    assert!(!other.exists());
    assert_eq!(report.directories, 1);
    assert!(report.left.is_empty(), "a partly removed directory was reported as left alone");
    assert_eq!(report.partial, [nested.join(&names[1]).strip_prefix(repo.path()).unwrap()]);
}

#[test]
fn a_lock_released_a_moment_late_is_still_taken() {
    let repo = Repo::new();
    let root = repo.directory.path().canonicalize().unwrap();
    let held = super::lock(&root).unwrap();
    assert!(super::lock(&root).unwrap_err().starts_with("hourly-lock-busy"));
    let release = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(200));
        drop(held);
    });
    super::lock(&root).unwrap();
    release.join().unwrap();
}

#[test]
fn pruning_every_tier_keeps_the_daily_target_and_omitting_daily_removes_it() {
    use super::super::{live_targets, Tier};
    use crate::units::Units;

    let repo = Repo::new();
    let root = repo.directory.path().canonicalize().unwrap();
    repo.write_units(
        r#"
---
package = "leaf"
check = "cargo test -p leaf -- first"
gate = false
platform = "linux"
paths = ["leaf"]
---
package = "leaf"
check = "cargo test -p leaf -- second"
gate = false
platform = "linux"
publishes = "cache:daily"
exclusive = ["cache:daily"]
daily = true
paths = ["leaf"]
"#,
    );
    let units = Units::load(&root, None).unwrap();
    let daily_live = live_targets(&root, &units, Platform::Linux, &[Tier::Daily]);
    assert_eq!(daily_live.len(), 1, "{daily_live:?}");
    let daily_dir = root.join("target/hourly").join(&daily_live[0]);
    let stale_dir = root.join("target/hourly").join("2".repeat(64));
    let records = repo.cache.path().join("daily");
    let prepare = || {
        for (dir, file, bytes) in [
            (&daily_dir, "payload", "daily"),
            (&stale_dir, "payload", "stale"),
            (&records, "record.json", "{}"),
        ] {
            fs::create_dir_all(dir).unwrap();
            fs::write(dir.join(file), bytes).unwrap();
        }
    };
    let kept = || -> Result<(), String> {
        match (fs::read(daily_dir.join("payload")), fs::read(records.join("record.json"))) {
            (Ok(target), Ok(record))
                if target == b"daily" && record == b"{}" && !stale_dir.exists() =>
            {
                Ok(())
            }
            (target, record) => Err(format!(
                "daily target {target:?}, daily record {record:?}, stale left {}",
                stale_dir.exists()
            )),
        }
    };

    prepare();
    let all = live_targets(&root, &units, Platform::Linux, &Tier::EVERY);
    super::prune_before_run(&root, repo.cache.path(), &units, &all, Pruning::Only).unwrap();
    kept().unwrap();

    // The seed keeps only the hourly tier's targets, as a prune without the daily tier would.
    prepare();
    let hourly = live_targets(&root, &units, Platform::Linux, &[Tier::Hourly]);
    super::prune_before_run(&root, repo.cache.path(), &units, &hourly, Pruning::Only).unwrap();
    let refusal = kept().unwrap_err();
    assert!(refusal.starts_with("daily target Err("), "{refusal}");
}
