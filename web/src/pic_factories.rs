//! Format-7 PIC Web emitter: memoized static HTML, canonical scoped CSS,
//! pre-order DFS hydration with strict tag/namespace/identity adoption, and
//! compiled-once top-level sibling ES factories (`LLP 1228.002` D3.2, `LLP 1229.004` D1.3).
//!
//! Zero cost on non-PIC plans (such as `apps/hello`, which holds `286 B` raw / `118 B` Brotli).

#[path = "pic_factories_expr.rs"]
mod expr;

use exact_kernel::{NodeType, PropId, StyleId};
use exact_plan::bytes::Reader;
use exact_plan::pic::{build_imports_index, DefImportsTable, DefSlices};
use exact_plan::{BindingKind, Code, EventKind, ImportKind, Opcode, Plan, StrId, ViewKind};
use expr::{
    format_pic_css_decl, is_void_tag, lower_pic_action_js, lower_pic_expr_js, scope_dom_id,
};
pub use expr::{scan_js_fn_spans, structural_js_byte_bound};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::rc::Rc;

/// Duplicated HTML byte threshold above which interactive routes switch static PIC
/// component uses to shared compiled-once ES factories (`LLP 1228.002` D3.2).
pub const HTML_EXPAND_BYTE_LIMIT: usize = 32 * 1024;

/// Byte threshold above which `SlotFill` closures are hoisted to sibling top-level
/// ES functions (`LLP 1227.003` D4: `nested_closures_ge_4096_bytes == 0`).
pub const HOIST_FILL_BYTE_LIMIT: usize = 4_096;

/// Maximum ratio of summed function/`=>` body spans to total JS chunk bytes (`LLP 1227.003` D4).
pub const MAX_BODY_SPAN_RATIO: f64 = 2.25;

/// Optional small-tuple specialization allowance per unique literal tuple (`LLP 1227.003` D4).
pub const SMALL_TUPLE_BYTE_LIMIT: usize = 512;

/// Pay-per-use client JS pre-order DFS hydration cursor helper linked ONLY when interactive
/// PIC uses exist (`LLP 1229.004` D1.3 / S1(a)):
/// - `_a(root)` collects element nodes in exact pre-order DFS matching the ViewRow emitter;
/// - `_e(cur, tag, d, ns)` strictly adopts when `cur` is present, throwing loudly on any
///   exhaustion, tag mismatch, namespace mismatch, or `data-exact-d` identity mismatch;
/// - `_id(f, raw)` derives mount-scoped `#id`s (`P12`) matching static HTML.
const PIC_FRAME_RUNTIME_JS: &str = concat!(
    "function _a(r){var q=[],st=[];if(r){for(var c=r.lastElementChild;c;c=c.previousElementSibling)st.push(c);}",
    "while(st.length){var x=st.pop();if(x&&x.nodeType===1){q.push(x);for(var k=x.lastElementChild;k;k=k.previousElementSibling)st.push(k);}}",
    "var i=0;return{n:function(t,d,ns){if(i>=q.length)throw Error('HydrateExhausted:'+t);",
    "var e=q[i++];if(e.tagName.toLowerCase()!==t.toLowerCase())throw Error('HydrateTagMismatch:'+e.tagName+'!='+t);",
    "if(ns&&e.namespaceURI!==ns)throw Error('HydrateNsMismatch:'+e.namespaceURI+'!='+ns);",
    "if(d&&e.dataset.exactD!==d)throw Error('HydrateIdMismatch:'+e.dataset.exactD+'!='+d);return e;}};}",
    "function _e(c,t,d,ns){if(c)return c.n(t,d,ns);var n=ns?document.createElementNS(ns,t):document.createElement(t);if(d)n.dataset.exactD=d;return n;}",
    "function _t(n,v){var s=String(v??'');if(n.textContent!==s)n.textContent=s;}",
    "function _id(f,r){return f?f.replace(/[^A-Za-z0-9]/g,'_')+'__'+r:r;}",
);

/// Configuration knobs for [`compile_pic_web`].
#[derive(Clone, Copy, Debug)]
pub struct PicWebOptions {
    pub expand_byte_limit: usize,
    pub hoist_fill_byte_limit: usize,
    pub force_interactive_route: bool,
}

impl Default for PicWebOptions {
    fn default() -> Self {
        Self {
            expand_byte_limit: HTML_EXPAND_BYTE_LIMIT,
            hoist_fill_byte_limit: HOIST_FILL_BYTE_LIMIT,
            force_interactive_route: false,
        }
    }
}

/// Deterministic work, size, and static-law metrics for `W10` scaling gates
/// (`LLP 1228.002` S3, `LLP 1229.004` D1.3).
#[derive(Clone, Debug, Default)]
pub struct PicWebMetrics {
    pub work_ops: usize,
    pub memo_hits: usize,
    pub memo_misses: usize,
    pub defs_emitted: usize,
    pub uses_emitted: usize,
    pub html_bytes: usize,
    pub css_bytes: usize,
    pub js_bytes: usize,
    pub shared_decl_bytes: usize,
    pub arg_and_fill_bytes: usize,
    pub runtime_helper_bytes: usize,
    pub structural_js_bound: usize,
    pub unique_small_tuples: usize,
    pub hoisted_fills: usize,
    pub expanded_html_bound: usize,
    pub nested_closures_ge_4096_bytes: usize,
    pub body_span_ratio: f64,
    pub js_byte_law_holds: bool,
}

/// Evaluate independent non-tautological JS size & nesting laws directly against emitted JS text
/// and a plan-derived `structural_bound` (`LLP 1229.004` D1.3 / S1(b)).
pub fn evaluate_pic_js_laws(
    js: &str,
    structural_bound: usize,
    hoist_limit: usize,
) -> (usize, f64, bool) {
    if js.is_empty() {
        return (0, 0.0, true);
    }
    let (nested_violations, total_fn_spans) = scan_js_fn_spans(js, hoist_limit);
    let body_span_ratio = total_fn_spans as f64 / js.len() as f64;
    let holds = js.len() <= structural_bound
        && nested_violations == 0
        && body_span_ratio <= MAX_BODY_SPAN_RATIO;
    (nested_violations, body_span_ratio, holds)
}

/// Output of compiling a Format-7 PIC `Plan` for Web.
#[derive(Clone, Debug, Default)]
pub struct PicWebBundle {
    pub html: String,
    pub css: String,
    pub js: String,
    /// `data_split` hydration payloads keyed strictly by canonical `CanonicalFramePath`
    /// strings (never allocation-order `FrameId`).
    pub data_split: BTreeMap<String, String>,
    pub metrics: PicWebMetrics,
}

#[derive(Clone, Debug, Default)]
struct DefAnalysis {
    is_interactive: bool,
    own_html_bytes: usize,
    expanded_html_bytes: usize,
    use_count: usize,
    has_theme_context: bool,
    has_id_prop: bool,
}

/// Compile a validated Format-7 PIC [`Plan`] into memoized static HTML, canonical deduplicated
/// scoped CSS, and (strictly when needed) compiled-once top-level sibling ES factories.
pub fn compile_pic_web(plan: &Plan, opts: PicWebOptions) -> Result<PicWebBundle, String> {
    if plan.pic_defs.is_empty() {
        return Err("compile_pic_web requires a Format-7 PIC plan (non-empty pic_defs)".into());
    }
    plan.validate()
        .map_err(|e| format!("invalid PIC plan: {e:?}"))?;

    let def_count = plan.pic_defs.len();
    let mut slices = Vec::with_capacity(def_count);
    for d in 0..def_count {
        slices.push(
            DefSlices::of(plan, d as u32)
                .ok_or_else(|| format!("missing PIC slices for def {d}"))?,
        );
    }
    let imports = build_imports_index(plan).map_err(|e| format!("bad PIC imports index: {e:?}"))?;

    let mut work_ops = 0usize;
    let topo = topo_leaves_first(plan, &slices, &imports, &mut work_ops)?;
    let analysis = analyze_defs(plan, &slices, &imports, &topo, &mut work_ops);

    let root_interactive = opts.force_interactive_route || analysis[0].is_interactive;
    let expanded_html_bound = analysis[0].expanded_html_bytes;

    // Decision rule (LLP 1228.002 D3.2):
    // - Zero-JS static pages NEVER emit JS and NEVER hard-refuse on node count; they memoize HTML.
    // - Interactive routes emit compiled-once factories for interactive defs and switch static
    //   reused defs onto shared factories when the saturating expanded byte bound exceeds limit.
    let mut needs_factory = vec![false; def_count];
    if root_interactive {
        let over_expand_limit = expanded_html_bound > opts.expand_byte_limit;
        for d in 1..def_count {
            if analysis[d].is_interactive || (over_expand_limit && analysis[d].use_count > 0) {
                needs_factory[d] = true;
            }
        }
    }

    // Step 1: Emit canonical scoped CSS once per `(def_id, local_node)` across reachable defs.
    let mut css = String::new();
    let mut styled_nodes = BTreeSet::<(u32, u32)>::new();
    for &d in &topo {
        emit_def_css(
            plan,
            d as u32,
            &slices[d],
            &imports[d],
            &mut css,
            &mut styled_nodes,
            &mut work_ops,
        );
    }

    // Step 2: Memoized static HTML walk from Root (`def_id == 0`), prerendering interactive
    // factory subtrees inside `[data-exact-f="..."]` so `_boot` hydrates every DOM node in
    // exact pre-order DFS order!
    let mut html_ctx = HtmlEmitCtx {
        plan,
        slices: &slices,
        imports: &imports,
        analysis: &analysis,
        needs_factory: &needs_factory,
        styled_nodes: &styled_nodes,
        memo: HashMap::new(),
        data_split: BTreeMap::new(),
        memo_hits: 0,
        memo_misses: 0,
        work_ops: &mut work_ops,
    };
    let html = html_ctx.emit_def_html(0, &[], &BTreeMap::new(), "", true);
    let memo_hits = html_ctx.memo_hits;
    let memo_misses = html_ctx.memo_misses;
    let data_split = html_ctx.data_split;

    // Step 3: Emit compiled-once top-level sibling ES factories ONLY when any def needs one.
    let mut js = String::new();
    let mut defs_emitted = 0usize;
    let mut uses_emitted = 0usize;
    let mut shared_decl_bytes = 0usize;
    let mut arg_and_fill_bytes = 0usize;
    let mut literal_arg_bytes = 0usize;
    let mut runtime_helper_bytes = 0usize;
    let mut hoisted_fills = 0usize;
    let mut hoisted_fns = Vec::<String>::new();

    let any_factory = needs_factory.iter().skip(1).any(|&f| f);
    if any_factory {
        js.push_str(PIC_FRAME_RUNTIME_JS);
        js.push('\n');
        runtime_helper_bytes = PIC_FRAME_RUNTIME_JS.len() + 1;

        for d in 1..def_count {
            if !needs_factory[d] {
                continue;
            }
            let fn_src = emit_def_factory(
                plan,
                d as u32,
                &slices,
                &imports,
                &needs_factory,
                &styled_nodes,
                opts.hoist_fill_byte_limit,
                &mut hoisted_fns,
                &mut hoisted_fills,
                &mut uses_emitted,
                &mut arg_and_fill_bytes,
                &mut literal_arg_bytes,
                &mut work_ops,
            );
            shared_decl_bytes += fn_src.len() + 1;
            js.push_str(&fn_src);
            js.push('\n');
            defs_emitted += 1;
        }

        let hoisted_before_root = hoisted_fns.len();
        for h in &hoisted_fns {
            arg_and_fill_bytes += h.len() + 1;
            js.push_str(h);
            js.push('\n');
        }

        let boot = emit_root_boot(
            plan,
            &slices,
            &imports,
            &needs_factory,
            opts.hoist_fill_byte_limit,
            &mut hoisted_fns,
            &mut hoisted_fills,
            &mut uses_emitted,
            &mut arg_and_fill_bytes,
            &mut literal_arg_bytes,
            &mut work_ops,
        );
        for h in hoisted_fns.iter().skip(hoisted_before_root) {
            arg_and_fill_bytes += h.len() + 1;
            js.push_str(h);
            js.push('\n');
        }
        js.push_str(&boot);
        js.push('\n');
        let mut expr_helper_defs = String::new();
        if js.contains("$i53") {
            expr_helper_defs.push_str(crate::expr::Helper::I53.source());
            expr_helper_defs.push('\n');
        }
        if js.contains("$f2i(") {
            expr_helper_defs.push_str(crate::expr::Helper::FloatToInt.source());
            expr_helper_defs.push('\n');
        }
        if js.contains("$ucmp(") {
            expr_helper_defs.push_str(crate::expr::Helper::UnicodeCmp.source());
            expr_helper_defs.push('\n');
        }
        if !expr_helper_defs.is_empty() {
            runtime_helper_bytes += expr_helper_defs.len();
            js.insert_str(PIC_FRAME_RUNTIME_JS.len() + 1, &expr_helper_defs);
        }
    }

    // Independent structural bound & independent JS lexer span scan (`LLP 1229.004` D1.3 / S1(b))!
    let structural_js_bound = structural_js_byte_bound(
        plan,
        &slices,
        &needs_factory,
        uses_emitted,
        literal_arg_bytes,
        runtime_helper_bytes,
    );
    let (nested_closures_ge_4096_bytes, body_span_ratio, js_byte_law_holds) =
        evaluate_pic_js_laws(&js, structural_js_bound, opts.hoist_fill_byte_limit);

    let metrics = PicWebMetrics {
        work_ops,
        memo_hits,
        memo_misses,
        defs_emitted,
        uses_emitted,
        html_bytes: html.len(),
        css_bytes: css.len(),
        js_bytes: js.len(),
        shared_decl_bytes,
        arg_and_fill_bytes,
        runtime_helper_bytes,
        structural_js_bound,
        unique_small_tuples: 0,
        hoisted_fills,
        expanded_html_bound,
        nested_closures_ge_4096_bytes,
        body_span_ratio,
        js_byte_law_holds,
    };

    Ok(PicWebBundle {
        html,
        css,
        js,
        data_split,
        metrics,
    })
}

fn topo_leaves_first(
    plan: &Plan,
    slices: &[DefSlices],
    imports: &[DefImportsTable],
    work_ops: &mut usize,
) -> Result<Vec<usize>, String> {
    let n = slices.len();
    let mut adj: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut out_deg = vec![0usize; n];
    for d in 0..n {
        let mut seen = BTreeSet::new();
        for cu in &plan.component_uses[DefSlices::range(slices[d].component_uses)] {
            *work_ops += 1;
            let child = resolve_use_def(plan, d as u32, cu.def.0, &imports[d])
                .ok_or_else(|| format!("unresolved ComponentUse def in def {d}"))?
                as usize;
            if child < n && seen.insert(child) {
                adj[child].push(d);
                out_deg[d] += 1;
            }
        }
    }
    let mut queue: Vec<usize> = (0..n).filter(|&d| out_deg[d] == 0).collect();
    let mut order = Vec::with_capacity(n);
    while let Some(u) = queue.pop() {
        order.push(u);
        for &parent in &adj[u] {
            out_deg[parent] -= 1;
            if out_deg[parent] == 0 {
                queue.push(parent);
            }
        }
    }
    if order.len() != n {
        return Err("PIC component graph contains a cycle".into());
    }
    Ok(order)
}

fn analyze_defs(
    plan: &Plan,
    slices: &[DefSlices],
    imports: &[DefImportsTable],
    topo: &[usize],
    work_ops: &mut usize,
) -> Vec<DefAnalysis> {
    let n = slices.len();
    let mut out = vec![DefAnalysis::default(); n];

    for &d in topo {
        let s = &slices[d];
        let mut a = DefAnalysis {
            is_interactive: DefSlices::len(s.slots) > 0
                || DefSlices::len(s.handlers) > 0
                || DefSlices::len(s.actions) > 0
                || DefSlices::len(s.resources) > 0
                || DefSlices::len(s.mutations) > 0
                || DefSlices::len(s.timers) > 0
                || DefSlices::len(s.collection_writes) > 0
                || DefSlices::len(s.regions) > 0,
            has_theme_context: DefSlices::len(s.context_providers) > 0,
            ..Default::default()
        };

        for local_n in 0..DefSlices::len(s.nodes) {
            *work_ops += 1;
            let node = plan.nodes.get(s.nodes.0 + local_n).unwrap();
            a.own_html_bytes = a.own_html_bytes.saturating_add(16);
            for local_b in node.bindings.start..(node.bindings.start + node.bindings.len) {
                *work_ops += 1;
                let b = plan.bindings.get(s.bindings.0 + local_b as usize).unwrap();
                if b.kind == BindingKind::Prop && b.id == PropId::Id as u16 {
                    a.has_id_prop = true;
                }
                if let Some((lit, _)) = eval_def_literal(plan, d as u32, s, &imports[d], b.expr) {
                    a.own_html_bytes = a.own_html_bytes.saturating_add(lit.len() + 8);
                } else {
                    a.is_interactive = true;
                    a.own_html_bytes = a.own_html_bytes.saturating_add(24);
                }
            }
        }

        let mut expanded = a.own_html_bytes;
        for cu in &plan.component_uses[DefSlices::range(s.component_uses)] {
            *work_ops += 1;
            if let Some(child) = resolve_use_def(plan, d as u32, cu.def.0, &imports[d]) {
                let c = child as usize;
                out[c].use_count += 1;
                if out[c].is_interactive {
                    a.is_interactive = true;
                }
                if out[c].has_id_prop {
                    a.has_id_prop = true;
                }
                expanded = expanded.saturating_add(out[c].expanded_html_bytes);
                for ai in cu.args.start..(cu.args.start + cu.args.len) {
                    *work_ops += 1;
                    let arg = &plan.args[s.args.0 + ai as usize];
                    if let Some((lit, _)) =
                        eval_def_literal(plan, d as u32, s, &imports[d], arg.expr)
                    {
                        expanded = expanded.saturating_add(lit.len() + 4);
                    } else {
                        a.is_interactive = true;
                        expanded = expanded.saturating_add(16);
                    }
                }
            }
        }
        a.expanded_html_bytes = expanded;
        out[d] = a;
    }
    out
}

fn resolve_use_def(
    plan: &Plan,
    owner_def: u32,
    raw_def: u32,
    imports: &DefImportsTable,
) -> Option<u32> {
    if owner_def == 0 {
        Some(raw_def)
    } else {
        imports.resolve(plan, ImportKind::Def, raw_def)
    }
}

/// Evaluate a constant single-instruction def-local literal, returning `(text, is_number)`.
fn eval_def_literal(
    plan: &Plan,
    def_id: u32,
    slices: &DefSlices,
    imports: &DefImportsTable,
    code: Code,
) -> Option<(String, bool)> {
    let start = slices.code.0 + code.offset as usize;
    let end = start + code.len as usize;
    let bytes = plan.code.get(start..end)?;
    let mut r = Reader::new(bytes);
    let op = Opcode::from_wire(r.u8().ok()?)?;
    let (val, is_num) = match op {
        Opcode::Str => {
            let raw = r.u32().ok()?;
            let sid = if def_id == 0 {
                raw
            } else {
                imports.resolve(plan, ImportKind::Str, raw)?
            };
            (plan.str(StrId(sid)).to_owned(), false)
        }
        Opcode::Number => (format!("{}", r.f64().ok()?), true),
        Opcode::Int => (format!("{}", r.f64().ok()? as i64), true),
        Opcode::Bool => match r.u8().ok()? {
            0 => ("false".into(), false),
            1 => ("true".into(), false),
            _ => return None,
        },
        _ => return None,
    };
    (r.u8().ok()? == Opcode::Return as u8 && r.remaining() == 0).then_some((val, is_num))
}

fn eval_def_expr_with_props(
    plan: &Plan,
    def_id: u32,
    slices: &DefSlices,
    imports: &DefImportsTable,
    code: Code,
    props: &[String],
) -> Option<String> {
    if let Some((lit, _)) = eval_def_literal(plan, def_id, slices, imports, code) {
        return Some(lit);
    }
    let start = slices.code.0 + code.offset as usize;
    let end = start + code.len as usize;
    let bytes = plan.code.get(start..end)?;
    let mut r = Reader::new(bytes);
    let op = Opcode::from_wire(r.u8().ok()?)?;
    if op == Opcode::LoadDerive {
        let idx = r.u32().ok()? as usize;
        if r.u8().ok()? == Opcode::Return as u8 && r.remaining() == 0 {
            return props.get(idx).cloned();
        }
    } else if op == Opcode::LoadSlot {
        let idx = r.u32().ok()? as usize;
        if r.u8().ok()? == Opcode::Return as u8 && r.remaining() == 0 {
            if let Some(slot) = plan.slots.get(slices.slots.0 + idx) {
                return eval_def_literal(plan, def_id, slices, imports, slot.init).map(|(v, _)| v);
            }
        }
    }
    None
}

fn emit_def_css(
    plan: &Plan,
    def_id: u32,
    slices: &DefSlices,
    imports: &DefImportsTable,
    css: &mut String,
    styled_nodes: &mut BTreeSet<(u32, u32)>,
    work_ops: &mut usize,
) {
    for local_n in 0..DefSlices::len(slices.nodes) {
        let node = plan.nodes.get(slices.nodes.0 + local_n).unwrap();
        let mut decls = String::new();
        for local_b in node.bindings.start..(node.bindings.start + node.bindings.len) {
            *work_ops += 1;
            let b = plan
                .bindings
                .get(slices.bindings.0 + local_b as usize)
                .unwrap();
            if b.kind != BindingKind::Style {
                continue;
            }
            if let (Some(style), Some((val, is_num))) = (
                StyleId::from_bit(b.id as u32),
                eval_def_literal(plan, def_id, slices, imports, b.expr),
            ) {
                if let Some(decl) = format_pic_css_decl(style, &val, is_num) {
                    decls.push_str(&decl);
                }
            }
        }
        if !decls.is_empty() {
            styled_nodes.insert((def_id, local_n as u32));
            let _ = writeln!(css, "[data-exact-d=\"{def_id}-{local_n}\"]{{{decls}}}");
        }
    }
}

fn html_tag(node_type: u8) -> (&'static str, Option<&'static str>) {
    match NodeType::from_wire(node_type) {
        Some(NodeType::Text) => ("span", None),
        Some(NodeType::Pressable | NodeType::Control) => ("button", None),
        Some(NodeType::Image) => ("img", None),
        Some(NodeType::TextInput) => ("input", None),
        Some(NodeType::Svg) => ("svg", Some("http://www.w3.org/2000/svg")),
        _ => ("div", None),
    }
}

fn dom_event_name(kind: EventKind) -> Option<&'static str> {
    match kind {
        EventKind::Press => Some("click"),
        EventKind::Input => Some("input"),
        EventKind::Change => Some("change"),
        EventKind::Submit => Some("submit"),
        EventKind::Focus => Some("focus"),
        EventKind::Blur => Some("blur"),
        _ => None,
    }
}

struct HtmlEmitCtx<'a> {
    plan: &'a Plan,
    slices: &'a [DefSlices],
    imports: &'a [DefImportsTable],
    analysis: &'a [DefAnalysis],
    needs_factory: &'a [bool],
    styled_nodes: &'a BTreeSet<(u32, u32)>,
    memo: HashMap<(u32, Vec<String>, Vec<(u16, String)>), Rc<str>>,
    data_split: BTreeMap<String, String>,
    memo_hits: usize,
    memo_misses: usize,
    work_ops: &'a mut usize,
}

impl<'a> HtmlEmitCtx<'a> {
    fn emit_def_html(
        &mut self,
        def_id: u32,
        props: &[String],
        fills: &BTreeMap<u16, String>,
        frame_path: &str,
        is_root_call: bool,
    ) -> String {
        let s = self.slices[def_id as usize];
        let view_len = DefSlices::len(s.view);
        let mut out = String::new();
        self.emit_view_range(
            def_id,
            0,
            view_len,
            props,
            fills,
            frame_path,
            is_root_call,
            &mut out,
        );
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn emit_view_range(
        &mut self,
        def_id: u32,
        start: usize,
        end: usize,
        props: &[String],
        fills: &BTreeMap<u16, String>,
        frame_path: &str,
        attach_theme: bool,
        out: &mut String,
    ) {
        let s = self.slices[def_id as usize];
        let mut i = start;
        let mut first_root_el = attach_theme && self.analysis[def_id as usize].has_theme_context;
        while i < end {
            *self.work_ops += 1;
            let row = self.plan.view.get(s.view.0 + i).unwrap();
            let sub_end = (row.subtree_end as usize).min(end);
            match row.kind {
                ViewKind::Node => {
                    let local_n = row.payload;
                    let node = self.plan.nodes.get(s.nodes.0 + local_n as usize).unwrap();
                    let (tag, _ns) = html_tag(node.node_type);
                    let void = is_void_tag(tag);
                    let _ = write!(out, "<{tag}");
                    if self.styled_nodes.contains(&(def_id, local_n)) {
                        let _ = write!(out, " data-exact-d=\"{def_id}-{local_n}\"");
                    }
                    if first_root_el {
                        first_root_el = false;
                        let _ = write!(out, " data-exact-theme=\"d{def_id}\"");
                    }
                    let mut text_content = None;
                    for local_b in node.bindings.start..(node.bindings.start + node.bindings.len) {
                        *self.work_ops += 1;
                        let b = self
                            .plan
                            .bindings
                            .get(s.bindings.0 + local_b as usize)
                            .unwrap();
                        if b.kind == BindingKind::Prop {
                            if let Some(val) = eval_def_expr_with_props(
                                self.plan,
                                def_id,
                                &s,
                                &self.imports[def_id as usize],
                                b.expr,
                                props,
                            ) {
                                if b.id == PropId::Text as u16 {
                                    text_content = Some(val);
                                } else if b.id == PropId::Id as u16 {
                                    let scoped = scope_dom_id(frame_path, &val);
                                    let _ = write!(
                                        out,
                                        " id=\"{}\"",
                                        crate::projection::escape(&scoped)
                                    );
                                } else if b.id == PropId::Src as u16 && tag == "img" {
                                    let _ =
                                        write!(out, " src=\"{}\"", crate::projection::escape(&val));
                                } else if b.id == PropId::AccessibilityLabel as u16 {
                                    let _ = write!(
                                        out,
                                        " aria-label=\"{}\"",
                                        crate::projection::escape(&val)
                                    );
                                } else if b.id == PropId::TestId as u16 {
                                    let _ = write!(
                                        out,
                                        " data-testid=\"{}\"",
                                        crate::projection::escape(&val)
                                    );
                                }
                            }
                        }
                    }
                    out.push('>');
                    if !void {
                        if let Some(t) = text_content {
                            out.push_str(&crate::projection::escape(&t));
                        }
                        self.emit_view_range(
                            def_id,
                            i + 1,
                            sub_end,
                            props,
                            fills,
                            frame_path,
                            false,
                            out,
                        );
                        let _ = write!(out, "</{tag}>");
                    }
                }
                ViewKind::ComponentUse => {
                    let local_u = row.payload as usize;
                    let cu = &self.plan.component_uses[s.component_uses.0 + local_u];
                    let child_path = if frame_path.is_empty() {
                        format!("u{}", cu.anchor_id)
                    } else {
                        format!("{frame_path}/u{}", cu.anchor_id)
                    };
                    let mut child_args = Vec::with_capacity(cu.args.len as usize);
                    for ai in cu.args.start..(cu.args.start + cu.args.len) {
                        *self.work_ops += 1;
                        let arg = &self.plan.args[s.args.0 + ai as usize];
                        let val = eval_def_expr_with_props(
                            self.plan,
                            def_id,
                            &s,
                            &self.imports[def_id as usize],
                            arg.expr,
                            props,
                        )
                        .unwrap_or_default();
                        child_args.push(val);
                    }
                    // Render child `SlotFill` views in CALLER's `code_owner_def`!
                    let mut child_fills = BTreeMap::new();
                    let mut fi = i + 1;
                    while fi < sub_end {
                        let frow = self.plan.view.get(s.view.0 + fi).unwrap();
                        let fend = (frow.subtree_end as usize).min(sub_end);
                        if frow.kind == ViewKind::SlotFill {
                            let sf = &self.plan.slot_fills[s.slot_fills.0 + frow.payload as usize];
                            let mut fhtml = String::new();
                            self.emit_view_range(
                                def_id,
                                fi + 1,
                                fend,
                                props,
                                fills,
                                &child_path,
                                false,
                                &mut fhtml,
                            );
                            child_fills.insert(sf.callee_outlet_ordinal, fhtml);
                        }
                        fi = fend.max(fi + 1);
                    }

                    if let Some(target_def) =
                        resolve_use_def(self.plan, def_id, cu.def.0, &self.imports[def_id as usize])
                    {
                        let target_needs_factory = self.needs_factory[target_def as usize];
                        let target_has_id = self.analysis[target_def as usize].has_id_prop;
                        let render_target = |ctx: &mut Self| -> String {
                            if target_has_id {
                                return ctx.emit_def_html(
                                    target_def,
                                    &child_args,
                                    &child_fills,
                                    &child_path,
                                    true,
                                );
                            }
                            let fill_key: Vec<(u16, String)> =
                                child_fills.iter().map(|(&k, v)| (k, v.clone())).collect();
                            let key = (target_def, child_args.clone(), fill_key);
                            if let Some(cached) = ctx.memo.get(&key) {
                                ctx.memo_hits += 1;
                                cached.to_string()
                            } else {
                                ctx.memo_misses += 1;
                                let rendered = ctx.emit_def_html(
                                    target_def,
                                    &child_args,
                                    &child_fills,
                                    &child_path,
                                    true,
                                );
                                let rc: Rc<str> = Rc::from(rendered.as_str());
                                ctx.memo.insert(key, rc);
                                rendered
                            }
                        };
                        if target_needs_factory && def_id == 0 {
                            // Top-level interactive factory mount anchor: prerender memoized
                            // component DOM inside `[data-exact-f="..."]` so `_boot` hydrates
                            // every node in exact pre-order DFS order (`LLP 1229.004` D1.3)!
                            let inner_html = if self.analysis[target_def as usize]
                                .expanded_html_bytes
                                <= HTML_EXPAND_BYTE_LIMIT
                            {
                                render_target(self)
                            } else {
                                String::new()
                            };
                            let _ = write!(
                                out,
                                "<div data-exact-f=\"{child_path}\" data-exact-d=\"{target_def}\">{inner_html}</div>"
                            );
                            let payload = serde_json::to_string(&child_args).unwrap_or_default();
                            self.data_split.insert(child_path, payload);
                        } else {
                            // Static PIC component OR nested component inside a factory:
                            // memoize HTML directly (no extra wrapper div inside a factory,
                            // keeping pre-order DFS cursor alignment and O(defs) work!).
                            let rendered = render_target(self);
                            out.push_str(&rendered);
                        }
                    }
                }
                ViewKind::SlotOutlet => {
                    let so = &self.plan.slot_outlets[s.slot_outlets.0 + row.payload as usize];
                    if let Some(filled) = fills.get(&so.outlet_ordinal) {
                        out.push_str(filled);
                    } else {
                        self.emit_view_range(
                            def_id,
                            i + 1,
                            sub_end,
                            props,
                            fills,
                            frame_path,
                            false,
                            out,
                        );
                    }
                }
                ViewKind::Region | ViewKind::Arm | ViewKind::SlotFill | ViewKind::ChromeFill => {
                    self.emit_view_range(
                        def_id,
                        i + 1,
                        sub_end,
                        props,
                        fills,
                        frame_path,
                        false,
                        out,
                    );
                }
            }
            i = sub_end.max(i + 1);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_def_factory(
    plan: &Plan,
    def_id: u32,
    slices: &[DefSlices],
    imports: &[DefImportsTable],
    needs_factory: &[bool],
    styled_nodes: &BTreeSet<(u32, u32)>,
    hoist_limit: usize,
    hoisted_fns: &mut Vec<String>,
    hoisted_fills: &mut usize,
    uses_emitted: &mut usize,
    arg_and_fill_bytes: &mut usize,
    literal_arg_bytes: &mut usize,
    work_ops: &mut usize,
) -> String {
    let s = slices[def_id as usize];
    let props_end = plan.pic_defs[def_id as usize].props_end;
    let mut body = String::new();
    let _ = write!(
        body,
        "function _c{def_id}(s,f,p,ev,fl,cur){{var fr={{pendingRetired:false}};"
    );

    // Initialize def-local state slots (`st[...]`) if any.
    let slot_count = DefSlices::len(s.slots);
    if slot_count > 0 {
        let mut inits = Vec::with_capacity(slot_count);
        for si in 0..slot_count {
            let row = &plan.slots[s.slots.0 + si];
            let init_js = lower_pic_expr_js(
                plan,
                def_id,
                &s,
                &imports[def_id as usize],
                row.init,
                props_end,
            )
            .unwrap_or_else(|| "null".into());
            inits.push(init_js);
        }
        let _ = write!(body, "var st=[{}];", inits.join(","));
    }

    let view_len = DefSlices::len(s.view);
    let mut el_counter = 0usize;
    let mut sync_stmts = String::new();
    let mut handler_stmts = String::new();
    emit_js_view_range(
        plan,
        def_id,
        slices,
        imports,
        needs_factory,
        styled_nodes,
        0,
        view_len,
        None,
        hoist_limit,
        hoisted_fns,
        hoisted_fills,
        uses_emitted,
        arg_and_fill_bytes,
        literal_arg_bytes,
        &mut el_counter,
        &mut sync_stmts,
        &mut handler_stmts,
        work_ops,
        &mut body,
    );
    if !sync_stmts.is_empty() {
        let _ = write!(body, "function _sync(){{{sync_stmts}}}");
        body.push_str("_sync();");
    }
    if !handler_stmts.is_empty() {
        body.push_str(&handler_stmts);
    }
    if el_counter > 0 {
        body.push_str("return n0;");
    }
    body.push('}');
    body
}

#[allow(clippy::too_many_arguments)]
fn emit_root_boot(
    plan: &Plan,
    slices: &[DefSlices],
    imports: &[DefImportsTable],
    needs_factory: &[bool],
    hoist_limit: usize,
    hoisted_fns: &mut Vec<String>,
    hoisted_fills: &mut usize,
    uses_emitted: &mut usize,
    arg_and_fill_bytes: &mut usize,
    literal_arg_bytes: &mut usize,
    work_ops: &mut usize,
) -> String {
    let s = slices[0];
    let mut out = String::from("export function _boot(s,r){if(!s.ss)s.ss=[];");
    for local_u in 0..DefSlices::len(s.component_uses) {
        *work_ops += 1;
        let cu = &plan.component_uses[s.component_uses.0 + local_u];
        let target_def = cu.def.0 as usize;
        if target_def == 0 || target_def >= needs_factory.len() || !needs_factory[target_def] {
            continue;
        }
        let args_js = emit_use_args_js(
            plan,
            0,
            &s,
            &imports[0],
            cu,
            arg_and_fill_bytes,
            literal_arg_bytes,
            work_ops,
        );
        let fills_js = emit_use_fills_js(
            plan,
            0,
            local_u as u32,
            slices,
            imports,
            needs_factory,
            hoist_limit,
            hoisted_fns,
            hoisted_fills,
            uses_emitted,
            arg_and_fill_bytes,
            literal_arg_bytes,
            work_ops,
        );
        let anchor_sel = format!("[data-exact-f=\"u{}\"]", cu.anchor_id);
        let _ = write!(
            out,
            "{{var m=r.querySelector('{anchor_sel}');var c=m&&m.firstElementChild?_a(m):null;var k=_c{target_def}(s,\"u{}\",{args_js},null,{fills_js},c);if(m&&!c&&k)m.appendChild(k);}}",
            cu.anchor_id
        );
        *uses_emitted += 1;
    }
    out.push('}');
    out
}

#[allow(clippy::too_many_arguments)]
fn emit_js_view_range(
    plan: &Plan,
    def_id: u32,
    slices: &[DefSlices],
    imports: &[DefImportsTable],
    needs_factory: &[bool],
    styled_nodes: &BTreeSet<(u32, u32)>,
    start: usize,
    end: usize,
    parent_var: Option<usize>,
    hoist_limit: usize,
    hoisted_fns: &mut Vec<String>,
    hoisted_fills: &mut usize,
    uses_emitted: &mut usize,
    arg_and_fill_bytes: &mut usize,
    literal_arg_bytes: &mut usize,
    el_counter: &mut usize,
    sync_stmts: &mut String,
    handler_stmts: &mut String,
    work_ops: &mut usize,
    out: &mut String,
) {
    let s = slices[def_id as usize];
    let props_end = plan.pic_defs[def_id as usize].props_end;
    let mut i = start;
    while i < end {
        *work_ops += 1;
        let row = plan.view.get(s.view.0 + i).unwrap();
        let sub_end = (row.subtree_end as usize).min(end);
        match row.kind {
            ViewKind::Node => {
                let local_n = row.payload;
                let node = plan.nodes.get(s.nodes.0 + local_n as usize).unwrap();
                let var = *el_counter;
                *el_counter += 1;
                let (tag, ns) = html_tag(node.node_type);
                let d_arg = if styled_nodes.contains(&(def_id, local_n)) {
                    format!("\"{def_id}-{local_n}\"")
                } else {
                    "0".into()
                };
                if let Some(ns_uri) = ns {
                    let _ = write!(out, "var n{var}=_e(cur,\"{tag}\",{d_arg},\"{ns_uri}\");");
                } else if styled_nodes.contains(&(def_id, local_n)) {
                    let _ = write!(out, "var n{var}=_e(cur,\"{tag}\",{d_arg});");
                } else {
                    let _ = write!(out, "var n{var}=_e(cur,\"{tag}\");");
                }
                for local_b in node.bindings.start..(node.bindings.start + node.bindings.len) {
                    *work_ops += 1;
                    let b = plan.bindings.get(s.bindings.0 + local_b as usize).unwrap();
                    if b.kind != BindingKind::Prop {
                        continue;
                    }
                    let expr_js = lower_pic_expr_js(
                        plan,
                        def_id,
                        &s,
                        &imports[def_id as usize],
                        b.expr,
                        props_end,
                    );
                    if b.id == PropId::Text as u16 {
                        if let Some((lit, _)) =
                            eval_def_literal(plan, def_id, &s, &imports[def_id as usize], b.expr)
                        {
                            let q = serde_json::to_string(&lit).unwrap_or_else(|_| "\"\"".into());
                            let _ = write!(out, "_t(n{var},{q});");
                        } else if let Some(js) = expr_js {
                            let _ = write!(sync_stmts, "_t(n{var},{js});");
                        }
                    } else if b.id == PropId::Id as u16 {
                        if let Some(js) = expr_js {
                            let _ = write!(out, "n{var}.id=_id(f,{js});");
                        }
                    } else if b.id == PropId::Src as u16 && tag == "img" {
                        if let Some(js) = expr_js {
                            let _ = write!(sync_stmts, "n{var}.src={js};");
                        }
                    } else if b.id == PropId::AccessibilityLabel as u16 {
                        if let Some(js) = expr_js {
                            let _ = write!(sync_stmts, "n{var}.setAttribute('aria-label',{js});");
                        }
                    } else if b.id == PropId::TestId as u16 {
                        if let Some(js) = expr_js {
                            let _ = write!(out, "n{var}.dataset.testid={js};");
                        }
                    }
                }
                // Bind real DOM event listeners for handlers targeting def-local actions!
                for local_h in node.handlers.start..(node.handlers.start + node.handlers.len) {
                    *work_ops += 1;
                    let h = &plan.handlers[s.handlers.0 + local_h as usize];
                    let Some(ev_name) = dom_event_name(h.event) else {
                        continue;
                    };
                    let act_idx = h.action.0 as usize;
                    if let Some(act) = plan.actions.get(s.actions.0 + act_idx) {
                        if let Some(act_js) = lower_pic_action_js(
                            plan,
                            def_id,
                            &s,
                            &imports[def_id as usize],
                            act.body,
                            props_end,
                        ) {
                            let sync_call = if sync_stmts.is_empty() && DefSlices::len(s.slots) == 0
                            {
                                ""
                            } else {
                                "if(typeof _sync==='function')_sync();"
                            };
                            let _ = write!(
                                handler_stmts,
                                "n{var}.addEventListener('{ev_name}',function(){{{act_js}{sync_call}}});"
                            );
                        }
                    }
                }
                if let Some(pv) = parent_var {
                    let _ = write!(out, "if(!cur)n{pv}.appendChild(n{var});");
                }
                emit_js_view_range(
                    plan,
                    def_id,
                    slices,
                    imports,
                    needs_factory,
                    styled_nodes,
                    i + 1,
                    sub_end,
                    Some(var),
                    hoist_limit,
                    hoisted_fns,
                    hoisted_fills,
                    uses_emitted,
                    arg_and_fill_bytes,
                    literal_arg_bytes,
                    el_counter,
                    sync_stmts,
                    handler_stmts,
                    work_ops,
                    out,
                );
            }
            ViewKind::ComponentUse => {
                let local_u = row.payload as usize;
                let cu = &plan.component_uses[s.component_uses.0 + local_u];
                if let Some(target_def) =
                    resolve_use_def(plan, def_id, cu.def.0, &imports[def_id as usize])
                {
                    let args_js = emit_use_args_js(
                        plan,
                        def_id,
                        &s,
                        &imports[def_id as usize],
                        cu,
                        arg_and_fill_bytes,
                        literal_arg_bytes,
                        work_ops,
                    );
                    let fills_js = emit_use_fills_js(
                        plan,
                        def_id,
                        local_u as u32,
                        slices,
                        imports,
                        needs_factory,
                        hoist_limit,
                        hoisted_fns,
                        hoisted_fills,
                        uses_emitted,
                        arg_and_fill_bytes,
                        literal_arg_bytes,
                        work_ops,
                    );
                    let call = format!(
                        "_c{target_def}(s,f+\"/u{}\",{args_js},ev,{fills_js},cur)",
                        cu.anchor_id
                    );
                    if let Some(pv) = parent_var {
                        let _ = write!(out, "{{var k={call};if(!cur&&k)n{pv}.appendChild(k);}}");
                    } else {
                        let _ = write!(out, "{call};");
                    }
                    *uses_emitted += 1;
                }
            }
            ViewKind::SlotOutlet => {
                let so = &plan.slot_outlets[s.slot_outlets.0 + row.payload as usize];
                let ord = so.outlet_ordinal;
                if let Some(pv) = parent_var {
                    let _ = write!(
                        out,
                        "if(fl&&fl[{ord}]){{var k=fl[{ord}](s,f+\"/o{ord}\",p,ev,cur);if(!cur&&k)n{pv}.appendChild(k);}}"
                    );
                } else {
                    let _ = write!(out, "if(fl&&fl[{ord}])fl[{ord}](s,f+\"/o{ord}\",p,ev,cur);");
                }
            }
            ViewKind::Region | ViewKind::Arm | ViewKind::SlotFill | ViewKind::ChromeFill => {
                emit_js_view_range(
                    plan,
                    def_id,
                    slices,
                    imports,
                    needs_factory,
                    styled_nodes,
                    i + 1,
                    sub_end,
                    parent_var,
                    hoist_limit,
                    hoisted_fns,
                    hoisted_fills,
                    uses_emitted,
                    arg_and_fill_bytes,
                    literal_arg_bytes,
                    el_counter,
                    sync_stmts,
                    handler_stmts,
                    work_ops,
                    out,
                );
            }
        }
        i = sub_end.max(i + 1);
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_use_args_js(
    plan: &Plan,
    def_id: u32,
    s: &DefSlices,
    imports: &DefImportsTable,
    cu: &exact_plan::ComponentUsesRow,
    arg_and_fill_bytes: &mut usize,
    literal_arg_bytes: &mut usize,
    work_ops: &mut usize,
) -> String {
    if cu.args.len == 0 {
        return "[]".into();
    }
    let props_end = plan.pic_defs[def_id as usize].props_end;
    let mut parts = Vec::with_capacity(cu.args.len as usize);
    for ai in cu.args.start..(cu.args.start + cu.args.len) {
        *work_ops += 1;
        let arg = &plan.args[s.args.0 + ai as usize];
        let js_arg =
            if let Some((lit, is_num)) = eval_def_literal(plan, def_id, s, imports, arg.expr) {
                let encoded = if is_num {
                    lit
                } else {
                    serde_json::to_string(&lit).unwrap_or_else(|_| "\"\"".into())
                };
                *literal_arg_bytes += encoded.len();
                encoded
            } else {
                lower_pic_expr_js(plan, def_id, s, imports, arg.expr, props_end)
                    .unwrap_or_else(|| "p[0]".into())
            };
        *arg_and_fill_bytes += js_arg.len() + 2;
        parts.push(js_arg);
    }
    format!("[{}]", parts.join(","))
}

#[allow(clippy::too_many_arguments)]
fn emit_use_fills_js(
    plan: &Plan,
    def_id: u32,
    local_use_idx: u32,
    slices: &[DefSlices],
    imports: &[DefImportsTable],
    needs_factory: &[bool],
    hoist_limit: usize,
    hoisted_fns: &mut Vec<String>,
    hoisted_fills: &mut usize,
    uses_emitted: &mut usize,
    arg_and_fill_bytes: &mut usize,
    literal_arg_bytes: &mut usize,
    work_ops: &mut usize,
) -> String {
    let s = slices[def_id as usize];
    let cu = &plan.component_uses[s.component_uses.0 + local_use_idx as usize];
    if cu.slot_fills.len == 0 {
        return "null".into();
    }
    let view_len = DefSlices::len(s.view);
    let mut use_view_pos = None;
    for vi in 0..view_len {
        let r = plan.view.get(s.view.0 + vi).unwrap();
        if r.kind == ViewKind::ComponentUse && r.payload == local_use_idx {
            use_view_pos = Some((vi, (r.subtree_end as usize).min(view_len)));
            break;
        }
    }
    let Some((start, end)) = use_view_pos else {
        return "null".into();
    };
    let mut entries = Vec::new();
    let mut i = start + 1;
    let empty_styled = BTreeSet::new();
    while i < end {
        let r = plan.view.get(s.view.0 + i).unwrap();
        let sub_end = (r.subtree_end as usize).min(end);
        if r.kind == ViewKind::SlotFill {
            let sf = &plan.slot_fills[s.slot_fills.0 + r.payload as usize];
            let mut fill_body = String::new();
            let mut el_counter = 0usize;
            let mut sync_stmts = String::new();
            let mut handler_stmts = String::new();
            emit_js_view_range(
                plan,
                def_id,
                slices,
                imports,
                needs_factory,
                &empty_styled,
                i + 1,
                sub_end,
                None,
                hoist_limit,
                hoisted_fns,
                hoisted_fills,
                uses_emitted,
                arg_and_fill_bytes,
                literal_arg_bytes,
                &mut el_counter,
                &mut sync_stmts,
                &mut handler_stmts,
                work_ops,
                &mut fill_body,
            );
            if !sync_stmts.is_empty() {
                fill_body.push_str(&sync_stmts);
            }
            if !handler_stmts.is_empty() {
                fill_body.push_str(&handler_stmts);
            }
            if el_counter > 0 {
                fill_body.push_str("return n0;");
            }
            let inline_fn = format!("function(s,f,p,ev,cur){{{fill_body}}}");
            if inline_fn.len() >= hoist_limit {
                let hid = hoisted_fns.len();
                hoisted_fns.push(format!("function _f{hid}(s,f,p,ev,cur){{{fill_body}}}"));
                *hoisted_fills += 1;
                entries.push(format!("{}:_f{hid}", sf.callee_outlet_ordinal));
            } else {
                *arg_and_fill_bytes += inline_fn.len() + 6;
                entries.push(format!("{}:{inline_fn}", sf.callee_outlet_ordinal));
            }
        }
        i = sub_end.max(i + 1);
    }
    if entries.is_empty() {
        "null".into()
    } else {
        format!("{{{}}}", entries.join(","))
    }
}

/// Scan emitted JS and count nested function/`=>` closures whose body spans `>= threshold` bytes.
/// Guarantees `LLP 1227.003` D4 (`nested_closures_ge_4096_bytes == 0`).
pub fn count_nested_closures_ge(js: &str, threshold: usize) -> usize {
    scan_js_fn_spans(js, threshold).0
}
