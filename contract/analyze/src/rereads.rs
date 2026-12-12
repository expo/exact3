//! LLP 1172.013 Q9: reads see the snapshot; a read after an effective write
//! is refused, directly or through transitive derive dependencies and calls.
//! Statements run in order, reading each right side before recording its
//! write. Branches leave the union of their writes. Only an unchanged value
//! or paths proved exclusive by an unchanged discriminator are exempt.

use super::sends::{exclusive, forget_where, scoped_facts, Guard};
use super::{AnalyzeError, Related};
use contract_syntax::inline::{calls::shown, Expanded};
use contract_syntax::{BinOp, Component, Expr, File, Span, Stmt};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone)]
struct Write<'a> {
    span: Span,
    guard: Guard,
    calls: Vec<(&'a str, Span)>,
    fields: Option<BTreeSet<&'a str>>,
}
type Written<'a> = BTreeMap<&'a str, Vec<Write<'a>>>;

/// The fields a record update replaces. Other fields retain their value.
fn copied<'a>(target: &str, expr: &'a Expr, bound: &[&str]) -> Option<BTreeSet<&'a str>> {
    let Expr::RecordUpdate { base, fields, .. } = expr else {
        return None;
    };
    let Expr::Ident(from, _) = base.as_ref() else {
        return None;
    };
    if from != target || bound.contains(&from.as_str()) {
        return None;
    }
    fields
        .iter()
        .map(|a| match a {
            Expr::NamedArg(field, _, _) => Some(field.as_str()),
            _ => None,
        })
        .collect()
}

struct Walk<'a> {
    derives: &'a BTreeMap<&'a str, &'a contract_syntax::Binding>,
    dependencies: &'a BTreeMap<&'a str, BTreeSet<&'a str>>,
    slots: &'a BTreeSet<&'a str>,
    calls: Vec<(&'a str, Span)>,
    binders: Vec<(&'a str, Span)>,
    statement: Span,
    /// Substituted child derives retain their declaration spans.
    origins: &'a BTreeMap<Span, String>,
    uses: &'a BTreeMap<(Span, Span), Span>,
    out: Vec<AnalyzeError>,
    derived: Vec<(&'a str, Option<&'a str>, Option<Span>, Guard)>,
    #[cfg(test)]
    fault: Fault,
}

impl<'a> Walk<'a> {
    fn block(
        &mut self,
        stmts: &'a [Stmt],
        guard: &mut Guard,
        written: &mut Written<'a>,
        bound: &mut Vec<&'a str>,
    ) {
        let depth = bound.len();
        let bind_depth = self.binders.len();
        for stmt in stmts {
            self.statement = stmt.span();
            self.derived.clear();
            match stmt {
                Stmt::Let { name, expr, span } => {
                    self.reads(expr, guard, written, bound, None, &[], None);
                    bound.push(name);
                    self.binders.push((name, *span));
                }
                Stmt::Assign { target, expr, span } => {
                    #[cfg(test)]
                    if self.fault == Fault::BeforeWrite {
                        written.entry(target).or_default().push(Write {
                            span: *span,
                            guard: guard.clone(),
                            calls: self.calls.clone(),
                            fields: None,
                        });
                    }
                    self.reads(expr, guard, written, bound, None, &[], None);
                    // Assigning the snapshot value to itself cannot change any read.
                    if matches!(expr, Expr::Ident(n, _) if n == target && !bound.contains(&n.as_str()))
                    {
                        continue;
                    }
                    // Changed discriminators cannot prove exclusion under both rules.
                    let changed = |name: &str| name == target || self.derives.contains_key(name);
                    forget_where(guard, changed);
                    for w in written.values_mut().flatten() {
                        forget_where(&mut w.guard, changed);
                    }
                    written.entry(target).or_default().push(Write {
                        span: *span,
                        guard: guard.clone(),
                        calls: self.calls.clone(),
                        fields: copied(target, expr, bound),
                    });
                }
                Stmt::Command { args, .. } | Stmt::Send { args, .. } => {
                    for e in args {
                        self.reads(e, guard, written, bound, None, &[], None);
                    }
                }
                Stmt::Refresh { .. } | Stmt::More { .. } | Stmt::Retry { .. } => {}
                Stmt::Call {
                    action, body, span, ..
                } => {
                    self.calls.push((action, *span));
                    #[cfg(test)]
                    let saved = written.clone();
                    self.block(body, guard, written, bound);
                    #[cfg(test)]
                    if self.fault == Fault::CalledWrite {
                        *written = saved;
                    }
                    self.calls.pop();
                }
                Stmt::If {
                    cond,
                    then,
                    otherwise,
                    ..
                } => {
                    // A condition is a read even when a write's guard decides
                    // its snapshot result (a chain of phases).
                    self.reads(cond, guard, written, bound, None, &[], None);
                    let mut inner = guard.clone();
                    inner.extend(scoped_facts(cond, &self.binders));
                    let mut other = written.clone();
                    let mut outer = guard.clone();
                    self.block(then, &mut inner, written, bound);
                    self.block(otherwise, &mut outer, &mut other, bound);
                    merge(written, other);
                    guard.retain(|f| inner.contains(f) && outer.contains(f));
                }
                Stmt::Match {
                    subject,
                    some,
                    none,
                    span,
                } => {
                    self.reads(subject, guard, written, bound, None, &[], None);
                    let mut other = written.clone();
                    let (mut a, mut b) = (guard.clone(), guard.clone());
                    self.binders.push((&some.0, *span));
                    bound.push(&some.0);
                    self.block(&some.1, &mut a, written, bound);
                    bound.pop();
                    self.binders.pop();
                    self.block(none, &mut b, &mut other, bound);
                    merge(written, other);
                    guard.retain(|f| a.contains(f) && b.contains(f));
                }
                Stmt::MatchArms {
                    subject,
                    outcome,
                    arms,
                    ..
                } => {
                    self.reads(subject, guard, written, bound, None, &[], None);
                    if let Some(o) = outcome {
                        if let Some(g) = &o.gate {
                            self.reads(g, guard, written, bound, None, &[], None);
                        }
                    }
                    let base_written = written.clone();
                    let mut common_guard = guard.clone();
                    for (idx, arm) in arms.iter().enumerate() {
                        let mut arm_guard = guard.clone();
                        let mut arm_written = if idx == 0 {
                            std::mem::take(written)
                        } else {
                            base_written.clone()
                        };
                        let bd = bound.len();
                        let bnd = self.binders.len();
                        for b in arm.pattern.bindings().iter().filter(|b| b.as_str() != "_") {
                            self.binders.push((b.as_str(), arm.span));
                            bound.push(b.as_str());
                        }
                        self.block(&arm.body, &mut arm_guard, &mut arm_written, bound);
                        bound.truncate(bd);
                        self.binders.truncate(bnd);
                        if idx == 0 {
                            *written = arm_written;
                            common_guard = arm_guard;
                        } else {
                            merge(written, arm_written);
                            common_guard.retain(|f| arm_guard.contains(f));
                        }
                    }
                    *guard = common_guard;
                }
            }
        }
        bound.truncate(depth);
        self.binders.truncate(bind_depth);
    }

    #[allow(clippy::too_many_arguments)]
    fn reads(
        &mut self,
        e: &'a Expr,
        guard: &Guard,
        written: &Written<'a>,
        bound: &mut Vec<&'a str>,
        site: Option<Span>,
        path: &[String],
        field: Option<&'a str>,
    ) {
        if written.is_empty() {
            return;
        }
        let mut path = Cow::Borrowed(path);
        let mut site = site;
        if let Some(name) = self.origins.get(&e.span()) {
            if !path.contains(name) {
                path.to_mut().push(name.clone());
                site = site
                    .or_else(|| self.uses.get(&(self.statement, e.span())).copied())
                    .or(Some(self.statement));
            }
        }
        match e {
            Expr::Ident(n, at) if !bound.contains(&n.as_str()) => {
                if let Some(d) = self.derives.get(n.as_str()).copied() {
                    #[cfg(test)]
                    if self.fault == Fault::DeriveChain && !path.is_empty() {
                        return;
                    }
                    let at = site.or(Some(*at));
                    let slots = &self.dependencies[n.as_str()];
                    let writes = || slots.iter().filter_map(|n| written.get(n)).flatten();
                    if writes().next().is_none() {
                        return;
                    }
                    // Nested guards can only exclude more writes. Reuse a read
                    // when all writes to its dependencies are equally possible.
                    let same = |g: &Guard| {
                        g == guard
                            || writes()
                                .all(|w| exclusive(&w.guard, g) == exclusive(&w.guard, guard))
                    };
                    if self.derived.iter().any(|(name, f, s, g)| {
                        *name == d.name && *f == field && *s == at && same(g)
                    }) {
                        return;
                    }
                    self.derived.push((&d.name, field, at, guard.clone()));
                    path.to_mut().push(d.name.clone());
                    let binders = std::mem::take(&mut self.binders);
                    self.reads(&d.expr, guard, written, &mut Vec::new(), at, &path, field);
                    self.binders = binders;
                } else if self.slots.contains(n.as_str()) {
                    let stale = |w: &&Write<'_>| {
                        let exclusive_path = exclusive(&w.guard, guard);
                        #[cfg(test)]
                        let exclusive_path = exclusive_path && self.fault != Fault::Exclusive;
                        !exclusive_path
                            && !field.is_some_and(|f| {
                                w.fields.as_ref().is_some_and(|fs| !fs.contains(f))
                            })
                    };
                    if let Some(w) = written
                        .get(n.as_str())
                        .and_then(|ws| ws.iter().rev().find(stale))
                    {
                        self.report(n, site.unwrap_or(*at), w, &path);
                    }
                }
            }
            Expr::Member(inner, name, _) => {
                self.reads(inner, guard, written, bound, site, &path, Some(name))
            }
            // pending is a separate settled fact, unchanged within the action.
            Expr::Call(name, _, _) if name == "pending" => {}
            Expr::Binary(BinOp::And, a, b, _) => {
                self.reads(a, guard, written, bound, site, &path, None);
                let mut held = guard.clone();
                held.extend(scoped_facts(a, &self.binders));
                self.reads(b, &held, written, bound, site, &path, None);
            }
            Expr::Ternary(c, a, b, _) => {
                self.reads(c, guard, written, bound, site, &path, None);
                let mut held = guard.clone();
                held.extend(scoped_facts(c, &self.binders));
                self.reads(a, &held, written, bound, site, &path, field);
                self.reads(b, guard, written, bound, site, &path, field);
            }
            _ => {
                for (inner, binds) in e.scoped_operands() {
                    let depth = bound.len();
                    bound.extend(binds.iter());
                    let bind_depth = self.binders.len();
                    self.binders.extend(binds.iter().map(|n| (n, e.span())));
                    self.reads(inner, guard, written, bound, site, &path, None);
                    bound.truncate(depth);
                    self.binders.truncate(bind_depth);
                }
            }
        }
    }

    fn report(&mut self, slot: &str, at: Span, w: &Write<'_>, path: &[String]) {
        if self
            .out
            .iter()
            .any(|e| e.span == at && e.related.first().is_some_and(|r| r.span == w.span))
        {
            return;
        }
        let slot = shown(slot);
        let via = self
            .calls
            .iter()
            .map(|(n, _)| format!("action `{}`", shown(n)))
            .chain(path.iter().map(|n| format!("derive `{n}`")))
            .collect::<Vec<_>>();
        let via = if via.is_empty() {
            String::new()
        } else {
            format!(" through {}", via.join(" → "))
        };
        let mut related = vec![Related {
            span: w.span,
            note: format!("`{slot}` is assigned here"),
        }];
        for (n, span) in w.calls.iter().chain(self.calls.iter()) {
            if !related.iter().any(|r| r.span == *span) {
                related.push(Related {
                    span: *span,
                    note: format!("called action `{}`", shown(n)),
                });
            }
        }
        let writer = w
            .calls
            .iter()
            .map(|(n, _)| format!(" through action `{}`", shown(n)))
            .collect::<String>();
        self.out.push(AnalyzeError {
            id: "analyze-read-after-assign", span: at, related,
            message: format!("`{slot}` is read{via} after its assignment at line {}{writer}. Reads see the state before the action; writes publish together. Bind the intended value before assigning and read the binding: for the new value, ``let next = count + 1; count = next; label = `n=${{next}}` ``; for the old value, ``let was = count; count = count + 1; label = `n=${{was}}` ``.", w.span.line),
        });
    }
}

fn merge<'a>(into: &mut Written<'a>, from: Written<'a>) {
    for (slot, ws) in from {
        let have = into.entry(slot).or_default();
        for w in ws {
            if !have
                .iter()
                .any(|x| x.span == w.span && x.guard == w.guard && x.calls == w.calls)
            {
                have.push(w);
            }
        }
    }
}

/// Original child-derive reads: expanded expressions retain declaration ranges.
/// This records provenance only; the statement walk decides whether a read is stale.
fn provenance(file: &File) -> (BTreeMap<Span, String>, BTreeMap<(Span, Span), Span>) {
    fn expr(e: &Expr, stmt: Span, c: &Component, uses: &mut BTreeMap<(Span, Span), Span>) {
        if let Expr::Ident(n, at) = e {
            if let Some(d) = c.derives.iter().find(|d| d.name == *n) {
                uses.insert((stmt, d.expr.span()), *at);
            }
        }
        for (e, _) in e.scoped_operands() {
            expr(e, stmt, c, uses);
        }
    }
    fn block(stmts: &[Stmt], c: &Component, uses: &mut BTreeMap<(Span, Span), Span>) {
        for s in stmts {
            match s {
                Stmt::Let { expr: e, .. } | Stmt::Assign { expr: e, .. } => {
                    expr(e, s.span(), c, uses)
                }
                Stmt::Send { args, .. } | Stmt::Command { args, .. } => {
                    for e in args {
                        expr(e, s.span(), c, uses);
                    }
                }
                Stmt::If {
                    cond,
                    then,
                    otherwise,
                    ..
                } => {
                    expr(cond, s.span(), c, uses);
                    block(then, c, uses);
                    block(otherwise, c, uses);
                }
                Stmt::Match {
                    subject,
                    some,
                    none,
                    ..
                } => {
                    expr(subject, s.span(), c, uses);
                    block(&some.1, c, uses);
                    block(none, c, uses);
                }
                Stmt::MatchArms {
                    subject,
                    outcome,
                    arms,
                    ..
                } => {
                    expr(subject, s.span(), c, uses);
                    if let Some(o) = outcome {
                        if let Some(g) = &o.gate {
                            expr(g, s.span(), c, uses);
                        }
                    }
                    for arm in arms {
                        block(&arm.body, c, uses);
                    }
                }
                Stmt::Call { body, .. } => block(body, c, uses),
                Stmt::Refresh { .. } | Stmt::More { .. } | Stmt::Retry { .. } => {}
            }
        }
    }
    let mut origins = BTreeMap::new();
    let mut uses = BTreeMap::new();
    for c in file
        .components
        .iter()
        .skip(1)
        .filter(|c| !c.derives.is_empty())
    {
        for d in &c.derives {
            origins.insert(d.expr.span(), format!("{}.{}", c.name, d.name));
        }
        for a in &c.actions {
            block(&a.body, c, &mut uses);
        }
    }
    (origins, uses)
}

/// A later read can name a written slot or reach it through a derive.
/// Count shadowed names, the current target and sibling arms conservatively.
fn later_read<'a>(
    stmts: &'a [Stmt],
    written: &mut BTreeSet<&'a str>,
    derives: &BTreeMap<&str, &contract_syntax::Binding>,
) -> bool {
    stmts.iter().any(|s| {
        let prior = !written.is_empty();
        if let Stmt::Assign { target, .. } = s {
            written.insert(target);
        }
        let relevant = |e: &Expr| match e {
            Expr::Ident(n, _) => written.contains(n.as_str()) || derives.contains_key(n.as_str()),
            _ => false,
        };
        let reads = |e: &Expr| prior && e.walk().any(relevant);
        match s {
            Stmt::Assign { expr, .. } | Stmt::Let { expr, .. } => reads(expr),
            Stmt::Command { args, .. } | Stmt::Send { args, .. } => args.iter().any(reads),
            Stmt::If {
                cond,
                then,
                otherwise,
                ..
            } => {
                reads(cond)
                    || later_read(then, written, derives)
                    || later_read(otherwise, written, derives)
            }
            Stmt::Match { some, none, .. } => {
                prior || later_read(&some.1, written, derives) || later_read(none, written, derives)
            }
            Stmt::MatchArms { arms, .. } => {
                prior
                    || arms
                        .iter()
                        .any(|arm| later_read(&arm.body, written, derives))
            }
            Stmt::Call { body, .. } => later_read(body, written, derives),
            Stmt::Refresh { .. } | Stmt::More { .. } | Stmt::Retry { .. } => false,
        }
    })
}

/// Conservative slot closures only prune impossible reads. The precise walk
/// still owns scope, guards, fields and the diagnostic's dependency path.
fn dependencies<'a>(
    derives: &BTreeMap<&'a str, &'a contract_syntax::Binding>,
    slots: &BTreeSet<&'a str>,
) -> BTreeMap<&'a str, BTreeSet<&'a str>> {
    fn expr<'a>(
        e: &'a Expr,
        derives: &BTreeMap<&'a str, &'a contract_syntax::Binding>,
        slots: &BTreeSet<&'a str>,
        memo: &mut BTreeMap<&'a str, BTreeSet<&'a str>>,
        out: &mut BTreeSet<&'a str>,
    ) {
        if let Expr::Ident(n, _) = e {
            if let Some(d) = derives.get(n.as_str()) {
                if !memo.contains_key(n.as_str()) {
                    // Cycles are already refused by the type pass.
                    memo.insert(&d.name, BTreeSet::new());
                    let mut closure = BTreeSet::new();
                    expr(&d.expr, derives, slots, memo, &mut closure);
                    memo.insert(&d.name, closure);
                }
                out.extend(&memo[n.as_str()]);
            } else if slots.contains(n.as_str()) {
                out.insert(n);
            }
        }
        for (inner, _) in e.scoped_operands() {
            expr(inner, derives, slots, memo, out);
        }
    }
    let mut memo = BTreeMap::new();
    for d in derives.values() {
        if !memo.contains_key(d.name.as_str()) {
            let mut closure = BTreeSet::new();
            expr(&d.expr, derives, slots, &mut memo, &mut closure);
            memo.insert(d.name.as_str(), closure);
        }
    }
    memo
}

pub(super) fn check(file: &File, expanded: &Expanded) -> Vec<AnalyzeError> {
    check_with(
        file,
        expanded,
        #[cfg(test)]
        Fault::None,
    )
}

fn check_with(file: &File, expanded: &Expanded, #[cfg(test)] fault: Fault) -> Vec<AnalyzeError> {
    let mut out = Vec::new();
    let mut check = |c: &Component| {
        check_component_rereads(
            file,
            c,
            &mut out,
            #[cfg(test)]
            fault,
        )
    };
    check(&expanded.root);
    // Check local actions in retained components too (LLP 1243.002 Wave 4).
    if !expanded.unexpanded.is_empty() {
        let (called, _) = contract_syntax::inline::calls::expand_file(file);
        for c in called.components.iter().skip(1) {
            if expanded.unexpanded.contains(&c.name) && !c.actions.is_empty() {
                check(c);
            }
        }
    }
    out
}

fn check_component_rereads(
    file: &File,
    c: &Component,
    out: &mut Vec<AnalyzeError>,
    #[cfg(test)] fault: Fault,
) {
    let derives = c.derives.iter().map(|d| (d.name.as_str(), d)).collect();
    let candidates: Vec<_> = c
        .actions
        .iter()
        .filter(|a| later_read(&a.body, &mut BTreeSet::new(), &derives))
        .collect();
    if candidates.is_empty() {
        return;
    }
    let slots: BTreeSet<&str> = c
        .states
        .iter()
        .map(|s| s.name.as_str())
        .chain(c.mutations.iter().map(|m| m.name.as_str()))
        .collect();
    let dependencies = dependencies(&derives, &slots);
    let (origins, uses) = provenance(file);
    for a in candidates {
        let mut walk = Walk {
            derives: &derives,
            dependencies: &dependencies,
            slots: &slots,
            calls: Vec::new(),
            binders: Vec::new(),
            statement: a.span,
            origins: &origins,
            uses: &uses,
            out: Vec::new(),
            derived: Vec::new(),
            #[cfg(test)]
            fault,
        };
        walk.block(
            &a.body,
            &mut Guard::new(),
            &mut Written::new(),
            &mut a.params.iter().map(|p| p.name.as_str()).collect(),
        );
        for e in walk.out {
            if !out
                .iter()
                .any(|x| x.span == e.span && x.related == e.related)
            {
                out.push(e);
            }
        }
    }
}

#[cfg(test)]
#[derive(Clone, Copy, PartialEq)]
enum Fault {
    None,
    DeriveChain,
    BeforeWrite,
    Exclusive,
    CalledWrite,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fixtures_refuse_each_seeded_analysis_fault() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../cli/tests/fixtures/read-after-write");
        for (fault, fixture, stale) in [
            (Fault::DeriveChain, "derive-chain.refuse.contract", true),
            (Fault::BeforeWrite, "direct.accept.contract", false),
            (Fault::Exclusive, "conditional-write.accept.contract", false),
            (Fault::CalledWrite, "callee-write.refuse.contract", true),
        ] {
            let src = std::fs::read_to_string(root.join(fixture)).unwrap();
            let file = contract_syntax::parse(&src).unwrap();
            if fault == Fault::Exclusive {
                // Repeating the first arm still reads only k. The next arm reads n.
                let body = &file.components[0].actions[0].body;
                let mut written = BTreeSet::from(["n"]);
                let derives = BTreeMap::new();
                assert!(!later_read(&body[..1], &mut written, &derives));
                assert!(later_read(&body[1..], &mut written, &derives));
            }
            let expanded = contract_syntax::expand(&file).unwrap();
            let refuses = |fault| !check_with(&file, &expanded, fault).is_empty();
            assert_eq!(refuses(Fault::None), stale, "{fixture}");
            assert_ne!(refuses(fault), stale, "seed survived: {fixture}");
        }
    }
}
