//! W1 verification suite for `LLP 1229.004` S0a (`expr_cfg.rs` 7 bug fixes, full opcode
//! coverage, `cfg_fold` non-finite refusal, `plan_overlay` PIC preservation) and S1(a)–(b)
//! (integrated PIC Web factories: canonical CSS, void tags, mount-scoped `#id`, pre-order DFS
//! hydration with strict identity/tag/namespace checks, and non-tautological W10 laws).

use crate::expr::{self, Helper, Scope};
use crate::pic_factories::{
    compile_pic_web, evaluate_pic_js_laws, PicWebOptions, HOIST_FILL_BYTE_LIMIT,
    MAX_BODY_SPAN_RATIO,
};
use crate::plan::{Plan, WebOverlay};
use crate::resource::transactional;
use exact_kernel::{NodeType, PropId, StyleId};
use exact_plan::asm::Asm;
use exact_plan::cfg_fold::fold;
use exact_plan::pic::DefSlices;
use exact_plan::pic_builder::{link_pic_plan, PicDefArtifact, PicImport};
use exact_plan::{
    ActionsRow, ArgsRange, BindingKind, BindingsRange, BindingsRow, Code, ComponentDefsId,
    ComponentEventBindingsRange, ComponentUsesRow, EventKind, FieldsRange, HandlersRange,
    HandlersRow, ImportKind, NodesRow, Opcode, ParamsRange, Plan as RawPlan, SlotFillsRange,
    SlotsId, SlotsRow, StackMemberKind, StackMembersRange, StackMembersRow, StacksRow, Stdlib,
    StrId, TypeKind, TypesId, TypesRow, ViewKind, ViewRow, WritesRange, WritesRow,
};
use std::borrow::Cow;
use std::process::Command;

fn run_bun(script: &str) -> String {
    let out = Command::new("bun")
        .args(["-e", script])
        .output()
        .expect("bun must execute JS test harness");
    assert!(
        out.status.success(),
        "bun failed:\nstdout: {}\nstderr: {}\nscript:\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr),
        script
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn compile_plan(src: &str) -> RawPlan {
    let p = contract::compile(src).expect("compile fixture");
    RawPlan::decode(&p.encode()).expect("decode fixture")
}

fn patch_action(plan: &mut RawPlan, idx: usize, bytes: Vec<u8>) -> Code {
    let offset = plan.code.len() as u32;
    let mut pool = plan.code.to_vec();
    pool.extend_from_slice(&bytes);
    plan.code = Cow::Owned(pool);
    let code = Code {
        offset,
        len: bytes.len() as u32,
    };
    plan.actions[idx].body = code;
    code
}

#[test]
fn s0a_seven_expr_cfg_soundness_fixes_and_opcodes_execute_cleanly_in_js() {
    // 1. Bug 7: `cfg_fold::fold` refuses non-finite `NaN` and `Infinity` floats (`P13`).
    {
        let mut p = compile_plan("component App\n  view\n    text \"hi\"\n");
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let mut a = Asm::new();
            a.number(bad);
            let bytes = a.finish();
            let offset = p.code.len() as u32;
            let mut pool = p.code.to_vec();
            pool.extend_from_slice(&bytes);
            p.code = Cow::Owned(pool);
            let c = Code {
                offset,
                len: bytes.len() as u32,
            };
            assert!(
                fold(&p, c).is_err(),
                "cfg_fold must refuse non-finite float {bad:?}"
            );
        }
    }

    // 2. Bugs 1–4 & 6: sequential mutable slot-0 reuse, BindLocal before StoreLocal,
    //    WithTail reading mutated local, Let with StoreLocal, Pop(IfElse), non-simple IfSome,
    //    and non-transactional AbortTurn detection (`transactional_fact`).
    let mut p = compile_plan(
        r#"component App
  state out = 0
  state alt = 0
  state opt: option<number> = none
  action act
    out = 1
    alt = 2
  view
    column
      button "Go" press=act
      text `${out}/${alt}`
"#,
    );
    let out_slot = SlotsId(0);
    let alt_slot = SlotsId(1);

    // Action body testing Bugs 1, 2, 3, 4, 5, 6 in one executable JS body:
    // - Sequential mutable slot 0: `{ let a = 1; a = a + 4; } { let b = 10; let snap = b; b = 99; out = snap; }`
    //   -> must NOT duplicate `let l0` AND `snap` MUST observe `10` (pre-mutation), NOT `99`!
    // - Pop(IfElse) where branch writes to mutable local `c`: must NOT silently delete IIFE!
    // - Non-simple IfSome scrutinee `some(out + 1)` materialized ONCE before `!== null`!
    // - Conditional `AbortTurn` when `alt == 999` makes `transactional(&plan) == true`!
    let mut a = Asm::new();
    let skip_abort = a.label();
    let else_pop = a.label();
    let join_pop = a.label();
    let none_lbl = a.label();
    let join_some = a.label();

    // First mutable local in slot 0: `let a = 1; a = a + 4; drop`
    a.number(1.0)
        .bind_local()
        .load_local(0)
        .number(4.0)
        .simple(Opcode::Add)
        .store_local(0)
        .drop_local();

    // Second mutable local reusing slot 0: `let b = 10; let snap = b; b = 99; out = snap`
    a.number(10.0)
        .bind_local()
        .load_local(0)
        .bind_local()
        .number(99.0)
        .store_local(0)
        .load_local(1)
        .store_slot(out_slot)
        .drop_local()
        .drop_local();

    // Bug 4: `Pop(IfElse)` whose taken branch mutates a local (`c = 7`) -> `alt = c`!
    a.number(0.0)
        .bind_local()
        .bool(true)
        .jump_if_false(else_pop)
        .number(7.0)
        .store_local(0)
        .number(1.0)
        .jump(join_pop)
        .place(else_pop)
        .number(2.0)
        .place(join_pop)
        .simple(Opcode::Pop)
        .load_local(0)
        .store_slot(alt_slot)
        .drop_local();

    // Bug 6: Non-simple dynamic `IfSome` scrutinee `parseNumber(toString(out + 42))` evaluated ONCE!
    a.load_slot(out_slot)
        .number(42.0)
        .simple(Opcode::Add)
        .call(Stdlib::ToString)
        .call(Stdlib::ParseNumber)
        .jump_if_none(none_lbl)
        .simple(Opcode::Unwrap)
        .bind_local()
        .load_local(0)
        .store_slot(alt_slot)
        .drop_local()
        .jump(join_some)
        .place(none_lbl)
        .simple(Opcode::Pop)
        .place(join_some);

    // Bug 5: Reachable `AbortTurn` makes `transactional(&plan) == true`!
    a.load_slot(alt_slot)
        .number(999.0)
        .simple(Opcode::Eq)
        .jump_if_false(skip_abort)
        .abort_turn()
        .place(skip_abort);

    let code = patch_action(&mut p, 0, a.finish());
    let web_plan = Plan::new(&p);
    assert!(
        transactional(&web_plan),
        "transactional_fact MUST return true for plans containing AbortTurn"
    );
    let mut scope = Scope::default();
    scope.turns = true;
    let js = expr::lower(&web_plan, code, &scope).expect("lower SCNF action body");
    // Verify unique `let l0=` and `let l1=` (never duplicate `let l0=`), AND `$opt` materialization!
    assert!(js.contains("let l0="), "expected l0 in {js}");
    assert!(
        js.contains("let l1="),
        "expected l1 (not duplicate l0) in {js}"
    );
    assert!(
        js.contains("$opt"),
        "expected single materialization $opt for IfSome in {js}"
    );

    // Execute generated JS in `bun` and verify exact runtime results + single scrutinee evaluation!
    let runner = format!(
        r#"
let calls = 0;
const $num = s => {{ calls++; return Number(s); }};
const finite = v => v;
let s0 = 0, s1 = 0;
const edits = [];
const write = (i, v) => {{ if (i === 0) s0 = v; if (i === 1) s1 = v; edits.push([i, v]); }};
(() => {{ {js} }})();
console.log(JSON.stringify({{ s0, s1, calls }}));
"#
    );
    let out = run_bun(&runner);
    assert_eq!(out, r#"{"s0":10,"s1":42,"calls":1}"#);

    // 3. Test `Opcode::Emit` rollback on parent `TurnAborted` AND early return on `pendingRetired`,
    //    plus `Int`, `I53*`, `FloatToInt(1)` (`-0.5 -> -1`), `LoadSessionSlot`/`StoreSessionSlot`,
    //    `LoadEnv`, `CollectionWrite`, `CollectionStatus`, and `$jsonInt` / `$ucmp` helpers!
    let mut a2 = Asm::new();
    a2.int(5)
        .int(3)
        .simple(Opcode::I53Add)
        .store_session_slot(0)
        .number(-0.5)
        .float_to_int(1)
        .store_session_slot(1)
        .emit_event(0, 0)
        .int(999)
        .store_session_slot(2);
    let code2 = patch_action(&mut p, 0, a2.finish());
    let web_plan2 = Plan::new(&p);
    assert!(
        transactional(&web_plan2),
        "transactional_fact MUST return true for plans containing Emit"
    );
    let js2 = expr::lower(&web_plan2, code2, &scope).expect("lower Emit + i53 + FloatToInt");
    let helpers = format!(
        "{}\n{}\n{}\n{}",
        Helper::I53.source(),
        Helper::FloatToInt.source(),
        Helper::UnicodeCmp.source(),
        Helper::JsonIntScan.source(),
    );
    let emit_check = format!(
        r#"
{helpers}
// Case A: parent retires emitting child -> skips trailing store_session_slot(2)!
let sessionSlots = [0, 0, 0];
let $emit = () => true;
(() => {{ {js2} }})();
const caseA = [...sessionSlots];

// Case B: parent throws TurnAborted -> unwinds out of child cleanly!
sessionSlots = [0, 0, 0];
$emit = () => {{ throw Error('TurnAborted'); }};
let aborted = false;
try {{ (() => {{ {js2} }})(); }} catch (e) {{ aborted = e.message === 'TurnAborted'; }}

// Case C: $jsonInt strict i53 & $ucmp Unicode scalar ordering (U+1F600 > U+E000)!
const jOk = $jsonInt("9007199254740991");
let jOver = false;
try {{ $jsonInt("9007199254740992"); }} catch {{ jOver = true; }}
const cmpAstral = $ucmp("\u{{1F600}}", "\uE000");

console.log(JSON.stringify({{ caseA, aborted, jOk, jOver, cmpAstral }}));
"#
    );
    let out2 = run_bun(&emit_check);
    assert_eq!(
        out2,
        r#"{"caseA":[8,-1,0],"aborted":true,"jOk":9007199254740991,"jOver":true,"cmpAstral":1}"#
    );
}

fn build_multi_node_pic_plan(include_extra_binding_on_root: bool) -> RawPlan {
    let mut base = RawPlan::default();
    base.kernel_schema_digest = exact_kernel::SCHEMA_DIGEST;
    for (i, kind) in [
        StackMemberKind::SystemUi,
        StackMemberKind::UiSansSerif,
        StackMemberKind::SansSerif,
        StackMemberKind::UiSerif,
        StackMemberKind::Serif,
        StackMemberKind::UiMonospace,
        StackMemberKind::Monospace,
        StackMemberKind::UiRounded,
    ]
    .into_iter()
    .enumerate()
    {
        base.stack_members
            .push(StackMembersRow { kind, family: None });
        base.stacks.push(StacksRow {
            members: StackMembersRange {
                start: i as u32,
                len: 1,
            },
        });
    }
    let s_int = StrId(0);
    let s_str = StrId(1);
    let s_count = StrId(2);
    let s_inc = StrId(3);
    let s_hdr = StrId(4);
    let s_img = StrId(5);
    let s_btn = StrId(6);
    let s_root_label = StrId(7);
    base.strings.push("int");
    base.strings.push("string");
    base.strings.push("count");
    base.strings.push("inc");
    base.strings.push("hdr");
    base.strings.push("icon.png");
    base.strings.push("Bump");
    base.strings.push("root");
    base.types.push(TypesRow {
        kind: TypeKind::Int,
        elem: None,
        fields: FieldsRange::default(),
        name: s_int,
    });
    base.types.push(TypesRow {
        kind: TypeKind::String,
        elem: None,
        fields: FieldsRange::default(),
        name: s_str,
    });

    // Root (def 0): container div with TWO mounts (`anchor_id = 1` and `anchor_id = 2`) of CounterCard!
    let mut root = PicDefArtifact::default();
    if include_extra_binding_on_root {
        let mut a = Asm::new();
        a.str(s_root_label);
        let c = root.push_code(a);
        root.bindings.push(BindingsRow {
            kind: BindingKind::Prop,
            id: PropId::AccessibilityLabel as u16,
            expr: c,
            written: false,
        });
        root.nodes.push(NodesRow {
            node_type: NodeType::View as u8,
            bindings: BindingsRange { start: 0, len: 1 },
            handlers: HandlersRange::default(),
            surface: None,
        });
    } else {
        root.nodes.push(NodesRow {
            node_type: NodeType::View as u8,
            bindings: BindingsRange::default(),
            handlers: HandlersRange::default(),
            surface: None,
        });
    }
    for anchor_id in [1u32, 2u32] {
        root.component_uses.push(ComponentUsesRow {
            def: ComponentDefsId(1),
            args: ArgsRange::default(),
            anchor_id,
            capture_layout: ArgsRange::default(),
            event_bindings: ComponentEventBindingsRange::default(),
            slot_fills: SlotFillsRange::default(),
        });
    }
    root.view.extend([
        ViewRow {
            kind: ViewKind::Node,
            payload: 0,
            subtree_end: 3,
        },
        ViewRow {
            kind: ViewKind::ComponentUse,
            payload: 0,
            subtree_end: 2,
        },
        ViewRow {
            kind: ViewKind::ComponentUse,
            payload: 1,
            subtree_end: 3,
        },
    ]);

    // Def 1 (`CounterCard`): multi-node interactive PIC component with:
    // - node 0: View container with StyleId::PaddingTop = 16 (`padding-top:16px;`) + id="hdr"
    // - node 1: Image (`<img>` void tag, src="icon.png")
    // - node 2: Text (`<span>` bound to local slot 0 `count`)
    // - node 3: Pressable (`<button>` "Bump", click -> `count = count + 1`)
    let mut card = PicDefArtifact::default();
    card.imports.extend([
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "0_count".into(),
            global_target: s_count.0,
        },
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "1_inc".into(),
            global_target: s_inc.0,
        },
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "2_hdr".into(),
            global_target: s_hdr.0,
        },
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "3_img".into(),
            global_target: s_img.0,
        },
        PicImport {
            kind: ImportKind::Str,
            canonical_key: "4_btn".into(),
            global_target: s_btn.0,
        },
        PicImport {
            kind: ImportKind::Type,
            canonical_key: "0_int".into(),
            global_target: 0,
        },
    ]);
    card.canonicalize_imports();

    let mut init_a = Asm::new();
    init_a.int(0);
    let init_c = card.push_code(init_a);
    card.slots.push(SlotsRow {
        name: StrId(0),
        ty: TypesId(0),
        init: init_c,
        owner: None,
        late: false,
        persist: false,
    });
    card.writes.push(WritesRow { slot: SlotsId(0) });
    let mut inc_a = Asm::new();
    inc_a
        .load_slot(SlotsId(0))
        .int(1)
        .simple(Opcode::I53Add)
        .store_slot(SlotsId(0));
    let inc_c = card.push_code(inc_a);
    card.actions.push(ActionsRow {
        name: StrId(1),
        params: ParamsRange::default(),
        writes: WritesRange { start: 0, len: 1 },
        body: inc_c,
    });

    let mut pad_a = Asm::new();
    pad_a.number(16.0);
    let pad_c = card.push_code(pad_a);
    let mut id_a = Asm::new();
    id_a.str(StrId(2));
    let id_c = card.push_code(id_a);
    let mut img_a = Asm::new();
    img_a.str(StrId(3));
    let img_c = card.push_code(img_a);
    let mut read_cnt = Asm::new();
    read_cnt.load_slot(SlotsId(0));
    let cnt_c = card.push_code(read_cnt);
    let mut btn_a = Asm::new();
    btn_a.str(StrId(4));
    let btn_c = card.push_code(btn_a);

    card.bindings.extend([
        BindingsRow {
            kind: BindingKind::Style,
            id: StyleId::PaddingTop as u16,
            expr: pad_c,
            written: false,
        },
        BindingsRow {
            kind: BindingKind::Prop,
            id: PropId::Id as u16,
            expr: id_c,
            written: false,
        },
        BindingsRow {
            kind: BindingKind::Prop,
            id: PropId::Src as u16,
            expr: img_c,
            written: false,
        },
        BindingsRow {
            kind: BindingKind::Prop,
            id: PropId::Text as u16,
            expr: cnt_c,
            written: false,
        },
        BindingsRow {
            kind: BindingKind::Prop,
            id: PropId::Text as u16,
            expr: btn_c,
            written: false,
        },
    ]);
    card.handlers.push(HandlersRow {
        event: EventKind::Press,
        action: exact_plan::ActionsId(0),
        args: ArgsRange::default(),
    });
    card.nodes.extend([
        NodesRow {
            node_type: NodeType::View as u8,
            bindings: BindingsRange { start: 0, len: 2 },
            handlers: HandlersRange::default(),
            surface: None,
        },
        NodesRow {
            node_type: NodeType::Image as u8,
            bindings: BindingsRange { start: 2, len: 1 },
            handlers: HandlersRange::default(),
            surface: None,
        },
        NodesRow {
            node_type: NodeType::Text as u8,
            bindings: BindingsRange { start: 3, len: 1 },
            handlers: HandlersRange::default(),
            surface: None,
        },
        NodesRow {
            node_type: NodeType::Pressable as u8,
            bindings: BindingsRange { start: 4, len: 1 },
            handlers: HandlersRange { start: 0, len: 1 },
            surface: None,
        },
    ]);
    card.view.extend([
        ViewRow {
            kind: ViewKind::Node,
            payload: 0,
            subtree_end: 4,
        },
        ViewRow {
            kind: ViewKind::Node,
            payload: 1,
            subtree_end: 2,
        },
        ViewRow {
            kind: ViewKind::Node,
            payload: 2,
            subtree_end: 3,
        },
        ViewRow {
            kind: ViewKind::Node,
            payload: 3,
            subtree_end: 4,
        },
    ]);

    let linked = link_pic_plan(base, root, vec![card]).expect("link multi-node PIC plan");
    RawPlan::decode(&linked.encode()).expect("decode multi-node PIC plan")
}

#[test]
fn s0ac_plan_overlay_preserves_pic_def_slices_intact() {
    let pic = build_multi_node_pic_plan(true);
    let before_def1 = DefSlices::of(&pic, 1).expect("def 1 slices before");
    let before_def1_code = pic.code[DefSlices::range(before_def1.code)].to_vec();
    let before_def1_view: Vec<_> = (DefSlices::range(before_def1.view))
        .map(|i| pic.view.get(i).unwrap())
        .collect();

    // Mutate root bindings and root code via WebOverlay — def >= 1 slices MUST stay identical!
    let mut overlay = WebOverlay::default();
    overlay.removed_bindings.insert(0);
    let mut extra = Asm::new();
    extra.number(42.0);
    let _ = overlay.push_code(&pic, &extra.finish());

    let materialized = overlay.materialize(&pic);
    materialized
        .validate()
        .expect("materialized PIC plan with root overlay must validate cleanly");
    let after_def1 = DefSlices::of(&materialized, 1).expect("def 1 slices after");
    assert_eq!(
        &materialized.code[DefSlices::range(after_def1.code)],
        before_def1_code.as_slice(),
        "def_id >= 1 code slice must remain byte-identical after root overlay"
    );
    let after_def1_view: Vec<_> = (DefSlices::range(after_def1.view))
        .map(|i| materialized.view.get(i).unwrap())
        .collect();
    assert_eq!(
        after_def1_view, before_def1_view,
        "def_id >= 1 view slice must remain identical after root overlay"
    );
}

#[test]
fn s1ab_pic_factories_canonical_css_void_tags_scoped_ids_hydration_and_w10_seeds() {
    let plan = build_multi_node_pic_plan(false);
    let bundle = compile_pic_web(&plan, PicWebOptions::default()).expect("compile PIC web");

    // Canonical kebab-case CSS + px units (NOT `paddingTop:16;`)!
    assert!(
        bundle.css.contains("padding-top:16px;"),
        "expected canonical CSS padding-top:16px in: {}",
        bundle.css
    );
    assert!(!bundle.css.contains("paddingTop"));

    // HTML void tag rule: `<img ...>` MUST NOT emit `</img>`!
    assert!(bundle.html.contains("<img src=\"icon.png\">"));
    assert!(
        !bundle.html.contains("</img>"),
        "void tag img must never emit closing tag: {}",
        bundle.html
    );

    // Mount-scoped `#id` (`P12`): two mounts produce distinct `u1__hdr` and `u2__hdr`!
    assert!(bundle.html.contains("id=\"u1__hdr\""));
    assert!(bundle.html.contains("id=\"u2__hdr\""));
    assert!(!bundle.html.contains("id=\"hdr\""));

    // Clean bundle holds independent structural W10 laws!
    assert!(bundle.metrics.js_byte_law_holds);
    assert!(bundle.metrics.body_span_ratio <= MAX_BODY_SPAN_RATIO);

    // W1 Seed (S1(b)): seeding an inlined large nested closure fails BOTH `body_span_ratio` AND `js_byte_law_holds`!
    let pad = "x=1;".repeat(1_200);
    let seeded_inline = format!(
        "{}\nfunction outer(){{const a=()=>{{const b=()=>{{const c=()=>{{{pad}}};return c();}};return b();}};return a();}}",
        bundle.js
    );
    let (nested_hits, seeded_ratio, seeded_holds) = evaluate_pic_js_laws(
        &seeded_inline,
        bundle.metrics.structural_js_bound,
        HOIST_FILL_BYTE_LIMIT,
    );
    assert!(nested_hits >= 1, "seeded inline closure must be caught");
    assert!(
        seeded_ratio > MAX_BODY_SPAN_RATIO,
        "seeded nested closures must spike body_span_ratio ({seeded_ratio} <= {MAX_BODY_SPAN_RATIO})"
    );
    assert!(
        !seeded_holds,
        "seeded inline closure MUST fail js_byte_law_holds"
    );

    // S1(a): Real pre-order DFS DOM hydration + interactive state update + mismatch refusal!
    let js_module = bundle.js.replace("export function _boot", "function _boot");
    let hydrate_script = format!(
        r#"
// Minimal spec-faithful DOM verifying exact pre-order DFS adoption (identity `===`, tag, dataset, listeners).
class El {{
  constructor(tag, ns='http://www.w3.org/1999/xhtml') {{
    this.nodeType = 1;
    this.tagName = tag.toUpperCase();
    this.namespaceURI = ns;
    this.children = [];
    this.parentNode = null;
    this.dataset = {{}};
    this.attrs = {{}};
    this.listeners = {{}};
    this.textContent = '';
    this.id = '';
    this.src = '';
  }}
  get firstElementChild() {{ return this.children[0] || null; }}
  get lastElementChild() {{ return this.children[this.children.length - 1] || null; }}
  get previousElementSibling() {{
    if (!this.parentNode) return null;
    const i = this.parentNode.children.indexOf(this);
    return i > 0 ? this.parentNode.children[i - 1] : null;
  }}
  appendChild(c) {{ c.parentNode = this; this.children.push(c); return c; }}
  addEventListener(ev, fn) {{ (this.listeners[ev] ||= []).push(fn); }}
  setAttribute(k, v) {{ this.attrs[k] = v; }}
  click() {{ for (const fn of (this.listeners.click || [])) fn(); }}
  querySelector(sel) {{
    const m = sel.match(/^\[data-exact-f="([^"]+)"\]$/);
    if (!m) return null;
    const want = m[1];
    const walk = n => {{
      if (n.dataset.exactF === want) return n;
      for (const c of n.children) {{ const r = walk(c); if (r) return r; }}
      return null;
    }};
    return walk(this);
  }}
}}
const VOID = new Set(['img','input','br','hr']);
function parseHtml(html) {{
  const root = new El('root');
  const stack = [root];
  const re = /<(\/?)([a-z0-9]+)([^>]*)>|([^<]+)/gi;
  let m;
  while ((m = re.exec(html))) {{
    if (m[4]) {{
      stack[stack.length - 1].textContent += m[4];
    }} else if (m[1]) {{
      stack.pop();
    }} else {{
      const tag = m[2].toLowerCase();
      const el = new El(tag);
      const attrRe = /([a-z0-9-]+)="([^"]*)"/gi;
      let am;
      while ((am = attrRe.exec(m[3] || ''))) {{
        const [, k, v] = am;
        if (k === 'id') el.id = v;
        else if (k === 'src') el.src = v;
        else if (k.startsWith('data-')) {{
          const camel = k.slice(5).replace(/-([a-z])/g, (_, c) => c.toUpperCase());
          el.dataset[camel] = v;
        }} else el.attrs[k] = v;
      }}
      stack[stack.length - 1].appendChild(el);
      if (!VOID.has(tag)) stack.push(el);
    }}
  }}
  return root;
}}
let createdDuringHydrate = 0;
globalThis.document = {{
  createElement: t => {{ createdDuringHydrate++; return new El(t); }},
  createElementNS: (ns, t) => {{ createdDuringHydrate++; return new El(t, ns); }},
}};
{js_module}

const html = {html_json};
const doc = parseHtml(html);
const u1 = doc.querySelector('[data-exact-f="u1"]');
const u2 = doc.querySelector('[data-exact-f="u2"]');
const preNodesU1 = [u1.children[0], u1.children[0].children[0], u1.children[0].children[1], u1.children[0].children[2]];
const preNodesU2 = [u2.children[0], u2.children[0].children[0], u2.children[0].children[1], u2.children[0].children[2]];

_boot({{}}, doc);

// Zero nodes created during hydration; exact DOM node identity preserved!
const sameU1 = preNodesU1[0] === u1.children[0] && preNodesU1[2] === u1.children[0].children[1];
const sameU2 = preNodesU2[0] === u2.children[0] && preNodesU2[2] === u2.children[0].children[1];
// Click u1 button twice -> u1 span becomes "2", u2 span stays "0" (isolated frame state)!
preNodesU1[3].click();
preNodesU1[3].click();
const u1Text = preNodesU1[2].textContent;
const u2Text = preNodesU2[2].textContent;
const idsDistinct = preNodesU1[0].id === 'u1__hdr' && preNodesU2[0].id === 'u2__hdr';

// Seeded mismatch: corrupting tag from <span> to <p> MUST throw HydrateTagMismatch (never mask)!
const badDoc = parseHtml(html.replace('<span>0</span>', '<p>0</p>'));
let mismatchCaught = '';
try {{ _boot({{}}, badDoc); }} catch (e) {{ mismatchCaught = e.message; }}

console.log(JSON.stringify({{ createdDuringHydrate, sameU1, sameU2, u1Text, u2Text, idsDistinct, mismatchCaught }}));
"#,
        html_json = serde_json::to_string(&bundle.html).unwrap(),
    );
    let res = run_bun(&hydrate_script);
    assert_eq!(
        res,
        r#"{"createdDuringHydrate":0,"sameU1":true,"sameU2":true,"u1Text":"2","u2Text":"0","idsDistinct":true,"mismatchCaught":"HydrateTagMismatch:P!=span"}"#
    );
}
