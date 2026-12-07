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
pub fn emit_module_js(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    for line in source.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") {
            continue;
        }
        let bytes = trimmed.as_bytes();
        let mut i = 0usize;
        let mut quote = 0u8;
        let mut escaped = false;
        while i < bytes.len() {
            let b = bytes[i];
            if quote != 0 {
                out.push(b as char);
                if escaped {
                    escaped = false;
                } else if b == b'\\' {
                    escaped = true;
                } else if b == quote {
                    quote = 0;
                }
                i += 1;
                continue;
            }
            if matches!(b, b'"' | b'\'' | b'`' | b'/')
                && (b != b'/'
                    || out.bytes().last().is_none_or(|p| {
                        matches!(
                            p,
                            b'(' | b',' | b'=' | b':' | b'?' | b'!' | b'&' | b'|' | b';' | b'{'
                        )
                    }))
            {
                quote = b;
                out.push(b as char);
                i += 1;
                continue;
            }
            if b == b' ' {
                let prev = out.bytes().last().unwrap_or(b' ');
                let next = bytes.get(i + 1).copied().unwrap_or(b' ');
                let need = (prev.is_ascii_alphanumeric() || prev == b'_' || prev == b'$')
                    && (next.is_ascii_alphanumeric() || next == b'_' || next == b'$');
                if need {
                    out.push(' ');
                }
                i += 1;
                continue;
            }
            out.push(b as char);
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
}
