use super::*;
use exact_apple_tool::{root, strings};
use std::process::Command;

const RELEASE_SEED_ROWS: usize = 37;
const RELEASE_ADD: &str = "Observe/EditInput/testAddFromNativeField";

pub(super) const SEEDS: &[(&str, &str)] = &[
    ("drop-last-character", "DROP_LAST_BUNDLE"),
    ("withheld-covering-reads", "WITHHELD_COVERING_READS_BUNDLE"),
    ("edit-store-on-main", "STORE_ON_MAIN_BUNDLE"),
    ("other-directory", "OTHER_DIRECTORY_BUNDLE"),
];

#[test]
#[ignore = "uses real native input on a new simulator"]
fn origin_edits_reach_the_store_and_survive_relaunch() -> Result<()> {
    let started = Instant::now();
    let product = build_origin_product(RELEASE)?;
    let counted = build_origin_probe("counted", &fixtures::stage("counted")?)?;
    let background = build_origin_probe("background-edit", &fixtures::stage("background-edit")?)?;
    assert_ne!(product.identifier, counted.identifier);
    let mut variants = Vec::new();
    for &(seed, binding) in SEEDS {
        variants.push((binding, build_origin_probe(seed, &fixtures::stage(seed)?)?));
    }
    let out = exact_apple_tool::build::product_directory(&format!(
        "origin-edit-input-{}",
        std::process::id()
    ));
    stage(&out, &product, &counted, &background, &variants)?;
    let mut device = Simulator::fresh_named("origin")?;
    let result = (|| {
        device.install(&product)?;
        device.install(&counted)?;
        device.install(&background)?;
        let release_data = data_path(&device, &product)?;
        prepare(&release_data, RELEASE_SEED_ROWS)?;
        for (_, seeded) in &variants {
            device.install(seeded)?;
        }
        let alternate = data_path(
            &device,
            &variants
                .iter()
                .find(|(binding, _)| *binding == "OTHER_DIRECTORY_BUNDLE")
                .unwrap()
                .1,
        )?;
        prepare(&alternate, 1)?;
        let input_result = input(&out, &device, &counted, &release_data);
        let normal = readings(&mut device, &counted);
        let timings = check_timings(&device, &counted);
        let seeds = check_seeds(&mut device, &variants, &product);
        let background = check_background(&device, &background);
        let failures: Vec<_> = [input_result, normal, timings, seeds, background]
            .into_iter()
            .filter_map(Result::err)
            .map(|error| error.to_string())
            .collect();
        if failures.is_empty() {
            Ok(())
        } else {
            Err(failures.join("\n").into())
        }
    })();
    let deleted = device.delete();
    eprintln!(
        "origin edit input: {:.1} wall seconds",
        started.elapsed().as_secs_f64()
    );
    result.and(deleted)
}

fn stage(
    out: &Path,
    product: &Product,
    counted: &Product,
    background: &Product,
    variants: &[(&str, Product)],
) -> Result<()> {
    let tests = root().join("apple/tool/tests");
    let project = out.join("Observe.xcodeproj");
    let scheme = "xcshareddata/xcschemes/Observe.xcscheme";
    fs::create_dir_all(project.join(scheme).parent().unwrap()).map_err(|e| e.to_string())?;
    for file in ["project.pbxproj", scheme] {
        fs::copy(
            tests.join("dialog_access/Observe.xcodeproj").join(file),
            project.join(file),
        )
        .map_err(|e| e.to_string())?;
    }
    let mut source = include_str!("EditInput.swift").to_owned();
    for (binding, linked) in [
        ("NOTEBOOK_BUNDLE", product),
        ("COUNTED_BUNDLE", counted),
        ("BACKGROUND_BUNDLE", background),
    ]
    .into_iter()
    .chain(variants.iter().map(|(binding, linked)| (*binding, linked)))
    {
        assert_eq!(source.matches(binding).count(), 1, "{binding}");
        source = source.replacen(binding, &linked.identifier, 1);
    }
    fs::write(out.join("Observe.swift"), source).map_err(|e| e.to_string())?;
    Ok(())
}

fn input(out: &Path, device: &Simulator, counted: &Product, release_data: &Path) -> Result<()> {
    let released = run_input(
        out,
        device,
        &format!("-only-testing:{RELEASE_ADD}"),
        "xctest-release.log",
        None,
        1,
    )?;
    let mut ids = released
        .lines()
        .filter_map(|line| line.strip_prefix("Release saved row IDs: "));
    let keys = ids
        .next()
        .ok_or("the release edit did not report its four mounted row IDs")?;
    assert!(ids.next().is_none(), "one release save witness");
    let expected = expected_release_rows(keys)?;
    let window = seed::read_rows(release_data)?;
    let actual = window
        .rows
        .iter()
        .map(|row| {
            use exact_collection_api::Value;
            let [Value::Text(key), Value::Text(title), Value::Number(_)] =
                row.row.fields.as_slice()
            else {
                return Err("the persisted release row has the wrong fields");
            };
            Ok((key.clone(), title.clone()))
        })
        .collect::<std::result::Result<Vec<_>, _>>()?;
    check_release_rows(&actual, &expected)?;
    eprintln!(
        "release save kept every ordered key and title across all {} persisted rows",
        actual.len()
    );

    let documents = device.documents(counted)?;
    run_input(
        out,
        device,
        &format!("-skip-testing:{RELEASE_ADD}"),
        "xctest.log",
        Some(&documents.join("origin-adds.json")),
        4 + SEEDS.len(),
    )?;
    Ok(())
}

type SavedRow = (String, String);

fn expected_release_rows(keys: &str) -> Result<Vec<SavedRow>> {
    let keys = keys
        .split_whitespace()
        .map(|row| row.strip_prefix("row-"))
        .collect::<Option<Vec<_>>>()
        .ok_or("the release save reported an invalid row ID")?;
    let [cold, edited, third, existing] = keys.as_slice() else {
        return Err("the release save must report four row IDs".into());
    };
    Ok([
        (*cold, "cold edit"),
        (*edited, "edited"),
        (*third, "abc"),
        (*existing, "existing"),
    ]
    .into_iter()
    .map(|(key, title)| (key.to_owned(), title.to_owned()))
    .chain(
        (0..RELEASE_SEED_ROWS)
            .rev()
            .map(|i| (format!("r{i:08}"), format!("note {i}"))),
    )
    .collect())
}

fn check_release_rows(actual: &[SavedRow], expected: &[SavedRow]) -> Result<()> {
    if actual != expected {
        return Err(format!(
            "release partition has {} rows instead of the expected ordered {} keys and titles: {actual:?}",
            actual.len(), expected.len()
        ).into());
    }
    Ok(())
}

#[test]
fn a_release_save_that_loses_the_seeded_rows_is_refused() {
    let expected = expected_release_rows("row-cold row-edited row-third row-existing").unwrap();
    check_release_rows(&expected, &expected).unwrap();
    let refusal = check_release_rows(&expected[..4], &expected).unwrap_err();
    assert!(refusal
        .to_string()
        .contains("release partition has 4 rows instead of the expected ordered 41"));
}

fn run_input(
    out: &Path,
    device: &Simulator,
    selection: &str,
    log: &str,
    watch: Option<&Path>,
    expected_tests: usize,
) -> Result<String> {
    let release = watch.map(|path| path.with_extension("json.release"));
    let log = out.join(log);
    let output = fs::File::create(&log).map_err(|e| e.to_string())?;
    let mut child = Command::new("xcodebuild")
        .current_dir(out)
        .args(strings(&[
            "-project",
            "Observe.xcodeproj",
            "-scheme",
            "Observe",
            "-derivedDataPath",
            "build",
            "-destination",
            &format!("id={}", device.id),
            "-jobs",
            "8",
            "-parallel-testing-enabled",
            "NO",
            "-test-timeouts-enabled",
            "NO",
            "ARCHS=arm64",
            "CODE_SIGNING_ALLOWED=NO",
            selection,
            "test",
        ]))
        .stdout(output.try_clone().map_err(|e| e.to_string())?)
        .stderr(output)
        .spawn()
        .map_err(|e| e.to_string())?;
    let mut witnessed = Ok(false);
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {}
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error.to_string().into());
            }
        }
        if let Some((first, release)) = watch.zip(release.as_deref()) {
            if matches!(witnessed, Ok(false)) && first.is_file() {
                witnessed = release_after_pending_frame(first, release);
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let report = fs::read_to_string(&log).map_err(|e| e.to_string())?;
    for line in report.lines().filter(|line| {
        line.starts_with("Test Case ")
            || line.contains("error: -[")
            || line.starts_with("Edit check ")
            || line.contains("Executed ")
    }) {
        eprintln!("{line}");
    }
    if !status.success() {
        return Err(format!(
            "Notebook input check exited {status}; see {}",
            log.display()
        )
        .into());
    }
    if watch.is_some() && !witnessed? {
        return Err("the outside observer did not see a presented pending row".into());
    }
    let passed = report
        .lines()
        .filter(|line| line.starts_with("Test Case ") && line.contains(" passed ("))
        .count();
    assert_eq!(passed, expected_tests, "every selected input case must run");
    Ok(report)
}

fn pending_frame(entry: &Value, tap: &Value) -> bool {
    entry["event"] == "frame"
        && entry["head"] == 0
        && entry["waitingEdits"] == 1
        && entry["blockedEdit"] == 1
        && entry["strictCommits"].as_u64().is_some()
        && entry["strictCommits"] == tap["strictCommits"]
        && entry["writerReports"] == tap["writerReports"]
        && entry["time"]
            .as_f64()
            .zip(tap["time"].as_f64())
            .is_some_and(|(frame, press)| frame >= press)
        && has_label(entry, "x")
        && has_label(entry, "Adding…")
}

fn has_label(entry: &Value, label: &str) -> bool {
    entry["labels"]
        .as_array()
        .is_some_and(|labels| labels.iter().any(|value| value == label))
}

fn release_after_pending_frame(record: &Path, release: &Path) -> Result<bool> {
    let bytes = fs::read(record).map_err(|e| e.to_string())?;
    let reading: Value = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
    let pending = reading["edits"].as_array().and_then(|edits| {
        let tap = edits.iter().position(|event| event["event"] == "add")?;
        edits[tap + 1..]
            .iter()
            .find(|entry| pending_frame(entry, &edits[tap]))
    });
    if let Some(frame) = pending {
        fs::write(release, []).map_err(|e| e.to_string())?;
        eprintln!(
            "outside observer released the first reply after pending frame {}",
            frame["revision"]
        );
        return Ok(true);
    }
    Ok(false)
}

fn read_record(device: &Simulator, product: &Product, name: &str) -> Result<Value> {
    let documents = device.documents(product)?;
    let bytes = fs::read(documents.join(name)).map_err(|error| format!("{name}: {error}"))?;
    serde_json::from_slice(&bytes).map_err(|error| error.to_string().into())
}

fn main_store(reading: &Value) -> Result<()> {
    if reading["mainStore"] != 0 {
        return Err("the byte store was called on main during an edit".into());
    }
    Ok(())
}

fn check_timings(device: &Simulator, product: &Product) -> Result<()> {
    let mut frames = Vec::new();
    let mut replies = Vec::new();
    for group in 1..=4 {
        let reading = read_record(device, product, &format!("origin-timing-{group}.json"))?;
        main_store(&reading)?;
        let edits = reading["edits"].as_array().ok_or("no timed edits")?;
        let count = |entry: &Value, key: &str| entry[key].as_u64().expect("count the writer work");
        let time = |entry: &Value| entry["time"].as_f64().expect("time the edit");
        let mut size = 0;
        for (i, tap) in edits
            .iter()
            .enumerate()
            .filter(|(_, event)| event["event"] == "add")
        {
            size += 1;
            let title = "x".repeat(size);
            let leg = edits[i + 1..]
                .split(|event| event["event"] == "add")
                .next()
                .unwrap();
            let row = leg
                .iter()
                .find(|e| {
                    e["event"] == "frame"
                        && time(e) >= time(tap)
                        && e["labels"]
                            .as_array()
                            .is_some_and(|labels| labels.iter().any(|label| label == &title))
                })
                .ok_or_else(|| format!("group {group}, add {size} had no sampled row frame"))?;
            let reply = leg
                .iter()
                .find(|e| e["event"] == "outcome" && e["head"] == size)
                .ok_or_else(|| format!("group {group}, add {size} had no settled outcome"))?;
            frames.push(time(row) - time(tap));
            replies.push(time(reply) - time(tap));
            let end = leg.last().expect("read each edit after its reply");
            let strict = count(end, "strictCommits") - count(tap, "strictCommits");
            let wakes = count(end, "notifications") - count(tap, "notifications");
            let drains = count(end, "drains") - count(tap, "drains");
            if strict != 1 || !(1..=2).contains(&wakes) || drains > wakes {
                return Err(format!("unexpected work in timing group {group}, add {size}: {wakes} wakes, {strict} strict commits, {drains} drains").into());
            }
        }
        assert_eq!(size, 5, "each timing launch measures five visible rows");
    }
    let summary = |mut ms: Vec<f64>| {
        assert_eq!(ms.len(), 20);
        ms.sort_by(f64::total_cmp);
        ((ms[9] + ms[10]) / 2.0, ms[19])
    };
    eprintln!(
        "20 visible adds, median and worst in ms: row {:?}, outcome {:?}",
        summary(frames),
        summary(replies)
    );
    Ok(())
}

fn check_background(device: &Simulator, product: &Product) -> Result<()> {
    for (file, initial, settled) in [
        ("origin-background-ack.json", 1, 2),
        ("origin-background-abort.json", 2, 2),
    ] {
        let report = read_record(device, product, file)?;
        main_store(&report)?;
        check_background_record(&report, initial, settled)
            .map_err(|error| format!("{file}: {error}"))?;
        eprintln!("background {file}: one edit in flight at head {initial}, final head {settled}");
    }
    Ok(())
}

fn check_background_record(report: &Value, initial: u64, settled: u64) -> Result<()> {
    let edits = report["edits"]
        .as_array()
        .ok_or("no background edit readings")?;
    let at = |event| edits.iter().position(|entry| entry["event"] == event);
    let held = at("background").ok_or("the app did not record the background transition")?;
    let background = &edits[held];
    if background["waitingEdits"] != 1
        || background["blockedEdit"] != 1
        || background["head"] != initial
        || report["head"] != settled
    {
        return Err("the background write did not have the expected outcome".into());
    }
    if settled != initial {
        let after_commit = edits
            .iter()
            .position(|entry| {
                entry["event"] == "outcome"
                    && entry["head"] == settled
                    && entry["waitingEdits"] == 0
            })
            .ok_or("no committed outcome after backgrounding Save")?;
        let save = at("save-frame").ok_or("no presented frame after the committed Save")?;
        let done = at("done").ok_or("the counted build did not tap Done")?;
        let list = at("done-frame").ok_or("no counted list frame after Done")?;
        if !(held < after_commit && after_commit < save && save < done && done < list)
            || edits[save]["head"] != settled
            || edits[save]["waitingEdits"] != 0
            || !has_label(&edits[save], "ack")
            || !has_label(&edits[list], "Add note")
            || edits[list]["head"] != settled
        {
            return Err("Save and Done did not settle in order on presented frames".into());
        }
        main_store(&edits[list])?;
    }
    Ok(())
}

fn empty_after_removing_store(device: &mut Simulator, product: &Product) -> Result<()> {
    let data = data_path(device, product)?;
    if !data.is_dir() {
        return Err("the directory removal fixture did not have a store".into());
    }
    prepare(&data, 0)?;
    let (reopened, pid) = device.launch(product, "origin-deleted-store.json", &[])?;
    device.stop(pid)?;
    check_removed_store(&reopened)
}

fn check_removed_store(reopened: &Value) -> Result<()> {
    if !has_label(reopened, "Add note") {
        return Err("the fixture did not settle after removing the directory".into());
    }
    let identifiers = reopened["identifiers"]
        .as_array()
        .ok_or("the settled frame has no automation identifiers")?;
    if identifiers
        .iter()
        .any(|id| id.as_str().is_some_and(|id| id.starts_with("row-")))
    {
        return Err("a row survived removal of the origin directory".into());
    }
    Ok(())
}

fn check_seeds(
    device: &mut Simulator,
    variants: &[(&str, Product)],
    release: &Product,
) -> Result<()> {
    let mut failures = Vec::new();
    let mut check = |name: &str, result: Result<()>| match result {
        Ok(()) => eprintln!("{name}: held"),
        Err(error) => failures.push(format!("{name}: {error}")),
    };
    for ((case, _), (_, product)) in SEEDS.iter().zip(variants) {
        let result = (|| -> Result<()> {
            let (file, head) = match *case {
                "drop-last-character" => ("origin-drop-last.json", 1),
                "withheld-covering-reads" => ("origin-withheld-covering-reads.json", 65),
                "edit-store-on-main" => ("origin-store-on-main.json", 1),
                "other-directory" => ("origin-other-directory.json", 1),
                _ => unreachable!(),
            };
            let record = read_record(device, product, file)?;
            if record["head"] != head {
                return Err(format!("expected settled head {head}, got {}", record["head"]).into());
            }
            if *case == "edit-store-on-main" {
                match main_store(&record) {
                    Err(error)
                        if error.to_string()
                            == "the byte store was called on main during an edit" =>
                    {
                        eprintln!("{case} refused: {error}");
                    }
                    _ => return Err("the edit on main did not fail the store counter".into()),
                }
            } else {
                main_store(&record)?;
            }
            if *case == "other-directory" {
                match empty_after_removing_store(device, product) {
                    Err(error)
                        if error.to_string()
                            == "a row survived removal of the origin directory" =>
                    {
                        eprintln!("{case} refused: {error}");
                    }
                    _ => {
                        return Err(
                            "the alternate directory seed did not fail visible readback".into()
                        )
                    }
                }
            }
            Ok(())
        })();
        check(case, result);
    }
    check(
        "release directory removal",
        empty_after_removing_store(device, release),
    );
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n").into())
    }
}

fn readings(device: &mut Simulator, product: &Product) -> Result<()> {
    let run = read_record(device, product, "origin-adds.json")?;
    let edits = run["edits"].as_array().ok_or("no edit observations")?;
    let mut added = 0;
    let mut overlay_ms = Vec::new();
    let mut reply_ms = Vec::new();
    let mut wakes = Vec::new();
    let mut commits = Vec::new();
    let mut drains = Vec::new();
    let number = |entry: &Value, name: &str| entry[name].as_u64().unwrap_or(0);
    let time = |entry: &Value| entry["time"].as_f64().expect("time the edit observation");
    for (i, tap) in edits
        .iter()
        .enumerate()
        .filter(|(_, row)| row["event"] == "add")
    {
        let next = edits[i + 1..]
            .split(|event| event["event"] == "add")
            .next()
            .unwrap();
        added += 1;
        check_add_tap(tap, added)?;
        let title = "x".repeat(added.min(20));
        let frame = next.iter().find(|event| {
            event["event"] == "frame"
                && time(event) >= time(tap)
                && event["labels"]
                    .as_array()
                    .is_some_and(|rows| rows.iter().any(|row| row == &title))
        });
        let reply = next.iter().find(|event| {
            event["event"] == "outcome" && number(event, "head") > number(tap, "head")
        });
        if added == 1 {
            let (pending, covered) = first_add_frames(next, tap)?;
            eprintln!(
                "first typed add: presented pending revision {}, covered revision {}, committed head={:?}",
                pending["revision"], covered["revision"], reply.map(|row| number(row, "head"))
            );
        }
        if added <= 20 {
            if let Some(frame) = frame {
                overlay_ms.push(time(frame) - time(tap));
            }
            if let Some(reply) = reply {
                reply_ms.push(time(reply) - time(tap));
            }
            if let Some(end) = next.last() {
                let difference = |key| {
                    number(end, key)
                        .checked_sub(number(tap, key))
                        .expect("edit counters never go backwards")
                };
                wakes.push(difference("notifications"));
                commits.push(difference("strictCommits"));
                drains.push(difference("drains"));
            }
        }
    }
    let measurements = |mut times: Vec<f64>| {
        times.sort_by(f64::total_cmp);
        let median = if times.is_empty() {
            None
        } else {
            Some((times[(times.len() - 1) / 2] + times[times.len() / 2]) * 0.5)
        };
        (times.len(), median, times.last().copied())
    };
    eprintln!(
        "20 adds: frame (n, median, worst) {:?} ms; reply {:?} ms",
        measurements(overlay_ms),
        measurements(reply_ms)
    );
    eprintln!(
        "20 adds: writer wakes {wakes:?}; strict commits {commits:?}; main drains {drains:?}"
    );
    eprintln!(
        "adds: {added} touches, head {}, store calls on main {}",
        run["head"], run["mainStore"]
    );
    if added != 70 || run["head"] != 70 {
        return Err(format!(
            "not all 70 adds committed: {added} touches, head {}",
            run["head"]
        )
        .into());
    }
    let scrolled = check_scroll(edits)?;
    eprintln!("scroll: {scrolled} moving frames, zero byte-store calls");
    assert_eq!(
        commits, [1; 20],
        "each add commits once with strict durability"
    );
    assert!(wakes.iter().all(|n| (1..=2).contains(n)), "{wakes:?}");
    assert!(drains
        .iter()
        .zip(wakes)
        .all(|(drains, wakes)| *drains <= wakes));
    let (relaunched, pid) =
        device.launch(product, "origin-adds-relaunch.json", &["--origin-edit"])?;
    device.stop(pid)?;
    eprintln!(
        "relaunch: head {}, epoch {} to {}",
        relaunched["head"], run["epoch"], relaunched["epoch"]
    );
    assert_eq!(relaunched["head"], 70, "the same commit head reopens");
    assert_eq!(number(&relaunched, "epoch"), number(&run, "epoch") + 1);
    main_store(&run)?;
    main_store(&relaunched)?;
    let window = seed::read_rows(&data_path(device, product)?)?;
    assert_eq!(
        window.rows.len(),
        70,
        "reopen all stored rows outside the app"
    );
    let titles: Vec<_> = window
        .rows
        .iter()
        .filter_map(|presented| match presented.row.fields.get(1) {
            Some(exact_collection_api::Value::Text(title)) => Some(title.as_str()),
            _ => None,
        })
        .collect();
    for size in 1..=20 {
        let expected = "x".repeat(size);
        let occurrences = titles.iter().filter(|title| **title == expected).count();
        assert_eq!(occurrences, if size == 20 { 51 } else { 1 });
    }
    eprintln!(
        "relaunch: independently read {} stored rows and their titles",
        window.rows.len()
    );
    Ok(())
}

fn first_add_frames<'a>(leg: &'a [Value], tap: &Value) -> Result<(&'a Value, &'a Value)> {
    let reports = tap["writerReports"]
        .as_u64()
        .ok_or("no writer count at the first tap")?;
    let pending = leg
        .iter()
        .position(|entry| pending_frame(entry, tap))
        .ok_or("the first row was not presented while the reply was held")?;
    if !leg[..pending].iter().any(|entry| {
        entry["event"] == "applied"
            && entry["revision"] == leg[pending]["revision"]
            && entry["head"] == 0
            && entry["waitingEdits"] == 1
            && has_label(entry, "x")
    }) {
        return Err("the first pending row did not come from the admission revision".into());
    }
    let outcome = |entry: &Value| {
        entry["event"] == "outcome" && entry["head"] == 1 && entry["waitingEdits"] == 0
    };
    let reply = leg[pending + 1..]
        .iter()
        .position(|entry| outcome(entry) && entry["writerReports"] == reports + 1)
        .map(|i| i + pending + 1)
        .ok_or("no committed reply followed the first pending frame")?;
    let receipt = leg[reply + 1..]
        .iter()
        .position(|entry| outcome(entry) && entry["writerReports"] == reports + 2)
        .map(|i| i + reply + 1)
        .ok_or("no covering receipt followed the first committed reply")?;
    let covered = leg[receipt + 1..]
        .iter()
        .find(|entry| {
            entry["event"] == "frame"
                && entry["writerReports"] == reports + 2
                && has_label(entry, "x")
                && entry["time"]
                    .as_f64()
                    .zip(leg[receipt]["time"].as_f64())
                    .is_some_and(|(frame, answer)| frame >= answer)
        })
        .ok_or("no presented row followed the covering receipt")?;
    if !leg[pending..]
        .iter()
        .filter(|entry| matches!(entry["event"].as_str(), Some("applied" | "frame")))
        .all(|entry| has_label(entry, "x"))
    {
        return Err("the first row disappeared while its reply or receipt arrived".into());
    }
    Ok((&leg[pending], covered))
}

fn check_add_tap(tap: &Value, index: usize) -> Result<()> {
    if tap["head"] != index - 1 || tap["waitingEdits"] != 0 {
        return Err(format!("Add {index} was tapped before its predecessor settled").into());
    }
    Ok(())
}

fn check_scroll(edits: &[Value]) -> Result<usize> {
    let scrolled = |entry: &Value| entry["event"] == "scroll" && entry["head"] == 70;
    let first = edits
        .iter()
        .position(scrolled)
        .ok_or("no frame read a real scroll offset")?;
    let time = |entry: &Value| entry["time"].as_f64().expect("time the scroll observation");
    let before = edits[..first]
        .iter()
        .rev()
        .find(|entry| {
            entry["event"] == "outcome"
                && entry["head"] == 70
                && entry["waitingEdits"] == 0
                && time(entry) <= time(&edits[first])
        })
        .ok_or("no settled outcome precedes the first scroll sample")?;
    let mut count = 0;
    let mut last = &edits[first];
    for sample in edits[first..]
        .iter()
        .filter(|entry| scrolled(entry) && time(entry) >= time(before))
    {
        if sample["writerStore"] != before["writerStore"] {
            return Err(
                "scroll frames did not keep the preceding outcome's byte-store count".into(),
            );
        }
        count += 1;
        last = sample;
    }
    if edits[first]["offset"] == last["offset"] {
        return Err("the scroll did not move over the settled run".into());
    }
    Ok(count)
}

#[test]
fn an_applied_row_and_a_late_frame_do_not_release_the_first_edit() {
    use serde_json::json;
    let tap = json!({"event":"add", "strictCommits":1, "writerReports":4, "time":0});
    let applied = json!({"event":"applied", "revision":2, "head":0,
        "waitingEdits":1, "labels":["x"]});
    let pending = json!({"event":"frame", "revision":2, "head":0, "waitingEdits":1,
        "blockedEdit":1, "strictCommits":1, "writerReports":4, "labels":["x", "Adding…"], "time":1});
    let reply = json!({"event":"outcome", "head":1, "waitingEdits":0, "writerReports":5});
    let receipt = json!({"event":"outcome", "head":1, "waitingEdits":0, "writerReports":6,
        "time":2});
    let covered = json!({"event":"frame", "revision":3, "head":1, "writerReports":6,
        "labels":["x"], "time":3});
    let mut leg = vec![applied, reply, receipt, covered];
    let fixture = exact_apple_tool::build::product_directory(&format!(
        "origin-pending-frame-test-{}",
        std::process::id()
    ));
    fs::create_dir_all(&fixture).unwrap();
    let record = fixture.join("edits.json");
    let release = fixture.join("release");
    let write = |leg: &[Value]| {
        let edits = [&[tap.clone()], leg].concat();
        fs::write(&record, json!({"edits":edits}).to_string()).unwrap();
    };
    write(&leg);
    assert!(!release_after_pending_frame(&record, &release).unwrap());
    assert!(!release.exists());
    assert_eq!(
        first_add_frames(&leg, &tap).unwrap_err().to_string(),
        "the first row was not presented while the reply was held"
    );
    leg.insert(1, pending);
    write(&leg);
    assert!(release_after_pending_frame(&record, &release).unwrap());
    assert!(release.exists());
    first_add_frames(&leg, &tap).unwrap();
    fs::remove_dir_all(fixture).unwrap();
}

#[test]
fn a_directory_removal_does_not_admit_a_row_with_an_unexpected_title() {
    let mut frame = serde_json::json!({
        "labels":["Add note","survivor"], "identifiers":["notes","row-r1","open-survivor"]
    });
    assert_eq!(
        check_removed_store(&frame).unwrap_err().to_string(),
        "a row survived removal of the origin directory"
    );
    frame["labels"] = serde_json::json!(["Add note"]);
    frame["identifiers"] = serde_json::json!(["notes"]);
    check_removed_store(&frame).unwrap();
}

#[test]
fn eventually_committing_every_add_does_not_admit_overlapping_taps() {
    let mut tap = serde_json::json!({"head":39, "waitingEdits":1});
    assert_eq!(
        check_add_tap(&tap, 41).unwrap_err().to_string(),
        "Add 41 was tapped before its predecessor settled"
    );
    tap["head"] = serde_json::json!(40);
    assert!(check_add_tap(&tap, 41).is_err());
    tap["waitingEdits"] = serde_json::json!(0);
    check_add_tap(&tap, 41).unwrap();
}

#[test]
fn a_later_receipt_cannot_supply_the_baseline_for_an_earlier_scroll() {
    use serde_json::json;
    let mut edits = [
        json!({"event":"outcome", "head":70, "waitingEdits":0, "writerStore":41, "time":1}),
        json!({"event":"scroll", "head":70, "writerStore":41, "offset":10, "time":2}),
        json!({"event":"scroll", "head":70, "writerStore":41, "offset":20, "time":3}),
        json!({"event":"outcome", "head":70, "waitingEdits":0, "writerStore":42, "time":4}),
    ];
    assert_eq!(check_scroll(&edits).unwrap(), 2);
    for entry in &mut edits[1..=2] {
        entry["writerStore"] = json!(42);
    }
    assert_eq!(
        check_scroll(&edits).unwrap_err().to_string(),
        "scroll frames did not keep the preceding outcome's byte-store count"
    );
}

#[test]
fn an_acknowledged_commit_requires_its_frame_and_the_counted_done() {
    use serde_json::json;
    let mut record = json!({"head":2, "mainStore":0, "edits":[
        {"event":"background", "head":1, "waitingEdits":1, "blockedEdit":1},
        {"event":"outcome", "head":2, "waitingEdits":0},
        {"event":"save-frame", "head":2, "waitingEdits":0, "labels":["ack"]}
    ]});
    assert_eq!(
        check_background_record(&record, 1, 2)
            .unwrap_err()
            .to_string(),
        "the counted build did not tap Done"
    );
    record["edits"].as_array_mut().unwrap().extend([
        json!({"event":"done", "head":2}),
        json!({"event":"done-frame", "head":2, "mainStore":0, "labels":["Add note"]}),
    ]);
    check_background_record(&record, 1, 2).unwrap();
    record["head"] = json!(1);
    assert_eq!(
        check_background_record(&record, 1, 2)
            .unwrap_err()
            .to_string(),
        "the background write did not have the expected outcome"
    );
}
