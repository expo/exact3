//! `lower-resource-launch-identity` (LLP 1027.005 D6): an identifying
//! argument of a resource that is this launch's own — the `epochAtZero` or
//! `seed` of an `exactTime()` resource, through a derive, a state (its
//! initial value or an action's assignment), a list or a `fn` that holds it
//! or the resource. It differs at every launch, so the answer a
//! store-reading resource kept at the last launch never matches it, and its
//! first frame never shows that answer (LLP 1027 D4); after `with` it still
//! reaches the source but does not identify the answer. So is one that
//! equals it at launch, the runner's test (`kept.rs`, `say_of_launch`): plus
//! or minus a value that is zero then (`epochAtZero + tick * 60000` with
//! `tick` starting at 0). A field of that name on
//! anything else (a saved recording's `epochAtZero`) is the app's own value,
//! and a time made from the epoch that differs from it at launch
//! (`epochAtZero + performanceNow()`) may be what a fetch is about: neither
//! is named.

use crate::LowerError;
use contract_syntax::{BinOp, Component, Expr, FnDecl, ResourceDecl, Stmt, UnOp};
use std::collections::BTreeSet;

/// The fields of `exactTime()` that differ at every launch.
const OF_LAUNCH: &[&str] = &["epochAtZero", "seed"];

/// What the root's names hold, as far as the launch goes.
struct Names<'a> {
    fns: &'a [FnDecl],
    /// An `exactTime()` resource, or a name holding one.
    clocks: BTreeSet<String>,
    /// A launch's own value, or a name holding one: a derive, a state's
    /// initial value, or a state an action assigns one.
    launch: BTreeSet<String>,
    /// A state or derive that is zero at launch.
    zero: BTreeSet<String>,
}

/// A `fn` parameter and what its argument held: (name, a clock, the launch's own).
type Local = (String, bool, bool);

impl<'a> Names<'a> {
    fn of(root: &Component, fns: &'a [FnDecl]) -> Names<'a> {
        let mut names = Names {
            fns,
            clocks: root
                .resources
                .iter()
                .filter(|r| r.source == "exactTime")
                .map(|r| r.name.clone())
                .collect(),
            launch: BTreeSet::new(),
            zero: BTreeSet::new(),
        };
        // Each round adds the names the last one made known; the bindings
        // bound the rounds.
        for _ in 0..=root.states.len() + root.derives.len() {
            let (mut clocks, mut launch, mut zero) = (
                names.clocks.clone(),
                names.launch.clone(),
                names.zero.clone(),
            );
            for b in root.states.iter().chain(&root.derives) {
                if names.clock(&b.expr, &[]) {
                    clocks.insert(b.name.clone());
                }
                if names.of_launch(&b.expr, &[], 4) {
                    launch.insert(b.name.clone());
                }
                if names.zero(&b.expr, &[]) {
                    zero.insert(b.name.clone());
                }
            }
            for a in &root.actions {
                names.assigns(&a.body, &mut launch);
            }
            if clocks == names.clocks && launch == names.launch && zero == names.zero {
                break;
            }
            (names.clocks, names.launch, names.zero) = (clocks, launch, zero);
        }
        names
    }

    /// Every state a statement list assigns a launch's own value to.
    fn assigns(&self, body: &[Stmt], out: &mut BTreeSet<String>) {
        for s in body {
            match s {
                Stmt::Assign { target, expr, .. } if self.of_launch(expr, &[], 4) => {
                    out.insert(target.clone());
                }
                Stmt::If {
                    then, otherwise, ..
                } => {
                    self.assigns(then, out);
                    self.assigns(otherwise, out);
                }
                Stmt::Match { some, none, .. } => {
                    self.assigns(&some.1, out);
                    self.assigns(none, out);
                }
                Stmt::MatchArms { arms, .. } => {
                    for arm in arms {
                        self.assigns(&arm.body, out);
                    }
                }
                Stmt::Call { body, .. } => self.assigns(body, out),
                Stmt::Let { .. }
                | Stmt::Assign { .. }
                | Stmt::Command { .. }
                | Stmt::Send { .. }
                | Stmt::Refresh { .. }
                | Stmt::More { .. }
                | Stmt::Retry { .. } => {}
            }
        }
    }

    fn clock(&self, e: &Expr, locals: &[Local]) -> bool {
        match e {
            Expr::Ident(n, _) => match locals.iter().rev().find(|(l, ..)| l == n) {
                Some(&(_, clock, _)) => clock,
                None => self.clocks.contains(n),
            },
            Expr::Typed(inner, _, _) => self.clock(inner, locals),
            _ => false,
        }
    }

    /// Whether `e` is zero at launch: a literal 0, a state whose initial
    /// value is, or a derive that is; a product with one; a sum or
    /// difference of two.
    fn zero(&self, e: &Expr, locals: &[Local]) -> bool {
        match e {
            Expr::Number(n, _) => *n == 0.0,
            Expr::Ident(n, _) => !locals.iter().any(|(l, ..)| l == n) && self.zero.contains(n),
            Expr::Typed(inner, _, _) | Expr::Unary(UnOp::Neg, inner, _) => self.zero(inner, locals),
            Expr::Binary(BinOp::Mul, a, b, _) => self.zero(a, locals) || self.zero(b, locals),
            Expr::Binary(BinOp::Add | BinOp::Sub, a, b, _) => {
                self.zero(a, locals) && self.zero(b, locals)
            }
            _ => false,
        }
    }

    /// Whether `e` is the launch's own: a clock's `epochAtZero` or `seed`, a
    /// name holding one, a list holding one, a `fn` returning one (`depth`
    /// bounds the expansion), or one plus or minus a value zero at launch.
    fn of_launch(&self, e: &Expr, locals: &[Local], depth: u32) -> bool {
        match e {
            Expr::Binary(BinOp::Add, a, b, _) => {
                (self.of_launch(a, locals, depth) && self.zero(b, locals))
                    || (self.zero(a, locals) && self.of_launch(b, locals, depth))
            }
            Expr::Binary(BinOp::Sub, a, b, _) => {
                self.of_launch(a, locals, depth) && self.zero(b, locals)
            }
            Expr::Member(inner, field, _) => {
                OF_LAUNCH.contains(&field.as_str()) && self.clock(inner, locals)
            }
            Expr::Ident(n, _) => match locals.iter().rev().find(|(l, ..)| l == n) {
                Some(&(_, _, launch)) => launch,
                None => self.launch.contains(n),
            },
            Expr::Typed(inner, _, _) => self.of_launch(inner, locals, depth),
            Expr::List(items, _) => items.iter().any(|i| self.of_launch(i, locals, depth)),
            Expr::Call(name, args, _) if depth > 0 => {
                let Some(f) = self.fns.iter().find(|f| &f.name == name) else {
                    return false;
                };
                let bound: Vec<Local> = f
                    .params
                    .iter()
                    .zip(args)
                    .map(|(p, a)| {
                        (
                            p.name.clone(),
                            self.clock(a, locals),
                            self.of_launch(a, locals, depth),
                        )
                    })
                    .collect();
                self.of_launch(&f.body, &bound, depth - 1)
            }
            _ => false,
        }
    }
}

pub(super) fn launch_identity(root: &Component, fns: &[FnDecl], out: &mut Vec<LowerError>) {
    let names = Names::of(root, fns);
    // A `transient` resource keeps no answer to show (LLP 1156.005 D4).
    for r in root.resources.iter().filter(|r| !r.transient) {
        let identity = &r.args[..r.identity.unwrap_or(r.args.len())];
        for (k, arg) in identity.iter().enumerate() {
            if names.of_launch(arg, &[], 4) {
                out.push(LowerError {
                    id: "lower-resource-launch-identity",
                    message: message(r, identity, k),
                    span: arg.span(),
                });
            }
        }
    }
}

/// `lower-keep-gated-by-pending` (LLP 1240.002 D4): a `keep` resource seeds commit 0 on relaunch
/// while its background refresh is still `pending(r)` (`current(r) == false`). Checking
/// `!pending(r)` (or `r is Ok`, which lowers to `!pending(r) && !failed(r)`) hides the kept answer
/// until the network reply arrives.
pub(super) fn keep_gated_by_pending(root: &Component, out: &mut Vec<LowerError>) {
    let kept: BTreeSet<&str> = root
        .resources
        .iter()
        .filter(|r| r.keep && !r.transient)
        .map(|r| r.name.as_str())
        .collect();
    if kept.is_empty() {
        return;
    }
    let mut warned = BTreeSet::new();
    let mut scan = |expr: &Expr| {
        scan_not_pending_on_kept(expr, &kept, &mut warned, out);
    };
    for d in &root.derives {
        scan(&d.expr);
    }
    for p in &root.provides {
        scan(&p.expr);
    }
    for node in contract_syntax::Node::walk(&root.view) {
        if let contract_syntax::Node::When { cond, .. } = node {
            scan(cond);
        }
    }
}

fn is_pending_of<'a>(expr: &'a Expr, kept: &BTreeSet<&str>) -> Option<&'a str> {
    match expr {
        Expr::Typed(inner, ..) => is_pending_of(inner, kept),
        Expr::Call(name, args, _) if name == "pending" && args.len() == 1 => {
            if let Expr::Ident(res, _) = &args[0] {
                kept.contains(res.as_str()).then_some(res.as_str())
            } else {
                None
            }
        }
        _ => None,
    }
}

fn scan_not_pending_on_kept(
    expr: &Expr,
    kept: &BTreeSet<&str>,
    warned: &mut BTreeSet<(String, u32)>,
    out: &mut Vec<LowerError>,
) {
    match expr {
        Expr::Unary(UnOp::Not, inner, span) => {
            if let Some(res) = is_pending_of(inner, kept) {
                let name = authored(res);
                if warned.insert((name.to_owned(), span.line)) {
                    out.push(LowerError {
                        id: "lower-keep-gated-by-pending",
                        message: format!(
                            "`{name}` says `keep`, so commit 0 holds its last kept answer while the relaunch refresh is still pending; gating rendering on `!pending({name})` or `{name} is Ok` hides the kept first frame until the network replies. Render from `{name}`'s value directly (or check `current({name})` only for a refreshing indicator)"
                        ),
                        span: *span,
                    });
                }
                return;
            }
            scan_not_pending_on_kept(inner, kept, warned, out);
        }
        _ => {
            for child in expr.operands() {
                scan_not_pending_on_kept(child, kept, warned, out);
            }
        }
    }
}

/// The warning for `r`'s identifying argument `k`, with the declaration it
/// would be. The source receives the call's arguments and then the ones
/// after `with`, in order: an argument moved from the end of the call keeps
/// its place, one moved from before another changes the source's
/// parameters too.
fn message(r: &ResourceDecl, identity: &[Expr], k: usize) -> String {
    let name = authored(&r.name);
    let said = written(&identity[k]);
    let rest: Vec<String> = identity
        .iter()
        .enumerate()
        .filter(|&(j, _)| j != k)
        .map(|(_, e)| written(e))
        .collect();
    let context: Vec<String> = std::iter::once(said.clone())
        .chain(r.args[identity.len()..].iter().map(written))
        .collect();
    let declaration = format!(
        "resource {name} = {}({}) with {}",
        r.source,
        rest.join(", "),
        context.join(", ")
    );
    let order = if k + 1 == identity.len() {
        "the source receives it where it did".to_string()
    } else {
        format!(
            "the source then receives it after the call's other arguments, so change `{}`'s parameters to that order too",
            r.source
        )
    };
    format!(
        "`{name}`'s kept answer is never shown at launch because `{said}` changes every launch: a store-reading resource's first frame shows the answer kept at the last launch only when its identifying arguments match (LLP 1027 D4). Pass it after `with` (`{declaration}`), which still reaches the source but is not counted; {order}",
    )
}

/// A lifted or hoisted identifier without its inliner suffix (`#hash`, `@Component`).
fn authored(name: &str) -> &str {
    let name = contract_syntax::inline::calls::shown(name);
    name.split('@').next().unwrap_or(name)
}

/// An argument as written, for the declaration the warning suggests:
/// names, members, literals and calls of them; anything else `…`.
fn written(e: &Expr) -> String {
    match e {
        Expr::Member(inner, field, _) => format!("{}.{field}", written(inner)),
        Expr::Ident(n, _) => authored(n).into(),
        Expr::Number(n, _) => n.to_string(),
        Expr::Str(s, _) => format!("{s:?}"),
        Expr::Bool(b, _) => b.to_string(),
        Expr::Call(name, args, _) => format!(
            "{}({})",
            authored(name),
            args.iter().map(written).collect::<Vec<_>>().join(", ")
        ),
        Expr::Typed(inner, _, _) => written(inner),
        _ => "…".into(),
    }
}
