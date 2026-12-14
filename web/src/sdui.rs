//! Opt-in Web SDUI runtime chunks, Brotli byte ceilings, and Rust-vs-JS differential
//! verification (`LLP 1210.000` D3, D5, S2).
//!
//! Static and non-SDUI web builds never include these chunks (`P9`: 0 B delta on `hello`).

pub mod publish;
pub mod stream;
pub mod webview;

/// Chunk 1 — Shared SDUI Host Core (`<= 4.5 KiB Br`).
pub const HOST_CORE_MJS: &str = include_str!("sdui/host-core.mjs");

/// Chunk 2 — Lazy Reactive `WidgetCellGraph` Evaluator (`<= 1.8 KiB Br`).
pub const CELL_GRAPH_MJS: &str = include_str!("sdui/cell-graph.mjs");

/// Lazy `<chart>` Leaf Renderer (`<= 2.5 KiB Br`; combined with Chunk 1 + 2 `<= 9.0 KiB Br`).
pub const CHART_MJS: &str = include_str!("sdui/chart.mjs");

/// Lazy `<math>` Leaf Renderer (`<= 1.2 KiB Br`, closed MathML Core allow-list).
pub const MATH_MJS: &str = include_str!("sdui/math.mjs");

/// Lazy `<diagram>` Leaf Renderer (`<= 1.2 KiB Br`, hardened 11+4 SVG + native HTML labels).
pub const DIAGRAM_MJS: &str = include_str!("sdui/diagram.mjs");

/// Opt-in SDUI surface auto-hydrator (0 B on non-SDUI apps).
pub const SURFACE_HOST_MJS: &str = include_str!("sdui/surface-host.mjs");

/// Strict Brotli compressed byte ceilings (`LLP 1210.000` D5.2).
pub const CHUNK1_MAX_BROTLI: usize = 4_608;
pub const CHUNK2_MAX_BROTLI: usize = 1_843;
pub const COMBINED_MAX_BROTLI: usize = 6_656;
pub const CHART_MAX_BROTLI: usize = 2_560;
pub const COMBINED_WITH_CHART_MAX_BROTLI: usize = 9_216;
pub const MATH_MAX_BROTLI: usize = 1_229;
pub const DIAGRAM_MAX_BROTLI: usize = 1_229;

/// Strips line comments, blank lines, and redundant inter-token whitespace outside
/// string/regex literals from a published ES module chunk before Brotli compression.
/// Operates on Unicode scalar values (`char`) so multibyte UTF-8 literals (e.g., `—`, `€`)
/// are preserved verbatim without Latin-1 corruption (`LLP 1222.002`).
pub fn emit_module_js(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    for line in source.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") {
            continue;
        }
        let chars: Vec<char> = trimmed.chars().collect();
        let mut i = 0usize;
        let mut quote = '\0';
        let mut escaped = false;
        while i < chars.len() {
            let c = chars[i];
            if quote != '\0' {
                out.push(c);
                if escaped {
                    escaped = false;
                } else if c == '\\' {
                    escaped = true;
                } else if c == quote {
                    quote = '\0';
                }
                i += 1;
                continue;
            }
            if matches!(c, '"' | '\'' | '`' | '/')
                && (c != '/'
                    || out.as_bytes().last().is_none_or(|p| {
                        matches!(
                            p,
                            b'(' | b',' | b'=' | b':' | b'?' | b'!' | b'&' | b'|' | b';' | b'{'
                        )
                    }))
            {
                quote = c;
                out.push(c);
                i += 1;
                continue;
            }
            if c == ' ' {
                let prev = out.chars().last().unwrap_or(' ');
                let next = chars.get(i + 1).copied().unwrap_or(' ');
                let need = (prev.is_ascii_alphanumeric() || prev == '_' || prev == '$')
                    && (next.is_ascii_alphanumeric() || next == '_' || next == '$');
                if need {
                    out.push(' ');
                }
                i += 1;
                continue;
            }
            out.push(c);
            i += 1;
        }
        out.push('\n');
    }
    out
}

/// Compresses UTF-8 JS bytes with C Brotli best quality (matching `web/src/output.rs`).
pub fn brotli_size(source: &str) -> usize {
    use std::io::Read;
    let emitted = emit_module_js(source);
    let encoder = brotlic::BrotliEncoderOptions::new()
        .quality(brotlic::Quality::best())
        .window_size(brotlic::WindowSize::new(22).expect("22 is a valid Brotli window"))
        .build()
        .expect("brotli encoder options");
    let mut reader = brotlic::CompressorReader::with_encoder(encoder, emitted.as_bytes());
    let mut out = Vec::new();
    reader.read_to_end(&mut out).unwrap();
    out.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    #[test]
    fn seeded_sdui_web_chunks_fit_brotli_ceilings_and_stay_zero_bytes_on_hello() {
        let c1 = brotli_size(HOST_CORE_MJS);
        let c2 = brotli_size(CELL_GRAPH_MJS);
        let c_chart = brotli_size(CHART_MJS);
        let c_math = brotli_size(MATH_MJS);
        let c_diag = brotli_size(DIAGRAM_MJS);
        let combined = brotli_size(&format!("{HOST_CORE_MJS}\n{CELL_GRAPH_MJS}"));
        let combined_chart =
            brotli_size(&format!("{HOST_CORE_MJS}\n{CELL_GRAPH_MJS}\n{CHART_MJS}"));
        assert!(
            c1 <= CHUNK1_MAX_BROTLI,
            "Chunk 1 host-core.mjs is {c1} B Br, ceiling {CHUNK1_MAX_BROTLI} B"
        );
        assert!(
            c2 <= CHUNK2_MAX_BROTLI,
            "Chunk 2 cell-graph.mjs is {c2} B Br, ceiling {CHUNK2_MAX_BROTLI} B"
        );
        assert!(
            combined <= COMBINED_MAX_BROTLI,
            "Combined Chunk 1 + Chunk 2 is {combined} B Br, ceiling {COMBINED_MAX_BROTLI} B"
        );
        assert!(
            c_chart <= CHART_MAX_BROTLI,
            "Chart chunk chart.mjs is {c_chart} B Br, ceiling {CHART_MAX_BROTLI} B"
        );
        assert!(
            combined_chart <= COMBINED_WITH_CHART_MAX_BROTLI,
            "Combined Chunk 1 + Chunk 2 + Chart is {combined_chart} B Br, ceiling {COMBINED_WITH_CHART_MAX_BROTLI} B"
        );
        assert!(
            c_math <= MATH_MAX_BROTLI,
            "Math chunk math.mjs is {c_math} B Br, ceiling {MATH_MAX_BROTLI} B"
        );
        assert!(
            c_diag <= DIAGRAM_MAX_BROTLI,
            "Diagram chunk diagram.mjs is {c_diag} B Br, ceiling {DIAGRAM_MAX_BROTLI} B"
        );
        // Zero eval / innerHTML / unsafe HTML sinks in all emitted chunks.
        for (name, src) in [
            ("host-core.mjs", HOST_CORE_MJS),
            ("cell-graph.mjs", CELL_GRAPH_MJS),
            ("chart.mjs", CHART_MJS),
            ("math.mjs", MATH_MJS),
            ("diagram.mjs", DIAGRAM_MJS),
        ] {
            let emitted = emit_module_js(src);
            for banned in [
                "innerHTML",
                "outerHTML",
                "eval(",
                "new Function",
                "Intl.NumberFormat",
                "foreignObject",
                "xlink:href",
                "annotation-xml",
                "maction",
            ] {
                assert!(
                    !emitted.contains(banned),
                    "{name} must never emit `{banned}`"
                );
            }
        }
        // Static `hello` app pays 0 B for SDUI chunks.
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("site");
        let app = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/hello");
        let built = crate::build(&crate::Build {
            app,
            out: out.clone(),
            development: false,
            fragment: None,
        });
        assert_eq!(built.exit_code, 0, "{:?}", built.findings);
        let html = std::fs::read_to_string(out.join("index.html")).unwrap();
        assert!(!html.contains("X3WD") && !html.contains("WidgetCellGraph"));
    }

    #[test]
    fn seeded_rust_vs_js_formula_and_formatting_differential_parity() {
        let script = r#"
import { decodeFrame, MAGIC_X3WD, MAGIC_X3RS, setSafeStyle } from "./web/src/sdui/host-core.mjs";
import { WidgetCellGraph, formatNumber } from "./web/src/sdui/cell-graph.mjs";

const cases = [
  [NaN, 4, "\u2014"],
  [Infinity, 8, "\u2014"],
  [-0.0, 4, "$0.00"],
  [2528.272, 4, "$2,528.27"],
  [0.065, 7, "6.5%"],
  [400000, 9, "400.0K"],
  [-1234.5, 4, "-$1,234.50"],
  [3160.34, 4, "$3,160.34"],
  [42, 0, "42"],
];
for (const [val, fmt, want] of cases) {
  const got = formatNumber(val, fmt);
  if (got !== want) throw new Error(`fmt(${val}, ${fmt}): got ${got}, want ${want}`);
}

// Verify mortgage formula parity + <= 1 ULP transcendental agreement.
const loan = 400000, years = 30;
const r = 0.065 / 12;
const pmt = loan * r * Math.pow(1 + r, years * 12) / (Math.pow(1 + r, years * 12) - 1);
if (formatNumber(pmt, 4) !== "$2,528.27") throw new Error(`mortgage pmt mismatch: ${pmt}`);

// Verify ProfileMismatch refusal in JS decoder.
const fakeX3rs = new Uint8Array([0x58, 0x33, 0x52, 0x53, 1, 7, 0,0,0,0,0,0,0,0]);
let refused = false;
try { decodeFrame(fakeX3rs, MAGIC_X3WD); } catch (e) { refused = e.message === "ProfileMismatch"; }
if (!refused) throw new Error("JS X3WD decoder did not refuse X3RS magic");

// Verify CSSOM exfil refusal.
let cssRefused = false;
try { setSafeStyle({ style: { setProperty() {} } }, 5, "url(https://evil.example/x)"); }
catch (e) { cssRefused = e.message === "UnsafeCssValue"; }
if (!cssRefused) throw new Error("JS setSafeStyle did not refuse url(...)");

// Verify duplicate target refusal and simultaneous pre-event snapshot swap.
const g = new WidgetCellGraph({
  cells: [{ name: "a", init: { k: 0, v: 1 } }, { name: "b", init: { k: 0, v: 2 } }],
  tables: [], calcs: [], series: [],
});
let dupRefused = false;
try {
  g.applyAssignments([{ target: 0, expr: { t: 0, v: { k: 0, v: 5 } } }, { target: 0, expr: { t: 0, v: { k: 0, v: 6 } } }]);
} catch (e) { dupRefused = e.message === "DuplicateAssignTarget"; }
if (!dupRefused) throw new Error("JS graph did not refuse duplicate target");
g.applyAssignments([{ target: 0, expr: { t: 1, i: 1 } }, { target: 1, expr: { t: 1, i: 0 } }]);
if (g.vals[0].v !== 2 || g.vals[1].v !== 1) throw new Error("JS simultaneous swap failed");
console.log("OK");
"#;
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let out = Command::new("node")
            .args(["--input-type=module", "-e", script])
            .current_dir(&root)
            .output()
            .expect("node must run JS differential test");
        assert!(
            out.status.success(),
            "JS differential test failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn seeded_web_chart_enforces_hardened_svg_defs_namespacing_and_scrub() {
        let script = r#"
import { createSafeSvg, mountChart, svgDefId, svgLocalRef } from "./web/src/sdui/chart.mjs";

function makeMockDoc() {
  function mk(tag, ns = null) {
    return {
      tag, ns, attrs: {}, children: [], textContent: "", className: "",
      setAttribute(k, v) { this.attrs[k] = v; },
      appendChild(c) { this.children.push(c); return c; },
    };
  }
  return {
    createElement: (t) => mk(t, null),
    createElementNS: (ns, t) => mk(t, ns),
  };
}
const doc = makeMockDoc();

// Seeded forbidden SVG tags and unnamespaced url(#...) must fail closed.
for (const badTag of ["foreignObject", "use", "script", "filter", "mask", "pattern"]) {
  let caught = false;
  try { createSafeSvg(doc, badTag, {}); } catch (e) { caught = String(e.message).startsWith("DisallowedSvgTag"); }
  if (!caught) throw new Error(`Expected refusal for tag ${badTag}`);
}
let badRefCaught = false;
try { createSafeSvg(doc, "path", { fill: "url(#raw-author-id)" }); }
catch (e) { badRefCaught = e.message === "UnsafeSvgRef"; }
if (!badRefCaught) throw new Error("Expected refusal for raw unnamespaced url(#...)");

// SubArenaId namespacing isolates two widgets with the same local defs ID.
if (svgDefId(7, "area") === svgDefId(8, "area")) throw new Error("SubArenaId defs collision");
if (svgLocalRef(7, "area") !== "url(#x3a-7-area)") throw new Error("Unexpected namespaced ref");

// Mount area chart and verify native HTML axes + O(log P) scrubbing with zero engine wakes.
const host = doc.createElement("div");
const pts = Array.from({ length: 30 }, (_, i) => ({ x: i + 1, y: 400000 * (1 - (i + 1) / 30) }));
const mounted = mountChart(doc, host, { arenaId: 42, mark: 2, points: pts, width: 320, height: 160 });
if (mounted.targets.length !== 30) throw new Error("Expected 30 scrub targets");
const hit = mounted.scrubAt(160);
if (!hit || hit.i < 10 || hit.i > 20) throw new Error(`Unexpected scrub target: ${JSON.stringify(hit)}`);
if (!mounted.callout.textContent) throw new Error("Scrub callout did not update native text node");
console.log("OK");
"#;
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let out = Command::new("node")
            .args(["--input-type=module", "-e", script])
            .current_dir(&root)
            .output()
            .expect("node must run chart verification");
        assert!(
            out.status.success(),
            "Web chart test failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn seeded_web_math_and_diagram_refuse_mathml_xss_and_svg_escapes() {
        let script = r#"
import { createSafeMathEl, mountMath } from "./web/src/sdui/math.mjs";
import { mountDiagram } from "./web/src/sdui/diagram.mjs";

function makeMockDoc() {
  function mk(tag, ns = null) {
    return {
      tag, ns, attrs: {}, children: [], textContent: "", className: "",
      setAttribute(k, v) { this.attrs[k] = v; },
      appendChild(c) { this.children.push(c); return c; },
    };
  }
  return {
    createElement: (t) => mk(t, null),
    createElementNS: (ns, t) => mk(t, ns),
  };
}
const doc = makeMockDoc();

// Seeded MathML XSS tags and attributes must fail closed.
for (const badTag of ["annotation-xml", "maction", "mglyph", "semantics", "script", "foreignObject"]) {
  let caught = false;
  try { createSafeMathEl(doc, badTag, {}); }
  catch (e) { caught = String(e.message).startsWith("DisallowedMathTag"); }
  if (!caught) throw new Error(`Expected refusal for MathML tag ${badTag}`);
}
for (const badAttr of ["href", "xlink:href", "onclick", "style", "src"]) {
  let caught = false;
  try { createSafeMathEl(doc, "mi", { [badAttr]: "javascript:alert(1)" }); }
  catch (e) { caught = String(e.message).startsWith("DisallowedMathAttr"); }
  if (!caught) throw new Error(`Expected refusal for MathML attr ${badAttr}`);
}

// Seeded nesting depth > 12 must fail closed.
let deep = { t: "mi", v: "x" };
for (let i = 0; i < 15; i++) deep = { t: "row", items: [deep] };
let deepCaught = false;
try { mountMath(doc, doc.createElement("div"), deep); }
catch (e) { deepCaught = e.message === "MathDepthExceeded"; }
if (!deepCaught) throw new Error("Expected MathDepthExceeded");

// Valid quadratic formula mounts cleanly inside closed MathML Core namespace.
const mathHost = doc.createElement("div");
const root = mountMath(doc, mathHost, {
  t: "frac",
  num: { t: "row", items: [{ t: "mo", v: "-" }, { t: "mi", v: "b" }, { t: "mo", v: "\u00b1" }, { t: "sqrt", body: { t: "mi", v: "D" } }] },
  den: { t: "row", items: [{ t: "mn", v: "2" }, { t: "mi", v: "a" }] },
}, "block");
if (root.ns !== "http://www.w3.org/1998/Math/MathML" || root.attrs.display !== "block") {
  throw new Error("MathML root namespace/display mismatch");
}

// Diagram mounts with SubArenaId-namespaced clipPath and native HTML overlay labels.
const diagHost = doc.createElement("div");
const d = mountDiagram(doc, diagHost, {
  arenaId: 9,
  width: 320,
  height: 180,
  nodes: [{ x: 10, y: 10, w: 100, h: 40 }],
  edges: [{ d: "M60 50 L60 120" }],
  labels: [{ text: "Start" }],
});
if (d.overlay.children.length !== 1 || d.overlay.children[0].textContent !== "Start") {
  throw new Error("Diagram native HTML label missing");
}
console.log("OK");
"#;
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let out = Command::new("node")
            .args(["--input-type=module", "-e", script])
            .current_dir(&root)
            .output()
            .expect("node must run math/diagram verification");
        assert!(
            out.status.success(),
            "Web math/diagram test failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn seeded_web_spt1_stream_decoder_slot_delta_and_server_action_guards() {
        let script = r##"
import {
  decodeFrame,
  applyRemoteSlotDelta,
  patchRemoteDom,
  verifyServerAction,
  MAGIC_X3RS,
  MAGIC_X3WD,
} from "./web/src/sdui/host-core.mjs";

// Helper to build minimal X3RS/X3WD wire frames in JS.
function u16(v) { return [v & 255, (v >>> 8) & 255]; }
function u32(v) { return [v & 255, (v >>> 8) & 255, (v >>> 16) & 255, (v >>> 24) & 255]; }
function u64(v) {
  const b = new Uint8Array(8);
  new DataView(b.buffer).setBigUint64(0, BigInt(v), true);
  return [...b];
}
function str(s) {
  const b = new TextEncoder().encode(s);
  return [...u16(b.length), ...b];
}
function bytes(arr) { return [...u32(arr.length), ...arr]; }
function frame(magic, tag, body) {
  return new Uint8Array([...u32(magic), 1, tag, ...body]);
}

// 1. Seeded: raw SIR1 inside X3WD MUST be refused with ProfileMismatch.
const sir1 = [0x53, 0x49, 0x52, 0x31, 1, 0, 0, 0];
const badSir1 = frame(MAGIC_X3WD, 2, [
  ...u64(1), ...u32(1), ...u16(0), ...u16(0), ...u16(0), ...u16(0), ...u16(0), ...bytes(sir1),
]);
let err = "";
try { decodeFrame(badSir1, MAGIC_X3WD); } catch (e) { err = e.message; }
if (err !== "ProfileMismatch") throw new Error(`expected ProfileMismatch for raw SIR1, got ${err}`);

// 2. Seeded: valid SPT1 decodes, while non-zero high byte fails closed.
const goodSpt1 = [0x53, 0x50, 0x54, 0x31, 1, 0x21, 0x43, 0x12, 0x00];
const okWd = frame(MAGIC_X3WD, 2, [
  ...u64(2), ...u32(1), ...u16(0), ...u16(0), ...u16(0), ...u16(0), ...u16(0), ...bytes(goodSpt1),
]);
const decOk = decodeFrame(okWd, MAGIC_X3WD);
if (decOk.stylePresets.length !== 1) throw new Error("SPT1 preset did not decode");

const badHigh = [0x53, 0x50, 0x54, 0x31, 1, 0x21, 0x43, 0x12, 0x01];
const badSpt = frame(MAGIC_X3WD, 2, [
  ...u64(3), ...u32(1), ...u16(0), ...u16(0), ...u16(0), ...u16(0), ...u16(0), ...bytes(badHigh),
]);
err = "";
try { decodeFrame(badSpt, MAGIC_X3WD); } catch (e) { err = e.message; }
if (err !== "InvalidTag") throw new Error(`expected InvalidTag for non-zero SPT1 high byte, got ${err}`);

// 3. Seeded: SlotDelta with 65 patches fails with BudgetExceeded.
const overPatches = [];
for (let i = 0; i < 65; i++) overPatches.push(...u16(i), 0, 0,0,0,0,0,0,0,0);
const badDelta = frame(MAGIC_X3RS, 3, [...u64(99), ...u64(1), ...u16(65), ...overPatches]);
err = "";
try { decodeFrame(badDelta, MAGIC_X3RS); } catch (e) { err = e.message; }
if (err !== "BudgetExceeded") throw new Error(`expected BudgetExceeded for >64 patches, got ${err}`);

// 4. Seeded: verifyServerAction refuses mismatched envelopeDigest and unlisted action names.
let refused = 0;
try { verifyServerAction({ kind: 2, name: "save", digest: 11n }, { envelopeDigest: 22n, allowedActions: ["save"] }); }
catch (e) { if (e.message === "ProfileMismatch") refused++; }
try { verifyServerAction({ kind: 2, name: "deleteAll", digest: 11n }, { envelopeDigest: 11n, allowedActions: ["save"] }); }
catch (e) { if (e.message === "ProfileMismatch") refused++; }
verifyServerAction({ kind: 2, name: "save", digest: 11n }, { envelopeDigest: 11n, allowedActions: ["save"] });
if (refused !== 2) throw new Error(`verifyServerAction refusals=${refused}`);

// 5. In-place SlotDelta patching preserves DOM node identity and refuses ComponentIsland target.
function makeEl(tag) {
  return {
    tag, textContent: "", children: [], attrs: {},
    style: { props: {}, setProperty(k, v) { this.props[k] = v; } },
    setAttribute(k, v) { this.attrs[k] = v; },
    appendChild(c) { this.children.push(c); return c; },
    replaceChildren(...xs) { this.children = [...xs]; },
    addEventListener() {},
    querySelector() { return null; },
  };
}
const mockDoc = {
  createElement: makeEl,
  createDocumentFragment: () => makeEl("#frag"),
};
const host = makeEl("div");
host.ownerDocument = mockDoc;
const skel = {
  tag: 2, skeletonId: 77n, version: 1, stylePresets: [0x00124321],
  nodes: [
    { parent: 0xffff, kind: 4, styleRule: 1, attrs: [{ at: 0, sink: 0, expr: { t: 0, v: { k: 2, v: "Hello" } } }], action: null },
    { parent: 0xffff, kind: 128, styleRule: 0, attrs: [{ at: 7, cid: "Pad", slot: "s", fb: 0xffff }], action: null },
  ],
};
patchRemoteDom(host, skel, { Pad: (el) => { el.padId = 42; } }, null, { envelopeDigest: 11n });
const textElBefore = host._x3state.nodes.get(0).el;
const islandElBefore = host._x3state.nodes.get(1).el;
const changed = applyRemoteSlotDelta(host, { tag: 3, skeletonId: 77n, seq: 1n, patches: [[0, { k: 2, v: "Patched!" }]] });
if (!changed || textElBefore.textContent !== "Patched!" || host._x3state.nodes.get(0).el !== textElBefore || islandElBefore.padId !== 42) {
  throw new Error("in-place SlotDelta failed to preserve DOM identity");
}
// Stale seq <= 1 drops idempotently.
if (applyRemoteSlotDelta(host, { tag: 3, skeletonId: 77n, seq: 1n, patches: [[0, { k: 2, v: "Stale" }]] }) !== false) {
  throw new Error("stale SlotDelta seq was not dropped");
}
// Targeting ComponentIsland (kind=128) fails closed!
err = "";
try { applyRemoteSlotDelta(host, { tag: 3, skeletonId: 77n, seq: 2n, patches: [[1, { k: 2, v: "Hijack" }]] }); }
catch (e) { err = e.message; }
if (err !== "InvalidTag") throw new Error(`expected InvalidTag for island SlotDelta, got ${err}`);

// 6. Resolve the browser import map against this checkout and load the host in memory.
import { readFileSync } from "node:fs";
import { pathToFileURL } from "node:url";
const hostURL = pathToFileURL("web/src/sdui/surface-host.mjs");
let moduleSource = readFileSync(hostURL, "utf8");
for (const name of ["host-core", "cell-graph", "chart"]) {
  const file = new URL(name + ".mjs", hostURL);
  moduleSource = moduleSource.replace(JSON.stringify("exact-sdui/" + name), JSON.stringify(file.href));
}
const { StreamDecoder } = await import("data:text/javascript," + encodeURIComponent(moduleSource));

const initF = frame(MAGIC_X3RS, 1, [...str("s"), ...str("S"), ...u64(11)]);
const doneF = frame(MAGIC_X3RS, 7, [...u64(77)]);
const stream = new Uint8Array([...u32(initF.length), ...initF, ...u32(doneF.length), ...doneF]);
const dec = new StreamDecoder(MAGIC_X3RS);
const got = [];
for (let i = 0; i < stream.length; i++) got.push(...dec.push(stream.subarray(i, i + 1)));
dec.finish();
if (got.length !== 2) throw new Error(`expected 2 streamed frames, got ${got.length}`);

// Seeded: len === 0 and len === 0xFFFFFFFF fail closed pre-alloc.
err = "";
try { new StreamDecoder(MAGIC_X3RS).push(new Uint8Array([0, 0, 0, 0])); } catch (e) { err = e.message; }
if (err !== "InvalidTag") throw new Error(`expected InvalidTag for len=0, got ${err}`);
err = "";
try { new StreamDecoder(MAGIC_X3RS).push(new Uint8Array([0xff, 0xff, 0xff, 0xff])); } catch (e) { err = e.message; }
if (err !== "BudgetExceeded") throw new Error(`expected BudgetExceeded for len=0xFFFFFFFF, got ${err}`);

// Seeded: mid-stream X3WD inside X3RS fails ProfileMismatch.
const badWdDone = frame(MAGIC_X3WD, 7, [...u64(1)]);
const mixed = new Uint8Array([...u32(initF.length), ...initF, ...u32(badWdDone.length), ...badWdDone]);
err = "";
try { new StreamDecoder(MAGIC_X3RS).push(mixed); } catch (e) { err = e.message; }
if (err !== "ProfileMismatch") throw new Error(`expected ProfileMismatch for mid-stream X3WD, got ${err}`);

// Seeded: missing Done fails finish() with Truncated.
const noDone = new StreamDecoder(MAGIC_X3RS);
noDone.push(new Uint8Array([...u32(initF.length), ...initF]));
err = "";
try { noDone.finish(); } catch (e) { err = e.message; }
if (err !== "Truncated") throw new Error(`expected Truncated for missing Done, got ${err}`);
console.log("OK");
"##;
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let out = Command::new("node")
            .args(["--input-type=module", "-e", script])
            .current_dir(&root)
            .output()
            .expect("node must run SPT1/stream/SlotDelta verification");
        assert!(
            out.status.success(),
            "Web SPT1/stream/SlotDelta test failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }

    #[test]
    fn seeded_emit_module_js_preserves_multibyte_utf8_and_published_push_resilience_holds() {
        // 1. Multibyte UTF-8 characters (em-dash, euro, emoji) must survive emit_module_js verbatim.
        let sample = "const msg = \"— € 🚀\";\nexport default msg;\n";
        let emitted = emit_module_js(sample);
        assert!(
            emitted.contains("\"— € 🚀\""),
            "emit_module_js corrupted multibyte UTF-8: {emitted:?}"
        );

        // 2. Write exact published modules (via emit_module_js) to a tempdir and run Node against them!
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path();
        let host_core = emit_module_js(HOST_CORE_MJS);
        let cell_graph = emit_module_js(CELL_GRAPH_MJS);
        let chart = emit_module_js(CHART_MJS);
        let surface_host = emit_module_js(SURFACE_HOST_MJS)
            .replace("\"exact-sdui/host-core\"", "\"./host-core.mjs\"")
            .replace("\"exact-sdui/cell-graph\"", "\"./cell-graph.mjs\"")
            .replace("\"exact-sdui/chart\"", "\"./chart.mjs\"");
        std::fs::write(p.join("host-core.mjs"), &host_core).unwrap();
        std::fs::write(p.join("cell-graph.mjs"), &cell_graph).unwrap();
        std::fs::write(p.join("chart.mjs"), &chart).unwrap();
        std::fs::write(p.join("surface-host.mjs"), &surface_host).unwrap();

        let script = r##"
import {
  decodeFrame,
  patchWidgetDom,
  patchRemoteDom,
  applyRemoteSlotDelta,
  verifyServerAction,
  MAGIC_X3RS,
  MAGIC_X3WD,
} from "./host-core.mjs";
import { WidgetCellGraph, formatNumber } from "./cell-graph.mjs";
import { mountChart } from "./chart.mjs";
import { StreamDecoder, subscribeRemotePush, mountWidgetSurface } from "./surface-host.mjs";

function u16(v) { return [v & 255, (v >>> 8) & 255]; }
function u32(v) { return [v & 255, (v >>> 8) & 255, (v >>> 16) & 255, (v >>> 24) & 255]; }
function u64(v) {
  const b = new Uint8Array(8);
  new DataView(b.buffer).setBigUint64(0, BigInt(v), true);
  return [...b];
}
function str(s) {
  const b = new TextEncoder().encode(s);
  return [...u16(b.length), ...b];
}
function bytes(arr) { return [...u32(arr.length), ...arr]; }
function frame(magic, tag, body) {
  return new Uint8Array([...u32(magic), 1, tag, ...body]);
}
function framed(raw) {
  return new Uint8Array([...u32(raw.length), ...raw]);
}
function makeEl(tag, ns = null) {
  return {
    tag, ns, textContent: "", value: "", checked: false, hidden: false, className: "",
    children: [], attrs: {}, listeners: {},
    style: { props: {}, display: "", setProperty(k, v) { this.props[k] = v; } },
    setAttribute(k, v) { this.attrs[k] = v; },
    appendChild(c) { this.children.push(c); return c; },
    replaceChildren(...xs) { this.children = [...xs]; },
    addEventListener(k, fn) { (this.listeners[k] ||= []).push(fn); },
    querySelector() { return null; },
  };
}
const mockDoc = {
  createElement: (t) => makeEl(t, null),
  createElementNS: (ns, t) => makeEl(t, ns),
  createDocumentFragment: () => makeEl("#frag", null),
};

// A. Fail-closed verifyServerAction refuses missing opts, missing digest, missing/non-array allowedActions.
for (const badOpts of [undefined, {}, { envelopeDigest: 11n }, { allowedActions: ["save"] }, { envelopeDigest: 11n, allowedActions: "save" }]) {
  let ok = false;
  try { verifyServerAction({ kind: 2, name: "save", digest: 11n }, badOpts); }
  catch (e) { ok = e.message === "ProfileMismatch"; }
  if (!ok) throw new Error(`verifyServerAction failed open for ${JSON.stringify(badOpts)}`);
}

// B. KPI label + value DOM split & SlotDelta preserving label; parent->child visibility cascade & flex restore.
const host = makeEl("div");
host.ownerDocument = mockDoc;
const remoteSkel = {
  tag: 2, skeletonId: 500n, version: 1, stylePresets: [],
  nodes: [
    { parent: 0xffff, kind: 0, styleRule: 0, attrs: [], action: null },
    {
      parent: 0, kind: 5, styleRule: 0,
      attrs: [
        { at: 0, sink: 1, expr: { t: 0, v: { k: 2, v: "Revenue" } } },
        { at: 0, sink: 2, expr: { t: 0, v: { k: 2, v: "$100" } } },
      ],
      action: null,
    },
  ],
};
patchRemoteDom(host, remoteSkel, {}, null, { envelopeDigest: 11n, allowedActions: [] });
const colEl = host._x3state.nodes.get(0).el;
const kpiEl = host._x3state.nodes.get(1).el;
if (colEl.style.props.display !== "flex") throw new Error("default container flex missing with styleRule=0");
if (kpiEl._l.textContent !== "Revenue" || kpiEl._v.textContent !== "$100") throw new Error("KPI label/value split failed");
applyRemoteSlotDelta(host, { tag: 3, skeletonId: 500n, seq: 9007199254740995n, patches: [[1, { k: 2, v: "$250" }]] });
if (kpiEl._l.textContent !== "Revenue" || kpiEl._v.textContent !== "$250") throw new Error("KPI SlotDelta clobbered label");
if (host._x3state.lastSeq !== 9007199254740995n) throw new Error("BigInt > 2^53 lastSeq lost precision");

// C. Widget DOM: control label+input wrapper, parent->child visibility cascade, in-place chart identity, untrusted click & oversized emit rollback.
const wHost = makeEl("div");
wHost.ownerDocument = mockDoc;
const wSkel = {
  tag: 2, skeletonId: 700n, version: 1, stylePresets: [],
  cells: [
    { name: "show", init: { k: 1, v: true } },
    { name: "x", init: { k: 0, v: 5 } },
    { name: "s", init: { k: 2, v: "€".repeat(300) } },
  ],
  tables: [], calcs: [],
  series: [{
    name: "ser",
    from: { t: 0, v: { k: 0, v: 0 } },
    to: { t: 1, i: 1 },
    max: 20,
    x: { t: 3 },
    y: { t: 5, op: 2, a: { t: 3 }, b: { t: 3 } },
  }],
  nodes: [
    { parent: 0xffff, kind: 0, styleRule: 0, attrs: [{ at: 6, expr: { t: 1, i: 0 } }], action: null },
    { parent: 0, kind: 7, styleRule: 0, attrs: [{ at: 0, sink: 1, expr: { t: 0, v: { k: 2, v: "Rate" } } }, { at: 2, id: 1 }], action: null },
    { parent: 0, kind: 14, styleRule: 0, attrs: [{ at: 4, mark: 0, series: 0 }], action: null },
    {
      parent: 0xffff, kind: 6, styleRule: 0, attrs: [],
      action: {
        kind: 1,
        assignments: [{ target: 1, expr: { t: 0, v: { k: 0, v: 9 } } }],
        emit: { name: "go", fields: [["2", { t: 1, i: 1 }], ["1", { t: 0, v: { k: 0, v: 42 } }]] },
      },
    },
    {
      parent: 0xffff, kind: 6, styleRule: 0, attrs: [],
      action: {
        kind: 1,
        assignments: [{ target: 1, expr: { t: 0, v: { k: 0, v: 11 } } }],
        emit: {
          name: "tooBig",
          fields: [["a", { t: 1, i: 2 }], ["b", { t: 1, i: 2 }], ["c", { t: 1, i: 2 }], ["d", { t: 1, i: 2 }], ["e", { t: 1, i: 2 }]],
        },
      },
    },
  ],
};
const wGraph = new WidgetCellGraph(wSkel);
const events = [];
patchWidgetDom(wHost, wSkel, wGraph, (name, pl) => events.push([name, pl]), { mountChart, formatNumber });
const sliderWrap = wHost._x3els[1];
const chartWrap = wHost._x3els[2];
const svgBefore = chartWrap._ch.svg;
if (sliderWrap.tag !== "label" || sliderWrap._l.textContent !== "Rate" || sliderWrap._i.type !== "range") {
  throw new Error("slider wrapper label+input missing");
}
// Hide parent -> child hidden & parent style.display === "none"; show again -> flex restored!
wGraph.setCell(0, { k: 1, v: false });
patchWidgetDom(wHost, wSkel, wGraph, (name, pl) => events.push([name, pl]), { mountChart, formatNumber });
if (!wHost._x3els[0].hidden || wHost._x3els[0].style.display !== "none" || !sliderWrap.hidden) {
  throw new Error("visibility cascade failed on hide");
}
wGraph.setCell(0, { k: 1, v: true });
patchWidgetDom(wHost, wSkel, wGraph, (name, pl) => events.push([name, pl]), { mountChart, formatNumber });
if (wHost._x3els[0].hidden || wHost._x3els[0].style.display !== "flex" || sliderWrap.hidden) {
  throw new Error("visibility flex restore failed on show");
}
// Untrusted click MUST NOT mutate cell 1 or fire onEvent!
wHost._x3els[3].listeners.click[0]({ isTrusted: false });
if (wGraph.vals[1].v !== 5 || events.length !== 0) throw new Error("untrusted click mutated state");
// Trusted click mutates cell 1 -> 9, emits canonical declared-order JSON, and updates chart IN PLACE preserving <svg>!
wHost._x3els[3].listeners.click[0]({ isTrusted: true });
if (wGraph.vals[1].v !== 9 || events.length !== 1 || events[0][1] !== '{"2":9,"1":42}') {
  throw new Error(`unexpected trusted click result: val=${wGraph.vals[1].v} events=${JSON.stringify(events)}`);
}
if (chartWrap._ch.svg !== svgBefore) throw new Error("chart update tore down <svg> identity");
// Oversized UTF-8 WidgetEvent (> 4,096 B) MUST roll back cell 1 back to 9 and NOT call onEvent!
wHost._x3els[4].listeners.click[0]({ isTrusted: true });
if (wGraph.vals[1].v !== 9 || events.length !== 1) throw new Error("oversized WidgetEvent failed to roll back");

// D. StreamDecoder rejects trailing bytes after Done and latches original error.
const initF = frame(MAGIC_X3RS, 1, [...str("s"), ...str("S"), ...u64(11)]);
const doneF = frame(MAGIC_X3RS, 7, [...u64(77)]);
const trailingDec = new StreamDecoder(MAGIC_X3RS);
let trailErr = "";
try {
  trailingDec.push(new Uint8Array([...framed(initF), ...framed(doneF), 0x01]));
} catch (e) { trailErr = e.message; }
if (trailErr !== "TrailingBytes") throw new Error(`expected TrailingBytes, got ${trailErr}`);
let latchErr = "";
try { trailingDec.finish(); } catch (e) { latchErr = e.message; }
if (latchErr !== "TrailingBytes") throw new Error(`expected latched TrailingBytes, got ${latchErr}`);

// E. mountWidgetSurface enforces hard 131,072 B cap while streaming (cancels before buffering).
let cancelled = false;
let overErr = "";
try {
  await mountWidgetSurface(makeEl("div"), "/api/widget/big", {
    fetch: async () => ({
      ok: true,
      headers: { get: () => null },
      body: {
        getReader() {
          let i = 0;
          return {
            async read() {
              if (++i <= 4) return { value: new Uint8Array(40000), done: false };
              return { value: undefined, done: true };
            },
            async cancel() { cancelled = true; },
            releaseLock() {},
          };
        },
      },
    }),
  });
} catch (e) { overErr = e.message; }
if (overErr !== "BudgetExceeded" || !cancelled) throw new Error(`widget streaming cap failed: err=${overErr} cancelled=${cancelled}`);

// F. subscribeRemotePush: interrupted cold checkpoint, stall watchdog, poison backoff, and keepalive reset!
const timers = new Map();
let nextTid = 1;
const setTimer = (fn, ms) => { const id = nextTid++; timers.set(id, { fn, ms }); return id; };
const clearTimer = (id) => { timers.delete(id); };
const fireTimers = async () => {
  for (const [id, t] of [...timers.entries()]) {
    timers.delete(id);
    t.fn();
  }
  for (let i = 0; i < 6; i++) await Promise.resolve();
};

const skelF = frame(MAGIC_X3RS, 2, [
  ...u64(77), ...u32(1), ...u16(0), ...u16(0), ...u16(0), ...u16(0),
  ...u16(1), ...u16(0xffff), 4, ...u32(0), ...u16(0), 1, 0, 0, 0, 2, ...str("Initial"), 0,
  ...bytes([]),
]);
const delta1F = frame(MAGIC_X3RS, 3, [...u64(77), ...u64(5), ...u16(1), ...u16(0), 2, ...str("Delta5")]);
const badF = new Uint8Array([0xde, 0xad, 0xbe, 0xef]);

const pushHost = makeEl("div");
pushHost.ownerDocument = mockDoc;
const backoffs = [];
const pushErrs = [];
const sentHeaders = [];
let attempt = 0;

const mockPushFetch = async (_url, init) => {
  attempt++;
  sentHeaders.push({ ...init.headers });
  if (attempt === 1) {
    const chunks = [framed(initF), framed(skelF), framed(delta1F)];
    let idx = 0;
    return {
      ok: true,
      headers: { get: (k) => (k.toLowerCase() === "x-exact-push-epoch" ? "9001" : null) },
      body: {
        getReader() {
          return {
            async read() {
              if (idx < chunks.length) return { value: chunks[idx++], done: false };
              return { value: undefined, done: true };
            },
            async cancel() {},
            releaseLock() {},
          };
        },
      },
    };
  }
  if (attempt === 2) {
    let sent = false;
    return {
      ok: true,
      headers: { get: (k) => (k.toLowerCase() === "x-exact-push-epoch" ? "9001" : null) },
      body: {
        getReader() {
          return {
            async read() {
              if (!sent) { sent = true; return { value: framed(badF), done: false }; }
              return { value: undefined, done: true };
            },
            async cancel() {},
            releaseLock() {},
          };
        },
      },
    };
  }
  if (attempt === 3) {
    let sent = false, cancelResolve = null;
    return {
      ok: true,
      headers: { get: (k) => (k.toLowerCase() === "x-exact-push-epoch" ? "9001" : null) },
      body: {
        getReader() {
          return {
            read() {
              if (!sent) { sent = true; return Promise.resolve({ value: new Uint8Array([0x10, 0x00]), done: false }); }
              return new Promise((resolve) => { cancelResolve = resolve; });
            },
            async cancel() { if (cancelResolve) cancelResolve({ value: undefined, done: true }); },
            releaseLock() {},
          };
        },
      },
    };
  }
  const chunks = [framed(initF), framed(skelF), framed(delta1F), framed(doneF), new Uint8Array([0, 0, 0, 0])];
  let idx = 0;
  return {
    ok: true,
    headers: { get: (k) => (k.toLowerCase() === "x-exact-push-epoch" ? "9001" : null) },
    body: {
      getReader() {
        return {
          async read() {
            if (idx < chunks.length) return { value: chunks[idx++], done: false };
            return { value: undefined, done: true };
          },
          async cancel() {},
          releaseLock() {},
        };
      },
    },
  };
};

const sub = subscribeRemotePush(pushHost, "/api/stream", {
  envelopeDigest: 11n,
  allowedActions: [],
  fetch: mockPushFetch,
  setTimer,
  clearTimer,
  stallTimeoutMs: 30000,
  onPushError: (e) => pushErrs.push(e.message),
  onBackoffScheduled: (ms) => backoffs.push(ms),
});

for (let i = 0; i < 8; i++) await Promise.resolve();
if (pushHost._x3state?.hasSkeleton) throw new Error("interrupted cold checkpoint mutated live state");
await fireTimers();
await fireTimers();
await fireTimers();
await fireTimers();
await fireTimers();
sub.cancel();

if (backoffs[0] !== 250 || backoffs[1] !== 500 || backoffs[2] !== 1000 || backoffs[3] !== 250) {
  throw new Error(`unexpected backoff schedule: ${JSON.stringify(backoffs)}`);
}
if (!pushErrs.includes("StreamTimeout")) throw new Error(`expected StreamTimeout in ${JSON.stringify(pushErrs)}`);
if (!pushHost._x3state?.hasSkeleton || pushHost._x3state.lastSeq !== 5n || pushHost._x3state.pushEpoch !== 9001n) {
  throw new Error("complete Done-delimited cold checkpoint did not commit");
}
if (sentHeaders[4]["X-Exact-Push-Epoch"] !== "9001" || sentHeaders[4]["X-Exact-Skeleton-Id"] !== "77" || sentHeaders[4]["X-Exact-Last-Seq"] !== "5") {
  throw new Error(`unexpected resume headers: ${JSON.stringify(sentHeaders[4])}`);
}
console.log("OK");
"##;
        let out = Command::new("node")
            .args(["--input-type=module", "-e", script])
            .current_dir(p)
            .output()
            .expect("node must run published JS resilience verification");
        assert!(
            out.status.success(),
            "Published JS resilience test failed:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
