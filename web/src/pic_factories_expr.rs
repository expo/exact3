//! Def-local SCNF expression/action lowering, canonical CSS formatting, void-tag HTML rules,
//! and independent non-tautological W10 JS metrics for Format-7 PIC Web factories
//! (`LLP 1229.004` D1.3).

use crate::projection::styles::{css_name, disposition, html_css, Disposition, HtmlCss, Printer};
use exact_kernel::StyleId;
use exact_plan::cfg_fold::{
    fold_bytes_with, CfgBlock, CfgExpr, CfgExprKind, CfgStmt, CfgStmtKind, IfSomeKind,
};
use exact_plan::pic::{DefImportsTable, DefSlices};
use exact_plan::{Code, ImportKind, Opcode, Plan, Stdlib, StrId};
use std::fmt::Write as _;

/// Returns true iff `tag` is an HTML void element that MUST NOT emit a closing tag.
#[inline]
pub(super) fn is_void_tag(tag: &str) -> bool {
    matches!(
        tag,
        "img" | "input" | "br" | "hr" | "meta" | "link" | "source" | "track" | "wbr"
    )
}

/// Format a static PIC style binding using the real `web/src/styles.rs` canonical CSS property
/// name and unit disposition (replacing raw `style.name()` camelCase emission).
pub(super) fn format_pic_css_decl(
    style: StyleId,
    raw_val: &str,
    is_number: bool,
) -> Option<String> {
    let Disposition::Print(printer) = disposition(style) else {
        return None;
    };
    let name = css_name(style);
    let css_val = match printer {
        Printer::Px | Printer::Length if is_number => {
            if style == StyleId::Perspective && raw_val == "0" {
                "none".into()
            } else {
                format!("{raw_val}px")
            }
        }
        Printer::Percent if is_number => format!("{raw_val}%"),
        Printer::Clamp if is_number && raw_val == "0" => "none".into(),
        Printer::Clamp => {
            return Some(format!(
                "display:-webkit-box;-webkit-box-orient:vertical;overflow:hidden;-webkit-line-clamp:{};",
                html_css(raw_val, HtmlCss::StyleElement)
            ));
        }
        _ => html_css(raw_val, HtmlCss::StyleElement).into_owned(),
    };
    Some(format!("{name}:{css_val};"))
}

/// Scope a component-internal HTML `#id` deterministically by its `CanonicalFramePath` so
/// repeated mounts of one PIC component never emit duplicate DOM `#id` attributes (`P12`).
pub(super) fn scope_dom_id(frame_path: &str, raw_id: &str) -> String {
    if frame_path.is_empty() {
        raw_id.to_owned()
    } else {
        let clean_path: String = frame_path
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        format!("{clean_path}__{raw_id}")
    }
}

/// Resolve a def-local string operand to its string text.
pub(super) fn resolve_def_str<'a>(
    plan: &'a Plan,
    def_id: u32,
    imports: &DefImportsTable,
    raw: u32,
) -> Option<&'a str> {
    let sid = if def_id == 0 {
        raw
    } else {
        imports.resolve(plan, ImportKind::Str, raw)?
    };
    Some(plan.str(StrId(sid)))
}

/// Lower a def-local SCNF bytecode expression inside a PIC Web factory (`_cN`) where:
/// - `p[i]` holds prop `i` (`0..props_end`);
/// - `st[i]` holds frame-local state slot `i`;
/// - `s.ss[i]` holds shared root session slot `i`;
/// - `ev[i]` holds synchronous parent event callback `i`.
pub(super) fn lower_pic_expr_js(
    plan: &Plan,
    def_id: u32,
    slices: &DefSlices,
    imports: &DefImportsTable,
    code: Code,
    props_end: u32,
) -> Option<String> {
    let start = slices.code.0 + code.offset as usize;
    let end = start + code.len as usize;
    let bytes = plan.code.get(start..end)?;
    let body = fold_bytes_with(bytes, &|ty| {
        let gty = if def_id == 0 {
            ty
        } else {
            imports.resolve(plan, ImportKind::Type, ty)?
        };
        plan.types.get(gty as usize).map(|t| t.fields.len as usize)
    })
    .ok()?;
    let mut ctx = PicJsLower {
        plan,
        def_id,
        imports,
        props_end,
        stmts: String::new(),
    };
    let res = ctx.emit_block(&body.block, None)?;
    if ctx.stmts.is_empty() {
        res
    } else {
        let val = res.unwrap_or_else(|| "undefined".into());
        Some(format!("(()=>{{{}return {val};}})()", ctx.stmts))
    }
}

/// Lower a def-local SCNF action body inside a PIC Web factory (supporting `StoreSlot`,
/// `StoreSessionSlot`, `StoreLocal`, `AbortTurn`, `Emit`, and structured branches).
pub(super) fn lower_pic_action_js(
    plan: &Plan,
    def_id: u32,
    slices: &DefSlices,
    imports: &DefImportsTable,
    code: Code,
    props_end: u32,
) -> Option<String> {
    let start = slices.code.0 + code.offset as usize;
    let end = start + code.len as usize;
    let bytes = plan.code.get(start..end)?;
    let body = fold_bytes_with(bytes, &|ty| {
        let gty = if def_id == 0 {
            ty
        } else {
            imports.resolve(plan, ImportKind::Type, ty)?
        };
        plan.types.get(gty as usize).map(|t| t.fields.len as usize)
    })
    .ok()?;
    let mut ctx = PicJsLower {
        plan,
        def_id,
        imports,
        props_end,
        stmts: String::new(),
    };
    let _ = ctx.emit_block(&body.block, None)?;
    Some(ctx.stmts)
}

struct PicJsLower<'a> {
    plan: &'a Plan,
    def_id: u32,
    imports: &'a DefImportsTable,
    props_end: u32,
    stmts: String,
}

impl PicJsLower<'_> {
    fn emit_block(&mut self, block: &CfgBlock, unwrapped: Option<&str>) -> Option<Option<String>> {
        for s in &block.stmts {
            self.emit_stmt(s, unwrapped)?;
        }
        let res = match &block.result {
            Some(e) => Some(self.emit_expr(e, unwrapped)?),
            None => None,
        };
        if block.aborted {
            self.stmts.push_str("throw Error('TurnAborted');");
        }
        Some(res)
    }

    fn emit_stmt(&mut self, stmt: &CfgStmt, unwrapped: Option<&str>) -> Option<()> {
        match &stmt.kind {
            CfgStmtKind::BindLocal(b, _, v) => {
                let js = self.emit_expr(v, unwrapped)?;
                let _ = write!(self.stmts, "let l{b}={js};");
            }
            CfgStmtKind::DropLocal(_) => {}
            CfgStmtKind::StoreLocal(b, _, v) => {
                let js = self.emit_expr(v, unwrapped)?;
                let _ = write!(self.stmts, "l{b}={js};");
            }
            CfgStmtKind::StoreSlot(id, v) => {
                let js = self.emit_expr(v, unwrapped)?;
                let _ = write!(self.stmts, "st[{}]={js};", id.0);
            }
            CfgStmtKind::StoreSessionSlot(slot, v) => {
                let js = self.emit_expr(v, unwrapped)?;
                let gslot = if self.def_id == 0 {
                    *slot
                } else {
                    self.imports
                        .resolve(self.plan, ImportKind::SessionSlot, *slot)
                        .unwrap_or(*slot)
                };
                let _ = write!(self.stmts, "s.ss[{gslot}]={js};");
            }
            CfgStmtKind::Emit(ev_idx, args) => {
                let mut js_args = Vec::with_capacity(args.len());
                for a in args {
                    js_args.push(self.emit_expr(a, unwrapped)?);
                }
                let _ = write!(
                    self.stmts,
                    "if(ev&&ev[{ev_idx}]){{ev[{ev_idx}](s,[{}]);if(fr.pendingRetired)return;}}",
                    js_args.join(",")
                );
            }
            CfgStmtKind::Pop(v) => {
                let js = self.emit_expr(v, unwrapped)?;
                let _ = write!(self.stmts, "{js};");
            }
            CfgStmtKind::If(c, t) => {
                let cjs = self.emit_expr(c, unwrapped)?;
                let pre = self.stmts.len();
                let _ = self.emit_block(t, unwrapped)?;
                let tjs = self.stmts.split_off(pre);
                let _ = write!(self.stmts, "if({cjs}){{{tjs}}}");
            }
            CfgStmtKind::IfElse(c, t, e) => {
                let cjs = self.emit_expr(c, unwrapped)?;
                let pre = self.stmts.len();
                let _ = self.emit_block(t, unwrapped)?;
                let tjs = self.stmts.split_off(pre);
                let _ = self.emit_block(e, unwrapped)?;
                let ejs = self.stmts.split_off(pre);
                let _ = write!(self.stmts, "if({cjs}){{{tjs}}}else{{{ejs}}}");
            }
            CfgStmtKind::IfSome(s, kind, sb, nb) => {
                let sjs = self.emit_expr(s, unwrapped)?;
                let var = format!("$o{}", stmt.pc);
                let _ = write!(self.stmts, "var {var}={sjs};");
                let pre = self.stmts.len();
                match kind {
                    IfSomeKind::UnwrapBind { binding, .. } => {
                        let _ = write!(self.stmts, "let l{binding}={var};");
                        let _ = self.emit_block(sb, unwrapped)?;
                    }
                    IfSomeKind::UnwrapValue => {
                        let _ = self.emit_block(sb, Some(&var))?;
                    }
                    IfSomeKind::Discard => {
                        let _ = self.emit_block(sb, unwrapped)?;
                    }
                }
                let tjs = self.stmts.split_off(pre);
                if let Some(nb) = nb {
                    let _ = self.emit_block(nb, unwrapped)?;
                    let ejs = self.stmts.split_off(pre);
                    let _ = write!(self.stmts, "if({var}!==null){{{tjs}}}else{{{ejs}}}");
                } else {
                    let _ = write!(self.stmts, "if({var}!==null){{{tjs}}}");
                }
            }
            CfgStmtKind::Send(..) | CfgStmtKind::Command(..) | CfgStmtKind::Refresh(..) => {}
        }
        Some(())
    }

    fn emit_expr(&mut self, expr: &CfgExpr, unwrapped: Option<&str>) -> Option<String> {
        Some(match &expr.kind {
            CfgExprKind::Number(n) => format!("{n}"),
            CfgExprKind::Int(n) => format!("{n}"),
            CfgExprKind::Bool(b) => b.to_string(),
            CfgExprKind::Str(id) => {
                let text = resolve_def_str(self.plan, self.def_id, self.imports, id.0)?;
                serde_json::to_string(text).unwrap_or_else(|_| "\"\"".into())
            }
            CfgExprKind::None => "null".into(),
            CfgExprKind::Unit => "undefined".into(),
            CfgExprKind::LoadSlot(id) => format!("st[{}]", id.0),
            CfgExprKind::LoadSessionSlot(slot) => {
                let gslot = if self.def_id == 0 {
                    *slot
                } else {
                    self.imports
                        .resolve(self.plan, ImportKind::SessionSlot, *slot)
                        .unwrap_or(*slot)
                };
                format!("s.ss[{gslot}]")
            }
            CfgExprKind::LoadDerive(id) => {
                if id.0 < self.props_end {
                    format!("p[{}]", id.0)
                } else {
                    format!("d[{}]", id.0)
                }
            }
            CfgExprKind::LoadParam(i) => format!("a[{i}]"),
            CfgExprKind::LoadLocal(b, _) => format!("l{b}"),
            CfgExprKind::UnwrappedValue => unwrapped?.to_owned(),
            CfgExprKind::Some(a) | CfgExprKind::Unwrap(a) => self.emit_expr(a, unwrapped)?,
            CfgExprKind::Field(base, idx) => {
                format!("({})[{idx}]", self.emit_expr(base, unwrapped)?)
            }
            CfgExprKind::Unary(op, a) => {
                let ajs = self.emit_expr(a, unwrapped)?;
                match op {
                    Opcode::Neg => format!("(-({ajs}))"),
                    Opcode::I53Neg => format!("$i53Neg({ajs})"),
                    Opcode::Not => format!("(!({ajs}))"),
                    Opcode::IntToFloat => format!("(+({ajs}))"),
                    _ => return None,
                }
            }
            CfgExprKind::FloatToInt(mode, a) => {
                let ajs = self.emit_expr(a, unwrapped)?;
                format!("$f2i({ajs},{mode})")
            }
            CfgExprKind::Binary(op, l, r) => {
                let ljs = self.emit_expr(l, unwrapped)?;
                let rjs = self.emit_expr(r, unwrapped)?;
                match op {
                    Opcode::I53Add => return Some(format!("$i53Add({ljs},{rjs})")),
                    Opcode::I53Sub => return Some(format!("$i53Sub({ljs},{rjs})")),
                    Opcode::I53Mul => return Some(format!("$i53Mul({ljs},{rjs})")),
                    Opcode::I53Div => return Some(format!("$i53Div({ljs},{rjs})")),
                    Opcode::I53Rem => return Some(format!("$i53Rem({ljs},{rjs})")),
                    Opcode::Concat => return Some(format!("(String({ljs})+String({rjs}))")),
                    _ => {}
                }
                let sym = match op {
                    Opcode::Add => "+",
                    Opcode::Sub => "-",
                    Opcode::Mul => "*",
                    Opcode::Div => "/",
                    Opcode::Rem => "%",
                    Opcode::Eq => "===",
                    Opcode::Ne => "!==",
                    Opcode::Lt => "<",
                    Opcode::Le => "<=",
                    Opcode::Gt => ">",
                    Opcode::Ge => ">=",
                    _ => return None,
                };
                format!("(({ljs}){sym}({rjs}))")
            }
            CfgExprKind::StringScalarCompare(kind, l, r) => {
                let ljs = self.emit_expr(l, unwrapped)?;
                let rjs = self.emit_expr(r, unwrapped)?;
                let cmp = match *kind {
                    0 => "<0",
                    1 => "<=0",
                    2 => ">0",
                    _ => ">=0",
                };
                format!("($ucmp({ljs},{rjs}){cmp})")
            }
            CfgExprKind::Record(_, items) | CfgExprKind::List(items) => {
                let mut parts = Vec::with_capacity(items.len());
                for it in items {
                    parts.push(self.emit_expr(it, unwrapped)?);
                }
                format!("[{}]", parts.join(","))
            }
            CfgExprKind::Call(f, args) => {
                let mut parts = Vec::with_capacity(args.len());
                for a in args {
                    parts.push(self.emit_expr(a, unwrapped)?);
                }
                match f {
                    Stdlib::ToString => format!("String({})", parts.first()?),
                    Stdlib::Scalars => format!("[...{}].length", parts.first()?),
                    Stdlib::Utf16Length | Stdlib::Length | Stdlib::ListLength => {
                        format!("{}.length", parts.first()?)
                    }
                    Stdlib::IsEmpty => format!("({}.length===0)", parts.first()?),
                    _ => return None,
                }
            }
            CfgExprKind::IfElse(c, t, e) => {
                let cjs = self.emit_expr(c, unwrapped)?;
                let pre = self.stmts.len();
                let tv = self.emit_block(t, unwrapped)??;
                let tjs = self.stmts.split_off(pre);
                let ev = self.emit_block(e, unwrapped)??;
                let ejs = self.stmts.split_off(pre);
                if tjs.is_empty() && ejs.is_empty() {
                    format!("({cjs}?{tv}:{ev})")
                } else {
                    format!("(()=>{{if({cjs}){{{tjs}return {tv};}}else{{{ejs}return {ev};}}}})()")
                }
            }
            CfgExprKind::Let(b, _, v, body) => {
                let vjs = self.emit_expr(v, unwrapped)?;
                let _ = write!(self.stmts, "let l{b}={vjs};");
                self.emit_block(body, unwrapped)??
            }
            CfgExprKind::WithTail(inner, tail) => {
                let ijs = self.emit_expr(inner, unwrapped)?;
                let var = format!("$t{}", expr.pc);
                let _ = write!(self.stmts, "var {var}={ijs};");
                for s in tail {
                    self.emit_stmt(s, unwrapped)?;
                }
                var
            }
            _ => return None,
        })
    }
}

/// Independent non-tautological JS span scanner (`LLP 1229.004` D1.3 / S1(b)):
/// scans emitted JS text directly for EVERY `function` and `=>` body span (including nested
/// closures!), returning `(nested_closures_ge_threshold, total_fn_span_bytes)`.
///
/// Inlining a closure or factory inside another function double-counts its bytes in
/// `total_fn_span_bytes`, causing `body_span_ratio = total_fn_span_bytes / js.len()` to grow
/// proportionally to nesting depth and fail `<= MAX_BODY_SPAN_RATIO`!
pub fn scan_js_fn_spans(js: &str, nested_threshold: usize) -> (usize, usize) {
    let bytes = js.as_bytes();
    let mut i = 0usize;
    let mut brace_depth = 0usize;
    // `(start_byte, body_open_depth, is_nested)`
    let mut fn_stack: Vec<(usize, usize, bool)> = Vec::new();
    let mut pending_fn_start: Option<(usize, bool)> = None;
    let mut nested_violations = 0usize;
    let mut total_span_bytes = 0usize;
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
        // Detect `function` keyword (both top-level and nested!).
        if bytes[i..].starts_with(b"function")
            && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric() && bytes[i - 1] != b'_')
            && bytes
                .get(i + 8)
                .is_none_or(|c| !c.is_ascii_alphanumeric() && *c != b'_')
        {
            pending_fn_start = Some((i, brace_depth > 0));
            i += 8;
            continue;
        }
        // Detect arrow function `=>`!
        if b == b'=' && bytes.get(i + 1) == Some(&b'>') {
            let mut j = i + 2;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            if bytes.get(j) == Some(&b'{') {
                pending_fn_start = Some((i, brace_depth > 0));
            } else {
                // Concise arrow expression `=> expr` up to `,`, `)`, `;`, or `}` at same depth.
                let start = i;
                let mut k = j;
                let mut pd = 0usize;
                let mut q: Option<u8> = None;
                let mut esc = false;
                while k < bytes.len() {
                    let c = bytes[k];
                    if let Some(ch) = q {
                        if esc {
                            esc = false;
                        } else if c == b'\\' {
                            esc = true;
                        } else if c == ch {
                            q = None;
                        }
                    } else if c == b'"' || c == b'\'' || c == b'`' {
                        q = Some(c);
                    } else if c == b'(' || c == b'[' || c == b'{' {
                        pd += 1;
                    } else if c == b')' || c == b']' || c == b'}' {
                        if pd == 0 {
                            break;
                        }
                        pd -= 1;
                    } else if pd == 0 && (c == b',' || c == b';') {
                        break;
                    }
                    k += 1;
                }
                let span = k.saturating_sub(start);
                total_span_bytes = total_span_bytes.saturating_add(span);
                if brace_depth > 0 && span >= nested_threshold {
                    nested_violations += 1;
                }
            }
            i += 2;
            continue;
        }
        if b == b'{' {
            if let Some((start, nested)) = pending_fn_start.take() {
                fn_stack.push((start, brace_depth, nested));
            }
            brace_depth += 1;
        } else if b == b'}' {
            brace_depth = brace_depth.saturating_sub(1);
            while fn_stack.last().is_some_and(|&(_, d, _)| d == brace_depth) {
                let (start, _, nested) = fn_stack.pop().unwrap();
                let span = (i + 1).saturating_sub(start);
                total_span_bytes = total_span_bytes.saturating_add(span);
                if nested && span >= nested_threshold {
                    nested_violations += 1;
                }
            }
        }
        i += 1;
    }
    (nested_violations, total_span_bytes)
}

/// Independent structural JS byte ceiling derived strictly from `Plan` dimensions (never from
/// `js.len()`!), enforcing `O(|defs| + |uses| + |literals|)` without tautology (`LLP 1229.004` D1.3).
pub fn structural_js_byte_bound(
    plan: &Plan,
    slices: &[DefSlices],
    needs_factory: &[bool],
    uses_emitted: usize,
    literal_arg_bytes: usize,
    runtime_helper_bytes: usize,
) -> usize {
    let mut def_budget = 0usize;
    for (d, s) in slices.iter().enumerate().skip(1) {
        if !needs_factory[d] {
            continue;
        }
        let nodes = DefSlices::len(s.nodes);
        let bindings = DefSlices::len(s.bindings);
        let actions = DefSlices::len(s.actions);
        let handlers = DefSlices::len(s.handlers);
        let uses = DefSlices::len(s.component_uses);
        let outlets = DefSlices::len(s.slot_outlets);
        let slots = DefSlices::len(s.slots);
        let code_len = DefSlices::len(s.code);
        def_budget = def_budget
            .saturating_add(320)
            .saturating_add(nodes.saturating_mul(220))
            .saturating_add(bindings.saturating_mul(160))
            .saturating_add(actions.saturating_mul(240))
            .saturating_add(handlers.saturating_mul(160))
            .saturating_add(uses.saturating_mul(180))
            .saturating_add(outlets.saturating_mul(140))
            .saturating_add(slots.saturating_mul(64))
            .saturating_add(code_len.saturating_mul(4));
    }
    let root_fills = DefSlices::len(slices[0].slot_fills);
    let _ = plan;
    runtime_helper_bytes
        .saturating_add(512)
        .saturating_add(def_budget)
        .saturating_add(uses_emitted.saturating_mul(220))
        .saturating_add(root_fills.saturating_mul(256))
        .saturating_add(literal_arg_bytes.saturating_mul(3))
}
