//! A root task's timer row: its schedule and, for a gated task, its gate
//! and key as plan code (LLP 1092 D9), compiled the way a slot's
//! initializer is and evaluated by the runner at each commit.

use crate::{err_one, LowerError, Lowerer};
use contract_syntax::{Expr, Sequence, Task, TaskKind};
use contract_types::Scope;
use exact_plan::{SequencesRow, Value};

impl Lowerer<'_> {
    /// Every task of the root, in declaration order.
    pub(crate) fn timers(&mut self, tasks: &[Task], scope: &Scope) -> Result<(), Vec<LowerError>> {
        for t in tasks {
            let action = self.actions[self
                .root
                .actions
                .iter()
                .position(|a| a.name == t.timer.1)
                .unwrap()];
            let word = match t.kind {
                TaskKind::Every => "every",
                TaskKind::After => "after",
                TaskKind::Frame => "frame",
                TaskKind::Change => "change",
            };
            let mut wait = 0;
            let mut maximum = 0;
            let mut tolerance = 0;
            let mut immediate = false;
            let mut seen = std::collections::HashSet::new();
            for (name, value, span) in &t.options {
                let invalid = || {
                    err_one("lower-timer-wait", "Use one `wait=frame|update|scrollend|idle` with optional `max=1..4294967295` for scrollend or idle, `tolerance=0..4294967295`, or `immediate=true|false` on `every`. Values must be literal; specify each option once", *span)
                };
                if !seen.insert(name) {
                    return Err(invalid());
                }
                match (name.as_str(), value) {
                    ("wait", Expr::Ident(word, _)) => {
                        wait = match word.as_str() {
                            "frame" => 1,
                            "update" => 2,
                            "scrollend" => 3,
                            "idle" => 4,
                            _ => return Err(invalid()),
                        };
                    }
                    ("max", Expr::Number(ms, _))
                        if ms.is_finite()
                            && ms.fract() == 0.0
                            && *ms >= 1.0
                            && *ms <= u32::MAX as f64 =>
                    {
                        maximum = *ms as u32
                    }
                    ("tolerance", Expr::Number(ms, _))
                        if ms.is_finite()
                            && ms.fract() == 0.0
                            && *ms >= 0.0
                            && *ms <= u32::MAX as f64 =>
                    {
                        tolerance = *ms as u32
                    }
                    ("immediate", Expr::Bool(b, _)) if t.kind == TaskKind::Every => {
                        immediate = *b;
                    }
                    _ => return Err(invalid()),
                }
            }
            if (tolerance != 0 && (wait != 0 || t.kind == TaskKind::Frame))
                || (wait != 0 && t.kind == TaskKind::Frame)
                || (maximum != 0 && wait < 3)
            {
                return Err(err_one(
                    "lower-timer-wait",
                    "Use `wait=` on a millisecond timer and `max=` only with scrollend or idle. Positive `tolerance=` is an alternative to `wait=`, and cannot be used on a frame task",
                    t.timer.2,
                ));
            }
            let compile_gate_key = |l: &mut Self,
                                    extra_gate: Option<&Expr>|
             -> Result<
                (Option<exact_plan::Code>, Option<exact_plan::Code>),
                Vec<LowerError>,
            > {
                let combined = match (&t.gate, extra_gate) {
                    (Some(a), Some(b)) => Some(Expr::Binary(
                        contract_syntax::BinOp::And,
                        Box::new(a.clone()),
                        Box::new(b.clone()),
                        t.span,
                    )),
                    (Some(a), None) => Some(a.clone()),
                    (None, Some(b)) => Some(b.clone()),
                    (None, None) => None,
                };
                let gate = combined
                    .as_ref()
                    .map(|e| l.expr_code(e, scope, 0))
                    .transpose()
                    .map_err(|e| vec![e])?;
                // `key=` alone is `when true key=…` (D7).
                let gate = gate.or_else(|| {
                    t.key
                        .is_some()
                        .then(|| l.b.constant(&exact_plan::Value::Bool(true)))
                });
                let key = t
                    .key
                    .as_ref()
                    .map(|e| l.expr_code(e, scope, 0))
                    .transpose()
                    .map_err(|e| vec![e])?;
                Ok((gate, key))
            };
            if t.kind == TaskKind::Change {
                if t.key.is_none() || !t.options.is_empty() {
                    return Err(err_one(
                        "lower-change-task",
                        "`change(action)` requires `task NAME [when COND] key=EXPR` and takes no scheduling options",
                        t.span,
                    ));
                }
                let id = self.b.change_task(action);
                self.b.set_timer_name(id, &t.name);
                let (gate, key) = compile_gate_key(self, None)?;
                self.b.set_timer_gate(id, gate, key);
                continue;
            }
            if t.kind == TaskKind::Frame {
                let id = self.b.frame_timer(action);
                self.b.set_timer_wait(id, wait, maximum);
                self.b.set_timer_tolerance(id, tolerance);
                self.b.set_timer_name(id, &t.name);
                let (gate, key) = compile_gate_key(self, None)?;
                self.b.set_timer_gate(id, gate, key);
                continue;
            }
            let branches = expand_bounded_delay(&t.timer.0, t.kind == TaskKind::After).ok_or_else(
                || {
                    err_one(
                        "lower-timer-literal",
                        format!("`{word}` needs a literal number of milliseconds (`{word}(1000, …)`), or a bounded conditional over literal delays (`after(attempt == 1 ? 250 : 500, …)`). For a wait that follows a continuous value, gate an `every(frame, check)` task and compare `performanceNow()` with the wait"),
                        t.timer.2,
                    )
                },
            )?;
            for (bi, (branch_guard, ms)) in branches.into_iter().enumerate() {
                if !(ms.is_finite() && ms.fract() == 0.0 && ms >= 1.0 && ms <= u32::MAX as f64) {
                    let soonest = match t.kind {
                        TaskKind::After if ms < 1.0 => ": write `after(1, …)`, the soonest, which runs a commit after the one that armed it, as the web's `setTimeout(f, 0)` runs after the current task",
                        TaskKind::Every if ms < 1.0 => ": a tick each display frame is `every(frame, …)`",
                        _ => "",
                    };
                    return Err(err_one(
                        "lower-timer-interval",
                        format!(
                            "`{word}` needs a whole number of milliseconds, at least 1; given {ms}{soonest}"
                        ),
                        t.timer.2,
                    ));
                }
                let id = self.b.timer(ms as u32, action, t.kind == TaskKind::After);
                self.b.set_timer_wait(id, wait, maximum);
                self.b.set_timer_tolerance(id, tolerance);
                if bi == 0 {
                    self.b.set_timer_name(id, &t.name);
                } else {
                    self.b.set_timer_name(id, &format!("{}#{bi}", t.name));
                }
                let (gate, key) = compile_gate_key(self, branch_guard.as_ref())?;
                self.b.set_timer_gate(id, gate, key);
                if immediate {
                    let imm = self.b.timer(1, action, true);
                    self.b.set_timer_wait(imm, wait, maximum);
                    self.b.set_timer_tolerance(imm, tolerance);
                    self.b.set_timer_name(imm, &format!("{}#immediate", t.name));
                    let (gate, key) = compile_gate_key(self, branch_guard.as_ref())?;
                    self.b.set_timer_gate(imm, gate, key);
                }
            }
        }
        Ok(())
    }

    /// Every sequence of the root (LLP 1125 D2), in declaration order: its
    /// gate and key as a task's, and each `play` argument as plan code, an
    /// omitted one a constant: `bpm=` 120, the prior that clock in (`clock=`,
    /// D9) plays at until it has heard enough ticks.
    pub(crate) fn sequences(
        &mut self,
        sequences: &[Sequence],
        scope: &Scope,
    ) -> Result<(), Vec<LowerError>> {
        for q in sequences {
            let code = |l: &mut Self, e: Option<&Expr>, default: Value| match e {
                Some(e) => l.expr_code(e, scope, 0).map_err(|e| vec![e]),
                None => Ok(l.b.constant(&default)),
            };
            let always = Value::Bool(true);
            let gated = q.gate.is_some() || q.key.is_some();
            let gate = code(self, q.gate.as_ref(), always.clone())?;
            let key = code(self, q.key.as_ref(), always)?;
            let tracks = code(self, Some(&q.tracks), Value::Number(0.0))?;
            let bpm = code(self, q.option("bpm"), Value::Number(120.0))?;
            let from = code(self, q.option("from"), Value::Number(0.0))?;
            let count_in = code(self, q.option("countIn"), Value::list(Vec::new()))?;
            let clock = code(self, q.option("clock"), Value::str(""))?;
            let clock_out = code(self, q.option("clockOut"), Value::str(""))?;
            let ended = q.ended.as_ref().map(|(name, _)| {
                self.actions[self
                    .root
                    .actions
                    .iter()
                    .position(|a| &a.name == name)
                    .unwrap()]
            });
            let name = self.b.str(&q.name);
            self.b.sequence(SequencesRow {
                name,
                gated,
                gate,
                keyed: q.key.is_some(),
                key,
                tracks,
                bpm,
                from,
                count_in,
                clock,
                clock_out,
                ended,
            });
        }
        Ok(())
    }
}

/// Evaluate a constant numeric delay or expand a bounded conditional over literal millisecond
/// delays (up to 16 branches) for `after(expr, action)` (`LLP 1216.000` D4).
fn expand_bounded_delay(expr: &Expr, allow_branches: bool) -> Option<Vec<(Option<Expr>, f64)>> {
    if let Some(n) = eval_const_number(expr) {
        return Some(vec![(None, n)]);
    }
    if !allow_branches {
        return None;
    }
    let mut out = Vec::new();
    collect_delay_branches(expr, None, &mut out, 0)?;
    (!out.is_empty() && out.len() <= 16).then_some(out)
}

fn collect_delay_branches(
    expr: &Expr,
    guard: Option<Expr>,
    out: &mut Vec<(Option<Expr>, f64)>,
    depth: usize,
) -> Option<()> {
    if depth > 8 || out.len() > 16 {
        return None;
    }
    if let Some(n) = eval_const_number(expr) {
        out.push((guard, n));
        return Some(());
    }
    if let Expr::Ternary(cond, then_e, else_e, span) = expr {
        let pos = conjoin(guard.clone(), (**cond).clone(), *span);
        let neg = conjoin(
            guard,
            Expr::Unary(contract_syntax::UnOp::Not, cond.clone(), *span),
            *span,
        );
        collect_delay_branches(then_e, Some(pos), out, depth + 1)?;
        collect_delay_branches(else_e, Some(neg), out, depth + 1)?;
        return Some(());
    }
    None
}

fn conjoin(a: Option<Expr>, b: Expr, span: contract_syntax::Span) -> Expr {
    match a {
        Some(prev) => Expr::Binary(
            contract_syntax::BinOp::And,
            Box::new(prev),
            Box::new(b),
            span,
        ),
        None => b,
    }
}

fn eval_const_number(expr: &Expr) -> Option<f64> {
    use contract_syntax::{BinOp, UnOp};
    match expr {
        Expr::Number(n, _) => Some(*n),
        Expr::Unary(UnOp::Neg, inner, _) => eval_const_number(inner).map(|v| -v),
        Expr::Binary(op, a, b, _) => {
            let x = eval_const_number(a)?;
            let y = eval_const_number(b)?;
            Some(match op {
                BinOp::Add => x + y,
                BinOp::Sub => x - y,
                BinOp::Mul => x * y,
                BinOp::Div if y != 0.0 => x / y,
                BinOp::Rem if y != 0.0 => x % y,
                _ => return None,
            })
        }
        Expr::Call(name, args, _) => match (name.as_str(), args.as_slice()) {
            ("min", [a, b]) => Some(eval_const_number(a)?.min(eval_const_number(b)?)),
            ("max", [a, b]) => Some(eval_const_number(a)?.max(eval_const_number(b)?)),
            ("floor", [a]) => Some(eval_const_number(a)?.floor()),
            ("ceil", [a]) => Some(eval_const_number(a)?.ceil()),
            ("round", [a]) => Some(eval_const_number(a)?.round()),
            ("pow", [a, b]) => Some(eval_const_number(a)?.powf(eval_const_number(b)?)),
            _ => None,
        },
        _ => None,
    }
}
