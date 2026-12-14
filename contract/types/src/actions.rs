//! Action bodies (LLP 1017 P2): statements through every branch, and the
//! block-scoped, immutable `let` locals of LLP 1035.005.000 D2.

use super::{calls, checks, err, infer, ComponentTypes, Ref, Scope, Shapes, Sink, Ty, TypeError};
use contract_syntax::{Action, Component, Expr, Span, Stmt};

/// The `let`s a block sees: those in force (declared above, in it or a
/// block around it) and those declared below, which it may not read yet.
#[derive(Clone, Default)]
struct Lets<'a> {
    bound: Vec<(&'a str, Span)>,
    later: Vec<(&'a str, Span)>,
    patterns: Vec<(&'a str, Span)>,
}

/// A component's states, mutations and actions by name, each to its first
/// declaration's index (as a scan finds it). Built once for all of a pass's
/// bodies and handlers: a scan for each of them is quadratic in a large root.
pub(super) struct Names<'c> {
    /// The component the names are of.
    pub(super) c: &'c Component,
    states: std::collections::HashMap<&'c str, usize>,
    mutations: std::collections::HashMap<&'c str, usize>,
    pub(super) actions: std::collections::HashMap<&'c str, usize>,
}

impl<'c> Names<'c> {
    pub(super) fn new(c: &'c Component) -> Self {
        let first = |it: &mut dyn Iterator<Item = &'c str>| {
            let mut m = std::collections::HashMap::new();
            for (i, n) in it.enumerate() {
                m.entry(n).or_insert(i);
            }
            m
        };
        Names {
            c,
            states: first(&mut c.states.iter().map(|s| s.name.as_str())),
            mutations: first(&mut c.mutations.iter().map(|m| m.name.as_str())),
            actions: first(&mut c.actions.iter().map(|a| a.name.as_str())),
        }
    }
}

/// Check an action's body, recording each statement's refusal and moving
/// on. A lifted action's `let` may spell a root name its child never saw.
pub(super) fn check_body(
    action: &Action,
    scope: &Scope,
    names: &Names<'_>,
    ct: &mut ComponentTypes,
    shapes: &Shapes,
    bindings: &calls::Bindings<'_>,
    sink: &mut Sink,
) -> Vec<usize> {
    let mut cx = Cx {
        c: names.c,
        names,
        ct,
        shapes,
        sink,
        lifted: action.name.contains('#'),
        bindings,
        written: Vec::new(),
    };
    cx.block(&action.body, scope, &Lets::default());
    cx.written
}

struct Cx<'c, 's> {
    c: &'c Component,
    names: &'c Names<'c>,
    ct: &'c mut ComponentTypes,
    shapes: &'c Shapes,
    sink: &'s mut Sink,
    lifted: bool,
    bindings: &'c calls::Bindings<'c>,
    written: Vec<usize>,
}

impl Cx<'_, '_> {
    fn block<'a>(&mut self, stmts: &'a [Stmt], scope: &Scope, outer: &Lets<'a>) {
        let mut scope = scope.clone();
        let mut lets = outer.clone();
        let mut here: Vec<(&str, Span)> = Vec::new();
        for (i, stmt) in stmts.iter().enumerate() {
            lets.later = outer.later.clone();
            lets.later
                .extend(stmts[i + 1..].iter().filter_map(|s| match s {
                    Stmt::Let { name, span, .. } => Some((name.as_str(), *span)),
                    _ => None,
                }));
            if let Some(e) = read_too_early(stmt, &scope, &lets) {
                self.sink.push(e);
                continue;
            }
            if let Some(e) = calls::called_for_value(stmt, &scope, self.shapes) {
                self.sink.push(e);
                continue;
            }
            if let Stmt::Let { name, expr, span } = stmt {
                let declared = self.declare(name, *span, &here, &scope);
                self.sink.keep_unit(declared);
                let ty = self.sink.keep(infer(expr, &scope, self.shapes));
                // A refused `let` still binds, so what reads it is not
                // refused again as an unknown name.
                scope.push(vec![(name.clone(), Ref::Local(0), ty)]);
                here.push((name, *span));
                lets.bound.push((name, *span));
                continue;
            }
            let checked = self.stmt(stmt, &scope, &lets);
            self.sink.keep_unit(checked);
            if let Stmt::Command { span, .. } = stmt {
                if self.shapes.named_origin_add(*span) {
                    scope.push_write_id(*span, 0);
                }
            }
        }
    }

    /// A `let`'s name: new in its block, and naming nothing already in scope.
    fn declare(
        &self,
        name: &str,
        span: Span,
        here: &[(&str, Span)],
        scope: &Scope,
    ) -> Result<(), TypeError> {
        if let Some((_, first)) = here.iter().find(|(n, _)| *n == name) {
            return err(
                "type-let-duplicate",
                format!(
                    "`{name}` is already declared by the `let` on line {}: a block declares a local once; give this value its own name",
                    first.line
                ),
                span,
            );
        }
        if self.lifted {
            return Ok(());
        }
        let Some((r, _)) = scope.lookup(name) else {
            return Ok(());
        };
        let what = match r {
            Ref::Slot(_) => "a state",
            Ref::Derive(_) => "a derive",
            Ref::Resource(_) => "a resource",
            Ref::Mutation(_) => "a mutation",
            Ref::Action(_) => "an action",
            Ref::Prop(_) => "a prop",
            Ref::Param(_) => "a parameter",
            Ref::Item(_) | Ref::Index(_) | Ref::Bound(_) | Ref::Local(_) => "a local",
        };
        err(
            "type-let-shadow",
            format!(
                "`{name}` is already {what} here: a `let` never shadows a name in scope; give the local its own name"
            ),
            span,
        )
    }

    fn write_shadow(
        &self,
        name: &str,
        action: Span,
        binding: Ref,
        lets: &Lets<'_>,
    ) -> (&'static str, Span) {
        let c = self.c;
        let (kind, at) = match binding {
            Ref::Slot(i) => ("state", c.states.get(i as usize).map(|b| b.span)),
            Ref::Derive(i) => ("derive", c.derives.get(i as usize).map(|b| b.span)),
            Ref::Resource(i) => ("resource", c.resources.get(i as usize).map(|b| b.span)),
            Ref::Mutation(i) => ("mutation", c.mutations.get(i as usize).map(|b| b.span)),
            Ref::Action(i) => ("action", c.actions.get(i as usize).map(|b| b.span)),
            Ref::Prop(i) => (
                "prop",
                c.props
                    .iter()
                    .chain(&c.injects)
                    .nth(i as usize)
                    .map(|b| b.span),
            ),
            Ref::Param(i) => (
                "parameter",
                c.actions
                    .iter()
                    .find(|a| a.span == action)
                    .and_then(|a| a.params.get(i as usize))
                    .map(|b| b.span),
            ),
            Ref::Local(_) | Ref::Bound(_) | Ref::Index(_) | Ref::Item(_) => (
                "local",
                lets.bound
                    .iter()
                    .chain(&lets.patterns)
                    .filter_map(|&(bound, at)| (bound == name).then_some(at))
                    .max(),
            ),
        };
        let names = &self.shapes.collections.as_ref().unwrap().names;
        let at = at.unwrap_or(action);
        (kind, names.get(&at).copied().unwrap_or(at))
    }

    fn stmt<'a>(
        &mut self,
        stmt: &'a Stmt,
        scope: &Scope,
        lets: &Lets<'a>,
    ) -> Result<(), TypeError> {
        let (c, shapes) = (self.c, self.shapes);
        match stmt {
            Stmt::Let { .. } => unreachable!("bound by the block"),
            Stmt::Assign { target, expr, span } => {
                if let Some((_, at)) = lets.bound.iter().rev().find(|(n, _)| n == target) {
                    return err(
                        "type-let-reassign",
                        format!(
                            "`{target}` is the `let` on line {}, and a local is never reassigned: choose its value where it is bound, `let {target} = cond ? this : that`; or give the new value its own `let`, or make `{target}` a `state`",
                            at.line
                        ),
                        *span,
                    );
                }
                let Some(si) = self.names.states.get(target.as_str()).copied() else {
                    // A mutation's slot may be assigned (`session = none`);
                    // its type is `option<T>` and is never inferred from here.
                    if let Some(mi) = self.names.mutations.get(target.as_str()).copied() {
                        let t = infer(expr, scope, shapes)?;
                        let mt = Ty::Option(Box::new(self.ct.mutations[mi].clone()));
                        if !super::enums::accepts_write(&mt, expr, &t, scope, shapes) {
                            return err(
                                "type-assign",
                                super::enums::assignment_error(target, &mt, expr, &t),
                                *span,
                            );
                        }
                        return Ok(());
                    }
                    if shapes.route_components.contains(&self.c.name)
                        && shapes.route_slot.as_deref() == Some(target.as_str())
                    {
                        let t = infer(expr, scope, shapes)?;
                        let rt = Ty::Record("Router".into());
                        if t != Ty::Unknown && t != rt {
                            return err(
                                "type-assign",
                                format!("`{target}` is `Router`, cannot assign `{t}`"),
                                *span,
                            );
                        }
                        return Ok(());
                    }
                    if shapes.static_data.contains_key(target.as_str()) {
                        return err(
                            "type-assign-const",
                            format!("`{target}` is a build-time `data` binding and cannot be reassigned"),
                            *span,
                        );
                    }
                    return err(
                        "type-assign-not-state",
                        format!("`{target}` is not a state or a mutation"),
                        *span,
                    );
                };
                let t = infer(expr, scope, shapes)?;
                let slot = &self.ct.slots[si];
                if super::enums::contains(slot)
                    || super::ids::contains(slot)
                    || slot.contains_list_maximum()
                {
                    if !super::enums::accepts_write(slot, expr, &t, scope, shapes) {
                        return err(
                            "type-assign",
                            super::enums::assignment_error(target, &self.ct.slots[si], expr, &t),
                            *span,
                        );
                    }
                    self.written.push(si);
                    return Ok(());
                }
                match self.ct.slots[si].unify(&t) {
                    Some(u) => {
                        self.ct.slots[si] = u;
                        self.written.push(si);
                    }
                    None => {
                        return err(
                            "type-assign",
                            super::enums::assignment_error(target, &self.ct.slots[si], expr, &t),
                            *span,
                        )
                    }
                }
            }
            Stmt::Command { name, args, span } => {
                if let Some(write) = shapes.collections.as_ref().and_then(|c| c.writes.get(span)) {
                    return super::collections::check_write(
                        write,
                        args,
                        scope,
                        shapes,
                        *span,
                        |binding| self.write_shadow(&write.target, write.action, binding, lets),
                    );
                }
                // A native module's send that answers nothing (LLP 1133.004
                // D5): its one options record, as a `send`'s arguments are.
                if shapes.effects.contains(name) {
                    let mut params = Vec::with_capacity(args.len());
                    for arg in args {
                        params.push(crate::source_argument(arg, name, scope, shapes)?);
                    }
                    return crate::record_source(self.ct, name, params, Ty::Unit, *span);
                }
                // Check prop and inject arguments here, then check the target
                // action after lifting (LLP 1089 D1, D7).
                if !contract_syntax::HOST_COMMANDS.contains(&name.as_str()) {
                    if let Some((Ref::Prop(_), Ty::Action(params))) = scope.lookup(name) {
                        return calls::prop_args(
                            name,
                            params.as_deref(),
                            args,
                            scope,
                            shapes,
                            *span,
                        );
                    }
                }
                // Refused as ambiguous (LLP 1089 D1): not a host command's too.
                if shapes.ambiguous.contains(span) {
                    return Ok(());
                }
                crate::account::other(name, *span)?;
                return checks::check_command(name, args, scope, shapes, &c.name, *span);
            }
            Stmt::Call { .. } => {
                return calls::check(
                    stmt,
                    self.lifted,
                    self.names,
                    self.ct,
                    scope,
                    shapes,
                    self.bindings,
                )
            }
            Stmt::Send {
                target,
                source,
                args,
                span,
                ..
            } => {
                let Some(mi) = self.names.mutations.get(target.as_str()).copied() else {
                    return err(
                        "type-send-not-mutation",
                        format!(
                            "`{target}` is not a mutation: declare `mutation {target} as shape T`"
                        ),
                        *span,
                    );
                };
                if matches!(
                    source.as_str(),
                    "startActivity" | "updateActivity" | "endActivity"
                ) {
                    crate::activities::send(
                        source,
                        args,
                        scope,
                        shapes,
                        &self.ct.mutations[mi],
                        *span,
                    )?;
                }
                let mut params = Vec::with_capacity(args.len());
                for (i, arg) in args.iter().enumerate() {
                    params.push(match crate::activity_option_type(source, i) {
                        Some(ty) => ty,
                        None => crate::source_argument(arg, source, scope, shapes)?,
                    });
                }
                let result = self.ct.mutations[mi].clone();
                if args.is_empty() && matches!(source.as_str(), "exactSignIn" | "exactSignOut") {
                    crate::account::fields(source, &result, shapes, *span)?;
                } else {
                    crate::account::other(source, *span)?;
                }
                crate::record_source(self.ct, source, params, result, *span)?;
            }
            Stmt::More { target, span } => {
                if !scope.paginated_resource(target) {
                    return err(
                        "type-more-not-paginated",
                        format!("`more {target}` needs a resource declared with `pages`"),
                        *span,
                    );
                }
            }
            Stmt::Retry { target, span } => {
                if !matches!(scope.lookup(target), Some((Ref::Resource(i), _)) if (i as usize) < c.resources.len())
                {
                    return err(
                        "type-retry-not-resource",
                        format!("name a resource after `retry` instead of `{target}`"),
                        *span,
                    );
                }
            }
            Stmt::Refresh { target, span } => {
                let served = (self.shapes.collections.as_ref())
                    .and_then(|collections| collections.collection(target, *span))
                    .is_some_and(|decl| decl.served.is_some());
                if served {
                    return err(
                        "lower-collection-refresh",
                        format!("`{target}` is asked again when it opens; refreshing a served collection is later work"),
                        *span,
                    );
                }
                if !c.resources.iter().any(|r| &r.name == target) {
                    return err(
                        "type-refresh-not-resource",
                        format!("`{target}` is not a resource"),
                        *span,
                    );
                }
            }
            Stmt::If {
                cond,
                then,
                otherwise,
                ..
            } => {
                match infer(cond, scope, shapes) {
                    Ok(Ty::Bool) => {}
                    Ok(_) => self.sink.push(TypeError {
                        id: "type-condition",
                        message: "`if` needs a bool".into(),
                        span: cond.span(),
                    }),
                    Err(e) => self.sink.push(e),
                }
                self.block(then, scope, lets);
                self.block(otherwise, scope, lets);
            }
            Stmt::Match {
                subject,
                some,
                none,
                span,
            } => {
                let ts = infer(subject, scope, shapes)?;
                let Ty::Option(inner) = ts else {
                    return err(
                        "type-match-subject",
                        format!("`match` needs an option, given `{ts}`"),
                        subject.span(),
                    );
                };
                let mut inner_scope = scope.clone();
                inner_scope.push(vec![(some.0.clone(), Ref::Local(0), (*inner).clone())]);
                if let Some(collections) = &shapes.collections {
                    let mut inner_lets = lets.clone();
                    let at = collections.names.get(span).copied().unwrap_or(*span);
                    inner_lets.patterns.push((&some.0, at));
                    self.block(&some.1, &inner_scope, &inner_lets);
                } else {
                    self.block(&some.1, &inner_scope, lets);
                }
                self.block(none, scope, lets);
            }
            Stmt::MatchArms {
                subject,
                outcome,
                arms,
                span,
            } => {
                let kind = crate::match_arms::classify(subject, outcome.as_deref(), scope, shapes)?;
                let mut covered = std::collections::BTreeSet::new();
                let mut has_wildcard = false;
                for arm in arms {
                    let bindings = match crate::match_arms::check_arm_pattern(
                        &kind,
                        &arm.pattern,
                        arm.span,
                        shapes,
                        &mut covered,
                        &mut has_wildcard,
                    ) {
                        Ok(b) => b,
                        Err(e) => {
                            self.sink.push(e);
                            continue;
                        }
                    };
                    let mut inner_scope = scope.clone();
                    if !bindings.is_empty() {
                        inner_scope.push(
                            bindings
                                .into_iter()
                                .enumerate()
                                .map(|(i, (b, t))| (b, Ref::Local(i as u32), t))
                                .collect(),
                        );
                    }
                    self.block(&arm.body, &inner_scope, lets);
                }
                crate::match_arms::check_exhaustive(&kind, &covered, has_wildcard, *span, shapes)?;
            }
        }
        Ok(())
    }
}

/// A read of a `let` declared below it, in this block or one around it:
/// statements run in order, and a local is read only after its line.
fn read_too_early(stmt: &Stmt, scope: &Scope, lets: &Lets<'_>) -> Option<TypeError> {
    if lets.later.is_empty() {
        return None;
    }
    let mut reads = Vec::new();
    match stmt {
        Stmt::Let { expr, .. } | Stmt::Assign { expr, .. } => {
            names(expr, &mut Vec::new(), &mut reads)
        }
        Stmt::Command { args, .. } | Stmt::Send { args, .. } | Stmt::Call { args, .. } => {
            for a in args {
                names(a, &mut Vec::new(), &mut reads);
            }
        }
        Stmt::If { cond: e, .. } | Stmt::Match { subject: e, .. } => {
            names(e, &mut Vec::new(), &mut reads)
        }
        Stmt::MatchArms {
            subject: e,
            outcome,
            ..
        } => {
            names(e, &mut Vec::new(), &mut reads);
            if let Some(o) = outcome {
                if let Some(g) = &o.gate {
                    names(g, &mut Vec::new(), &mut reads);
                }
            }
        }
        Stmt::Refresh { .. } | Stmt::More { .. } | Stmt::Retry { .. } => {}
    }
    reads.into_iter().find_map(|(name, span)| {
        let (_, at) = lets.later.iter().find(|(n, _)| *n == name)?;
        scope.lookup(name).is_none().then(|| TypeError {
            id: "type-let-before-declaration",
            message: format!(
                "`{name}` is read before the `let` on line {} declares it: a local is visible only to the statements after it",
                at.line
            ),
            span,
        })
    })
}

/// The names `e` reads, outside the binders written inside it.
fn names<'e>(e: &'e Expr, bound: &mut Vec<&'e str>, out: &mut Vec<(&'e str, Span)>) {
    if let Expr::Ident(n, span) = e {
        if !bound.contains(&n.as_str()) {
            out.push((n, *span));
        }
    }
    for (child, binds) in e.scoped_operands() {
        let depth = bound.len();
        bound.extend(binds.iter());
        names(child, bound, out);
        bound.truncate(depth);
    }
}
