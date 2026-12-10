//! Hostless W1 verification for release request retirement (`LLP 1247.002`).
use std::process::Command;

#[test]
fn release_request_retirement_bounds_book_size() {
    let source = r#"
type Item = {
  value: string,
}

source read() -> Item:
  url "https://retire.example/item"

source save(n: number) -> Item:
  url "https://retire.example/save/{n}"
  method "POST"

component App:
  state count = 0
  resource item = read() as shape Item
  mutation saving as shape Item refreshes item
  action persist:
    send saving = save(count)
    count = count + 1
  view:
    column:
      text item.value
      button press=persist testId="save":
        text "Save"
"#;

    let viewport_source = r#"
type Window = {
  width: number,
}

type Item = {
  value: string,
}

source read() -> Item:
  url "https://retire.example/item"

source save(n: number) -> Item:
  url "https://retire.example/save/{n}"
  method "POST"

component App:
  state count = 0
  resource vp = exactViewport() as shape Window
  resource item = read() as shape Item
  mutation saving as shape Item refreshes item
  action persist:
    send saving = save(count)
    count = count + 1
  view:
    column:
      text `${vp.width}:${item.value}`
      button press=persist testId="save":
        text "Save"
"#;

    let build_release = |contract_src: &str| -> String {
        let dir = tempfile::tempdir().unwrap();
        let app = dir.path().join("app");
        let out = dir.path().join("site");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(app.join("app.contract"), contract_src).unwrap();
        std::fs::write(
            app.join("app.json"),
            r#"{"name":"RetireTest","app":{"id":"dev.exact.web.retire","name":"RetireTest"}}"#,
        )
        .unwrap();
        let opts = exact_static_web::Build {
            app,
            out: out.clone(),
            development: false,
            fragment: None,
        };
        let res = exact_static_web::build(&opts);
        assert_eq!(res.exit_code, 0, "release build failed: {:?}", res.findings);
        std::fs::read_to_string(out.join("index.html")).unwrap()
    };

    let release_html = build_release(source);
    let viewport_html = build_release(viewport_source);

    // Confirm release JS emits `book.delete(...)` at all three core retirement sites and never
    // leaves `entry.status='Cancelled'` / `'Consumed'` / `'OwnerGone'` in release output.
    assert!(
        release_html.contains("book.delete(entry.capability);"),
        "release runtime must delete cancelled/retired entries from book"
    );
    assert!(
        release_html.contains("book.delete(capability);"),
        "release runtime must delete consumed entries from book"
    );
    assert!(!release_html.contains("entry.status='Cancelled';"));
    assert!(!release_html.contains("entry.status='Consumed';"));
    assert!(!release_html.contains("entry.status='OwnerGone';"));
    assert!(
        viewport_html.contains(
            "if(entry.status==='Pending'){book.delete(entry.capability);entry.controller.abort();}"
        ),
        "viewport release runtime must keep Pending guard for platformEntry"
    );

    // Extract the emitted inline `<script>` body and run it in Bun over 200 completed cycles +
    // 200 cancelled-by-supersede cycles, verifying peak `book.size`, O(live) `release()` scan
    // work, viewport `platformEntry` preservation, and W1 negative control (omitting `book.delete`).
    let extract_script = |html: &str| -> String {
        let start = html.rfind("<script>").expect("inline script start") + "<script>".len();
        let end = html[start..].find("</script>").expect("inline script end") + start;
        html[start..end].to_owned()
    };
    let main_script = extract_script(&release_html);
    let vp_script = extract_script(&viewport_html);

    let probe = r#"
const fs = require('node:fs');
const payload = JSON.parse(fs.readFileSync(process.argv[2], 'utf8'));

function runScript(js, mode) {
  let maxBookSize = 0;
  let releaseVisitsAtEarly = 0;
  let releaseVisitsAtLate = 0;
  let currentCycle = 0;
  let fetchResolvers = [];
  let abortedCount = 0;
  let pagehideListeners = [];
  let rootChildren = [];
  const buttons = {};

  function makeNode(tag) {
    return {
      tag,
      dataset: {},
      attrs: {},
      children: [],
      textContent: '',
      firstChild: null,
      get firstElementChild() { return this.children[0] || null; },
      get nextElementSibling() { return null; },
      setAttribute(k, v) {
        this.attrs[k] = v;
        if (k === 'data-testid') buttons[v] = this;
      },
      getAttribute(k) { return this.attrs[k] ?? null; },
      insertBefore(n, before) {
        const i = this.children.indexOf(n);
        if (i >= 0) this.children.splice(i, 1);
        const bi = before ? this.children.indexOf(before) : -1;
        if (bi >= 0) this.children.splice(bi, 0, n); else this.children.push(n);
        n.parentElement = this;
      },
      remove() {
        if (!this.parentElement) return;
        const i = this.parentElement.children.indexOf(this);
        if (i >= 0) this.parentElement.children.splice(i, 1);
      },
      contains(other) {
        if (this === other) return true;
        return this.children.some(c => c.contains(other));
      },
      setSelectionRange() {},
      addEventListener() {},
      removeEventListener() {},
    };
  }
  const root = makeNode('body');
  root.isConnected = true;

  // Instrument Map to observe `book.size` and `values()` iteration count directly.
  // Note: `let acts = new Map()` is constructed first, then `book = new Map()` inside the runtime.
  // Identify `book` precisely as the Map whose `.set(k, v)` receives a capability object `{session, ticket}`.
  const OrigMap = globalThis.Map;
  let trackedBook = null;
  let valuesVisits = 0;
  class InstrumentedMap extends OrigMap {
    set(k, v) {
      if (!trackedBook && k && typeof k === 'object' && 'ticket' in k && 'session' in k) {
        trackedBook = this;
      }
      const out = super.set(k, v);
      if (this === trackedBook && this.size > maxBookSize) maxBookSize = this.size;
      return out;
    }
    values() {
      const it = super.values();
      if (this !== trackedBook) return it;
      return {
        [Symbol.iterator]() { return this; },
        next() {
          const n = it.next();
          if (!n.done) valuesVisits++;
          return n;
        },
      };
    }
  }

  const fakeDoc = {
    currentScript: { parentElement: root, remove() {} },
    createElement: tag => makeNode(tag),
    documentElement: { clientWidth: 1024, clientHeight: 768 },
    hidden: false,
  };
  const fakeWindow = {
    innerWidth: 1024,
    innerHeight: 768,
    visualViewport: { width: 1024, height: 768, offsetLeft: 0, offsetTop: 0, addEventListener() {}, removeEventListener() {} },
    matchMedia: () => ({ matches: false, addEventListener() {}, removeEventListener() {} }),
    devicePixelRatio: 1,
    addEventListener(type, fn) { if (type === 'pagehide') pagehideListeners.push(fn); },
    removeEventListener() {},
    requestAnimationFrame: () => 1,
    cancelAnimationFrame: () => {},
  };
  const fakeFetch = (url, opts) => new Promise((resolve, reject) => {
    const entry = { url, opts, resolve, reject };
    if (opts?.signal) {
      opts.signal.addEventListener('abort', () => {
        abortedCount++;
        const err = new Error('aborted');
        err.name = 'AbortError';
        reject(err);
      });
    }
    fetchResolvers.push(entry);
  });

  const fn = new Function(
    'document', 'window', 'addEventListener', 'removeEventListener', 'fetch', 'Map',
    'requestAnimationFrame', 'cancelAnimationFrame', 'innerWidth', 'innerHeight',
    'visualViewport', 'matchMedia', 'devicePixelRatio',
    js
  );
  fn(
    fakeDoc, fakeWindow, fakeWindow.addEventListener, fakeWindow.removeEventListener,
    fakeFetch, InstrumentedMap, fakeWindow.requestAnimationFrame, fakeWindow.cancelAnimationFrame,
    1024, 768, fakeWindow.visualViewport, fakeWindow.matchMedia, 1
  );

  async function flushMicrotasks() {
    for (let i = 0; i < 6; i++) await Promise.resolve();
  }

  return (async () => {
    if (mode === 'main') {
      // Complete initial resource load.
      const init = fetchResolvers.shift();
      init.resolve({ status: 200, text: async () => JSON.stringify({ value: 'v0' }) });
      await flushMicrotasks();

      // 200 completed mutation + resource-refresh cycles (400 requests).
      for (let i = 1; i <= 200; i++) {
        currentCycle = i;
        const vBefore = valuesVisits;
        buttons['save'].onclick({ stopPropagation() {}, preventDefault() {} });
        if (i === 2) releaseVisitsAtEarly = valuesVisits - vBefore;
        if (i === 200) releaseVisitsAtLate = valuesVisits - vBefore;
        const r1 = fetchResolvers.shift();
        r1.resolve({ status: 200, text: async () => JSON.stringify({ value: 's' + i }) });
        await flushMicrotasks();
        const r2 = fetchResolvers.shift();
        r2.resolve({ status: 200, text: async () => JSON.stringify({ value: 'v' + i }) });
        await flushMicrotasks();
      }

      // 200 cancelled-by-supersede cycles (`mode="newest"`).
      for (let i = 1; i <= 200; i++) {
        buttons['save'].onclick({ stopPropagation() {}, preventDefault() {} });
      }
      // Drain the final active save and its resource refresh.
      while (fetchResolvers.length > 1) fetchResolvers.shift();
      const last = fetchResolvers.shift();
      last.resolve({ status: 200, text: async () => JSON.stringify({ value: 'final' }) });
      await flushMicrotasks();
      const refreshed = fetchResolvers.shift();
      refreshed.resolve({ status: 200, text: async () => JSON.stringify({ value: 'refreshed' }) });
      await flushMicrotasks();

      const sizeBeforePagehide = trackedBook.size;
      for (const l of pagehideListeners) l({ persisted: false });
      await flushMicrotasks();
      return {
        maxBookSize,
        finalSize: trackedBook.size,
        sizeBeforePagehide,
        releaseVisitsAtEarly,
        releaseVisitsAtLate,
        abortedCount,
      };
    } else {
      // Viewport mode: platformEntry lives in book alongside item/mutation requests.
      const init = fetchResolvers.shift();
      init.resolve({ status: 200, text: async () => JSON.stringify({ value: 'vp0' }) });
      await flushMicrotasks();
      for (let i = 1; i <= 25; i++) {
        buttons['save'].onclick({ stopPropagation() {}, preventDefault() {} });
        const r1 = fetchResolvers.shift();
        r1.resolve({ status: 200, text: async () => JSON.stringify({ value: 's' + i }) });
        await flushMicrotasks();
        const r2 = fetchResolvers.shift();
        r2.resolve({ status: 200, text: async () => JSON.stringify({ value: 'vp' + i }) });
        await flushMicrotasks();
      }
      const sizeAfterTurns = trackedBook.size;
      for (const l of pagehideListeners) l({ persisted: false });
      await flushMicrotasks();
      return { maxBookSize, sizeAfterTurns, abortedCount };
    }
  })();
}

(async () => {
  const real = await runScript(payload.main, 'main');
  const vp = await runScript(payload.vp, 'vp');
  const seededJs = payload.main
    .replaceAll('book.delete(entry.capability);', '')
    .replaceAll('book.delete(capability);', '');
  const seeded = await runScript(seededJs, 'main');
  console.log(JSON.stringify({ real, vp, seeded }));
})();
"#;

    let tmp = tempfile::tempdir().unwrap();
    let probe_path = tmp.path().join("probe.mjs");
    let data_path = tmp.path().join("data.json");
    std::fs::write(&probe_path, probe).unwrap();
    std::fs::write(
        &data_path,
        serde_json::json!({ "main": main_script, "vp": vp_script }).to_string(),
    )
    .unwrap();
    let out = Command::new("bun")
        .arg(&probe_path)
        .arg(&data_path)
        .output()
        .expect("run bun probe for release request retirement");
    assert!(
        out.status.success(),
        "bun probe failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let parsed: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let real = &parsed["real"];
    let vp = &parsed["vp"];
    let seeded = &parsed["seeded"];

    // 1. Live book stays strictly bounded (<= 2) and returns to 0 on quiescence.
    assert!(
        real["maxBookSize"].as_u64().unwrap() <= 2,
        "expected peak book.size <= 2, got {real}"
    );
    assert_eq!(real["sizeBeforePagehide"].as_u64().unwrap(), 0, "{real}");
    assert_eq!(real["finalSize"].as_u64().unwrap(), 0, "{real}");
    // 2. release() scan visits stay O(live), not O(lifetime requests).
    assert_eq!(
        real["releaseVisitsAtLate"].as_u64().unwrap(),
        real["releaseVisitsAtEarly"].as_u64().unwrap(),
        "release() scan visits grew with completed history: {real}"
    );
    assert!(real["abortedCount"].as_u64().unwrap() >= 199, "{real}");

    // 3. Viewport page retains only platformEntry (size 1 after turns, peak <= 2) and never aborts it.
    assert!(vp["maxBookSize"].as_u64().unwrap() <= 2, "{vp}");
    assert_eq!(vp["sizeAfterTurns"].as_u64().unwrap(), 1, "{vp}");
    assert_eq!(vp["abortedCount"].as_u64().unwrap(), 0, "{vp}");

    // 4. W1 negative control: removing book.delete causes unbounded book growth (>= 400).
    assert!(
        seeded["maxBookSize"].as_u64().unwrap() >= 400,
        "W1 seed must fail bounded-book invariant: {seeded}"
    );
    assert!(
        seeded["releaseVisitsAtLate"].as_u64().unwrap() > 100,
        "W1 seed must exhibit O(lifetime) scan growth: {seeded}"
    );
}
