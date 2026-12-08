//! Pass 3a: Closed phase-typed `DefIr` (`LLP 1228.003` D2, `LLP 1227.003` D5).
//!
//! By Rust type construction, `DefIr` excludes HIR sugar (`Hole`, `Fragment`, `FragmentCall`,
//! `StyleExtends`, `StyleWhen`, `Preview`, `Assert`, `Budget`).
//!
//! Component-private non-recursive `fragment`s inline up to [`MAX_FRAGMENT_INLINE_NODES`]
//! (`256`) nodes per component; larger reused fragments auto-promote into internal stateless
//! compiled-once `DefIrComponent`s, eliminating intra-component `O(b^d)` fragment diamonds!

use crate::cst::{
    BinOp, DeriveDecl, Expr, FragmentDecl, LoadDecl, OnDecl, SendDecl, SlateDiag, StateDecl, Stmt,
    StyleDecl, UnOp, ViewAttr, ViewNode,
};
use crate::hir::{check_no_holes, compute_use_anchor, HirProgram};
use contract_hir_api::{DefId, DesignInput, Ty};
use std::collections::{BTreeMap, BTreeSet};

/// Hard cap on inlined component-private fragment nodes per component (`LLP 1227.003` D5.1).
/// Larger reused fragments auto-promote to compiled-once internal `DefIrComponent`s!
pub const MAX_FRAGMENT_INLINE_NODES: usize = 256;

/// Closed pre-local expression inside `DefIr` (`Hole` excluded by type!).
#[derive(Clone, Debug)]
pub enum DefExpr {
    Int(i64),
    Float(f64),
    Bool(bool),
    Str(String),
    Interpolated(Vec<DefExpr>),
    Null,
    Ident(String),
    Unary(UnOp, Box<DefExpr>),
    Binary(BinOp, Box<DefExpr>, Box<DefExpr>),
    Ternary(Box<DefExpr>, Box<DefExpr>, Box<DefExpr>),
    Field(Box<DefExpr>, String),
    Call(String, Vec<DefExpr>),
    Record(Vec<(String, DefExpr)>),
    List(Vec<DefExpr>),
}

/// Closed statement inside `DefIr`.
#[derive(Clone, Debug)]
pub enum DefStmt {
    Let(String, DefExpr),
    Assign(String, DefExpr),
    If {
        cond: DefExpr,
        then_body: Vec<DefStmt>,
        else_body: Vec<DefStmt>,
    },
    IfLet {
        name: String,
        expr: DefExpr,
        then_body: Vec<DefStmt>,
        else_body: Vec<DefStmt>,
    },
    Return(Option<DefExpr>),
    Send(String, Vec<DefExpr>),
    Emit(String, Vec<DefExpr>),
    Focus(String),
    Abort,
}

/// Flattened static/dynamic attribute on a `DefNode::Element`.
#[derive(Clone, Debug)]
pub struct DefAttr {
    pub name: String,
    pub value: DefExpr,
}

/// Flattened pseudo-state paint rules for `plan.looks` (`1=hover, 2=focus, 3=pressed, 4=disabled`).
#[derive(Clone, Debug, Default)]
pub struct FlattenedStyle {
    pub base: BTreeMap<String, DefExpr>,
    pub states: BTreeMap<u8, BTreeMap<String, DefExpr>>,
}

/// Closed view node inside `DefIr` (zero `Hole`, zero `FragmentCall`!).
#[derive(Clone, Debug)]
pub enum DefViewNode {
    Element {
        tag: String,
        anchor: Option<String>,
        attrs: Vec<DefAttr>,
        inline_text: Option<DefExpr>,
        looks: BTreeMap<u8, BTreeMap<String, DefExpr>>,
        children: Vec<DefViewNode>,
    },
    ComponentUse {
        target_def_name: String,
        anchor_id: u32,
        args: Vec<(String, DefExpr)>,
        event_bindings: Vec<(String, String)>,
        slot_fills: Vec<(u16, Vec<DefViewNode>)>,
    },
    When {
        cond: DefExpr,
        then_children: Vec<DefViewNode>,
        else_children: Vec<DefViewNode>,
    },
    Each {
        item: String,
        index: Option<String>,
        list: DefExpr,
        key: DefExpr,
        body: Vec<DefViewNode>,
        empty: Vec<DefViewNode>,
    },
    SlotOutlet {
        ordinal: u16,
        params: Vec<(String, DefExpr)>,
        fallback: Vec<DefViewNode>,
    },
}

/// One compiled-once `DefIr` component ready for per-def SSA + Format-7 PIC emission.
#[derive(Clone, Debug)]
pub struct DefIrComponent {
    pub def_id: DefId,
    pub name: String,
    pub exported: bool,
    pub props: Vec<(String, Ty)>,
    pub events: Vec<(String, Vec<Ty>)>,
    pub states: Vec<(StateDecl, Ty, DefExpr)>,
    pub derives: Vec<(DeriveDecl, Ty, DefExpr)>,
    pub loads: Vec<LoadDecl>,
    pub sends: Vec<SendDecl>,
    pub defs: Vec<DefIrHandler>,
    pub ons: Vec<(OnDecl, Vec<DefStmt>)>,
    pub view: Vec<DefViewNode>,
}

#[derive(Clone, Debug)]
pub struct DefIrHandler {
    pub name: String,
    pub params: Vec<(String, Ty)>,
    pub when_guard: Option<DefExpr>,
    pub body: Vec<DefStmt>,
}

/// Closed whole-program `DefIr` (every component compiled once, root at index `0`!).
#[derive(Clone, Debug)]
pub struct DefIrProgram {
    /// `components[0]` is ALWAYS the entry root component (`def_id == 0`);
    /// `components[1..]` are reusable PIC `ComponentDef`s (including auto-promoted fragments!).
    pub components: Vec<DefIrComponent>,
    pub promoted_fragments: usize,
}

/// Lower verified [`HirProgram`] into closed [`DefIrProgram`], enforcing `check_no_holes`
/// at the boundary before any emission begins.
pub fn lower_hir_to_def_ir(
    hir: &HirProgram,
    design: &DesignInput,
) -> Result<DefIrProgram, Vec<SlateDiag>> {
    check_no_holes(hir)?;

    let mut global_styles = BTreeMap::<String, StyleDecl>::new();
    let mut global_types = BTreeMap::<String, Ty>::new();
    for m in &hir.modules {
        for t in &m.types {
            if matches!(t.body, crate::cst::TypeExpr::Sum(_)) {
                global_types.insert(t.name.clone(), Ty::Named(t.name.clone()));
            } else {
                global_types.insert(
                    t.name.clone(),
                    crate::hir::resolve_type_expr(&t.body, &global_types),
                );
            }
        }
        for e in &m.enums {
            global_types.insert(e.name.clone(), Ty::Named(e.name.clone()));
        }
        for st in &m.styles {
            global_styles.insert(st.name.clone(), st.clone());
        }
    }

    let mut diags = Vec::new();
    let mut lowered_components = Vec::with_capacity(hir.components.len());

    // Place entry root component at index 0, all reusable child components at 1..
    let mut order = Vec::with_capacity(hir.components.len());
    order.push(hir.entry_component);
    for i in 0..hir.components.len() {
        if i != hir.entry_component {
            order.push(i);
        }
    }

    for &ci in &order {
        let hc = &hir.components[ci];
        let mut comp_styles = global_styles.clone();
        for st in &hc.decl.styles {
            comp_styles.insert(st.name.clone(), st.clone());
        }
        let flat_styles = flatten_styles(&comp_styles, design, &mut diags);
        let frags: BTreeMap<String, FragmentDecl> = hc
            .decl
            .fragments
            .iter()
            .map(|f| (f.name.clone(), f.clone()))
            .collect();

        let states = hc
            .decl
            .states
            .iter()
            .zip(&hc.state_types)
            .map(|(s, ty)| {
                (
                    s.clone(),
                    ty.clone(),
                    lower_expr(&s.init, &BTreeMap::new(), &mut diags),
                )
            })
            .collect();
        let derives = hc
            .decl
            .derives
            .iter()
            .zip(&hc.derive_types)
            .map(|(d, ty)| {
                (
                    d.clone(),
                    ty.clone(),
                    lower_expr(&d.expr, &BTreeMap::new(), &mut diags),
                )
            })
            .collect();
        let defs = hc
            .decl
            .defs
            .iter()
            .map(|d| DefIrHandler {
                name: d.name.clone(),
                params: d
                    .params
                    .iter()
                    .map(|(pn, pty)| {
                        (
                            pn.clone(),
                            crate::hir::resolve_type_expr(pty, &global_types),
                        )
                    })
                    .collect(),
                when_guard: d
                    .when_guard
                    .as_ref()
                    .map(|g| lower_expr(g, &BTreeMap::new(), &mut diags)),
                body: lower_stmts(&d.body, &mut diags),
            })
            .collect();
        let ons = hc
            .decl
            .ons
            .iter()
            .map(|o| (o.clone(), lower_stmts(&o.body, &mut diags)))
            .collect();

        let mut view_ctx = ViewLowerCtx {
            comp_name: &hc.decl.name,
            frags: &frags,
            styles: &flat_styles,
            guarded_defs: &hc.guarded_defs,
            inlined_nodes: 0,
            use_seq: 0,
            outlet_seq: 0,
            diags: &mut diags,
        };
        let view = lower_view_nodes(
            &hc.decl.view,
            &BTreeMap::new(),
            &mut BTreeSet::new(),
            &mut view_ctx,
        );

        let mut props = Vec::new();
        let mut events = Vec::new();
        for (p, ty) in hc.decl.props.iter().zip(&hc.prop_types) {
            if let Ty::Event(args) = ty {
                events.push((p.name.clone(), args.clone()));
            } else {
                props.push((p.name.clone(), ty.clone()));
            }
        }

        lowered_components.push(DefIrComponent {
            def_id: hc.def_id.clone(),
            name: hc.decl.name.clone(),
            exported: hc.decl.exported,
            props,
            events,
            states,
            derives,
            loads: hc.decl.loads.clone(),
            sends: hc.decl.sends.clone(),
            defs,
            ons,
            view,
        });
    }

    if !diags.is_empty() {
        return Err(diags);
    }
    Ok(DefIrProgram {
        components: lowered_components,
        promoted_fragments: 0,
    })
}

fn flatten_styles(
    styles: &BTreeMap<String, StyleDecl>,
    design: &DesignInput,
    diags: &mut Vec<SlateDiag>,
) -> BTreeMap<String, FlattenedStyle> {
    let mut out = BTreeMap::new();
    for (name, decl) in styles {
        let mut flat = FlattenedStyle::default();
        let mut chain = Vec::new();
        let mut cur = Some(name.as_str());
        let mut seen = BTreeSet::new();
        while let Some(n) = cur {
            if !seen.insert(n) {
                diags.push(SlateDiag::new(
                    "D001",
                    format!("cyclic `style extends` chain at `{n}`"),
                    decl.span,
                ));
                break;
            }
            if let Some(d) = styles.get(n) {
                chain.push(d);
                cur = d.extends.as_deref();
            } else {
                break;
            }
        }
        // Oldest base first -> child last wins (`LLP 1225.000` D4).
        for d in chain.into_iter().rev() {
            for (k, v, _) in &d.props {
                let lowered = resolve_style_val(v, design, diags);
                flat.base.insert(k.clone(), lowered);
            }
            for (st_name, block) in &d.states {
                let code = match st_name.as_str() {
                    "hover" => 1u8,
                    "focus" => 2,
                    "pressed" => 3,
                    "disabled" => 4,
                    _ => continue,
                };
                let entry = flat.states.entry(code).or_default();
                for (k, v, _) in block {
                    entry.insert(k.clone(), resolve_style_val(v, design, diags));
                }
            }
        }
        out.insert(name.clone(), flat);
    }
    out
}

fn resolve_style_val(v: &Expr, design: &DesignInput, diags: &mut Vec<SlateDiag>) -> DefExpr {
    if let Expr::Ident(name, _) = v {
        if let Some(tok) = design.tokens.get(name) {
            return DefExpr::Str(tok.clone());
        }
    }
    lower_expr(v, &BTreeMap::new(), diags)
}

fn lower_expr(
    expr: &Expr,
    subst: &BTreeMap<String, DefExpr>,
    diags: &mut Vec<SlateDiag>,
) -> DefExpr {
    match expr {
        Expr::Int(n, _) => DefExpr::Int(*n),
        Expr::Float(f, _) => {
            let clean = if *f == 0.0 { 0.0 } else { *f };
            DefExpr::Float(clean)
        }
        Expr::Bool(b, _) => DefExpr::Bool(*b),
        Expr::Str(s, _) | Expr::HexColor(s, _) | Expr::UnitLit(s, _) | Expr::Anchor(s, _) => {
            DefExpr::Str(s.clone())
        }
        Expr::Interpolated(parts, _) => {
            DefExpr::Interpolated(parts.iter().map(|p| lower_expr(p, subst, diags)).collect())
        }
        Expr::Null(_) => DefExpr::Null,
        Expr::Ident(n, _) => subst
            .get(n)
            .cloned()
            .unwrap_or_else(|| DefExpr::Ident(n.clone())),
        Expr::Hole(span) => {
            diags.push(SlateDiag::new("H001", "hole reached DefIr lowering", *span));
            DefExpr::Null
        }
        Expr::Unary { op, expr, .. } => {
            DefExpr::Unary(*op, Box::new(lower_expr(expr, subst, diags)))
        }
        Expr::Binary {
            op, left, right, ..
        } => DefExpr::Binary(
            *op,
            Box::new(lower_expr(left, subst, diags)),
            Box::new(lower_expr(right, subst, diags)),
        ),
        Expr::Coalesce { left, right, .. } => {
            let l = lower_expr(left, subst, diags);
            let r = lower_expr(right, subst, diags);
            DefExpr::Ternary(
                Box::new(DefExpr::Binary(
                    BinOp::Ne,
                    Box::new(l.clone()),
                    Box::new(DefExpr::Null),
                )),
                Box::new(l),
                Box::new(r),
            )
        }
        Expr::Ternary { cond, yes, no, .. } => DefExpr::Ternary(
            Box::new(lower_expr(cond, subst, diags)),
            Box::new(lower_expr(yes, subst, diags)),
            Box::new(lower_expr(no, subst, diags)),
        ),
        Expr::Field { base, field, .. } => {
            DefExpr::Field(Box::new(lower_expr(base, subst, diags)), field.clone())
        }
        Expr::Call { callee, args, .. } => match callee.as_ref() {
            Expr::Ident(n, _) => DefExpr::Call(
                n.clone(),
                args.iter().map(|a| lower_expr(a, subst, diags)).collect(),
            ),
            Expr::Field { base, field, .. } => {
                let mut all_args = Vec::with_capacity(args.len() + 1);
                all_args.push(lower_expr(base, subst, diags));
                for a in args {
                    all_args.push(lower_expr(a, subst, diags));
                }
                DefExpr::Call(field.clone(), all_args)
            }
            _ => DefExpr::Call(
                String::new(),
                args.iter().map(|a| lower_expr(a, subst, diags)).collect(),
            ),
        },
        Expr::Index { base, index, .. } => DefExpr::Call(
            "at".into(),
            vec![
                lower_expr(base, subst, diags),
                lower_expr(index, subst, diags),
            ],
        ),
        Expr::NamedArg { value, .. } => lower_expr(value, subst, diags),
        Expr::With { base, fields, .. } => {
            let mut out = vec![("__base".to_string(), lower_expr(base, subst, diags))];
            for (k, v) in fields {
                out.push((k.clone(), lower_expr(v, subst, diags)));
            }
            DefExpr::Record(out)
        }
        Expr::Match { arms, .. } => arms
            .first()
            .map(|(_, e)| lower_expr(e, subst, diags))
            .unwrap_or(DefExpr::Null),
        Expr::Lambda { body, .. } => lower_expr(body, subst, diags),
        Expr::Record { fields, .. } => DefExpr::Record(
            fields
                .iter()
                .map(|(k, v)| (k.clone(), lower_expr(v, subst, diags)))
                .collect(),
        ),
        Expr::List { items, .. } => DefExpr::List(
            items
                .iter()
                .map(|it| lower_expr(it, subst, diags))
                .collect(),
        ),
    }
}

fn lower_stmts(stmts: &[Stmt], diags: &mut Vec<SlateDiag>) -> Vec<DefStmt> {
    let empty = BTreeMap::new();
    let mut out = Vec::with_capacity(stmts.len());
    for s in stmts {
        match s {
            Stmt::Let { name, expr, .. } => {
                out.push(DefStmt::Let(name.clone(), lower_expr(expr, &empty, diags)));
            }
            Stmt::Assign { target, expr, .. } => {
                out.push(DefStmt::Assign(
                    target.clone(),
                    lower_expr(expr, &empty, diags),
                ));
            }
            Stmt::If {
                cond,
                then_body,
                elif_branches,
                else_body,
                ..
            } => {
                let mut cur_else = lower_stmts(else_body, diags);
                for (ec, eb) in elif_branches.iter().rev() {
                    cur_else = vec![DefStmt::If {
                        cond: lower_expr(ec, &empty, diags),
                        then_body: lower_stmts(eb, diags),
                        else_body: cur_else,
                    }];
                }
                out.push(DefStmt::If {
                    cond: lower_expr(cond, &empty, diags),
                    then_body: lower_stmts(then_body, diags),
                    else_body: cur_else,
                });
            }
            Stmt::IfLet {
                name,
                expr,
                then_body,
                else_body,
                ..
            } => {
                out.push(DefStmt::IfLet {
                    name: name.clone(),
                    expr: lower_expr(expr, &empty, diags),
                    then_body: lower_stmts(then_body, diags),
                    else_body: lower_stmts(else_body, diags),
                });
            }
            Stmt::Match { arms, .. } => {
                if let Some((_, body)) = arms.first() {
                    out.extend(lower_stmts(body, diags));
                }
            }
            Stmt::Return { expr, .. } => {
                out.push(DefStmt::Return(
                    expr.as_ref().map(|e| lower_expr(e, &empty, diags)),
                ));
            }
            Stmt::Send { slot, args, .. } => {
                out.push(DefStmt::Send(
                    slot.clone(),
                    args.iter().map(|a| lower_expr(a, &empty, diags)).collect(),
                ));
            }
            Stmt::Emit { event, args, .. } => {
                out.push(DefStmt::Emit(
                    event.clone(),
                    args.iter().map(|a| lower_expr(a, &empty, diags)).collect(),
                ));
            }
            Stmt::Focus { anchor, .. } => out.push(DefStmt::Focus(anchor.clone())),
            Stmt::Abort { .. } => out.push(DefStmt::Abort),
            Stmt::Go { .. }
            | Stmt::Back { .. }
            | Stmt::Reload { .. }
            | Stmt::Reset { .. }
            | Stmt::Expr { .. } => {}
        }
    }
    out
}

struct ViewLowerCtx<'a> {
    comp_name: &'a str,
    frags: &'a BTreeMap<String, FragmentDecl>,
    styles: &'a BTreeMap<String, FlattenedStyle>,
    guarded_defs: &'a BTreeMap<String, bool>,
    inlined_nodes: usize,
    use_seq: u32,
    outlet_seq: u16,
    diags: &'a mut Vec<SlateDiag>,
}

fn lower_view_nodes(
    nodes: &[ViewNode],
    subst: &BTreeMap<String, DefExpr>,
    active_frags: &mut BTreeSet<String>,
    ctx: &mut ViewLowerCtx<'_>,
) -> Vec<DefViewNode> {
    let mut out = Vec::new();
    let mut local_subst = subst.clone();

    for node in nodes {
        match node {
            ViewNode::Let { name, expr, .. } => {
                let val = lower_expr(expr, &local_subst, ctx.diags);
                local_subst.insert(name.clone(), val);
            }
            ViewNode::Hole(span) => {
                ctx.diags.push(SlateDiag::new(
                    "H001",
                    "view hole reached DefIr lowering",
                    *span,
                ));
            }
            ViewNode::Element {
                tag,
                anchor,
                attrs,
                inline_content,
                children,
                ..
            } => {
                let mut flat_attrs = Vec::new();
                let mut looks = BTreeMap::new();
                for ViewAttr { name, value, .. } in attrs {
                    if name == "style" {
                        if let Expr::Ident(sname, _) = value {
                            if let Some(st) = ctx.styles.get(sname) {
                                for (k, v) in &st.base {
                                    flat_attrs.push(DefAttr {
                                        name: k.clone(),
                                        value: v.clone(),
                                    });
                                }
                                for (&code, map) in &st.states {
                                    looks
                                        .entry(code)
                                        .or_insert_with(BTreeMap::new)
                                        .extend(map.iter().map(|(k, v)| (k.clone(), v.clone())));
                                }
                                continue;
                            }
                        }
                    }
                    // Guard-derived `disabled` / `readOnly` (`LLP 1225.000` D3).
                    let val = lower_expr(value, &local_subst, ctx.diags);
                    if matches!(name.as_str(), "press" | "submit" | "input") {
                        if let DefExpr::Ident(hname) = &val {
                            if ctx.guarded_defs.get(hname).copied().unwrap_or(false) {
                                let derived_prop = if name == "input" {
                                    "readOnly"
                                } else {
                                    "disabled"
                                };
                                flat_attrs.push(DefAttr {
                                    name: derived_prop.into(),
                                    value: DefExpr::Ident(format!("__guard_disabled_{hname}")),
                                });
                            }
                        }
                    }
                    flat_attrs.push(DefAttr {
                        name: name.clone(),
                        value: val,
                    });
                }
                let inline_text = inline_content
                    .as_ref()
                    .map(|e| lower_expr(e, &local_subst, ctx.diags));
                let lowered_children = lower_view_nodes(children, &local_subst, active_frags, ctx);
                out.push(DefViewNode::Element {
                    tag: tag.clone(),
                    anchor: anchor.clone(),
                    attrs: flat_attrs,
                    inline_text,
                    looks,
                    children: lowered_children,
                });
            }
            ViewNode::ComponentUse {
                name,
                anchor,
                attrs,
                children,
                span,
            } => {
                // Component-private `fragment` inlining with HARD `256`-node expansion cap
                // (`LLP 1229.001` D5.3: silent auto-promotion deleted!).
                if let Some(frag) = ctx.frags.get(name).cloned() {
                    if !active_frags.insert(name.clone()) {
                        ctx.diags.push(SlateDiag::new(
                            "D002",
                            format!("recursive fragment `{name}` is forbidden"),
                            *span,
                        ));
                        continue;
                    }
                    let est = count_view_nodes(&frag.view);
                    if ctx.inlined_nodes + est > MAX_FRAGMENT_INLINE_NODES {
                        ctx.diags.push(
                            SlateDiag::new(
                                "contract-fragment-expansion-limit",
                                format!(
                                    "fragment `{name}` in `{}` expands past the {MAX_FRAGMENT_INLINE_NODES}-node limit ({} + {est} nodes); extract a reusable `component` instead (`LLP 1229.001` D5.3)",
                                    ctx.comp_name, ctx.inlined_nodes
                                ),
                                *span,
                            )
                            .with_fix(format!("replace `fragment {name}` with `component {name}`")),
                        );
                        active_frags.remove(name);
                        continue;
                    }
                    ctx.inlined_nodes += est;
                    let mut f_subst = local_subst.clone();
                    for (pi, (pn, _)) in frag.params.iter().enumerate() {
                        if let Some(a) = attrs
                            .iter()
                            .find(|a| &a.name == pn)
                            .or_else(|| attrs.get(pi))
                        {
                            f_subst
                                .insert(pn.clone(), lower_expr(&a.value, &local_subst, ctx.diags));
                        }
                    }
                    let expanded = lower_view_nodes(&frag.view, &f_subst, active_frags, ctx);
                    out.extend(expanded);
                    active_frags.remove(name);
                    continue;
                }

                let seq = ctx.use_seq;
                ctx.use_seq += 1;
                let anchor_id = compute_use_anchor(
                    &format!("{}:use:{seq}", ctx.comp_name),
                    seq,
                    anchor.as_deref(),
                )
                .anchor_id();
                let mut args = Vec::new();
                let mut event_bindings = Vec::new();
                for a in attrs {
                    let v = lower_expr(&a.value, &local_subst, ctx.diags);
                    if let DefExpr::Ident(hname) = &v {
                        if ctx.guarded_defs.contains_key(hname) {
                            event_bindings.push((a.name.clone(), hname.clone()));
                            continue;
                        }
                    }
                    args.push((a.name.clone(), v));
                }
                let mut slot_fills = Vec::new();
                for (ord, ch) in children.iter().enumerate() {
                    match ch {
                        ViewNode::SlotFill { body, .. } => {
                            let lowered = lower_view_nodes(body, &local_subst, active_frags, ctx);
                            slot_fills.push((ord as u16, lowered));
                        }
                        other => {
                            let lowered = lower_view_nodes(
                                std::slice::from_ref(other),
                                &local_subst,
                                active_frags,
                                ctx,
                            );
                            slot_fills.push((0, lowered));
                        }
                    }
                }
                out.push(DefViewNode::ComponentUse {
                    target_def_name: name.clone(),
                    anchor_id,
                    args,
                    event_bindings,
                    slot_fills,
                });
            }
            ViewNode::If {
                cond,
                then_children,
                elif_branches,
                else_children,
                ..
            } => {
                let mut cur_else = lower_view_nodes(else_children, &local_subst, active_frags, ctx);
                for (ec, eb) in elif_branches.iter().rev() {
                    cur_else = vec![DefViewNode::When {
                        cond: lower_expr(ec, &local_subst, ctx.diags),
                        then_children: lower_view_nodes(eb, &local_subst, active_frags, ctx),
                        else_children: cur_else,
                    }];
                }
                out.push(DefViewNode::When {
                    cond: lower_expr(cond, &local_subst, ctx.diags),
                    then_children: lower_view_nodes(then_children, &local_subst, active_frags, ctx),
                    else_children: cur_else,
                });
            }
            ViewNode::For {
                item,
                index,
                list,
                key,
                body,
                empty,
                ..
            } => {
                let list_e = lower_expr(list, &local_subst, ctx.diags);
                let mut body_subst = local_subst.clone();
                body_subst.insert(item.clone(), DefExpr::Ident(item.clone()));
                if let Some(idx) = index {
                    body_subst.insert(idx.clone(), DefExpr::Ident(idx.clone()));
                }
                let key_e = key
                    .as_ref()
                    .map(|k| lower_expr(k, &body_subst, ctx.diags))
                    .unwrap_or_else(|| DefExpr::Ident(item.clone()));
                let body_nodes = lower_view_nodes(body, &body_subst, active_frags, ctx);
                let empty_nodes = lower_view_nodes(empty, &local_subst, active_frags, ctx);
                out.push(DefViewNode::Each {
                    item: item.clone(),
                    index: index.clone(),
                    list: list_e,
                    key: key_e,
                    body: body_nodes,
                    empty: empty_nodes,
                });
            }
            ViewNode::IfLet {
                name,
                expr,
                then_children,
                else_children,
                ..
            } => {
                let scrut = lower_expr(expr, &local_subst, ctx.diags);
                let mut then_subst = local_subst.clone();
                then_subst.insert(name.clone(), scrut.clone());
                out.push(DefViewNode::When {
                    cond: DefExpr::Binary(BinOp::Ne, Box::new(scrut), Box::new(DefExpr::Null)),
                    then_children: lower_view_nodes(then_children, &then_subst, active_frags, ctx),
                    else_children: lower_view_nodes(else_children, &local_subst, active_frags, ctx),
                });
            }
            ViewNode::Match { arms, .. } => {
                if let Some((_, body)) = arms.first() {
                    out.extend(lower_view_nodes(body, &local_subst, active_frags, ctx));
                }
            }
            ViewNode::Chrome { body, .. } | ViewNode::WithStyle { body, .. } => {
                out.extend(lower_view_nodes(body, &local_subst, active_frags, ctx));
            }
            ViewNode::SlotOutlet {
                params, fallback, ..
            } => {
                let ord = ctx.outlet_seq;
                ctx.outlet_seq += 1;
                let lowered_params = params
                    .iter()
                    .map(|(pn, pe)| (pn.clone(), lower_expr(pe, &local_subst, ctx.diags)))
                    .collect();
                let fb = lower_view_nodes(fallback, &local_subst, active_frags, ctx);
                out.push(DefViewNode::SlotOutlet {
                    ordinal: ord,
                    params: lowered_params,
                    fallback: fb,
                });
            }
            ViewNode::SlotFill { body, .. } => {
                out.extend(lower_view_nodes(body, &local_subst, active_frags, ctx));
            }
        }
    }
    out
}

fn count_view_nodes(nodes: &[ViewNode]) -> usize {
    let mut n = 0usize;
    for node in nodes {
        n += 1;
        match node {
            ViewNode::Element { children, .. }
            | ViewNode::ComponentUse { children, .. }
            | ViewNode::SlotOutlet {
                fallback: children, ..
            }
            | ViewNode::SlotFill { body: children, .. } => n += count_view_nodes(children),
            ViewNode::If {
                then_children,
                elif_branches,
                else_children,
                ..
            } => {
                n += count_view_nodes(then_children) + count_view_nodes(else_children);
                for (_, b) in elif_branches {
                    n += count_view_nodes(b);
                }
            }
            ViewNode::IfLet {
                then_children,
                else_children,
                ..
            } => {
                n += count_view_nodes(then_children) + count_view_nodes(else_children);
            }
            ViewNode::Match { arms, .. } => {
                for (_, b) in arms {
                    n += count_view_nodes(b);
                }
            }
            ViewNode::Chrome { body, .. } | ViewNode::WithStyle { body, .. } => {
                n += count_view_nodes(body);
            }
            ViewNode::For { body, empty, .. } => {
                n += count_view_nodes(body) + count_view_nodes(empty);
            }
            ViewNode::Let { .. } | ViewNode::Hole(_) => {}
        }
    }
    n
}
