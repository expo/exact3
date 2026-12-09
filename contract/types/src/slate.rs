//! Slate v1 full-stack type checking helpers (`LLP 1229.005` D1/D2/D3).
//!
//! Handles Slate's strict `int`/`float` literals, explicit conversions, checked
//! load/send phase intrinsics, and `P15` stdlib numeric signatures without
//! perturbing legacy `.contract` files.

use crate::{err, ids, infer, Ref, Scope, Shapes, Ty, TypeError};
use contract_syntax::{BinOp, Expr, Span};
use exact_plan::Stdlib;

/// Typecheck binary operators with strict `int` / `float` / legacy `number` separation.
pub(crate) fn infer_binary(
    op: BinOp,
    a: &Expr,
    b: &Expr,
    span: Span,
    scope: &Scope,
    shapes: &Shapes,
) -> Result<Ty, TypeError> {
    let ta = infer(a, scope, shapes)?;
    let tb = infer(b, scope, shapes)?;
    if ta == Ty::Unknown || tb == Ty::Unknown {
        return Ok(match op {
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem => Ty::Unknown,
            _ => Ty::Bool,
        });
    }
    Ok(match op {
        BinOp::Add => match (&ta, &tb) {
            (Ty::Number, Ty::Number) => Ty::Number,
            (Ty::Int, Ty::Int) => Ty::Int,
            (Ty::Float, Ty::Float) => Ty::Float,
            (a, b) if a.is_string() && b.is_string() => Ty::String,
            (a, b)
                if (a.is_string() && (b.is_numeric() || *b == Ty::Bool))
                    || (b.is_string() && (a.is_numeric() || *a == Ty::Bool)) =>
            {
                return err(
                    "type-operand",
                    format!("`+` joins two strings, given `{ta}` and `{tb}`: write a template, `` `Total: ${{n}}` `` for `\"Total: \" + n`"),
                    span,
                )
            }
            _ => {
                if let Some(e) = ids::refuse_op("`+`", &ta, &tb, span) {
                    return Err(e);
                }
                return err(
                    "type-operand",
                    format!("`+` needs two matching numbers or two strings, given `{ta}` and `{tb}`"),
                    span,
                );
            }
        },
        BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem => {
            if let Some(e) = ids::refuse_op("arithmetic", &ta, &tb, span) {
                return Err(e);
            }
            match (&ta, &tb) {
                (Ty::Number, Ty::Number) => Ty::Number,
                (Ty::Int, Ty::Int) => Ty::Int,
                (Ty::Float, Ty::Float) => Ty::Float,
                _ => {
                    return err(
                        "type-operand",
                        format!("arithmetic needs matching numeric operands, given `{ta}` and `{tb}`"),
                        span,
                    );
                }
            }
        }
        BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge => {
            if let Some(e) = ids::refuse_op("ordering", &ta, &tb, span) {
                return Err(e);
            }
            let ok = matches!(
                (&ta, &tb),
                (Ty::Number, Ty::Number) | (Ty::Int, Ty::Int) | (Ty::Float, Ty::Float)
            ) || (ta.is_string() && tb.is_string());
            if !ok {
                return err(
                    "type-operand",
                    format!("comparison needs two matching numbers or two strings, given `{ta}` and `{tb}`"),
                    span,
                );
            }
            Ty::Bool
        }
        BinOp::Eq | BinOp::Ne => {
            ids::check_eq(&ta, &tb, a.span(), b.span(), span, shapes)?;
            if ta.unify(&tb).is_none() {
                return err(
                    "type-operand",
                    format!("cannot compare `{ta}` with `{tb}`"),
                    span,
                );
            }
            Ty::Bool
        }
        BinOp::And | BinOp::Or => {
            if ta != Ty::Bool || tb != Ty::Bool {
                return err(
                    "type-operand",
                    format!("`{op:?}` needs bools, given `{ta}` and `{tb}`"),
                    span,
                );
            }
            Ty::Bool
        }
    })
}

/// Built-in Slate control-flow commands lowered directly by `contract-lower`.
pub(crate) fn is_slate_command(name: &str) -> bool {
    matches!(name, "__slate_return" | "__slate_abort")
}

/// Infer Slate intrinsic calls (`__i53`, `__f64`, `IntToFloat`, `{trunc,round,floor}ToInt`,
/// `__res_phase`, `__res_current`, `__mut_phase`, `__mut_phase_keyed`).
pub(crate) fn infer_intrinsic(
    name: &str,
    args: &[Expr],
    span: Span,
    scope: &Scope,
    shapes: &Shapes,
) -> Option<Result<Ty, TypeError>> {
    match name {
        "__i53" => Some(Ok(Ty::Int)),
        "__f64" => Some(Ok(Ty::Float)),
        "IntToFloat" => {
            let [arg] = args else {
                return Some(err(
                    "type-arity",
                    format!("`IntToFloat` takes 1 argument, given {}", args.len()),
                    span,
                ));
            };
            Some(infer(arg, scope, shapes).and_then(|t| match t {
                Ty::Int | Ty::Unknown => Ok(Ty::Float),
                other => err(
                    "type-argument",
                    format!("`IntToFloat` expects `int`, given `{other}`"),
                    arg.span(),
                ),
            }))
        }
        "truncToInt" | "roundToInt" | "floorToInt" => {
            let [arg] = args else {
                return Some(err(
                    "type-arity",
                    format!("`{name}` takes 1 argument, given {}", args.len()),
                    span,
                ));
            };
            Some(infer(arg, scope, shapes).and_then(|t| match t {
                Ty::Float | Ty::Number | Ty::Unknown => Ok(Ty::Int),
                other => err(
                    "type-argument",
                    format!("`{name}` expects `float`, given `{other}`"),
                    arg.span(),
                ),
            }))
        }
        "__res_phase" => {
            let [Expr::Ident(target, _), _kind] = args else {
                return Some(err(
                    "type-arity",
                    "`__res_phase` expects `(resource, phase)`",
                    span,
                ));
            };
            Some(match scope.lookup(target) {
                Some((Ref::Resource(_), _)) => Ok(Ty::Bool),
                _ => err(
                    "type-argument",
                    format!("`{target}` is not a resource"),
                    args[0].span(),
                ),
            })
        }
        "__res_current" => {
            let [Expr::Ident(target, _)] = args else {
                return Some(err(
                    "type-arity",
                    "`__res_current` expects `(resource)`",
                    span,
                ));
            };
            Some(match scope.lookup(target) {
                Some((Ref::Resource(_), ty)) => Ok(Ty::Option(Box::new(ty.clone()))),
                _ => err(
                    "type-argument",
                    format!("`{target}` is not a resource"),
                    args[0].span(),
                ),
            })
        }
        "__res_fallback" => {
            let [Expr::Ident(target, _)] = args else {
                return Some(err(
                    "type-arity",
                    "`__res_fallback` expects `(resource)`",
                    span,
                ));
            };
            Some(match scope.lookup(target) {
                Some((Ref::Resource(_), ty)) => Ok(ty.clone()),
                _ => err(
                    "type-argument",
                    format!("`{target}` is not a resource"),
                    args[0].span(),
                ),
            })
        }
        "__mut_phase" => {
            let [Expr::Ident(target, _), _kind] = args else {
                return Some(err(
                    "type-arity",
                    "`__mut_phase` expects `(mutation, phase)`",
                    span,
                ));
            };
            Some(match scope.lookup(target) {
                Some((Ref::Mutation(_), _)) => Ok(Ty::Bool),
                _ => err(
                    "type-argument",
                    format!("`{target}` is not a mutation"),
                    args[0].span(),
                ),
            })
        }
        "__mut_phase_keyed" => {
            let [Expr::Ident(target, _), _kind, key] = args else {
                return Some(err(
                    "type-arity",
                    "`__mut_phase_keyed` expects `(mutation, phase, key)`",
                    span,
                ));
            };
            Some(match scope.lookup(target) {
                Some((Ref::Mutation(_), _)) => infer(key, scope, shapes).map(|_| Ty::Bool),
                _ => err(
                    "type-argument",
                    format!("`{target}` is not a mutation"),
                    args[0].span(),
                ),
            })
        }
        _ => None,
    }
}

/// Polymorphic numeric stdlib checks (`min`, `max`, `clamp`, `floor`, `ceil`, `round`, `sin`,
/// `cos`, `scalars`, `utf16Length`, `utf8Bytes`, `scalarToUtf16`, `utf16ToScalar`, `sliceScalars`,
/// `listLength`, `performanceNow`, `parseNumber`) when `shapes.is_slate` or given `int`/`float`.
pub(crate) fn infer_numeric_stdlib(
    f: Stdlib,
    args: &[Expr],
    span: Span,
    scope: &Scope,
    shapes: &Shapes,
) -> Option<Result<Ty, TypeError>> {
    match f {
        Stdlib::Scalars | Stdlib::Utf16Length | Stdlib::Utf8Bytes => {
            let [s] = args else {
                return Some(err(
                    "type-arity",
                    format!("`{}` takes 1 argument, given {}", f.name(), args.len()),
                    span,
                ));
            };
            Some(infer(s, scope, shapes).and_then(|t| {
                if t.is_string() || t == Ty::Unknown {
                    Ok(if shapes.is_slate { Ty::Int } else { Ty::Number })
                } else {
                    err(
                        "type-argument",
                        format!("`{}` expects `string`, given `{t}`", f.name()),
                        s.span(),
                    )
                }
            }))
        }
        Stdlib::ScalarToUtf16 | Stdlib::Utf16ToScalar => {
            let [s, idx] = args else {
                return Some(err(
                    "type-arity",
                    format!("`{}` takes 2 arguments, given {}", f.name(), args.len()),
                    span,
                ));
            };
            Some((|| {
                let ts = infer(s, scope, shapes)?;
                if !ts.is_string() && ts != Ty::Unknown {
                    return err(
                        "type-argument",
                        format!(
                            "argument 1 of `{}` expects `string`, given `{ts}`",
                            f.name()
                        ),
                        s.span(),
                    );
                }
                let ti = infer(idx, scope, shapes)?;
                if !matches!(ti, Ty::Int | Ty::Number | Ty::Unknown) {
                    return err(
                        "type-argument",
                        format!("argument 2 of `{}` expects `int`, given `{ti}`", f.name()),
                        idx.span(),
                    );
                }
                Ok(if shapes.is_slate { Ty::Int } else { Ty::Number })
            })())
        }
        Stdlib::SliceScalars => {
            let [s, a, b] = args else {
                return Some(err(
                    "type-arity",
                    format!("`sliceScalars` takes 3 arguments, given {}", args.len()),
                    span,
                ));
            };
            Some((|| {
                let ts = infer(s, scope, shapes)?;
                if !ts.is_string() && ts != Ty::Unknown {
                    return err(
                        "type-argument",
                        format!("argument 1 of `sliceScalars` expects `string`, given `{ts}`"),
                        s.span(),
                    );
                }
                for (i, arg) in [(1, a), (2, b)] {
                    let ti = infer(arg, scope, shapes)?;
                    if !matches!(ti, Ty::Int | Ty::Number | Ty::Unknown) {
                        return err(
                            "type-argument",
                            format!(
                                "argument {} of `sliceScalars` expects `int`, given `{ti}`",
                                i + 1
                            ),
                            arg.span(),
                        );
                    }
                }
                Ok(Ty::String)
            })())
        }
        Stdlib::Min | Stdlib::Max => {
            let [a, b] = args else {
                return None;
            };
            Some((|| {
                let ta = infer(a, scope, shapes)?;
                let tb = infer(b, scope, shapes)?;
                match (&ta, &tb) {
                    (Ty::Unknown, t) | (t, Ty::Unknown) => Ok(t.clone()),
                    (Ty::Int, Ty::Int) => Ok(Ty::Int),
                    (Ty::Float, Ty::Float) => Ok(Ty::Float),
                    (Ty::Number, Ty::Number) => Ok(Ty::Number),
                    _ => err(
                        "type-argument",
                        format!(
                            "`{}` requires matching numeric operands, given `{ta}` and `{tb}`",
                            f.name()
                        ),
                        span,
                    ),
                }
            })())
        }
        Stdlib::Clamp => {
            let [x, lo, hi] = args else {
                return Some(err(
                    "type-arity",
                    format!("`clamp` takes 3 arguments, given {}", args.len()),
                    span,
                ));
            };
            Some((|| {
                let tx = infer(x, scope, shapes)?;
                let tlo = infer(lo, scope, shapes)?;
                let thi = infer(hi, scope, shapes)?;
                let unified = tx.unify(&tlo).and_then(|u| u.unify(&thi));
                match unified {
                    Some(t @ (Ty::Int | Ty::Float | Ty::Number | Ty::Unknown)) => Ok(t),
                    _ => err(
                        "type-argument",
                        format!("`clamp` requires matching numeric operands, given `{tx}`, `{tlo}`, `{thi}`"),
                        span,
                    ),
                }
            })())
        }
        Stdlib::Floor | Stdlib::Ceil | Stdlib::Round | Stdlib::Sin | Stdlib::Cos
            if shapes.is_slate =>
        {
            let [x] = args else {
                return None;
            };
            Some(infer(x, scope, shapes).and_then(|t| match t {
                Ty::Float | Ty::Unknown => Ok(Ty::Float),
                other => err(
                    "type-argument",
                    format!("`{}` expects `float`, given `{other}`", f.name()),
                    x.span(),
                ),
            }))
        }
        Stdlib::PerformanceNow if shapes.is_slate => {
            if !args.is_empty() {
                return None;
            }
            Some(Ok(Ty::Float))
        }
        Stdlib::ParseNumber if shapes.is_slate => {
            let [s] = args else {
                return None;
            };
            Some(infer(s, scope, shapes).and_then(|t| {
                if t.is_string() || t == Ty::Unknown {
                    Ok(Ty::Option(Box::new(Ty::Float)))
                } else {
                    err(
                        "type-argument",
                        format!("`parseNumber` expects `string`, given `{t}`"),
                        s.span(),
                    )
                }
            }))
        }
        _ => None,
    }
}
