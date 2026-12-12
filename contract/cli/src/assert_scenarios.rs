//! Build-time pure component state-transition `assert` evaluator (`LLP 1223.002` D2).
//!
//! Executes `assert Component(prop=expr, ...) { do act(...); expect ... }` through
//! canonical wrapper-root synthesis → `contract_types` → `contract_analyze` →
//! `contract_lower` → `exact_core_eval`, checking `Action.requires`
//! preconditions before each `do` turn, finiteness and `where` refinements after
//! each turn, and `expect` assertions via canonical `exact_core_eval::equal`.
//! Emits `0 B` into the shipped `Plan` (`P9`).

use crate::vnext::{assert_err, format_value};
use crate::CompileError;
use contract_syntax::ast::vnext::{
    AssertScenarioDecl, AssertStep, RefinementKind, RefinementTarget,
};
use contract_syntax::{
    Action, Binding, Component, Expr, File, Node, Param, Span, Stmt, TemplatePart, TypeExpr,
};
use contract_types::{Checked, Ty};
use exact_core_eval::{lower, run, Scope, Step, Trap};
use exact_plan::{Plan, SlotsId, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

/// Hard turn cap per build-time state-transition assertion scenario (`LLP 1223.002` D2).
const MAX_ASSERT_TURNS: usize = 64;

const NAV_VERBS: &[&str] = &[
    "go", "back", "select", "replace", "push", "pop", "reset", "open",
];

/// Pure hostless state-transition executor over `exact_core_eval` for compile-time
/// `assert` scenarios (zero `exact-runner` or `exact-kernel` dependency).
struct PureScenario {
    plan: Plan,
    slots: Vec<Value>,
    derives: Vec<Option<Rc<[Step]>>>,
    cached_derives: Vec<Option<Value>>,
}

struct PureScope<'a> {
    read_slots: &'a [Value],
    write_slots: Option<&'a mut [Value]>,
    derives: &'a [Option<Rc<[Step]>>],
    cached_derives: &'a mut [Option<Value>],
    params: &'a [Value],
    allowed_writes: Option<&'a [SlotsId]>,
}

impl Scope for PureScope<'_> {
    fn slot(&mut self, slot: SlotsId, pc: usize) -> Result<Value, Trap> {
        self.read_slots
            .get(slot.0 as usize)
            .cloned()
            .ok_or(Trap::Malformed { pc })
    }

    fn derive(&mut self, index: u32, pc: usize) -> Result<Value, Trap> {
        let i = index as usize;
        if let Some(Some(v)) = self.cached_derives.get(i) {
            return Ok(v.clone());
        }
        Err(Trap::Malformed { pc })
    }

    fn executable(&self, id: u32) -> Option<Rc<[Step]>> {
        self.derives.get(id as usize).and_then(|s| s.clone())
    }

    fn cut(&self, region: Option<u32>) -> Option<u16> {
        region.is_none().then_some(0)
    }

    fn param(&self, index: u16, pc: usize) -> Result<Value, Trap> {
        self.params
            .get(index as usize)
            .cloned()
            .ok_or(Trap::BadParam { pc, index })
    }

    fn store(&mut self, slot: SlotsId, val: Value, pc: usize) -> Result<(), Trap> {
        if let Some(allowed) = self.allowed_writes {
            if !allowed.contains(&slot) {
                return Err(Trap::WriteNotDeclared { pc, slot: slot.0 });
            }
        }
        let target = self
            .write_slots
            .as_deref_mut()
            .and_then(|slots| slots.get_mut(slot.0 as usize))
            .ok_or(Trap::Malformed { pc })?;
        *target = val;
        Ok(())
    }
}

impl PureScenario {
    fn boot(plan: Plan) -> Result<Self, String> {
        let derives: Vec<Option<Rc<[Step]>>> = plan
            .derives
            .iter()
            .map(|d| lower(plan.code(d.body)).ok().map(Rc::from))
            .collect();
        let mut slots = vec![Value::Unit; plan.slots.len()];
        let mut cached_derives = vec![None; plan.derives.len()];
        for (i, slot) in plan.slots.iter().enumerate() {
            if slot.init.len > 0 {
                let steps = lower(plan.code(slot.init))?;
                let mut scope = PureScope {
                    read_slots: &slots,
                    write_slots: None,
                    derives: &derives,
                    cached_derives: &mut cached_derives,
                    params: &[],
                    allowed_writes: None,
                };
                let val = run(&steps, &plan, &mut scope).map_err(|t| format!("{t:?}"))?;
                if !val.conforms(&plan, slot.ty) {
                    return Err(format!(
                        "slot `{}` initial value does not conform to its declared type",
                        plan.str(slot.name)
                    ));
                }
                slots[i] = val;
            }
        }
        let mut scenario = Self {
            plan,
            slots,
            derives,
            cached_derives,
        };
        scenario.recompute_derives()?;
        Ok(scenario)
    }

    fn recompute_derives(&mut self) -> Result<(), String> {
        self.cached_derives.fill(None);
        for i in 0..self.plan.derives.len() {
            let d = &self.plan.derives[i];
            if d.owner.is_some() {
                continue;
            }
            let Some(steps) = self.derives[i].clone() else {
                continue;
            };
            let mut scope = PureScope {
                read_slots: &self.slots,
                write_slots: None,
                derives: &self.derives,
                cached_derives: &mut self.cached_derives,
                params: &[],
                allowed_writes: None,
            };
            let val = run(&steps, &self.plan, &mut scope).map_err(|t| format!("{t:?}"))?;
            if !val.conforms(&self.plan, d.ty) {
                return Err(format!(
                    "derive `{}` value does not conform to its declared type",
                    self.plan.str(d.name)
                ));
            }
            self.cached_derives[i] = Some(val);
        }
        Ok(())
    }

    fn slot(&self, name: &str) -> Option<&Value> {
        let idx = self
            .plan
            .slots
            .iter()
            .position(|s| s.owner.is_none() && self.plan.str(s.name) == name)?;
        self.slots.get(idx)
    }

    fn derive(&self, name: &str) -> Option<&Value> {
        let idx = self
            .plan
            .derives
            .iter()
            .position(|d| d.owner.is_none() && self.plan.str(d.name) == name)?;
        self.cached_derives.get(idx).and_then(|v| v.as_ref())
    }

    fn act(&mut self, name: &str, params: Vec<Value>) -> Result<(), String> {
        let action_idx = self
            .plan
            .actions
            .iter()
            .position(|a| self.plan.str(a.name) == name)
            .ok_or_else(|| format!("unknown action `{name}`"))?;
        let action = &self.plan.actions[action_idx];
        let expected = action.params.len as usize;
        if params.len() != expected {
            return Err(format!(
                "action `{name}` expects {expected} arguments, got {}",
                params.len()
            ));
        }
        for (p_id, val) in action.params.iter().zip(params.iter()) {
            let ty = self.plan.param(p_id).ty;
            if !val.conforms(&self.plan, ty) {
                return Err(format!(
                    "argument to action `{name}` does not conform to its declared type"
                ));
            }
        }
        let allowed_writes: Vec<SlotsId> = action
            .writes
            .iter()
            .map(|w| self.plan.write(w).slot)
            .collect();
        let steps = lower(self.plan.code(action.body))?;
        let saved = self.slots.clone();
        let mut next_slots = self.slots.clone();
        let res = {
            let mut scope = PureScope {
                read_slots: &self.slots,
                write_slots: Some(&mut next_slots),
                derives: &self.derives,
                cached_derives: &mut self.cached_derives,
                params: &params,
                allowed_writes: Some(&allowed_writes),
            };
            run(&steps, &self.plan, &mut scope)
        };
        if let Err(trap) = res {
            self.slots = saved;
            return Err(format!("{trap:?}"));
        }
        for &sid in &allowed_writes {
            let slot = &self.plan.slots[sid.0 as usize];
            if !next_slots[sid.0 as usize].conforms(&self.plan, slot.ty) {
                self.slots = saved;
                return Err(format!(
                    "slot `{}` write does not conform to its declared type",
                    self.plan.str(slot.name)
                ));
            }
        }
        self.slots = next_slots;
        if let Err(e) = self.recompute_derives() {
            self.slots = saved;
            let _ = self.recompute_derives();
            return Err(e);
        }
        Ok(())
    }
}

/// Evaluate every top-level `assert Component(...) { do ...; expect ... }` scenario
/// in `checked.file`. Fast-paths with zero allocations when none are declared (`P9`).
pub(crate) fn eval_scenarios(checked: &Checked<'_>) -> Result<(), Vec<CompileError>> {
    let scenarios = checked.file.assert_scenarios();
    if scenarios.is_empty() {
        return Ok(());
    }
    let mut errors = Vec::new();
    for sc in scenarios {
        if let Err(e) = eval_one(checked, sc) {
            errors.push(e);
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

fn eval_one(checked: &Checked<'_>, sc: &AssertScenarioDecl) -> Result<(), CompileError> {
    let file = checked.file;
    let Some(target_idx) = file.components.iter().position(|c| c.name == sc.component) else {
        return Err(assert_err(
            "assert-component-impure",
            format!("unknown component `{}` in `assert` scenario", sc.component),
            sc.span,
        ));
    };
    let target = &file.components[target_idx];

    // 1. Strict purity gate (no network/task/inject/routes or effectful `do` actions).
    check_component_purity(file, target, sc.span, &mut BTreeSet::new())?;
    check_do_actions_purity(checked, target_idx, target, sc)?;

    // 2. Synthesize canonical 1-use throwaway wrapper root and compile via canonical pipeline.
    let (wrapper, req_counts) = build_wrapper_file(checked, target_idx, sc);
    let wchecked = contract_types::check_all(&wrapper, false, contract_lower::tags::style, None)
        .map_err(|errs| {
            let msg = errs
                .into_iter()
                .map(|e| e.message)
                .collect::<Vec<_>>()
                .join("; ");
            assert_err(
                "assert-eval",
                format!(
                    "failed to typecheck `assert {}` scenario wrapper: {msg}",
                    sc.component
                ),
                sc.span,
            )
        })?;
    let wanalysis = contract_analyze::check_all(&wchecked).map_err(|errs| {
        let msg = errs
            .into_iter()
            .map(|e| e.message)
            .collect::<Vec<_>>()
            .join("; ");
        assert_err(
            "assert-eval",
            format!(
                "failed to analyze `assert {}` scenario wrapper: {msg}",
                sc.component
            ),
            sc.span,
        )
    })?;
    let (plan, _) = contract_lower::lower_all(
        &wchecked,
        &wanalysis,
        None,
        contract_lower::CaptureSites::None,
        contract_lower::Profile::Web,
        None,
    )
    .map_err(|errs| {
        let msg = errs
            .into_iter()
            .map(|e| e.message)
            .collect::<Vec<_>>()
            .join("; ");
        assert_err(
            "assert-eval",
            format!(
                "failed to lower `assert {}` scenario wrapper: {msg}",
                sc.component
            ),
            sc.span,
        )
    })?;

    // 3. Boot pure `exact_core_eval` scenario executor and collect lifted target state slot names.
    let mut runner = PureScenario::boot(plan.clone()).map_err(|e| {
        assert_err(
            "assert-eval",
            format!("failed to boot `assert {}` scenario: {e}", sc.component),
            sc.span,
        )
    })?;

    let slot_pairs: Vec<(String, String)> = target
        .states
        .iter()
        .map(|st| (st.name.clone(), st.name.clone()))
        .collect();

    // Check initial slot finiteness & `where` refinements after boot.
    let initial_slots = snapshot_slots(&runner, &slot_pairs);
    check_state_invariants(file, &sc.component, &initial_slots, 0, "boot", sc.span)?;

    // 4. Step through `do` and `expect` statements up to `MAX_ASSERT_TURNS`.
    let mut turns = 0usize;
    let mut last_action = "initial state".to_string();
    let mut last_diff = "(initial state)".to_string();

    for (step_idx, step) in sc.steps.iter().enumerate() {
        match step {
            AssertStep::Do { action, args, span } => {
                turns += 1;
                if turns > MAX_ASSERT_TURNS {
                    return Err(assert_err(
                        "assert-budget",
                        format!(
                            "`assert {}` exceeded {MAX_ASSERT_TURNS} action turns",
                            sc.component
                        ),
                        *span,
                    ));
                }

                // 4a. Check `Action.requires` preconditions BEFORE executing `do` step.
                let n_reqs = req_counts.get(&step_idx).copied().unwrap_or(0);
                for req_idx in 0..n_reqs {
                    let dname = format!("__assert_req_{step_idx}_{req_idx}");
                    let val =
                        find_lifted_derive(&plan, &dname).and_then(|lifted| runner.derive(&lifted));
                    if val != Some(&Value::Bool(true)) {
                        let snap = format_snapshot(&snapshot_slots(&runner, &slot_pairs));
                        return Err(assert_err(
                            "assert-state-failed",
                            format!(
                                "turn {turns} (`do {action}`): `requires` precondition failed before step (state: {snap})"
                            ),
                            *span,
                        ));
                    }
                }

                // 4b. Read canonically evaluated `do` arguments and verify numeric finiteness.
                let mut arg_vals = Vec::with_capacity(args.len());
                for arg_idx in 0..args.len() {
                    let dname = format!("__assert_arg_{step_idx}_{arg_idx}");
                    let val = runner.derive(&dname).cloned().ok_or_else(|| {
                        assert_err(
                            "assert-eval",
                            format!("failed to evaluate argument {arg_idx} of `do {action}`"),
                            *span,
                        )
                    })?;
                    if !value_is_finite(&val) {
                        return Err(assert_err(
                            "assert-state-failed",
                            format!(
                                "turn {turns} (`do {action}`): non-finite numeric argument `{}`",
                                format_value(&val)
                            ),
                            *span,
                        ));
                    }
                    arg_vals.push(val);
                }

                let before = snapshot_slots(&runner, &slot_pairs);
                let lifted_action = find_lifted_action(&plan, action).ok_or_else(|| {
                    assert_err(
                        "assert-eval",
                        format!("lifted action `{action}` not found in scenario plan"),
                        *span,
                    )
                })?;

                runner.act(&lifted_action, arg_vals).map_err(|e| {
                    assert_err(
                        "assert-state-failed",
                        format!("turn {turns} (`do {action}`): action trapped: {e:?}"),
                        *span,
                    )
                })?;

                let after = snapshot_slots(&runner, &slot_pairs);
                check_state_invariants(file, &sc.component, &after, turns, action, *span)?;
                last_diff = format_slot_diff(&before, &after);
                last_action = format!("do {action}");
            }
            AssertStep::Expect { rhs, span, .. } => {
                let lhs_name = format!("__assert_expect_{step_idx}_lhs");
                let lhs_val = find_lifted_derive(&plan, &lhs_name)
                    .and_then(|lifted| runner.derive(&lifted))
                    .cloned()
                    .ok_or_else(|| {
                        assert_err(
                            "assert-eval",
                            format!("failed to evaluate `expect` at turn {turns}"),
                            *span,
                        )
                    })?;
                if rhs.is_some() {
                    let rhs_name = format!("__assert_expect_{step_idx}_rhs");
                    let rhs_val = find_lifted_derive(&plan, &rhs_name)
                        .and_then(|lifted| runner.derive(&lifted))
                        .cloned()
                        .ok_or_else(|| {
                            assert_err(
                                "assert-eval",
                                format!("failed to evaluate `expect` rhs at turn {turns}"),
                                *span,
                            )
                        })?;
                    match exact_core_eval::equal(&lhs_val, &rhs_val) {
                        Some(true) => {}
                        Some(false) => {
                            let both_nan = matches!(
                                (&lhs_val, &rhs_val),
                                (Value::Number(a), Value::Number(b)) if a.is_nan() && b.is_nan()
                            );
                            let note = if both_nan {
                                "; note: under IEEE-754, NaN === NaN is always false"
                            } else {
                                ""
                            };
                            return Err(assert_err(
                                "assert-state-failed",
                                format!(
                                    "turn {turns} ({last_action}): expected `{}`, got `{}`{note}; slots: {last_diff}",
                                    format_value(&rhs_val),
                                    format_value(&lhs_val),
                                ),
                                *span,
                            ));
                        }
                        None => {
                            return Err(assert_err(
                                "assert-state-failed",
                                format!(
                                    "turn {turns} ({last_action}): incomparable values `{}` and `{}`; slots: {last_diff}",
                                    format_value(&lhs_val),
                                    format_value(&rhs_val),
                                ),
                                *span,
                            ));
                        }
                    }
                } else if lhs_val != Value::Bool(true) {
                    return Err(assert_err(
                        "assert-state-failed",
                        format!(
                            "turn {turns} ({last_action}): `expect` evaluated to `{}` (expected `true`); slots: {last_diff}",
                            format_value(&lhs_val),
                        ),
                        *span,
                    ));
                }
            }
        }
    }

    Ok(())
}

fn check_component_purity<'a>(
    file: &'a File,
    comp: &'a Component,
    span: Span,
    visited: &mut BTreeSet<&'a str>,
) -> Result<(), CompileError> {
    if !visited.insert(comp.name.as_str()) {
        return Ok(());
    }
    let impure_reason = if !comp.resources.is_empty() {
        Some(format!("resource `{}`", comp.resources[0].name))
    } else if !comp.mutations.is_empty() {
        Some(format!("mutation `{}`", comp.mutations[0].name))
    } else if !comp.injects.is_empty() {
        Some(format!("inject `{}`", comp.injects[0].name))
    } else if !comp.tasks.is_empty() {
        Some(format!("task `{}`", comp.tasks[0].name))
    } else if !comp.sequences.is_empty() {
        Some("sequence".to_string())
    } else {
        None
    };
    if let Some(reason) = impure_reason {
        return Err(assert_err(
            "assert-component-impure",
            format!(
                "component `{}` declares {reason} and is not pure for compile-time `assert`: test stateful/networked flows in `app.test.contract` instead (`P16`)",
                comp.name
            ),
            span,
        ));
    }

    // Refuse route slot / outlet / navigation verb usage inside pure component assertions.
    if let Some(routes) = &file.routes {
        let rslot = routes.slot.as_str();
        let reads_routes = comp.derives.iter().any(|d| expr_uses_route(&d.expr, rslot))
            || comp.states.iter().any(|s| expr_uses_route(&s.expr, rslot))
            || comp.actions.iter().any(|a| stmts_use_route(&a.body, rslot))
            || Node::walk(&comp.view).any(|n| match n {
                Node::Element { tag, .. } if tag == "outlet" => true,
                Node::Element {
                    positional, attrs, ..
                } => positional
                    .iter()
                    .chain(attrs.iter().map(|a| &a.value))
                    .any(|e| expr_uses_route(e, rslot)),
                Node::Use { args, .. } => args.iter().any(|a| expr_uses_route(&a.value, rslot)),
                Node::WithStyle { attrs, .. } => {
                    attrs.iter().any(|a| expr_uses_route(&a.value, rslot))
                }
                Node::When { cond, .. } => expr_uses_route(cond, rslot),
                Node::Each { list, key, .. } => {
                    expr_uses_route(list, rslot) || expr_uses_route(key, rslot)
                }
                Node::Match { subject, .. } | Node::MatchArms { subject, .. } => {
                    expr_uses_route(subject, rslot)
                }
                Node::Let { value, .. } => expr_uses_route(value, rslot),
                Node::Section { attrs, when, .. } => {
                    attrs.iter().any(|a| expr_uses_route(&a.value, rslot))
                        || when.as_ref().is_some_and(|w| expr_uses_route(w, rslot))
                }
                Node::Children { .. } | Node::Empty(_) | Node::Hole(_) | Node::Slot { .. } => false,
            });
        if reads_routes {
            return Err(assert_err(
                "assert-component-impure",
                format!(
                    "component `{}` reads `routes` (`{rslot}`) and is not pure for compile-time `assert`: test routed flows in `app.test.contract` instead (`P16`)",
                    comp.name
                ),
                span,
            ));
        }
    }

    // Recursively check instantiated child components.
    for node in Node::walk(&comp.view) {
        if let Node::Use { name, .. } = node {
            if let Some(child) = file.components.iter().find(|c| c.name == *name) {
                check_component_purity(file, child, span, visited)?;
            }
        }
    }
    Ok(())
}

fn check_do_actions_purity(
    checked: &Checked<'_>,
    target_idx: usize,
    target: &Component,
    sc: &AssertScenarioDecl,
) -> Result<(), CompileError> {
    let ct = &checked.types.components[target_idx];
    let action_props: BTreeSet<&str> = target
        .props
        .iter()
        .enumerate()
        .filter(|(i, _)| matches!(ct.props.get(*i), Some(Ty::Action(_))))
        .map(|(_, p)| p.name.as_str())
        .collect();

    for step in &sc.steps {
        if let AssertStep::Do { action, span, .. } = step {
            let mut visited = BTreeSet::new();
            check_action_body_purity(target, action, &action_props, *span, &mut visited)?;
        }
    }
    Ok(())
}

fn check_action_body_purity<'a>(
    target: &'a Component,
    action_name: &'a str,
    action_props: &BTreeSet<&str>,
    span: Span,
    visited: &mut BTreeSet<&'a str>,
) -> Result<(), CompileError> {
    if !visited.insert(action_name) {
        return Ok(());
    }
    let Some(act) = target.actions.iter().find(|a| a.name == action_name) else {
        return Ok(());
    };
    check_stmts_purity(target, &act.body, action_name, action_props, span, visited)
}

fn check_stmts_purity<'a>(
    target: &'a Component,
    stmts: &'a [Stmt],
    action_name: &'a str,
    action_props: &BTreeSet<&str>,
    span: Span,
    visited: &mut BTreeSet<&'a str>,
) -> Result<(), CompileError> {
    for stmt in stmts {
        match stmt {
            Stmt::Send { source, .. } => {
                return Err(assert_err(
                    "assert-action-effectful",
                    format!(
                        "action `{}.{action_name}` sends mutation `{source}` and cannot run in pure `assert`: test in `app.test.contract`",
                        target.name
                    ),
                    span,
                ));
            }
            Stmt::Refresh { target: res, .. }
            | Stmt::More { target: res, .. }
            | Stmt::Retry { target: res, .. } => {
                return Err(assert_err(
                    "assert-action-effectful",
                    format!(
                        "action `{}.{action_name}` requests `{res}` and cannot run in pure `assert`",
                        target.name
                    ),
                    span,
                ));
            }
            Stmt::Command { name, args, .. } => {
                for a in args {
                    check_expr_purity(target, a, action_name, span)?;
                }
                if let Some(callee) = target.actions.iter().find(|a| a.name == *name) {
                    check_action_body_purity(
                        target,
                        callee.name.as_str(),
                        action_props,
                        span,
                        visited,
                    )?;
                } else if action_props.contains(name.as_str()) {
                    return Err(assert_err(
                        "assert-action-effectful",
                        format!(
                            "action `{}.{action_name}` invokes callback prop `{name}` which is stubbed in pure `assert`",
                            target.name
                        ),
                        span,
                    ));
                } else {
                    return Err(assert_err(
                        "assert-action-effectful",
                        format!(
                            "action `{}.{action_name}` invokes host command `{name}` and cannot run in pure `assert`",
                            target.name
                        ),
                        span,
                    ));
                }
            }
            Stmt::Assign { expr, .. } | Stmt::Let { expr, .. } => {
                check_expr_purity(target, expr, action_name, span)?;
            }
            Stmt::If {
                cond,
                then,
                otherwise,
                ..
            } => {
                check_expr_purity(target, cond, action_name, span)?;
                check_stmts_purity(target, then, action_name, action_props, span, visited)?;
                check_stmts_purity(target, otherwise, action_name, action_props, span, visited)?;
            }
            Stmt::Match {
                subject,
                some,
                none,
                ..
            } => {
                check_expr_purity(target, subject, action_name, span)?;
                check_stmts_purity(target, &some.1, action_name, action_props, span, visited)?;
                check_stmts_purity(target, none, action_name, action_props, span, visited)?;
            }
            Stmt::MatchArms { subject, arms, .. } => {
                check_expr_purity(target, subject, action_name, span)?;
                for arm in arms {
                    check_stmts_purity(
                        target,
                        &arm.body,
                        action_name,
                        action_props,
                        span,
                        visited,
                    )?;
                }
            }
            Stmt::Call { body, args, .. } => {
                for a in args {
                    check_expr_purity(target, a, action_name, span)?;
                }
                check_stmts_purity(target, body, action_name, action_props, span, visited)?;
            }
        }
    }
    Ok(())
}

fn check_expr_purity(
    target: &Component,
    expr: &Expr,
    action_name: &str,
    span: Span,
) -> Result<(), CompileError> {
    for sub in expr.walk() {
        match sub {
            Expr::Ident(n, _) if n == "now" => {
                return Err(assert_err(
                    "assert-action-effectful",
                    format!(
                        "action `{}.{action_name}` reads wall-clock `now` and cannot run in pure `assert`",
                        target.name
                    ),
                    span,
                ));
            }
            Expr::Call(n, _, _)
                if matches!(
                    n.as_str(),
                    "now" | "performanceNow" | "exactTime" | "frame" | "measure"
                ) || NAV_VERBS.contains(&n.as_str()) =>
            {
                return Err(assert_err(
                    "assert-action-effectful",
                    format!(
                        "action `{}.{action_name}` calls effectful `{n}(...)` and cannot run in pure `assert`",
                        target.name
                    ),
                    span,
                ));
            }
            _ => {}
        }
    }
    Ok(())
}

fn expr_uses_route(expr: &Expr, rslot: &str) -> bool {
    expr.walk().any(|sub| match sub {
        Expr::Ident(n, _) => n == rslot,
        Expr::Call(n, _, _) => NAV_VERBS.contains(&n.as_str()),
        _ => false,
    })
}

fn stmts_use_route(stmts: &[Stmt], rslot: &str) -> bool {
    stmts.iter().any(|s| match s {
        Stmt::Assign { target, expr, .. } => target == rslot || expr_uses_route(expr, rslot),
        Stmt::Let { expr, .. } => expr_uses_route(expr, rslot),
        Stmt::Command { args, .. } | Stmt::Send { args, .. } | Stmt::Call { args, .. } => {
            args.iter().any(|a| expr_uses_route(a, rslot))
        }
        Stmt::If {
            cond,
            then,
            otherwise,
            ..
        } => {
            expr_uses_route(cond, rslot)
                || stmts_use_route(then, rslot)
                || stmts_use_route(otherwise, rslot)
        }
        Stmt::Match {
            subject,
            some,
            none,
            ..
        } => {
            expr_uses_route(subject, rslot)
                || stmts_use_route(&some.1, rslot)
                || stmts_use_route(none, rslot)
        }
        Stmt::MatchArms { subject, arms, .. } => {
            expr_uses_route(subject, rslot) || arms.iter().any(|a| stmts_use_route(&a.body, rslot))
        }
        Stmt::Refresh { .. } | Stmt::More { .. } | Stmt::Retry { .. } => false,
    })
}

fn build_wrapper_file(
    checked: &Checked<'_>,
    target_idx: usize,
    sc: &AssertScenarioDecl,
) -> (File, BTreeMap<usize, usize>) {
    let mut wrapper = checked.file.clone();
    wrapper.routes = None;
    wrapper.sources.clear();
    if wrapper.names.vnext().is_some() {
        let vn = wrapper.names.vnext_mut();
        vn.asserts.clear();
        vn.assert_scenarios.clear();
        vn.previews.clear();
        vn.app = None;
        vn.chrome.clear();
        vn.api_aliases.clear();
        vn.source_shapes.clear();
        vn.holes.clear();
        vn.refinements.clear();
    }

    let mut req_counts = BTreeMap::new();
    let target_ref = &checked.file.components[target_idx];
    let target_ct = &checked.types.components[target_idx];

    // Clone the target component into the root harness component:
    // - Non-action props become read-only root `state` bindings initialized to the scenario args
    //   (so target `state` initializers, `derive`s, `action`s, `requires`, and `expect`s all read them).
    // - Omitted `action(...)` props become empty `noop` actions on the root harness.
    // - Target's own states, derives, actions, and synthetic `__assert_*` derives stay at root level
    //   so `contract_lower` emits every one into `Plan` and `Runner` evaluates them on every turn.
    let mut host = wrapper.components[target_idx].clone();
    host.name = format!("__AssertHost_{}", target_ref.name);
    let orig_props = std::mem::take(&mut host.props);
    host.slot = false;
    host.persist.clear();
    host.requires.clear();
    host.properties.clear();

    let passed_map: BTreeMap<&str, &Expr> = sc
        .args
        .iter()
        .map(|a| (a.name.as_str(), &a.value))
        .collect();

    let mut prop_states = Vec::new();
    for (pi, p) in orig_props.iter().enumerate() {
        if matches!(target_ct.props.get(pi), Some(Ty::Action(_))) {
            let params = match &p.ty {
                Some(TypeExpr::Action(Some(param_tys), _)) => param_tys
                    .iter()
                    .enumerate()
                    .map(|(i, ty)| Param {
                        name: format!("__p{i}"),
                        ty: Some(ty.clone()),
                        span: sc.span,
                    })
                    .collect(),
                _ => match target_ct.props.get(pi) {
                    Some(Ty::Action(Some(tys))) => tys
                        .iter()
                        .enumerate()
                        .map(|(i, ty)| Param {
                            name: format!("__p{i}"),
                            ty: Some(ty_to_type_expr(ty, sc.span)),
                            span: sc.span,
                        })
                        .collect(),
                    _ => Vec::new(),
                },
            };
            host.actions.push(Action {
                name: p.name.clone(),
                params,
                requires: Vec::new(),
                body: Vec::new(),
                span: sc.span,
            });
        } else {
            let expr = passed_map
                .get(p.name.as_str())
                .copied()
                .or_else(|| checked.file.prop_default(&target_ref.name, &p.name))
                .expect("checked scenario supplies all required props")
                .clone();
            let expr = match &p.ty {
                Some(ty) => Expr::Typed(Box::new(expr), ty.clone(), p.span),
                None => expr,
            };
            prop_states.push(Binding {
                name: p.name.clone(),
                expr,
                span: p.span,
            });
        }
    }
    // Prepend prop states before target's own states so state initializers can read props.
    prop_states.extend(host.states);
    host.states = prop_states;

    // Attach synthetic `do` arg derives, pre-step `Action.requires` derives, and `expect` derives.
    for (step_idx, step) in sc.steps.iter().enumerate() {
        match step {
            AssertStep::Do { action, args, .. } => {
                for (arg_idx, arg_expr) in args.iter().enumerate() {
                    host.derives.push(Binding {
                        name: format!("__assert_arg_{step_idx}_{arg_idx}"),
                        expr: arg_expr.clone(),
                        span: arg_expr.span(),
                    });
                }
                if let Some(act) = target_ref.actions.iter().find(|a| a.name == *action) {
                    if !act.requires.is_empty() {
                        req_counts.insert(step_idx, act.requires.len());
                        let subst: BTreeMap<&str, &Expr> = act
                            .params
                            .iter()
                            .zip(args.iter())
                            .map(|(p, a)| (p.name.as_str(), a))
                            .collect();
                        for (req_idx, req) in act.requires.iter().enumerate() {
                            host.derives.push(Binding {
                                name: format!("__assert_req_{step_idx}_{req_idx}"),
                                expr: subst_expr(&req.expr, &subst),
                                span: req.span,
                            });
                        }
                    }
                }
            }
            AssertStep::Expect { lhs, rhs, span } => {
                host.derives.push(Binding {
                    name: format!("__assert_expect_{step_idx}_lhs"),
                    expr: lhs.clone(),
                    span: *span,
                });
                if let Some(r) = rhs {
                    host.derives.push(Binding {
                        name: format!("__assert_expect_{step_idx}_rhs"),
                        expr: r.clone(),
                        span: *span,
                    });
                }
            }
        }
    }

    // Strip `Action.requires` on the executable copy (we check them explicitly pre-step)
    // and replace any `Node::Children` in `host.view` with `Node::Empty` wrapped in a `column`.
    for act in &mut host.actions {
        act.requires.clear();
    }
    strip_children_nodes(&mut host.view);
    host.view = vec![Node::Element {
        tag: "column".to_string(),
        positional: Vec::new(),
        attrs: Vec::new(),
        children: host.view,
        instance: 0,
        span: sc.span,
    }];

    wrapper.components.insert(0, host);
    (wrapper, req_counts)
}

fn strip_children_nodes(nodes: &mut [Node]) {
    for n in nodes.iter_mut() {
        match n {
            Node::Children { span } => *n = Node::Empty(*span),
            Node::Element { children, .. } | Node::Use { children, .. } => {
                strip_children_nodes(children);
            }
            Node::When {
                then, otherwise, ..
            } => {
                strip_children_nodes(then);
                strip_children_nodes(otherwise);
            }
            Node::Each { body, .. }
            | Node::Let { body, .. }
            | Node::WithStyle { body, .. }
            | Node::Section { body, .. } => strip_children_nodes(body),
            Node::Match { some, none, .. } => {
                strip_children_nodes(&mut some.1);
                strip_children_nodes(none);
            }
            Node::MatchArms { arms, .. } => {
                for arm in arms {
                    strip_children_nodes(&mut arm.body);
                }
            }
            Node::Empty(_) | Node::Slot { .. } | Node::Hole(_) => {}
        }
    }
}

fn ty_to_type_expr(ty: &Ty, span: Span) -> TypeExpr {
    match ty {
        Ty::Number => TypeExpr::Named("number".to_string(), span),
        Ty::String => TypeExpr::Named("string".to_string(), span),
        Ty::Bool => TypeExpr::Named("bool".to_string(), span),
        Ty::Record(n) | Ty::TaggedEnum(n) => TypeExpr::Named(n.clone(), span),
        Ty::Option(inner) => TypeExpr::Option(Box::new(ty_to_type_expr(inner, span)), span),
        Ty::List(inner) | Ty::BoundedList(inner, _) => {
            TypeExpr::List(Box::new(ty_to_type_expr(inner, span)), span)
        }
        Ty::Enum(vals) => TypeExpr::Enum(vals.clone(), span),
        Ty::Id(name, carrier) => TypeExpr::Id(name.clone(), *carrier, span),
        _ => TypeExpr::Named("string".to_string(), span),
    }
}

fn subst_expr(expr: &Expr, map: &BTreeMap<&str, &Expr>) -> Expr {
    if map.is_empty() {
        return expr.clone();
    }
    match expr {
        Expr::Ident(n, _) => map
            .get(n.as_str())
            .map_or_else(|| expr.clone(), |e| (*e).clone()),
        Expr::Typed(e, t, s) => Expr::Typed(Box::new(subst_expr(e, map)), t.clone(), *s),
        Expr::ParseId {
            expr: e,
            entity,
            carrier,
            span,
        } => Expr::ParseId {
            expr: Box::new(subst_expr(e, map)),
            entity: entity.clone(),
            carrier: *carrier,
            span: *span,
        },
        Expr::Some(e, s) => Expr::Some(Box::new(subst_expr(e, map)), *s),
        Expr::Unary(op, e, s) => Expr::Unary(*op, Box::new(subst_expr(e, map)), *s),
        Expr::Binary(op, a, b, s) => Expr::Binary(
            *op,
            Box::new(subst_expr(a, map)),
            Box::new(subst_expr(b, map)),
            *s,
        ),
        Expr::Ternary(c, t, e, s) => Expr::Ternary(
            Box::new(subst_expr(c, map)),
            Box::new(subst_expr(t, map)),
            Box::new(subst_expr(e, map)),
            *s,
        ),
        Expr::Member(obj, f, s) => Expr::Member(Box::new(subst_expr(obj, map)), f.clone(), *s),
        Expr::Call(n, args, s) => Expr::Call(
            n.clone(),
            args.iter().map(|a| subst_expr(a, map)).collect(),
            *s,
        ),
        Expr::RecordUpdate { base, fields, span } => Expr::RecordUpdate {
            base: Box::new(subst_expr(base, map)),
            fields: fields.iter().map(|a| subst_expr(a, map)).collect(),
            span: *span,
        },
        Expr::NamedArg(k, v, s) => Expr::NamedArg(k.clone(), Box::new(subst_expr(v, map)), *s),
        Expr::List(xs, s) => Expr::List(xs.iter().map(|x| subst_expr(x, map)).collect(), *s),
        Expr::Template(parts, s) => Expr::Template(
            parts
                .iter()
                .map(|p| match p {
                    TemplatePart::Text(t) => TemplatePart::Text(t.clone()),
                    TemplatePart::Expr(e) => TemplatePart::Expr(subst_expr(e, map)),
                })
                .collect(),
            *s,
        ),
        Expr::Let {
            name,
            value,
            body,
            span,
        } => {
            let mut inner = map.clone();
            inner.remove(name.as_str());
            Expr::Let {
                name: name.clone(),
                value: Box::new(subst_expr(value, map)),
                body: Box::new(subst_expr(body, &inner)),
                span: *span,
            }
        }
        Expr::Match {
            subject,
            var,
            some,
            none,
            span,
        } => {
            let mut inner = map.clone();
            inner.remove(var.as_str());
            Expr::Match {
                subject: Box::new(subst_expr(subject, map)),
                var: var.clone(),
                some: Box::new(subst_expr(some, &inner)),
                none: Box::new(subst_expr(none, map)),
                span: *span,
            }
        }
        Expr::Arrow { params, body, span } => {
            let mut inner = map.clone();
            for p in params {
                inner.remove(p.as_str());
            }
            Expr::Arrow {
                params: params.clone(),
                body: Box::new(subst_expr(body, &inner)),
                span: *span,
            }
        }
        Expr::EnumVariant {
            enum_name,
            variant,
            args,
            span,
        } => Expr::EnumVariant {
            enum_name: enum_name.clone(),
            variant: variant.clone(),
            args: args.iter().map(|a| subst_expr(a, map)).collect(),
            span: *span,
        },
        Expr::EnumMatch {
            subject,
            outcome,
            arms,
            span,
        } => Expr::EnumMatch {
            subject: Box::new(subst_expr(subject, map)),
            outcome: outcome.clone(),
            arms: arms
                .iter()
                .map(|a| {
                    let mut inner = map.clone();
                    for b in a.pattern.bindings() {
                        inner.remove(b.as_str());
                    }
                    contract_syntax::ast::vnext::EnumMatchArm {
                        pattern: a.pattern.clone(),
                        body: subst_expr(&a.body, &inner),
                        span: a.span,
                    }
                })
                .collect(),
            span: *span,
        },
        Expr::OutcomeIs {
            subject,
            variant,
            span,
        } => Expr::OutcomeIs {
            subject: Box::new(subst_expr(subject, map)),
            variant: *variant,
            span: *span,
        },
        Expr::Number(..) | Expr::Str(..) | Expr::Bool(..) | Expr::None(..) | Expr::Hole(..) => {
            expr.clone()
        }
    }
}

fn find_lifted_derive(plan: &Plan, orig: &str) -> Option<String> {
    let prefix = format!("{orig}#");
    plan.derives
        .iter()
        .find(|d| d.owner.is_none() && plan.str(d.name) == orig)
        .or_else(|| {
            plan.derives
                .iter()
                .find(|d| d.owner.is_none() && plan.str(d.name).starts_with(&prefix))
        })
        .map(|d| plan.str(d.name).to_string())
}

fn find_lifted_action(plan: &Plan, orig: &str) -> Option<String> {
    let prefix = format!("{orig}#");
    plan.actions
        .iter()
        .find(|a| plan.str(a.name) == orig)
        .or_else(|| {
            plan.actions
                .iter()
                .find(|a| plan.str(a.name).starts_with(&prefix))
        })
        .map(|a| plan.str(a.name).to_string())
}

fn snapshot_slots(runner: &PureScenario, slot_pairs: &[(String, String)]) -> Vec<(String, Value)> {
    slot_pairs
        .iter()
        .filter_map(|(authored, lifted)| {
            runner.slot(lifted).cloned().map(|v| (authored.clone(), v))
        })
        .collect()
}

fn format_snapshot(slots: &[(String, Value)]) -> String {
    if slots.is_empty() {
        return "(no state)".to_string();
    }
    slots
        .iter()
        .map(|(k, v)| format!("{k}={}", format_value(v)))
        .collect::<Vec<_>>()
        .join(", ")
}

fn format_slot_diff(before: &[(String, Value)], after: &[(String, Value)]) -> String {
    let mut changes = Vec::new();
    for ((name, b), (_, a)) in before.iter().zip(after.iter()) {
        if exact_core_eval::equal(b, a) != Some(true) {
            changes.push(format!(
                "{name}: {} -> {}",
                format_value(b),
                format_value(a)
            ));
        }
    }
    if changes.is_empty() {
        format!("(unchanged: {})", format_snapshot(after))
    } else {
        changes.join(", ")
    }
}

fn value_is_finite(val: &Value) -> bool {
    match val {
        Value::Number(n) => n.is_finite(),
        Value::Option(Some(inner)) => value_is_finite(inner),
        Value::List(items) | Value::Record(items) => items.iter().all(value_is_finite),
        _ => true,
    }
}

fn check_state_invariants(
    file: &File,
    comp_name: &str,
    slots: &[(String, Value)],
    turn: usize,
    action: &str,
    span: Span,
) -> Result<(), CompileError> {
    for (name, val) in slots {
        if !value_is_finite(val) {
            return Err(assert_err(
                "assert-state-failed",
                format!(
                    "turn {turn} (`{action}`): state `{comp_name}.{name}` became non-finite (`{}`)",
                    format_value(val)
                ),
                span,
            ));
        }
        if let Some(vn) = file.names.vnext() {
            for r in &vn.refinements {
                if let RefinementTarget::State { component, state } = &r.target {
                    if component == comp_name && state == name {
                        let ok = match (&r.kind, val) {
                            (RefinementKind::Range { min, max }, Value::Number(n)) => {
                                n.is_finite() && *n >= *min && *n <= *max
                            }
                            (RefinementKind::NonEmpty, Value::InlineStr(_) | Value::HeapStr(_)) => {
                                val.as_str().is_some_and(|s| !s.is_empty())
                            }
                            (RefinementKind::NonEmpty, Value::List(xs)) => !xs.is_empty(),
                            _ => true,
                        };
                        if !ok {
                            return Err(assert_err(
                                "assert-state-failed",
                                format!(
                                    "turn {turn} (`{action}`): state `{comp_name}.{name}` violated `where` refinement with value `{}`",
                                    format_value(val)
                                ),
                                span,
                            ));
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use exact_plan::{Opcode, StrId};

    #[test]
    fn pure_scenario_act_reads_pre_action_snapshot_not_pending_writes() {
        let mut plan = Plan::default();
        let mut intern = |s: &str| -> StrId {
            let id = StrId(plan.strings.len() as u32);
            plan.strings.push(s.to_string());
            id
        };
        let s_empty = intern("");
        let s_a = intern("a");
        let s_out = intern("out");
        let s_act = intern("act");
        let num_ty = exact_plan::TypesId(0);
        plan.types.push(exact_plan::TypesRow {
            kind: exact_plan::TypeKind::Number,
            elem: None,
            fields: exact_plan::FieldsRange { start: 0, len: 0 },
            name: s_empty,
        });

        let mut push_code = |bytes: &[u8]| -> exact_plan::Code {
            let offset = plan.code.len() as u32;
            plan.code.to_mut().extend_from_slice(bytes);
            exact_plan::Code {
                offset,
                len: bytes.len() as u32,
            }
        };

        let mut init_a = vec![Opcode::Number as u8];
        init_a.extend_from_slice(&2.0f64.to_le_bytes());
        init_a.push(Opcode::Return as u8);
        let init_a = push_code(&init_a);

        let mut init_out = vec![Opcode::Number as u8];
        init_out.extend_from_slice(&0.0f64.to_le_bytes());
        init_out.push(Opcode::Return as u8);
        let init_out = push_code(&init_out);

        plan.slots.push(exact_plan::SlotsRow {
            name: s_a,
            ty: num_ty,
            init: init_a,
            owner: None,
            late: false,
            persist: false,
        });
        plan.slots.push(exact_plan::SlotsRow {
            name: s_out,
            ty: num_ty,
            init: init_out,
            owner: None,
            late: false,
            persist: false,
        });

        // Bytecode writes slot 0 (`a = 20`) then reads slot 0 into slot 1 (`out = a`).
        // Snapshot semantics require `out == 2`, not `20`.
        let mut body = vec![Opcode::Number as u8];
        body.extend_from_slice(&20.0f64.to_le_bytes());
        body.push(Opcode::StoreSlot as u8);
        body.extend_from_slice(&0u32.to_le_bytes());
        body.push(Opcode::LoadSlot as u8);
        body.extend_from_slice(&0u32.to_le_bytes());
        body.push(Opcode::StoreSlot as u8);
        body.extend_from_slice(&1u32.to_le_bytes());
        body.push(Opcode::Return as u8);
        let body = push_code(&body);

        plan.writes.push(exact_plan::WritesRow { slot: SlotsId(0) });
        plan.writes.push(exact_plan::WritesRow { slot: SlotsId(1) });
        plan.actions.push(exact_plan::ActionsRow {
            name: s_act,
            params: exact_plan::ParamsRange { start: 0, len: 0 },
            writes: exact_plan::WritesRange { start: 0, len: 2 },
            body,
        });

        let mut sc = PureScenario::boot(plan).expect("boot");
        sc.act("act", vec![]).expect("act");
        assert_eq!(sc.slot("a"), Some(&Value::Number(20.0)));
        assert_eq!(
            sc.slot("out"),
            Some(&Value::Number(2.0)),
            "PureScenario must read pre-action snapshot, not in-turn written slots"
        );
    }
}
