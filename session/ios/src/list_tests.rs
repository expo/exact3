//! The list fixture's walk (`apps/apple-list`), the same records sent to the session's engine
//! and to the iOS host: open; scroll to the end three times, each asking the next page once;
//! the last page asks nothing; type, then the clock short of the debounce (nothing asked) and
//! past it (one search). Engine and iOS agree at every step. Seeded, the development host lends
//! the machine's clock, and the debounce fires on wall time before the clock reaches it.
use super::*;
use exact_session_host::{Completion as Reply, ScrollMotion, Through};
use std::time::Duration;

fn asked(
    host: &mut dyn Host,
) -> Result<Vec<exact_session_host::Work<exact_engine_api::CapabilityInfo>>, String> {
    match host.send(Record::Requests).result {
        Ok(Answered::Requests(work)) => Ok(work),
        other => Err(format!("requests: {other:?}")),
    }
}
fn urls(host: &mut dyn Host) -> Result<Vec<String>, String> {
    Ok(asked(host)?.into_iter().map(|w| w.url).collect())
}
fn answer(host: &mut dyn Host, app: &Path, url: &str, file: &str) -> Result<(), String> {
    let work = asked(host)?
        .into_iter()
        .find(|w| w.url == url)
        .ok_or(format!("{url} was not asked"))?;
    let body = fs::read(app.join("data").join(file)).map_err(|e| e.to_string())?;
    let reply = Reply::Response {
        status: 200,
        headers: vec![],
        body,
    };
    match host
        .send(Record::Reply {
            capability: work.capability,
            reply,
        })
        .result
    {
        Ok(Answered::Replied(exact_session_host::Verdict::Accepted)) => Ok(()),
        other => Err(format!("answer {url}: {other:?}")),
    }
}
fn texts(host: &mut dyn Host, id: &str) -> Result<Vec<String>, String> {
    match host.send(Record::Texts(id.into())).result {
        Ok(Answered::Texts(t)) => Ok(t),
        other => Err(format!("show {id}: {other:?}")),
    }
}

/// Each step's outstanding requests and the list's state line, as the host answers them.
fn walk(host: &mut dyn Host, app: &Path, platform: bool) -> Result<Vec<String>, String> {
    let page = |n: u32| format!("https://list.example/rows/{n}");
    let mut steps = vec![];
    let mut step = |name: &str, host: &mut dyn Host| -> Result<(), String> {
        steps.push(format!(
            "{name}: {:?} {:?}",
            urls(host)?,
            texts(host, "state")?
        ));
        Ok(())
    };
    match host.send(Record::Open("/".into())).result {
        Ok(Answered::Opened(Ok(url))) if url == "/" => {}
        other => return Err(format!("open: {other:?}")),
    }
    step("open", host)?;
    answer(host, app, &page(1), "page-1.json")?;
    for n in 2..=5 {
        let scrolled = host.send(Record::Scroll {
            test_id: "rows".into(),
            motion: ScrollMotion::End,
        });
        let Ok(Answered::Scrolled { position, through }) = scrolled.result else {
            return Err(format!("scroll {n}: {:?}", scrolled.result));
        };
        // The maximum is the engine's f32 layout; UIKit aligns the offset to the pixel grid.
        let end = (position.offset - position.maximum).abs()
            <= position.maximum.abs() * f64::from(f32::EPSILON);
        if platform && (through != Through::Platform || !end) {
            return Err(format!(
                "scroll {n} on the platform: {position:?} {through:?}"
            ));
        }
        step(&format!("scroll to the end {n}"), host)?;
        let asked = urls(host)?;
        if n == 5 {
            if !asked.is_empty() {
                return Err(format!("the last page asked {asked:?}"));
            }
            break;
        }
        if asked != [page(n)] {
            let state = texts(host, "state")?;
            return Err(format!(
                "scroll {n} asked {asked:?} at {position:?}, state {state:?}"
            ));
        }
        answer(host, app, &page(n), &format!("page-{n}.json"))?;
    }
    if texts(host, "state")? != ["160|5|true|4"] {
        return Err(format!("state {:?}", texts(host, "state")?));
    }
    let typed = host.send(Record::Type {
        test_id: "search".into(),
        text: "a".into(),
    });
    if typed.result.is_err() {
        return Err(format!("type: {:?}", typed.result));
    }
    // A development clock does not move with the machine's.
    std::thread::sleep(Duration::from_millis(400));
    for (by, want) in [
        (299.0, vec![]),
        (1.0, vec!["https://list.example/search/a".to_string()]),
    ] {
        match host.send(Record::Clock { by_ms: Some(by) }).result {
            Ok(Answered::Clocked { .. }) => {}
            Err(refusal) => return Err(format!("clock +{by}: {}", refusal.message)),
            other => return Err(format!("clock +{by}: {other:?}")),
        }
        step(&format!("clock +{by}"), host)?;
        if urls(host)? != want {
            return Err(format!("clock +{by} asked {:?}", urls(host)?));
        }
    }
    Ok(steps)
}

fn ios(session: &str, app: &Path, root: &Path, seed: &str) -> Ios {
    let mut host = Ios::launch(session, app, root).unwrap();
    if !seed.is_empty() {
        host.device.as_mut().unwrap().stop(host.pid).unwrap();
        host.pid = 0;
        host.stream = None;
        fs::remove_file(&host.socket).unwrap();
        host.start_with(seed).unwrap();
    }
    host
}

#[test]
#[ignore = "leases a simulator and runs the list fixture on the development host"]
fn the_list_walk_agrees_on_the_engine_and_ios_and_a_live_development_clock_is_refused() {
    captured_inputs_require_the_issuing_apple_callback();
    let root = PathBuf::from(format!("/tmp/ex3-list-{}", std::process::id()));
    let app = resident_tests::stage_app(
        &exact_apple_tool::root().join("apps/apple-list"),
        root.join("app"),
    );
    let mut engine =
        exact_session_host_engine::Interim::launch(&app, &root.join("engine")).unwrap();
    let on_engine = walk(&mut engine, &app, false);
    let _ = engine.send(Record::Close);
    let mut host = ios(&format!("list-{}", std::process::id()), &app, &root, "");
    let on_ios = walk(&mut host, &app, true);
    let _ = host.send(Record::Close);
    eprintln!("engine: {on_engine:#?}\nios: {on_ios:#?}");
    assert_eq!(on_engine, on_ios, "engine and iOS agree at every step");
    assert_eq!(on_ios.as_ref().map(Vec::len), Ok(7));
    let mut lossy = ios(
        &format!("list-lossy-{}", std::process::id()),
        &app,
        &root,
        "uses-core-scroll-target",
    );
    let refused = walk(&mut lossy, &app, true);
    let _ = lossy.send(Record::Close);
    assert!(refused.unwrap_err().starts_with("scroll 2 asked [] at "));
    let mut seeded = ios(
        &format!("list-live-{}", std::process::id()),
        &app,
        &root,
        "live-clock",
    );
    let refused = walk(&mut seeded, &app, true);
    let _ = seeded.send(Record::Close);
    eprintln!("seeded live-clock: {refused:?}");
    assert_eq!(
        refused.unwrap_err(),
        "clock +299: clock advance refused; inspect the engine record"
    );
    let _ = fs::remove_dir_all(&root);
}

// Development and release present the same inputs and refuse the same restamped seeds.
fn captured_inputs_require_the_issuing_apple_callback() {
    let root = exact_apple_tool::root();
    let out = root.join("target/captured-inputs");
    fs::create_dir_all(&out).unwrap();
    exact_apple_tool::build::prebuild(true).unwrap();
    let list = root.join("apps/apple-list/app.contract");
    let image = root.join("apple/tool/tests/scene_admission/image-button.contract");
    let mut unexpected = Vec::new();
    for (variant, development) in [("development", true), ("release", false)] {
        for (kind, fixture, counts, seeds) in [
            (
                "list",
                &list,
                serde_json::json!({
                    "stale-press": [0, 0], "stale-text": [0, 0],
                    "current-press": [1, 1], "current-text": [1, 1],
                    "stale-wake": [0, 0], "current-wake": 1, "live-wake": 1,
                }),
                &["--relabel-shown", "--relabel-wake"][..],
            ),
            (
                "image",
                &image,
                serde_json::json!({
                    "stale-press": [0, 0], "current-press": [1, 1],
                }),
                &["--relabel-shown"][..],
            ),
        ] {
            match capture_callbacks(&out, fixture, kind, variant, development, &[]) {
                Ok(row)
                    if row["failures"] == serde_json::json!([])
                        && row["observations"] == counts => {}
                Ok(row) => unexpected.push(format!("{kind} {variant}: {row}")),
                Err(error) => unexpected.push(format!("{kind} {variant}: {error}")),
            }
            let name = format!("{variant}-seed");
            match capture_callbacks(&out, fixture, kind, &name, development, seeds) {
                Ok(row) => {
                    let failures = row["failures"].as_array().cloned().unwrap_or_default();
                    let refused = |message| failures.iter().any(|failure| failure == message);
                    if !refused("reopened press delivered the old callback")
                        || kind == "list"
                            && (!refused("reopened text delivered the old callback")
                                || !refused("equal-time re-arm delivered the old wake"))
                    {
                        unexpected.push(format!(
                            "{kind} {name}: seed was not refused for its effect: {row}"
                        ));
                    }
                }
                Err(error) => unexpected.push(format!("{kind} {name}: {error}")),
            }
        }
    }
    for (variant, development) in [("development", true), ("release", false)] {
        let name = format!("{variant}-retired-drain-seed");
        match capture_callbacks(
            &out,
            &list,
            "list",
            &name,
            development,
            &["--retired-wake-drains"],
        ) {
            Ok(row)
                if row["observations"]["stale-wake"] == serde_json::json!([1, 0])
                    && row["failures"].as_array().is_some_and(|failures| {
                        failures
                            .iter()
                            .any(|f| f == "equal-time re-arm delivered the old wake")
                    }) => {}
            Ok(row) => unexpected.push(format!(
                "list {name}: seed did not drain the queued edit: {row}"
            )),
            Err(error) => unexpected.push(format!("list {name}: {error}")),
        }
    }
    assert!(unexpected.is_empty(), "{}", unexpected.join("\n"));
}

fn capture_callbacks(
    out: &Path,
    fixture: &Path,
    kind: &str,
    variant: &str,
    development: bool,
    seeds: &[&str],
) -> Result<Value, String> {
    let product = checked(exact_apple_tool::build::build_app_from(
        exact_apple_tool::build::Options {
            simulator: true,
            reference: false,
            development,
        },
        &format!("apple-{kind}-captured-inputs"),
        fixture,
    ))?;
    let name = format!("captured-inputs-{kind}-{variant}-{}", std::process::id());
    let holder = exact_session_host::lease::Holder::current(&name, out)?;
    let mut device = pool::Device::lease(holder, &product.identifier, false, |_| Ok(()))?;
    device.install(&product)?;
    let report = device.documents(&product)?.join("captured-inputs.json");
    if report.exists() {
        fs::remove_file(&report).map_err(|error| error.to_string())?;
    }
    let mut arguments = vec!["--captured-inputs-suite"];
    arguments.extend_from_slice(seeds);
    let pid = device.start(&product, &arguments)?;
    let start = std::time::Instant::now();
    let row = loop {
        match fs::read(&report) {
            Ok(bytes) => {
                break serde_json::from_slice::<Value>(&bytes).map_err(|error| error.to_string())?
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                if start.elapsed() >= Duration::from_secs(30) {
                    return Err(format!("PID {pid} did not report a presented result"));
                }
                device.live(pid)?;
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(error) => return Err(format!("read input report: {error}")),
        }
    };
    device.stop(pid)?;
    device.delete()?;
    fs::write(
        out.join(format!("{kind}-{variant}.json")),
        serde_json::to_vec_pretty(&row).unwrap(),
    )
    .map_err(|error| error.to_string())?;
    eprintln!("{kind} {variant}, {:?}: {row}", start.elapsed());
    Ok(row)
}
