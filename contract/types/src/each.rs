//! A resource over a list (LLP 1017.000 P4c): `resource
//! r = source(x) for x in list [key=k] as shape S`. The list is read in the
//! root's scope; the arguments and the key read the element, which the
//! runner passes each element's request as its one parameter. A key is a
//! string, number or bool, as a `for` key is, and is the element itself when
//! none is written.

use super::{infer, Ref, Scope, Shapes, Ty, TypeError};
use contract_syntax::ResourceDecl;

/// Add the cursor or list element only to the request scope. A refused
/// parameter still binds as `?` so the arguments can be checked.
pub(crate) fn args_scope(
    r: &ResourceDecl,
    scope: &Scope,
    shapes: &Shapes,
) -> (Option<Scope>, Vec<TypeError>) {
    if let Some(pages) = &r.pages {
        return match shapes.page_cursor(pages) {
            Ok(cursor) => (Some(scope.page_args(pages, &cursor)), Vec::new()),
            Err(e) => (Some(scope.page_args(pages, &Ty::Unknown)), vec![e]),
        };
    }
    let Some(each) = &r.each else {
        return (None, Vec::new());
    };
    let mut errors = Vec::new();
    let item = match infer(&each.list, scope, shapes) {
        Ok(Ty::List(item) | Ty::BoundedList(item, _)) if item.is_complete() => *item,
        Ok(Ty::List(_) | Ty::BoundedList(_, _)) => {
            errors.push(TypeError {
                id: "type-cannot-infer",
                message: format!(
                    "cannot infer what `{}` holds: a resource over a list needs a typed list",
                    each.item
                ),
                span: each.list.span(),
            });
            Ty::Unknown
        }
        Ok(t) => {
            errors.push(TypeError {
                id: "type-resource-for-list",
                message: format!("`{}`'s `for` needs a list, given `{t}`", r.name),
                span: each.list.span(),
            });
            Ty::Unknown
        }
        Err(e) => {
            errors.push(e);
            Ty::Unknown
        }
    };
    let mut inner = scope.clone();
    inner.push(vec![(each.item.clone(), Ref::Param(0), item.clone())]);
    let key = match &each.key {
        Some(key) => infer(key, &inner, shapes).map(|t| (t, key.span())),
        None => Ok((item, each.span)),
    };
    match key {
        Ok((Ty::String | Ty::Enum(_) | Ty::Id(..) | Ty::Number | Ty::Bool | Ty::Unknown, _)) => {}
        Ok((t, span)) => errors.push(TypeError {
            id: "type-resource-for-key",
            message: match &each.key {
                Some(_) => format!("a key must be a string, number, or bool, not `{t}`"),
                None => format!(
                    "`{}`'s elements are `{t}`: add `key={}.<its id field>`, a string, number or bool no two elements share",
                    r.name, each.item
                ),
            },
            span,
        }),
        Err(e) => errors.push(e),
    }
    (Some(inner), errors)
}

/// Both `for` and `pages` expose a list of source replies.
pub(super) fn visible(r: &ResourceDecl, reply: Ty) -> Ty {
    if reply == Ty::Unknown {
        return reply;
    }
    if let Some(pages) = &r.pages {
        Ty::BoundedList(Box::new(reply), pages.max_pages)
    } else if r.each.is_some() {
        Ty::List(Box::new(reply))
    } else {
        reply
    }
}

/// The source returns one reply even when the resource accumulates them.
pub(crate) fn answer(r: &ResourceDecl, read: &Ty) -> Ty {
    match read {
        Ty::List(t) | Ty::BoundedList(t, _) if r.each.is_some() || r.pages.is_some() => {
            (**t).clone()
        }
        _ => read.clone(),
    }
}

/// A resource's `when` (LLP 1161.002 D1) sees no private cursor.
pub(crate) fn gate(r: &ResourceDecl, scope: &Scope, shapes: &Shapes) -> Result<(), TypeError> {
    let Some(gate) = &r.gate else { return Ok(()) };
    match infer(gate, scope, shapes)? {
        Ty::Bool => Ok(()),
        t => Err(TypeError {
            id: "type-when-not-bool",
            message: format!("`{}`'s `when` is a `bool`, given `{t}`", r.name),
            span: gate.span(),
        }),
    }
}
