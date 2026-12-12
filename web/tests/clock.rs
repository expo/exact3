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

#[path = "support/core_engine.rs"]
mod core_engine;

#[derive(Default)]
struct Held;
impl exact_data_seam::DataSource for Held {
    fn query(
        &mut self,
        _: &str,
        _: &[exact_plan::Value],
    ) -> Result<exact_plan::Value, exact_data_seam::DataError> {
        panic!("clock fixture uses asynchronous requests")
    }
    fn answer(
        &mut self,
        _: &mut exact_data_seam::Store,
        _: &str,
        args: &[exact_plan::Value],
    ) -> Result<exact_data_seam::Answer, exact_data_seam::DataError> {
        Ok(exact_data_seam::Answer::Later(
            exact_data_seam::Request::get(&format!(
                "https://clock.example/search/{}",
                args[0].text()
            )),
        ))
    }
}
fn event(r: &mut core_engine::TestRunner<Held>, id: &str, event: core_engine::TestEvent) {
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
    let mut r = core_engine::TestRunner::boot(plan, Held, Default::default(), "/").unwrap();
    if pushed {
        event(&mut r, "enter", core_engine::TestEvent::Press);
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
            event(&mut r, "leave", core_engine::TestEvent::Press);
        }
        r.advance(at).unwrap();
        if let Some(text) = text {
            event(
                &mut r,
                "search",
                core_engine::TestEvent::Input(core_engine::ControlValue::Text(text.into())),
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
    let ceiling: toml::Value = recorded::ratchets();
    let raw_limit = ceiling["clock"]["helper_raw"].as_integer().unwrap() as usize;
    check_clock_cost(b"", 0);
    assert!(std::panic::catch_unwind(|| check_clock_cost(&vec![b'x'; raw_limit + 1], 0)).is_err());
    assert!(std::panic::catch_unwind(|| check_clock_cost(b"", 61)).is_err());
    let mut random = 17u32;
    let noise: Vec<_> = (0..raw_limit)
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
fn frame_task_publishes_with_the_display_clock() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::copy(fixture().join("app.json"), dir.path().join("app.json")).unwrap();
    std::fs::write(
        dir.path().join("app.contract"),
        include_str!("clock-frame.contract"),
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
    let html = std::fs::read_to_string(out.join("index.html")).unwrap();
    assert!(html.contains("requestAnimationFrame"));
}

#[test]
fn clock_uncovered_kinds_are_named_refusals() {
    let source = std::fs::read_to_string(fixture().join("app.contract")).unwrap();
    for (declaration, expected) in [(
        "after(300, submit, wait=frame)",
        "a timer with a wait policy",
    )] {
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

#[test]
fn long_contract_timer_chunks_waits_and_checks_deadline_across_32bit_boundary() {
    let build_script = |delay: u32, repeating: bool| {
        let dir = tempfile::tempdir().unwrap();
        std::fs::copy(fixture().join("app.json"), dir.path().join("app.json")).unwrap();
        let kind = if repeating { "every" } else { "after" };
        std::fs::write(
            dir.path().join("app.contract"),
            format!(
                "component App:\n  state n = 0\n  action inc:\n    n = n + 1\n  task later when n < 2:\n    {kind}({delay}, inc)\n  view:\n    text `counter-${{n}}` testId=\"out\"\n"
            ),
        )
        .unwrap();
        let out = dir.path().join("site");
        let built = exact_static_web::build(&exact_static_web::Build {
            app: dir.path().into(),
            out: out.clone(),
            development: false,
            fragment: None,
        });
        assert_eq!(built.exit_code, 0, "{:?}", built.findings);
        let html = std::fs::read_to_string(out.join("index.html")).unwrap();
        html.rsplit_once("<script>")
            .and_then(|(_, rest)| rest.split_once("</script>"))
            .map(|(body, _)| body.to_owned())
            .expect("timer page emits script")
    };
    let below_script = build_script(2_147_483_647, false);
    let above_script = build_script(2_147_483_648, false);
    let month_script = build_script(2_592_000_000, false);
    let repeat_script = build_script(2_592_000_000, true);

    let script = format!(
        r#"
        const MAX_INT32 = 2147483647;
        const makeEl = (tag) => ({{
          tagName: tag.toUpperCase(),
          attrs: new Map(),
          dataset: {{}},
          children: [],
          parentElement: null,
          isConnected: true,
          _textContent: '',
          get firstChild() {{ return null; }},
          get firstElementChild() {{ return this.children[0] || null; }},
          get nextElementSibling() {{
            if (!this.parentElement) return null;
            const i = this.parentElement.children.indexOf(this);
            return this.parentElement.children[i + 1] || null;
          }},
          get textContent() {{ return this._textContent; }},
          set textContent(v) {{ this._textContent = String(v); }},
          getAttribute(k) {{ return this.attrs.has(k) ? this.attrs.get(k) : null; }},
          setAttribute(k, v) {{
            this.attrs.set(k, String(v));
            if (k.startsWith('data-')) this.dataset[k.slice(5)] = String(v);
          }},
          removeAttribute(k) {{ this.attrs.delete(k); }},
          insertBefore(node, ref) {{
            if (node.parentElement) {{
              const prev = node.parentElement.children.indexOf(node);
              if (prev >= 0) node.parentElement.children.splice(prev, 1);
            }}
            node.parentElement = this;
            const at = ref ? this.children.indexOf(ref) : -1;
            if (at >= 0) this.children.splice(at, 0, node);
            else this.children.push(node);
            return node;
          }},
          remove() {{
            if (!this.parentElement) return;
            const i = this.parentElement.children.indexOf(this);
            if (i >= 0) this.parentElement.children.splice(i, 1);
            this.parentElement = null;
          }},
        }});
        const find = (el, id) => {{
          if (el.dataset?.testid === id) return el;
          for (const c of el.children) {{ const f = find(c, id); if (f) return f; }}
          return null;
        }};
        const runCase = (label, code, delay, repeating) => {{
          let now = 0, serial = 0;
          const queue = new Map(), delays = [];
          // Browser-faithful setTimeout model: any delay > INT32_MAX overflows to 1 ms.
          const root = makeEl('body');
          globalThis.document = {{ currentScript: {{ parentElement: root, remove() {{}} }}, createElement: makeEl }};
          globalThis.addEventListener = () => {{}};
          globalThis.exactClock = {{
            now: () => now,
            set: (fn, d) => {{
              delays.push(d);
              const effective = d > MAX_INT32 ? 1 : Math.max(0, d);
              const id = ++serial;
              queue.set(id, {{ fn, at: now + effective }});
              return id;
            }},
            clear: id => queue.delete(id),
          }};
          const advance = target => {{
            for (;;) {{
              const next = [...queue].filter(([, x]) => x.at <= target).sort((a, b) => a[1].at - b[1].at || a[0] - b[0])[0];
              if (!next) break;
              now = next[1].at;
              queue.delete(next[0]);
              next[1].fn();
            }}
            now = target;
          }};
          new Function(code)();
          const read = () => find(root, 'out').textContent;
          advance(200);
          if (read() !== 'counter-0') throw Error(`${{label}}: fired at 200ms (${{read()}}), delays=${{JSON.stringify(delays)}}`);
          for (const d of delays) {{
            if (d > MAX_INT32 || d < 0) throw Error(`${{label}}: out-of-range delay ${{d}}`);
          }}
          advance(delay - 1);
          if (read() !== 'counter-0') throw Error(`${{label}}: fired early at ${{delay - 1}} (${{read()}})`);
          advance(delay);
          if (read() !== 'counter-1') throw Error(`${{label}}: did not fire at ${{delay}} (${{read()}})`);
          if (repeating) {{
            advance(2 * delay - 1);
            if (read() !== 'counter-1') throw Error(`${{label}}: repeat fired early (${{read()}})`);
            advance(2 * delay);
            if (read() !== 'counter-2') throw Error(`${{label}}: repeat did not fire at 2*delay (${{read()}})`);
          }}
          for (const d of delays) {{
            if (d > MAX_INT32 || d < 0) throw Error(`${{label}}: out-of-range follow-up delay ${{d}}`);
          }}
        }};
        runCase('below-max', {below}, 2147483647, false);
        runCase('above-max', {above}, 2147483648, false);
        runCase('30-day-after', {month}, 2592000000, false);
        runCase('30-day-every', {repeat}, 2592000000, true);
        "#,
        below = serde_json::to_string(&below_script).unwrap(),
        above = serde_json::to_string(&above_script).unwrap(),
        month = serde_json::to_string(&month_script).unwrap(),
        repeat = serde_json::to_string(&repeat_script).unwrap(),
    );
    let out = std::process::Command::new("bun")
        .args(["-e", &script])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}
