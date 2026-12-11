#[test]
fn blocking_scrub_removes_compiler_documentation_and_runner_overrides() {
    for name in [
        "RUSTFLAGS",
        "CARGO_ENCODED_RUSTFLAGS",
        "CARGO_BUILD_RUSTFLAGS",
        "RUSTDOCFLAGS",
        "CARGO_ENCODED_RUSTDOCFLAGS",
        "CARGO_BUILD_RUSTDOCFLAGS",
        "RUSTC",
        "RUSTC_WRAPPER",
        "RUSTDOC",
        "RUSTDOC_WRAPPER",
        "CARGO_BUILD_RUSTC_WRAPPER",
        "CARGO_BUILD_RUSTDOC",
        "CARGO_PROFILE_DEV_OPT_LEVEL",
        "CARGO_TARGET_AARCH64_APPLE_DARWIN_RUNNER",
        "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS",
        "CARGO_TARGET_AARCH64_APPLE_DARWIN_RUSTDOCFLAGS",
        "CARGO_BUILD_TARGET",
        "RUST_TEST_NOCAPTURE",
        "CARGO_TERM_COLOR",
        "CARGO_TERM_QUIET",
        "CARGO_TERM_VERBOSE",
        "CARGO_TERM_PROGRESS_WHEN",
    ] {
        assert!(super::scrubbed(name), "{name} survives the blocking scrub");
    }
    for name in [
        "CARGO_TARGET_DIR",
        "CARGO_HOME",
        "CARGO_BUILD_JOBS",
        "CARGO_INCREMENTAL",
        "CARGO_BUILD_TARGET_DIR",
        "RUST_TEST_THREADS",
    ] {
        assert!(!super::scrubbed(name), "{name} is not an override");
    }
}

#[test]
fn caller_cargo_configuration_outside_the_tree_keys_receipts() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("outer/checkout");
    let home = directory.path().join("cargo-home");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    let digest = || super::configuration_digest(&root, Some(&home)).unwrap();
    let clean = digest();
    let mut seen = vec![clean.clone()];
    for file in [
        home.join("config.toml"),
        home.join("config"),
        directory.path().join("outer/.cargo/config.toml"),
        root.join(".cargo/config"),
    ] {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "[build]\nrustflags = [\"--cfg\", \"gate_seed\"]\n").unwrap();
        let seeded = digest();
        assert!(!seen.contains(&seeded), "{} left the receipt tools unchanged", file.display());
        seen.push(seeded);
        std::fs::remove_file(&file).unwrap();
        assert_eq!(digest(), clean, "{} was not the only change", file.display());
    }
    std::fs::create_dir(home.join("config.toml")).unwrap();
    let refusal = super::configuration_digest(&root, Some(&home)).unwrap_err();
    assert!(refusal.contains("config.toml") && refusal.contains("readable file"), "{refusal}");
}

#[test]
fn cargo_config_precedence_and_alias_symlinks_key_receipts() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("outer/checkout");
    let home = directory.path().join("cargo-home");
    let ancestor = directory.path().join("outer/.cargo/config.toml");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(ancestor.parent().unwrap()).unwrap();
    std::fs::write(&ancestor, "[build]\nrustflags = [\"--cfg\", \"ancestor\"]\n").unwrap();
    let digest = || super::configuration_digest(&root, Some(&home)).unwrap();
    let base = digest();
    // Adding $CARGO_HOME/config as a symlink to an already-seen ancestor config changes the key.
    std::os::unix::fs::symlink(&ancestor, home.join("config")).unwrap();
    let aliased = digest();
    assert_ne!(aliased, base, "symlinking CARGO_HOME/config to an ancestor config kept the key");
    std::fs::remove_file(home.join("config")).unwrap();
    assert_eq!(digest(), base);
    // In one directory, Cargo reads `config` over `config.toml` when both exist.
    std::fs::write(home.join("config.toml"), "[term]\ncolor = \"always\"\n").unwrap();
    let toml_only = digest();
    assert_ne!(toml_only, base);
    std::fs::write(home.join("config"), "[term]\ncolor = \"never\"\n").unwrap();
    let both = digest();
    assert_ne!(both, toml_only);
    std::fs::write(home.join("config.toml"), "[term]\ncolor = \"auto\"\n").unwrap();
    assert_eq!(digest(), both, "editing a shadowed config.toml changed the active key");
    std::fs::remove_file(home.join("config")).unwrap();
    let revealed = digest();
    assert_ne!(revealed, both);
    assert_ne!(revealed, toml_only);
    // An empty ancestor config symlinked at $CARGO_HOME/config shadows $CARGO_HOME/config.toml.
    std::fs::write(&ancestor, "").unwrap();
    std::fs::write(home.join("config.toml"), "[build]\nrustflags = [\"--cfg\", \"home_only\"]\n")
        .unwrap();
    let shadowed_before = digest();
    std::os::unix::fs::symlink(&ancestor, home.join("config")).unwrap();
    let shadowed_after = digest();
    assert_ne!(
        shadowed_after, shadowed_before,
        "symlinking CARGO_HOME/config to an empty ancestor config kept a shadowed config.toml key"
    );
}

#[test]
fn included_cargo_configuration_keys_receipts_through_every_form_and_a_cycle() {
    let directory = tempfile::tempdir().unwrap();
    let (root, home) = (directory.path().join("checkout"), directory.path().join("home"));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::create_dir_all(home.join("nested")).unwrap();
    let digest = || super::configuration_digest(&root, Some(&home)).unwrap();
    let write = |name: &str, text: &str| std::fs::write(home.join(name), text).unwrap();
    let flags = "[build]\nrustflags = [\"--cfg\", \"gate_seed\"]\n";
    for (form, included) in [
        ("include = \"flags.toml\"\n", "flags.toml"),
        ("include = [\"other.toml\", \"nested/flags.toml\"]\n", "nested/flags.toml"),
        ("[[include]]\npath = \"flags.toml\"\noptional = true\n", "flags.toml"),
    ] {
        write(included, "");
        write("config.toml", form);
        let clean = digest();
        write(included, flags);
        assert_ne!(digest(), clean, "{form}: changing only {included} kept the receipt tools");
        std::fs::remove_file(home.join(included)).unwrap();
        assert_ne!(digest(), clean, "{form}: removing {included} kept the receipt tools");
    }
    // A nested include, and a cycle back to the first file, each read once.
    write("config.toml", "include = \"nested/flags.toml\"\n");
    write("nested/flags.toml", "include = [\"../config.toml\", \"deeper.toml\"]\n");
    write("nested/deeper.toml", "");
    let clean = digest();
    write("nested/deeper.toml", flags);
    assert_ne!(digest(), clean, "a file two includes deep kept the receipt tools");
    write("config.toml", "include = 7\n");
    let refusal = super::configuration_digest(&root, Some(&home)).unwrap_err();
    assert!(refusal.contains("config.toml") && refusal.contains("include names"), "{refusal}");
}

#[test]
fn pending_stop_prevents_spawn_and_takes_precedence_over_fast_completion() {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("ran");
    let cmd = shell_command(dir.path(), &format!("touch '{}'; echo witness", marker.display()));
    let mut saw_output = false;
    let err = observed(
        cmd,
        Instant::now() + Duration::from_secs(10),
        || Some("interrupted: pending".into()),
        |_| saw_output = true,
    )
    .err()
    .unwrap();
    assert_eq!(err, "interrupted: pending");
    assert!(!marker.exists(), "command spawned despite pending stop");
    assert!(!saw_output, "observe ran despite pending stop");

    // Second case: stop becomes pending after watcher readiness, immediately before spawn.
    let groups = tempfile::tempdir().unwrap();
    let calls = AtomicUsize::new(0);
    let marker = dir.path().join("after-watch");
    let cmd = shell_command(dir.path(), &format!("touch '{}'; echo witness", marker.display()));
    let mut saw_output = false;
    let err = run_observed_with(
        cmd,
        || false,
        || {
            (calls.fetch_add(1, Ordering::Relaxed) >= 1)
                .then(|| "interrupted: during watcher startup".into())
        },
        true,
        |_| saw_output = true,
        || {
            #[cfg(unix)]
            {
                Watch::start_with(Some(groups.path()), true)
            }
            #[cfg(not(unix))]
            {
                Ok(None)
            }
        },
    )
    .err()
    .unwrap();
    assert_eq!(err, "interrupted: during watcher startup");
    assert!(!marker.exists(), "command spawned despite interrupt during watcher startup");
    assert!(!saw_output, "observe ran after pending stop");

    // Third case: deadline expires during watcher startup, immediately before spawn.
    let exp_calls = AtomicUsize::new(0);
    let marker = dir.path().join("after-watch-expired");
    let cmd = shell_command(dir.path(), &format!("touch '{}'; echo witness", marker.display()));
    let err = run_observed_with(
        cmd,
        || exp_calls.fetch_add(1, Ordering::Relaxed) >= 1,
        || None,
        true,
        |_| {},
        || {
            #[cfg(unix)]
            {
                Watch::start_with(Some(groups.path()), true)
            }
            #[cfg(not(unix))]
            {
                Ok(None)
            }
        },
    )
    .err()
    .unwrap();
    assert!(err.starts_with("budget-exceeded:"), "{err}");
    assert!(!marker.exists(), "command spawned despite expiry during watcher startup");

    // Fourth case: stop becomes pending after spawn while a fast command exits 0.
    let calls = AtomicUsize::new(0);
    let cmd = shell_command(dir.path(), "echo witness");
    let mut saw_output = false;
    let err = observed(
        cmd,
        Instant::now() + Duration::from_secs(10),
        || (calls.fetch_add(1, Ordering::Relaxed) >= 2).then(|| "interrupted: late".into()),
        |_| saw_output = true,
    )
    .err()
    .unwrap();
    assert_eq!(err, "interrupted: late");
    assert!(!saw_output, "observe ran after pending stop");
}

#[cfg(unix)]
#[test]
fn reap_child_groups_verifies_identity_and_propagates_timeout() {
    use super::*;
    use std::os::unix::process::CommandExt;

    let groups = tempfile::tempdir().unwrap();
    let mut unrelated = Command::new("sleep");
    unrelated.arg("300").process_group(0);
    let mut unrelated = unrelated.spawn().unwrap();
    let pid = unrelated.id() as i32;
    let record = groups.path().join(pid.to_string());
    // Stale record whose token and start time do not match the live unrelated process.
    std::fs::write(&record, "exact-watch-stale-999\tThu Jan  1 00:00:00 1970\n").unwrap();
    reap_child_groups_for(groups.path(), Duration::from_secs(2)).unwrap();
    assert!(!record.exists(), "stale record should be cleared");
    assert_eq!(
        unsafe { libc::kill(pid, 0) },
        0,
        "reaper signaled an unrelated process whose PID matched a stale record"
    );

    // With a matching identity and a zero cleanup deadline, reaper fails and retains the record.
    let started = process_lstart(pid).unwrap();
    std::fs::write(&record, format!("sleep 300\t{started}\n")).unwrap();
    let err = reap_child_groups_for(groups.path(), Duration::ZERO).unwrap_err();
    assert!(err.starts_with("cleanup-failed:"), "{err}");
    assert!(record.exists(), "live group record must be kept when cleanup times out");

    // With a normal deadline, reaper kills the verified group and removes the record.
    reap_child_groups_for(groups.path(), Duration::from_secs(5)).unwrap();
    let _ = unrelated.wait();
    assert!(!record.exists(), "reaped group record should be removed");
    assert_ne!(unsafe { libc::kill(-pid, 0) }, 0, "verified group should be dead");
}

#[cfg(unix)]
#[test]
fn leader_matches_reads_wide_ps_output_under_80_columns() {
    use super::*;
    use std::os::unix::process::CommandExt;

    // Spawn a process group leader with an exact-watch token well past column 80, matching Watch::start.
    let token = "exact-watch-wide-9876543210";
    let mut watcher = Command::new("sh");
    watcher
        .args([
            "-c",
            "sleep 300",
            "sh",
            "01234567890123456789012345678901234567890123456789",
            token,
        ])
        .process_group(0);
    let mut watcher = watcher.spawn().unwrap();
    let pid = watcher.id() as i32;
    let started = process_lstart(pid).unwrap();

    // Even when COLUMNS=80 is inherited, `ps -ww` must not truncate the token.
    let prev = std::env::var_os("COLUMNS");
    std::env::set_var("COLUMNS", "80");
    let matched = leader_matches(pid, token, &started);
    match prev {
        Some(v) => std::env::set_var("COLUMNS", v),
        None => std::env::remove_var("COLUMNS"),
    }

    unsafe {
        libc::kill(-pid, libc::SIGKILL);
    }
    let _ = watcher.wait();
    assert_eq!(matched, Some(true), "leader_matches truncated args at 80 columns");
}
