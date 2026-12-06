//! Typechecking for Contract vNext Slice 2B operations (`LLP 1217.000` D5):
//! bounded `.reduce(init, (acc, x[, i]) => …)`, closed-schema `parseJson<T>(text)`,
//! and deterministic insertion-order finite `Map<K, V>` & `Set<T>`.

use super::{checks, err, infer, records, Ref, Scope, Shapes, Ty, TypeError};
use contract_syntax::{Expr, Span, TypeExpr};

/// Whether `ty` is a closed scalar key type allowed in `Map<K, V>` keys and `Set<T>` elements.
pub(crate) fn is_scalar_key(ty: &Ty) -> bool {
    matches!(
        ty,
        Ty::String | Ty::Number | Ty::Bool | Ty::Enum(_) | Ty::Id(..) | Ty::Unknown
    )
}

/// Typecheck `xs.reduce(init, (acc, x[, i]) => body)` / `reduce(xs, init, cb)`.
pub(crate) fn infer_reduce(
    args: &[Expr],
    span: Span,
    scope: &Scope,
    shapes: &Shapes,
) -> Result<Ty, TypeError> {
    let [list_expr, init_expr, cb_expr] = args else {
        return err(
            "type-arity",
            format!(
                "`reduce` takes a list, an initial value, and `(acc, item[, index]) => …`, given {} argument(s)",
                args.len()
            ),
            span,
        );
    };
    let list_ty = infer(list_expr, scope, shapes)?;
    let item_ty = match list_ty {
        Ty::List(t) | Ty::BoundedList(t, _) => *t,
        other => {
            return err(
                "type-argument",
                format!("`reduce` requires a list, given `{other}`"),
                list_expr.span(),
            );
        }
    };
    let init_ty = infer(init_expr, scope, shapes)?;
    let Expr::Arrow {
        params,
        param_pats,
        body,
        span: cb_span,
    } = cb_expr
    else {
        return err(
            "type-callback",
            "`reduce`'s reducer must be an arrow function `(acc, item[, index]) => …`",
            cb_expr.span(),
        );
    };
    if params.len() < 2 || params.len() > 3 {
        return err(
            "type-callback-arity",
            "`reduce` callback takes `(acc, item)` or `(acc, item, index)`",
            *cb_span,
        );
    }
    let param_tys = [init_ty.clone(), item_ty.clone(), Ty::Number];
    for (pat, pty) in param_pats.iter().zip(&param_tys) {
        if let Some(p) = pat {
            crate::destructure::check_record_pat(p, pty, shapes)?;
        }
    }
    let mut inner = scope.clone();
    let mut frame = vec![
        (params[0].clone(), Ref::Local(0), init_ty.clone()),
        (params[1].clone(), Ref::Local(1), item_ty),
    ];
    if let Some(idx_name) = params.get(2) {
        frame.push((idx_name.clone(), Ref::Local(2), Ty::Number));
    }
    inner.push(frame);
    records::hint_record_lit(&init_ty, body, shapes);
    let body_ty = infer(body, &inner, shapes)?;
    match init_ty.unify(&body_ty) {
        Some(acc) => Ok(acc),
        None => err(
            "type-argument",
            format!("`reduce` callback returns `{body_ty}`, which does not match initial accumulator `{init_ty}`"),
            body.span(),
        ),
    }
}

/// Typecheck `parseJson<T>(text)` -> `T?`.
pub(crate) fn infer_parse_json(
    args: &[Expr],
    span: Span,
    scope: &Scope,
    shapes: &Shapes,
) -> Result<Ty, TypeError> {
    let [text_expr, Expr::Typed(_, TypeExpr::Option(target_ast, _), _)] = args else {
        return err(
            "type-arity",
            "`parseJson<T>(text)` takes one string argument",
            span,
        );
    };
    let text_ty = infer(text_expr, scope, shapes)?;
    if !text_ty.is_string() {
        return err(
            "type-argument",
            format!("`parseJson<T>` expects `string`, given `{text_ty}`"),
            text_expr.span(),
        );
    }
    let target = shapes.resolve_value(target_ast, "`parseJson<T>`")?;
    if matches!(target, Ty::Option(_)) {
        return err(
            "type-nested-option",
            "`parseJson<T>` already returns `T?`; omit the outer optional type",
            target_ast.span(),
        );
    }
    Ok(Ty::Option(Box::new(target)))
}

/// Typecheck `Map.empty()`, `Set.empty()`, `Map.from(xs)`, `Set.from(xs)`.
pub(crate) fn infer_coll_ctor(
    name: &str,
    args: &[Expr],
    span: Span,
    scope: &Scope,
    shapes: &Shapes,
) -> Result<Ty, TypeError> {
    match name {
        contract_syntax::MAP_EMPTY_CALL => {
            if !args.is_empty() {
                return err("type-arity", "`Map.empty()` takes no arguments", span);
            }
            Ok(Ty::Map(Box::new(Ty::Unknown), Box::new(Ty::Unknown)))
        }
        contract_syntax::SET_EMPTY_CALL => {
            if !args.is_empty() {
                return err("type-arity", "`Set.empty()` takes no arguments", span);
            }
            Ok(Ty::Set(Box::new(Ty::Unknown)))
        }
        contract_syntax::SET_FROM_CALL => {
            let [list_expr] = args else {
                return err(
                    "type-arity",
                    "`Set.from(list)` takes one list argument",
                    span,
                );
            };
            let t = infer(list_expr, scope, shapes)?;
            let (Ty::List(elem) | Ty::BoundedList(elem, _)) = t else {
                return err(
                    "type-argument",
                    format!("`Set.from` expects a list, given `{t}`"),
                    list_expr.span(),
                );
            };
            if !is_scalar_key(&elem) {
                return err(
                    "type-set-element",
                    format!("`Set<T>` requires a scalar element type (string, number, bool, enum, or Id), given `{elem}`"),
                    list_expr.span(),
                );
            }
            Ok(Ty::Set(elem))
        }
        contract_syntax::MAP_FROM_CALL => {
            let [list_expr] = args else {
                return err(
                    "type-arity",
                    "`Map.from(entries)` takes one list argument",
                    span,
                );
            };
            let t = infer(list_expr, scope, shapes)?;
            let (Ty::List(elem) | Ty::BoundedList(elem, _)) = t else {
                return err(
                    "type-argument",
                    format!("`Map.from` expects a list of entries, given `{t}`"),
                    list_expr.span(),
                );
            };
            match *elem {
                Ty::MapEntry(k, v) => Ok(Ty::Map(k, v)),
                Ty::Record(ref shape) => {
                    let Some((_, kt)) = shapes.field(shape, "key") else {
                        return err(
                            "type-argument",
                            format!("`Map.from` expects records with `key` and `value` fields; `{shape}` has no `key`"),
                            list_expr.span(),
                        );
                    };
                    let Some((_, vt)) = shapes.field(shape, "value") else {
                        return err(
                            "type-argument",
                            format!("`Map.from` expects records with `key` and `value` fields; `{shape}` has no `value`"),
                            list_expr.span(),
                        );
                    };
                    if !is_scalar_key(kt) {
                        return err(
                            "type-map-key",
                            format!("`Map<K, V>` key must be a scalar type, given `{kt}`"),
                            list_expr.span(),
                        );
                    }
                    Ok(Ty::Map(Box::new(kt.clone()), Box::new(vt.clone())))
                }
                other => err(
                    "type-argument",
                    format!("`Map.from` expects entries with `key` and `value`, given `{other}[]`"),
                    list_expr.span(),
                ),
            }
        }
        _ => unreachable!(),
    }
}

/// Typecheck `Map<K, V>` and `Set<T>` method calls (`@coll.get`, `.set`, `.has`, `.delete`,
/// `.keys`, `.values`, `.entries`, `.add`).
pub(crate) fn infer_coll_method(
    method: &str,
    args: &[Expr],
    span: Span,
    scope: &Scope,
    shapes: &Shapes,
) -> Result<Ty, TypeError> {
    let Some((recv, rest)) = args.split_first() else {
        return err(
            "type-arity",
            format!("`.{method}()` needs a receiver"),
            span,
        );
    };
    let recv_ty = infer(recv, scope, shapes)?;
    match (&recv_ty, method) {
        (Ty::Map(k, v), "get") => {
            let [key_expr] = rest else {
                return err("type-arity", "`Map.get(key)` takes one argument", span);
            };
            let kt = infer(key_expr, scope, shapes)?;
            if !checks::accepts_expr(k, key_expr, &kt, scope, shapes) {
                return err(
                    "type-argument",
                    format!("`Map.get` expects key `{k}`, given `{kt}`"),
                    key_expr.span(),
                );
            }
            Ok(Ty::Option(v.clone()))
        }
        (Ty::Map(k, _), "has") => {
            let [key_expr] = rest else {
                return err("type-arity", "`Map.has(key)` takes one argument", span);
            };
            let kt = infer(key_expr, scope, shapes)?;
            if !checks::accepts_expr(k, key_expr, &kt, scope, shapes) {
                return err(
                    "type-argument",
                    format!("`Map.has` expects key `{k}`, given `{kt}`"),
                    key_expr.span(),
                );
            }
            Ok(Ty::Bool)
        }
        (Ty::Map(k, v), "set") => {
            let [key_expr, val_expr] = rest else {
                return err(
                    "type-arity",
                    "`Map.set(key, value)` takes two arguments",
                    span,
                );
            };
            let kt = infer(key_expr, scope, shapes)?;
            if !is_scalar_key(&kt) {
                return err(
                    "type-map-key",
                    format!("`Map` key must be a scalar type, given `{kt}`"),
                    key_expr.span(),
                );
            }
            let Some(uk) = k.unify(&kt) else {
                return err(
                    "type-argument",
                    format!("`Map.set` expects key `{k}`, given `{kt}`"),
                    key_expr.span(),
                );
            };
            records::hint_record_lit(v, val_expr, shapes);
            let vt = infer(val_expr, scope, shapes)?;
            let uv = if checks::accepts_expr(v, val_expr, &vt, scope, shapes) {
                v.unify(&vt).unwrap_or_else(|| (**v).clone())
            } else {
                return err(
                    "type-argument",
                    format!("`Map.set` expects value `{v}`, given `{vt}`"),
                    val_expr.span(),
                );
            };
            Ok(Ty::Map(Box::new(uk), Box::new(uv)))
        }
        (Ty::Map(k, v), "delete") => {
            let [key_expr] = rest else {
                return err("type-arity", "`Map.delete(key)` takes one argument", span);
            };
            let kt = infer(key_expr, scope, shapes)?;
            if !checks::accepts_expr(k, key_expr, &kt, scope, shapes) {
                return err(
                    "type-argument",
                    format!("`Map.delete` expects key `{k}`, given `{kt}`"),
                    key_expr.span(),
                );
            }
            Ok(Ty::Map(k.clone(), v.clone()))
        }
        (Ty::Map(k, _), "keys") => {
            if !rest.is_empty() {
                return err("type-arity", "`Map.keys()` takes no arguments", span);
            }
            Ok(Ty::List(k.clone()))
        }
        (Ty::Map(_, v), "values") => {
            if !rest.is_empty() {
                return err("type-arity", "`Map.values()` takes no arguments", span);
            }
            Ok(Ty::List(v.clone()))
        }
        (Ty::Map(k, v), "entries") => {
            if !rest.is_empty() {
                return err("type-arity", "`Map.entries()` takes no arguments", span);
            }
            Ok(Ty::List(Box::new(Ty::MapEntry(k.clone(), v.clone()))))
        }
        (Ty::Set(elem), "has") => {
            let [val_expr] = rest else {
                return err("type-arity", "`Set.has(value)` takes one argument", span);
            };
            let vt = infer(val_expr, scope, shapes)?;
            if !checks::accepts_expr(elem, val_expr, &vt, scope, shapes) {
                return err(
                    "type-argument",
                    format!("`Set.has` expects `{elem}`, given `{vt}`"),
                    val_expr.span(),
                );
            }
            Ok(Ty::Bool)
        }
        (Ty::Set(elem), "add") => {
            let [val_expr] = rest else {
                return err("type-arity", "`Set.add(value)` takes one argument", span);
            };
            let vt = infer(val_expr, scope, shapes)?;
            if !is_scalar_key(&vt) {
                return err(
                    "type-set-element",
                    format!("`Set` element must be a scalar type, given `{vt}`"),
                    val_expr.span(),
                );
            }
            let Some(ue) = elem.unify(&vt) else {
                return err(
                    "type-argument",
                    format!("`Set.add` expects `{elem}`, given `{vt}`"),
                    val_expr.span(),
                );
            };
            Ok(Ty::Set(Box::new(ue)))
        }
        (Ty::Set(elem), "delete") => {
            let [val_expr] = rest else {
                return err("type-arity", "`Set.delete(value)` takes one argument", span);
            };
            let vt = infer(val_expr, scope, shapes)?;
            if !checks::accepts_expr(elem, val_expr, &vt, scope, shapes) {
                return err(
                    "type-argument",
                    format!("`Set.delete` expects `{elem}`, given `{vt}`"),
                    val_expr.span(),
                );
            }
            Ok(Ty::Set(elem.clone()))
        }
        (Ty::Set(elem), "values") => {
            if !rest.is_empty() {
                return err("type-arity", "`Set.values()` takes no arguments", span);
            }
            Ok(Ty::List(elem.clone()))
        }
        _ => err(
            "type-method",
            format!("`{recv_ty}` has no method `.{method}(…)`"),
            span,
        ),
    }
}

/// Validate shape field defaults and record declared `source` return shapes (`LLP 1217.000` D5).
pub(crate) fn declare_defaults_and_sources(
    file: &contract_syntax::File,
    shapes: &mut Shapes,
) -> Result<(), TypeError> {
    for s in &file.shapes {
        for f in &s.fields {
            if let Some(def) = &f.default {
                let (_, want) = shapes.field(&s.name, &f.name).expect("field resolved");
                let want = want.clone();
                records::hint_record_lit(&want, def, shapes);
                let have = infer(def, &Scope::default(), shapes)?;
                if !checks::accepts_expr(&want, def, &have, &Scope::default(), shapes) {
                    return err(
                        "type-shape-default",
                        format!(
                            "default for field `{}` of shape `{}` expects `{want}`, given `{have}`",
                            f.name, s.name
                        ),
                        def.span(),
                    );
                }
                shapes
                    .shape_defaults
                    .entry(s.name.clone())
                    .or_default()
                    .insert(f.name.clone(), def.clone());
            }
        }
    }
    shapes.strict_app = file.explicit_app.is_some();
    shapes.strict_sources = file.strict_sources.clone();
    for src in &file.sources {
        if let Ok(ty) = shapes.resolve_value(&src.shape, &format!("source `{}`", src.name)) {
            shapes.source_shapes.insert(src.name.clone(), ty);
        }
        let mut ptys = Vec::with_capacity(src.params.len());
        for p in &src.params {
            let pty =
                p.ty.as_ref()
                    .and_then(|t| shapes.resolve(t).ok())
                    .unwrap_or(Ty::Unknown);
            ptys.push(pty);
        }
        shapes.source_params.insert(src.name.clone(), ptys);
    }
    Ok(())
}

/// Typecheck `x is Ok | Idle | Cancelled` (`@isOk` / `@isIdle` / `@isCancelled`) (`LLP 1217.000` D4).
pub(crate) fn infer_lifecycle_predicate(
    name: &str,
    args: &[Expr],
    span: Span,
    scope: &Scope,
) -> Result<Ty, TypeError> {
    let state = match name {
        contract_syntax::IS_OK_CALL => "Ok",
        contract_syntax::IS_IDLE_CALL => "Idle",
        contract_syntax::IS_CANCELLED_CALL => "Cancelled",
        _ => "state",
    };
    let [Expr::Ident(target, tspan)] = args else {
        return err(
            "type-argument",
            format!("`is {state}` applies to a resource or mutation name"),
            span,
        );
    };
    match scope.lookup(target) {
        Some((Ref::Resource(_) | Ref::Mutation(_), _)) => Ok(Ty::Bool),
        Some(_) => err(
            "type-argument",
            format!("`{target}` is not a resource or mutation (`is {state}` tests a resource or mutation)"),
            *tspan,
        ),
        None => err(
            "type-unknown-name",
            format!("unknown name `{target}`"),
            *tspan,
        ),
    }
}
