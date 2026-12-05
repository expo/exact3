//! Type checks that follow what changed (LLP 1053 §0 G8).
//!
//! A value that crosses the data seam, or a derive's result, is checked
//! against its declared type ([`Value::conforms`]) every time. A live answer
//! is mostly the previous answer's objects: a 10,000-row feed with one row
//! inserted and one replaced. [`Conformed`] remembers, per list type, the
//! last list it found conforming, and checks a new list of that type only
//! where its items are not the same objects ([`super::compare::shared`]).
//!
//! Sound because a value is immutable and the remembered list holds its
//! items: while it is held, an object at the same address is that object,
//! and no one can change it in place (`Rc::get_mut` and `Rc::make_mut` see
//! the second reference). Every item that is not the same object is checked
//! in full, so an invalid value is refused as before. Bounded by one list per
//! list type the plan declares; a plan is fixed for a runner's life (a
//! reload is a new runner), so the types never change under it.
use super::compare;
use exact_plan::{Items, Plan, TypeKind, TypesId, Value};
use std::collections::BTreeMap;

/// The lists found conforming, by their type.
#[derive(Debug, Default)]
pub(crate) struct Conformed {
    lists: BTreeMap<u32, Items>,
    /// List items checked in full, for tests and measurement.
    pub(crate) items_checked: usize,
    #[cfg(test)]
    maxima_checked: usize,
    #[cfg(test)]
    repeat_list_walk: bool,
    #[cfg(test)]
    compare_unbounded: bool,
}

impl Conformed {
    /// [`Value::conforms`], skipping list items already found conforming.
    /// Records and options are followed to reach the lists inside them;
    /// a list's own items are checked in full (their nested lists are many
    /// different lists of one type, which one entry per type cannot hold).
    pub(crate) fn conforms(&mut self, plan: &Plan, value: &Value, ty: TypesId) -> bool {
        let row = plan.type_(ty);
        match (row.kind, value) {
            (TypeKind::Option, Value::Option(Some(inner))) => {
                row.elem.is_some_and(|e| self.conforms(plan, inner, e))
            }
            (TypeKind::Record, Value::Record(values)) => {
                let fields = row.fields;
                values.len() == fields.len as usize
                    && fields
                        .iter()
                        .zip(values.iter())
                        .all(|(f, v)| self.conforms(plan, v, plan.field(f).ty))
            }
            (TypeKind::List, Value::List(items)) => {
                #[cfg(test)]
                if self.compare_unbounded {
                    self.maxima_checked += 1;
                    if items.len() > 64 {
                        return false;
                    }
                }
                if let Some(maximum) = plan.list_maximum(ty) {
                    #[cfg(test)]
                    {
                        self.maxima_checked += 1;
                    }
                    if items.len() > maximum.get() as usize {
                        return false;
                    }
                }
                row.elem.is_some_and(|e| self.list(plan, items, ty, e))
            }
            _ => value.conforms(plan, ty),
        }
    }

    fn list(&mut self, plan: &Plan, items: &Items, ty: TypesId, elem: TypesId) -> bool {
        let mut checked = 0;
        let mut check = |item: &Value| {
            checked += 1;
            item.conforms(plan, elem)
        };
        let ok = match self.lists.get(&ty.0) {
            Some(previous) if Items::ptr_eq(previous, items) => return true,
            Some(previous) => {
                // Moved items are checked again: finding them costs about
                // what checking them does.
                let shared = compare::shared(previous, items, false);
                let end = items.len() - shared.suffix;
                shared
                    .middle
                    .iter()
                    .zip(&items[shared.prefix..end])
                    .all(|(found, item)| found.is_some() || check(item))
            }
            None => items.iter().all(&mut check),
        };
        #[cfg(test)]
        if self.repeat_list_walk {
            items.iter().all(check);
        }
        self.items_checked += checked;
        if ok {
            self.lists.insert(ty.0, items.clone());
        }
        ok
    }
}

pub use exact_plan::mismatch;
