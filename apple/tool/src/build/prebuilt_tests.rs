use super::*;

#[test]
fn authored_inert_is_selected_from_the_compiled_prop() {
    for (body, selected) in [
        ("text \"inert=true\"", false),
        ("column inert=true\n      text \"Ready\"", true),
        ("column inert=false\n      text \"Ready\"", true),
        ("column inert=held\n      text \"Ready\"", true),
    ] {
        let plan = contract::compile(&format!(
            "component App\n  state held = false\n  view\n    {body}\n"
        ))
        .unwrap();
        assert_eq!(authored_inert(&plan), selected, "{body}");
    }
    for kind in [
        ResidentKind::Core,
        ResidentKind::Calls,
        ResidentKind::Canvas,
        ResidentKind::CanvasCalls,
    ] {
        let flags: Vec<_> = Recipe::new(kind).swift_defines().collect();
        assert_eq!(
            flags
                .windows(2)
                .any(|pair| pair == ["-D", "AUTHORED_INERT"]),
            !kind.draws(),
        );
    }
}

#[test]
fn app_specific_canvas_hosts_omit_the_shared_hidden_projection() {
    let caltrain = contract::compile_path(&root().join("apps/caltrain/app.contract")).unwrap();
    assert!(!crate::selection::accessibility_hidden(&caltrain));
    for (kind, expected) in [
        (ResidentKind::Core, true),
        (ResidentKind::Calls, true),
        (ResidentKind::Canvas, false),
        (ResidentKind::CanvasCalls, false),
    ] {
        let flags: Vec<_> = Recipe::new(kind).swift_defines().collect();
        assert_eq!(
            flags.windows(2).any(|pair| pair == ["-D", "ACCESSIBILITY_HIDDEN"]),
            expected,
            "Caltrain and other app-specific hosts decide hidden projection from the plan: {flags:?}",
        );
    }
}

fn workspace_failures(name: &str, create: impl Fn(&Path) -> Result<()>) -> Vec<&'static str> {
    let root =
        std::env::temp_dir().join(format!("exact-ios-workspace-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir(&root).unwrap();
    let work = root.join("target/skelios/host-key-pid");
    let mut failures = Vec::new();
    if create(&work).is_err() || !work.is_dir() {
        failures.push("cold workspace creates its parents");
    } else if create(&work).is_ok() {
        failures.push("workspace creation stays exclusive");
    }
    let blocked = root.join("blocked");
    fs::write(&blocked, "occupied parent").unwrap();
    let blocked = blocked.join("host-key-pid");
    let error = create(&blocked).unwrap_err().to_string();
    if !error.contains(&blocked.display().to_string()) || !error.contains("repair") {
        failures.push("workspace refusal names its path and fix");
    }
    fs::remove_dir_all(root).unwrap();
    failures
}

#[test]
fn cold_build_workspace_and_named_refusals() {
    assert_eq!(workspace_failures("cold", workspace), Vec::<&str>::new());
}

#[test]
fn seeded_missing_workspace_parent_is_refused() {
    assert_eq!(
        workspace_failures("seed", |work| fs::create_dir(work)
            .map_err(|e| e.to_string().into())),
        [
            "cold workspace creates its parents",
            "workspace refusal names its path and fix"
        ]
    );
}

#[test]
fn seeded_shared_workspace_is_refused() {
    assert_eq!(
        workspace_failures("shared", |work| {
            if work.is_dir() {
                Ok(())
            } else {
                workspace(work)
            }
        }),
        ["workspace creation stays exclusive"]
    );
}

fn builder_fixture(name: &str) -> Building {
    let directory =
        std::env::temp_dir().join(format!("exact-ios-builder-{name}-{}", std::process::id()));
    fs::create_dir(&directory).unwrap();
    Building(directory)
}

#[test]
fn builder_marker_unlocks_early_returns_with_an_inherited_descriptor() {
    let cache = builder_fixture("early-return");
    let mut locked = Vec::new();
    for (key, published) in [("available", true), ("bad-holder", false)] {
        let host = cache.0.join(key);
        let holder = host.with_extension(HOST_BUILD_MARKER).join(BUILDER_HOLDER);
        if published {
            fs::create_dir(&host).unwrap();
        } else {
            fs::create_dir(holder.parent().unwrap()).unwrap();
            fs::write(&holder, b"malformed identity").unwrap();
        }
        let lock = host.with_extension("lock");
        let opened = open_builder_lock(&lock).unwrap();
        let inherited = opened.try_clone().unwrap();
        let outcome = claim_host_build_with(
            &host,
            key,
            |_| Ok(opened),
            HOST_BUILD_WAIT,
            builder_wait_notice,
        );
        if published {
            assert!(outcome.unwrap().is_none());
        } else {
            let error = outcome.err().expect("refuse a malformed holder");
            assert!(
                error.to_string().contains("unreadable builder identity"),
                "{error}"
            );
            assert_eq!(fs::read(holder).unwrap(), b"malformed identity");
        }
        let next = open_builder_lock(&lock).unwrap();
        match next.try_lock() {
            Ok(()) => next.unlock().unwrap(),
            Err(error) => locked.push(format!("{key}: {error}")),
        }
        drop(inherited);
    }
    assert!(locked.is_empty(), "{}", locked.join("\n"));
}

#[test]
fn builder_marker_preserves_legacy_staging_and_reclaims_unrecorded_staging() {
    let cache = builder_fixture("unrecorded");
    let host = cache.0.join("resident");
    let legacy = host.with_extension("building");
    fs::create_dir(&legacy).unwrap();
    let legacy_product = legacy.join("unfinished");
    fs::write(&legacy_product, b"older builder's host").unwrap();

    let pending = host.with_extension("building-v1");
    fs::create_dir(&pending).unwrap();
    fs::write(pending.join("holder.tmp"), b"interrupted identity").unwrap();
    fs::write(pending.join("unfinished"), b"abandoned host").unwrap();

    let build = claim_host_build(&host, "resident").unwrap().unwrap();
    assert_eq!(
        fs::read(&legacy_product).expect("legacy staging must survive the claim"),
        b"older builder's host"
    );
    assert_eq!(build.pending, pending);
    assert!(pending.join(BUILDER_HOLDER).is_file());
    assert!(!pending.join("holder.tmp").exists());
    assert!(!pending.join("unfinished").exists());
    fs::write(pending.join("artifact"), b"finished host").unwrap();
    build.publish(&host).unwrap();
    assert_eq!(fs::read(legacy_product).unwrap(), b"older builder's host");
    assert_eq!(fs::read(host.join("artifact")).unwrap(), b"finished host");
    assert!(!host.join(BUILDER_HOLDER).exists());
    assert!(!pending.exists());
}

#[test]
fn builder_wait_times_out_with_one_notice() {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    const CHILD_HOST: &str = "EXACT_TEST_WAITING_BUILDER_HOST";
    const KEY: &str = "resident";
    if let Some(host) = std::env::var_os(CHILD_HOST).map(PathBuf::from) {
        let wait = Duration::from_millis(220);
        let start = Instant::now();
        let error = claim_host_build_with(&host, KEY, open_builder_lock, wait, builder_wait_notice)
            .err()
            .expect("a waiting claimant must time out")
            .to_string();
        assert!(start.elapsed() >= wait);
        assert!(error.contains(KEY), "{error}");
        assert!(
            error.contains(&host.with_extension("lock").display().to_string()),
            "{error}"
        );
        assert!(error.contains("wait for its builder"), "{error}");
        return;
    }

    let cache = builder_fixture("deadline");
    let host = cache.0.join(KEY);
    let lock = open_builder_lock(&host.with_extension("lock")).unwrap();
    lock.lock().unwrap();
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "build::prebuilt::tests::builder_wait_times_out_with_one_notice",
            "--nocapture",
        ])
        .env(CHILD_HOST, &host)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let watchdog = Instant::now() + Duration::from_secs(3);
    while child.try_wait().unwrap().is_none() && Instant::now() < watchdog {
        std::thread::sleep(Duration::from_millis(10));
    }
    let hung = child.try_wait().unwrap().is_none();
    if hung {
        child.kill().unwrap();
    }
    let output = child.wait_with_output().unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    assert!(!hung, "claimant remained blocked on a held lock: {stderr}");
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stdout)
    );
    assert_eq!(
        stderr
            .matches("prebuilt host resident is being built by another process. Waiting.")
            .count(),
        1,
        "{stderr}"
    );
    assert!(!host.exists());
    assert!(!host.with_extension(HOST_BUILD_MARKER).exists());
}

#[test]
fn builder_marker_waits_for_publication_or_reclaims_after_a_kill() {
    use std::os::unix::process::ExitStatusExt;
    use std::process::{Command, Stdio};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    const CHILD_HOST: &str = "EXACT_TEST_BUILD_MARKER_HOST";
    const KEY: &str = "resident";
    if let Some(host) = std::env::var_os(CHILD_HOST).map(PathBuf::from) {
        let builder = claim_host_build(&host, KEY).unwrap().unwrap();
        fs::write(builder.pending.join("unfinished"), b"first build").unwrap();
        fs::write(host.with_extension("ready"), []).unwrap();
        std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink()).unwrap();
        fs::rename(
            builder.pending.join("unfinished"),
            builder.pending.join("artifact"),
        )
        .unwrap();
        builder.publish(&host).unwrap();
        return;
    }

    let mut failures = Vec::new();
    for killed in [false, true] {
        let cache = builder_fixture(if killed { "killed" } else { "published" });
        let host = cache.0.join(KEY);
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "build::prebuilt::tests::builder_marker_waits_for_publication_or_reclaims_after_a_kill",
            ])
            .env(CHILD_HOST, &host)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let ready = host.with_extension("ready");
        let deadline = Instant::now() + Duration::from_secs(10);
        while !ready.is_file() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        if !ready.is_file() {
            let _ = child.kill();
            let status = child.wait().unwrap();
            panic!("resident builder did not claim its marker: {status}");
        }
        let pending = host.with_extension(HOST_BUILD_MARKER);
        let holder = pending.join(BUILDER_HOLDER);
        let before = fs::read(&holder).unwrap();
        let recorded: BuilderIdentity = serde_json::from_slice(&before).unwrap();
        let child_process = process_identity(child.id()).unwrap();
        let (wait_notice, waiting) = mpsc::channel();
        let (send, receive) = mpsc::channel();
        let claimed = host.clone();
        let waiter = std::thread::spawn(move || {
            let outcome = (|| -> Result<&str> {
                let next = claim_host_build_with(
                    &claimed,
                    KEY,
                    open_builder_lock,
                    Duration::from_secs(10),
                    |_| wait_notice.send(()).unwrap(),
                )?;
                let Some(next) = next else {
                    return Ok("cache hit");
                };
                assert!(!next.pending.join("unfinished").exists());
                fs::write(next.pending.join("artifact"), b"second build")
                    .map_err(|e| e.to_string())?;
                next.publish(&claimed)?;
                Ok("rebuilt")
            })();
            send.send(outcome.map_err(|error| error.to_string()))
                .unwrap();
        });

        let started = waiting.recv_timeout(Duration::from_secs(10));
        let early = receive.try_recv();
        let after = fs::read(&holder);
        if killed {
            child.kill().unwrap();
        } else {
            drop(child.stdin.take());
        }
        // A dead builder must be reclaimable even before its parent reaps it.
        let outcome = match early {
            Err(mpsc::TryRecvError::Empty) => receive.recv_timeout(Duration::from_secs(10)).ok(),
            _ => {
                failures.push(format!(
                    "killed={killed}: returned before release: {early:?}"
                ));
                early.ok()
            }
        };
        let status = child.wait().unwrap();
        waiter.join().unwrap();
        started.unwrap();
        assert_eq!(after.unwrap(), before);
        assert_eq!(recorded.pid, child.id());
        assert_eq!(Some(recorded.process), child_process);
        if killed {
            assert_eq!(status.signal(), Some(libc::SIGKILL));
        } else {
            assert!(status.success(), "{status}");
        }
        let expected = if killed { "rebuilt" } else { "cache hit" };
        if !matches!(outcome, Some(Ok(value)) if value == expected) {
            failures.push(format!(
                "killed={killed}: expected {expected}, got {outcome:?}"
            ));
        } else {
            let bytes = if killed {
                b"second build".as_slice()
            } else {
                b"first build".as_slice()
            };
            assert_eq!(fs::read(host.join("artifact")).unwrap(), bytes);
            assert!(!pending.exists());
            assert!(!host.join(BUILDER_HOLDER).exists());
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn builder_marker_reclaims_a_recycled_pid() {
    let cache = builder_fixture("recycled");
    let host = cache.0.join("resident");
    let pending = host.with_extension(HOST_BUILD_MARKER);
    fs::create_dir(&pending).unwrap();
    let holder = pending.join("holder.json");
    let pid = std::process::id();
    let process = exact_session_host::lease::process_identity(pid)
        .unwrap()
        .unwrap();
    let record = |process: &str| serde_json::json!({"pid": pid, "process": process}).to_string();
    fs::write(&holder, record(&process)).unwrap();
    assert!(claim_host_build(&host, "resident")
        .err()
        .expect("a live builder must retain its marker")
        .to_string()
        .contains("wait for its builder"));
    assert_eq!(fs::read_to_string(&holder).unwrap(), record(&process));
    let previous = BuilderIdentity {
        pid,
        process: "a different process start".into(),
    };
    fs::write(&holder, record(&previous.process)).unwrap();
    workspace(&cache.0.join(format!("target/skelios/host-resident-{pid}"))).unwrap();
    workspace(&previous.work_path(&cache.0, "resident")).unwrap();
    let next = claim_host_build(&host, "resident")
        .expect("take over a recycled pid's marker")
        .unwrap();
    workspace(&next.owner.work_path(&cache.0, "resident"))
        .expect("a recycled pid must have a fresh build workspace");
    let recorded: serde_json::Value = serde_json::from_slice(&fs::read(holder).unwrap()).unwrap();
    assert_eq!(recorded["pid"], pid);
    assert_eq!(recorded["process"], process);
    let inherited = next._lock.0.try_clone().unwrap();
    drop(next);
    let retry = claim_host_build(&host, "resident")
        .expect("claim again after an aborted build")
        .unwrap();
    fs::write(pending.join("artifact"), b"finished host").unwrap();
    retry.publish(&host).unwrap();
    assert!(!pending.exists());
    assert!(!host.join(BUILDER_HOLDER).exists());
    assert_eq!(fs::read(host.join("artifact")).unwrap(), b"finished host");
    assert!(claim_host_build(&host, "resident").unwrap().is_none());
    drop(inherited);
}

struct Restoring(PathBuf, Vec<u8>);
impl Drop for Restoring {
    fn drop(&mut self) {
        fs::write(&self.0, &self.1).expect("restore the seeded host input");
    }
}

#[test]
#[ignore = "rebuilds a simulator host after changing an owned Swift input"]
fn prebuilt_input_change_rebuilds_and_corruption_is_refused() {
    let mut stages = Vec::new();
    let initial_started = std::time::Instant::now();
    let first = prepare(|name| {
        stages.push(name.to_owned());
        Ok(())
    })
    .unwrap();
    eprintln!(
        "initial host build: {} ms; stages {stages:?}",
        initial_started.elapsed().as_millis()
    );
    validate(&first, "control").unwrap();
    let mut reused = Vec::new();
    assert_eq!(
        prepare(|name| {
            reused.push(name.to_owned());
            Ok(())
        })
        .unwrap(),
        first
    );
    assert!(reused.is_empty(), "a warm host compiles: {reused:?}");
    let input = root().join("apple/development/Input.swift");
    let saved = Restoring(input.clone(), fs::read(&input).unwrap());
    let mut changed = saved.1.clone();
    changed.extend_from_slice(
        format!("\n// Cache input mutation {}.\n", std::process::id()).as_bytes(),
    );
    fs::write(&input, changed).unwrap();
    let mut rebuilt = Vec::new();
    let started = std::time::Instant::now();
    let next = prepare(|name| {
        rebuilt.push(name.to_owned());
        Ok(())
    })
    .unwrap();
    eprintln!("fresh-key host build: {} ms", started.elapsed().as_millis());
    assert_ne!(first, next, "changed Swift input serves the stale host");
    assert_eq!(
        rebuilt,
        ["compile"],
        "changed inputs must announce their rebuild"
    );
    assert_eq!(
        prepare(|_| panic!("another app rebuilds the same host")).unwrap(),
        next
    );
    drop(saved);
    assert_eq!(
        prepare(|_| panic!("restored inputs lose their cached host")).unwrap(),
        first
    );
    let seed = root().join(format!("target/prebuilt-corruption-{}", std::process::id()));
    fs::create_dir_all(seed.join("Hello.app")).unwrap();
    fs::copy(first.join(CHECKSUM), seed.join(CHECKSUM)).unwrap();
    let mut bytes = fs::read(first.join("Hello.app/Hello")).unwrap();
    bytes[0] ^= 1;
    fs::write(seed.join("Hello.app/Hello"), bytes).unwrap();
    let error = validate(&seed, "seeded").err().unwrap().to_string();
    assert!(
        error.contains("corrupt") && error.contains("rebuild"),
        "{error}"
    );
    eprintln!(
        "changed Swift input rebuilds once; warm key reuses; corrupted executable refused: {error}"
    );
    fs::remove_dir_all(seed).unwrap();
}

#[test]
#[ignore = "reads the actual toolchain and SDK under selector aliases and changed compiler flags"]
fn prebuilt_key_uses_resolved_tools_and_compiler_flags() {
    let actual = key().unwrap();
    if let Ok(expected) = std::env::var("EXACT_PREBUILT_KEY_PROBE") {
        if std::env::var_os("EXACT_PREBUILT_CHANGED_FLAGS").is_some() {
            assert_ne!(
                actual, expected,
                "changed compiler flags serve the previous key"
            );
        } else {
            assert_eq!(
                actual, expected,
                "selector aliases rebuild the same resolved toolchain"
            );
        }
        return;
    }
    let sdk = sdk_tool("xcrun", &strings(&["--sdk", "macosx", "--show-sdk-path"])).unwrap();
    let developer = sdk_tool("xcode-select", &strings(&["-p"])).unwrap();
    let selected = sdk_tool("rustup", &strings(&["show", "active-toolchain"])).unwrap();
    for changed in [false, true] {
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        child
            .args([
                "--exact",
                "build::prebuilt::tests::prebuilt_key_uses_resolved_tools_and_compiler_flags",
                "--ignored",
            ])
            .env("EXACT_PREBUILT_KEY_PROBE", &actual)
            .env("SDKROOT", &sdk)
            .env("DEVELOPER_DIR", &developer)
            .env(
                "RUSTUP_TOOLCHAIN",
                selected.split_whitespace().next().unwrap(),
            );
        if changed {
            child
                .env("RUSTFLAGS", "--cfg exact_prebuilt_key_seed")
                .env("EXACT_PREBUILT_CHANGED_FLAGS", "1");
        }
        assert!(
            child.status().unwrap().success(),
            "key selector/flag seed escaped acceptance"
        );
    }
}

#[test]
#[cfg(target_os = "macos")]
#[ignore = "hashes the real toolchain, SDK and resolved package inputs"]
fn resident_key_tracks_layout_and_device_recipe_files() {
    let control = key().unwrap();
    for input in [
        "layout/api/src/lib.rs",
        "toolchain/device/release.toml",
        "toolchain/device/remap-rustc",
    ] {
        let changed = key_with(|path| {
            let mut bytes = fs::read(path)?;
            if path.ends_with(input) {
                bytes.push(b'\n');
            }
            Ok(bytes)
        })
        .unwrap();
        assert_ne!(
            control, changed,
            "{input} is missing from the resident host key"
        );
    }
}

#[test]
fn resident_archive_uses_changed_mapping_on_a_warm_cargo_build() {
    use std::{env, ffi::OsStr, os::unix::fs::PermissionsExt, process::Command};

    const CHILD: &str = "EXACT_TEST_RESIDENT_WRAPPER_CHILD";
    if env::var_os(CHILD).is_none() {
        let output = Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "build::prebuilt::tests::resident_archive_uses_changed_mapping_on_a_warm_cargo_build",
            ])
            .env(CHILD, "1")
            .env("RUSTC_WRAPPER", "/usr/bin/env")
            .env("RUSTC_WORKSPACE_WRAPPER", "/usr/bin/env")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("1 passed"),
            "{stdout}{}",
            String::from_utf8_lossy(&output.stderr)
        );
        return;
    }
    assert_eq!(
        env::var_os("RUSTC_WRAPPER").as_deref(),
        Some(OsStr::new("/usr/bin/env"))
    );
    assert_eq!(
        env::var_os("RUSTC_WORKSPACE_WRAPPER").as_deref(),
        Some(OsStr::new("/usr/bin/env"))
    );

    let name = format!("wrapper-fingerprint-{}", std::process::id());
    let directory = env::temp_dir().canonicalize().unwrap().join(&name);
    workspace(&directory).unwrap();
    let fixture = Building(directory);
    let output_directory = fixture.0.join("target");
    workspace(&output_directory).unwrap();
    let wrapper = fixture.0.join(catalogue::REMAP_WRAPPER);
    let configured_build = output_directory.join("configured-build");
    fs::create_dir_all(wrapper.parent().unwrap()).unwrap();
    fs::copy(
        root().join(catalogue::RELEASE_CONFIG),
        fixture.0.join(catalogue::RELEASE_CONFIG),
    )
    .unwrap();
    fs::create_dir(fixture.0.join(".cargo")).unwrap();
    fs::write(
        fixture.0.join(".cargo/config.toml"),
        format!(
            "[build]\nrustc-workspace-wrapper = '/usr/bin/env'\nbuild-dir = {}\n[env]\nEXACT_REMAP_ROOT = {{ value = '', force = true }}\n",
            toml::Value::String(configured_build.to_str().unwrap().into()),
        ),
    )
    .unwrap();
    fs::write(
        fixture.0.join("Cargo.toml"),
        "[package]\nname = 'probe'\nversion = '0.0.0'\n[workspace]\n",
    )
    .unwrap();
    fs::write(
        fixture.0.join("Cargo.lock"),
        "version = 4\n\n[[package]]\nname = \"probe\"\nversion = \"0.0.0\"\n",
    )
    .unwrap();
    fs::create_dir(fixture.0.join("src")).unwrap();
    // An absolute source path makes the wrapper's mapping observable in the archive.
    let source = fixture.0.join("source.rs");
    fs::write(
        fixture.0.join("src/lib.rs"),
        format!("include!({source:?});\n"),
    )
    .unwrap();
    fs::write(
        &source,
        r#"
#[no_mangle]
pub extern "C" fn mapping() -> *const u8 { file!().as_ptr() }
#[no_mangle]
pub extern "C" fn payload() -> *const u8 { b"original-source".as_ptr() }
#[no_mangle]
pub extern "C" fn add(value: u32) -> u32 { value + 1 }
"#,
    )
    .unwrap();
    let script = fs::read_to_string(root().join(catalogue::REMAP_WRAPPER)).unwrap();
    let trace = fixture.0.join("wrapper-trace");
    let set_mapping = |mapping: &str| {
        let anchor = "$workspace=exact3";
        assert_eq!(script.matches(anchor).count(), 1);
        let contents = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$0\" >> {trace:?}\n{}",
            script
                .strip_prefix("#!/bin/sh\n")
                .unwrap()
                .replace(anchor, &format!("$workspace={mapping}"))
        );
        fs::write(&wrapper, &contents).unwrap();
        fs::set_permissions(&wrapper, fs::Permissions::from_mode(0o755)).unwrap();
        contents.into_bytes()
    };
    let source_key = |wrapper: &catalogue::DeviceWrapper| {
        digest(&[wrapper.digest.as_bytes(), &fs::read(&source).unwrap()].concat())
    };
    let version = run("rustc", &strings(&["-vV"])).unwrap();
    let host = version
        .lines()
        .find_map(|line| line.strip_prefix("host: "))
        .unwrap();
    let keyed = output_directory.join("keyed");
    let recipe = |target: &Path| {
        let mut args = rust_archive_in(host, target.to_str().unwrap(), "probe");
        args.push("--offline".into());
        args
    };
    let contains = |archive: &Path, file: &[u8]| {
        fs::read(archive)
            .unwrap()
            .windows(file.len())
            .any(|window| window == file)
    };
    let check_trace = |path: &Path| {
        let calls = fs::read_to_string(&trace).unwrap();
        assert!(
            !calls.is_empty() && calls.lines().all(|call| Path::new(call) == path),
            "{calls}"
        );
    };

    let first = set_mapping("first");
    let first_snapshot = catalogue::DeviceWrapper::publish(&fixture.0, &keyed, &first).unwrap();
    let first_key = source_key(&first_snapshot);
    let second = set_mapping("second");
    let work = fixture.0.join("private");
    workspace(&work).unwrap();
    let (archive, fresh, inputs) = catalogue::compile_resident(
        &fixture.0,
        recipe(&keyed),
        &first_snapshot,
        &first_key,
        &work,
    )
    .unwrap();
    assert!(
        !fresh
            && contains(&archive, b"first/source.rs")
            && !contains(&archive, b"second/source.rs")
    );
    check_trace(&first_snapshot.path);
    inputs.verify().unwrap();
    let (_, fresh, _) = catalogue::compile_resident(
        &fixture.0,
        recipe(&keyed),
        &first_snapshot,
        &first_key,
        &work,
    )
    .unwrap();
    assert!(fresh);

    fs::remove_file(&trace).unwrap();
    let second_snapshot = catalogue::DeviceWrapper::publish(&fixture.0, &keyed, &second).unwrap();
    let second_key = source_key(&second_snapshot);
    let (archive, fresh, inputs) = catalogue::compile_resident(
        &fixture.0,
        recipe(&keyed),
        &second_snapshot,
        &second_key,
        &work,
    )
    .unwrap();
    assert!(
        !fresh
            && !contains(&archive, b"first/source.rs")
            && contains(&archive, b"second/source.rs")
    );
    check_trace(&second_snapshot.path);
    inputs.verify().unwrap();

    let mut file = fs::File::options().write(true).open(&source).unwrap();
    let modified = file.metadata().unwrap().modified().unwrap();
    let before = fs::read_to_string(&source).unwrap();
    assert_eq!(before.matches("original-source").count(), 1);
    use std::io::Write as _;
    file.write_all(
        before
            .replace("original-source", "modified-source")
            .as_bytes(),
    )
    .unwrap();
    file.set_times(fs::FileTimes::new().set_modified(modified))
        .unwrap();
    assert_eq!(fs::metadata(&source).unwrap().modified().unwrap(), modified);
    let changed_key = source_key(&second_snapshot);
    assert_ne!(second_key, changed_key);
    let compile = |key| {
        catalogue::compile_resident(&fixture.0, recipe(&keyed), &second_snapshot, key, &work)
            .unwrap()
    };
    let (stale, fresh, _) = compile(&second_key);
    assert!(fresh && contains(&stale, b"original-source") && !contains(&stale, b"modified-source"));
    let (rebuilt, fresh, _) = compile(&changed_key);
    assert!(
        !fresh && contains(&rebuilt, b"modified-source") && !contains(&rebuilt, b"original-source")
    );

    // The old CLI selection executes the current checkout bytes under the first key.
    fs::remove_file(&trace).unwrap();
    let seed = output_directory.join("seed");
    let mut args = recipe(&seed);
    let mut cargo = catalogue::archive_command(&mut args, &first_snapshot, &first_key).unwrap();
    cargo.env_remove("RUSTC_WRAPPER");
    let config = args.pop().unwrap();
    assert!(config.starts_with("build.rustc-wrapper="), "{config}");
    assert_eq!(args.pop().as_deref(), Some("--config"));
    args.push("--message-format=json".into());
    let output = catalogue::run_recipe_command(&fixture.0, cargo, "cargo", &args).unwrap();
    check_trace(&wrapper);
    let archive = core_product::artifact_archive(&output, "probe").unwrap();
    assert!(!contains(&archive, b"first/source.rs") && contains(&archive, b"second/source.rs"));
    set_mapping("stale");
    let mut cargo = Command::new("cargo");
    cargo
        .env_remove("RUSTC_WRAPPER")
        .env("RUSTC_WORKSPACE_WRAPPER", "");
    catalogue::run_recipe_command(&fixture.0, cargo, "cargo", &args).unwrap();
    assert!(contains(&archive, b"second/source.rs") && !contains(&archive, b"stale/source.rs"));
    set_mapping("second");
    fs::remove_file(&trace).unwrap();
    let catalogue_directory = output_directory.join("catalogue");
    let mut catalogue_args = recipe(&catalogue_directory);
    catalogue::force_build_directory(&mut catalogue_args, catalogue_directory.to_str().unwrap());
    catalogue::compile_archive(&fixture.0, &mut catalogue_args, &[], None, &first).unwrap();
    let catalogue_wrapper = catalogue::DeviceWrapper::publish(
        &fixture.0,
        &output_directory.join("device-link-inputs"),
        &first,
    )
    .unwrap();
    check_trace(&catalogue_wrapper.path);

    // These builds still share Cargo's archive destination even when the hosts have distinct keys.
    let inputs = ["unchecked", "checked"].map(|name| {
        let work = fixture.0.join(name);
        workspace(&work).unwrap();
        work
    });
    let profile = |checked: bool| {
        let mut args = recipe(&keyed);
        args.extend(strings(&[
            "--config",
            &format!("profile.release.overflow-checks={checked}"),
        ]));
        args
    };
    let serial = [false, true].map(|checked| {
        let (archive, _, _) = catalogue::compile_resident(
            &fixture.0,
            profile(checked),
            &second_snapshot,
            &changed_key,
            &work,
        )
        .unwrap();
        fs::read(archive).unwrap()
    });
    assert!(
        serial[0] != serial[1],
        "both profiles exported the same archive"
    );
    let (exporting, at_export) = std::sync::mpsc::sync_channel(0);
    let (checked_lock, lock_checked) = std::sync::mpsc::sync_channel(0);
    let archives = std::thread::scope(|scope| {
        let [unchecked, checked] = inputs.each_ref();
        let (fixture, wrapper, key) = (&fixture.0, &second_snapshot, &changed_key);
        let lock = keyed.join("archive.lock");
        let first = scope.spawn(move || {
            catalogue::compile_resident_with(
                fixture,
                profile(false),
                wrapper,
                key,
                unchecked,
                None,
                || {},
                |archive, private| {
                    exporting.send(()).unwrap();
                    lock_checked.recv().unwrap();
                    fs::copy(archive, private)
                },
            )
            .unwrap()
            .0
        });
        let second = scope.spawn(move || {
            at_export.recv().unwrap();
            let competing = fs::File::open(lock).unwrap();
            assert!(
                matches!(competing.try_lock(), Err(std::fs::TryLockError::WouldBlock)),
                "the other profile can take the archive lock before export"
            );
            checked_lock.send(()).unwrap();
            catalogue::compile_resident(fixture, profile(true), wrapper, key, checked)
                .unwrap()
                .0
        });
        [first.join().unwrap(), second.join().unwrap()]
    });
    for ((archive, work), expected) in archives.iter().zip(inputs).zip(serial) {
        assert_eq!(archive.parent(), Some(work.as_path()));
        assert!(
            fs::read(archive).unwrap() == expected,
            "concurrent {} archive differs from its serial control",
            work.file_name().unwrap().to_string_lossy(),
        );
    }
    assert!(
        !configured_build.exists(),
        "Cargo used the configured build directory"
    );
}

#[test]
#[cfg(target_os = "macos")]
#[ignore = "traces the real SDK Swift compiler with separate row module caches"]
fn swift_tool_calls_use_the_rows_module_cache() {
    use std::{os::unix::fs::PermissionsExt, process::Command};

    if std::env::var_os("EXACT_TEST_SWIFT_CACHE_CHILD").is_some() {
        key().unwrap();
        return;
    }
    let out = root()
        .join("target")
        .join(format!("swift-cache-test-{}", std::process::id()));
    fs::create_dir_all(&out).unwrap();
    let _cleanup = Building(out.clone());
    let xcrun = out.join("xcrun");
    fs::write(
        &xcrun,
        r#"#!/bin/sh
if [ "$3" = swiftc ]; then
 if [ -n "$EXACT_TEST_DROP_SWIFT_CACHE" ]; then
  set -- --sdk iphonesimulator swiftc --version
 fi
 printf '%s\n' "$@" > "$EXACT_TEST_SWIFT_TRACE"
fi
exec /usr/bin/xcrun "$@"
"#,
    )
    .unwrap();
    fs::set_permissions(&xcrun, fs::Permissions::from_mode(0o755)).unwrap();
    let path = std::env::join_paths(
        std::iter::once(out.clone())
            .chain(std::env::split_paths(&std::env::var_os("PATH").unwrap())),
    )
    .unwrap();
    for (name, seed) in [("row-a", false), ("row-b", false), ("seed", true)] {
        let cache = out.join(name);
        let trace = cache.with_extension("args");
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--ignored",
                "--exact",
                "build::prebuilt::tests::swift_tool_calls_use_the_rows_module_cache",
            ])
            .env("EXACT_TEST_SWIFT_CACHE_CHILD", "1")
            .env("EXACT_TEST_SWIFT_TRACE", &trace)
            .env("EXACT_TEST_DROP_SWIFT_CACHE", if seed { "1" } else { "" })
            .env("EXACT_HOURLY_SWIFT_CACHE", &cache)
            .env("PATH", &path)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stdout)
        );
        let args = fs::read_to_string(&trace).unwrap();
        let args: Vec<_> = args.lines().collect();
        let expected = ["-module-cache-path", cache.to_str().unwrap()];
        assert_eq!(
            args.windows(2)
                .filter(|pair| pair[0] == "-module-cache-path")
                .collect::<Vec<_>>(),
            if seed {
                vec![]
            } else {
                vec![expected.as_slice()]
            },
            "{name}: SDK compiler invocations must receive only the row's module cache"
        );
    }
}

fn catalogue_read_law(seed: bool) -> std::result::Result<(), String> {
    use std::{cell::RefCell, time::Instant};
    let base = root().join(format!("target/build-record-reads-{}", std::process::id()));
    let _cleanup = Building(base.clone());
    fs::create_dir_all(&base).unwrap();
    let mut failures = vec![];
    for size in [8, 64] {
        let candidates = (0..size)
            .map(|index| format!("input{index}.rs"))
            .collect::<Vec<_>>();
        for file in &candidates {
            fs::write(base.join(file), file).unwrap();
        }
        let files = candidates
            .iter()
            .map(|file| format!("{file}\0"))
            .collect::<String>();
        for (phase, passes) in [("hit", 1), ("miss", 2)] {
            let started = Instant::now();
            let reads = RefCell::new(BTreeMap::<PathBuf, usize>::new());
            for _ in 0..passes + usize::from(seed) {
                hash_files(&mut Sha256::new(), &base, &files, |file| {
                    *reads.borrow_mut().entry(file.to_owned()).or_default() += 1;
                    fs::read(file)
                })
                .unwrap();
            }
            let reads = reads.into_inner();
            let total = reads.values().sum::<usize>();
            eprintln!(
                "catalogue {phase} at {size} inputs: {total} reads, {} μs",
                started.elapsed().as_micros()
            );
            if reads.len() != size || reads.values().any(|count| *count != passes) {
                failures.push(format!(
                    "{phase} at {size} inputs: {total} reads exceed or miss {}",
                    size * passes
                ));
            }
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}

#[test]
fn recording_rows_do_not_change_the_image_source_stamp() {
    let workspace = root();
    let files = run(
        "git",
        &strings(&[
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
            "-z",
            "--",
            "apple/images",
        ]),
    )
    .unwrap();
    let stamp = |edit: Option<&Path>| {
        let mut hash = Sha256::new();
        hash_files(&mut hash, &workspace, &files, |file| {
            let mut bytes = fs::read(file)?;
            if edit == Some(file) {
                bytes.push(b'\n');
            }
            Ok(bytes)
        })
        .unwrap();
        hash.finalize()
    };
    let original = stamp(None);
    for row in ["apple/ledger.toml", "apple/ratchets.toml"] {
        let path = workspace.join(row);
        assert!(path.is_file(), "missing recording destination {row}");
        assert_eq!(stamp(Some(&path)), original, "{row} changes the stamp");
    }
    let source = workspace.join("apple/images/src/lib.rs");
    assert_ne!(stamp(Some(&source)), original, "image source is not hashed");
}

#[test]
fn build_record_reads_each_catalogue_input_once_per_identity_pass() {
    catalogue_read_law(false).unwrap();
    assert_eq!(
        catalogue_read_law(true).unwrap_err(),
        "hit at 8 inputs: 16 reads exceed or miss 8\nmiss at 8 inputs: 24 reads exceed or miss 16\nhit at 64 inputs: 128 reads exceed or miss 64\nmiss at 64 inputs: 192 reads exceed or miss 128"
    );
}

#[test]
fn resident_admission_names_both_refusals_with_source_positions() {
    let out = crate::root().join(format!("target/resident-admission-{}", std::process::id()));
    fs::create_dir_all(&out).unwrap();
    let source = out.join("app.contract");
    fs::write(
        &source,
        concat!(
            "component App\n  view\n    column\n",
            "      text \"Text\" overflow-wrap=\"anywhere\"\n",
            "      canvas surface=missing(1) width=12 height=12\n"
        ),
    )
    .unwrap();
    let result = super::stamp("admission", &out.join("product"), &source);
    let Err(error) = result else {
        panic!("resident build accepted both refusals")
    };
    let check = |message: &str| {
        for finding in [
            ["overflow_wrap", "plan node 1", "app.contract:4:7"],
            ["missing", "plan node 2", "app.contract:5:7"],
        ] {
            assert!(
                message
                    .lines()
                    .any(|line| finding.iter().all(|part| line.contains(part))),
                "missing {finding:?} in {message}"
            );
        }
    };
    let error = error.to_string();
    check(&error);
    assert!(!out.join("product/Hello.app").exists());
    let seeded = error.lines().next().unwrap();
    assert!(std::panic::catch_unwind(|| check(seeded)).is_err());
    fs::remove_dir_all(out).unwrap();
}
#[test]
fn directory_copy_skips_symlinks_and_refuses_self_containment() {
    let base = std::env::temp_dir().join(format!("exact-copy-guard-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let _cleanup = Building(base.clone());
    let app = base.join("app");
    fs::create_dir_all(app.join("assets/nested")).unwrap();
    fs::create_dir_all(app.join("node_modules")).unwrap();
    fs::write(
        app.join("app.contract"),
        "component App\n  view\n    text \"ok\"\n",
    )
    .unwrap();
    fs::write(app.join("assets/nested/icon.png"), b"png").unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink("..", app.join("assets/loop")).unwrap();
        std::os::unix::fs::symlink("../..", app.join("node_modules/cycle")).unwrap();
    }

    let out = base.join("copied-app");
    resident::copy(&app, &out).unwrap();
    assert!(out.join("app.contract").is_file());
    assert_eq!(
        fs::read(out.join("assets/nested/icon.png")).unwrap(),
        b"png"
    );
    assert!(!out.join("assets/loop").exists());
    assert!(!out.join("node_modules/cycle").exists());

    let out_assets = base.join("copied-assets");
    images::copy_assets(&app.join("assets"), &out_assets).unwrap();
    assert_eq!(
        fs::read(out_assets.join("nested/icon.png")).unwrap(),
        b"png"
    );
    assert!(!out_assets.join("loop").exists());

    // Self-contained destinations outside `.exact` must be refused before creating files.
    assert!(resident::copy(&app, &app.join("out/source")).is_err());
    assert!(!app.join("out").exists());
    assert!(resident::copy(&app, &app).is_err());
    assert!(images::copy_assets(&app.join("assets"), &app.join("assets/sub")).is_err());
    assert!(images::copy_assets(&app.join("assets"), &app.join("assets/.exact/sub")).is_err());

    // Destinations under `<app>/.exact/` remain allowed because `.exact` is skipped during copy.
    let dev_out = app.join(".exact/dev-ios/run-1/gen-1/source");
    resident::copy(&app, &dev_out).unwrap();
    assert!(dev_out.join("app.contract").is_file());
    assert!(!dev_out.join(".exact").exists());
}

#[test]
fn hash_files_includes_compiled_transport_bridge_and_skips_ordinary_tests() {
    let base = std::env::temp_dir().join(format!("exact-prebuilt-bridge-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let _cleanup = Building(base.clone());
    let bridge = base.join("apple/transport/tests/bridge.rs");
    let ordinary = base.join("apple/transport/tests/other.rs");
    fs::create_dir_all(bridge.parent().unwrap()).unwrap();
    fs::write(&bridge, b"fn a() {}").unwrap();
    fs::write(&ordinary, b"fn test_a() {}").unwrap();
    let files = "apple/transport/tests/bridge.rs\0apple/transport/tests/other.rs\0";

    let digest_now = || {
        let mut h = Sha256::new();
        hash_files(&mut h, &base, files, |p| fs::read(p)).unwrap();
        format!("{:x}", h.finalize())
    };
    let initial = digest_now();

    fs::write(&ordinary, b"fn test_b() {}").unwrap();
    assert_eq!(digest_now(), initial, "ordinary test file must be excluded");

    fs::write(&bridge, b"fn b() {}").unwrap();
    assert_ne!(
        digest_now(),
        initial,
        "compiled apple/transport/tests/bridge.rs must change the host key"
    );
}

#[test]
fn prebuilt_build_inputs_key_profile_env_and_cargo_configs() {
    use std::ffi::OsString;
    let base = std::env::temp_dir().join(format!("exact-prebuilt-env-{}", std::process::id()));
    let _ = fs::remove_dir_all(&base);
    let _cleanup = Building(base.clone());
    let workspace = base.join("parent/worktree");
    let cargo_home = base.join("cargo-home");
    fs::create_dir_all(&workspace).unwrap();
    fs::create_dir_all(&cargo_home).unwrap();

    let compute = |extra_env: &[(&str, &str)]| {
        let mut env = BTreeMap::<OsString, OsString>::new();
        for (k, v) in extra_env {
            env.insert(OsString::from(k), OsString::from(v));
        }
        let mut h = Sha256::new();
        hash_build_inputs(&mut h, &workspace, &env, Some(&cargo_home), |p| fs::read(p)).unwrap();
        format!("{:x}", h.finalize())
    };

    let baseline = compute(&[]);
    for (k, v) in [
        ("CARGO_PROFILE_RELEASE_DEBUG_ASSERTIONS", "true"),
        ("CARGO_PROFILE_RELEASE_OPT_LEVEL", "0"),
        ("CARGO_TARGET_AARCH64_APPLE_IOS_SIM_LINKER", "/tmp/ld"),
        ("CC", "/tmp/cc"),
        ("CFLAGS", "-O0"),
        ("LDFLAGS", "-Wl,-dead_strip"),
        ("ICU4X_DATA_DIR", "/tmp/icu"),
    ] {
        assert_ne!(
            compute(&[(k, v)]),
            baseline,
            "changing {k} must change the resident host key"
        );
    }

    // Selector aliases and path-only Cargo vars must keep the same key.
    for (k, v) in [
        ("SDKROOT", "/Applications/Xcode.app/SDK"),
        (
            "DEVELOPER_DIR",
            "/Applications/Xcode.app/Contents/Developer",
        ),
        ("RUSTUP_TOOLCHAIN", "stable"),
        ("CARGO_TARGET_DIR", "/tmp/target"),
        ("CARGO_BUILD_JOBS", "8"),
    ] {
        assert_eq!(
            compute(&[(k, v)]),
            baseline,
            "{k} should not split the resident host key"
        );
    }

    // $CARGO_HOME/config.toml changes the key.
    fs::write(
        cargo_home.join("config.toml"),
        "[profile.release]\ndebug = true\n",
    )
    .unwrap();
    let with_home_cfg = compute(&[]);
    assert_ne!(with_home_cfg, baseline);

    // Ancestor .cargo/config.toml changes the key.
    let ancestor_cargo = base.join("parent/.cargo");
    fs::create_dir_all(&ancestor_cargo).unwrap();
    fs::write(
        ancestor_cargo.join("config.toml"),
        "[build]\nrustflags = []\n",
    )
    .unwrap();
    let with_ancestor_cfg = compute(&[]);
    assert_ne!(with_ancestor_cfg, with_home_cfg);
}

#[test]
fn a_single_usage_description_refusal_is_resident_admission() {
    let dir = crate::root().join(format!("target/resident-usage-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let _cleanup = Building(dir.clone());
    let source = dir.join("app.contract");
    fs::write(
        &source,
        include_str!("../../../../contract/cli/tests/fixtures/preflight/recorder.contract"),
    )
    .unwrap();
    let plan = contract::compile_path(&source).unwrap();
    let packages: Vec<_> = plan.package_extensions().into_values().collect();
    fs::write(
        dir.join("app.json"),
        serde_json::json!({
            "app": {"id": "test.record", "name": "Record"},
            "packages": packages,
            "grants": ["media.microphone"],
        })
        .to_string(),
    )
    .unwrap();
    let product = dir.join("product");
    let result = super::stamp("usage", &product, &source);
    let Err(Failure::Admission(checks)) = result else {
        panic!(
            "expected resident admission refusal, got {:?}",
            result.err()
        );
    };
    assert_eq!(checks.len(), 1);
    let error = Failure::Admission(checks).to_string();
    assert!(
        error.contains("manifest-usage-description-missing")
            && error.contains("NSMicrophoneUsageDescription"),
        "{error}"
    );
    assert!(!product.exists());
}

#[path = "device_inputs_tests.rs"]
mod device_inputs;
