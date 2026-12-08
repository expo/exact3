//! Format-7 PIC Web emitter: memoized static HTML, saturating expanded-byte bound,
//! and compiled-once top-level sibling ES factories (`LLP 1228.002` D3.2, `LLP 1227.003` D4).
//!
//! Zero cost on non-PIC plans (such as `apps/hello`, which holds `286 B` raw / `118 B` Brotli).

use exact_kernel::{NodeType, PropId, StyleId};
use exact_plan::bytes::Reader;
use exact_plan::pic::{build_imports_index, DefImportsTable, DefSlices};
use exact_plan::{BindingKind, Code, ImportKind, Opcode, Plan, StrId, ViewKind};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::rc::Rc;

/// Duplicated HTML byte threshold above which interactive routes switch static PIC
/// component uses to shared compiled-once ES factories (`LLP 1228.002` D3.2).
pub const HTML_EXPAND_BYTE_LIMIT: usize = 32 * 1024;

/// Byte threshold above which `SlotFill` closures are hoisted to sibling top-level
/// ES functions (`LLP 1227.003` D4: `nested_closures_ge_4096_bytes == 0`).
pub const HOIST_FILL_BYTE_LIMIT: usize = 4_096;

/// Maximum ratio of summed function body spans to total JS chunk bytes (`LLP 1227.003` D4).
pub const MAX_BODY_SPAN_RATIO: f64 = 2.25;

/// Optional small-tuple specialization allowance per unique literal tuple (`LLP 1227.003` D4).
pub const SMALL_TUPLE_BYTE_LIMIT: usize = 512;

/// Pay-per-use client JS frame cursor helper linked ONLY when interactive PIC uses exist.
const PIC_FRAME_RUNTIME_JS: &str =
    "function _e(c,t,d){var n=c&&c.n?c.n():document.createElement(t);if(d)n.dataset.exactD=d;return n;}\
function _t(n,v){if(n.textContent!==v)n.textContent=v;}\
function _a(r){var q=[r],i=0;return{n:function(){return q[i++]||null;},p:function(e){if(e)for(var c=e.firstElementChild;c;c=c.nextElementSibling)q.push(c);}};}";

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

/// Deterministic work, size, and static-law metrics for `W10` scaling gates (`LLP 1228.002` S3).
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
    pub unique_small_tuples: usize,
    pub hoisted_fills: usize,
    pub expanded_html_bound: usize,
    pub nested_closures_ge_4096_bytes: usize,
    pub body_span_ratio: f64,
    pub js_byte_law_holds: bool,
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
}

/// Compile a validated Format-7 PIC [`Plan`] into memoized static HTML, deduplicated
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

    // Step 1: Emit scoped CSS once per `(def_id, local_node)` across reachable defs.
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

    // Step 2: Memoized static HTML walk from Root (`def_id == 0`).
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
    let mut runtime_helper_bytes = 0usize;
    let mut hoisted_fills = 0usize;
    let mut hoisted_fns = Vec::<String>::new();
    let mut fn_spans = Vec::<usize>::new();
    let mut boot_bytes = 0usize;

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
                &mut work_ops,
            );
            fn_spans.push(fn_src.len());
            shared_decl_bytes += fn_src.len() + 1;
            js.push_str(&fn_src);
            js.push('\n');
            defs_emitted += 1;
        }

        // Emit hoisted large `slot_fill` functions at top level (`nested_closures_ge_4096_bytes == 0`).
        for h in &hoisted_fns {
            fn_spans.push(h.len());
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
            &mut work_ops,
        );
        // Append any root-level hoisted fills emitted during root boot.
        for h in hoisted_fns
            .iter()
            .skip(fn_spans.len().saturating_sub(defs_emitted))
        {
            fn_spans.push(h.len());
            arg_and_fill_bytes += h.len() + 1;
            js.push_str(h);
            js.push('\n');
        }
        fn_spans.push(boot.len());
        boot_bytes = boot.len() + 1;
        js.push_str(&boot);
        js.push('\n');
    }

    let nested_closures_ge_4096_bytes = count_nested_closures_ge(&js, opts.hoist_fill_byte_limit);
    let body_span_ratio = if js.is_empty() {
        0.0
    } else {
        fn_spans.iter().sum::<usize>() as f64 / js.len() as f64
    };
    let js_byte_law_holds = if js.is_empty() {
        true
    } else {
        let bound = shared_decl_bytes
            .saturating_add(uses_emitted.saturating_mul(96))
            .saturating_add(arg_and_fill_bytes)
            .saturating_add(runtime_helper_bytes)
            .saturating_add(boot_bytes);
        js.len() <= bound
            && nested_closures_ge_4096_bytes == 0
            && body_span_ratio <= MAX_BODY_SPAN_RATIO
    };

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
                if let Some(lit) = eval_def_literal_str(plan, d as u32, s, &imports[d], b.expr) {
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
                expanded = expanded.saturating_add(out[c].expanded_html_bytes);
                for ai in cu.args.start..(cu.args.start + cu.args.len) {
                    *work_ops += 1;
                    let arg = &plan.args[s.args.0 + ai as usize];
                    if let Some(lit) =
                        eval_def_literal_str(plan, d as u32, s, &imports[d], arg.expr)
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

fn eval_def_literal_str(
    plan: &Plan,
    def_id: u32,
    slices: &DefSlices,
    imports: &DefImportsTable,
    code: Code,
) -> Option<String> {
    let start = slices.code.0 + code.offset as usize;
    let end = start + code.len as usize;
    let bytes = plan.code.get(start..end)?;
    let mut r = Reader::new(bytes);
    let op = Opcode::from_wire(r.u8().ok()?)?;
    let val = match op {
        Opcode::Str => {
            let raw = r.u32().ok()?;
            let sid = if def_id == 0 {
                raw
            } else {
                imports.resolve(plan, ImportKind::Str, raw)?
            };
            plan.str(StrId(sid)).to_owned()
        }
        Opcode::Number => format!("{}", r.f64().ok()?),
        Opcode::Bool => match r.u8().ok()? {
            0 => "false".into(),
            1 => "true".into(),
            _ => return None,
        },
        _ => return None,
    };
    (r.u8().ok()? == Opcode::Return as u8 && r.remaining() == 0).then_some(val)
}

fn eval_def_expr_with_props(
    plan: &Plan,
    def_id: u32,
    slices: &DefSlices,
    imports: &DefImportsTable,
    code: Code,
    props: &[String],
) -> Option<String> {
    if let Some(lit) = eval_def_literal_str(plan, def_id, slices, imports, code) {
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
            if let (Some(style), Some(val)) = (
                StyleId::from_bit(b.id as u32),
                eval_def_literal_str(plan, def_id, slices, imports, b.expr),
            ) {
                let _ = write!(decls, "{}:{};", style.name(), val);
            }
        }
        if !decls.is_empty() {
            styled_nodes.insert((def_id, local_n as u32));
            let _ = writeln!(css, "[data-exact-d=\"{def_id}-{local_n}\"]{{{decls}}}");
        }
    }
}

fn html_tag(node_type: u8) -> &'static str {
    match NodeType::from_wire(node_type) {
        Some(NodeType::Text) => "span",
        Some(NodeType::Pressable | NodeType::Control) => "button",
        Some(NodeType::Image) => "img",
        Some(NodeType::TextInput) => "input",
        _ => "div",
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
                    let tag = html_tag(node.node_type);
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
                                    let _ =
                                        write!(out, " id=\"{}\"", crate::projection::escape(&val));
                                }
                            }
                        }
                    }
                    out.push('>');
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
                        if self.needs_factory[target_def as usize] {
                            // Prerendered adopt anchor + CanonicalFramePath-keyed data_split payload.
                            let _ = write!(
                                out,
                                "<div data-exact-f=\"{child_path}\" data-exact-d=\"{target_def}\"></div>"
                            );
                            let payload = serde_json::to_string(&child_args).unwrap_or_default();
                            self.data_split.insert(child_path, payload);
                        } else {
                            // Pure static PIC component: memoize per `(target_def, literal_args, fills)`!
                            let fill_key: Vec<(u16, String)> =
                                child_fills.iter().map(|(&k, v)| (k, v.clone())).collect();
                            let key = (target_def, child_args.clone(), fill_key);
                            if let Some(cached) = self.memo.get(&key) {
                                self.memo_hits += 1;
                                out.push_str(cached);
                            } else {
                                self.memo_misses += 1;
                                let rendered = self.emit_def_html(
                                    target_def,
                                    &child_args,
                                    &child_fills,
                                    &child_path,
                                    true,
                                );
                                let rc: Rc<str> = Rc::from(rendered);
                                out.push_str(&rc);
                                self.memo.insert(key, rc);
                            }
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
    work_ops: &mut usize,
) -> String {
    let s = slices[def_id as usize];
    let mut body = String::new();
    let _ = write!(body, "function _c{def_id}(s,f,p,ev,fl,cur){{");
    let view_len = DefSlices::len(s.view);
    let mut el_counter = 0usize;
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
        &mut el_counter,
        work_ops,
        &mut body,
    );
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
    work_ops: &mut usize,
) -> String {
    let s = slices[0];
    let mut out = String::from("export function _boot(s,r){var c=_a(r);");
    for local_u in 0..DefSlices::len(s.component_uses) {
        *work_ops += 1;
        let cu = &plan.component_uses[s.component_uses.0 + local_u];
        let target_def = cu.def.0 as usize;
        if target_def == 0 || target_def >= needs_factory.len() || !needs_factory[target_def] {
            continue;
        }
        let args_js = emit_use_args_js(plan, 0, &s, &imports[0], cu, arg_and_fill_bytes, work_ops);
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
            work_ops,
        );
        let _ = write!(
            out,
            "_c{target_def}(s,\"u{}\",{args_js},null,{fills_js},c);",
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
    el_counter: &mut usize,
    work_ops: &mut usize,
    out: &mut String,
) {
    let s = slices[def_id as usize];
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
                let tag = html_tag(node.node_type);
                if styled_nodes.contains(&(def_id, local_n)) {
                    let _ = write!(out, "var n{var}=_e(cur,\"{tag}\",\"{def_id}-{local_n}\");");
                } else {
                    let _ = write!(out, "var n{var}=_e(cur,\"{tag}\");");
                }
                for local_b in node.bindings.start..(node.bindings.start + node.bindings.len) {
                    *work_ops += 1;
                    let b = plan.bindings.get(s.bindings.0 + local_b as usize).unwrap();
                    if b.kind == BindingKind::Prop && b.id == PropId::Text as u16 {
                        if let Some(lit) = eval_def_literal_str(
                            plan,
                            def_id,
                            &s,
                            &imports[def_id as usize],
                            b.expr,
                        ) {
                            let q = serde_json::to_string(&lit).unwrap_or_else(|_| "\"\"".into());
                            let _ = write!(out, "_t(n{var},{q});");
                        } else {
                            let _ = write!(out, "_t(n{var},String(p[0]??\"\"));");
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
                    el_counter,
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
                    el_counter,
                    work_ops,
                    out,
                );
            }
        }
        i = sub_end.max(i + 1);
    }
}

fn emit_use_args_js(
    plan: &Plan,
    def_id: u32,
    s: &DefSlices,
    imports: &DefImportsTable,
    cu: &exact_plan::ComponentUsesRow,
    arg_and_fill_bytes: &mut usize,
    work_ops: &mut usize,
) -> String {
    if cu.args.len == 0 {
        return "[]".into();
    }
    let mut parts = Vec::with_capacity(cu.args.len as usize);
    for ai in cu.args.start..(cu.args.start + cu.args.len) {
        *work_ops += 1;
        let arg = &plan.args[s.args.0 + ai as usize];
        let js_arg = if let Some(lit) = eval_def_literal_str(plan, def_id, s, imports, arg.expr) {
            serde_json::to_string(&lit).unwrap_or_else(|_| "\"\"".into())
        } else {
            "p[0]".into()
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
    work_ops: &mut usize,
) -> String {
    let s = slices[def_id as usize];
    let cu = &plan.component_uses[s.component_uses.0 + local_use_idx as usize];
    if cu.slot_fills.len == 0 {
        return "null".into();
    }
    // Locate the `ComponentUse` view entry in `def_id`'s view slice to render its `SlotFill`s.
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
                &mut el_counter,
                work_ops,
                &mut fill_body,
            );
            if el_counter > 0 {
                fill_body.push_str("return n0;");
            }
            let inline_fn = format!("function(s,f,p,ev,cur){{{fill_body}}}");
            if inline_fn.len() >= hoist_limit {
                // Hoist large SlotFill to a top-level sibling function (`LLP 1227.003` D4)!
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

/// Scan emitted JS and count nested function closures whose body spans `>= threshold` bytes.
/// Guarantees `LLP 1227.003` D4 (`nested_closures_ge_4096_bytes == 0`).
pub fn count_nested_closures_ge(js: &str, threshold: usize) -> usize {
    let bytes = js.as_bytes();
    let mut i = 0usize;
    let mut brace_depth = 0usize;
    let mut fn_stack: Vec<(usize, usize)> = Vec::new();
    let mut violations = 0usize;
    let mut in_str: Option<u8> = None;
    let mut escaped = false;

    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_str {
            if escaped {
                escaped = false;
            } else if b == b'\\' {
                escaped = true;
            } else if b == q {
                in_str = None;
            }
            i += 1;
            continue;
        }
        if b == b'"' || b == b'\'' || b == b'`' {
            in_str = Some(b);
            i += 1;
            continue;
        }
        if bytes[i..].starts_with(b"function")
            && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric())
            && bytes
                .get(i + 8)
                .is_none_or(|c| !c.is_ascii_alphanumeric() && *c != b'_')
        {
            if brace_depth > 0 {
                // Record nested closure start and brace depth where its body opens.
                fn_stack.push((i, brace_depth));
            }
            i += 8;
            continue;
        }
        if b == b'{' {
            brace_depth += 1;
        } else if b == b'}' {
            brace_depth = brace_depth.saturating_sub(1);
            while fn_stack.last().is_some_and(|&(_, d)| d == brace_depth) {
                let (start, _) = fn_stack.pop().unwrap();
                let span = (i + 1).saturating_sub(start);
                if span >= threshold {
                    violations += 1;
                }
            }
        }
        i += 1;
    }
    violations
}
