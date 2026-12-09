//! W1 verification gates for `LLP 1229.005` (`S1`, `S2`, `S4`) on `exact-static-web`:
//! - `S1`: checked `$i53*`, `FloatToInt` (`roundToInt(0.49999999999999994) == 0`), `$ucmp`
//!   Unicode scalar comparison (`U+E000 < U+10000`), pre-`JSON.parse` `$jsonInt` validation
//!   beside sibling floats, and `apps/hello` `P9` (`<= 286 B raw`, `0 JS`, zero unused helpers);
//! - `S2`: full 6-row load truth table (`else F`, separate `keep` cache, `A -> B -> A`),
//!   keyed `queue(cap=1, key=id)` in-place replacement at cap, `latest` A/B/C exact `sent`,
//!   `parallel` out-of-order `conclude == false` leaving prior `.faulted == true`,
//!   single-turn L0 -> L1 nested rollback (`on s.ok`, `on s.err`, `abort`) -> L2 post-rollback
//!   refresh & promotion, `on mount:` once, `persist key=`, and two isolated sessions (`P12`);
//! - `S4`: zero-wrapper nearest-ancestor `with style(...)` (`#00f` grandchild) and typed `light-dark(...)`.

use std::path::Path;
use std::process::Command;

fn run_bun(script: &str) -> String {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("test.mjs");
    std::fs::write(&file, script).unwrap();
    let out = Command::new("bun")
        .arg(&file)
        .output()
        .expect("bun must be available for Web W1 verification");
    assert!(
        out.status.success(),
        "bun failed:\nstdout:\n{}\nstderr:\n{}\n",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn build_slate_web(src: &str, development: bool) -> (String, String) {
    let tmp = tempfile::tempdir().unwrap();
    let app = tmp.path().join("app");
    let out = tmp.path().join("out");
    std::fs::create_dir_all(&app).unwrap();
    std::fs::write(
        app.join("app.json"),
        r#"{"name":"SlateWebTest","short_name":"Test","id":"com.exact.slateweb","contractEdition":"slate-1","start_url":"/","display":"standalone","app":{"id":"com.exact.slateweb","name":"Test"}}"#,
    )
    .unwrap();
    std::fs::write(app.join("app.contract"), src).unwrap();
    let res = exact_static_web::build(&exact_static_web::Build {
        app,
        out: out.clone(),
        development,
        fragment: None,
    });
    assert_eq!(
        res.exit_code, 0,
        "exact_static_web::build failed: {:?}\n--- source ---\n{src}",
        res.findings
    );
    let html = std::fs::read_to_string(out.join("index.html")).unwrap();
    let script = extract_inline_script(&html).unwrap_or_default();
    (html, script)
}

fn extract_inline_script(html: &str) -> Option<String> {
    let start = html.rfind("<script>")? + "<script>".len();
    let end = html[start..].find("</script>")?;
    Some(html[start..start + end].to_owned())
}

/// Minimal browser DOM + `localStorage` + `fetch` stub for executing generated Web IIFEs in `bun`.
const DOM_PRELUDE: &str = r#"
class FakeElem {
  constructor(tag) {
    this.localName = String(tag).toLowerCase();
    this.tagName = this.localName.toUpperCase();
    this.children = [];
    this.attrs = {};
    this.dataset = {};
    this.style = { setProperty(k,v){ this[k]=v; }, removeProperty(k){ delete this[k]; } };
    this._listeners = {};
    this._str = '';
    this.parentElement = null;
    this.onclick = null;
    this.hidden = false;
    this.inert = false;
    this.isConnected = true;
  }
  get firstElementChild() { return this.children[0] || null; }
  get nextElementSibling() {
    if (!this.parentElement) return null;
    const i = this.parentElement.children.indexOf(this);
    return i >= 0 ? (this.parentElement.children[i + 1] || null) : null;
  }
  get textContent() { return this.children.length ? this.children.map(c => c.textContent).join('') : this._str; }
  set textContent(v) { this.children = []; this._str = String(v); }
  setAttribute(k, v) {
    this.attrs[k] = String(v);
    if (k.startsWith('data-')) {
      const dk = k.slice(5).replace(/-([a-z])/g, (_, c) => c.toUpperCase());
      this.dataset[dk] = String(v);
    }
  }
  getAttribute(k) { return Object.hasOwn(this.attrs, k) ? this.attrs[k] : null; }
  removeAttribute(k) { delete this.attrs[k]; }
  hasAttribute(k) { return Object.hasOwn(this.attrs, k); }
  appendChild(c) {
    if (c.parentElement) c.remove();
    c.parentElement = this;
    this.children.push(c);
    return c;
  }
  insertBefore(c, ref) {
    if (c.parentElement) c.remove();
    c.parentElement = this;
    if (!ref) { this.children.push(c); return c; }
    const i = this.children.indexOf(ref);
    if (i < 0) this.children.push(c); else this.children.splice(i, 0, c);
    return c;
  }
  remove() {
    if (!this.parentElement) return;
    const i = this.parentElement.children.indexOf(this);
    if (i >= 0) this.parentElement.children.splice(i, 1);
    this.parentElement = null;
  }
  contains(n) {
    let cur = n;
    while (cur) { if (cur === this) return true; cur = cur.parentElement; }
    return false;
  }
  addEventListener(type, fn) { (this._listeners[type] ||= []).push(fn); }
  removeEventListener(type, fn) {
    const a = this._listeners[type];
    if (a) { const i = a.indexOf(fn); if (i >= 0) a.splice(i, 1); }
  }
  dispatchClick() {
    const ev = { type: 'click', target: this, currentTarget: this, preventDefault(){}, stopPropagation(){} };
    if (typeof this.onclick === 'function') this.onclick(ev);
    for (const fn of (this._listeners.click || [])) fn(ev);
  }
  findByTestId(id) {
    if (this.attrs['data-testid'] === id || this.dataset.testid === id) return this;
    for (const c of this.children) { const r = c.findByTestId(id); if (r) return r; }
    return null;
  }
  matches() { return false; }
  focus() {}
}
const $storage = new Map();
globalThis.localStorage = {
  getItem(k) { return $storage.has(k) ? $storage.get(k) : null; },
  setItem(k, v) { $storage.set(k, String(v)); },
  removeItem(k) { $storage.delete(k); },
};
globalThis.addEventListener = () => {};
globalThis.removeEventListener = () => {};
globalThis.matchMedia = () => ({ matches: false, addEventListener(){}, removeEventListener(){} });
globalThis.fetch = () => new Promise(() => {}); // manual delivery via r.exact.deliver
globalThis.requestAnimationFrame = fn => fn(0);
function mountScript(scriptCode) {
  const root = new FakeElem('div');
  const scriptEl = new FakeElem('script');
  root.appendChild(scriptEl);
  globalThis.document = {
    currentScript: scriptEl,
    body: root,
    head: new FakeElem('head'),
    documentElement: new FakeElem('html'),
    createElement: tag => new FakeElem(tag),
    createElementNS: (_ns, tag) => new FakeElem(tag),
    getElementById: () => null,
    querySelector: () => null,
    addEventListener: () => {},
  };
  new Function(scriptCode)();
  return root;
}
function textOf(root, tid) {
  const n = root.findByTestId(tid);
  if (!n) throw Error('missing testId ' + tid);
  return n.textContent;
}
function click(root, tid) {
  const n = root.findByTestId(tid);
  if (!n) throw Error('missing button ' + tid);
  n.dispatchClick();
}
"#;

#[test]
fn llp1229_005_s1_i53_ucmp_json_int_and_hello_p9() {
    // 1. Verify `apps/hello` Web P9 budgets: `<= 286 B raw`, `0 JS`, zero unused helpers!
    let hello_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/hello");
    let tmp = tempfile::tempdir().unwrap();
    let out = tmp.path().join("hello-site");
    let res = exact_static_web::build(&exact_static_web::Build {
        app: hello_dir,
        out: out.clone(),
        development: false,
        fragment: None,
    });
    assert_eq!(res.exit_code, 0, "hello build failed: {:?}", res.findings);
    let hello_html = std::fs::read_to_string(out.join("index.html")).unwrap();
    assert!(
        hello_html.len() <= 286,
        "apps/hello raw HTML exceeded 286 B budget: {} B\n{hello_html}",
        hello_html.len()
    );
    assert!(!hello_html.contains("<script"), "apps/hello must emit 0 JS");
    assert!(!hello_html.contains("$i53"), "apps/hello must emit 0 $i53");
    assert!(
        !hello_html.contains("$ucmp"),
        "apps/hello must emit 0 $ucmp"
    );
    assert!(
        !hello_html.contains("$jsonInt"),
        "apps/hello must emit 0 $jsonInt"
    );

    // 2. Verify checked `$i53*`, `roundToInt(0.49999999999999994) == 0`, `StringScalarCompare`
    //    (`U+E000 < U+10000` vs UTF-16), and pre-`JSON.parse` `$jsonInt` beside sibling floats!
    let src = concat!(
        "\ntype Pair = {\n",
        "  n: int,\n",
        "  f: float,\n",
        "}\n\n",
        "source getPair() -> Pair:\n",
        "  url \"https://example.test/pair\"\n\n",
        "component NumericAndString:\n",
        "  state a: int = 9007199254740991\n",
        "  state b: int = 1\n",
        "  state out: int = 0\n",
        "  state rounded: int = roundToInt(0.49999999999999994)\n",
        "  state scalarLt: bool = \"\u{e000}\" < \"\u{10000}\"\n",
        "  load pair = getPair() else empty()\n\n",
        "  def overflow():\n",
        "    out = a + b\n\n",
        "  def divZero():\n",
        "    out = 5 / 0\n\n",
        "  view:\n",
        "    view:\n",
        "      text(\"{rounded}\", testId=\"rounded\")\n",
        "      text(scalarLt ? \"LT\" : \"GE\", testId=\"ucmp\")\n",
        "      text(\"{out}\", testId=\"out\")\n",
        "      text(pair.fresh ? \"{pair.n}\" : (pair.failed ? \"ERR\" : \"WAIT\"), testId=\"pair\")\n",
        "      button(testId=\"ovf\", press=overflow):\n",
        "        text \"ovf\"\n",
        "      button(testId=\"divz\", press=divZero):\n",
        "        text \"divz\"\n",
    );
    let (_html, script) = build_slate_web(src, true);
    assert!(script.contains("$i53Add"), "must emit checked $i53Add");
    assert!(script.contains("$ucmp"), "must emit Unicode scalar $ucmp");
    assert!(
        script.contains("$jsonInt"),
        "must emit pre-JSON.parse $jsonInt"
    );

    let js_test = format!(
        r#"{DOM_PRELUDE}
const root = mountScript({script_json});
const assertEq = (a, b, msg) => {{ if (a !== b) throw Error(msg + ': got ' + JSON.stringify(a) + ', expected ' + JSON.stringify(b)); }};
assertEq(textOf(root, 'rounded'), '0', 'roundToInt(0.49999999999999994) must be 0, not 1');
assertEq(textOf(root, 'ucmp'), 'LT', 'U+E000 must sort < U+10000 in Unicode scalar order');

// Checked i53 overflow & div-by-zero roll back cleanly!
click(root, 'ovf');
assertEq(root.exact.verdict, 'CommitRefused', 'i53 overflow must refuse');
assertEq(textOf(root, 'out'), '0', 'out unchanged on overflow');
click(root, 'divz');
assertEq(root.exact.verdict, 'CommitRefused', 'i53 div by zero must refuse');

// Pre-JSON.parse $jsonInt validation: accept 1.0 and 1e1 alongside float; reject 1.0000000000000001, 1.5, 1e21, 9007199254740993!
const checkBody = (body, expectOk) => {{
  const r2 = mountScript({script_json});
  const cap = r2.exact.capabilities[0];
  r2.exact.deliver(cap, {{ status: 200, body }});
  const got = textOf(r2, 'pair');
  if (expectOk) {{
    if (got === 'ERR' || got === 'WAIT') throw Error('expected ok decode for ' + body + ', got ' + got);
  }} else {{
    assertEq(got, 'ERR', 'expected $jsonInt refusal for ' + body);
  }}
}};
checkBody('{{"n":1.0,"f":1.5}}', true);
checkBody('{{"n":1e1,"f":1.5}}', true);
checkBody('{{"n":1.0000000000000001,"f":1.5}}', false);
checkBody('{{"n":1.5,"f":1.5}}', false);
checkBody('{{"n":1e21,"f":1.5}}', false);
checkBody('{{"n":9007199254740993,"f":1.5}}', false);
console.log('S1_WEB_OK');
"#,
        script_json = serde_json::to_string(&script).unwrap(),
    );
    assert_eq!(run_bun(&js_test), "S1_WEB_OK");
}

#[test]
fn llp1229_005_s2_web_load_six_phases_else_keep_and_rekey() {
    let src = r#"
source getItem(k: string) -> string:
  url "https://example.test/item/{k}"

component WebLoadPhases:
  state open: bool = false
  state key: string = "a"

  load plain = getItem(key) when open else "fallback"
  load kept = getItem(key) when open keep

  derive pPhase = plain.idle ? "idle" : plain.pending ? "pending" : plain.refreshing ? "refreshing" : plain.fresh ? "fresh" : plain.failed ? "failed" : plain.stale ? "stale" : "none"
  derive kPhase = kept.idle ? "idle" : kept.pending ? "pending" : kept.refreshing ? "refreshing" : kept.fresh ? "fresh" : kept.failed ? "failed" : kept.stale ? "stale" : "none"
  derive pMatch = match plain:
    idle: "M:idle"
    pending: "M:pending"
    ok v: "M:ok:" + v
    failed e: "M:failed"

  def toggleOpen():
    open = !open

  def setKeyA():
    key = "a"

  def setKeyB():
    key = "b"

  def reloadPlain():
    reload plain

  view:
    view:
      text(pPhase, testId="p-phase")
      text(plain, testId="p-val")
      text(plain.current ?? "NULL", testId="p-cur")
      text(pMatch, testId="p-match")
      text(kPhase, testId="k-phase")
      text(kept.current ?? "NULL", testId="k-cur")
      button(testId="toggle", press=toggleOpen):
        text "toggle"
      button(testId="key-a", press=setKeyA):
        text "a"
      button(testId="key-b", press=setKeyB):
        text "b"
      button(testId="reload", press=reloadPlain):
        text "reload"
"#;
    let (_html, script) = build_slate_web(src, true);
    let js_test = format!(
        r#"{DOM_PRELUDE}
const root = mountScript({script_json});
const assertEq = (a, b, msg) => {{ if (a !== b) throw Error(msg + ': got ' + JSON.stringify(a) + ', expected ' + JSON.stringify(b)); }};
const nextWork = (from) => root.exact.work.slice(from).map((w, i) => ({{ ...w, cap: root.exact.capabilities[from + i] }}));

// 1. Initial gated idle with else fallback
assertEq(textOf(root, 'p-phase'), 'idle', 'init p-phase');
assertEq(textOf(root, 'p-val'), 'fallback', 'init p-val');
assertEq(textOf(root, 'p-cur'), 'NULL', 'init p-cur');
assertEq(textOf(root, 'p-match'), 'M:idle', 'init p-match');
assertEq(root.exact.work.length, 0, 'no initial work');

// 2. Open gate -> pending (NOT refreshing even with else!)
let cursor = root.exact.work.length;
click(root, 'toggle');
assertEq(textOf(root, 'p-phase'), 'pending', 'open p-phase');
assertEq(textOf(root, 'p-cur'), 'NULL', 'open p-cur');
assertEq(textOf(root, 'p-val'), 'fallback', 'open p-val');
assertEq(textOf(root, 'p-match'), 'M:pending', 'open p-match');
let batch = nextWork(cursor); cursor = root.exact.work.length;
assertEq(batch.length, 2, 'two loads started');
const plainCap1 = batch[0].cap, keptCap1 = batch[1].cap;

// 3. Initial failure -> failed (NOT stale)
root.exact.deliver(plainCap1, {{ kind: 'Network', message: 'offline' }});
assertEq(textOf(root, 'p-phase'), 'failed', 'init fail phase');
assertEq(textOf(root, 'p-cur'), 'NULL', 'init fail cur');
assertEq(textOf(root, 'p-match'), 'M:failed', 'init fail match');

// 4. Reload + Ok -> fresh
click(root, 'reload');
assertEq(textOf(root, 'p-phase'), 'pending', 'retry pending');
batch = nextWork(cursor); cursor = root.exact.work.length;
root.exact.deliver(batch[0].cap, {{ status: 200, body: '"A1"' }});
root.exact.deliver(keptCap1, {{ status: 200, body: '"KA1"' }});
assertEq(textOf(root, 'p-phase'), 'fresh', 'fresh phase');
assertEq(textOf(root, 'p-val'), 'A1', 'fresh val');
assertEq(textOf(root, 'p-cur'), 'A1', 'fresh cur');
assertEq(textOf(root, 'p-match'), 'M:ok:A1', 'fresh match');

// 5. Refresh while fresh -> refreshing (ok v: fallback matches!)
click(root, 'reload');
assertEq(textOf(root, 'p-phase'), 'refreshing', 'refreshing phase');
assertEq(textOf(root, 'p-cur'), 'A1', 'refreshing cur');
assertEq(textOf(root, 'p-match'), 'M:ok:A1', 'refreshing ok match');
batch = nextWork(cursor); cursor = root.exact.work.length;

// 6. Refresh failure -> stale (ok v: fallback matches!)
root.exact.deliver(batch[0].cap, {{ kind: 'Timeout', message: 'slow' }});
assertEq(textOf(root, 'p-phase'), 'stale', 'stale phase');
assertEq(textOf(root, 'p-cur'), 'A1', 'stale cur');
assertEq(textOf(root, 'p-match'), 'M:ok:A1', 'stale ok match');

// 7. Gate-off: BOTH plain and kept enter idle with current == null; late pre-close reply dropped!
click(root, 'reload');
batch = nextWork(cursor); cursor = root.exact.work.length;
const preCloseCap = batch[0].cap;
click(root, 'toggle');
assertEq(textOf(root, 'p-phase'), 'idle', 'closed p-phase');
assertEq(textOf(root, 'p-cur'), 'NULL', 'closed p-cur');
assertEq(textOf(root, 'k-phase'), 'idle', 'closed k-phase');
assertEq(textOf(root, 'k-cur'), 'NULL', 'closed k-cur');
assertEq(root.exact.deliver(preCloseCap, {{ status: 200, body: '"STALE"' }}), 'Cancelled', 'pre-close reply dropped');

// 8. Same-key reopen ("a"): plain enters pending, kept restores KA1 and enters refreshing!
click(root, 'toggle');
assertEq(textOf(root, 'p-phase'), 'pending', 'reopen p-phase');
assertEq(textOf(root, 'p-cur'), 'NULL', 'reopen p-cur');
assertEq(textOf(root, 'k-phase'), 'refreshing', 'kept same-key reopen refreshing');
assertEq(textOf(root, 'k-cur'), 'KA1', 'kept same-key reopen cur');
batch = nextWork(cursor); cursor = root.exact.work.length;
const firstACap = batch[0].cap;

// 9. Gate-off -> key "b" -> reopen: kept clears cache and enters pending!
click(root, 'toggle');
click(root, 'key-b');
click(root, 'toggle');
assertEq(textOf(root, 'k-phase'), 'pending', 'kept diff-key reopen pending');
assertEq(textOf(root, 'k-cur'), 'NULL', 'kept diff-key reopen cur');
batch = nextWork(cursor); cursor = root.exact.work.length;
const bCap = batch[0].cap;

// 10. Rapid A -> B -> A: late first-A and B replies dropped!
click(root, 'key-a');
batch = nextWork(cursor); cursor = root.exact.work.length;
const a2Cap = batch[0].cap;
assertEq(root.exact.deliver(firstACap, {{ status: 200, body: '"OLD_A"' }}), 'Cancelled', 'first-A cancelled');
assertEq(root.exact.deliver(bCap, {{ status: 200, body: '"OLD_B"' }}), 'Cancelled', 'B cancelled');
assertEq(textOf(root, 'p-cur'), 'NULL', 'stale replies did not land');
root.exact.deliver(a2Cap, {{ status: 200, body: '"NEW_A"' }});
assertEq(textOf(root, 'p-phase'), 'fresh', 'new A fresh');
assertEq(textOf(root, 'p-cur'), 'NEW_A', 'new A value');
console.log('S2_WEB_LOAD_OK');
"#,
        script_json = serde_json::to_string(&script).unwrap(),
    );
    assert_eq!(run_bun(&js_test), "S2_WEB_LOAD_OK");
}

#[test]
fn llp1229_005_s2_web_send_policies_settlement_l1_rollback_and_session_isolation() {
    let src = r#"
source fetchItems(filter: string) -> string:
  url "https://example.test/items/{filter}"

source putDoc(id: string, body: string) -> string:
  url "https://example.test/doc/{id}"
  method "POST"
  body json

source syncSeq(seq: int) -> string:
  url "https://example.test/sync/{seq}"
  method "POST"

source parOp(n: int) -> string:
  url "https://example.test/par/{n}"
  method "POST"

source actOp(mode: string) -> string:
  url "https://example.test/act/{mode}"
  method "POST"

component WebSendSuite:
  persist savedTag key="custom_tag": string = "init"
  state filter: string = "confirmed"
  state note: string = "clean"
  state errSeen: string = ""
  state lastSeq: int = 0
  state parRuns: int = 0
  state mountCount: int = 0
  state badMount: int = 0
  state guardFlag: bool = true

  load items = fetchItems(filter) else ""
  send save(id: string, body: string) = putDoc(id, body) queue(cap=1, key=id)
  send sync(seq: int) = syncSeq(seq) latest
  send par(n: int) = parOp(n) parallel(cap=4)
  send act(mode: string) = actOp(mode) queue(cap=2) refreshes items

  on mount:
    mountCount = mountCount + 1

  on mount:
    badMount = 77
    let z = 1 / 0
    badMount = 88

  on sync.ok(res, sent):
    lastSeq = sent.seq

  on par.ok(res, sent):
    parRuns = parRuns + 1
    if sent.n == 2:
      let z = 1 / 0
      parRuns = 99

  on act.ok(res, sent):
    filter = "dirty-l1"
    note = "l1-wrote"
    if sent.mode == "fault":
      let z = 1 / 0
      note = "unreachable"
    if sent.mode == "abort":
      abort

  on act.err(e, sent):
    errSeen = e.code
    if sent.mode == "err-fault":
      note = "err-l1-wrote"
      let z = 1 / 0
      note = "unreachable"

  def sendK1():
    start save("k1", "v1")
  def sendK2():
    start save("k2", "v2")
  def sendK2u():
    start save("k2", "v2-updated")
  def sendK3():
    if guardFlag:
      start save("k3", "v3")
  def sync1():
    start sync(1)
  def sync2():
    start sync(2)
  def sync3():
    start sync(3)
  def par1():
    start par(1)
  def par2():
    start par(2)
  def actFault():
    start act("fault")
  def actAbort():
    start act("abort")
  def actErrOk():
    start act("err-ok")
  def actErrFault():
    start act("err-fault")
  def setTag():
    savedTag = "persisted-v2"

  view:
    view:
      text("{mountCount}/{badMount}", testId="mount")
      text(savedTag, testId="tag")
      text(note, testId="note")
      text(filter, testId="filter")
      text(errSeen, testId="err-seen")
      text("{lastSeq}", testId="seq")
      text("{parRuns}", testId="par-runs")
      text(par.faulted ? "Y" : "N", testId="par-faulted")
      text(act.ok ? "Y" : "N", testId="act-ok")
      text(act.faulted ? "Y" : "N", testId="act-faulted")
      text(save.pending("k1") ? "Y" : "N", testId="k1-pend")
      text(save.pending("k2") ? "Y" : "N", testId="k2-pend")
      text(save.ok("k1") ? "Y" : "N", testId="k1-ok")
      text(save.at_capacity("k2") ? "Y" : "N", testId="k2-cap")
      text(save.at_capacity("k3") ? "Y" : "N", testId="k3-cap")
      button(testId="k1", press=sendK1):
        text "k1"
      button(testId="k2", press=sendK2):
        text "k2"
      button(testId="k2u", press=sendK2u):
        text "k2u"
      button(testId="k3", press=sendK3):
        text "k3"
      button(testId="sync1", press=sync1):
        text "1"
      button(testId="sync2", press=sync2):
        text "2"
      button(testId="sync3", press=sync3):
        text "3"
      button(testId="par1", press=par1):
        text "p1"
      button(testId="par2", press=par2):
        text "p2"
      button(testId="act-fault", press=actFault):
        text "af"
      button(testId="act-abort", press=actAbort):
        text "aa"
      button(testId="act-err-ok", press=actErrOk):
        text "aeo"
      button(testId="act-err-fault", press=actErrFault):
        text "aef"
      button(testId="set-tag", press=setTag):
        text "tag"
"#;
    let (_html, script) = build_slate_web(src, true);
    let js_test = format!(
        r#"{DOM_PRELUDE}
const assertEq = (a, b, msg) => {{ if (a !== b) throw Error(msg + ': got ' + JSON.stringify(a) + ', expected ' + JSON.stringify(b)); }};
const nextWork = (root, from) => root.exact.work.slice(from).map((w, i) => ({{ ...w, cap: root.exact.capabilities[from + i] }}));

// Pre-seed localStorage under `exact.state.custom_tag` to verify `persist key=` restore!
localStorage.setItem('exact.state.custom_tag', JSON.stringify('restored-tag'));
const r1 = mountScript({script_json});
const r2 = mountScript({script_json}); // 2nd simultaneous isolated session (P12)!

// 1. Mount hooks ran once, faulting 2nd rolled back only its own write; persist key restored!
assertEq(textOf(r1, 'mount'), '1/0', 'mount hooks');
assertEq(textOf(r1, 'tag'), 'restored-tag', 'persist key restore');
click(r1, 'set-tag');
assertEq(textOf(r1, 'tag'), 'persisted-v2', 'persist key updated');
assertEq(localStorage.getItem('exact.state.custom_tag'), '"persisted-v2"', 'persist key saved');
assertEq(textOf(r2, 'tag'), 'restored-tag', 'P12 session isolation');
assertEq(textOf(r1, 'mount'), '1/0', 'mount hook must NOT replay on click');

// Settle initial `items` load on r1
let cur = r1.exact.work.length;
r1.exact.deliver(r1.exact.capabilities[0], {{ status: 200, body: '"INIT"' }});

// 2. Keyed queue(cap=1, key=id) replacement at cap + unguarded overflow TurnAborted!
click(r1, 'k1');
let w = nextWork(r1, cur); cur = r1.exact.work.length;
assertEq(w.length, 1, 'k1 sent');
assertEq(textOf(r1, 'k1-pend'), 'Y', 'k1 pending');
assertEq(textOf(r2, 'k1-pend'), 'N', 'r2 isolated from r1 send');

click(r1, 'k2');
assertEq(r1.exact.work.length, cur, 'k2 waiting');
assertEq(textOf(r1, 'k2-pend'), 'Y', 'k2 pending');
assertEq(textOf(r1, 'k2-cap'), 'N', 'k2 replaceable at cap');
assertEq(textOf(r1, 'k3-cap'), 'Y', 'k3 at cap');
click(r1, 'k2u'); // replaces k2 in place!
assertEq(r1.exact.verdict, 'Accepted', 'k2 replacement admitted');
click(r1, 'k3'); // unguarded overflow -> TurnAborted!
assertEq(r1.exact.verdict, 'CommitRefused', 'k3 refused');

r1.exact.deliver(w[0].cap, {{ status: 200, body: '"OK1"' }});
let w2 = nextWork(r1, cur); cur = r1.exact.work.length;
assertEq(w2.length, 1, 'replaced k2 promoted same-turn');
if (!String(w2[0].body).includes('v2-updated')) throw Error('expected v2-updated in ' + w2[0].body);
assertEq(textOf(r1, 'k1-ok'), 'Y', 'k1 ok while k2 pending');
assertEq(textOf(r1, 'k2-pend'), 'Y', 'k2 pending after promotion');
r1.exact.deliver(w2[0].cap, {{ status: 200, body: '"OK2"' }});

// 3. `latest` A/B/C exact `sent.seq` (1 then 3, never 2!)
click(r1, 'sync1');
let ws1 = nextWork(r1, cur); cur = r1.exact.work.length;
click(r1, 'sync2');
click(r1, 'sync3');
assertEq(r1.exact.work.length, cur, 'sync2/3 coalesced');
r1.exact.deliver(ws1[0].cap, {{ status: 200, body: '"S1"' }});
assertEq(textOf(r1, 'seq'), '1', 'sync1 sent.seq == 1');
let ws3 = nextWork(r1, cur); cur = r1.exact.work.length;
assertEq(ws3.length, 1, 'sync3 promoted');
if (!ws3[0].url.endsWith('/sync/3')) throw Error('expected /sync/3, got ' + ws3[0].url);
r1.exact.deliver(ws3[0].cap, {{ status: 200, body: '"S3"' }});
assertEq(textOf(r1, 'seq'), '3', 'sync3 sent.seq == 3');

// 4. `parallel` out-of-order: B faults L1 -> late A exits Step 1 leaving B's faulted == true!
click(r1, 'par1');
let wp1 = nextWork(r1, cur); cur = r1.exact.work.length;
click(r1, 'par2');
let wp2 = nextWork(r1, cur); cur = r1.exact.work.length;
r1.exact.deliver(wp2[0].cap, {{ status: 200, body: '"PB"' }});
assertEq(textOf(r1, 'par-faulted'), 'Y', 'B faulted');
assertEq(textOf(r1, 'par-runs'), '0', 'B L1 rolled back');
r1.exact.deliver(wp1[0].cap, {{ status: 200, body: '"PA"' }});
assertEq(textOf(r1, 'par-faulted'), 'Y', 'late A kept B faulted == true!');
assertEq(textOf(r1, 'par-runs'), '0', 'late A ran zero L1 handlers!');

// 5. Faulting `on act.ok`: L1 rolls back, act.ok == Y, act.faulted == Y, L2 refreshes `/items/confirmed`!
click(r1, 'act-fault');
let waf = nextWork(r1, cur); cur = r1.exact.work.length;
r1.exact.deliver(waf[0].cap, {{ status: 200, body: '"AF"' }});
assertEq(textOf(r1, 'note'), 'clean', 'L1 note rolled back');
assertEq(textOf(r1, 'filter'), 'confirmed', 'L1 filter rolled back');
assertEq(textOf(r1, 'act-ok'), 'Y', 'L0 ok preserved');
assertEq(textOf(r1, 'act-faulted'), 'Y', 'faulted set');
let l2 = nextWork(r1, cur); cur = r1.exact.work.length;
assertEq(l2.length, 1, 'L2 refresh issued same-turn');
if (!l2[0].url.endsWith('/items/confirmed')) throw Error('L2 must read post-rollback filter, got ' + l2[0].url);
r1.exact.deliver(l2[0].cap, {{ status: 200, body: '"R1"' }});

// 6. `abort` inside `on act.ok`: L1 rolls back, act.faulted == N, L2 refresh runs!
click(r1, 'act-abort');
let waa = nextWork(r1, cur); cur = r1.exact.work.length;
r1.exact.deliver(waa[0].cap, {{ status: 200, body: '"AA"' }});
assertEq(textOf(r1, 'note'), 'clean', 'abort L1 rolled back');
assertEq(textOf(r1, 'act-faulted'), 'N', 'abort leaves faulted == false!');
let l2a = nextWork(r1, cur); cur = r1.exact.work.length;
assertEq(l2a.length, 1, 'L2 refresh after abort');
r1.exact.deliver(l2a[0].cap, {{ status: 200, body: '"R2"' }});

// 7. `on act.err` runs on Web (apps/shop fix!) AND faulting `on act.err` promotes waiting with ZERO refresh!
click(r1, 'act-err-ok');
let wae = nextWork(r1, cur); cur = r1.exact.work.length;
r1.exact.deliver(wae[0].cap, {{ kind: 'Network', message: 'boom' }});
assertEq(textOf(r1, 'err-seen'), 'offline', 'on act.err ran on Web!');
assertEq(r1.exact.work.length, cur, 'on act.err issued ZERO refreshes');

click(r1, 'act-err-fault');
let waef = nextWork(r1, cur); cur = r1.exact.work.length;
click(r1, 'act-err-ok'); // queued behind err-fault
r1.exact.deliver(waef[0].cap, {{ kind: 'Timeout', message: 'boom2' }});
assertEq(textOf(r1, 'note'), 'clean', 'faulting on act.err rolled back L1');
assertEq(textOf(r1, 'act-faulted'), 'Y', 'faulting on act.err set faulted');
let prom = nextWork(r1, cur); cur = r1.exact.work.length;
assertEq(prom.length, 1, 'only waiting send promoted, zero refreshes');
if (!prom[0].url.endsWith('/act/err-ok')) throw Error('expected promoted /act/err-ok, got ' + prom[0].url);
console.log('S2_WEB_SEND_OK');
"#,
        script_json = serde_json::to_string(&script).unwrap(),
    );
    assert_eq!(run_bun(&js_test), "S2_WEB_SEND_OK");
}

#[test]
fn llp1229_005_s4_web_with_style_and_light_dark() {
    let src = r#"
component StyledWeb:
  state active: bool = true

  def toggle():
    active = !active

  view:
    view:
      with style(color=#f00):
        view(color=#00f):
          text("x", testId="grandchild")
        text("y", testId="direct", color=(#2e7d52))
        text("z", testId="themed", color=light-dark(#bad, #fff))
"#;
    let (html, _script) = build_slate_web(src, false);
    // `light-dark(#bad, #fff)` lowers directly to canonical CSS `light-dark(#bbaaddff, #ffffffff)`!
    assert!(
        html.contains("light-dark(#bbaaddff, #ffffffff)")
            || html.contains("light-dark(#bad, #fff)"),
        "expected CSS light-dark(...) in HTML:\n{html}"
    );
    // Inner view has `#0000ffff` (`#00f`), grandchild does NOT get clobbered with `#f00`!
    assert!(
        html.contains("#0000ffff") || html.contains("#00f"),
        "expected inner view #00f in HTML:\n{html}"
    );
    assert!(
        !html.contains("#f00") && !html.contains("#ff0000"),
        "outer with style(color=#f00) must NOT clobber inner view (#00f) or explicit-color siblings:\n{html}"
    );
}
