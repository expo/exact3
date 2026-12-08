//! Pass 2: Per-def typed HIR, acyclic multi-module resolution, `ModuleInterface`
//! extraction, guard/optimistic/float-key verification, and `check_no_holes`
//! release choke point (`LLP 1226.000` D2, `LLP 1228.003` D2).

use crate::a11y::{check_component_a11y, summarize_fragment};
use crate::cst::{
    BinOp, ComponentDecl, DefDecl, Expr, FragmentDecl, MatchPattern, OnDecl, SlateDiag,
    SlateModule, Stmt, StyleDecl, SumVariant, TypeExpr, UnOp, ViewNode,
};
use crate::hir_checks::{
    check_bounded_list_init, check_handler_optimistic_reads, check_match_patterns,
    check_on_signature, check_redundant_send_pending_guard, check_routes, check_with_style_props,
    derive_module_capabilities, topo_components, topo_modules,
};
pub use crate::hir_checks::{collect_expr_idents, compute_use_anchor};
use contract_hir_api::{
    ComponentA11ySummary, ComponentInterface, DeclKind, DefId, DesignInput, DesignOutputs,
    FnSummary, GuardPolarity, HirExprId, ModuleId, ModuleInterface, Resolution, Span, Ty,
};
use std::collections::{BTreeMap, BTreeSet};

/// One recorded dev-only bidirectional typed hole `?` (`LLP 1225.000` D1, `LLP 1226.000` D2.4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HirHole {
    pub span: Span,
    pub expected: Ty,
}

/// Typed HIR for one compiled component declaration.
#[derive(Clone, Debug)]
pub struct HirComponent {
    pub def_id: DefId,
    pub decl: ComponentDecl,
    pub prop_types: Vec<Ty>,
    pub state_types: Vec<Ty>,
    pub derive_types: Vec<Ty>,
    pub expr_types: Vec<Ty>,
    pub resolutions: Vec<Resolution>,
    pub guarded_defs: BTreeMap<String, bool>,
    pub optimistic_slots: BTreeSet<String>,
    pub prop_flows_to_load: u64,
    pub a11y: ComponentA11ySummary,
}

/// Whole-program typed HIR across an acyclic module DAG.
#[derive(Clone, Debug)]
pub struct HirProgram {
    pub modules: Vec<SlateModule>,
    pub interfaces: BTreeMap<ModuleId, ModuleInterface>,
    /// Topological order of components (`[root_last]` or `[entry_first]` — leaves before callers,
    /// with `entry_component` as the root app component).
    pub components: Vec<HirComponent>,
    pub entry_component: usize,
    pub holes: Vec<HirHole>,
    pub design_outputs: DesignOutputs,
}

/// Single release lowering choke point (`LLP 1225.000` D1, `LLP 1228.003` S1 W1):
/// refuses any unclosed `?` hole from entering `DefIr` or `Plan` emission.
pub fn check_no_holes(hir: &HirProgram) -> Result<(), Vec<SlateDiag>> {
    if hir.holes.is_empty() {
        return Ok(());
    }
    Err(hir
        .holes
        .iter()
        .map(|h| {
            SlateDiag::new(
                "H001",
                format!(
                    "unclosed typed hole `?` (expected {:?}) cannot enter release lowering",
                    h.expected
                ),
                h.span,
            )
            .with_fix("replace `?` with a concrete expression or view node")
        })
        .collect())
}

/// Resolve and typecheck an acyclic multi-module graph into [`HirProgram`].
///
/// `modules` is a map from module path (e.g. `"app.contract"`, `"./parts.contract"`) to parsed
/// [`SlateModule`], with `entry_path` naming the root module.
pub fn check_modules(
    modules: &BTreeMap<String, SlateModule>,
    entry_path: &str,
    design: &DesignInput,
) -> Result<HirProgram, Vec<SlateDiag>> {
    let mut diags = Vec::new();
    let order = topo_modules(modules, entry_path, &mut diags);
    if !diags.is_empty() {
        return Err(diags);
    }

    let mut interfaces = BTreeMap::<ModuleId, ModuleInterface>::new();
    let mut ordered_modules = Vec::with_capacity(order.len());
    let mut all_components = Vec::new();
    let mut all_holes = Vec::new();
    let mut design_outputs = DesignOutputs::default();
    let mut global_comp_ifaces = BTreeMap::<String, ComponentInterface>::new();
    let mut global_types = BTreeMap::<String, Ty>::new();
    let mut global_sums = BTreeMap::<String, Vec<SumVariant>>::new();
    let mut global_fns = BTreeMap::<String, (Vec<Ty>, Ty)>::new();
    let mut global_styles = BTreeMap::<String, StyleDecl>::new();

    for path in &order {
        let m = &modules[path];
        ordered_modules.push(m.clone());
        check_routes(&m.routes, &mut diags);
        for t in &m.types {
            if let TypeExpr::Sum(variants) = &t.body {
                global_sums.insert(t.name.clone(), variants.clone());
                global_types.insert(t.name.clone(), Ty::Named(t.name.clone()));
            } else {
                global_types.insert(t.name.clone(), resolve_type_expr(&t.body, &global_types));
            }
        }
        for e in &m.enums {
            global_sums.insert(e.name.clone(), e.variants.clone());
            global_types.insert(e.name.clone(), Ty::Named(e.name.clone()));
        }
        for st in &m.styles {
            global_styles.insert(st.name.clone(), st.clone());
        }
        let mut iface = ModuleInterface {
            module: m.module,
            capabilities: derive_module_capabilities(m),
            ..Default::default()
        };
        for t in &m.types {
            if t.exported {
                iface
                    .types
                    .insert(t.name.clone(), resolve_type_expr(&t.body, &global_types));
            }
        }
        for f in &m.pure_fns {
            let params: Vec<Ty> = f
                .params
                .iter()
                .map(|(_, ty)| resolve_type_expr(ty, &global_types))
                .collect();
            let ret = f
                .ret
                .as_ref()
                .map(|ty| resolve_type_expr(ty, &global_types))
                .unwrap_or(Ty::Unit);
            global_fns.insert(f.name.clone(), (params.clone(), ret.clone()));
            let summary = FnSummary {
                pure: true,
                total: true,
                param_count: params.len() as u16,
                own_list_param_mask: 0,
                int_range: None,
            };
            if f.exported {
                iface
                    .pure_fns
                    .insert(f.name.clone(), (params, ret, summary));
            }
        }

        // Order components within this module bottom-up (callees before callers) so
        // compositional a11y and `prop_flows_to_load` run in a single DAG pass!
        let comp_order = topo_components(&m.components, &mut diags);
        for &ci in &comp_order {
            let comp = &m.components[ci];
            let checked = check_component(
                m.module,
                comp,
                &global_types,
                &global_sums,
                &global_fns,
                &global_comp_ifaces,
                &global_styles,
                design,
                &mut design_outputs,
                &mut all_holes,
                &mut diags,
            );
            let comp_iface = ComponentInterface {
                name: comp.name.clone(),
                exported: comp.exported,
                props: comp
                    .props
                    .iter()
                    .zip(&checked.prop_types)
                    .map(|(p, t)| (p.name.clone(), t.clone()))
                    .collect(),
                events: comp
                    .props
                    .iter()
                    .zip(&checked.prop_types)
                    .filter_map(|(p, t)| match t {
                        Ty::Event(args) => {
                            Some((p.name.clone(), args.clone(), GuardPolarity::Disabled))
                        }
                        _ => None,
                    })
                    .collect(),
                slots: checked
                    .a11y
                    .outlets
                    .keys()
                    .map(|&ord| (ord, Vec::new()))
                    .collect(),
                prop_flows_to_load: checked.prop_flows_to_load,
                a11y: checked.a11y.clone(),
            };
            global_comp_ifaces.insert(comp.name.clone(), comp_iface.clone());
            if comp.exported {
                iface.components.insert(comp.name.clone(), comp_iface);
            }
            all_components.push(checked);
        }
        interfaces.insert(m.module, iface);
    }

    if !diags.is_empty() {
        return Err(diags);
    }
    if all_components.is_empty() {
        return Err(vec![SlateDiag::new(
            "H002",
            "program declares no components",
            Span::default(),
        )]);
    }

    // Entry component is the first component declared in the entry module.
    let entry_mod = &modules[entry_path];
    let entry_name = entry_mod
        .components
        .first()
        .map(|c| c.name.as_str())
        .unwrap_or("");
    let entry_component = all_components
        .iter()
        .position(|c| c.def_id.module == entry_mod.module && c.decl.name == entry_name)
        .unwrap_or(all_components.len() - 1);

    Ok(HirProgram {
        modules: ordered_modules,
        interfaces,
        components: all_components,
        entry_component,
        holes: all_holes,
        design_outputs,
    })
}

pub fn resolve_type_expr(te: &TypeExpr, named: &BTreeMap<String, Ty>) -> Ty {
    match te {
        TypeExpr::Name(n) => match n.as_str() {
            "int" | "number" => Ty::Int,
            "float" => Ty::Float,
            "bool" => Ty::Bool,
            "string" | "str" => Ty::Str,
            "unit" => Ty::Unit,
            "Color" => Ty::Color,
            "Style" => Ty::Style,
            "Url" => Ty::Url,
            "id" => Ty::Id(String::new()),
            other => named
                .get(other)
                .cloned()
                .unwrap_or_else(|| Ty::Named(other.to_string())),
        },
        TypeExpr::Option(inner) => Ty::Option(Box::new(resolve_type_expr(inner, named))),
        TypeExpr::List(inner) | TypeExpr::BoundedList(inner, _) => {
            Ty::List(Box::new(resolve_type_expr(inner, named)))
        }
        TypeExpr::Id(brand) => Ty::Id(brand.clone()),
        TypeExpr::IdCarrier(brand, carrier) => Ty::Id(format!("{brand}:{carrier}")),
        TypeExpr::Record(fields) => Ty::Record(
            fields
                .iter()
                .map(|(k, v)| (k.clone(), resolve_type_expr(v, named)))
                .collect(),
        ),
        TypeExpr::Sum(_) => Ty::Named("Sum".into()),
        TypeExpr::Refined(inner, _) => resolve_type_expr(inner, named),
        TypeExpr::Event(params) => {
            Ty::Event(params.iter().map(|p| resolve_type_expr(p, named)).collect())
        }
    }
}

struct CheckCtx<'a> {
    types: &'a BTreeMap<String, Ty>,
    sums: &'a BTreeMap<String, Vec<SumVariant>>,
    fns: &'a BTreeMap<String, (Vec<Ty>, Ty)>,
    props: BTreeMap<String, (u32, Ty)>,
    states: BTreeMap<String, (u32, Ty)>,
    derives: BTreeMap<String, (u32, Ty)>,
    injects: BTreeMap<String, Ty>,
    loads: BTreeMap<String, u32>,
    sends: BTreeMap<String, u32>,
    defs: BTreeMap<String, (u32, bool)>,
    events: BTreeMap<String, (u32, Vec<Ty>)>,
    locals: Vec<BTreeMap<String, (u32, Ty)>>,
    expr_types: Vec<Ty>,
    resolutions: Vec<Resolution>,
    holes: &'a mut Vec<HirHole>,
    diags: &'a mut Vec<SlateDiag>,
    design: &'a DesignInput,
    design_outputs: &'a mut DesignOutputs,
}

impl<'a> CheckCtx<'a> {
    fn record_expr(&mut self, ty: Ty, res: Resolution) -> HirExprId {
        let id = HirExprId(self.expr_types.len() as u32);
        self.expr_types.push(ty);
        self.resolutions.push(res);
        id
    }

    fn lookup(&self, name: &str) -> (Ty, Resolution) {
        for scope in self.locals.iter().rev() {
            if let Some((idx, ty)) = scope.get(name) {
                return (ty.clone(), Resolution::Local(*idx));
            }
        }
        if let Some((idx, ty)) = self.props.get(name) {
            return (ty.clone(), Resolution::Prop(*idx));
        }
        if let Some((idx, ty)) = self.states.get(name) {
            return (ty.clone(), Resolution::State(*idx));
        }
        if let Some((idx, ty)) = self.derives.get(name) {
            return (ty.clone(), Resolution::Derive(*idx));
        }
        if let Some(ty) = self.injects.get(name) {
            return (ty.clone(), Resolution::Builtin(name.to_string()));
        }
        if let Some(&idx) = self.loads.get(name) {
            return (Ty::Named("Load".into()), Resolution::Load(idx));
        }
        if let Some(&idx) = self.sends.get(name) {
            return (Ty::Named("Send".into()), Resolution::Send(idx));
        }
        if let Some((idx, _)) = self.defs.get(name) {
            return (Ty::Unit, Resolution::Action(*idx));
        }
        if let Some((idx, args)) = self.events.get(name) {
            return (Ty::Event(args.clone()), Resolution::Event(*idx));
        }
        if let Some((_, ret)) = self.fns.get(name) {
            return (ret.clone(), Resolution::Builtin(name.to_string()));
        }
        if self.design.tokens.contains_key(name) {
            return (Ty::Color, Resolution::Builtin(name.to_string()));
        }
        if matches!(
            name,
            "env"
                | "props"
                | "Color"
                | "IntToFloat"
                | "truncToInt"
                | "roundToInt"
                | "floorToInt"
                | "round"
                | "floor"
                | "ceil"
                | "min"
                | "max"
                | "abs"
                | "clamp"
                | "trim"
                | "t"
                | "formatId"
                | "parseId"
                | "performanceNow"
                | "exactTime"
                | "exactAccount"
                | "exactSignIn"
                | "exactSignOut"
                | "empty"
                | "isEmpty"
                | "alpha"
                | "scalarOrder"
                | "localeOrder"
        ) {
            return (Ty::Unit, Resolution::Builtin(name.to_string()));
        }
        (Ty::Unit, Resolution::Unresolved)
    }

    fn check_id_compat(&mut self, expected: &Ty, actual: &Ty, span: Span, context: &str) {
        if let Ty::Id(exp_brand) = expected {
            match actual {
                Ty::Hole => {}
                Ty::Id(act_brand) if act_brand == exp_brand || act_brand.is_empty() => {}
                _ => {
                    self.diags.push(SlateDiag::new(
                        "H019",
                        format!(
                            "nominal ID mismatch in {context}: expected `Id<{exp_brand}>`, got `{actual:?}` (`LLP 1229.001` D3.2)"
                        ),
                        span,
                    ));
                }
            }
        }
    }

    fn infer_expr(&mut self, expr: &Expr, expected: Option<&Ty>) -> Ty {
        match expr {
            Expr::Int(_, _) => {
                self.record_expr(Ty::Int, Resolution::Unresolved);
                Ty::Int
            }
            Expr::Float(_, _) => {
                self.record_expr(Ty::Float, Resolution::Unresolved);
                Ty::Float
            }
            Expr::UnitLit(_, _) => {
                self.record_expr(Ty::Style, Resolution::Unresolved);
                Ty::Style
            }
            Expr::Bool(_, _) => {
                self.record_expr(Ty::Bool, Resolution::Unresolved);
                Ty::Bool
            }
            Expr::Str(_, _) | Expr::Anchor(_, _) => {
                self.record_expr(Ty::Str, Resolution::Unresolved);
                Ty::Str
            }
            Expr::HexColor(_, _) => {
                self.record_expr(Ty::Color, Resolution::Unresolved);
                Ty::Color
            }
            Expr::Null(_) => {
                self.record_expr(Ty::Null, Resolution::Unresolved);
                Ty::Null
            }
            Expr::Hole(span) => {
                let exp = expected.cloned().unwrap_or(Ty::Hole);
                self.holes.push(HirHole {
                    span: *span,
                    expected: exp,
                });
                self.record_expr(Ty::Hole, Resolution::Unresolved);
                Ty::Hole
            }
            Expr::Ident(name, span) => {
                if self.design.tokens.contains_key(name) {
                    self.design_outputs.used_tokens.insert(name.clone());
                }
                let (ty, res) = self.lookup(name);
                if let Some(exp) = expected {
                    self.check_id_compat(exp, &ty, *span, &format!("identifier `{name}`"));
                }
                self.record_expr(ty.clone(), res);
                ty
            }
            Expr::Interpolated(parts, _) => {
                for p in parts {
                    self.infer_expr(p, None);
                }
                self.record_expr(Ty::Str, Resolution::Unresolved);
                Ty::Str
            }
            Expr::Unary { op, expr, .. } => {
                let inner = self.infer_expr(expr, None);
                let out = match op {
                    UnOp::Not => Ty::Bool,
                    UnOp::Neg => {
                        if inner == Ty::Float {
                            Ty::Float
                        } else {
                            Ty::Int
                        }
                    }
                };
                self.record_expr(out.clone(), Resolution::Unresolved);
                out
            }
            Expr::Binary {
                op,
                left,
                right,
                span,
            } => {
                let lt = self.infer_expr(left, None);
                let rt = self.infer_expr(right, None);
                let out = if lt == Ty::Hole || rt == Ty::Hole {
                    Ty::Hole
                } else {
                    match op {
                        BinOp::Eq
                        | BinOp::Ne
                        | BinOp::Lt
                        | BinOp::Le
                        | BinOp::Gt
                        | BinOp::Ge
                        | BinOp::And
                        | BinOp::Or => Ty::Bool,
                        BinOp::Add if lt == Ty::Str || rt == Ty::Str => Ty::Str,
                        BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem => {
                            if (lt == Ty::Int && rt == Ty::Float)
                                || (lt == Ty::Float && rt == Ty::Int)
                            {
                                self.diags.push(
                                    SlateDiag::new(
                                        "H020",
                                        "cannot mix `int` and `float` implicitly; convert with `IntToFloat(...)` (`LLP 1229.001` D3.2)",
                                        *span,
                                    )
                                    .with_fix("wrap the `int` operand in `IntToFloat(...)`"),
                                );
                                Ty::Float
                            } else if lt == Ty::Float || rt == Ty::Float {
                                Ty::Float
                            } else {
                                Ty::Int
                            }
                        }
                    }
                };
                self.record_expr(out.clone(), Resolution::Unresolved);
                out
            }
            Expr::Coalesce { left, right, .. } => {
                let lt = self.infer_expr(left, None);
                let rt = self.infer_expr(right, expected);
                let out = match lt {
                    Ty::Option(inner) => *inner,
                    Ty::Null => rt,
                    other => other,
                };
                self.record_expr(out.clone(), Resolution::Unresolved);
                out
            }
            Expr::Ternary { cond, yes, no, .. } => {
                self.infer_expr(cond, Some(&Ty::Bool));
                let yt = self.infer_expr(yes, expected);
                let nt = self.infer_expr(no, expected);
                let out = if yt == Ty::Hole { nt } else { yt };
                self.record_expr(out.clone(), Resolution::Unresolved);
                out
            }
            Expr::Field {
                base, field, span, ..
            } => {
                // `props.foo` reads declared component prop `foo` directly (`LLP 1229.001` D5.1).
                if let Expr::Ident(bname, _) = base.as_ref() {
                    if bname == "props" {
                        if let Some((idx, ty)) = self.props.get(field) {
                            let ty = ty.clone();
                            self.record_expr(ty.clone(), Resolution::Prop(*idx));
                            return ty;
                        }
                    }
                }
                let bt = self.infer_expr(base, None);
                if bt == Ty::Str && field == "length" {
                    self.diags.push(
                        SlateDiag::new(
                            "H018",
                            "bare `string.length` is removed in Slate v1; use `.scalars` (Unicode scalars), `.utf16Length`, or `.utf8Bytes` (`LLP 1229.001` D3.1)",
                            *span,
                        )
                        .with_fix("replace `.length` with `.scalars` (or `.utf16Length` at host/IME seams)"),
                    );
                }
                let out = match (&bt, field.as_str()) {
                    (Ty::Str, "scalars" | "utf8Bytes" | "utf16Length" | "length") => Ty::Int,
                    (Ty::List(_), "length") => Ty::Int,
                    (Ty::Record(fields), f) => fields
                        .iter()
                        .find(|(k, _)| k == f)
                        .map(|(_, t)| t.clone())
                        .unwrap_or(Ty::Unit),
                    (
                        _,
                        "idle" | "busy" | "ok" | "failed" | "refreshing" | "loading" | "current"
                        | "settled" | "pending" | "faulted" | "atCapacity",
                    ) => Ty::Bool,
                    _ => Ty::Unit,
                };
                self.record_expr(out.clone(), Resolution::Unresolved);
                out
            }
            Expr::Index { base, index, .. } => {
                let bt = self.infer_expr(base, None);
                let _ = self.infer_expr(index, Some(&Ty::Int));
                let out = match bt {
                    Ty::List(inner) => *inner,
                    _ => Ty::Unit,
                };
                self.record_expr(out.clone(), Resolution::Unresolved);
                out
            }
            Expr::Call { callee, args, span } => {
                let method_recv = match callee.as_ref() {
                    Expr::Field { base, field, .. } => {
                        Some((self.infer_expr(base, None), field.as_str()))
                    }
                    _ => {
                        let _ = self.infer_expr(callee, None);
                        None
                    }
                };
                let mut arg_tys = Vec::with_capacity(args.len());
                for a in args {
                    arg_tys.push(self.infer_expr(a, None));
                }
                let out = if let Some((bt, method)) = method_recv {
                    match method {
                        "indexOf" | "lastIndexOf" => Ty::Int,
                        "includes" | "startsWith" | "endsWith" | "isEmpty" | "some" | "every" => {
                            Ty::Bool
                        }
                        "trim" | "toLowerCase" | "toUpperCase" | "toString" | "toFixed"
                        | "join" | "replace" | "padStart" | "padEnd" => Ty::Str,
                        "slice" | "concat" | "filter" | "reverse" | "sortBy" => bt,
                        _ => Ty::Unit,
                    }
                } else if let Expr::Ident(cname, _) = callee.as_ref() {
                    if let Some((param_tys, ret_ty)) = self.fns.get(cname).cloned() {
                        for (pt, (at, aexpr)) in param_tys.iter().zip(arg_tys.iter().zip(args)) {
                            self.check_id_compat(pt, at, aexpr.span(), &format!("call `{cname}`"));
                        }
                        ret_ty
                    } else {
                        match cname.as_str() {
                            "IntToFloat" | "performanceNow" | "round" | "floor" | "ceil" => {
                                Ty::Float
                            }
                            "truncToInt" | "roundToInt" | "floorToInt" | "indexOf" => Ty::Int,
                            "Color" | "alpha" => Ty::Color,
                            "trim" | "t" | "formatId" | "toLowerCase" | "toUpperCase"
                            | "toString" | "toFixed" | "join" => Ty::Str,
                            "isEmpty" | "includes" | "startsWith" | "endsWith" => Ty::Bool,
                            "clamp" | "min" | "max" | "abs" | "slice" => {
                                arg_tys.first().cloned().unwrap_or(Ty::Int)
                            }
                            s if s.starts_with("parseId<") => {
                                let inner = s.trim_start_matches("parseId<").trim_end_matches('>');
                                let brand = inner.split(',').next().unwrap_or("").to_string();
                                Ty::Id(brand)
                            }
                            _ => {
                                let _ = span;
                                Ty::Unit
                            }
                        }
                    }
                } else {
                    Ty::Unit
                };
                self.record_expr(out.clone(), Resolution::Unresolved);
                out
            }
            Expr::NamedArg { value, .. } => self.infer_expr(value, expected),
            Expr::With { base, fields, .. } => {
                let bt = self.infer_expr(base, expected);
                for (_, v) in fields {
                    self.infer_expr(v, None);
                }
                self.record_expr(bt.clone(), Resolution::Unresolved);
                bt
            }
            Expr::Match { subject, arms, .. } => {
                let st = self.infer_expr(subject, None);
                let pats: Vec<&MatchPattern> = arms.iter().map(|(p, _)| p).collect();
                check_match_patterns(&st, &pats, self.sums, self.diags);
                let mut out = Ty::Unit;
                for (pat, body) in arms {
                    let mut scope = BTreeMap::new();
                    bind_pattern_vars(pat, &mut scope);
                    self.locals.push(scope);
                    let bt = self.infer_expr(body, expected);
                    self.locals.pop();
                    if out == Ty::Unit && bt != Ty::Hole {
                        out = bt;
                    }
                }
                self.record_expr(out.clone(), Resolution::Unresolved);
                out
            }
            Expr::Lambda { params, body, .. } => {
                let mut scope = BTreeMap::new();
                for (i, p) in params.iter().enumerate() {
                    scope.insert(p.clone(), (i as u32, Ty::Unit));
                }
                self.locals.push(scope);
                let bt = self.infer_expr(body, None);
                self.locals.pop();
                self.record_expr(bt.clone(), Resolution::Unresolved);
                bt
            }
            Expr::Record { fields, .. } => {
                let ftys: Vec<(String, Ty)> = fields
                    .iter()
                    .map(|(k, v)| (k.clone(), self.infer_expr(v, None)))
                    .collect();
                let ty = Ty::Record(ftys);
                self.record_expr(ty.clone(), Resolution::Unresolved);
                ty
            }
            Expr::List { items, .. } => {
                let mut elem = Ty::Unit;
                for it in items {
                    let t = self.infer_expr(it, None);
                    if elem == Ty::Unit && t != Ty::Hole {
                        elem = t;
                    }
                }
                let ty = Ty::List(Box::new(elem));
                self.record_expr(ty.clone(), Resolution::Unresolved);
                ty
            }
        }
    }
}

fn bind_pattern_vars(pat: &MatchPattern, scope: &mut BTreeMap<String, (u32, Ty)>) {
    match pat {
        MatchPattern::Outcome { binders, .. } => {
            for b in binders {
                let idx = scope.len() as u32;
                scope.insert(b.clone(), (idx, Ty::Unit));
            }
        }
        MatchPattern::Variant { args, .. } => {
            for a in args {
                if let MatchPattern::Ident(name, _) = a {
                    let idx = scope.len() as u32;
                    scope.insert(name.clone(), (idx, Ty::Unit));
                } else {
                    bind_pattern_vars(a, scope);
                }
            }
        }
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn check_component(
    module: ModuleId,
    comp: &ComponentDecl,
    global_types: &BTreeMap<String, Ty>,
    global_sums: &BTreeMap<String, Vec<SumVariant>>,
    global_fns: &BTreeMap<String, (Vec<Ty>, Ty)>,
    callee_ifaces: &BTreeMap<String, ComponentInterface>,
    _global_styles: &BTreeMap<String, StyleDecl>,
    design: &DesignInput,
    design_outputs: &mut DesignOutputs,
    holes: &mut Vec<HirHole>,
    diags: &mut Vec<SlateDiag>,
) -> HirComponent {
    let mut ctx = CheckCtx {
        types: global_types,
        sums: global_sums,
        fns: global_fns,
        props: BTreeMap::new(),
        states: BTreeMap::new(),
        derives: BTreeMap::new(),
        injects: BTreeMap::new(),
        loads: BTreeMap::new(),
        sends: BTreeMap::new(),
        defs: BTreeMap::new(),
        events: BTreeMap::new(),
        locals: Vec::new(),
        expr_types: Vec::new(),
        resolutions: Vec::new(),
        holes,
        diags,
        design,
        design_outputs,
    };

    let mut prop_types = Vec::with_capacity(comp.props.len());
    let mut prop_idx = 0u32;
    let mut event_idx = 0u32;
    for p in &comp.props {
        let ty = resolve_type_expr(&p.ty, ctx.types);
        if let Ty::Event(args) = &ty {
            ctx.events.insert(p.name.clone(), (event_idx, args.clone()));
            event_idx += 1;
        } else {
            ctx.props.insert(p.name.clone(), (prop_idx, ty.clone()));
            prop_idx += 1;
        }
        prop_types.push(ty);
    }

    for (iname, ity, _) in &comp.injects {
        ctx.injects
            .insert(iname.clone(), resolve_type_expr(ity, ctx.types));
    }

    let mut state_types = Vec::with_capacity(comp.states.len());
    for (i, st) in comp.states.iter().enumerate() {
        check_bounded_list_init(st.ty.as_ref(), &st.init, st.span, ctx.diags);
        let declared = st.ty.as_ref().map(|t| resolve_type_expr(t, ctx.types));
        let inferred = ctx.infer_expr(&st.init, declared.as_ref());
        let ty = declared.unwrap_or(inferred);
        ctx.states.insert(st.name.clone(), (i as u32, ty.clone()));
        state_types.push(ty);
    }

    let mut derive_types = Vec::with_capacity(comp.derives.len());
    for (i, drv) in comp.derives.iter().enumerate() {
        let declared = drv.ty.as_ref().map(|t| resolve_type_expr(t, ctx.types));
        let inferred = ctx.infer_expr(&drv.expr, declared.as_ref());
        let ty = declared.unwrap_or(inferred);
        ctx.derives.insert(drv.name.clone(), (i as u32, ty.clone()));
        derive_types.push(ty);
    }

    for (_, pexpr, _) in &comp.provides {
        ctx.infer_expr(pexpr, None);
    }
    for task in &comp.tasks {
        if let Some(g) = &task.when_gate {
            ctx.infer_expr(g, Some(&Ty::Bool));
        }
        if let Some(k) = &task.key {
            ctx.infer_expr(k, None);
        }
    }

    for (i, ld) in comp.loads.iter().enumerate() {
        ctx.loads.insert(ld.name.clone(), i as u32);
    }
    let mut optimistic_slots = BTreeSet::new();
    for (i, sd) in comp.sends.iter().enumerate() {
        ctx.sends.insert(sd.name.clone(), i as u32);
        for (slot, expr, _) in &sd.optimistic {
            optimistic_slots.insert(slot.clone());
            ctx.infer_expr(expr, None);
        }
    }

    let mut guarded_defs = BTreeMap::new();
    for (i, def) in comp.defs.iter().enumerate() {
        let guarded = def.when_guard.is_some();
        ctx.defs.insert(def.name.clone(), (i as u32, guarded));
        guarded_defs.insert(def.name.clone(), guarded);
    }

    // Track `prop_flows_to_load` bitset and refuse optimistic slots in `load` gates/args!
    let mut prop_flows_to_load = 0u64;
    for ld in &comp.loads {
        let mut refs = BTreeSet::new();
        for a in &ld.args {
            ctx.infer_expr(a, None);
            collect_expr_idents(a, &mut refs);
        }
        if let Some(g) = &ld.when_gate {
            ctx.infer_expr(g, Some(&Ty::Bool));
            collect_expr_idents(g, &mut refs);
        }
        for name in &refs {
            if optimistic_slots.contains(name) {
                ctx.diags.push(SlateDiag::new(
                    "H010",
                    format!(
                        "optimistic state `{name}` cannot be read inside `load {}` gate or arguments (`LLP 1227.002` D4)",
                        ld.name
                    ),
                    ld.span,
                ));
            }
            if let Some((pidx, _)) = ctx.props.get(name) {
                if *pidx < 64 {
                    prop_flows_to_load |= 1u64 << *pidx;
                }
            }
        }
    }

    // Check `def` handlers: when-guard purity, `!s.pending` refusal, shadowing, post-`emit`,
    // and direct/transitive optimistic-cell reads.
    check_handler_optimistic_reads(comp, &optimistic_slots, ctx.diags);
    for def in &comp.defs {
        check_redundant_send_pending_guard(def, ctx.diags);
        check_def_body(def, &mut ctx);
    }
    for on in &comp.ons {
        check_on_signature(on, ctx.diags);
        check_on_body(on, &mut ctx);
    }

    // Check component-private fragments once in definition scope (preserving `?` holes!).
    let callee_a11y: BTreeMap<String, ComponentA11ySummary> = callee_ifaces
        .iter()
        .map(|(k, v)| (k.clone(), v.a11y.clone()))
        .collect();
    let mut frag_a11y = BTreeMap::new();
    for frag in &comp.fragments {
        check_fragment_in_def_scope(frag, &mut ctx);
        let s = summarize_fragment(&frag.view, &callee_a11y, &frag_a11y);
        frag_a11y.insert(frag.name.clone(), s);
    }

    // Check view expressions, float-key ban, guard-derived control conflicts,
    // cross-component `prop_flows_to_load` optimistic checks, and anchor collisions!
    let mut seen_anchors = BTreeSet::new();
    check_view_nodes(
        &comp.view,
        &mut ctx,
        callee_ifaces,
        &optimistic_slots,
        &mut prop_flows_to_load,
        &mut seen_anchors,
    );

    let a11y = check_component_a11y(&comp.name, &comp.view, &callee_a11y, &frag_a11y, ctx.diags);

    HirComponent {
        def_id: DefId::new(module, DeclKind::Component, &comp.name),
        decl: comp.clone(),
        prop_types,
        state_types,
        derive_types,
        expr_types: ctx.expr_types,
        resolutions: ctx.resolutions,
        guarded_defs,
        optimistic_slots,
        prop_flows_to_load,
        a11y,
    }
}

fn check_def_body(def: &DefDecl, ctx: &mut CheckCtx<'_>) {
    let mut scope = BTreeMap::new();
    for (i, (pn, pt)) in def.params.iter().enumerate() {
        if ctx.states.contains_key(pn) || ctx.derives.contains_key(pn) {
            ctx.diags.push(SlateDiag::new(
                "H016",
                format!(
                    "handler parameter `{pn}` in `def {}` shadows a component state cell or derive (`LLP 1229.001` D4.1)",
                    def.name
                ),
                def.span,
            ));
        }
        scope.insert(pn.clone(), (i as u32, resolve_type_expr(pt, ctx.types)));
    }
    if let Some(guard) = &def.when_guard {
        ctx.infer_expr(guard, Some(&Ty::Bool));
        let mut refs = BTreeSet::new();
        collect_expr_idents(guard, &mut refs);
        for (pn, _) in &def.params {
            if refs.contains(pn) {
                ctx.diags.push(SlateDiag::new(
                    "H011",
                    format!(
                        "`when` guard on `def {}` may not read raw event parameter `{pn}` (`LLP 1225.000` D3)",
                        def.name
                    ),
                    guard.span(),
                ));
            }
        }
    }
    ctx.locals.push(scope);
    let mut saw_emit = false;
    check_stmts(&def.body, ctx, &mut saw_emit);
    ctx.locals.pop();
}

fn check_on_body(on: &OnDecl, ctx: &mut CheckCtx<'_>) {
    let mut scope = BTreeMap::new();
    for (i, p) in on.params.iter().enumerate() {
        if ctx.states.contains_key(p) || ctx.derives.contains_key(p) {
            ctx.diags.push(SlateDiag::new(
                "H016",
                format!(
                    "`on` parameter `{p}` shadows a component state cell or derive (`LLP 1229.001` D4.1)"
                ),
                on.span,
            ));
        }
        scope.insert(p.clone(), (i as u32, Ty::Unit));
    }
    ctx.locals.push(scope);
    let mut saw_emit = false;
    check_stmts(&on.body, ctx, &mut saw_emit);
    ctx.locals.pop();
}

fn check_stmts(stmts: &[Stmt], ctx: &mut CheckCtx<'_>, saw_emit: &mut bool) {
    for stmt in stmts {
        match stmt {
            Stmt::Let {
                name,
                ty: ann,
                expr,
                span,
            } => {
                if ctx.states.contains_key(name) || ctx.derives.contains_key(name) {
                    ctx.diags.push(SlateDiag::new(
                        "H016",
                        format!(
                            "`let {name}` shadows a component state cell or derive (`LLP 1229.001` D4.1)"
                        ),
                        *span,
                    ));
                }
                check_no_post_emit_prop_read(expr, *saw_emit, *span, ctx);
                let expected = ann.as_ref().map(|t| resolve_type_expr(t, ctx.types));
                let inferred = ctx.infer_expr(expr, expected.as_ref());
                let ty = expected.unwrap_or(inferred);
                let scope = ctx.locals.last_mut().unwrap();
                let idx = scope.len() as u32;
                scope.insert(name.clone(), (idx, ty));
            }
            Stmt::Assign { target, expr, span } => {
                let target_ty = if let Some((_, ty)) = ctx.states.get(target) {
                    Some(ty.clone())
                } else {
                    ctx.locals
                        .iter()
                        .rev()
                        .find_map(|s| s.get(target).map(|(_, ty)| ty.clone()))
                };
                if target_ty.is_none() {
                    ctx.diags.push(SlateDiag::new(
                        "H017",
                        format!(
                            "cannot assign to undeclared state cell or local `{target}` (`LLP 1229.001` D4.1)"
                        ),
                        *span,
                    ));
                }
                check_no_post_emit_prop_read(expr, *saw_emit, *span, ctx);
                let val_ty = ctx.infer_expr(expr, target_ty.as_ref());
                if let Some(exp) = &target_ty {
                    ctx.check_id_compat(exp, &val_ty, *span, &format!("assignment to `{target}`"));
                }
            }
            Stmt::If {
                cond,
                then_body,
                elif_branches,
                else_body,
                span,
            } => {
                check_no_post_emit_prop_read(cond, *saw_emit, *span, ctx);
                ctx.infer_expr(cond, Some(&Ty::Bool));
                let mut t_emit = *saw_emit;
                check_stmts(then_body, ctx, &mut t_emit);
                let mut any_emit = t_emit;
                for (c, b) in elif_branches {
                    ctx.infer_expr(c, Some(&Ty::Bool));
                    let mut b_emit = *saw_emit;
                    check_stmts(b, ctx, &mut b_emit);
                    any_emit |= b_emit;
                }
                let mut e_emit = *saw_emit;
                check_stmts(else_body, ctx, &mut e_emit);
                *saw_emit = any_emit || e_emit;
            }
            Stmt::IfLet {
                name,
                expr,
                then_body,
                else_body,
                span,
            } => {
                if ctx.states.contains_key(name) || ctx.derives.contains_key(name) {
                    ctx.diags.push(SlateDiag::new(
                        "H016",
                        format!("`if let {name}` shadows a component state cell or derive"),
                        *span,
                    ));
                }
                check_no_post_emit_prop_read(expr, *saw_emit, *span, ctx);
                let scrut = ctx.infer_expr(expr, None);
                let inner_ty = match scrut {
                    Ty::Option(inner) => *inner,
                    other => other,
                };
                // Fresh inner scope for `then_body` so `name` NEVER leaks into `else_body`!
                let mut then_scope = BTreeMap::new();
                then_scope.insert(name.clone(), (0, inner_ty));
                ctx.locals.push(then_scope);
                let mut t_emit = *saw_emit;
                check_stmts(then_body, ctx, &mut t_emit);
                ctx.locals.pop();

                let mut e_emit = *saw_emit;
                // Flag any direct read of `name` inside `else_body` if not declared in outer scope!
                if !else_body.is_empty() && matches!(ctx.lookup(name).1, Resolution::Unresolved) {
                    check_undeclared_name_in_stmts(else_body, name, ctx.diags);
                }
                check_stmts(else_body, ctx, &mut e_emit);
                *saw_emit = t_emit || e_emit;
            }
            Stmt::Match {
                subject,
                arms,
                span,
            } => {
                check_no_post_emit_prop_read(subject, *saw_emit, *span, ctx);
                let st = ctx.infer_expr(subject, None);
                let pats: Vec<&MatchPattern> = arms.iter().map(|(p, _)| p).collect();
                check_match_patterns(&st, &pats, ctx.sums, ctx.diags);
                let mut any_emit = *saw_emit;
                for (pat, body) in arms {
                    let mut scope = BTreeMap::new();
                    bind_pattern_vars(pat, &mut scope);
                    ctx.locals.push(scope);
                    let mut b_emit = *saw_emit;
                    check_stmts(body, ctx, &mut b_emit);
                    ctx.locals.pop();
                    any_emit |= b_emit;
                }
                *saw_emit = any_emit;
            }
            Stmt::Return { expr, span } => {
                if let Some(e) = expr {
                    check_no_post_emit_prop_read(e, *saw_emit, *span, ctx);
                    ctx.infer_expr(e, None);
                }
            }
            Stmt::Send { args, span, .. } => {
                for a in args {
                    check_no_post_emit_prop_read(a, *saw_emit, *span, ctx);
                    ctx.infer_expr(a, None);
                }
            }
            Stmt::Emit { args, .. } => {
                for a in args {
                    ctx.infer_expr(a, None);
                }
                *saw_emit = true;
            }
            Stmt::Go { args, span, .. } => {
                for a in args {
                    check_no_post_emit_prop_read(a, *saw_emit, *span, ctx);
                    ctx.infer_expr(a, None);
                }
            }
            Stmt::Back { .. }
            | Stmt::Reload { .. }
            | Stmt::Reset { .. }
            | Stmt::Focus { .. }
            | Stmt::Abort { .. } => {}
            Stmt::Expr { expr, span } => {
                check_no_post_emit_prop_read(expr, *saw_emit, *span, ctx);
                ctx.infer_expr(expr, None);
            }
        }
    }
}

fn check_undeclared_name_in_stmts(stmts: &[Stmt], leaked: &str, diags: &mut Vec<SlateDiag>) {
    for s in stmts {
        let mut refs = BTreeSet::new();
        let span = match s {
            Stmt::Let { expr, span, .. }
            | Stmt::Assign { expr, span, .. }
            | Stmt::Expr { expr, span } => {
                collect_expr_idents(expr, &mut refs);
                *span
            }
            Stmt::Return {
                expr: Some(e),
                span,
            } => {
                collect_expr_idents(e, &mut refs);
                *span
            }
            Stmt::Send { args, span, .. } | Stmt::Emit { args, span, .. } => {
                for a in args {
                    collect_expr_idents(a, &mut refs);
                }
                *span
            }
            _ => continue,
        };
        if refs.contains(leaked) {
            diags.push(SlateDiag::new(
                "H017",
                format!(
                    "`if let` binding `{leaked}` is out of scope in `else:` (`LLP 1229.001` D4.1)"
                ),
                span,
            ));
        }
    }
}

fn check_no_post_emit_prop_read(expr: &Expr, saw_emit: bool, span: Span, ctx: &mut CheckCtx<'_>) {
    if !saw_emit {
        return;
    }
    let mut refs = BTreeSet::new();
    collect_expr_idents(expr, &mut refs);
    for name in refs {
        if ctx.props.contains_key(&name) {
            ctx.diags.push(SlateDiag::new(
                "H012",
                format!(
                    "reading component prop `{name}` after `emit` on the same path is refused (`LLP 1225.000` D2)"
                ),
                span,
            ));
        }
    }
}

#[path = "hir_view.rs"]
mod view_check;
use view_check::{check_fragment_in_def_scope, check_view_nodes};
