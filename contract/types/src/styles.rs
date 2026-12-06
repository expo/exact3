//! Typechecking for parameterized `style Name(params)` declarations and composable
//! `style=[base, cond ? on : none]` element references (`LLP 1217.000` D5 §3).

use super::{checks, err, infer, records, Ref, Scope, Shapes, Ty, TypeError};
use contract_syntax::{Expr, File, Span};

/// Register every `style` declaration's parameter signature and typecheck
/// parameterized style bodies in their parameter scope.
pub(crate) fn declare_and_check(file: &File, shapes: &mut Shapes) -> Result<(), TypeError> {
    for s in &file.styles {
        let mut params = Vec::with_capacity(s.params.len());
        for p in &s.params {
            let Some(ty_expr) = &p.ty else {
                return err(
                    "type-style-param",
                    format!("parameter `{}` of `style {}` needs a type", p.name, s.name),
                    p.span,
                );
            };
            let ty = shapes.resolve_value(
                ty_expr,
                &format!("parameter `{}` of `style {}`", p.name, s.name),
            )?;
            if let Some(def) = &p.default {
                records::hint_record_lit(&ty, def, shapes);
                let dt = infer(def, &Scope::default(), shapes)?;
                if !checks::accepts_expr(&ty, def, &dt, &Scope::default(), shapes) {
                    return err(
                        "type-style-default",
                        format!(
                            "default for `{}` of `style {}` expects `{ty}`, given `{dt}`",
                            p.name, s.name
                        ),
                        def.span(),
                    );
                }
            }
            params.push((p.name.clone(), ty, p.default.is_some()));
        }
        shapes.style_params.insert(s.name.clone(), params);
    }
    for s in &file.styles {
        let mut scope = Scope::default();
        if !s.params.is_empty() {
            let params = &shapes.style_params[&s.name];
            scope.push(
                s.params
                    .iter()
                    .enumerate()
                    .map(|(i, p)| (p.name.clone(), Ref::Local(i as u32), params[i].1.clone()))
                    .collect(),
            );
        }
        for a in &s.attrs {
            if a.name == "style" && !matches!(a.value, Expr::Str(..)) {
                check_ref(&a.value, &scope, shapes)?;
            } else if !s.params.is_empty() {
                if a.name == "glassGroup" {
                    infer(&a.value, &scope, shapes)?;
                } else {
                    checks::check_style_expr(&a.value, &scope, shapes)?;
                }
            }
        }
    }
    Ok(())
}

/// Typecheck a composable `style=` expression (`Name`, `Name(args)`, `cond ? A : B`, `[...]`, `none`).
pub(crate) fn check_ref(expr: &Expr, scope: &Scope, shapes: &Shapes) -> Result<(), TypeError> {
    match expr {
        Expr::None(_) => Ok(()),
        Expr::Ident(name, span) => check_call(name, &[], *span, scope, shapes),
        Expr::Call(name, args, span) => check_call(name, args, *span, scope, shapes),
        Expr::List(items, _) => {
            for item in items {
                check_ref(item, scope, shapes)?;
            }
            Ok(())
        }
        Expr::Ternary(cond, yes, no, _) => {
            let tc = infer(cond, scope, shapes)?;
            if tc != Ty::Bool {
                return err(
                    "type-condition",
                    format!("a condition must be a bool, given `{tc}`"),
                    cond.span(),
                );
            }
            check_ref(yes, scope, shapes)?;
            check_ref(no, scope, shapes)
        }
        Expr::EnumMatch {
            subject,
            arms,
            span,
        } => super::tagged_enums::check_match_arms(
            subject,
            arms,
            *span,
            scope,
            shapes,
            |body, inner| check_ref(body, inner, shapes),
        ),
        _ => err(
            "type-style-ref",
            "`style=` composes declared styles: `style=Name`, `style=Name(args)`, `style=[base, cond ? on : none]`",
            expr.span(),
        ),
    }
}

fn check_call(
    name: &str,
    args: &[Expr],
    span: Span,
    scope: &Scope,
    shapes: &Shapes,
) -> Result<(), TypeError> {
    let Some(params) = shapes.style_params.get(name) else {
        return err(
            "type-unknown-style",
            format!("no `style {name}` declared in this file"),
            span,
        );
    };
    let required = params.iter().filter(|(_, _, has_def)| !has_def).count();
    if args.len() < required || args.len() > params.len() {
        let expected = if required == params.len() {
            format!("{}", params.len())
        } else {
            format!("{required}..={}", params.len())
        };
        return err(
            "type-style-arity",
            format!(
                "`style {name}` takes {expected} argument(s), given {}",
                args.len()
            ),
            span,
        );
    }
    for (arg, (pname, want, _)) in args.iter().zip(params) {
        records::hint_record_lit(want, arg, shapes);
        let have = infer(arg, scope, shapes)?;
        if !checks::accepts_expr(want, arg, &have, scope, shapes) {
            return err(
                "type-argument",
                format!("parameter `{pname}` of `style {name}` expects `{want}`, given `{have}`"),
                arg.span(),
            );
        }
    }
    Ok(())
}

/// Typecheck `none` or `cond ? actA : actB` in a handler attribute (`LLP 1217.000` D5 §5).
pub(crate) fn check_conditional_handler(
    attr: &str,
    value: &Expr,
    scope: &Scope,
    shapes: &Shapes,
) -> Option<Result<(), TypeError>> {
    if matches!(value, Expr::None(_)) {
        return Some(Ok(()));
    }
    if let Expr::Ternary(cond, yes, no, _) = value {
        return Some((|| {
            let tc = infer(cond, scope, shapes)?;
            if tc != Ty::Bool {
                return err(
                    "type-condition",
                    format!("a condition must be a bool, given `{tc}`"),
                    cond.span(),
                );
            }
            for arm in [yes.as_ref(), no.as_ref()] {
                if let Some(res) = checks::handler_action(attr, arm, scope, shapes) {
                    res?;
                } else {
                    infer(arm, scope, shapes)?;
                }
            }
            Ok(())
        })());
    }
    None
}
