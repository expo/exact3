//! Length proofs for a list used where a maximum is declared.

use crate::{infer, Scope, Shapes, Ty};
use contract_syntax::{Expr, File, Param, TypeExpr};

pub(super) fn declared_in(file: &File) -> bool {
    fn bounded(ty: &TypeExpr) -> bool {
        match ty {
            TypeExpr::BoundedList(..) => true,
            TypeExpr::List(inner, _) | TypeExpr::Option(inner, _) => bounded(inner),
            _ => false,
        }
    }
    fn param(param: &Param) -> bool {
        param.ty.as_ref().is_some_and(bounded)
    }
    file.shapes
        .iter()
        .flat_map(|s| &s.fields)
        .any(|f| bounded(&f.ty))
        || file
            .enums
            .iter()
            .flat_map(|e| &e.variants)
            .flat_map(|v| &v.fields)
            .any(|f| bounded(&f.ty))
        || file
            .fns
            .iter()
            .any(|f| bounded(&f.ret) || f.params.iter().any(param))
        || file
            .sources
            .iter()
            .any(|s| bounded(&s.shape) || s.params.iter().any(param))
        || file.components.iter().any(|c| {
            c.props.iter().chain(&c.injects).any(param)
                || c.actions.iter().flat_map(|a| &a.params).any(param)
                || c.resources
                    .iter()
                    .any(|r| r.pages.is_some() || bounded(&r.shape))
                || c.mutations.iter().any(|m| bounded(&m.shape))
                || c.states
                    .iter()
                    .any(|s| matches!(&s.expr, Expr::Typed(_, ty, _) if bounded(ty)))
        })
}

pub(super) fn range_maximum(count: &Expr, scope: &Scope, shapes: &Shapes) -> Option<u32> {
    match count {
        Expr::Call(name, args, _) if !shapes.fns.contains_key(name) => {
            match (name.as_str(), args.as_slice()) {
                ("min", args) => args.iter().filter_map(literal).min(),
                ("length", [list]) => infer(list, scope, shapes).ok()?.list_maximum(),
                _ => None,
            }
        }
        _ => literal(count),
    }
}

#[derive(Clone, Copy, Default)]
struct Length {
    min: u32,
    max: Option<u32>,
}

impl Length {
    fn exact(n: u32) -> Self {
        Self {
            min: n,
            max: Some(n),
        }
    }

    fn sum(self, other: Self) -> Self {
        Self {
            min: self.min.saturating_add(other.min),
            max: self.max.zip(other.max).and_then(|(a, b)| a.checked_add(b)),
        }
    }
}

fn literal(e: &Expr) -> Option<u32> {
    match e {
        Expr::Number(n, _) if n.fract() == 0.0 && (0.0..=f64::from(u32::MAX)).contains(n) => {
            Some(*n as u32)
        }
        _ => None,
    }
}

pub(super) fn slice_maximum(args: &[Expr]) -> Option<u32> {
    let [_, start, end] = args else {
        return None;
    };
    Some(literal(end)?.saturating_sub(literal(start)?))
}

fn length(expr: &Expr, have: Option<&Ty>, scope: &Scope, shapes: &Shapes) -> Length {
    let declared = || {
        have.and_then(Ty::list_maximum).or_else(|| {
            matches!(expr, Expr::Ident(..) | Expr::Member(..))
                .then(|| infer(expr, scope, shapes).ok()?.list_maximum())
                .flatten()
        })
    };
    match expr {
        Expr::List(items, _) => Length::exact(items.len() as u32),
        Expr::Call(name, args, _) if !shapes.fns.contains_key(name) => {
            match (name.as_str(), args.as_slice()) {
                ("concat", [a, b]) => {
                    length(a, None, scope, shapes).sum(length(b, None, scope, shapes))
                }
                ("map" | "sortBy", [xs, _]) => length(xs, None, scope, shapes),
                ("filter", [xs, _]) => Length {
                    min: 0,
                    max: length(xs, None, scope, shapes).max,
                },
                ("flat", [Expr::List(xs, _)]) => xs.iter().fold(Length::exact(0), |sum, x| {
                    sum.sum(length(x, None, scope, shapes))
                }),
                ("range", [n]) => {
                    if let Some(count) = literal(n) {
                        return Length::exact(count);
                    }
                    Length {
                        min: 0,
                        max: range_maximum(n, scope, shapes),
                    }
                }
                ("slice", [xs, start, end]) if slice_maximum(args).is_some() => {
                    let xs = length(xs, None, scope, shapes);
                    let cap = |n: u32| {
                        n.min(literal(end).unwrap())
                            .saturating_sub(literal(start).unwrap())
                    };
                    Length {
                        min: cap(xs.min),
                        max: Some(xs.max.map_or_else(|| slice_maximum(args).unwrap(), cap)),
                    }
                }
                ("slice", [xs, ..]) => Length {
                    min: 0,
                    max: length(xs, None, scope, shapes).max,
                },
                _ => Length {
                    min: 0,
                    max: declared(),
                },
            }
        }
        _ => Length {
            min: 0,
            max: declared(),
        },
    }
}

pub(super) fn fits(maximum: u32, expr: &Expr, have: &Ty, scope: &Scope, shapes: &Shapes) -> bool {
    length(expr, Some(have), scope, shapes)
        .max
        .is_some_and(|bound| bound <= maximum)
}

pub(super) fn computed_write(
    maximum: u32,
    expr: &Expr,
    have: &Ty,
    scope: &Scope,
    shapes: &Shapes,
) -> bool {
    let computed = matches!(expr, Expr::Call(name, _, _)
        if !shapes.fns.contains_key(name) && matches!(name.as_str(),
            "concat" | "slice" | "map" | "filter" | "flat" | "range" | "split" | "sortBy"));
    computed && length(expr, Some(have), scope, shapes).min <= maximum
}

impl Ty {
    /// The maximum of a bounded list, in elements.
    pub fn list_maximum(&self) -> Option<u32> {
        match self {
            Self::BoundedList(_, maximum) => Some(*maximum),
            _ => None,
        }
    }

    /// Whether this type fixes a list maximum, including inside a wrapper.
    pub fn contains_list_maximum(&self) -> bool {
        match self {
            Self::BoundedList(..) => true,
            Self::List(inner) | Self::Option(inner) => inner.contains_list_maximum(),
            Self::Action(params) => params
                .as_deref()
                .unwrap_or(&[])
                .iter()
                .any(Self::contains_list_maximum),
            _ => false,
        }
    }
}
