//! Action composition (LLP 1089): an action calls an action of its own
//! component, an `action` prop or an injected action, as a statement, where
//! any statement may stand. A host command keeps its name (D1). A call is
//! its callee's statements expanded in place (D2): one commit, every
//! statement reading the state as the action found it, the writes landing
//! in statement order. LLP 1017 §11's tail call is one case of it.
//!
//! Expansion runs in three steps:
//!
//! 1. [`expand_file`], before any component is checked: a call of the same
//!    component becomes a [`Stmt::Call`] holding the callee's statements,
//!    each in its own component's scope (D7). Its parameters are `let`s of
//!    the call's arguments; every name the callee binds is renamed apart.
//! 2. [`resolve`], after lifting: a prop or inject call, which lifting marked
//!    with the action the prop or the `provide` named ([`MARK`]), becomes the
//!    same, the owner's lifted statements run in the owner's scope.
//! 3. [`hygiene`], after the type pass: a caller's own parameters and
//!    binders are renamed apart, so no callee's read of the component's
//!    names is captured by one of them where lowering puts the callee.
//!    The type pass reads the authored names first, so its refusals of a
//!    `let` speak in them.
//!
//! A call's body is closed over its caller's names: only the arguments,
//! and the parameters' `let`s that bind them, are the caller's expressions.
//! Cycles are refused (D4), and so is a body that grows past [`LIMIT`]
//! statements, as soon as it does.

use super::subst::{subst_expr, subst_outcome_subject, subst_stmts, Subst};
use crate::ast::{Action, Component, Expr, File, ShapeDecl, Stmt};
use crate::parser::SyntaxError;
use crate::{Span, HOST_COMMANDS};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

/// A prop or inject call between lifting and [`resolve`]: the action the
/// prop named, after this prefix (`@` cannot begin an authored name), on a
/// [`Stmt::Call`] with no body yet.
pub const MARK: &str = "@call:";

/// The statements one action may grow to as its calls expand (D4).
pub const LIMIT: usize = 1024;

/// The prefix of a lifted action's capture parameters (`inline.rs`).
const CAPTURE: &str = "@capture:";

/// Every statement node in `body`, the arms' and the calls' included.
pub fn size(body: &[Stmt]) -> usize {
    body.iter()
        .map(|s| {
            1 + match s {
                Stmt::If {
                    then, otherwise, ..
                } => size(then) + size(otherwise),
                Stmt::Match { some, none, .. } => size(&some.1) + size(none),
                Stmt::MatchArms { arms, .. } => arms.iter().map(|arm| size(&arm.body)).sum(),
                Stmt::Call { body, .. } => size(body),
                _ => 0,
            }
        })
        .sum()
}

/// A statement `name(…)` whose name is both a host command and an action,
/// an `action` prop or an injected action of the component it is written
/// in (LLP 1089 D1). It is refused at every
/// statement position, whatever its arguments, in a same-named action too:
/// a host command added later must never silently take a call over.
/// Declaring or binding such a name stays legal.
#[derive(Debug, Clone, PartialEq)]
pub struct Ambiguous {
    /// The call statement.
    pub span: Span,
    /// The name it calls.
    pub name: String,
    /// `action`, `action prop` or `injected action`.
    pub what: &'static str,
    /// The component it is written in.
    pub owner: String,
    /// Where that component declares the name.
    pub declared: Span,
}

impl Ambiguous {
    /// The refusal's id.
    pub const ID: &'static str = "syntax-call-ambiguous";

    /// What the refusal says.
    pub fn message(&self) -> String {
        let (name, owner, what) = (&self.name, &self.owner, self.what);
        let rename = match what {
            "action" => "Rename the action and update its bindings",
            "action prop" => "Rename the prop and update its bindings",
            _ => "Rename the inject and the `provide` that fills it",
        };
        format!(
            "`{name}()` names both a host command and {what} `{owner}.{name}`. {rename}. Call the renamed {what} to invoke it; keep `{name}()` to invoke the host command"
        )
    }
}

/// Every ambiguous call statement in `file`'s actions, each checked against
/// the component it is written in, before any expansion or lifting.
pub fn ambiguous(file: &File) -> Vec<Ambiguous> {
    fn walk(body: &[Stmt], c: &Component, shapes: &[ShapeDecl], out: &mut Vec<Ambiguous>) {
        for s in body {
            match s {
                Stmt::Command { name, span, .. } if HOST_COMMANDS.contains(&name.as_str()) => {
                    // The primitive `action`, not a shape the file names so.
                    let action = |p: &&crate::ast::Param| {
                        p.name == *name
                            && p.ty.as_ref().is_some_and(|ty| {
                                matches!(ty, crate::TypeExpr::Action(Some(_), _))
                                    || (super::is_action(ty)
                                        && !shapes.iter().any(|s| s.name == "action"))
                            })
                    };
                    let found = c
                        .actions
                        .iter()
                        .find(|a| a.name == *name)
                        .map(|a| ("action", a.span))
                        .or_else(|| c.props.iter().find(action).map(|p| ("action prop", p.span)))
                        .or_else(|| {
                            c.injects
                                .iter()
                                .find(action)
                                .map(|p| ("injected action", p.span))
                        });
                    if let Some((what, declared)) = found {
                        out.push(Ambiguous {
                            span: *span,
                            name: name.clone(),
                            what,
                            owner: c.name.clone(),
                            declared,
                        });
                    }
                }
                Stmt::If {
                    then, otherwise, ..
                } => {
                    walk(then, c, shapes, out);
                    walk(otherwise, c, shapes, out);
                }
                Stmt::Match { some, none, .. } => {
                    walk(&some.1, c, shapes, out);
                    walk(none, c, shapes, out);
                }
                Stmt::MatchArms { arms, .. } => {
                    for arm in arms {
                        walk(&arm.body, c, shapes, out);
                    }
                }
                Stmt::Call { body, .. } => walk(body, c, shapes, out),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    for c in &file.components {
        for a in &c.actions {
            walk(&a.body, c, &file.shapes, &mut out);
        }
    }
    out
}

/// Whether a statement `name(…)` in `c`'s actions calls one of them.
fn calls_own(c: &Component, name: &str) -> bool {
    !HOST_COMMANDS.contains(&name) && c.actions.iter().any(|a| a.name == name)
}

/// Whether any statement of `body`, in a call's body too, is a call `want`
/// accepts.
fn any_call(body: &[Stmt], want: &dyn Fn(&Stmt) -> bool) -> bool {
    body.iter().any(|s| {
        want(s)
            || match s {
                Stmt::If {
                    then, otherwise, ..
                } => any_call(then, want) || any_call(otherwise, want),
                Stmt::Match { some, none, .. } => any_call(&some.1, want) || any_call(none, want),
                Stmt::MatchArms { arms, .. } => arms.iter().any(|arm| any_call(&arm.body, want)),
                Stmt::Call { body, .. } => any_call(body, want),
                _ => false,
            }
    })
}

/// The file with every same-component call expanded, each component's in
/// its own scope, and what could not be. Running it again changes nothing.
pub fn expand_file(file: &File) -> (Cow<'_, File>, Vec<SyntaxError>) {
    let any_same_component_call = file.components.iter().any(|c| {
        !c.actions.is_empty() && {
            let own = |s: &Stmt| matches!(s, Stmt::Command { name, .. } if calls_own(c, name));
            c.actions.iter().any(|a| any_call(&a.body, &own))
        }
    });
    if !any_same_component_call {
        return (Cow::Borrowed(file), Vec::new());
    }
    let records = super::record_constructors(file);
    let writes = file
        .names
        .collection_writes()
        .map(|(span, _)| *span)
        .collect();
    let mut out = Cow::Borrowed(file);
    let mut errors = Vec::new();
    for (ci, c) in file.components.iter().enumerate() {
        let own = |s: &Stmt| matches!(s, Stmt::Command { name, .. } if calls_own(c, name));
        if !c.actions.iter().any(|a| any_call(&a.body, &own)) {
            continue;
        }
        let mut cx = Cx {
            actions: by_name(&c.actions),
            local: true,
            records: &records,
            writes: &writes,
            tags: ('s', 'v'),
            path: Vec::new(),
            fresh: 0,
            size: 0,
            over: false,
            errors: Vec::new(),
            curried_args: BTreeSet::new(),
        };
        for (ai, action) in c.actions.iter().enumerate() {
            if !any_call(&action.body, &own) {
                continue;
            }
            let body = cx.action(action);
            out.to_mut().components[ci].actions[ai].body = body;
        }
        errors.extend(cx.errors);
    }
    dedup(&mut errors);
    (out, errors)
}

/// Resolve every marked prop and inject call in the lifted `actions`, in
/// place: the owner's statements, run where the call stands.
pub(super) fn resolve(
    actions: &mut [Action],
    records: &BTreeSet<String>,
    file: &File,
    curried_args: &mut BTreeMap<String, (Expr, super::Owner)>,
    errors: &mut Vec<SyntaxError>,
) {
    let marked = |s: &Stmt| matches!(s, Stmt::Call { action, .. } if action.starts_with(MARK));
    if !actions.iter().any(|a| any_call(&a.body, &marked)) {
        curried_args.clear();
        return;
    }
    let originals: Vec<Action> = actions.to_vec();
    let writes = file
        .names
        .collection_writes()
        .map(|(span, _)| *span)
        .collect();
    let mut cx = Cx {
        actions: by_name(&originals),
        local: false,
        records,
        writes: &writes,
        tags: ('t', 'u'),
        path: Vec::new(),
        fresh: 0,
        size: 0,
        over: false,
        errors: Vec::new(),
        curried_args: BTreeSet::new(),
    };
    for action in actions.iter_mut() {
        if any_call(&action.body, &marked) {
            action.body = cx.action(action);
        }
    }
    curried_args.retain(|name, _| cx.curried_args.contains(name));
    let mut found = cx.errors;
    dedup(&mut found);
    errors.extend(found);
}

/// Rename every caller's own parameters and binders apart (`name@c{k}`,
/// `name@b{k}`; expansion's are `@s`/`@v` and `@t`/`@u`), the arguments and the parameters' `let`s of its calls with
/// them. A callee reads the component's names in the caller's block, where
/// lowering puts it; renamed, no parameter, `let` or `match` binding of the
/// caller spells one of them.
///
/// `k` is drawn as LLP 1017 §11's tail call drew it, a caller's statements
/// and then each callee's, so a plan built before calls existed keeps its
/// parameters' names, and its bytes (LLP 1089 D8).
pub fn hygiene(actions: &mut [Action], records: &BTreeSet<String>) {
    let mut fresh = 0;
    for action in actions.iter_mut() {
        let (locals, calls) = name_counts(&action.body);
        if calls == 0 {
            continue;
        }
        fresh += 1;
        let k = fresh;
        let mut map = BTreeMap::new();
        for p in action.params.iter_mut().filter(|p| !p.name.contains('@')) {
            let renamed = format!("{}@c{k}", p.name);
            map.insert(p.name.clone(), Expr::Ident(renamed.clone(), p.span));
            p.name = renamed;
        }
        if locals != 0 || !map.is_empty() {
            let body = subst_stmts(
                &action.body,
                &mut Subst::values(&map, records),
                &BTreeMap::new(),
            );
            action.body = apart(&body, 'b', records, &mut fresh);
        }
        fresh += calls;
    }
}

/// Count the caller's local bindings and the names its calls draw (LLP 1017 §11).
/// Even a caller with nothing to rename advances the counter for later actions.
fn name_counts(body: &[Stmt]) -> (u32, u32) {
    let (mut locals, mut calls) = (0, 0);
    let mut stack: Vec<(&[Stmt], bool)> = Vec::new();
    let mut next = Some((body, false));
    while let Some((block, nested)) = next {
        for stmt in block {
            let names = if nested { &mut calls } else { &mut locals };
            match stmt {
                Stmt::Let { .. } => *names += 1,
                Stmt::If {
                    then, otherwise, ..
                } => {
                    stack.push((then, nested));
                    stack.push((otherwise, nested));
                }
                Stmt::Match { some, none, .. } => {
                    *names += 1;
                    stack.push((&some.1, nested));
                    stack.push((none, nested));
                }
                Stmt::MatchArms { arms, .. } => {
                    for arm in arms {
                        *names += arm.pattern.bindings().len() as u32;
                        stack.push((&arm.body, nested));
                    }
                }
                Stmt::Call { args, body, .. } => {
                    // One name for the call's parameters. Skip their leading `let`s.
                    calls += 1;
                    stack.push((&body[args.len().min(body.len())..], true));
                }
                _ => {}
            }
        }
        next = stack.pop();
    }
    (locals, calls)
}

/// Every `let` and `match` binding in `body` renamed to a name no author
/// can write, its reads with it; a call's body is its own and is left as it
/// is, its arguments and parameters' `let`s renamed with the rest.
fn apart(body: &[Stmt], tag: char, records: &BTreeSet<String>, fresh: &mut u32) -> Vec<Stmt> {
    apart_with(body, tag, records, fresh, &BTreeMap::new())
}

fn apart_with(
    body: &[Stmt],
    tag: char,
    records: &BTreeSet<String>,
    fresh: &mut u32,
    outer_env: &BTreeMap<String, String>,
) -> Vec<Stmt> {
    let mut env = outer_env.clone();
    let mut out = Vec::with_capacity(body.len());
    for stmt in body {
        let mut subst = Subst::values(&env, records);
        match stmt {
            Stmt::Let { name, expr, span } => {
                let expr = if env.is_empty() {
                    expr.clone()
                } else {
                    subst_expr(expr, &mut subst)
                };
                *fresh += 1;
                let renamed = format!("{name}@{tag}{fresh}");
                env.insert(name.clone(), renamed.clone());
                out.push(Stmt::Let {
                    name: renamed,
                    expr,
                    span: *span,
                });
            }
            Stmt::Assign { target, expr, span } => out.push(Stmt::Assign {
                target: target.clone(),
                expr: if env.is_empty() {
                    expr.clone()
                } else {
                    subst_expr(expr, &mut subst)
                },
                span: *span,
            }),
            Stmt::Command { name, args, span } => out.push(Stmt::Command {
                name: name.clone(),
                args: if env.is_empty() {
                    args.clone()
                } else {
                    args.iter().map(|a| subst_expr(a, &mut subst)).collect()
                },
                span: *span,
            }),
            Stmt::Send {
                target,
                source,
                args,
                span,
            } => out.push(Stmt::Send {
                target: target.clone(),
                source: source.clone(),
                args: if env.is_empty() {
                    args.clone()
                } else {
                    args.iter().map(|a| subst_expr(a, &mut subst)).collect()
                },
                span: *span,
            }),
            Stmt::Refresh { .. } | Stmt::More { .. } | Stmt::Retry { .. } => {
                out.push(stmt.rename_resource(|target| {
                    env.get(target)
                        .cloned()
                        .unwrap_or_else(|| target.to_owned())
                }));
            }
            Stmt::If {
                cond,
                then,
                otherwise,
                span,
            } => {
                let cond = if env.is_empty() {
                    cond.clone()
                } else {
                    subst_expr(cond, &mut subst)
                };
                out.push(Stmt::If {
                    cond,
                    then: apart_with(then, tag, records, fresh, &env),
                    otherwise: apart_with(otherwise, tag, records, fresh, &env),
                    span: *span,
                });
            }
            Stmt::Match {
                subject,
                some,
                none,
                span,
            } => {
                let subject = if env.is_empty() {
                    subject.clone()
                } else {
                    subst_expr(subject, &mut subst)
                };
                *fresh += 1;
                let renamed = format!("{}@{tag}{fresh}", some.0);
                let mut some_env = env.clone();
                some_env.insert(some.0.clone(), renamed.clone());
                let some_body = apart_with(&some.1, tag, records, fresh, &some_env);
                let none_body = apart_with(none, tag, records, fresh, &env);
                out.push(Stmt::Match {
                    subject,
                    some: (renamed, some_body),
                    none: none_body,
                    span: *span,
                });
            }
            Stmt::MatchArms {
                subject,
                outcome,
                arms,
                span,
            } => {
                let subject = if env.is_empty() {
                    subject.clone()
                } else {
                    subst_expr(subject, &mut subst)
                };
                let outcome = outcome.as_ref().map(|o| {
                    if env.is_empty() {
                        o.clone()
                    } else {
                        subst_outcome_subject(o, &mut subst)
                    }
                });
                let arms = arms
                    .iter()
                    .map(|arm| {
                        let mut arm_env = env.clone();
                        let pattern = match &arm.pattern {
                            crate::ast::MatchPattern::Variant {
                                qualifier,
                                variant,
                                bindings,
                            } => crate::ast::MatchPattern::Variant {
                                qualifier: qualifier.clone(),
                                variant: variant.clone(),
                                bindings: bindings
                                    .iter()
                                    .map(|b| {
                                        if b == "_" {
                                            b.clone()
                                        } else {
                                            *fresh += 1;
                                            let renamed = format!("{b}@{tag}{fresh}");
                                            arm_env.insert(b.clone(), renamed.clone());
                                            renamed
                                        }
                                    })
                                    .collect(),
                            },
                            other => other.clone(),
                        };
                        crate::ast::StmtMatchArm {
                            pattern,
                            body: apart_with(&arm.body, tag, records, fresh, &arm_env),
                            span: arm.span,
                        }
                    })
                    .collect();
                out.push(Stmt::MatchArms {
                    subject,
                    outcome,
                    arms,
                    span: *span,
                });
            }
            Stmt::Call {
                action,
                args,
                body,
                authored,
                curried,
                binding,
                span,
            } => {
                let params = args.len().min(body.len());
                let inner: Vec<Stmt> = if env.is_empty() {
                    body.clone()
                } else {
                    let mut v: Vec<Stmt> = body[..params]
                        .iter()
                        .map(|st| match st {
                            Stmt::Let { name, expr, span } => Stmt::Let {
                                name: name.clone(),
                                expr: subst_expr(expr, &mut subst),
                                span: *span,
                            },
                            other => other.clone(),
                        })
                        .collect();
                    v.extend(body[params..].iter().cloned());
                    v
                };
                out.push(Stmt::Call {
                    action: action.clone(),
                    args: if env.is_empty() {
                        args.clone()
                    } else {
                        args.iter().map(|a| subst_expr(a, &mut subst)).collect()
                    },
                    body: inner,
                    authored: *authored,
                    curried: *curried,
                    binding: *binding,
                    span: *span,
                });
            }
        }
    }
    out
}

/// Keep one refusal per place: a cycle met from each action on it is one
/// cycle.
fn dedup(errors: &mut Vec<SyntaxError>) {
    let mut seen = BTreeSet::new();
    errors.retain(|e| seen.insert((e.span, e.id, e.message.clone())));
}

#[derive(Clone, Copy)]
struct Callee<'a> {
    action: &'a Action,
    /// The first step on the current path with this name, if any.
    start: Option<usize>,
}

/// Keep the first declaration on a duplicate, as the lookup before expansion does.
fn by_name(actions: &[Action]) -> BTreeMap<&str, Callee<'_>> {
    let mut named = BTreeMap::new();
    for action in actions {
        named.entry(action.name.as_str()).or_insert(Callee {
            action,
            start: None,
        });
    }
    named
}

struct Cx<'a> {
    actions: BTreeMap<&'a str, Callee<'a>>,
    /// Step 1 recognizes local calls. Step 2 expands only the calls lifting marked.
    local: bool,
    records: &'a BTreeSet<String>,
    writes: &'a BTreeSet<Span>,
    /// The letters a callee's parameters and binders are renamed with:
    /// each step its own, so a name one step draws never spells another's.
    tags: (char, char),
    /// The actions on the way to this call, the caller first.
    path: Vec<String>,
    fresh: u32,
    /// The statements the action being expanded holds so far.
    size: usize,
    /// It passed [`LIMIT`]: no further call of it expands.
    over: bool,
    errors: Vec<SyntaxError>,
    curried_args: BTreeSet<String>,
}

impl Cx<'_> {
    fn calls_local(&self, name: &str) -> bool {
        self.local && !HOST_COMMANDS.contains(&name) && self.actions.contains_key(name)
    }

    /// `action`'s body with its calls expanded.
    fn action(&mut self, action: &Action) -> Vec<Stmt> {
        self.size = size(&action.body);
        self.over = false;
        self.expand(&action.name, &action.body)
    }

    /// A lifted body can repeat a name. Keep the outermost step for the cycle diagnostic.
    fn expand(&mut self, name: &str, body: &[Stmt]) -> Vec<Stmt> {
        let depth = self.path.len();
        if let Some(callee) = self.actions.get_mut(name) {
            callee.start.get_or_insert(depth);
        }
        self.path.push(name.to_string());
        let body = self.block(body);
        self.path.pop();
        if let Some(callee) = self.actions.get_mut(name) {
            if callee.start == Some(depth) {
                callee.start = None;
            }
        }
        body
    }

    fn refuse(&mut self, id: &'static str, message: String, span: Span) {
        self.errors.push(SyntaxError { id, message, span });
    }

    /// A block with every call in it expanded, at every position: a call's
    /// own body too, where step 2 finds the prop calls of a callee of the
    /// same component.
    fn block(&mut self, body: &[Stmt]) -> Vec<Stmt> {
        body.iter().map(|s| self.stmt(s)).collect()
    }

    fn stmt(&mut self, stmt: &Stmt) -> Stmt {
        match stmt {
            Stmt::If {
                cond,
                then,
                otherwise,
                span,
            } => Stmt::If {
                cond: cond.clone(),
                then: self.block(then),
                otherwise: self.block(otherwise),
                span: *span,
            },
            Stmt::Match {
                subject,
                some,
                none,
                span,
            } => Stmt::Match {
                subject: subject.clone(),
                some: (some.0.clone(), self.block(&some.1)),
                none: self.block(none),
                span: *span,
            },
            Stmt::MatchArms {
                subject,
                outcome,
                arms,
                span,
            } => Stmt::MatchArms {
                subject: subject.clone(),
                outcome: outcome.clone(),
                arms: arms
                    .iter()
                    .map(|arm| crate::ast::StmtMatchArm {
                        pattern: arm.pattern.clone(),
                        body: self.block(&arm.body),
                        span: arm.span,
                    })
                    .collect(),
                span: *span,
            },
            Stmt::Command { name, args, span } if self.calls_local(name) => {
                self.call(name, args.clone(), args.len(), None, *span)
            }
            Stmt::Call {
                action,
                args,
                authored,
                binding,
                span,
                ..
            } if action.starts_with(MARK) => self.call(
                &action[MARK.len()..],
                args.clone(),
                *authored,
                *binding,
                *span,
            ),
            Stmt::Call {
                action,
                args,
                body,
                authored,
                curried,
                binding,
                span,
            } if !self.local => {
                let body = self.expand(action, body);
                Stmt::Call {
                    action: action.clone(),
                    args: args.clone(),
                    body,
                    authored: *authored,
                    curried: *curried,
                    binding: *binding,
                    span: *span,
                }
            }
            other => other.clone(),
        }
    }

    /// The call of `target` with `args` (`authored` of them the call's own,
    /// the rest held where the action was passed): the callee's parameters
    /// as `let`s of the arguments, then its statements, every name it binds
    /// renamed apart and its own calls expanded in turn. A call that cannot
    /// be expanded keeps no body: its refusal is made here, or by the type
    /// pass from its counts.
    fn call(
        &mut self,
        target: &str,
        args: Vec<Expr>,
        authored: usize,
        binding: Option<Span>,
        span: Span,
    ) -> Stmt {
        let callee = self.actions.get(target).copied();
        let captures = callee.map_or(0, |c| {
            c.action
                .params
                .iter()
                .take_while(|p| p.name.starts_with(CAPTURE))
                .count()
        });
        let curried = (args.len() - authored).saturating_sub(captures);
        for arg in args.iter().skip(captures).take(curried) {
            if let Expr::Ident(name, _) = arg {
                self.curried_args.insert(name.clone());
            }
        }
        let body = self.body(callee, target, &args, span);
        Stmt::Call {
            action: target.to_string(),
            args,
            body,
            authored,
            curried,
            binding,
            span,
        }
    }

    fn recursive_write(&self, start: usize) -> Option<Span> {
        if self.writes.is_empty() {
            return None;
        }
        let mut pending: Vec<_> = self.path[start..].iter().map(String::as_str).collect();
        let mut seen = BTreeSet::new();
        while let Some(name) = pending.pop() {
            if !seen.insert(name) {
                continue;
            }
            let Some(Callee { action, .. }) = self.actions.get(name) else {
                continue;
            };
            let mut blocks = vec![action.body.as_slice()];
            while let Some(block) = blocks.pop() {
                for stmt in block {
                    match stmt {
                        Stmt::Command { name, span, .. } => {
                            if self.writes.contains(span) {
                                return Some(*span);
                            }
                            if self.calls_local(name) {
                                pending.push(name);
                            }
                        }
                        Stmt::Call { action, body, .. } => {
                            pending.push(action.strip_prefix(MARK).unwrap_or(action));
                            blocks.push(body);
                        }
                        Stmt::If {
                            then, otherwise, ..
                        } => {
                            blocks.extend([otherwise.as_slice(), then.as_slice()]);
                        }
                        Stmt::Match { some, none, .. } => {
                            blocks.extend([none.as_slice(), some.1.as_slice()]);
                        }
                        Stmt::MatchArms { arms, .. } => {
                            blocks.extend(arms.iter().map(|arm| arm.body.as_slice()));
                        }
                        _ => {}
                    }
                }
            }
        }
        None
    }

    fn body(
        &mut self,
        callee: Option<Callee<'_>>,
        target: &str,
        args: &[Expr],
        span: Span,
    ) -> Vec<Stmt> {
        let Some(Callee {
            action: callee,
            start,
        }) = callee
        else {
            self.refuse(
                "syntax-call-target",
                format!("`{target}` is not an action"),
                span,
            );
            return Vec::new();
        };
        if self.over {
            return Vec::new();
        }
        if let Some(start) = start {
            if let Some(write) = self.recursive_write(start) {
                self.refuse(
                    "syntax-collection-write-cycle",
                    "a recursive call reaches this write; move the write to a bounded action"
                        .into(),
                    write,
                );
                return Vec::new();
            }
            let mut way: Vec<&str> = self.path.iter().map(|p| shown(p)).collect();
            way.push(shown(target));
            let message = format!(
                "calling `{}` comes back to an action already on the way: {}; an action never calls itself, directly or through others",
                shown(target),
                way.join(" → ")
            );
            self.refuse("syntax-call-cycle", message, span);
            return Vec::new();
        }
        // An arity the type pass refuses (`type-call-arity`), from the counts.
        if args.len() != callee.params.len() {
            return Vec::new();
        }
        self.size += callee.params.len() + size(&callee.body);
        if self.size > LIMIT {
            self.over = true;
            let message = format!(
                "`{}` grows past {LIMIT} statements as its calls expand, at this call of `{}`: an action and every action it calls are one body; call fewer, or move the shared work into one action",
                shown(&self.path[0]),
                shown(target)
            );
            self.refuse("syntax-call-size", message, span);
            return Vec::new();
        }
        self.fresh += 1;
        if callee.params.is_empty() && name_counts(&callee.body).0 == 0 {
            return self.expand(target, &callee.body);
        }
        let k = self.fresh;
        let tag = self.tags.0;
        let renamed = |p: &str| format!("{p}@{tag}{k}");
        let map: BTreeMap<String, Expr> = callee
            .params
            .iter()
            .map(|p| (p.name.clone(), Expr::Ident(renamed(&p.name), p.span)))
            .collect();
        let own = subst_stmts(
            &callee.body,
            &mut Subst::values(&map, self.records),
            &BTreeMap::new(),
        );
        let own = apart(&own, self.tags.1, self.records, &mut self.fresh);
        let inner = self.expand(target, &own);
        let mut body: Vec<Stmt> = callee
            .params
            .iter()
            .zip(args)
            .map(|(p, arg)| Stmt::Let {
                name: renamed(&p.name),
                // A `none` or `[]` is typed by the parameter's declaration,
                // as a use's argument is by its prop's, so the callee's
                // reads of it are not reads of `?`.
                expr: match &p.ty {
                    Some(ty) if super::untyped_leaf(arg) => {
                        Expr::Typed(Box::new(arg.clone()), ty.clone(), arg.span())
                    }
                    _ => arg.clone(),
                },
                span,
            })
            .collect();
        body.extend(inner);
        body
    }
}

/// A name as its author wrote it, without its component or view suffix.
pub fn shown(name: &str) -> &str {
    name.split('#').next().unwrap_or(name)
}
