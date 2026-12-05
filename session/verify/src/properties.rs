//! Property certification and dynamic walk evaluation (`LLP 1196` D3a, D3b).
//!
//! Evaluates inline `Component.properties` and sidecar `OnlyWrites` / `Expr`
//! properties from `app.test.contract`:
//! 1. `OnlyWrites` / `writes none` -> static `EffectFootprint` + `contract-certify-validator`
//!    (`Evidence::Checked(Validation::frame())`).
//! 2. `always` / `after` `expect <expr>` -> attempts binary64 linear certification via
//!    `contract-certify` + `contract-certify-validator` (`Evidence::Checked(Validation::linear_cert())`).
//! 3. Uncertified expressions fall back to dynamic evaluation over every reached walk state
//!    (including `old(slot)` on `after "<action>"`), replaying counterexamples in a fresh session
//!    before reporting `Outcome::False`.
use crate::api::{Claim, Counterexample, Evidence, Outcome, Validation};
use crate::facts::Replay;
use crate::walk::{Input, Seen, Walk};
use contract_analyze::{check_locality, compute_footprints, expr_read_slots, Locality};
use contract_certify::{certify_property, CertVerdict};
use contract_syntax::{
    BinOp, Component, Expr, File, PropertyDecl, PropertyForm, PropertyKind, UnOp,
};
use contract_types::Expanded;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// Read `OnlyWrites` and `Expr` sidecar properties from `app.test.contract`, if present.
pub fn read_sidecar(app: &Path) -> Result<Vec<PropertyDecl>, String> {
    let file = app.join("app.test.contract");
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        Err(e) => return Err(format!("app.test.contract: {e}")),
    };
    let parsed = contract::properties(&text).map_err(|e| format!("app.test.contract: {e}"))?;
    Ok(parsed
        .into_iter()
        .filter(|p| {
            !p.lines.is_empty()
                && p.lines
                    .iter()
                    .all(|l| matches!(l.form, PropertyForm::OnlyWrites(_) | PropertyForm::Expr(_)))
        })
        .collect())
}

/// Evaluate inline component properties and sidecar properties against `walk`.
pub fn check_all(
    file: &File,
    expanded: &Expanded,
    sidecar: &[PropertyDecl],
    walk: &Walk,
    replay: Replay,
) -> Vec<Claim<String>> {
    let footprints = compute_footprints(file, expanded);
    let mut claims = Vec::new();
    let mut seen_names = BTreeSet::new();

    for comp in std::iter::once(&expanded.root).chain(file.components.iter()) {
        for prop in &comp.properties {
            let key = format!("{}::{}", comp.name, prop.name);
            if seen_names.insert(key) {
                claims.push(check_one(file, expanded, comp, prop, &footprints, walk, replay));
            }
        }
    }
    for prop in sidecar {
        let key = format!("{}::{}", expanded.root.name, prop.name);
        if seen_names.insert(key) {
            claims.push(check_one(file, expanded, &expanded.root, prop, &footprints, walk, replay));
        }
    }
    claims
}

fn check_one(
    file: &File,
    expanded: &Expanded,
    comp: &Component,
    prop: &PropertyDecl,
    footprints: &contract_analyze::ProgramFootprints,
    walk: &Walk,
    replay: Replay,
) -> Claim<String> {
    let all_frame = prop.lines.iter().all(|l| matches!(l.form, PropertyForm::OnlyWrites(_)));
    let caps = BTreeSet::new();

    match certify_property(file, expanded, comp, prop, &caps) {
        CertVerdict::Checked { certificates, .. }
            if certificates.iter().all(|c| contract_certify_validator::validate(c).is_ok()) =>
        {
            let mut assumes = Vec::new();
            let (validation, detail) = if all_frame {
                assumes.push("static call-graph EffectFootprint closure (LLP 1196 D3a)".into());
                (
                    Validation::frame(),
                    format!(
                        "statically certified frame property across {} certificate(s)",
                        certificates.len()
                    ),
                )
            } else {
                assumes.push(
                    "binary64 safe-integer linear certificate validated by contract-certify-validator (LLP 1196 D3b)"
                        .into(),
                );
                if let Some(loc) = locality_note(comp, prop, footprints) {
                    assumes.push(loc);
                }
                (
                    Validation::linear_cert(),
                    format!(
                        "inductively certified over all reachable inputs ({} certificate(s))",
                        certificates.len()
                    ),
                )
            };
            return Claim::authored(
                prop.name.clone(),
                Outcome::Held { evidence: Evidence::Checked(validation) },
                detail,
            )
            .assuming(&assumes);
        }
        CertVerdict::Unknown { reason, .. } if all_frame => {
            return Claim::authored(
                prop.name.clone(),
                Outcome::Unknown { obligation: reason },
                "static write-frame property could not be certified".into(),
            );
        }
        CertVerdict::Checked { .. } => {
            return Claim::authored(
                prop.name.clone(),
                Outcome::Unknown {
                    obligation: "certificate failed independent contract-certify-validator check"
                        .into(),
                },
                "internal validator mismatch".into(),
            );
        }
        CertVerdict::Unknown { reason: cert_reason, .. } => {
            // Fall back to dynamic evaluation over every reached state in `walk`.
            let exprs: Vec<&Expr> = prop
                .lines
                .iter()
                .filter_map(|l| match &l.form {
                    PropertyForm::Expr(e) => Some(e),
                    _ => None,
                })
                .collect();
            if exprs.len() != prop.lines.len() || exprs.is_empty() {
                return Claim::authored(
                    prop.name.clone(),
                    Outcome::Unknown { obligation: cert_reason },
                    "property requires static certification or unsupported form".into(),
                );
            }
            eval_over_walk(comp, prop, &exprs, footprints, walk, replay, &cert_reason)
        }
    }
}

fn locality_note(
    comp: &Component,
    prop: &PropertyDecl,
    footprints: &contract_analyze::ProgramFootprints,
) -> Option<String> {
    let mut reads = BTreeSet::new();
    for line in &prop.lines {
        if let PropertyForm::Expr(e) = &line.form {
            reads.extend(expr_read_slots(comp, e));
        }
    }
    match check_locality(footprints, &reads) {
        Locality::ComponentLocal { component } => {
            Some(format!("component-local: `{component}` (closed under host props and actions)"))
        }
        Locality::WholeProgram { .. } => None,
    }
}

fn eval_over_walk(
    comp: &Component,
    prop: &PropertyDecl,
    exprs: &[&Expr],
    footprints: &contract_analyze::ProgramFootprints,
    walk: &Walk,
    replay: Replay,
    cert_reason: &str,
) -> Claim<String> {
    let mut assumes = Vec::new();
    if let Some(loc) = locality_note(comp, prop, footprints) {
        assumes.push(loc);
    }

    let targets: Vec<&Seen> = match &prop.kind {
        PropertyKind::Always => walk.states.iter().collect(),
        PropertyKind::After(act) => {
            walk.states.iter().filter(|s| s.action.as_deref() == Some(act.as_str())).collect()
        }
        PropertyKind::Clock => {
            walk.states.iter().filter(|s| matches!(s.path.last(), Some(Input::Timer(_)))).collect()
        }
        _ => {
            return Claim::authored(
                prop.name.clone(),
                Outcome::Unknown { obligation: cert_reason.into() },
                "property kind is not evaluated dynamically by hostless walk".into(),
            );
        }
    };

    if targets.is_empty() {
        return Claim::authored(
            prop.name.clone(),
            Outcome::Unknown {
                obligation: format!(
                    "reach the property's triggering transition or certify statically ({cert_reason})"
                ),
            },
            "no reached state triggered this property".into(),
        );
    }

    for state in &targets {
        let cur = slot_env(comp, &state.writes);
        let old = state.parent.map(|p| slot_env(comp, &walk.states[p].writes));
        for expr in exprs {
            match eval_expr(expr, comp, &cur, old.as_ref(), 0) {
                Ok(Val::Bool(true)) => {}
                Ok(Val::Bool(false)) => {
                    let path = &state.path;
                    let counterexample =
                        Counterexample { inputs: path.iter().map(Input::to_string).collect() };
                    let detail = format!(
                        "property violated at `{}` (state values: {})",
                        crate::facts::joined(path),
                        format_env(&cur)
                    );
                    return match replay(path, false).and_then(|r| {
                        counterexample.replayed(state.observed.key, r.key, r.checkpoint, r.inputs)
                    }) {
                        Ok(replayed) => Claim::authored(
                            prop.name.clone(),
                            Outcome::False {
                                evidence: Evidence::of(walk.walked.clone()),
                                counterexample: replayed,
                            },
                            detail,
                        )
                        .assuming(&assumes),
                        Err(why) => Claim::authored(
                            prop.name.clone(),
                            Outcome::Unknown {
                                obligation: format!("a counterexample that replays ({why})"),
                            },
                            detail,
                        ),
                    };
                }
                Ok(other) => {
                    return Claim::authored(
                        prop.name.clone(),
                        Outcome::Unknown {
                            obligation: format!(
                                "boolean property expression (evaluated to {other:?})"
                            ),
                        },
                        "property did not evaluate to a boolean".into(),
                    );
                }
                Err(why) => {
                    return Claim::authored(
                        prop.name.clone(),
                        Outcome::Unknown {
                            obligation: format!(
                                "evaluate property expression ({why}); static certifier: {cert_reason}"
                            ),
                        },
                        "property expression could not be evaluated on walk state".into(),
                    );
                }
            }
        }
    }

    Claim::authored(
        prop.name.clone(),
        Outcome::Held { evidence: Evidence::of(walk.walked.clone()) },
        format!("held across {} reached state(s)", targets.len()),
    )
    .assuming(&assumes)
}

#[derive(Clone, Debug, PartialEq)]
enum Val {
    Num(f64),
    Bool(bool),
    Str(String),
    None,
}

fn slot_env(comp: &Component, writes: &BTreeMap<String, String>) -> BTreeMap<String, Val> {
    let mut env = BTreeMap::new();
    for s in &comp.states {
        if let Ok(v) = eval_literal(&s.expr) {
            env.insert(s.name.clone(), v);
        }
    }
    for (slot, raw) in writes {
        let short = slot.rsplit('.').next().unwrap_or(slot.as_str());
        let val = parse_written(raw);
        env.insert(slot.clone(), val.clone());
        env.insert(short.to_string(), val);
    }
    env
}

fn eval_literal(expr: &Expr) -> Result<Val, String> {
    match expr {
        Expr::Number(n, _) => Ok(Val::Num(*n)),
        Expr::Bool(b, _) => Ok(Val::Bool(*b)),
        Expr::Str(s, _) => Ok(Val::Str(s.clone())),
        Expr::None(_) => Ok(Val::None),
        Expr::EnumVariant { enum_name, variant, .. } => {
            Ok(Val::Str(format!("{enum_name}.{variant}")))
        }
        Expr::Unary(UnOp::Neg, x, _) => match eval_literal(x)? {
            Val::Num(n) => Ok(Val::Num(-n)),
            _ => Err("non-numeric literal".into()),
        },
        Expr::Typed(inner, ..) => eval_literal(inner),
        _ => Err("non-literal state initializer".into()),
    }
}

fn parse_written(raw: &str) -> Val {
    let s = raw.trim();
    if s == "true" {
        return Val::Bool(true);
    }
    if s == "false" {
        return Val::Bool(false);
    }
    if s == "none" || s == "null" || s == "()" {
        return Val::None;
    }
    if let Ok(n) = s.parse::<f64>() {
        return Val::Num(n);
    }
    if let Ok(unquoted) = serde_json::from_str::<String>(s) {
        return Val::Str(unquoted);
    }
    Val::Str(s.to_string())
}

fn format_env(env: &BTreeMap<String, Val>) -> String {
    env.iter()
        .filter(|(k, _)| !k.contains('.'))
        .map(|(k, v)| match v {
            Val::Num(n) => format!("{k}={n}"),
            Val::Bool(b) => format!("{k}={b}"),
            Val::Str(s) => format!("{k}={s:?}"),
            Val::None => format!("{k}=none"),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn eval_expr(
    expr: &Expr,
    comp: &Component,
    env: &BTreeMap<String, Val>,
    old: Option<&BTreeMap<String, Val>>,
    depth: usize,
) -> Result<Val, String> {
    if depth > 32 {
        return Err("expression nesting limit".into());
    }
    match expr {
        Expr::Number(n, _) => Ok(Val::Num(*n)),
        Expr::Bool(b, _) => Ok(Val::Bool(*b)),
        Expr::Str(s, _) => Ok(Val::Str(s.clone())),
        Expr::None(_) => Ok(Val::None),
        Expr::EnumVariant { enum_name, variant, .. } => {
            Ok(Val::Str(format!("{enum_name}.{variant}")))
        }
        Expr::Typed(inner, ..) => eval_expr(inner, comp, env, old, depth + 1),
        Expr::Ident(name, _) => {
            if let Some(v) = env.get(name) {
                return Ok(v.clone());
            }
            if let Some(d) = comp.derives.iter().find(|d| d.name == *name) {
                return eval_expr(&d.expr, comp, env, old, depth + 1);
            }
            Err(format!("unknown slot `{name}`"))
        }
        Expr::Call(name, args, _) if name == "old" && args.len() == 1 => {
            let old_env = old.ok_or("`old(...)` requires a prior state")?;
            match &args[0] {
                Expr::Ident(slot, _) => {
                    old_env.get(slot).cloned().ok_or_else(|| format!("unknown `old({slot})`"))
                }
                _ => Err("`old(...)` requires a slot identifier".into()),
            }
        }
        Expr::Unary(UnOp::Not, x, _) => match eval_expr(x, comp, env, old, depth + 1)? {
            Val::Bool(b) => Ok(Val::Bool(!b)),
            _ => Err("`!` requires bool".into()),
        },
        Expr::Unary(UnOp::Neg, x, _) => match eval_expr(x, comp, env, old, depth + 1)? {
            Val::Num(n) => Ok(Val::Num(-n)),
            _ => Err("`-` requires number".into()),
        },
        Expr::Binary(op, a, b, _) => {
            if matches!(op, BinOp::And) {
                let Val::Bool(la) = eval_expr(a, comp, env, old, depth + 1)? else {
                    return Err("`&&` requires bool".into());
                };
                if !la {
                    return Ok(Val::Bool(false));
                }
                return eval_expr(b, comp, env, old, depth + 1);
            }
            if matches!(op, BinOp::Or) {
                let Val::Bool(la) = eval_expr(a, comp, env, old, depth + 1)? else {
                    return Err("`||` requires bool".into());
                };
                if la {
                    return Ok(Val::Bool(true));
                }
                return eval_expr(b, comp, env, old, depth + 1);
            }
            let va = eval_expr(a, comp, env, old, depth + 1)?;
            let vb = eval_expr(b, comp, env, old, depth + 1)?;
            match (op, va, vb) {
                (BinOp::Add, Val::Num(x), Val::Num(y)) => Ok(Val::Num(x + y)),
                (BinOp::Add, Val::Str(x), Val::Str(y)) => Ok(Val::Str(x + &y)),
                (BinOp::Sub, Val::Num(x), Val::Num(y)) => Ok(Val::Num(x - y)),
                (BinOp::Mul, Val::Num(x), Val::Num(y)) => Ok(Val::Num(x * y)),
                (BinOp::Div, Val::Num(x), Val::Num(y)) => Ok(Val::Num(x / y)),
                (BinOp::Rem, Val::Num(x), Val::Num(y)) => Ok(Val::Num(x % y)),
                (BinOp::Lt, Val::Num(x), Val::Num(y)) => Ok(Val::Bool(x < y)),
                (BinOp::Le, Val::Num(x), Val::Num(y)) => Ok(Val::Bool(x <= y)),
                (BinOp::Gt, Val::Num(x), Val::Num(y)) => Ok(Val::Bool(x > y)),
                (BinOp::Ge, Val::Num(x), Val::Num(y)) => Ok(Val::Bool(x >= y)),
                (BinOp::Eq, x, y) => Ok(Val::Bool(x == y)),
                (BinOp::Ne, x, y) => Ok(Val::Bool(x != y)),
                _ => Err(format!("unsupported binary op `{op:?}`")),
            }
        }
        Expr::Ternary(cond, then, otherwise, _) => {
            match eval_expr(cond, comp, env, old, depth + 1)? {
                Val::Bool(true) => eval_expr(then, comp, env, old, depth + 1),
                Val::Bool(false) => eval_expr(otherwise, comp, env, old, depth + 1),
                _ => Err("ternary condition requires bool".into()),
            }
        }
        _ => Err("unsupported expression form in dynamic property evaluator".into()),
    }
}
