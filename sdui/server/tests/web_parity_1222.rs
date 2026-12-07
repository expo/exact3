//! True Rust-vs-published-JS differential parity tests (`LLP 1222.000` D3/D4, `LLP 1222.002` D5).
//!
//! Encodes canonical binary `X3WD` / `X3RS` frames in Rust (`exact_sdui_wire`), emits the exact
//! published Web modules via `exact_static_web::sdui::emit_module_js(...)`, and asserts identical
//! Rust vs. published-JS accept/refuse behavior, `to = 1e19` series points (`<= 1 ULP`), multibyte
//! UTF-8 cell caps, rollback atomicity, and canonical `WidgetEvent` JSON bytes.

use exact_core::sub_arena::SubArenaId;
use exact_engine_wire::DecodeBudget;
use exact_sdui_host::{RemoteRegion, WidgetHost};
use exact_sdui_server::{PushHub, ScreenSession, ScreenTemplate, StyleSpec};
use exact_sdui_wire::{
    decode_x3wd, encode_frame, encode_widget_event_json, BinaryOp, CalcDef, CellDef, FormulaExpr,
    Frame, InterpPart, NodeAction, NodeAttr, NodeKind, Profile, ScalarValue, SeriesDef,
    StaticTable, WidgetCellGraph, WireError, WireNode,
};
use exact_static_web::sdui::{
    emit_module_js, CELL_GRAPH_MJS, CHART_MJS, HOST_CORE_MJS, SURFACE_HOST_MJS,
};
use std::process::Command;

fn make_raw_skeleton_with_node_kind(kind_tag: u8) -> Vec<u8> {
    let mut base = encode_frame(
        Profile::Sandboxed,
        &Frame::Skeleton {
            skeleton_id: 1,
            version: 1,
            cells: vec![],
            tables: vec![],
            calcs: vec![],
            series: vec![],
            nodes: vec![WireNode {
                parent: u16::MAX,
                kind: NodeKind::Text,
                template_id: 0,
                style_rule: 0,
                attrs: vec![],
                action: NodeAction::None,
            }],
            style_ir: vec![],
        },
    );
    // Offset of first node's kind byte:
    // magic(4) + ver(1) + tag(1) + skel(8) + ver(4) + cc(2) + tc(2) + kc(2) + sc(2) + nc(2) + parent(2) = 30
    base[30] = kind_tag;
    base
}

fn make_deep_expr(depth: usize) -> FormulaExpr {
    let mut e = FormulaExpr::Lit(ScalarValue::Number(1.0));
    for _ in 0..depth {
        e = FormulaExpr::Unary(exact_sdui_wire::UnaryOp::Neg, Box::new(e));
    }
    e
}

#[test]
fn seeded_rust_vs_published_js_wire_admission_eval_and_event_parity_holds() {
    // 1. Out-of-bounds cell reference inside UNTAKEN ternary branch (`true ? 1 : cell(99)`).
    let untaken_oob = encode_frame(
        Profile::Sandboxed,
        &Frame::Skeleton {
            skeleton_id: 10,
            version: 1,
            cells: vec![CellDef {
                name: "x".into(),
                init: ScalarValue::Number(1.0),
            }],
            tables: vec![],
            calcs: vec![CalcDef {
                name: "c".into(),
                expr: FormulaExpr::Ternary(
                    Box::new(FormulaExpr::Lit(ScalarValue::Bool(true))),
                    Box::new(FormulaExpr::Lit(ScalarValue::Number(1.0))),
                    Box::new(FormulaExpr::Cell(99)),
                ),
            }],
            series: vec![],
            nodes: vec![],
            style_ir: vec![],
        },
    );
    {
        let mut b = DecodeBudget::sandboxed_widget().track();
        assert_eq!(
            decode_x3wd(&untaken_oob, &mut b).unwrap_err(),
            WireError::InvalidTag
        );
    }

    // 2. Depth > 16 expression frame refused by BOTH Rust decode_x3wd and published JS decodeFrame.
    let deep_frame = encode_frame(
        Profile::Sandboxed,
        &Frame::Skeleton {
            skeleton_id: 11,
            version: 1,
            cells: vec![],
            tables: vec![],
            calcs: vec![CalcDef {
                name: "deep".into(),
                expr: make_deep_expr(17),
            }],
            series: vec![],
            nodes: vec![],
            style_ir: vec![],
        },
    );
    {
        let mut b = DecodeBudget::sandboxed_widget().track();
        assert_eq!(
            decode_x3wd(&deep_frame, &mut b).unwrap_err(),
            WireError::DepthExceeded
        );
    }

    // 3. Oversized 16,385 B MathAst payload refused by BOTH Rust and published JS.
    let big_math = encode_frame(
        Profile::Sandboxed,
        &Frame::Skeleton {
            skeleton_id: 12,
            version: 1,
            cells: vec![],
            tables: vec![],
            calcs: vec![],
            series: vec![],
            nodes: vec![WireNode {
                parent: u16::MAX,
                kind: NodeKind::Math,
                template_id: 0,
                style_rule: 0,
                attrs: vec![NodeAttr::MathAst(vec![0u8; 16_385])],
                action: NodeAction::None,
            }],
            style_ir: vec![],
        },
    );
    {
        let mut b = DecodeBudget::sandboxed_widget().track();
        assert_eq!(
            decode_x3wd(&big_math, &mut b).unwrap_err(),
            WireError::BudgetExceeded
        );
    }

    // 4. Reserved & unknown NodeKind tags (10..=13, 18, 99, 130, 255) refused by BOTH Rust and JS.
    let mut bad_kind_frames: Vec<(u8, Vec<u8>)> = Vec::new();
    for tag in [10u8, 11, 12, 13, 18, 99, 130, 255] {
        let raw = make_raw_skeleton_with_node_kind(tag);
        let mut b = DecodeBudget::sandboxed_widget().track();
        assert_eq!(
            decode_x3wd(&raw, &mut b).unwrap_err(),
            WireError::UnsupportedNodeKind,
            "Rust must refuse NodeKind tag {tag}"
        );
        bad_kind_frames.push((tag, raw));
    }

    // 5. Series with `to = 1e19`: BOTH Rust and published JS produce 120 matching points (<= 1 ULP).
    let huge_series_frame = encode_frame(
        Profile::Sandboxed,
        &Frame::Skeleton {
            skeleton_id: 13,
            version: 1,
            cells: vec![
                CellDef {
                    name: "s".into(),
                    init: ScalarValue::Str("ok".into()),
                },
                CellDef {
                    name: "n".into(),
                    init: ScalarValue::Number(7.0),
                },
            ],
            tables: vec![],
            calcs: vec![CalcDef {
                name: "interp_guard".into(),
                expr: FormulaExpr::Interp(vec![
                    InterpPart::Expr(FormulaExpr::Cell(0)),
                    InterpPart::Literal("-tail".into()),
                ]),
            }],
            series: vec![SeriesDef {
                name: "s1".into(),
                from: FormulaExpr::Lit(ScalarValue::Number(0.0)),
                to: FormulaExpr::Lit(ScalarValue::Number(1e19)),
                max_points: 120,
                x_expr: FormulaExpr::LoopVar,
                y_expr: FormulaExpr::Binary(
                    BinaryOp::Mul,
                    Box::new(FormulaExpr::LoopVar),
                    Box::new(FormulaExpr::Lit(ScalarValue::Number(0.5))),
                ),
            }],
            nodes: vec![],
            style_ir: vec![],
        },
    );
    let rust_pts = {
        let mut b = DecodeBudget::sandboxed_widget().track();
        let Frame::Skeleton {
            cells,
            tables,
            calcs,
            series,
            ..
        } = decode_x3wd(&huge_series_frame, &mut b).unwrap()
        else {
            panic!("expected skeleton");
        };
        let mut g = WidgetCellGraph::build(cells, tables, calcs, series).unwrap();
        // Verify Rust refuses 400-char multibyte UTF-8 string (1,200 B > 1,024 B) & wrong kind & interp overflow rollback!
        assert_eq!(
            g.set_cell(0, ScalarValue::Str("€".repeat(400)))
                .unwrap_err(),
            WireError::BudgetExceeded
        );
        assert_eq!(
            g.set_cell(1, ScalarValue::Bool(true)).unwrap_err(),
            WireError::InvalidTag
        );
        assert_eq!(
            g.set_cell(0, ScalarValue::Str("x".repeat(255)))
                .unwrap_err(),
            WireError::BudgetExceeded
        );
        assert_eq!(g.cell_value(0), Some(&ScalarValue::Str("ok".into())));
        g.series_points(0)
            .unwrap()
            .iter()
            .map(|p| [p.x, p.y])
            .collect::<Vec<_>>()
    };
    assert_eq!(rust_pts.len(), 120);

    // 6. Canonical WidgetEvent JSON parity via REAL published click handler (including 1e-7, 1e21, -0.0, UTF-8)!
    let event_widget_frame = encode_frame(
        Profile::Sandboxed,
        &Frame::Skeleton {
            skeleton_id: 7007,
            version: 1,
            cells: vec![
                CellDef {
                    name: "a".into(),
                    init: ScalarValue::Number(42.0),
                },
                CellDef {
                    name: "b".into(),
                    init: ScalarValue::Number(-0.0),
                },
                CellDef {
                    name: "tiny".into(),
                    init: ScalarValue::Number(1e-7),
                },
                CellDef {
                    name: "huge".into(),
                    init: ScalarValue::Number(1e21),
                },
                CellDef {
                    name: "ok".into(),
                    init: ScalarValue::Bool(true),
                },
                CellDef {
                    name: "sym".into(),
                    init: ScalarValue::Str("€—".into()),
                },
            ],
            tables: vec![],
            calcs: vec![],
            series: vec![],
            nodes: vec![
                WireNode {
                    parent: u16::MAX,
                    kind: NodeKind::Column,
                    template_id: 1,
                    style_rule: 0,
                    attrs: vec![],
                    action: NodeAction::None,
                },
                WireNode {
                    parent: 0,
                    kind: NodeKind::Button,
                    template_id: 2,
                    style_rule: 0,
                    attrs: vec![NodeAttr::TextSink {
                        sink: 1,
                        expr: FormulaExpr::Lit(ScalarValue::Str("Send".into())),
                    }],
                    action: NodeAction::Local {
                        assignments: vec![],
                        emit: Some((
                            "submit".into(),
                            vec![
                                ("2".into(), FormulaExpr::Cell(0)),
                                ("1".into(), FormulaExpr::Cell(1)),
                                ("tiny".into(), FormulaExpr::Cell(2)),
                                ("huge".into(), FormulaExpr::Cell(3)),
                                ("ok".into(), FormulaExpr::Cell(4)),
                                ("sym".into(), FormulaExpr::Cell(5)),
                            ],
                        )),
                    },
                },
                // Control with legal TextSink sink=0 (`text`) — must NOT clobber its <input>!
                WireNode {
                    parent: 0,
                    kind: NodeKind::Slider,
                    template_id: 3,
                    style_rule: 0,
                    attrs: vec![
                        NodeAttr::TextSink {
                            sink: 0,
                            expr: FormulaExpr::Lit(ScalarValue::Str("Volume".into())),
                        },
                        NodeAttr::BindingCell(0),
                    ],
                    action: NodeAction::None,
                },
            ],
            style_ir: vec![],
        },
    );
    let rust_event_json = encode_widget_event_json(&[
        ("2", &ScalarValue::Number(42.0)),
        ("1", &ScalarValue::Number(-0.0)),
        ("tiny", &ScalarValue::Number(1e-7)),
        ("huge", &ScalarValue::Number(1e21)),
        ("ok", &ScalarValue::Bool(true)),
        ("sym", &ScalarValue::Str("€—".into())),
    ])
    .unwrap();

    // 7. 9-column table must be refused identically by BOTH Rust decode_x3wd and Web decodeFrame!
    let nine_col_frame = encode_frame(
        Profile::Sandboxed,
        &Frame::Skeleton {
            skeleton_id: 7008,
            version: 1,
            cells: vec![],
            tables: vec![StaticTable {
                name: "wide".into(),
                cols: (0..9).map(|i| format!("c{i}")).collect(),
                rows: vec![],
            }],
            calcs: vec![],
            series: vec![],
            nodes: vec![],
            style_ir: vec![],
        },
    );
    let mut b9 = DecodeBudget::sandboxed_widget().track();
    assert_eq!(
        decode_x3wd(&nine_col_frame, &mut b9),
        Err(WireError::BudgetExceeded)
    );

    // 8. Remote skeleton with registered island + named fallback slot + numeric slot (3.14159 -> "3.14")!
    let remote_island_skel = encode_frame(
        Profile::FirstParty,
        &Frame::Skeleton {
            skeleton_id: 8080,
            version: 1,
            cells: vec![],
            tables: vec![],
            calcs: vec![],
            series: vec![],
            nodes: vec![
                WireNode {
                    parent: u16::MAX,
                    kind: NodeKind::Column,
                    template_id: 1,
                    style_rule: 0,
                    attrs: vec![],
                    action: NodeAction::None,
                },
                WireNode {
                    parent: 0,
                    kind: NodeKind::ComponentIsland,
                    template_id: 2,
                    style_rule: 0,
                    attrs: vec![NodeAttr::IslandRef {
                        component_id: "RegIsl".into(),
                        slot_name: "main".into(),
                        fallback_node: Some(2),
                    }],
                    action: NodeAction::None,
                },
                WireNode {
                    parent: 0,
                    kind: NodeKind::Text,
                    template_id: 3,
                    style_rule: 0,
                    attrs: vec![NodeAttr::TextSink {
                        sink: 0,
                        expr: FormulaExpr::Lit(ScalarValue::Str("Fallback".into())),
                    }],
                    action: NodeAction::None,
                },
                WireNode {
                    parent: 0,
                    kind: NodeKind::Text,
                    template_id: 4,
                    style_rule: 0,
                    attrs: vec![NodeAttr::TextSink {
                        sink: 0,
                        expr: FormulaExpr::Lit(ScalarValue::Number(0.0)),
                    }],
                    action: NodeAction::None,
                },
            ],
            style_ir: vec![],
        },
    );
    let remote_island_delta = encode_frame(
        Profile::FirstParty,
        &Frame::SlotDelta {
            skeleton_id: 8080,
            seq: 1,
            patches: vec![
                (2, ScalarValue::Str("UpdatedFallbackSlot".into())),
                (3, ScalarValue::Number(3.14159)),
            ],
        },
    );
    let rust_pi_display = ScalarValue::Number(3.14159).to_display();
    assert_eq!(rust_pi_display, "3.14");

    // 9. Text-only widget vs button-only widget for remount kind-swap DOM test!
    let text_only_frame = encode_frame(
        Profile::Sandboxed,
        &Frame::Skeleton {
            skeleton_id: 7010,
            version: 1,
            cells: vec![],
            tables: vec![],
            calcs: vec![],
            series: vec![],
            nodes: vec![WireNode {
                parent: u16::MAX,
                kind: NodeKind::Text,
                template_id: 1,
                style_rule: 0,
                attrs: vec![NodeAttr::TextSink {
                    sink: 0,
                    expr: FormulaExpr::Lit(ScalarValue::Str("Plain".into())),
                }],
                action: NodeAction::None,
            }],
            style_ir: vec![],
        },
    );
    let btn_only_frame = encode_frame(
        Profile::Sandboxed,
        &Frame::Skeleton {
            skeleton_id: 7011,
            version: 1,
            cells: vec![],
            tables: vec![],
            calcs: vec![],
            series: vec![],
            nodes: vec![WireNode {
                parent: u16::MAX,
                kind: NodeKind::Button,
                template_id: 1,
                style_rule: 0,
                attrs: vec![NodeAttr::TextSink {
                    sink: 1,
                    expr: FormulaExpr::Lit(ScalarValue::Str("ClickMe".into())),
                }],
                action: NodeAction::None,
            }],
            style_ir: vec![],
        },
    );

    // Write exact published JS chunks (`emit_module_js`) and run Node differential verification!
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    std::fs::write(p.join("host-core.mjs"), emit_module_js(HOST_CORE_MJS)).unwrap();
    std::fs::write(p.join("cell-graph.mjs"), emit_module_js(CELL_GRAPH_MJS)).unwrap();
    let fixture = serde_json::json!({
        "untakenOob": untaken_oob,
        "deepFrame": deep_frame,
        "bigMath": big_math,
        "badKinds": bad_kind_frames,
        "hugeSeries": huge_series_frame,
        "rustPts": rust_pts,
        "rustEventJson": rust_event_json,
        "eventWidget": event_widget_frame,
        "nineCol": nine_col_frame,
        "remoteIslandSkel": remote_island_skel,
        "remoteIslandDelta": remote_island_delta,
        "rustPiDisplay": rust_pi_display,
        "textOnly": text_only_frame,
        "btnOnly": btn_only_frame,
    });
    std::fs::write(
        p.join("fixture.json"),
        serde_json::to_vec(&fixture).unwrap(),
    )
    .unwrap();

    let script = r##"
import fs from "node:fs";
import { decodeFrame, patchWidgetDom, patchRemoteDom, applyRemoteSlotDelta, MAGIC_X3RS, MAGIC_X3WD } from "./host-core.mjs";
import { WidgetCellGraph } from "./cell-graph.mjs";

// Minimal DOM-compatible mock (setting textContent clears children just like real DOM!).
function makeDoc() {
  const mkNode = (tag) => {
    const el = {
      tagName: tag.toUpperCase(),
      children: [],
      attrs: {},
      listeners: {},
      style: { props: {}, setProperty(k, v) { this.props[k] = v; } },
      _text: "",
      get textContent() { return this.children.length ? this.children.map((c) => c.textContent).join("") : this._text; },
      set textContent(v) { this.children = []; this._text = String(v); },
      appendChild(c) { this.children.push(c); return c; },
      replaceChildren(...xs) { this.children = []; for (const x of xs) if (x) this.children.push(...(x.tagName === "#FRAG" ? x.children : [x])); },
      setAttribute(k, v) { this.attrs[k] = String(v); },
      addEventListener(ev, fn) { (this.listeners[ev] ||= []).push(fn); },
      querySelector() { return null; },
      dispatch(ev, payload) { for (const fn of this.listeners[ev] || []) fn(payload); },
    };
    return el;
  };
  return {
    createElement: (t) => mkNode(t),
    createDocumentFragment: () => mkNode("#FRAG"),
  };
}

const fx = JSON.parse(fs.readFileSync("./fixture.json", "utf8"));
const expectErr = (label, fn, want) => {
  let got = "";
  try { fn(); } catch (e) { got = e.message; }
  if (got !== want) throw new Error(`${label}: got '${got}', want '${want}'`);
};

// 1. Untaken ternary OOB cell ref refused at decode time!
expectErr("untakenOob", () => decodeFrame(new Uint8Array(fx.untakenOob), MAGIC_X3WD), "InvalidTag");
// 2. Depth > 16 refused!
expectErr("deepFrame", () => decodeFrame(new Uint8Array(fx.deepFrame), MAGIC_X3WD), "DepthExceeded");
// 3. 16,385 B MathAst refused!
expectErr("bigMath", () => decodeFrame(new Uint8Array(fx.bigMath), MAGIC_X3WD), "BudgetExceeded");
// 4. All reserved/unknown NodeKind tags refused!
for (const [tag, raw] of fx.badKinds) {
  expectErr(`badKind(${tag})`, () => decodeFrame(new Uint8Array(raw), MAGIC_X3WD), "UnsupportedNodeKind");
}
// 5. Series with to = 1e19 produces 120 matching points (<= 1 ULP) + multibyte/kind/rollback parity!
const sk = decodeFrame(new Uint8Array(fx.hugeSeries), MAGIC_X3WD);
const g = new WidgetCellGraph(sk);
const jsPts = g.seriesVals[0];
if (jsPts.length !== fx.rustPts.length) throw new Error(`series len mismatch: ${jsPts.length} vs ${fx.rustPts.length}`);
for (let i = 0; i < jsPts.length; i++) {
  if (Math.abs(jsPts[i][0] - fx.rustPts[i][0]) > 1e-12 || Math.abs(jsPts[i][1] - fx.rustPts[i][1]) > 1e-12) {
    throw new Error(`series[${i}] mismatch: js=${jsPts[i]} rust=${fx.rustPts[i]}`);
  }
}
expectErr("multibyte>1024B", () => g.setCell(0, { k: 2, v: "€".repeat(400) }), "BudgetExceeded");
expectErr("wrongKind", () => g.setCell(1, { k: 1, v: true }), "InvalidTag");
// Trigger Interp > 256 B rollback: cell 0 must remain "ok"!
expectErr("interpRollback", () => g.setCell(0, { k: 2, v: "x".repeat(255) }), "BudgetExceeded");
if (g.vals[0].v !== "ok") throw new Error(`rollback failed: cell 0 is ${g.vals[0].v}`);

// 6. Published click handler WidgetEvent JSON byte-for-byte parity (incl. 1e-7, 1e21, -0, UTF-8)
//    AND slider TextSink sink=0 must preserve its <span> + <input> children!
const doc = makeDoc();
const root = doc.createElement("div");
root.ownerDocument = doc;
const evSk = decodeFrame(new Uint8Array(fx.eventWidget), MAGIC_X3WD);
const evG = new WidgetCellGraph(evSk);
let emitted = null;
patchWidgetDom(root, evSk, evG, (name, pl) => { emitted = { name, pl }; });
const colEl = root.children[0];
const btnEl = colEl.children[0];
const sliderLabel = colEl.children[1];
if (sliderLabel.children.length !== 2 || sliderLabel.children[0].textContent !== "Volume" || sliderLabel.children[1].tagName !== "INPUT") {
  throw new Error(`Slider TextSink sink=0 clobbered children: ${JSON.stringify(sliderLabel.children.map((c) => [c.tagName, c.textContent]))}`);
}
btnEl.dispatch("click", { isTrusted: true });
if (!emitted || emitted.name !== "submit" || emitted.pl !== fx.rustEventJson) {
  throw new Error(`Published click WidgetEvent JSON mismatch:\n  js:   ${emitted?.pl}\n  rust: ${fx.rustEventJson}`);
}

// 7. 9-column table refused symmetrically with Rust!
expectErr("nineCol", () => decodeFrame(new Uint8Array(fx.nineCol), MAGIC_X3WD), "BudgetExceeded");

// 8. Registered island with named fallback slot + numeric SlotDelta (3.14159 -> "3.14") parity!
const rRoot = doc.createElement("div");
rRoot.ownerDocument = doc;
const rSk = decodeFrame(new Uint8Array(fx.remoteIslandSkel), MAGIC_X3RS);
const rDl = decodeFrame(new Uint8Array(fx.remoteIslandDelta), MAGIC_X3RS);
patchRemoteDom(rRoot, rSk, { RegIsl: (host) => { host.appendChild(doc.createElement("span")); } });
const applied = applyRemoteSlotDelta(rRoot, rDl);
if (!applied) throw new Error("Expected remote delta to apply cleanly");
const piText = rRoot._x3state.nodes.get(3).el.textContent;
if (piText !== fx.rustPiDisplay) {
  throw new Error(`Numeric slot format drift: js='${piText}' rust='${fx.rustPiDisplay}'`);
}

// 9. Remounting text widget as button widget on the same host replaces <p> with <button>!
const swapRoot = doc.createElement("div");
swapRoot.ownerDocument = doc;
const tSk = decodeFrame(new Uint8Array(fx.textOnly), MAGIC_X3WD);
const bSk = decodeFrame(new Uint8Array(fx.btnOnly), MAGIC_X3WD);
patchWidgetDom(swapRoot, tSk, new WidgetCellGraph(tSk));
if (swapRoot.children[0].tagName !== "P") throw new Error("Expected initial <P>");
patchWidgetDom(swapRoot, bSk, new WidgetCellGraph(bSk));
if (swapRoot.children[0].tagName !== "BUTTON" || swapRoot.children[0].textContent !== "ClickMe") {
  throw new Error(`Remount kind-swap retained old tag: ${swapRoot.children[0].tagName}`);
}
console.log("OK");
"##;
    let out = Command::new("node")
        .args(["--input-type=module", "-e", script])
        .current_dir(p)
        .output()
        .expect("node must run Rust-vs-published-JS differential test");
    assert!(
        out.status.success(),
        "Rust-vs-published-JS differential test failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn seeded_cross_host_push_missed_delta_action_and_cold_reconnect_replay_parity() {
    let digest = 0x1222_55AAu64;
    let mut tpl = ScreenTemplate::new("replay-parity", "Replay Parity", digest);
    tpl.column(StyleSpec::default(), |col| {
        col.slot_text("slot_a", StyleSpec::default(), "A0");
        col.slot_text("slot_b", StyleSpec::default(), "B0");
        col.button(StyleSpec::default(), "Act", "act_b");
    });
    let compiled = tpl.compile(1).unwrap();
    let skel_id = compiled.skeleton_id;

    let hub = PushHub::with_epoch(0x9009);
    let epoch = hub.attach_session("main", ScreenSession::new(compiled));

    // Phase 1: Initial live push cold sync at seq=0.
    let sub0 = hub.subscribe("main", None, None, 0);
    let phase1_bytes: Vec<u8> = sub0.catchup_frames.concat();

    // Phase 2: Disconnect at seq=0; another client mutates slot_a="A1" (seq=1),
    // then our client clicks action updating slot_b="B2" (seq=2) while sending last_seq=0!
    hub.update_session("main", &[("slot_a", ScalarValue::Str("A1".into()))])
        .unwrap();
    let (_, d2) = hub
        .update_session("main", &[("slot_b", ScalarValue::Str("B2".into()))])
        .unwrap();
    let d2_bytes = d2.map(|(_, b)| b);
    let (_, phase2_action_bytes) = hub
        .snapshot_stream_for_channel(
            "main",
            Some(epoch),
            Some(skel_id),
            Some(0),
            d2_bytes.as_deref(),
        )
        .unwrap();

    // Phase 3: Server reverts slot_a back to default "A0" (seq=3); client does a cold reconnect
    // (checkpoint omits reverted slot_a, sending only slot_b="B2" at seq=3).
    hub.update_session("main", &[("slot_a", ScalarValue::Str("A0".into()))])
        .unwrap();
    let sub3 = hub.subscribe("main", None, None, 0);
    let phase3_bytes: Vec<u8> = sub3.catchup_frames.concat();

    // Phase 4 (Web finite-stream atomicity fixtures):
    // Build a replacement skeleton ("REPLACED_A") paired with (a) mismatched Done,
    // (b) non-patchable container SlotDelta, and (c) truncated stream without Done.
    let mut tpl_bad = ScreenTemplate::new("replay-bad", "Bad", digest);
    tpl_bad.column(StyleSpec::default(), |col| {
        col.slot_text("slot_a", StyleSpec::default(), "REPLACED_A");
        col.slot_text("slot_b", StyleSpec::default(), "REPLACED_B");
        col.button(StyleSpec::default(), "Act", "act_b");
    });
    let compiled_bad = tpl_bad.compile(2).unwrap();
    let bad_init = exact_sdui_wire::encode_stream_frame(&encode_frame(
        Profile::FirstParty,
        &Frame::Init {
            id: "replay-bad".into(),
            title: "Bad".into(),
            envelope_digest: digest,
        },
    ));
    let bad_skel = exact_sdui_wire::encode_stream_frame(&compiled_bad.skeleton_bytes);
    let bad_done_mismatch = exact_sdui_wire::encode_stream_frame(&encode_frame(
        Profile::FirstParty,
        &Frame::Done {
            skeleton_id: compiled_bad.skeleton_id ^ 0xFF,
        },
    ));
    let bad_delta_container = exact_sdui_wire::encode_stream_frame(&encode_frame(
        Profile::FirstParty,
        &Frame::SlotDelta {
            skeleton_id: compiled_bad.skeleton_id,
            seq: 1,
            patches: vec![(0, ScalarValue::Str("ILLEGAL_COL".into()))],
        },
    ));
    let good_done_bad_skel = exact_sdui_wire::encode_stream_frame(&encode_frame(
        Profile::FirstParty,
        &Frame::Done {
            skeleton_id: compiled_bad.skeleton_id,
        },
    ));
    let stream_bad_done: Vec<u8> = [bad_init.clone(), bad_skel.clone(), bad_done_mismatch].concat();
    let stream_bad_delta: Vec<u8> = [
        bad_init.clone(),
        bad_skel.clone(),
        bad_delta_container,
        good_done_bad_skel,
    ]
    .concat();
    let stream_truncated: Vec<u8> = [bad_init, bad_skel].concat();

    // Drive Rust RemoteRegion through all 3 phases and record visible values + resume cursor.
    let mut host = WidgetHost::new(923);
    let mut remote = RemoteRegion::new(SubArenaId(1), digest, [], ["act_b".to_string()]);
    remote.begin_push_connection(1, epoch).unwrap();
    remote
        .feed_push_chunk(&mut host.session, &mut host.arenas, 1, &phase1_bytes)
        .unwrap();
    assert_eq!(remote.visible_texts(), vec!["A0", "B0", "Act"]);
    assert_eq!(remote.resume_cursor(), (true, epoch, skel_id, 0));

    remote
        .feed_stream_bytes(&mut host.session, &mut host.arenas, 2, &phase2_action_bytes)
        .unwrap();
    assert_eq!(remote.visible_texts(), vec!["A1", "B2", "Act"]);
    assert_eq!(remote.resume_cursor(), (true, epoch, skel_id, 2));

    remote.begin_push_connection(3, epoch).unwrap();
    remote
        .feed_push_chunk(&mut host.session, &mut host.arenas, 3, &phase3_bytes)
        .unwrap();
    assert_eq!(remote.visible_texts(), vec!["A0", "B2", "Act"]);
    assert_eq!(remote.resume_cursor(), (true, epoch, skel_id, 3));

    // Drive exact published Web `surface-host.mjs` + `host-core.mjs` through the SAME 3 phases!
    let dir = tempfile::tempdir().unwrap();
    let p = dir.path();
    std::fs::write(p.join("host-core.mjs"), emit_module_js(HOST_CORE_MJS)).unwrap();
    std::fs::write(p.join("cell-graph.mjs"), emit_module_js(CELL_GRAPH_MJS)).unwrap();
    std::fs::write(p.join("chart.mjs"), emit_module_js(CHART_MJS)).unwrap();
    let surface_host = emit_module_js(SURFACE_HOST_MJS)
        .replace("\"exact-sdui/host-core\"", "\"./host-core.mjs\"")
        .replace("\"exact-sdui/cell-graph\"", "\"./cell-graph.mjs\"")
        .replace("\"exact-sdui/chart\"", "\"./chart.mjs\"");
    std::fs::write(p.join("surface-host.mjs"), surface_host).unwrap();
    let fx = serde_json::json!({
        "digest": digest.to_string(),
        "epoch": epoch.to_string(),
        "skelId": skel_id.to_string(),
        "phase1": phase1_bytes,
        "phase2": phase2_action_bytes,
        "phase3": phase3_bytes,
        "badDone": stream_bad_done,
        "badDelta": stream_bad_delta,
        "truncated": stream_truncated,
    });
    std::fs::write(p.join("replay.json"), serde_json::to_vec(&fx).unwrap()).unwrap();

    let script = r##"
import fs from "node:fs";
import { mountRemoteSurface, subscribeRemotePush } from "./surface-host.mjs";

function makeDoc() {
  const mkNode = (tag) => ({
    tagName: tag.toUpperCase(),
    children: [],
    attrs: {},
    listeners: {},
    style: { props: {}, setProperty(k, v) { this.props[k] = v; } },
    _text: "",
    get textContent() { return this.children.length ? this.children.map((c) => c.textContent).join("") : this._text; },
    set textContent(v) { this.children = []; this._text = String(v); },
    appendChild(c) { this.children.push(c); return c; },
    replaceChildren(...xs) { this.children = []; for (const x of xs) if (x) this.children.push(...(x.tagName === "#FRAG" ? x.children : [x])); },
    setAttribute(k, v) { this.attrs[k] = String(v); },
    removeAttribute(k) { delete this.attrs[k]; },
    addEventListener(ev, fn) { (this.listeners[ev] ||= []).push(fn); },
    querySelector() { return null; },
    dispatch(ev, payload) { for (const fn of this.listeners[ev] || []) fn(payload); },
  });
  return {
    createElement: (t) => mkNode(t),
    createDocumentFragment: () => mkNode("#FRAG"),
  };
}

const fx = JSON.parse(fs.readFileSync("./replay.json", "utf8"));
const doc = makeDoc();
const root = doc.createElement("div");
root.ownerDocument = doc;
const opts = {
  envelopeDigest: BigInt(fx.digest),
  allowedActions: ["act_b"],
};

const mkStreamRes = (bytes, epochStr) => ({
  ok: true,
  headers: {
    get: (k) => {
      const lc = k.toLowerCase();
      if (lc === "x-exact-push-epoch") return epochStr;
      if (lc === "content-type") return "application/vnd.exact.x3rs+stream";
      return null;
    },
  },
  body: {
    getReader() {
      let sent = false;
      return {
        async read() {
          if (!sent) { sent = true; return { value: new Uint8Array(bytes), done: false }; }
          return { value: undefined, done: true };
        },
        async cancel() {},
        releaseLock() {},
      };
    },
  },
});

const visibleTexts = () => [1, 2, 3].map((idx) => root._x3state.nodes.get(idx).el.textContent);
const assertEq = (label, got, want) => {
  if (JSON.stringify(got) !== JSON.stringify(want)) {
    throw new Error(`${label}: got ${JSON.stringify(got)}, want ${JSON.stringify(want)}`);
  }
};

// Phase 1: Initial live push at seq=0.
let pushCalls = 0;
let stopResolve = null;
const phase1Done = new Promise((r) => { stopResolve = r; });
const sub1 = subscribeRemotePush(root, "/api/stream", {
  ...opts,
  fetch: async () => {
    pushCalls++;
    if (pushCalls === 1) return mkStreamRes(fx.phase1, fx.epoch);
    stopResolve();
    return new Promise(() => {});
  },
  setTimer: (fn, ms) => { if (ms < 5000) queueMicrotask(fn); return 1; },
  clearTimer: () => {},
});
await phase1Done;
sub1.cancel();
assertEq("phase1.texts", visibleTexts(), ["A0", "B0", "Act"]);
assertEq("phase1.cursor", [String(root._x3state.pushEpoch), String(root._x3state.skeletonId), String(root._x3state.lastSeq)], [fx.epoch, fx.skelId, "0"]);

// Phase 2: Real button click while client is at lastSeq=0n (must send X-Exact-Last-Seq: "0"!).
let capturedHeaders = null;
let actionDoneResolve = null;
const actionDone = new Promise((r) => { actionDoneResolve = r; });
const ctl = await mountRemoteSurface(root, "/api/init", {
  ...opts,
  fetch: async () => mkStreamRes(fx.phase1, fx.epoch),
  onAction: async (name, digest, meta) => {
    assertEq("phase2.action.name", name, "act_b");
    assertEq("phase2.action.digest", String(digest), fx.digest);
    capturedHeaders = meta.headers;
    queueMicrotask(() => setTimeout(actionDoneResolve, 10));
    return mkStreamRes(fx.phase2, fx.epoch);
  },
});
root._x3state.nodes.get(3).el.dispatch("click", { isTrusted: true });
await actionDone;
ctl.cancel();
assertEq("phase2.header.lastSeq", capturedHeaders["X-Exact-Last-Seq"], "0");
assertEq("phase2.header.epoch", capturedHeaders["X-Exact-Push-Epoch"], fx.epoch);
assertEq("phase2.header.skel", capturedHeaders["X-Exact-Skeleton-Id"], fx.skelId);
assertEq("phase2.texts", visibleTexts(), ["A1", "B2", "Act"]);
assertEq("phase2.cursor", [String(root._x3state.pushEpoch), String(root._x3state.skeletonId), String(root._x3state.lastSeq)], [fx.epoch, fx.skelId, "2"]);

// Phase 3: Cold reconnect after server reverts slot_a="A0" (seq=3).
let push3Calls = 0;
let p3Resolve = null;
const phase3Done = new Promise((r) => { p3Resolve = r; });
const sub3 = subscribeRemotePush(root, "/api/stream", {
  ...opts,
  fetch: async () => {
    push3Calls++;
    if (push3Calls === 1) return mkStreamRes(fx.phase3, fx.epoch);
    p3Resolve();
    return new Promise(() => {});
  },
  setTimer: (fn, ms) => { if (ms < 5000) queueMicrotask(fn); return 1; },
  clearTimer: () => {},
});
await phase3Done;
sub3.cancel();
assertEq("phase3.texts", visibleTexts(), ["A0", "B2", "Act"]);
assertEq("phase3.cursor", [String(root._x3state.pushEpoch), String(root._x3state.skeletonId), String(root._x3state.lastSeq)], [fx.epoch, fx.skelId, "3"]);

// Phase 4: Web mountRemoteSurface finite streams MUST fail atomically on bad Done, bad SlotDelta,
// and missing Done (truncated EOF) without mutating DOM, skeletonId, pushEpoch, or lastSeq!
for (const [label, bytes, wantErr] of [
  ["badDone", fx.badDone, "InvalidTag"],
  ["badDelta", fx.badDelta, "InvalidTag"],
  ["truncated", fx.truncated, "Truncated"],
]) {
  let err = "";
  let reloadCall = 0;
  const ctl4 = await mountRemoteSurface(root, "/api/init", {
    ...opts,
    fetch: async (url) => {
      reloadCall++;
      if (reloadCall === 1) return mkStreamRes(fx.phase3, fx.epoch);
      return mkStreamRes(bytes, "77777");
    },
  });
  try {
    await ctl4.reload("/api/bad");
  } catch (e) {
    err = e.message;
  }
  ctl4.cancel();
  assertEq(`phase4.${label}.err`, err, wantErr);
  assertEq(`phase4.${label}.texts`, visibleTexts(), ["A0", "B2", "Act"]);
  assertEq(`phase4.${label}.cursor`, [String(root._x3state.pushEpoch), String(root._x3state.skeletonId), String(root._x3state.lastSeq)], [fx.epoch, fx.skelId, "3"]);
}
console.log("REPLAY_OK");
"##;
    let out = Command::new("node")
        .args(["--input-type=module", "-e", script])
        .current_dir(p)
        .output()
        .expect("node must run cross-host replay parity test");
    assert!(
        out.status.success(),
        "Cross-host replay parity test failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
}
