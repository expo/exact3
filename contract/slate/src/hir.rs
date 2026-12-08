//! Pass 2: Per-def typed HIR, acyclic multi-module resolution, `ModuleInterface`
//! extraction, guard/optimistic/float-key verification, and `check_no_holes`
//! release choke point (`LLP 1226.000` D2, `LLP 1228.003` D2).

use crate::a11y::{check_component_a11y, summarize_fragment};
use crate::cst::{
    BinOp, ComponentDecl, DefDecl, Expr, FragmentDecl, OnDecl, SlateDiag, SlateModule, Stmt,
    StyleDecl, TypeExpr, UnOp, ViewNode,
};
use contract_hir_api::{
    ComponentA11ySummary, ComponentInterface, DeclKind, DefId, DesignInput, DesignOutputs,
    FnSummary, GuardPolarity, HirExprId, LocalAnchor, ModuleId, ModuleInterface, Resolution, Span,
    Ty,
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
    let mut global_styles = BTreeMap::<String, StyleDecl>::new();

    for path in &order {
        let m = &modules[path];
        ordered_modules.push(m.clone());
        for t in &m.types {
            global_types.insert(t.name.clone(), resolve_type_expr(&t.body, &global_types));
        }
        for st in &m.styles {
            global_styles.insert(st.name.clone(), st.clone());
        }
        let mut iface = ModuleInterface {
            module: m.module,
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

fn topo_modules(
    modules: &BTreeMap<String, SlateModule>,
    entry_path: &str,
    diags: &mut Vec<SlateDiag>,
) -> Vec<String> {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Mark {
        Visiting,
        Done,
    }
    let mut marks = BTreeMap::<String, Mark>::new();
    let mut order = Vec::new();

    fn dfs(
        path: &str,
        modules: &BTreeMap<String, SlateModule>,
        marks: &mut BTreeMap<String, Mark>,
        order: &mut Vec<String>,
        diags: &mut Vec<SlateDiag>,
    ) {
        match marks.get(path) {
            Some(Mark::Done) => return,
            Some(Mark::Visiting) => {
                let span = modules
                    .get(path)
                    .and_then(|m| m.uses.first().map(|u| u.span))
                    .unwrap_or_default();
                diags.push(SlateDiag::new(
                    "contract-import-cycle",
                    format!("cyclic module `use` import involving `{path}`"),
                    span,
                ));
                return;
            }
            None => {}
        }
        marks.insert(path.to_string(), Mark::Visiting);
        if let Some(m) = modules.get(path) {
            for u in &m.uses {
                let norm = u.path.trim_start_matches("./");
                let target = if modules.contains_key(&u.path) {
                    Some(u.path.as_str())
                } else if modules.contains_key(norm) {
                    Some(norm)
                } else {
                    None
                };
                if let Some(t) = target {
                    dfs(t, modules, marks, order, diags);
                } else {
                    diags.push(SlateDiag::new(
                        "H003",
                        format!("imported module `{}` not found", u.path),
                        u.span,
                    ));
                }
            }
        }
        marks.insert(path.to_string(), Mark::Done);
        order.push(path.to_string());
    }

    dfs(entry_path, modules, &mut marks, &mut order, diags);
    order
}

fn topo_components(comps: &[ComponentDecl], diags: &mut Vec<SlateDiag>) -> Vec<usize> {
    let by_name: BTreeMap<&str, usize> = comps
        .iter()
        .enumerate()
        .map(|(i, c)| (c.name.as_str(), i))
        .collect();
    let mut state = vec![0u8; comps.len()];
    let mut order = Vec::with_capacity(comps.len());

    fn collect_uses(nodes: &[ViewNode], out: &mut BTreeSet<String>) {
        for n in nodes {
            match n {
                ViewNode::ComponentUse { name, children, .. } => {
                    out.insert(name.clone());
                    collect_uses(children, out);
                }
                ViewNode::Element { children, .. }
                | ViewNode::SlotOutlet {
                    fallback: children, ..
                }
                | ViewNode::SlotFill { body: children, .. } => collect_uses(children, out),
                ViewNode::If {
                    then_children,
                    elif_branches,
                    else_children,
                    ..
                } => {
                    collect_uses(then_children, out);
                    for (_, b) in elif_branches {
                        collect_uses(b, out);
                    }
                    collect_uses(else_children, out);
                }
                ViewNode::For { body, empty, .. } => {
                    collect_uses(body, out);
                    collect_uses(empty, out);
                }
                ViewNode::Let { .. } | ViewNode::Hole(_) => {}
            }
        }
    }

    fn dfs(
        i: usize,
        comps: &[ComponentDecl],
        by_name: &BTreeMap<&str, usize>,
        state: &mut [u8],
        order: &mut Vec<usize>,
        diags: &mut Vec<SlateDiag>,
    ) {
        if state[i] == 2 {
            return;
        }
        if state[i] == 1 {
            diags.push(SlateDiag::new(
                "H004",
                format!(
                    "cyclic component instantiation involving `{}`",
                    comps[i].name
                ),
                comps[i].span,
            ));
            return;
        }
        state[i] = 1;
        let mut uses = BTreeSet::new();
        collect_uses(&comps[i].view, &mut uses);
        for f in &comps[i].fragments {
            collect_uses(&f.view, &mut uses);
        }
        let frag_names: BTreeSet<&str> =
            comps[i].fragments.iter().map(|f| f.name.as_str()).collect();
        for name in uses {
            if frag_names.contains(name.as_str()) {
                continue;
            }
            if let Some(&child) = by_name.get(name.as_str()) {
                dfs(child, comps, by_name, state, order, diags);
            }
        }
        state[i] = 2;
        order.push(i);
    }

    for i in 0..comps.len() {
        dfs(i, comps, &by_name, &mut state, &mut order, diags);
    }
    order
}

pub fn resolve_type_expr(te: &TypeExpr, named: &BTreeMap<String, Ty>) -> Ty {
    match te {
        TypeExpr::Name(n) => match n.as_str() {
            "int" | "number" => Ty::Int,
            "float" => Ty::Float,
            "bool" => Ty::Bool,
            "string" => Ty::Str,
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
        TypeExpr::List(inner) => Ty::List(Box::new(resolve_type_expr(inner, named))),
        TypeExpr::Id(brand) => Ty::Id(brand.clone()),
        TypeExpr::Record(fields) => Ty::Record(
            fields
                .iter()
                .map(|(k, v)| (k.clone(), resolve_type_expr(v, named)))
                .collect(),
        ),
        TypeExpr::Event(params) => {
            Ty::Event(params.iter().map(|p| resolve_type_expr(p, named)).collect())
        }
    }
}

struct CheckCtx<'a> {
    types: &'a BTreeMap<String, Ty>,
    props: BTreeMap<String, (u32, Ty)>,
    states: BTreeMap<String, (u32, Ty)>,
    derives: BTreeMap<String, (u32, Ty)>,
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
        if self.design.tokens.contains_key(name) {
            return (Ty::Color, Resolution::Builtin(name.to_string()));
        }
        (Ty::Unit, Resolution::Unresolved)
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
            Expr::Bool(_, _) => {
                self.record_expr(Ty::Bool, Resolution::Unresolved);
                Ty::Bool
            }
            Expr::Str(_, _) => {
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
            Expr::Ident(name, _) => {
                if self.design.tokens.contains_key(name) {
                    self.design_outputs.used_tokens.insert(name.clone());
                }
                let (ty, res) = self.lookup(name);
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
                op, left, right, ..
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
                            if lt == Ty::Float || rt == Ty::Float {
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
            Expr::Ternary { cond, yes, no, .. } => {
                self.infer_expr(cond, Some(&Ty::Bool));
                let yt = self.infer_expr(yes, expected);
                let nt = self.infer_expr(no, expected);
                let out = if yt == Ty::Hole { nt } else { yt };
                self.record_expr(out.clone(), Resolution::Unresolved);
                out
            }
            Expr::Field { base, field, .. } => {
                let bt = self.infer_expr(base, None);
                let out = match (&bt, field.as_str()) {
                    (Ty::Str, "length" | "utf8Bytes" | "utf16Length") => Ty::Int,
                    (Ty::List(_), "length") => Ty::Int,
                    (Ty::Record(fields), f) => fields
                        .iter()
                        .find(|(k, _)| k == f)
                        .map(|(_, t)| t.clone())
                        .unwrap_or(Ty::Unit),
                    (_, "idle" | "busy" | "ok" | "failed" | "refreshing") => Ty::Bool,
                    _ => Ty::Unit,
                };
                self.record_expr(out.clone(), Resolution::Unresolved);
                out
            }
            Expr::Call { callee, args, .. } => {
                let _ = self.infer_expr(callee, None);
                for a in args {
                    self.infer_expr(a, None);
                }
                self.record_expr(Ty::Unit, Resolution::Unresolved);
                Ty::Unit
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

#[allow(clippy::too_many_arguments)]
fn check_component(
    module: ModuleId,
    comp: &ComponentDecl,
    global_types: &BTreeMap<String, Ty>,
    callee_ifaces: &BTreeMap<String, ComponentInterface>,
    _global_styles: &BTreeMap<String, StyleDecl>,
    design: &DesignInput,
    design_outputs: &mut DesignOutputs,
    holes: &mut Vec<HirHole>,
    diags: &mut Vec<SlateDiag>,
) -> HirComponent {
    let mut ctx = CheckCtx {
        types: global_types,
        props: BTreeMap::new(),
        states: BTreeMap::new(),
        derives: BTreeMap::new(),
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

    let mut state_types = Vec::with_capacity(comp.states.len());
    for (i, st) in comp.states.iter().enumerate() {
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

    // Check `def` handlers: when-guard purity, post-`emit` prop read prohibition.
    for def in &comp.defs {
        check_def_body(def, &mut ctx);
    }
    for on in &comp.ons {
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
    if let Some(p) = &on.param {
        scope.insert(p.clone(), (0, Ty::Unit));
    }
    ctx.locals.push(scope);
    let mut saw_emit = false;
    check_stmts(&on.body, ctx, &mut saw_emit);
    ctx.locals.pop();
}

fn check_stmts(stmts: &[Stmt], ctx: &mut CheckCtx<'_>, saw_emit: &mut bool) {
    for stmt in stmts {
        match stmt {
            Stmt::Let { name, expr, span } => {
                check_no_post_emit_prop_read(expr, *saw_emit, *span, ctx);
                let ty = ctx.infer_expr(expr, None);
                let scope = ctx.locals.last_mut().unwrap();
                let idx = scope.len() as u32;
                scope.insert(name.clone(), (idx, ty));
            }
            Stmt::Assign { expr, span, .. } => {
                check_no_post_emit_prop_read(expr, *saw_emit, *span, ctx);
                ctx.infer_expr(expr, None);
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
            Stmt::Focus { .. } | Stmt::Abort { .. } => {}
            Stmt::Expr { expr, span } => {
                check_no_post_emit_prop_read(expr, *saw_emit, *span, ctx);
                ctx.infer_expr(expr, None);
            }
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

fn check_fragment_in_def_scope(frag: &FragmentDecl, ctx: &mut CheckCtx<'_>) {
    let mut scope = BTreeMap::new();
    for (i, (pn, pt)) in frag.params.iter().enumerate() {
        scope.insert(pn.clone(), (i as u32, resolve_type_expr(pt, ctx.types)));
    }
    ctx.locals.push(scope);
    let empty_ifaces = BTreeMap::new();
    let empty_opt = BTreeSet::new();
    let mut dummy_flow = 0u64;
    let mut dummy_anchors = BTreeSet::new();
    check_view_nodes(
        &frag.view,
        ctx,
        &empty_ifaces,
        &empty_opt,
        &mut dummy_flow,
        &mut dummy_anchors,
    );
    ctx.locals.pop();
}

fn check_view_nodes(
    nodes: &[ViewNode],
    ctx: &mut CheckCtx<'_>,
    callee_ifaces: &BTreeMap<String, ComponentInterface>,
    optimistic_slots: &BTreeSet<String>,
    prop_flows_to_load: &mut u64,
    seen_anchors: &mut BTreeSet<String>,
) {
    for node in nodes {
        match node {
            ViewNode::Hole(span) => {
                ctx.holes.push(HirHole {
                    span: *span,
                    expected: Ty::Named("ViewNode".into()),
                });
            }
            ViewNode::Let { name, expr, .. } => {
                let ty = ctx.infer_expr(expr, None);
                if ctx.locals.is_empty() {
                    ctx.locals.push(BTreeMap::new());
                }
                let scope = ctx.locals.last_mut().unwrap();
                let idx = scope.len() as u32;
                scope.insert(name.clone(), (idx, ty));
            }
            ViewNode::Element {
                tag,
                anchor,
                attrs,
                inline_content,
                children,
                span,
            } => {
                if let Some(id) = anchor {
                    if !seen_anchors.insert(id.clone()) {
                        ctx.diags.push(SlateDiag::new(
                            "H013",
                            format!("duplicate `#id` anchor `#{id}` in component scope"),
                            *span,
                        ));
                    }
                }
                // Check guard-derived control conflicts (`LLP 1225.000` D3).
                let mut bound_guarded = false;
                let mut has_manual_disabled = false;
                let mut has_manual_readonly = false;
                for a in attrs {
                    ctx.infer_expr(&a.value, None);
                    if matches!(a.name.as_str(), "press" | "submit" | "input") {
                        if let Expr::Ident(hname, _) = &a.value {
                            if ctx.defs.get(hname).is_some_and(|&(_, g)| g) {
                                bound_guarded = true;
                            }
                        }
                    }
                    if a.name == "disabled" {
                        has_manual_disabled = true;
                    }
                    if a.name == "readOnly" || a.name == "readonly" {
                        has_manual_readonly = true;
                    }
                }
                if bound_guarded && (has_manual_disabled || has_manual_readonly) {
                    ctx.diags.push(SlateDiag::new(
                        "H014",
                        format!(
                            "manual `disabled`/`readOnly` attribute is refused on `{tag}` bound to a `when`-guarded `def` (`LLP 1225.000` D3)"
                        ),
                        *span,
                    ));
                }
                if let Some(ic) = inline_content {
                    ctx.infer_expr(ic, Some(&Ty::Str));
                }
                check_view_nodes(
                    children,
                    ctx,
                    callee_ifaces,
                    optimistic_slots,
                    prop_flows_to_load,
                    seen_anchors,
                );
            }
            ViewNode::ComponentUse {
                name,
                anchor,
                attrs,
                children,
                span,
            } => {
                if let Some(id) = anchor {
                    if !seen_anchors.insert(id.clone()) {
                        ctx.diags.push(SlateDiag::new(
                            "H013",
                            format!("duplicate `#id` anchor `#{id}` in component scope"),
                            *span,
                        ));
                    }
                }
                let callee = callee_ifaces.get(name);
                for (ai, a) in attrs.iter().enumerate() {
                    ctx.infer_expr(&a.value, None);
                    if let Some(ci) = callee {
                        let prop_ord = ci
                            .props
                            .iter()
                            .position(|(pn, _)| pn == &a.name)
                            .unwrap_or(ai);
                        if prop_ord < 64 && (ci.prop_flows_to_load & (1u64 << prop_ord)) != 0 {
                            let mut refs = BTreeSet::new();
                            collect_expr_idents(&a.value, &mut refs);
                            for r in refs {
                                if optimistic_slots.contains(&r) {
                                    ctx.diags.push(SlateDiag::new(
                                        "H010",
                                        format!(
                                            "optimistic state `{r}` flows into `{name}.{}` which feeds a `load` gate/arg (`LLP 1227.003` D2.3)",
                                            a.name
                                        ),
                                        a.span,
                                    ));
                                }
                                if let Some((pidx, _)) = ctx.props.get(&r) {
                                    if *pidx < 64 {
                                        *prop_flows_to_load |= 1u64 << *pidx;
                                    }
                                }
                            }
                        }
                    }
                }
                check_view_nodes(
                    children,
                    ctx,
                    callee_ifaces,
                    optimistic_slots,
                    prop_flows_to_load,
                    seen_anchors,
                );
            }
            ViewNode::If {
                cond,
                then_children,
                elif_branches,
                else_children,
                ..
            } => {
                ctx.infer_expr(cond, Some(&Ty::Bool));
                check_view_nodes(
                    then_children,
                    ctx,
                    callee_ifaces,
                    optimistic_slots,
                    prop_flows_to_load,
                    seen_anchors,
                );
                for (c, b) in elif_branches {
                    ctx.infer_expr(c, Some(&Ty::Bool));
                    check_view_nodes(
                        b,
                        ctx,
                        callee_ifaces,
                        optimistic_slots,
                        prop_flows_to_load,
                        seen_anchors,
                    );
                }
                check_view_nodes(
                    else_children,
                    ctx,
                    callee_ifaces,
                    optimistic_slots,
                    prop_flows_to_load,
                    seen_anchors,
                );
            }
            ViewNode::For {
                item,
                index,
                list,
                key,
                body,
                empty,
                span,
            } => {
                let list_ty = ctx.infer_expr(list, None);
                let elem_ty = match list_ty {
                    Ty::List(inner) => *inner,
                    _ => Ty::Unit,
                };
                let mut scope = BTreeMap::new();
                scope.insert(item.clone(), (0, elem_ty));
                if let Some(idx) = index {
                    scope.insert(idx.clone(), (1, Ty::Int));
                }
                ctx.locals.push(scope);
                let key_ty = ctx.infer_expr(key, None);
                if key_ty == Ty::Float {
                    ctx.diags.push(SlateDiag::new(
                        "H015",
                        "`float` is forbidden as a `for ... key=...` key (`LLP 1225.000` D7)",
                        *span,
                    ));
                }
                check_view_nodes(
                    body,
                    ctx,
                    callee_ifaces,
                    optimistic_slots,
                    prop_flows_to_load,
                    seen_anchors,
                );
                ctx.locals.pop();
                check_view_nodes(
                    empty,
                    ctx,
                    callee_ifaces,
                    optimistic_slots,
                    prop_flows_to_load,
                    seen_anchors,
                );
            }
            ViewNode::SlotOutlet {
                params, fallback, ..
            } => {
                for (_, e) in params {
                    ctx.infer_expr(e, None);
                }
                check_view_nodes(
                    fallback,
                    ctx,
                    callee_ifaces,
                    optimistic_slots,
                    prop_flows_to_load,
                    seen_anchors,
                );
            }
            ViewNode::SlotFill { binders, body, .. } => {
                let mut scope = BTreeMap::new();
                for (i, b) in binders.iter().enumerate() {
                    scope.insert(b.clone(), (i as u32, Ty::Unit));
                }
                ctx.locals.push(scope);
                check_view_nodes(
                    body,
                    ctx,
                    callee_ifaces,
                    optimistic_slots,
                    prop_flows_to_load,
                    seen_anchors,
                );
                ctx.locals.pop();
            }
        }
    }
}

pub fn collect_expr_idents(expr: &Expr, out: &mut BTreeSet<String>) {
    match expr {
        Expr::Ident(n, _) => {
            out.insert(n.clone());
        }
        Expr::Interpolated(parts, _) => {
            for p in parts {
                collect_expr_idents(p, out);
            }
        }
        Expr::Unary { expr, .. } => collect_expr_idents(expr, out),
        Expr::Binary { left, right, .. } => {
            collect_expr_idents(left, out);
            collect_expr_idents(right, out);
        }
        Expr::Ternary { cond, yes, no, .. } => {
            collect_expr_idents(cond, out);
            collect_expr_idents(yes, out);
            collect_expr_idents(no, out);
        }
        Expr::Field { base, .. } => collect_expr_idents(base, out),
        Expr::Call { callee, args, .. } => {
            collect_expr_idents(callee, out);
            for a in args {
                collect_expr_idents(a, out);
            }
        }
        Expr::Record { fields, .. } => {
            for (_, v) in fields {
                collect_expr_idents(v, out);
            }
        }
        Expr::List { items, .. } => {
            for it in items {
                collect_expr_idents(it, out);
            }
        }
        Expr::Int(..)
        | Expr::Float(..)
        | Expr::Bool(..)
        | Expr::Str(..)
        | Expr::HexColor(..)
        | Expr::Null(..)
        | Expr::Hole(..) => {}
    }
}

/// Helper to build a stable `LocalAnchor` for an unnamed or `#id`-anchored component use.
pub fn compute_use_anchor(
    parent_anchor: &str,
    target_def_id: u32,
    explicit_id: Option<&str>,
) -> LocalAnchor {
    match explicit_id {
        Some(id) => LocalAnchor::ExplicitId(id.to_string()),
        None => LocalAnchor::CallSite {
            parent_anchor: parent_anchor.to_string(),
            target_def: target_def_id,
        },
    }
}
