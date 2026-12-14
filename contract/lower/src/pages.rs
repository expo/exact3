//! LLP 1262. A cursor is an argument parameter, never a reactive input.
use crate::{LowerError, Lowerer};
use contract_syntax::ResourcePages;
use contract_types::{Ref, Scope, Ty};
use exact_plan::{bytecode::page_query_key, ResourcesId};

impl Lowerer<'_> {
    pub(crate) fn lower_pages(
        &mut self,
        resource: ResourcesId,
        name: &str,
        pages: &ResourcePages,
        cursor: &Ty,
        scope: &Scope,
    ) -> Result<(), LowerError> {
        let Some((Ref::Resource(_), Ty::BoundedList(page, _))) = scope.lookup(name) else {
            return crate::err(
                "lower-pages-type",
                "declare a bounded page resource",
                pages.span,
            );
        };
        let next_scope = scope.page_next(pages, page, cursor);
        let next = self.expr_code(&pages.next, &next_scope, 0)?;
        let Ok(key) = page_query_key(self.b.plan(), resource, next) else {
            return crate::err(
                "lower-pages-input",
                "use pure page expressions with in-scope parameters. Read `sharedFiles` in a derive so its value participates in the query key",
                pages.span,
            );
        };
        let key = self.b.code(key);
        let cursor_ty = self.ty_id(cursor)?;
        self.b
            .resource_pages(resource, cursor_ty, key, next, pages.max_pages);
        Ok(())
    }
}
