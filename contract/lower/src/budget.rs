//! Compile-time route and component budget checking (`LLP 1216.000` D6) with `P19` causal blame.
//!
//! Checks `budget(js=0, timers=0, requests<=N, offline=true)` directly over the compiled
//! [`exact_plan::Plan`] and reports the exact causal handlers, actions, timers, resources,
//! mutations, or fetches responsible for any violation. Emits 0 B into the runtime plan (`P9`).

use crate::LowerError;
use contract_syntax::File;
use exact_plan::Plan;

/// Check every `budget(...)` declaration in `file` against the compiled `plan`.
pub(crate) fn check_budgets(file: &File, plan: &Plan, errors: &mut Vec<LowerError>) {
    for c in &file.components {
        for budget in &c.budgets {
            if let Some(max_js) = budget.js {
                if max_js == 0 {
                    let mut causes = Vec::new();
                    for h in &plan.handlers {
                        let act = plan.str(plan.actions[h.action.0 as usize].name);
                        let ev = h.event.name();
                        causes.push(format!("handler `{ev}={act}`"));
                    }
                    for t in &plan.timers {
                        let name = plan.str(t.name);
                        causes.push(format!("timer task `{name}`"));
                    }
                    for m in &plan.mutations {
                        causes.push(format!("mutation `{}`", plan.str(m.name)));
                    }
                    if !causes.is_empty() {
                        causes.sort();
                        causes.dedup();
                        errors.push(LowerError {
                            id: "lower-budget",
                            message: format!(
                                "component `{}` exceeds `budget(js=0)`: client JS is required by {} (P19 blame: remove interactive handlers/timers/mutations or raise the budget)",
                                c.name,
                                causes.join(", ")
                            ),
                            span: budget.span,
                        });
                    }
                }
            }
            if let Some(max_timers) = budget.timers {
                let count = plan.timers.len() as u32;
                if count > max_timers {
                    let names: Vec<&str> = plan.timers.iter().map(|t| plan.str(t.name)).collect();
                    errors.push(LowerError {
                        id: "lower-budget",
                        message: format!(
                            "component `{}` exceeds `budget(timers<={max_timers})`: plan schedules {count} timer(s) [{}] (P19 blame)",
                            c.name,
                            names.join(", ")
                        ),
                        span: budget.span,
                    });
                }
            }
            if let Some(max_requests) = budget.requests {
                let remote_resources: Vec<&str> = plan
                    .resources
                    .iter()
                    .filter(|r| !exact_plan::runner_owned_source(plan.str(r.source)))
                    .map(|r| plan.str(r.name))
                    .collect();
                let count = (remote_resources.len() + plan.mutations.len()) as u32;
                if count > max_requests {
                    let mut causes: Vec<String> = remote_resources
                        .into_iter()
                        .map(|n| format!("resource `{n}`"))
                        .collect();
                    for m in &plan.mutations {
                        causes.push(format!("mutation `{}`", plan.str(m.name)));
                    }
                    errors.push(LowerError {
                        id: "lower-budget",
                        message: format!(
                            "component `{}` exceeds `budget(requests<={max_requests})`: plan declares {count} request surface(s) [{}] (P19 blame)",
                            c.name,
                            causes.join(", ")
                        ),
                        span: budget.span,
                    });
                }
            }
            if budget.offline == Some(true) {
                let remote_fetches: Vec<String> = plan
                    .fetches
                    .iter()
                    .map(|f| {
                        format!(
                            "source `{}` -> {}",
                            plan.str(plan.sources[f.source.0 as usize].name),
                            plan.str(f.url)
                        )
                    })
                    .collect();
                let mut unkept_resources = Vec::new();
                for r in &plan.resources {
                    let src = plan.str(r.source);
                    if !exact_plan::runner_owned_source(src) && !r.keep {
                        unkept_resources
                            .push(format!("resource `{}` (missing `keep`)", plan.str(r.name)));
                    }
                }
                if !remote_fetches.is_empty() && !unkept_resources.is_empty() {
                    errors.push(LowerError {
                        id: "lower-budget",
                        message: format!(
                            "component `{}` violates `budget(offline=true)`: {} without offline persistence ({}) (P19 blame: add `keep` or remove remote fetches)",
                            c.name,
                            unkept_resources.join(", "),
                            remote_fetches.join(", ")
                        ),
                        span: budget.span,
                    });
                } else if !remote_fetches.is_empty() && plan.resources.is_empty() {
                    errors.push(LowerError {
                        id: "lower-budget",
                        message: format!(
                            "component `{}` violates `budget(offline=true)`: remote fetches [{}] cannot execute offline (P19 blame)",
                            c.name,
                            remote_fetches.join(", ")
                        ),
                        span: budget.span,
                    });
                }
            }
        }
    }
}
