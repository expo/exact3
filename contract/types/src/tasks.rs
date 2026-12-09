//! A task's schedule and, for a gated task (LLP 1092 D7, D9), its gate and
//! key: `when` takes a bool, and a key is a string, number or bool, as a
//! `for` key is.

use super::{infer, Scope, Shapes, Sink, Ty, TypeError};
use contract_syntax::{Component, Expanded, Expr};
use std::collections::BTreeSet;

pub(crate) mod sequences;

/// `type-child-resource`'s message for `child`, which declares a task, under the root `root`.
/// A child's task is most often a timer the child starts and stops or "when this sheet or route
/// opens" (its icon picker): the root's gated task does each, so the message shows both.
pub(crate) fn child_owns(root: &str, child: &Component) -> String {
    let name = &child.name;
    format!(
        "only the root, the root file's first component (`{root}`), may declare a `task`: a timer is the app's; `{name}` is a child, which may own state, derives, actions, resources and mutations. Move the task into `{root}` with the state that gates it, and pass `{name}` that state and the actions that set it as props. A press-and-hold: in `{root}`, `state holding = false`, `task charging when holding` with `every(16, step)` under it, and `action hold(on: bool)` that sets `holding = on`; then `{name}(charge=charge, down=hold(true), up=hold(false))`, whose `props` declare `down: action` and `up: action` and whose view binds `pointerdown=down pointerup=up` (docs/recipes/timer-in-a-component.md). To act when a sheet or route opens, gate the task on what shows `{name}` and key it on what opens it again: `task reveal when top(nav).name == \"icons\" key=top(nav).id` with `change(reveal)` under it. Or, if `{name}` is the app, move it above `{root}`"
    )
}

/// A child's state initializer that reads, through a prop, a resource or a
/// mutation of a component around it whose instance starts with it: the two
/// uses have no `if`, `match` or `for` between them, so their states start
/// together, before that instance's requests are asked (LLP 1035.005.004
/// D2). A use in a region of its own is another instance, which starts once
/// the region shows it, and may read them.
pub(crate) fn starts_from_request(ex: &Expanded) -> Vec<TypeError> {
    let root = &ex.root;
    let name = |n: u32| ex.instances[n as usize].component.as_str();
    let read = |n: &str| {
        (root.derives.iter().find(|d| d.name == n).map(|d| &d.expr))
            .or_else(|| ex.thunks.iter().find(|t| t.name == n).map(|t| &t.expr))
    };
    let shown = |n: &str| n.split('#').next().unwrap_or_default().to_string();
    (root.states.iter())
        .zip(ex.owners.iter().zip(&ex.state_instances))
        .filter_map(|(state, (owner, &at))| {
            let (request, (_, of)) = ex.requests.iter().find(|(request, (o, of))| {
                o == owner
                    && *of != at
                    && reads_through(&state.expr, request, &read, &mut BTreeSet::new())
            })?;
            let (kind, seen, told) = match root.mutations.iter().any(|m| &m.name == request) {
                true => ("mutation", "`none`", ""),
                false => (
                    "resource",
                    "its placeholder",
                    ", set the state from an action that runs once the answer is there",
                ),
            };
            let span = ex.instances[at as usize].span.unwrap_or(state.span);
            Some(TypeError {
                id: "type-state-reads-request",
                message: format!(
                    "`state {}` in `{}` starts from a prop that reads the {kind} `{}` of `{}`: with no `if`, `match` or `for` between the two, they start together, and a state's initializer runs once, before its instance's requests are asked, so it would see only {seen}. Read the prop in a `derive` or in the view{told}, or use `{}` inside an `if` that waits for the answer",
                    shown(&state.name),
                    name(at),
                    shown(request),
                    name(*of),
                    name(at)
                ),
                span,
            })
        })
        .collect()
}

/// Whether `e` reads `name`, itself or through the derives and instance
/// expressions `read` gives, each looked into once (`seen`). A worklist, not
/// recursion: an alias chain is as long as the app makes it.
fn reads_through<'a>(
    e: &'a Expr,
    name: &str,
    read: &impl Fn(&str) -> Option<&'a Expr>,
    seen: &mut BTreeSet<&'a str>,
) -> bool {
    let mut work = vec![e];
    while let Some(e) = work.pop() {
        match e {
            Expr::Ident(n, _) if n == name => return true,
            Expr::Ident(n, _) => {
                if seen.insert(n) {
                    work.extend(read(n));
                }
            }
            _ => work.extend(e.operands()),
        }
    }
    false
}

/// Check every task of `c` in the component's scope.
pub(crate) fn check_tasks(c: &Component, scope: &Scope, shapes: &Shapes, sink: &mut Sink) {
    for t in &c.tasks {
        match infer(&t.timer.0, scope, shapes) {
            Ok(t) if t.is_numeric() => {}
            Ok(_) => sink.push(TypeError {
                id: "type-timer",
                message: "a task needs a number of milliseconds".into(),
                span: t.timer.2,
            }),
            Err(e) => sink.push(e),
        }
        check_gate(t.gate.as_ref(), t.key.as_ref(), "task", scope, shapes, sink);
    }
}

/// A gate takes a bool, and a key is a string, number or bool, as a `for`
/// key is: a task's, and a sequence's (LLP 1125 D2).
pub(crate) fn check_gate(
    gate: Option<&Expr>,
    key: Option<&Expr>,
    what: &str,
    scope: &Scope,
    shapes: &Shapes,
    sink: &mut Sink,
) {
    if let Some(gate) = gate {
        match infer(gate, scope, shapes) {
            Ok(Ty::Bool | Ty::Unknown) => {}
            Ok(ty) => sink.push(TypeError {
                id: "type-task-gate",
                message: gate_message(gate, &ty),
                span: gate.span(),
            }),
            Err(e) => sink.push(e),
        }
    }
    if let Some(key) = key {
        match infer(key, scope, shapes) {
            Ok(
                Ty::String
                | Ty::Enum(_)
                | Ty::Id(..)
                | Ty::Number
                | Ty::Int
                | Ty::Bool
                | Ty::Unknown,
            ) => {}
            Ok(ty) => sink.push(TypeError {
                id: "type-task-key",
                message: format!(
                    "a {what}'s `key=` is a string, number or bool, as a `for` key is; this one is {ty}"
                ),
                span: key.span(),
            }),
            Err(e) => sink.push(e),
        }
    }
}

/// "`when` takes a bool; `toast` is a string; write `toast != ""`".
fn gate_message(gate: &Expr, ty: &Ty) -> String {
    let (what, fix) = match gate {
        Expr::Ident(name, _) => (
            format!("`{name}` is a {ty}"),
            match ty {
                Ty::String | Ty::Enum(_) => format!("; write `{name} != \"\"`"),
                Ty::Number => format!("; write `{name} != 0`"),
                Ty::List(_) | Ty::BoundedList(_, _) => format!("; write `{name}.length > 0`"),
                _ => String::new(),
            },
        ),
        _ => (format!("this condition is a {ty}"), String::new()),
    };
    format!("`when` takes a bool; {what}{fix}")
}
