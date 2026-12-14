//! A paginated resource reads a bounded list but its source answers one page.
//! The request and continuation have separate parameter frames (LLP 1262).

use crate::{checks, err, infer, Ref, Scope, Shapes, Ty, TypeError};
use contract_syntax::{Component, Expr, ResourcePages, Span};
use exact_plan::Opcode;
use std::sync::Arc;

impl Shapes {
    /// Resolve the token before the private request parameter wraps it in an option.
    pub fn page_cursor(&self, pages: &ResourcePages) -> Result<Ty, TypeError> {
        let cursor = self.resolve_value(&pages.cursor_ty, "a pagination cursor")?;
        if !matches!(
            cursor,
            Ty::String | Ty::Bool | Ty::Number | Ty::Enum(_) | Ty::Id(..) | Ty::Record(_)
        ) {
            return err(
                "type-resource-pages-cursor",
                format!("declare a non-optional scalar or record after `pages {}:`. The request receives an optional token.", pages.cursor),
                pages.cursor_ty.span(),
            );
        }
        self.bounded(
            &Ty::Option(Box::new(cursor.clone())),
            pages.cursor_ty.span(),
        )?;
        Ok(cursor)
    }
}

pub(super) fn indices(c: &Component) -> Arc<[u32]> {
    c.resources
        .iter()
        .enumerate()
        .filter_map(|(i, r)| r.pages.as_ref().map(|_| i as u32))
        .collect()
}

impl Scope {
    /// The source arguments see an absent token on the first request.
    pub fn page_args(&self, pages: &ResourcePages, cursor: &Ty) -> Scope {
        let mut scope = self.clone();
        scope.push(vec![(
            pages.cursor.clone(),
            Ref::Param(0),
            Ty::Option(Box::new(cursor.clone())),
        )]);
        scope
    }

    /// The continuation sees the reply and, if named, the request's token.
    pub fn page_next(&self, pages: &ResourcePages, page: &Ty, cursor: &Ty) -> Scope {
        let mut scope = self.clone();
        let mut params = vec![(pages.page.clone(), Ref::Param(0), page.clone())];
        if let Some(prev) = &pages.prev {
            params.push((
                prev.clone(),
                Ref::Param(1),
                Ty::Option(Box::new(cursor.clone())),
            ));
        }
        scope.push(params);
        scope
    }

    pub(super) fn paginated_resource(&self, name: &str) -> bool {
        matches!(self.lookup(name), Some((Ref::Resource(index), _)) if self.paginated.binary_search(&index).is_ok())
    }
}

pub(super) fn check_next(
    pages: &ResourcePages,
    page: &Ty,
    scope: &Scope,
    shapes: &Shapes,
) -> Result<(), TypeError> {
    let cursor = shapes.page_cursor(pages)?;
    let inner = scope.page_next(pages, page, &cursor);
    let have = infer(&pages.next, &inner, shapes)?;
    let want = Ty::Option(Box::new(cursor));
    if !checks::accepts_expr(&want, &pages.next, &have, &inner, shapes) {
        return err(
            "type-resource-pages-next",
            format!("`next` returns `{have}`. Return `{want}` using `some(token)` or `none` at the end."),
            pages.next.span(),
        );
    }
    Ok(())
}

/// The tail status read emitted for an authored call (LLP 1262).
pub fn page_status(name: &str) -> Option<Opcode> {
    Some(match name {
        "hasMore" => Opcode::HasMoreResource,
        "capped" => Opcode::CappedResource,
        "pendingMore" => Opcode::PendingMoreResource,
        "failedMore" => Opcode::FailedMoreResource,
        "failureMore" => Opcode::FailureMoreResource,
        _ => return None,
    })
}

pub(super) fn check_status(
    op: Opcode,
    name: &str,
    args: &[Expr],
    span: Span,
    scope: &Scope,
) -> Result<Ty, TypeError> {
    if !matches!(args, [Expr::Ident(target, _)] if scope.paginated_resource(target)) {
        return err(
            "type-resource-pages-status",
            format!("pass one resource declared with `pages` to `{name}`"),
            match args {
                [arg] => arg.span(),
                _ => span,
            },
        );
    }
    Ok(if op == Opcode::FailureMoreResource {
        Ty::Option(Box::new(Ty::Record("Failure".into())))
    } else {
        Ty::Bool
    })
}
