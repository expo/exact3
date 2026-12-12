//! A flattened page derive reads the same cell as its resource. A keyed subject
//! may consume its append before an ordinary read would materialize the list.
use super::*;
use exact_core_data::projection;
use exact_core_eval::ResourcePart;
use exact_core_regions::template::{Kept, Occurrences};

pub(super) fn alias(p: &Plan, index: usize) -> Option<SlotsId> {
    let resource = exact_plan::bytecode::page_derive(p, index)?.resource;
    let cell = exact_core_data::cell(p, resource, ResourcePart::Value);
    Some(SlotsId(u32::try_from(cell).ok()?))
}

pub(super) fn committed<'a>(p: &Plan, state: &'a State, id: DerivesId) -> Option<&'a Value> {
    let derived = state.derives.get(id.0 as usize)?.as_ref()?;
    derived.alias?;
    let resource = projection::resource_at(p.slots.len(), derived.slot.0 as usize)?;
    let book = state.data.as_deref()?;
    let cache = book.page_projections(resource)?;
    cache.committed(id.0 as usize, book.aggregate(resource, None)?)
}

pub(super) type Link = fn(
    &rows::Program<'_>,
    &Plan,
    u32,
    &mut dyn Scope,
    &dyn Kept,
    usize,
) -> Result<Option<Occurrences>, Trap>;

pub(super) fn appended(
    program: &rows::Program<'_>,
    p: &Plan,
    region: u32,
    scope: &mut dyn Scope,
    kept: &dyn Kept,
    bytes: usize,
) -> Result<Option<Occurrences>, Trap> {
    let Some(((book, questions), len)) = program.member_questions.zip(kept.append_len()) else {
        return Ok(None);
    };
    let Some((cell, suffix)) = book.page_suffix(p, region, questions, len) else {
        return Ok(None);
    };
    let forest = crate::tabs::forest(crate::lists::cells::authored(program.program))?;
    let found = forest.appended(region, p, scope, kept, len, bytes, suffix)?;
    if found.is_some() {
        if let Some(reads) = scope.reads() {
            reads.insert(cell);
        }
    }
    Ok(found)
}

impl rows::Program<'_> {
    pub(super) fn occurrences(
        &self,
        p: &Plan,
        region: u32,
        scope: &mut dyn Scope,
        kept: &dyn Kept,
        key_bytes: Option<usize>,
    ) -> Result<Occurrences, Trap> {
        if let Some((append, bytes)) = self.page_append.zip(key_bytes) {
            if let Some(items) = append(self, p, region, scope, kept, bytes)? {
                return Ok(items);
            }
        }
        (self.links.occurrences)(self.program, p, region, scope, kept)
    }
}
