#[allow(dead_code)]
#[path = "support/records.rs"]
mod recorded;
use std::path::{Path, PathBuf};
fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/web-fixture/clock")
}
#[test]
fn clock_publication() {
    let temp = tempfile::tempdir().unwrap();
    let options = exact_static_web::Build {
        app: fixture(),
        out: temp.path().join("site"),
        development: false,
        fragment: None,
    };
    let result = exact_static_web::build(&options);
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    let page = std::fs::read_to_string(options.out.join("index.html")).unwrap();
    assert!(
        page.contains("const T=["),
        "an admitted timer must emit its helper"
    );
    let document = result.result["files"]
        .as_array()
        .unwrap()
        .iter()
        .find(|file| file["file"] == "index.html")
        .unwrap();
    let growth = clock_document_growth(
        document["raw"].as_u64().unwrap(),
        document["brotli"].as_u64().unwrap(),
    );
    assert!(growth.is_empty(), "{growth:?}");
    let bytes = clock_bytes(&page);
    let lines = std::str::from_utf8(&bytes)
        .unwrap()
        .lines()
        .count()
        .max(include_str!("../src/clock.js").lines().count());
    check_clock_cost(&bytes, lines);
}

fn clock_document_growth(raw: u64, brotli: u64) -> Vec<String> {
    let limits: toml::Value = recorded::ratchets();
    [("raw", raw), ("brotli", brotli)]
        .into_iter()
        .filter_map(|(key, size)| {
            let limit = limits["clock"]
                .get(key)
                .and_then(toml::Value::as_integer)
                .expect("record clock document bytes in web/ratchets/")
                as u64;
            (size > limit)
                .then(|| format!("clock.{key} = {size}: growth needs a recorded exception"))
        })
        .collect()
}
#[test]
fn seeded_clock_document_growth_is_refused() {
    let limits: toml::Value = recorded::ratchets();
    assert!(clock_document_growth(0, 0).is_empty());
    for (key, raw, brotli) in [
        (
            "raw",
            limits["clock"]["raw"].as_integer().unwrap() as u64 + 1,
            0,
        ),
        (
            "brotli",
            0,
            limits["clock"]["brotli"].as_integer().unwrap() as u64 + 1,
        ),
    ] {
        let failures = clock_document_growth(raw, brotli);
        assert_eq!(failures.len(), 1);
        assert!(failures[0].starts_with(&format!("clock.{key} =")));
        println!("clock document seed refused: {}", failures[0]);
    }
}

#[derive(Default)]
struct Held;
impl exact_engine_api::host_seams::DataSource for Held {
    fn query(
        &mut self,
        _: &str,
        _: &[exact_plan::Value],
    ) -> Result<exact_plan::Value, exact_engine_api::host_seams::DataError> {
        panic!("clock fixture uses asynchronous requests")
    }
    fn answer(
        &mut self,
        _: &mut exact_engine_api::host_seams::Store,
        _: &str,
        args: &[exact_plan::Value],
    ) -> Result<exact_engine_api::host_seams::Answer, exact_engine_api::host_seams::DataError> {
        Ok(exact_engine_api::host_seams::Answer::Later(
            exact_engine_api::host_seams::Request::get(&format!(
                "https://clock.example/search/{}",
                args[0].text()
            )),
        ))
    }
}
fn event(
    r: &mut exact_engine_api::host_seams::web_runtime::WebRunner<Held>,
    id: &str,
    event: exact_engine_api::host_seams::web_runtime::WebEvent,
) {
    let k = r.kernel();
    let view = k.node_by_key(k.find_by_test_id(id)[0]).unwrap().id;
    r.dispatch(view, event).unwrap();
}
#[test]
fn clock_runner_trace() {
    runner_trace(fixture().join("app.contract"), false);
}
#[test]
fn clock_tabs_runner_trace() {
    runner_trace(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/clock-tabs.contract"),
        true,
    );
}
fn runner_trace(path: PathBuf, pushed: bool) {
    let plan = contract::compile_path(&path).unwrap();
    let mut r = exact_engine_api::host_seams::web_runtime::WebRunner::boot(
        plan,
        Held,
        exact_engine_api::host_seams::web_runtime::WebDom::with_monospace(),
        Default::default(),
        "/",
    )
    .unwrap();
    if pushed {
        event(
            &mut r,
            "enter",
            exact_engine_api::host_seams::web_runtime::WebEvent::Press,
        );
    }
    let mut requests = vec![];
    let mut trace = vec![];
    for (at, text, capture) in [
        (0., Some("a"), false),
        (50., Some("ab"), false),
        (100., Some("abc"), false),
        (399., None, true),
        (400., None, true),
        (500., Some("abcd"), false),
        (700., Some("abcde"), false),
        (800., None, true),
        (1000., None, true),
        (1100., Some("abcdef"), false),
        (100000., None, true),
    ] {
        if at == 100000. {
            event(
                &mut r,
                "leave",
                exact_engine_api::host_seams::web_runtime::WebEvent::Press,
            );
        }
        let advanced = r.advance_timed(at);
        assert!(advanced.error.is_none(), "{:?}", advanced.error);
        if let Some(text) = text {
            event(
                &mut r,
                "search",
                exact_engine_api::host_seams::web_runtime::WebEvent::Input(
                    exact_engine_api::host_seams::web_runtime::ControlValue::Text(text.into()),
                ),
            );
        }
        requests.extend(
            r.take_requests()
                .into_iter()
                .map(|r| r.request.url.rsplit('/').next().unwrap().to_string()),
        );
        if capture {
            trace.push(requests.clone());
        }
    }
    assert_eq!(
        trace,
        vec![
            vec![],
            vec!["abc"],
            vec!["abc"],
            vec!["abc", "abcde"],
            vec!["abc", "abcde"]
        ]
    );
    println!("CLOCK_TRACE={}", serde_json::to_string(&trace).unwrap());
}

fn clock_bytes(page: &str) -> Vec<u8> {
    let helper = page
        .split_once("const T=")
        .unwrap()
        .1
        .split_once("const session=")
        .unwrap()
        .0;
    let timing = page
        .split_once("const timing=")
        .unwrap()
        .1
        .split_once(';')
        .unwrap()
        .0;
    // Include the declaration, action, gate/key probe, accepted-turn call and retirement call.
    format!("const T={helper}const timing={timing};tick(timing);c.clear(h);").into_bytes()
}
fn check_clock_cost(bytes: &[u8], lines: usize) {
    use std::io::Write;
    let ceiling: toml::Value = recorded::ratchets();
    let mut compressed = Vec::new();
    brotli::CompressorWriter::new(&mut compressed, 4096, 11, 22)
        .write_all(bytes)
        .unwrap();
    for (key, count) in [
        ("helper_raw", bytes.len()),
        ("helper_brotli", compressed.len()),
        ("helper_lines", lines),
    ] {
        assert!(
            count <= ceiling["clock"][key].as_integer().unwrap() as usize,
            "clock.{key} = {count}: growth needs a recorded exception"
        );
    }
    println!(
        "CLOCK_BYTES={} raw/{} Brotli; {lines} helper lines",
        bytes.len(),
        compressed.len()
    );
}
#[test]
fn seeded_clock_cost_refuses_growth() {
    check_clock_cost(b"", 0);
    assert!(std::panic::catch_unwind(|| check_clock_cost(&vec![b'x'; 596], 0)).is_err());
    assert!(std::panic::catch_unwind(|| check_clock_cost(b"", 61)).is_err());
    let mut random = 17u32;
    let noise: Vec<_> = (0..571)
        .map(|_| {
            random ^= random << 13;
            random ^= random >> 17;
            random ^= random << 5;
            random as u8
        })
        .collect();
    assert!(std::panic::catch_unwind(|| check_clock_cost(&noise, 0)).is_err());
}
#[test]
fn clock_uncovered_kinds_are_named_refusals() {
    let source = std::fs::read_to_string(fixture().join("app.contract")).unwrap();
    for (declaration, expected) in [
        ("every(frame, submit)", "an animation clock"),
        (
            "after(300, submit, wait=frame)",
            "a timer with a wait policy",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("app.json"),
            std::fs::read(fixture().join("app.json")).unwrap(),
        )
        .unwrap();
        std::fs::write(
            dir.path().join("app.contract"),
            source.replace("after(300, submit)", declaration),
        )
        .unwrap();
        let result = exact_static_web::build(&exact_static_web::Build {
            app: dir.path().into(),
            out: dir.path().join("site"),
            development: false,
            fragment: None,
        });
        assert_eq!(result.exit_code, 1, "{declaration} unexpectedly admitted");
        assert!(
            result
                .findings
                .iter()
                .any(|d| d.actual.as_deref() == Some(expected)),
            "{declaration}: {:?}",
            result.findings
        );
    }
}

#[test]
fn clock_without_resources_still_emits_a_helper() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("app.json"),
        std::fs::read(fixture().join("app.json")).unwrap(),
    )
    .unwrap();
    std::fs::write(dir.path().join("app.contract"),"component App\n  state n = 0\n  action tick\n    n = 1\n  task once mount\n    after(300, tick)\n  view\n    text `${n}` testId=\"n\"\n").unwrap();
    let options = exact_static_web::Build {
        app: dir.path().into(),
        out: dir.path().join("site"),
        development: false,
        fragment: None,
    };
    let result = exact_static_web::build(&options);
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    let page = std::fs::read_to_string(options.out.join("index.html")).unwrap();
    assert!(page.contains("const T=["), "timer admission without helper");
}

#[test]
fn clock_hook_words_in_keys_remain_literals() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::copy(fixture().join("app.json"), dir.path().join("app.json")).unwrap();
    let key = "/*clock.release*//*clock.retire*/";
    let source = std::fs::read_to_string(fixture().join("app.contract")).unwrap();
    std::fs::write(
        dir.path().join("app.contract"),
        source.replace("key=draft", &format!("key=\"{key}\"")),
    )
    .unwrap();
    let out = dir.path().join("site");
    let result = exact_static_web::build(&exact_static_web::Build {
        app: dir.path().into(),
        out: out.clone(),
        development: false,
        fragment: None,
    });
    assert_eq!(result.exit_code, 0, "{:?}", result.findings);
    let page = std::fs::read_to_string(out.join("index.html")).unwrap();
    assert!(
        page.contains(&serde_json::to_string(key).unwrap()),
        "a timer key's authored hook words must retain their value"
    );
}
