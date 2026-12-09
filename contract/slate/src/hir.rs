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
    check_no_quoted_light_dark, check_on_signature, check_redundant_send_pending_guard,
    check_routes, check_sum_variants_homogeneous, check_with_style_props,
    derive_module_capabilities, topo_components, topo_modules,
};
pub use crate::hir_checks::{collect_expr_idents, compute_use_anchor};
use crate::props_table::is_pure_color_prop;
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
    let mut global_sources = BTreeMap::<String, (Vec<Ty>, Ty)>::new();
    let mut global_collections = BTreeMap::<String, Ty>::new();
    let mut global_styles = BTreeMap::<String, StyleDecl>::new();
    let mut global_module_decls = BTreeMap::<String, Ty>::new();
    let mut total_mount_hooks = 0usize;

    for path in &order {
        let m = &modules[path];
        ordered_modules.push(m.clone());
        check_routes(&m.routes, &mut diags);
        for r in &m.routes {
            global_module_decls.insert(r.name.clone(), Ty::Unit);
        }
        for (tname, _, _) in &m.tokens {
            global_module_decls.insert(tname.clone(), Ty::Color);
        }
        for (tname, _, _) in &m.theme {
            global_module_decls.insert(tname.clone(), Ty::Color);
        }
        for t in &m.types {
            if let TypeExpr::Sum(variants) = &t.body {
                check_sum_variants_homogeneous(&t.name, variants, t.span, &mut diags);
                for v in variants {
                    if let SumVariant::Tag { name, .. } = v {
                        global_module_decls.insert(name.clone(), Ty::Named(t.name.clone()));
                    }
                }
                global_sums.insert(t.name.clone(), variants.clone());
                global_types.insert(t.name.clone(), Ty::Named(t.name.clone()));
            } else {
                global_types.insert(t.name.clone(), resolve_type_expr(&t.body, &global_types));
            }
        }
        for e in &m.enums {
            check_sum_variants_homogeneous(&e.name, &e.variants, e.span, &mut diags);
            for v in &e.variants {
                if let SumVariant::Tag { name, .. } = v {
                    global_module_decls.insert(name.clone(), Ty::Named(e.name.clone()));
                }
            }
            global_sums.insert(e.name.clone(), e.variants.clone());
            global_types.insert(e.name.clone(), Ty::Named(e.name.clone()));
        }
        for s in &m.sources {
            let params = s
                .params
                .iter()
                .map(|(_, ty)| resolve_type_expr(ty, &global_types))
                .collect();
            let ret = resolve_type_expr(&s.ret, &global_types);
            global_module_decls.insert(s.name.clone(), ret.clone());
            global_sources.insert(s.name.clone(), (params, ret));
        }
        for api in &m.apis {
            global_module_decls.insert(api.name.clone(), Ty::Unit);
            for s in &api.sources {
                let params: Vec<Ty> = s
                    .params
                    .iter()
                    .map(|(_, ty)| resolve_type_expr(ty, &global_types))
                    .collect();
                let ret = resolve_type_expr(&s.ret, &global_types);
                global_sources.insert(
                    format!("{}.{}", api.name, s.name),
                    (params.clone(), ret.clone()),
                );
                global_sources
                    .entry(s.name.clone())
                    .or_insert((params, ret));
            }
        }
        for c in &m.collections {
            let row_ty = global_types
                .get(&c.row_type)
                .cloned()
                .unwrap_or_else(|| Ty::Named(c.row_type.clone()));
            global_collections.insert(c.name.clone(), Ty::List(Box::new(row_ty)));
        }
        for st in &m.styles {
            for (k, v, _) in &st.props {
                if is_pure_color_prop(k) {
                    check_no_quoted_light_dark(v, k, &mut diags);
                }
            }
            for (_, props) in &st.states {
                for (k, v, _) in props {
                    if is_pure_color_prop(k) {
                        check_no_quoted_light_dark(v, k, &mut diags);
                    }
                }
            }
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
        for f in &m.pure_fns {
            check_pure_fn(
                f,
                &global_types,
                &global_sums,
                &global_fns,
                &global_sources,
                &global_collections,
                &global_styles,
                &global_module_decls,
                design,
                &mut design_outputs,
                &mut all_holes,
                &mut diags,
            );
        }

        // Order components within this module bottom-up (callees before callers) so
        // compositional a11y and `prop_flows_to_load` run in a single DAG pass!
        let comp_order = topo_components(&m.components, &mut diags);
        for &ci in &comp_order {
            let comp = &m.components[ci];
            for on in &comp.ons {
                if on.target.is_empty() && on.kind == "mount" {
                    total_mount_hooks += 1;
                    if total_mount_hooks > 64 {
                        diags.push(SlateDiag::new(
                            "H029",
                            "at most 64 static `on mount:` hooks are permitted per program (`LLP 1229.005` D3.3)",
                            on.span,
                        ));
                    }
                }
            }
            let checked = check_component(
                m.module,
                comp,
                &global_types,
                &global_sums,
                &global_fns,
                &global_sources,
                &global_collections,
                &global_comp_ifaces,
                &global_styles,
                &global_module_decls,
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

    // Entry component is the top-level root caller declared in the entry module (last in
    // bottom-up `topo_components` order, so helpers declared above the root never steal `def_id == 0`).
    let entry_mod = &modules[entry_path];
    let entry_component = all_components
        .iter()
        .rposition(|c| c.def_id.module == entry_mod.module)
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
        TypeExpr::Id(brand) => Ty::Id(format!("{brand}:string")),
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

#[derive(Clone, Debug)]
struct LoadMeta {
    idx: u32,
    ty: Ty,
    gated: bool,
    has_else: bool,
}

#[derive(Clone, Debug)]
struct SendMeta {
    idx: u32,
    params: Vec<Ty>,
    param_names: Vec<String>,
    reply: Ty,
    source: String,
    #[allow(dead_code)]
    is_keyed: bool,
}

struct CheckCtx<'a> {
    types: &'a BTreeMap<String, Ty>,
    sums: &'a BTreeMap<String, Vec<SumVariant>>,
    fns: &'a BTreeMap<String, (Vec<Ty>, Ty)>,
    sources: &'a BTreeMap<String, (Vec<Ty>, Ty)>,
    collections: &'a BTreeMap<String, Ty>,
    styles: &'a BTreeMap<String, StyleDecl>,
    comp_styles: BTreeSet<String>,
    module_decls: &'a BTreeMap<String, Ty>,
    in_pure_fn: bool,
    expected_return: Option<Ty>,
    props: BTreeMap<String, (u32, Ty)>,
    states: BTreeMap<String, (u32, Ty)>,
    derives: BTreeMap<String, (u32, Ty)>,
    injects: BTreeMap<String, Ty>,
    loads: BTreeMap<String, LoadMeta>,
    sends: BTreeMap<String, SendMeta>,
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

#[path = "hir_expr.rs"]
mod expr_check;

fn bind_pattern_vars(
    pat: &MatchPattern,
    scrutinee_ty: &Ty,
    sums: &BTreeMap<String, Vec<SumVariant>>,
    types: &BTreeMap<String, Ty>,
    scope: &mut BTreeMap<String, (u32, Ty)>,
) {
    match pat {
        MatchPattern::Outcome { tag, binders, .. } => {
            for (bi, b) in binders.iter().enumerate() {
                let idx = scope.len() as u32;
                let ty = match (tag.as_str(), bi, scrutinee_ty) {
                    ("ok" | "refreshing" | "stale", 0, Ty::Load(inner)) => (**inner).clone(),
                    ("ok", 0, Ty::Send(_, reply)) => (**reply).clone(),
                    ("err", 0, _) | ("stale", 1, _) => Ty::Named("Failure".into()),
                    _ => Ty::Unit,
                };
                scope.insert(b.clone(), (idx, ty));
            }
        }
        MatchPattern::Variant { name, args, .. } => {
            let field_tys: Vec<Ty> = match scrutinee_ty {
                Ty::Named(sum_name) => sums
                    .get(sum_name)
                    .and_then(|vs| {
                        vs.iter().find_map(|v| match v {
                            SumVariant::Tag { name: vn, params } if vn == name => Some(
                                params
                                    .iter()
                                    .map(|(_, pt)| resolve_type_expr(pt, types))
                                    .collect(),
                            ),
                            _ => None,
                        })
                    })
                    .unwrap_or_default(),
                _ => Vec::new(),
            };
            for (ai, a) in args.iter().enumerate() {
                let fty = field_tys.get(ai).cloned().unwrap_or(Ty::Unit);
                if let MatchPattern::Ident(bname, _) = a {
                    let idx = scope.len() as u32;
                    scope.insert(bname.clone(), (idx, fty));
                } else {
                    bind_pattern_vars(a, &fty, sums, types, scope);
                }
            }
        }
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
fn check_pure_fn(
    f: &DefDecl,
    global_types: &BTreeMap<String, Ty>,
    global_sums: &BTreeMap<String, Vec<SumVariant>>,
    global_fns: &BTreeMap<String, (Vec<Ty>, Ty)>,
    global_sources: &BTreeMap<String, (Vec<Ty>, Ty)>,
    global_collections: &BTreeMap<String, Ty>,
    global_styles: &BTreeMap<String, StyleDecl>,
    global_module_decls: &BTreeMap<String, Ty>,
    design: &DesignInput,
    design_outputs: &mut DesignOutputs,
    holes: &mut Vec<HirHole>,
    diags: &mut Vec<SlateDiag>,
) {
    let expected_ret = f.ret.as_ref().map(|t| resolve_type_expr(t, global_types));
    let mut ctx = CheckCtx {
        types: global_types,
        sums: global_sums,
        fns: global_fns,
        sources: global_sources,
        collections: global_collections,
        styles: global_styles,
        comp_styles: BTreeSet::new(),
        module_decls: global_module_decls,
        in_pure_fn: true,
        expected_return: expected_ret,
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
    let mut scope = BTreeMap::new();
    for (i, (pn, pt)) in f.params.iter().enumerate() {
        scope.insert(pn.clone(), (i as u32, resolve_type_expr(pt, ctx.types)));
    }
    ctx.locals.push(scope);
    let mut saw_emit = false;
    check_stmts(&f.body, &mut ctx, &mut saw_emit);
    ctx.locals.pop();
}

#[allow(clippy::too_many_arguments)]
fn check_component(
    module: ModuleId,
    comp: &ComponentDecl,
    global_types: &BTreeMap<String, Ty>,
    global_sums: &BTreeMap<String, Vec<SumVariant>>,
    global_fns: &BTreeMap<String, (Vec<Ty>, Ty)>,
    global_sources: &BTreeMap<String, (Vec<Ty>, Ty)>,
    global_collections: &BTreeMap<String, Ty>,
    callee_ifaces: &BTreeMap<String, ComponentInterface>,
    global_styles: &BTreeMap<String, StyleDecl>,
    global_module_decls: &BTreeMap<String, Ty>,
    design: &DesignInput,
    design_outputs: &mut DesignOutputs,
    holes: &mut Vec<HirHole>,
    diags: &mut Vec<SlateDiag>,
) -> HirComponent {
    let comp_styles: BTreeSet<String> = comp.styles.iter().map(|s| s.name.clone()).collect();
    let mut ctx = CheckCtx {
        types: global_types,
        sums: global_sums,
        fns: global_fns,
        sources: global_sources,
        collections: global_collections,
        styles: global_styles,
        comp_styles,
        module_decls: global_module_decls,
        in_pure_fn: false,
        expected_return: None,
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
    let mut seen_persist_keys = BTreeSet::new();
    for (i, st) in comp.states.iter().enumerate() {
        check_bounded_list_init(st.ty.as_ref(), &st.init, st.span, ctx.diags);
        if st.persist {
            match st.key.as_deref() {
                Some(k) if !k.is_empty() => {
                    if !seen_persist_keys.insert(k.to_string()) {
                        ctx.diags.push(SlateDiag::new(
                            "H029",
                            format!("duplicate `persist` key `\"{k}\"` (`LLP 1229.005` D3.3)"),
                            st.span,
                        ));
                    }
                }
                _ => {
                    ctx.diags.push(
                        SlateDiag::new(
                            "H029",
                            format!(
                                "`persist {}` requires a non-empty unique `key=\"...\"` (`LLP 1229.005` D3.3)",
                                st.name
                            ),
                            st.span,
                        )
                        .with_fix(format!("add `key=\"{}\"`", st.name)),
                    );
                }
            }
        }
        let declared = st.ty.as_ref().map(|t| resolve_type_expr(t, ctx.types));
        let inferred = ctx.infer_expr(&st.init, declared.as_ref());
        if let Some(exp) = &declared {
            ctx.check_type_compat(
                exp,
                &inferred,
                st.init.span(),
                &format!("state `{}`", st.name),
            );
        }
        let ty = declared.unwrap_or(inferred);
        ctx.states.insert(st.name.clone(), (i as u32, ty.clone()));
        state_types.push(ty);
    }

    // Register loads and sends BEFORE derives so derives can read `load.fresh`, `send.at_capacity`, etc.!
    for (i, ld) in comp.loads.iter().enumerate() {
        let base_ty = ld
            .ty
            .as_ref()
            .map(|t| resolve_type_expr(t, ctx.types))
            .or_else(|| ctx.sources.get(&ld.source).map(|(_, ret)| ret.clone()))
            .unwrap_or(Ty::Unit);
        let payload_ty = if ld.for_each.is_some() {
            Ty::List(Box::new(base_ty))
        } else {
            base_ty
        };
        ctx.loads.insert(
            ld.name.clone(),
            LoadMeta {
                idx: i as u32,
                ty: payload_ty,
                gated: ld.when_gate.is_some(),
                has_else: ld.fallback.is_some(),
            },
        );
    }
    let mut optimistic_slots = BTreeSet::new();
    for (i, sd) in comp.sends.iter().enumerate() {
        let src_sig = ctx.sources.get(&sd.source).cloned();
        let params: Vec<Ty> = if !sd.params.is_empty() {
            sd.params
                .iter()
                .map(|(_, pt)| resolve_type_expr(pt, ctx.types))
                .collect()
        } else if sd.args.is_empty() {
            src_sig.as_ref().map(|(p, _)| p.clone()).unwrap_or_default()
        } else {
            Vec::new()
        };
        let param_names: Vec<String> = sd.params.iter().map(|(pn, _)| pn.clone()).collect();
        let reply = sd
            .ty
            .as_ref()
            .map(|t| resolve_type_expr(t, ctx.types))
            .or_else(|| src_sig.map(|(_, r)| r))
            .unwrap_or(Ty::Unit);
        ctx.sends.insert(
            sd.name.clone(),
            SendMeta {
                idx: i as u32,
                params,
                param_names,
                reply,
                source: sd.source.clone(),
                is_keyed: sd.queue_key.is_some(),
            },
        );
        for (slot, expr, _) in &sd.optimistic {
            optimistic_slots.insert(slot.clone());
            ctx.infer_expr(expr, None);
        }
    }

    let mut derive_types = Vec::with_capacity(comp.derives.len());
    for (i, drv) in comp.derives.iter().enumerate() {
        let declared = drv.ty.as_ref().map(|t| resolve_type_expr(t, ctx.types));
        let inferred = ctx.infer_expr(&drv.expr, declared.as_ref());
        if let Some(exp) = &declared {
            ctx.check_type_compat(
                exp,
                &inferred,
                drv.expr.span(),
                &format!("derive `{}`", drv.name),
            );
        }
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
        if let Some(fb) = &ld.fallback {
            let expected_ty = ctx.loads.get(&ld.name).map(|m| m.ty.clone());
            let fb_ty = ctx.infer_expr(fb, expected_ty.as_ref());
            if let Some(exp) = &expected_ty {
                ctx.check_type_compat(exp, &fb_ty, fb.span(), &format!("load `{}` else", ld.name));
            }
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

    for st in &comp.styles {
        for (k, v, _) in &st.props {
            if is_pure_color_prop(k) {
                check_no_quoted_light_dark(v, k, ctx.diags);
            }
        }
        for (_, props) in &st.states {
            for (k, v, _) in props {
                if is_pure_color_prop(k) {
                    check_no_quoted_light_dark(v, k, ctx.diags);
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
    let mut seen_ons = BTreeSet::new();
    for on in &comp.ons {
        check_on_signature(on, ctx.diags);
        if on.kind != "mount" && !seen_ons.insert((on.target.clone(), on.kind.clone())) {
            ctx.diags.push(SlateDiag::new(
                "H029",
                format!(
                    "duplicate `on {}.{}` handler on the same target (`LLP 1229.005` D3.3)",
                    on.target, on.kind
                ),
                on.span,
            ));
        }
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
        let param_ty = match (on.kind.as_str(), i) {
            ("ok", 0) => ctx
                .sends
                .get(&on.target)
                .map(|m| m.reply.clone())
                .or_else(|| ctx.loads.get(&on.target).map(|m| m.ty.clone()))
                .unwrap_or(Ty::Unit),
            ("err", 0) => Ty::Named("Failure".into()),
            ("ok" | "err", 1) => ctx
                .sends
                .get(&on.target)
                .map(|m| {
                    Ty::Record(
                        m.param_names
                            .iter()
                            .cloned()
                            .zip(m.params.iter().cloned())
                            .collect(),
                    )
                })
                .unwrap_or(Ty::Unit),
            _ => Ty::Unit,
        };
        scope.insert(p.clone(), (i as u32, param_ty));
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
                if let Some(exp) = &expected {
                    ctx.check_type_compat(exp, &inferred, expr.span(), &format!("let `{name}`"));
                }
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
                    ctx.check_type_compat(
                        exp,
                        &val_ty,
                        *span,
                        &format!("assignment to `{target}`"),
                    );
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
                let st = ctx.infer_expr_mode(subject, None, true);
                let pats: Vec<&MatchPattern> = arms.iter().map(|(p, _)| p).collect();
                check_match_patterns(&st, &pats, ctx.sums, ctx.diags);
                let mut any_emit = *saw_emit;
                for (pat, body) in arms {
                    let mut scope = BTreeMap::new();
                    bind_pattern_vars(pat, &st, ctx.sums, ctx.types, &mut scope);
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
                    let exp = ctx.expected_return.clone();
                    let actual = ctx.infer_expr(e, exp.as_ref());
                    if let Some(er) = &exp {
                        ctx.check_type_compat(er, &actual, e.span(), "`return`");
                    }
                }
            }
            Stmt::Send {
                slot,
                source,
                args,
                span,
            } => {
                let mut arg_tys = Vec::with_capacity(args.len());
                for a in args {
                    check_no_post_emit_prop_read(a, *saw_emit, *span, ctx);
                    arg_tys.push(ctx.infer_expr(a, None));
                }
                if let Some(meta) = ctx.sends.get(slot).cloned() {
                    let is_bound = !meta.source.is_empty();
                    match (is_bound, source) {
                        (true, Some(_)) => {
                            ctx.diags.push(
                                SlateDiag::new(
                                    "H029",
                                    format!(
                                        "source-bound send `{slot}` must be invoked via `start {slot}(...)` without `= source(...)` (`LLP 1229.005` D5.3)"
                                    ),
                                    *span,
                                )
                                .with_fix(format!("replace with `start {slot}(...)`")),
                            );
                        }
                        (false, None) => {
                            ctx.diags.push(
                                SlateDiag::new(
                                    "H029",
                                    format!(
                                        "unbound send `{slot}` must be invoked via `start {slot} = <source>(...)` (`LLP 1229.005` D5.3)"
                                    ),
                                    *span,
                                )
                                .with_fix(format!("write `start {slot} = <source>(...)`")),
                            );
                        }
                        (true, None) => {
                            if args.len() != meta.params.len() {
                                ctx.diags.push(SlateDiag::new(
                                    "H020",
                                    format!(
                                        "`start {slot}(...)` expects {} argument(s), found {} (`LLP 1229.005` D3.2)",
                                        meta.params.len(),
                                        args.len()
                                    ),
                                    *span,
                                ));
                            } else {
                                for (pt, (at, ae)) in
                                    meta.params.iter().zip(arg_tys.iter().zip(args))
                                {
                                    ctx.check_type_compat(
                                        pt,
                                        at,
                                        ae.span(),
                                        &format!("`start {slot}`"),
                                    );
                                }
                            }
                        }
                        (false, Some(src_name)) => {
                            if let Some((src_params, src_ret)) = ctx.sources.get(src_name).cloned()
                            {
                                if args.len() != src_params.len() {
                                    ctx.diags.push(SlateDiag::new(
                                        "H020",
                                        format!(
                                            "`start {slot} = {src_name}(...)` expects {} argument(s), found {} (`LLP 1229.005` D3.2)",
                                            src_params.len(),
                                            args.len()
                                        ),
                                        *span,
                                    ));
                                } else {
                                    for (pt, (at, ae)) in
                                        src_params.iter().zip(arg_tys.iter().zip(args))
                                    {
                                        ctx.check_type_compat(
                                            pt,
                                            at,
                                            ae.span(),
                                            &format!("`start {slot} = {src_name}`"),
                                        );
                                    }
                                }
                                ctx.check_type_compat(
                                    &meta.reply,
                                    &src_ret,
                                    *span,
                                    &format!("`start {slot} = {src_name}` reply type"),
                                );
                            } else {
                                ctx.diags.push(SlateDiag::new(
                                    "H025",
                                    format!(
                                        "unknown source `{src_name}` in `start {slot} = {src_name}(...)` (`LLP 1229.005` D3.2)"
                                    ),
                                    *span,
                                ));
                            }
                        }
                    }
                } else {
                    ctx.diags.push(SlateDiag::new(
                        "H025",
                        format!("unknown send slot `{slot}` in `start` (`LLP 1229.005` D3.2)"),
                        *span,
                    ));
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
            Stmt::Abort { span } => {
                if ctx.in_pure_fn {
                    ctx.diags.push(SlateDiag::new(
                        "H029",
                        "`abort` is only valid in `def` and `on` handlers, not pure `fn` (`LLP 1229.005` D3.2)",
                        *span,
                    ));
                }
            }
            Stmt::Back { .. } | Stmt::Reload { .. } | Stmt::Reset { .. } | Stmt::Focus { .. } => {}
            Stmt::Expr { expr, span } => {
                check_no_post_emit_prop_read(expr, *saw_emit, *span, ctx);
                let exp = ctx.expected_return.clone();
                let actual = ctx.infer_expr(expr, exp.as_ref());
                if ctx.in_pure_fn {
                    if let Some(er) = &exp {
                        ctx.check_type_compat(er, &actual, expr.span(), "`fn` body");
                    }
                }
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
