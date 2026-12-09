//! Share instance expressions after type and shape checks have seen substitution.
use crate::{expr, theme, LowerError, Lowerer};
use contract_syntax::{
    inline::{Owner, Thunk},
    Expr, Node, Span,
};
use contract_types::{Scope, Ty};
use exact_plan::{asm::Asm, ArmsId, DerivesId, NodesId};
use std::collections::{BTreeMap, BTreeSet, HashMap};

// Keep sixteen of the executors' 64 call frames free. Sharing is optional;
// an unusually deep dependency stays substituted instead of spending them.
pub(crate) const MAX_SHARED_DEPTH: usize = 48;

pub(super) struct Sharing<'a> {
    thunks: &'a [Thunk],
    by_inst_span: HashMap<(u32, Span), Vec<usize>>,
    rows: Vec<Option<(DerivesId, Ty, usize)>>,
    active: BTreeSet<usize>,
    body_depths: Vec<usize>,
    pub root_scope: Scope,
    pub arm: Option<ArmsId>,
    pub instance: u32,
    pub regions: BTreeMap<u32, u32>,
    parents: Vec<Option<u32>>,
    svg_arm_owners: BTreeSet<u32>,
    pub(super) svg_fold: SvgFold,
    #[cfg(test)]
    pub(super) probes: usize,
    #[cfg(test)]
    pub(super) visits: usize,
    #[cfg(test)]
    pub(super) global_bucket_seed: bool,
}

impl<'a> Sharing<'a> {
    pub fn new(ex: &'a contract_syntax::Expanded) -> Self {
        let thunks = &ex.thunks;
        let mut by_inst_span = HashMap::<(u32, Span), Vec<usize>>::new();
        for (i, thunk) in thunks.iter().enumerate() {
            let candidates = by_inst_span
                .entry((thunk.instance, thunk.expr.span()))
                .or_default();
            // Equivalent declarations in one instance are one body. Registering
            // each alias would let an active body call an equivalent sibling.
            if !candidates
                .iter()
                .any(|&j| thunks[j].owner == thunk.owner && thunks[j].expr == thunk.expr)
            {
                candidates.push(i);
            }
        }
        Self {
            svg_fold: SvgFold::default(),
            thunks,
            by_inst_span,
            rows: vec![None; thunks.len()],
            active: BTreeSet::new(),
            body_depths: Vec::new(),
            root_scope: Scope::default(),
            arm: None,
            instance: 0,
            regions: ex.region_instances.clone(),
            parents: ex.instances.iter().map(|i| i.parent).collect(),
            svg_arm_owners: ex
                .owners
                .iter()
                .chain(thunks.iter().map(|t| &t.owner))
                .filter_map(|owner| match owner {
                    Owner::Arm { tag, .. } => Some(*tag),
                    Owner::Root | Owner::Instance => None,
                })
                .collect(),
            #[cfg(test)]
            probes: 0,
            #[cfg(test)]
            visits: 0,
            #[cfg(test)]
            global_bucket_seed: false,
        }
    }
}

impl Lowerer<'_> {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn nodes(
        &mut self,
        nodes: &[Node],
        parent: Option<NodesId>,
        arm: Option<ArmsId>,
        scope: &Scope,
        locals: u16,
        parent_tag: Option<&str>,
    ) -> Result<(), LowerError> {
        let mut next_order = 0usize;
        self.nodes_ordered(
            nodes,
            parent,
            arm,
            &mut next_order,
            scope,
            locals,
            parent_tag,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn nodes_ordered(
        &mut self,
        nodes: &[Node],
        parent: Option<NodesId>,
        arm: Option<ArmsId>,
        next_order: &mut usize,
        scope: &Scope,
        locals: u16,
        parent_tag: Option<&str>,
    ) -> Result<(), LowerError> {
        let outer = (self.sharing.arm, self.sharing.instance);
        self.sharing.arm = arm;
        // Expansion has substituted each instance's arguments. Flatten only
        // SVG conditions the compiler can decide, before assigning sibling order.
        let selected = if self.svg_depth > 0 {
            self.sharing
                .svg_fold
                .children(nodes, &self.fns, &self.sharing.svg_arm_owners)
        } else {
            nodes.iter().map(|node| (node, None)).collect()
        };
        for (n, svg_limit) in selected {
            if theme::retained::stops_at_refusal() && !self.errors.is_empty() {
                break;
            }
            if let Node::Let {
                name,
                value,
                body,
                span,
            } = n
            {
                if let Err(e) = self.lower_let_node(
                    name, value, body, *span, parent, arm, next_order, scope, locals, parent_tag,
                ) {
                    self.errors.push(e);
                }
                continue;
            }
            if let Node::WithStyle { attrs, body, .. } = n {
                if let Err(e) = self.lower_with_style_node(
                    attrs, body, parent, arm, next_order, scope, locals, parent_tag,
                ) {
                    self.errors.push(e);
                }
                continue;
            }
            self.sharing.instance = match n {
                Node::Element { instance, .. } => *instance,
                Node::When { tag, .. }
                | Node::Each { tag, .. }
                | Node::Match { tag, .. }
                | Node::MatchArms { tag, .. } => {
                    self.sharing.regions.get(tag).copied().unwrap_or(outer.1)
                }
                _ => outer.1,
            };
            let order_idx = *next_order;
            *next_order += 1;
            let order = match crate::expr::members(order_idx, n.span()) {
                Ok(order) => order,
                Err(e) => {
                    self.errors.push(e);
                    break;
                }
            };
            if let Err(e) = self.node(n, parent, arm, order, scope, locals, parent_tag, svg_limit) {
                self.errors.push(e);
            }
        }
        (self.sharing.arm, self.sharing.instance) = outer;
        Ok(())
    }

    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn prepare_when(
        &mut self,
        tag: u32,
        cond: &Expr,
        span: Span,
        parent: Option<NodesId>,
        arm: Option<ArmsId>,
        order: u32,
        scope: &Scope,
        locals: u16,
        svg_limit: Option<crate::keyframes::Limit>,
    ) -> Result<(ArmsId, ArmsId, Scope, Option<Option<String>>), LowerError> {
        let subject = self.expr_code(cond, scope, locals)?;
        let key = self.when_key(svg_limit, cond);
        let (_r, arms) = self.b.region(
            exact_plan::RegionKind::When,
            parent,
            arm,
            order,
            subject,
            key,
            2,
        );
        if let Some(sites) = &mut self.sites {
            sites.region(tag, span, self.components.active_instance);
        }
        let mut inner = scope.clone();
        inner.push_none();
        self.arm_scopes.insert((tag, 0), (arms[0], inner.clone()));
        self.arm_scopes.insert((tag, 1), (arms[1], inner.clone()));
        let prev_arm = if self.route_entry_var.is_some() {
            crate::routes::route_arm_match(cond).map(|name| self.route_arm_name.replace(name))
        } else {
            None
        };
        Ok((arms[0], arms[1], inner, prev_arm))
    }

    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn prepare_each(
        &mut self,
        tag: u32,
        var: &str,
        index: Option<&str>,
        list: &Expr,
        key: &Expr,
        span: Span,
        parent: Option<NodesId>,
        arm: Option<ArmsId>,
        order: u32,
        scope: &Scope,
        locals: u16,
    ) -> Result<(ArmsId, Scope, Option<Option<String>>), LowerError> {
        let (subject, list_ty) = self.origin_subject(list, scope, locals)?;
        let mut inner = scope.clone();
        inner.push_each_of(var, index, list_ty);
        let key = self.expr_code(key, &inner, locals)?;
        let (region, arms) = self.b.region(
            exact_plan::RegionKind::Each,
            parent,
            arm,
            order,
            subject,
            key,
            1,
        );
        if let Some(origin) = &mut self.origin {
            origin.set_region(list, region);
        }
        if let Some(sites) = &mut self.sites {
            sites.region(tag, span, self.components.active_instance);
        }
        self.arm_scopes.insert((tag, 0), (arms[0], inner.clone()));
        let is_stack = self
            .declared_routes
            .as_ref()
            .is_some_and(|m| crate::routes::is_stack_list(list, &m.slot));
        let prev_entry = is_stack.then(|| self.route_entry_var.replace(var.to_owned()));
        Ok((arms[0], inner, prev_entry))
    }

    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn prepare_match(
        &mut self,
        tag: u32,
        subject: &Expr,
        var: &str,
        span: Span,
        parent: Option<NodesId>,
        arm: Option<ArmsId>,
        order: u32,
        scope: &Scope,
        locals: u16,
    ) -> Result<(ArmsId, ArmsId, Scope, Scope), LowerError> {
        let (code, subject_ty) = self.typed_code(subject, scope, locals)?;
        let unit = self.b.constant(&exact_plan::Value::Unit);
        let (_r, arms) = self.b.region(
            exact_plan::RegionKind::Match,
            parent,
            arm,
            order,
            code,
            unit,
            2,
        );
        if let Some(sites) = &mut self.sites {
            sites.region(tag, span, self.components.active_instance);
        }
        let mut some_scope = scope.clone();
        some_scope.push_some_of(var, subject_ty);
        self.arm_scopes
            .insert((tag, 0), (arms[0], some_scope.clone()));
        let mut none_scope = scope.clone();
        none_scope.push_none();
        self.arm_scopes
            .insert((tag, 1), (arms[1], none_scope.clone()));
        Ok((arms[0], arms[1], some_scope, none_scope))
    }

    pub(super) fn when_key(
        &mut self,
        limit: Option<crate::keyframes::Limit>,
        cond: &Expr,
    ) -> exact_plan::Code {
        // When has no runtime key. Carry a lowering diagnostic in that slot
        // only for a retained SVG condition that spent its fold budget.
        let value = match limit {
            Some(limit) => exact_plan::Value::str(&limit.diagnostic(cond.span())),
            None => exact_plan::Value::Unit,
        };
        self.b.constant(&value)
    }

    pub(crate) fn shared_expression(
        &mut self,
        e: &Expr,
        scope: &Scope,
    ) -> Result<Option<(DerivesId, Ty)>, LowerError> {
        if self.sharing.active.len() >= MAX_SHARED_DEPTH || self.sharing.by_inst_span.is_empty() {
            return Ok(None);
        }
        let span = e.span();
        #[cfg(test)]
        if self.sharing.global_bucket_seed {
            for ((_, s), bucket) in &self.sharing.by_inst_span {
                if *s == span {
                    self.sharing.visits += bucket.len();
                }
            }
        }
        // Walk from the current instance outward to the root, probing only
        // `(ancestor, span)` buckets in nearest-ancestor, insertion order
        // (matching the prior stable sort by chain position without O(U log U) work).
        let mut cur = Some(self.sharing.instance);
        let mut found = None;
        while let Some(inst) = cur {
            #[cfg(test)]
            {
                self.sharing.probes += 1;
            }
            if let Some(bucket) = self.sharing.by_inst_span.get(&(inst, span)) {
                for &i in bucket {
                    #[cfg(test)]
                    {
                        self.sharing.visits += 1;
                    }
                    if self.sharing.active.contains(&i) || self.sharing.thunks[i].expr != *e {
                        continue;
                    }
                    let Some((owner, own_scope)) = (match self.sharing.thunks[i].owner {
                        Owner::Root | Owner::Instance => Some((None, self.sharing.root_scope.clone())),
                        Owner::Arm { tag, arm } => self
                            .arm_scopes
                            .get(&(tag, arm))
                            .map(|(id, s)| (Some(*id), s.clone())),
                    }) else {
                        continue;
                    };
                    if self.b.plan().frame_cut(self.sharing.arm, owner).is_none() {
                        continue;
                    }
                    // A callback or expression-local binder can shadow a prop's
                    // argument name. Share only where every free name resolves as
                    // it does in the instance frame.
                    let Some(cut) = scope.region_depth().checked_sub(own_scope.region_depth())
                    else {
                        continue;
                    };
                    if !same_reads(e, scope, &own_scope, cut, &mut Vec::new()) {
                        continue;
                    }
                    found = Some((i, owner, own_scope));
                    break;
                }
                if found.is_some() {
                    break;
                }
            }
            cur = self.sharing.parents.get(inst as usize).copied().flatten();
        }
        let Some((i, owner, own_scope)) = found else {
            return Ok(None);
        };
        if let Some((row, ty, depth)) = &self.sharing.rows[i] {
            // Previously emitted dependencies can be deeper than the budget
            // left at this call site. Inline their source in that case too.
            if self.sharing.active.len() + depth > MAX_SHARED_DEPTH {
                return Ok(None);
            }
            if let Some(parent) = self.sharing.body_depths.last_mut() {
                *parent = (*parent).max(*depth);
            }
            return Ok(Some((*row, ty.clone())));
        }
        let thunk = &self.sharing.thunks[i];
        let (arm, instance) = (self.sharing.arm, self.sharing.instance);
        self.sharing.active.insert(i);
        self.sharing.body_depths.push(0);
        self.sharing.arm = owner;
        self.sharing.instance = thunk.instance;
        let mut asm = Asm::new();
        let result = expr::compile(self, &mut asm, &thunk.expr, &own_scope, &mut 0);
        let depth = self.sharing.body_depths.pop().unwrap() + 1;
        self.sharing.active.remove(&i);
        self.sharing.arm = arm;
        self.sharing.instance = instance;
        let ty = result?;
        let type_id = self.ty_id(&ty)?;
        let body = self.b.code(asm);
        let row = self.b.derive(&thunk.name, type_id, body);
        self.b.set_derive_unsettled(row, owner);
        if let Some(sites) = &mut self.sites {
            sites.derives.push(crate::sites::Declared {
                name: thunk.name.clone(),
                span: thunk.span,
                instance: thunk.instance,
                component: None,
            });
        }
        self.sharing.rows[i] = Some((row, ty.clone(), depth));
        if let Some(parent) = self.sharing.body_depths.last_mut() {
            *parent = (*parent).max(depth);
        }
        Ok(Some((row, ty)))
    }
}

fn same_reads(e: &Expr, reader: &Scope, owner: &Scope, cut: u32, bound: &mut Vec<String>) -> bool {
    use contract_types::Ref;
    if let Expr::Ident(name, _) = e {
        if bound.contains(name) {
            return true;
        }
        let rebase = |r| match r {
            Ref::Item(d) => d.checked_sub(cut).map(Ref::Item),
            Ref::Index(d) => d.checked_sub(cut).map(Ref::Index),
            Ref::Bound(d) => d.checked_sub(cut).map(Ref::Bound),
            Ref::Local(_) => None,
            r => Some(r),
        };
        return reader.lookup(name).and_then(|(r, _)| rebase(r))
            == owner.lookup(name).map(|(r, _)| r);
    }
    match e {
        Expr::Let {
            name, value, body, ..
        } => {
            if !same_reads(value, reader, owner, cut, bound) {
                return false;
            }
            bound.push(name.clone());
            let yes = same_reads(body, reader, owner, cut, bound);
            bound.pop();
            yes
        }
        Expr::Arrow { params, body, .. } => {
            let n = bound.len();
            bound.extend(params.iter().cloned());
            let yes = same_reads(body, reader, owner, cut, bound);
            bound.truncate(n);
            yes
        }
        Expr::Match {
            subject,
            var,
            some,
            none,
            ..
        } => {
            if !same_reads(subject, reader, owner, cut, bound)
                || !same_reads(none, reader, owner, cut, bound)
            {
                return false;
            }
            bound.push(var.clone());
            let yes = same_reads(some, reader, owner, cut, bound);
            bound.pop();
            yes
        }
        _ => e
            .operands()
            .all(|e| same_reads(e, reader, owner, cut, bound)),
    }
}

/// The SVG fold borrows declarations and the same shared bodies the runtime compiles.
#[derive(Default)]
pub(super) struct SvgFold {
    #[cfg(test)]
    calls: usize,
    #[cfg(test)]
    clones: usize,
    #[cfg(test)]
    pub(super) clone_seed: bool,
}
impl SvgFold {
    fn children<'n>(
        &mut self,
        nodes: &'n [Node],
        fns: &BTreeMap<&str, (&contract_syntax::FnDecl, &Expr)>,
        owners: &BTreeSet<u32>,
    ) -> Vec<(&'n Node, Option<crate::keyframes::Limit>)> {
        #[cfg(test)]
        if self.clone_seed {
            let copied: Vec<_> = fns
                .values()
                .map(|(f, _)| {
                    self.clones += 1;
                    (*f).clone()
                })
                .collect();
            std::hint::black_box(copied);
        }
        crate::svg::constant_children(
            nodes,
            &mut |cond| {
                crate::keyframes::condition(
                    cond,
                    &|name| fns.get(name).copied(),
                    #[cfg(test)]
                    &mut self.calls,
                )
            },
            owners,
        )
    }
}

#[cfg(test)]
mod svg_cost {
    use super::*;
    fn accepted(fold: &SvgFold, conditions: usize) -> bool {
        fold.clones == 0 && fold.calls == conditions
    }
    #[test]
    fn svg_condition_work_is_independent_of_declared_functions() {
        for functions in [8, 64] {
            for lists in [8, 64] {
                for conditions in [0, 8, 64] {
                    let mut source = String::new();
                    for i in 0..functions {
                        source += &format!("fn f{i}(): bool = true\n");
                    }
                    source += "component App\n  view\n    svg\n";
                    for i in 0..lists {
                        source += "      g\n";
                        for _ in 0..conditions {
                            source +=
                                &format!("        if f{}()\n          circle r=1\n", i % functions);
                        }
                        source += "        circle r=2\n";
                    }
                    let file = contract_syntax::parse(&source).unwrap();
                    let checked = contract_types::check(&file, crate::tags::style).unwrap();
                    contract_analyze::check(&checked).unwrap();
                    for seed in [false, true] {
                        let start = std::time::Instant::now();
                        let mut fold = SvgFold {
                            clone_seed: seed,
                            ..Default::default()
                        };
                        let (plan, _) = crate::lower_with_sites(
                            &checked,
                            (None, Vec::new()),
                            crate::sites::CaptureSites::None,
                            crate::Profile::Web,
                            None,
                            None,
                            None,
                            Some(&mut fold),
                        )
                        .unwrap();
                        assert!(
                            plan.regions.is_empty(),
                            "all eligible conditions in this fixture fold"
                        );
                        assert_eq!(plan.nodes.len(), 1 + lists * (2 + conditions));
                        assert_eq!(accepted(&fold, lists * conditions), !seed);
                        assert_eq!(
                            fold.clones,
                            if seed {
                                functions * (1 + lists * (2 + conditions))
                            } else {
                                0
                            },
                            "the clone seed reaches only the child lists inside the SVG"
                        );
                        eprintln!("functions={functions} lists={lists} conditions={} seed={seed} clones={} calls={} ms={:.3}", lists*conditions, fold.clones, fold.calls, start.elapsed().as_secs_f64()*1000.);
                    }
                }
            }
        }
    }
}
