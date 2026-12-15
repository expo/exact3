#[path = "origin/edits.rs"]
mod edits;
#[path = "origin/fixtures.rs"]
mod fixtures;
#[path = "origin/seed.rs"]
mod seed;
use exact_apple_tool::{
    artifact,
    build::{build_origin_probe, build_origin_product, Options, Product},
    simulator::Simulator,
    Result,
};
use serde_json::Value;
use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};

const RELEASE: Options = Options {
    simulator: true,
    development: false,
    reference: false,
};

fn check(frame: &Value, expect_rows: bool, counted: bool, retired: bool) -> Result<()> {
    if frame["readyBeforeCertification"] == true {
        return Err("ready was reported before certification".into());
    }
    if counted && frame["mainStore"] != 0 {
        return Err("the byte store was called on main".into());
    }
    if retired && frame["stalePumps"] != 0 {
        return Err("a retired callback reached the pump".into());
    }
    if !frame["firstRevision"].as_u64().is_some_and(|rev| rev > 0) {
        return Err("the engine's first frame did not appear after Ready".into());
    }
    if expect_rows && frame["rows"].is_null() {
        return Err("the writer's first window never appeared".into());
    }
    let ms = |key: &str| frame[key].as_f64().expect("record a startup timestamp");
    assert_eq!(frame["viewsAtReady"], 0, "{frame}");
    assert_eq!(frame["readySignals"], 1, "{frame}");
    assert!(ms("connected") <= ms("ready"), "{frame}");
    assert!(ms("ready") <= ms("firstFrame"), "{frame}");
    let labels = frame["labels"].as_array().expect("read mounted labels");
    assert!(labels.iter().any(|value| value == "Add note"), "{frame}");
    if expect_rows {
        check_row_frames(frame)?;
        check_first_row(frame)?;
    } else {
        if !frame["rows"].is_null() {
            return Err("a row appeared in the empty partition".into());
        }
    }
    let identifiers = frame["identifiers"]
        .as_array()
        .expect("read the iOS automation tree");
    if !identifiers.iter().any(|value| value == "notes")
        || expect_rows && !identifiers.iter().any(|value| value == &frame["newestRow"])
    {
        return Err(format!(
            "the automation tree cannot find the list or its visible rows: {identifiers:?}; the certified session reported {}",
            frame["certifiedIdentifiers"]
        )
        .into());
    }
    if counted {
        let n = |key: &str| frame[key].as_u64().expect("record startup work");
        assert_eq!(n("attempts"), 1, "{frame}");
        assert!(
            ms("storeOpen") > 0.0 && ms("storeOpen") < ms("ready"),
            "{frame}"
        );
        assert_eq!(n("certifications"), 1, "{frame}");
        assert!(n("writerStore") > 0, "{frame}");
        assert_eq!(n("notifications"), n("swiftReports"), "{frame}");
        assert_eq!(n("writerReports"), 4, "{frame}");
        assert!(n("notifications") <= n("writerReports"), "{frame}");
        assert!(n("drains") > 0, "{frame}");
        if n("drains") > n("notifications") + n("deadlines") || n("maxQueued") > 1 {
            return Err("the main queue exceeded its drain bound".into());
        }
        assert_eq!(n("maxQueued"), 1, "{frame}");
        assert_eq!(n("pendingDrains"), 0, "{frame}");
    }
    if retired {
        assert_eq!(frame["retired"], true, "{frame}");
    }
    Ok(())
}

fn check_first_row(frame: &Value) -> Result<()> {
    let actual = (&frame["firstRow"], &frame["firstRowText"]);
    let expected = (&frame["newestRow"], &frame["newestRowText"]);
    if actual != expected || actual.0.as_str().is_none() || actual.1.as_str().is_none() {
        return Err(format!(
            "the first row-bearing frame showed {} with text {}, expected {} with text {}",
            actual.0, actual.1, expected.0, expected.1,
        )
        .into());
    }
    Ok(())
}

#[test]
fn a_matching_first_row_id_with_the_wrong_label_is_refused() {
    let mut frame = serde_json::json!({
        "firstRow": "row-r00000036", "firstRowText": "note 35",
        "newestRow": "row-r00000036", "newestRowText": "note 36"
    });
    assert!(check_first_row(&frame)
        .unwrap_err()
        .to_string()
        .contains("with text \"note 35\""));
    frame["firstRowText"] = "note 36".into();
    check_first_row(&frame).unwrap();
}

/// The notebook fixture's list height and row height, in points, as its declaration states
/// them.
fn notebook_geometry() -> (usize, usize) {
    let contract = include_str!("../../../apps/notes/fixtures/local/app.contract");
    let number = |after: &str| -> usize {
        let at = contract.find(after).expect(after) + after.len();
        let digits = contract[at..].split(|c: char| !c.is_ascii_digit()).next();
        digits.and_then(|n| n.parse().ok()).expect(after)
    };
    (
        number("list virtualized=true height="),
        number("row height="),
    )
}

/// The seed lifts the list a third of its height past the window's top edge, so the rows
/// above that edge are inside the list's bounds but off screen. The window then shows first
/// the row that edge cuts, `lift / row` rows below the newest: with 37 seeded rows, a 384-pt
/// list and 48-pt rows, `row-r00000034`. The check must refuse the lifted list and name exactly
/// that row, with its own text.
fn lifted_row(frame: &Value) -> Result<()> {
    let (list, row) = notebook_geometry();
    let n = 36 - list / 3 / row;
    let (id, text) = (format!("row-r{n:08}"), format!("note {n}"));
    let shown = (frame["firstRow"].as_str(), frame["firstRowText"].as_str());
    match check_first_row(frame) {
        Err(error) if shown == (Some(id.as_str()), Some(text.as_str())) => {
            eprintln!("list lifted above the window seed refused: {error}");
            Ok(())
        }
        refused => Err(format!(
            "list lifted above the window seed: {refused:?}, expected {id} with text {text} ({frame})"
        )
        .into()),
    }
}

#[test]
fn a_lifted_list_is_refused_only_for_the_row_its_lift_cuts_with_its_own_text() {
    assert_eq!(notebook_geometry(), (384, 48));
    let frame = |row: &str, text: &str| {
        serde_json::json!({
            "firstRow": row, "firstRowText": text,
            "newestRow": "row-r00000036", "newestRowText": "note 36"
        })
    };
    lifted_row(&frame("row-r00000034", "note 34")).unwrap();
    for (row, text) in [
        ("row-r00000036", "note 36"),
        ("row-r00000035", "note 35"),
        ("row-r00000033", "note 33"),
        ("row-r00000032", "note 32"),
        ("row-r00000034", "note 33"),
        ("row-r00000040", "note 40"),
    ] {
        assert!(lifted_row(&frame(row, text)).is_err(), "{row} {text}");
    }
}

fn check_row_frames(frame: &Value) -> Result<()> {
    let first_labels = frame["firstLabels"].as_array().expect("read first frame");
    let first_frame = frame["firstFrame"].as_f64().expect("time the first frame");
    let rows = frame["rows"].as_f64().expect("time the first row frame");
    let first_revision = frame["firstRevision"]
        .as_u64()
        .expect("read the first revision");
    let row_revision = frame["rowRevision"]
        .as_u64()
        .expect("read the row revision");
    if first_labels
        .iter()
        .any(|value| value.as_str().is_some_and(|s| s.starts_with("note ")))
    {
        assert_eq!(
            (first_frame, first_revision),
            (rows, row_revision),
            "{frame}"
        );
    } else if first_frame >= rows || first_revision >= row_revision {
        return Err("the empty and row revisions were not read on distinct frames".into());
    }
    Ok(())
}

#[test]
fn an_empty_revision_is_not_evidence_for_a_row_frame_at_the_same_time() {
    let mut observation = serde_json::json!({
        "firstRevision": 1, "rowRevision": 2, "firstFrame": 470.0, "rows": 470.0, "firstLabels": []
    });
    assert_eq!(
        check_row_frames(&observation).unwrap_err().to_string(),
        "the empty and row revisions were not read on distinct frames"
    );
    observation["rows"] = serde_json::json!(478.0);
    check_row_frames(&observation).unwrap();
}

fn data_path(device: &Simulator, product: &Product) -> Result<std::path::PathBuf> {
    let documents = device.documents(product)?;
    Ok(documents
        .parent()
        .unwrap()
        .join("Library/Application Support/Origin"))
}

fn prepare(data: &Path, count: usize) -> Result<()> {
    if data.is_dir() {
        fs::remove_dir_all(data).map_err(|error| error.to_string())?;
    }
    if count > 0 {
        fs::create_dir_all(data.parent().unwrap()).map_err(|error| error.to_string())?;
        seed::rows(data, count)?;
    }
    Ok(())
}

fn observe(device: &mut Simulator, product: &Product, args: &[&str]) -> Result<Value> {
    let (frame, pid) = device.launch(product, "origin.json", args)?;
    device.stop(pid)?;
    Ok(frame)
}

fn observe_rows(
    device: &mut Simulator,
    product: &Product,
    count: usize,
    args: &[&str],
) -> Result<Value> {
    let mut frame = observe(device, product, args)?;
    if count > 0 {
        frame["newestRow"] = format!("row-r{:08}", count - 1).into();
        frame["newestRowText"] = format!("note {}", count - 1).into();
    }
    Ok(frame)
}

fn changed_shape(device: &mut Simulator, product: &Product, data: &Path) -> Result<()> {
    fs::create_dir_all(data.parent().unwrap()).map_err(|error| error.to_string())?;
    let installed = seed::default_rows(data)?;
    let before = seed::read_partition(data, &installed)?;
    assert_eq!(before.head.seq, 1);
    assert_eq!(before.rows.len(), 1);
    let frame = observe(device, product, &[])?;
    assert_eq!(
        frame["refusal"],
        "the collection `notes` was written by another declaration of its shape, and this build has no migration yet"
    );
    assert_eq!(frame["retryActions"], serde_json::json!([0]));
    assert!(frame["firstRevision"].is_null());
    assert_eq!(seed::read_partition(data, &installed)?, before);
    eprintln!(
        "Populated default-order partition refused: {}",
        frame["refusal"]
    );
    Ok(())
}

fn busy(device: &mut Simulator, product: &Product, data: &Path, wake: bool) -> Result<Value> {
    let held = fs::File::open(data).map_err(|error| error.to_string())?;
    let until = Instant::now() + Duration::from_secs(3);
    loop {
        match held.try_lock() {
            Ok(()) => break,
            Err(fs::TryLockError::WouldBlock) if Instant::now() < until => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(error) => return Err(format!("take the simulator fixture lease: {error}").into()),
        }
    }
    let scenario = if wake {
        "--origin-busy-wake"
    } else {
        "--origin-busy"
    };
    let busy = observe(device, product, &[scenario])?;
    drop(held);
    eprintln!("{scenario}: {busy}");
    Ok(busy)
}

fn check_busy(busy: &Value, counted: bool, wake: bool) -> Result<()> {
    let attempts = if wake { 3 } else { 2 };
    if busy["refusalCount"] != attempts || counted && busy["attempts"] != attempts {
        return Err("a busy refusal started more than one automatic retry".into());
    }
    if counted {
        if wake && busy["busyTimers"] != 0 {
            return Err("a valid wake did not win the automatic retry".into());
        }
        if !wake {
            assert_eq!(busy["busyTimers"], 1, "{busy}");
        }
        assert_eq!(busy["mainStore"], 0, "{busy}");
        assert_eq!(busy["certifications"], 0, "{busy}");
    }
    check_refusal(busy, attempts as usize)?;
    assert_eq!(
        busy["refusal"],
        "the collection `notes` cannot open: store is busy; retry"
    );
    Ok(())
}

fn later(device: &mut Simulator, product: &Product, data: &Path) -> Result<Value> {
    let support = data.parent().unwrap();
    if support.is_dir() {
        fs::remove_dir_all(support).map_err(|error| error.to_string())?;
    }
    // The writer cannot create Application Support where this regular file stands.
    fs::write(support, []).map_err(|error| error.to_string())?;
    let frame = observe(device, product, &["--origin-later"]);
    fs::remove_file(support).map_err(|error| error.to_string())?;
    let frame = frame?;
    eprintln!("later: {frame}");
    Ok(frame)
}

fn check_refusal(frame: &Value, attempts: usize) -> Result<()> {
    let Some(retries) = frame["retryActions"].as_array() else {
        return Err("the system Retry control was absent".into());
    };
    if retries.len() != attempts || retries.iter().any(|value| value != 1) {
        return Err("each later refusal needs exactly one Retry action".into());
    }
    assert!(frame["firstRevision"].is_null(), "{frame}");
    assert_ne!(
        frame["refusal"], "Retry",
        "the separate refusal text is missing"
    );
    assert!(
        frame["refusal"]
            .as_str()
            .is_some_and(|text| !text.is_empty()),
        "{frame}"
    );
    Ok(())
}

fn check_waiting(frame: &Value) -> Result<()> {
    if frame["waitingFrames"] != 2
        || frame["waitingSubviews"] != 0
        || frame["waitingBackground"] != true
    {
        return Err("the waiting window showed host content before certification".into());
    }
    let width = |key| frame[key].as_f64().expect("record the window width");
    let (before, resized, first) = (
        width("beforeWidth"),
        width("resizedWidth"),
        width("firstWidth"),
    );
    if (before - resized).abs() < 1.0 {
        return Err("the fixture did not change the safe area during certification".into());
    }
    if (first - resized).abs() > 1.0 {
        return Err(
            format!("the first frame used a stale viewport ({first}, expected {resized})").into(),
        );
    }
    Ok(())
}

fn check_coalescing(frame: &Value) -> Result<()> {
    if frame["extraDrain"] != 1 {
        return Err("a report while pumping did not queue exactly one more drain".into());
    }
    check(frame, true, true, false)
}

#[test]
fn all_origin_seed_anchors_resolve_exactly_once() -> Result<()> {
    for case in fixtures::CASES
        .iter()
        .copied()
        .chain(edits::SEEDS.iter().map(|row| row.0))
    {
        fixtures::source(case)?;
    }
    Ok(())
}

#[test]
#[ignore = "opens the qualified Notebook and seeded publications on one fresh simulator"]
fn origin_first_window_follows_ready_without_blocking_main() -> Result<()> {
    let release = build_origin_product(RELEASE)?;
    let digest = artifact(&release.executable)?.revision;
    let executable = fs::read(&release.executable).map_err(|error| error.to_string())?;
    let reuse = b"--origin-order-reuse";
    assert!(!executable.windows(reuse.len()).any(|bytes| bytes == reuse));
    let mut probes = Vec::new();
    // Build before boot so a refused build never consumes a simulator.
    for &case in fixtures::CASES {
        let product = build_origin_probe(case, &fixtures::stage(case)?)?;
        assert_ne!(release.identifier, product.identifier);
        assert_ne!(release.bundle, product.bundle);
        probes.push((case, product));
    }
    // An invalid borrowed UDID in the invoking environment cannot affect this constructor.
    let mut device = Simulator::fresh_named("origin")?;
    let result = qualify(&mut device, &release, &probes);
    let deleted = device.delete();
    let after = artifact(&release.executable)?.revision;
    assert_eq!(
        digest, after,
        "a seeded build changed the release executable"
    );
    eprintln!("release executable unchanged: {after}");
    result.and(deleted)
}

fn check_first_row_change(mut frame: Value) -> Result<()> {
    check_row_frames(&frame)?;
    check_first_row(&frame)?;
    assert_eq!(frame["laterFirstRow"], "row-r00000035", "{frame}");
    assert_eq!(frame["laterFirstRowText"], "note 35", "{frame}");
    let number = |key: &str| frame[key].as_u64().expect(key);
    let ms = |key: &str| frame[key].as_f64().expect(key);
    assert!(
        number("laterRowRevision") > number("rowRevision"),
        "{frame}"
    );
    assert!(ms("laterRows") > ms("rows"), "{frame}");
    frame["newestRow"] = frame["laterFirstRow"].clone();
    frame["newestRowText"] = frame["laterFirstRowText"].clone();
    let refused = check_first_row(&frame).unwrap_err().to_string();
    eprintln!(
        "first row seed refused (revisions {} and {}): {refused}",
        frame["rowRevision"], frame["laterRowRevision"],
    );
    Ok(())
}

fn qualify(device: &mut Simulator, release: &Product, probes: &[(&str, Product)]) -> Result<()> {
    let mut failures = Vec::new();
    let mut checked = |name: &str, result: Result<()>| {
        if let Err(error) = result {
            eprintln!("{name}: {error}");
            failures.push(format!("{name}: {error}"));
        }
    };
    device.install(release)?;
    let data = data_path(device, release)?;
    for count in [0, 300] {
        prepare(&data, count)?;
        let args: &[&str] = if count > 0 { &["--origin-rows"] } else { &[] };
        let frame = observe_rows(device, release, count, args)?;
        eprintln!("release {count}: {frame}");
        checked(
            &format!("release {count}"),
            check(&frame, count > 0, false, false),
        );
    }
    prepare(&data, 37)?;
    let unexpected = observe_rows(device, release, 37, &[])?;
    checked(
        "populated window on the empty observation path",
        match check(&unexpected, false, false, false) {
            Err(error) if error.to_string() == "a row appeared in the empty partition" => {
                eprintln!("empty partition seed refused: {error}");
                Ok(())
            }
            other => Err(format!("empty partition seed: {other:?} ({unexpected})").into()),
        },
    );
    for (name, seed, id) in [
        (
            "swapped mounted identifiers",
            "--origin-swap-mounted-ids",
            "\"row-r00000035\"",
        ),
        (
            "missing mounted identifier",
            "--origin-missing-mounted-id",
            "null",
        ),
    ] {
        prepare(&data, 37)?;
        let frame = observe_rows(device, release, 37, &["--origin-rows", seed])?;
        check_row_frames(&frame)?;
        let refused = check_first_row(&frame);
        let expected = format!(
            "the first row-bearing frame showed {id} with text \"note 36\", expected \"row-r00000036\" with text \"note 36\""
        );
        checked(
            name,
            match refused {
                Err(error) if error.to_string() == expected => {
                    eprintln!("{name} seed refused: {error}");
                    Ok(())
                }
                other => Err(format!("{name} seed: {other:?} ({frame})").into()),
            },
        );
    }
    prepare(&data, 37)?;
    let lifted = observe_rows(
        device,
        release,
        37,
        &["--origin-rows", "--origin-list-above-window"],
    )?;
    checked("list lifted above the window", lifted_row(&lifted));
    checked(
        "release busy",
        check_busy(&busy(device, release, &data, false)?, false, false),
    );
    checked(
        "release later",
        check_refusal(&later(device, release, &data)?, 2),
    );
    checked(
        "release changed shape",
        changed_shape(device, release, &data),
    );
    for (case, product) in probes {
        device.install(product)?;
        let data = data_path(device, product)?;
        if *case == "counted" {
            for count in [0, 37, 300] {
                prepare(&data, count)?;
                let args: &[&str] = if count > 0 { &["--origin-rows"] } else { &[] };
                let frame = observe_rows(device, product, count, args)?;
                eprintln!("counted {count}: {frame}");
                checked(
                    &format!("counted {count}"),
                    check(&frame, count > 0, true, false),
                );
            }
            prepare(&data, 37)?;
            let frame = observe_rows(device, product, 37, &["--origin-rows", "--origin-teardown"])?;
            eprintln!("teardown: {frame}");
            checked("teardown", check(&frame, true, true, true));
            prepare(&data, 37)?;
            let frame = observe_rows(
                device,
                product,
                37,
                &["--origin-rows", "--origin-first-row-out-of-order"],
            )?;
            checked(
                "first presented row survives a later revision",
                check_first_row_change(frame),
            );
            checked(
                "busy timer",
                check_busy(&busy(device, product, &data, false)?, true, false),
            );
            checked(
                "busy wake",
                check_busy(&busy(device, product, &data, true)?, true, true),
            );
            checked(
                "counted later",
                check_refusal(&later(device, product, &data)?, 2),
            );
            prepare(&data, 300)?;
            let frame = observe_rows(device, product, 300, &["--origin-rows", "--origin-waiting"])?;
            eprintln!("certification held: {frame}");
            checked("certification held", check_waiting(&frame));
            checked("resized startup", check(&frame, true, true, false));
            let frame = observe_rows(
                device,
                product,
                300,
                &["--origin-rows", "--origin-coalescing"],
            )?;
            eprintln!("report during drain: {frame}");
            checked("report during drain", check_coalescing(&frame));
            continue;
        }
        let (result, expected) = match *case {
            "busy-timer-only" | "busy-without-limit" => {
                prepare(&data, 37)?;
                let frame = busy(device, product, &data, true)?;
                let expected = if *case == "busy-timer-only" {
                    "a valid wake did not win the automatic retry"
                } else {
                    "a busy refusal started more than one automatic retry"
                };
                (check_busy(&frame, true, true), expected)
            }
            "combined-refusal" | "no-later-retry" | "duplicate-retry-actions" => {
                let frame = later(device, product, &data)?;
                (
                    check_refusal(&frame, 2),
                    "each later refusal needs exactly one Retry action",
                )
            }
            case => {
                prepare(&data, 300)?;
                let arg = match case {
                    "retired-callback" => "--origin-teardown",
                    "visible-before-ready" | "stale-viewport" => "--origin-waiting",
                    "late-drain-mark" => "--origin-coalescing",
                    _ => "--origin-normal",
                };
                let frame = observe_rows(device, product, 300, &["--origin-rows", arg])?;
                eprintln!("{case}: {frame}");
                let startup = || check(&frame, true, true, case == "retired-callback");
                match case {
                    "lost-wake" => {
                        checked("deadline rescue", startup());
                        assert!(frame["deadlines"].as_u64().unwrap() >= 1, "{frame}");
                        continue;
                    }
                    "lost-wake-without-deadline" => (
                        startup(),
                        "the engine's first frame did not appear after Ready",
                    ),
                    "retired-callback" => (startup(), "a retired callback reached the pump"),
                    "uncertified-ready" => (startup(), "ready was reported before certification"),
                    "main-thread-open" => (startup(), "the byte store was called on main"),
                    "excess-drains" => (startup(), "the main queue exceeded its drain bound"),
                    "late-drain-mark" => (
                        check_coalescing(&frame),
                        "a report while pumping did not queue exactly one more drain",
                    ),
                    "visible-before-ready" => (
                        check_waiting(&frame),
                        "the waiting window showed host content before certification",
                    ),
                    "stale-viewport" => (
                        check_waiting(&frame),
                        "the first frame used a stale viewport",
                    ),
                    _ => unreachable!(),
                }
            }
        };
        let verdict = match result {
            Err(error) if error.to_string().starts_with(expected) => {
                eprintln!("{case} refused: {error}");
                Ok(())
            }
            Err(error) => Err(format!("expected {expected}, got {error}").into()),
            Ok(()) => Err("the seeded product passed the startup check".into()),
        };
        checked(case, verdict);
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n").into())
    }
}
