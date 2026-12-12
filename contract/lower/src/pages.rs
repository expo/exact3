//! LLP 1262. A cursor is an argument parameter, never a reactive input.
use crate::{LowerError, Lowerer};
use contract_syntax::ResourcePages;
use contract_types::{Ref, Scope, Ty};
use exact_plan::{
    asm::{Arg, Asm},
    bytecode::instructions,
    Code, Opcode, Plan, ResourcesId,
};
use std::collections::BTreeSet;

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
        let key = self
            .b
            .code(query_key(self.b.plan(), resource, next, pages.span)?);
        let cursor_ty = self.ty_id(cursor)?;
        self.b
            .resource_pages(resource, cursor_ty, key, next, pages.max_pages);
        Ok(())
    }
}

// Walk the lowered bodies so lexical shadowing, nested constructors and
// inlined functions are already resolved. A derive contributes its value.
fn query_key(
    plan: &Plan,
    resource: ResourcesId,
    next: Code,
    span: contract_syntax::Span,
) -> Result<Asm, LowerError> {
    let row = plan.resource(resource);
    let mut key = Asm::new();
    let mut seen = BTreeSet::new();
    let inputs = row
        .args
        .iter()
        .chain(row.gate.iter())
        .map(|id| plan.arg(id).expr);
    for code in inputs.chain([next]) {
        for ins in instructions(plan.code(code)) {
            let ins = ins.expect("assembled expression");
            let index = ins.args[0] as u32;
            if ins.op == Opcode::Call && index == exact_plan::Stdlib::SharedFiles as u32 {
                return crate::err(
                    "lower-pages-input",
                    "read `sharedFiles` in a derive so its value participates in the query key",
                    span,
                );
            }
            if matches!(
                ins.op,
                Opcode::LoadSlot
                    | Opcode::LoadDerive
                    | Opcode::LoadResource
                    | Opcode::CurrentResource
                    | Opcode::PendingResource
                    | Opcode::FailedResource
                    | Opcode::FailureResource
                    | Opcode::PendingMutation
                    | Opcode::FailedMutation
                    | Opcode::FailureMutation
                    | Opcode::HasMoreResource
                    | Opcode::CappedResource
                    | Opcode::PendingMoreResource
                    | Opcode::FailedMoreResource
                    | Opcode::FailureMoreResource
            ) && seen.insert((ins.op as u8, index))
            {
                key.op(ins.op, &[Arg::Idx(index)]);
            }
        }
    }
    key.list(seen.len() as u32);
    Ok(key)
}
