//! Type checks that follow what changed (LLP 1053 §0 G8).
//!
//! A value that crosses the data seam, or a derive's result, is checked
//! against its declared type ([`Value::conforms`]) every time. A live answer
//! is mostly the previous answer's objects: a 10,000-row feed with one row
//! inserted and one replaced. [`Conformed`] remembers, per list type, the
//! last list it found conforming, and checks a new list of that type only
//! where its items are not the same objects ([`crate::compare::shared`]).
//!
//! Sound because a value is immutable and the remembered list holds its
//! items: while it is held, an object at the same address is that object,
//! and no one can change it in place (`Rc::get_mut` and `Rc::make_mut` see
//! the second reference). Every item that is not the same object is checked
//! in full, so an invalid value is refused as before. Bounded by one list per
//! list type the plan declares; a plan is fixed for a runner's life (a
//! reload is a new runner), so the types never change under it.
use crate::compare;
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

#[cfg(test)]
mod tests {
    use super::*;
    use exact_plan::builder::PlanBuilder;

    fn plan() -> (Plan, TypesId) {
        let mut b = PlanBuilder::new(exact_kernel::SCHEMA_DIGEST, 1);
        let number = b.primitive(TypeKind::Number);
        let string = b.primitive(TypeKind::String);
        let item = b.record("Item", &[("id", string), ("count", number)]);
        let rows = b.list(item);
        let feed = b.record("Feed", &[("rows", rows)]);
        (b.finish().unwrap(), feed)
    }

    fn item(i: usize) -> Value {
        Value::record(vec![Value::str(&format!("m{i}")), Value::Number(i as f64)])
    }

    fn feed(rows: &Items) -> Value {
        Value::record(vec![Value::List(rows.clone())])
    }

    #[test]
    fn a_shared_valid_list_is_checked_once() {
        let (plan, ty) = plan();
        let mut c = Conformed::default();
        let rows = Items::from((0..10_000).map(item).collect::<Vec<_>>());
        assert!(c.conforms(&plan, &feed(&rows), ty));
        assert_eq!(c.items_checked, 10_000);
        // The same answer again (the settle pass after the action's check).
        assert!(c.conforms(&plan, &feed(&rows), ty));
        assert_eq!(c.items_checked, 10_000);
        // A live tick: one inserted at the top, one replaced.
        let mut next = rows.to_vec();
        next.insert(0, item(10_000));
        next[5_000] = item(4_999);
        let next = Items::from(next);
        assert!(c.conforms(&plan, &feed(&next), ty));
        assert_eq!(c.items_checked, 10_002);
        // An equal list of new objects is checked in full.
        let copy = Items::from((0..10_000).map(item).collect::<Vec<_>>());
        assert!(c.conforms(&plan, &feed(&copy), ty));
        assert_eq!(c.items_checked, 20_002);
    }

    #[test]
    fn an_invalid_record_inside_a_shared_list_is_refused() {
        let (plan, ty) = plan();
        let mut c = Conformed::default();
        let rows = Items::from((0..1_000).map(item).collect::<Vec<_>>());
        assert!(c.conforms(&plan, &feed(&rows), ty));
        let bad = [
            Value::record(vec![Value::str("m1"), Value::str("one")]),
            Value::record(vec![Value::str("m1"), Value::Number(f64::NAN)]),
            Value::record(vec![Value::str("m1")]),
            Value::Number(1.0),
        ];
        for bad in bad {
            let mut next = rows.to_vec();
            next.insert(0, item(1_000));
            next[500] = bad;
            let next = Items::from(next);
            assert!(!c.conforms(&plan, &feed(&next), ty));
            // What was refused is not remembered; a full check agrees.
            assert!(!feed(&next).conforms(&plan, ty));
            assert!(!c.conforms(&plan, &feed(&next), ty));
        }
        // The remembered list still answers for the good one.
        let before = c.items_checked;
        assert!(c.conforms(&plan, &feed(&rows), ty));
        assert_eq!(c.items_checked, before);
    }

    #[test]
    fn a_refusal_names_where_the_answer_differs() {
        let (plan, ty) = plan();
        let rows = |bad: Value| {
            let mut all: Vec<Value> = (0..3).map(item).collect();
            all[2] = bad;
            feed(&Items::from(all))
        };
        let why = |v: &Value| mismatch(&plan, v, ty);
        assert_eq!(
            why(&rows(Value::record(vec![
                Value::str("m2"),
                Value::str("two")
            ]))),
            "Feed.rows[2].count: a Number was declared, and \"two\" answered"
        );
        assert_eq!(
            why(&rows(Value::record(vec![Value::str("m2")]))),
            "Feed.rows[2]: 1 fields where the shape declares 2, from `count` on"
        );
    }
}

#[cfg(test)]
mod list_maximum_tests {
    use super::*;
    use exact_plan::builder::PlanBuilder;
    use std::{num::NonZeroU32, time::Instant};

    fn measure(list_count: usize, length: usize, bounded: bool, seed: bool) -> (usize, usize) {
        let mut builder = PlanBuilder::new(exact_kernel::SCHEMA_DIGEST, 1);
        let number = builder.primitive(TypeKind::Number);
        let max = bounded.then(|| NonZeroU32::new(length as u32).unwrap());
        let list = builder.list_with_maximum(number, max);
        let record = builder.record("Rows", &vec![("rows", list); list_count]);
        let plan = builder.finish().unwrap();
        let input = Value::record(
            (0..list_count)
                .map(|i| Value::list(vec![Value::Number(i as f64); length]))
                .collect(),
        );
        let mut admission = Conformed {
            repeat_list_walk: bounded && seed,
            compare_unbounded: !bounded && seed,
            ..Conformed::default()
        };
        let start = Instant::now();
        assert!(admission.conforms(&plan, &input, record));
        let counts = (admission.maxima_checked, admission.items_checked);
        eprintln!(
            "bounded={bounded}, {list_count} lists of {length}: {counts:?} in {:?}",
            start.elapsed()
        );
        counts
    }

    #[test]
    fn list_maximum_adds_one_comparison_per_visited_list() {
        for count in [1, 64] {
            for len in [8, 64] {
                assert_eq!(measure(count, len, true, false), (count, count * len));
            }
        }
    }

    #[test]
    #[should_panic(expected = "a second walk exceeds the admission bound")]
    fn list_maximum_second_walk_seed() {
        assert_eq!(
            measure(64, 8, true, true),
            (64, 512),
            "a second walk exceeds the admission bound"
        );
    }

    fn unbounded_law(lists: usize, items: usize, seed: bool) {
        assert_eq!(
            measure(lists, items, false, seed),
            (0, lists * items),
            "unbounded lists need no length comparison"
        );
    }

    #[test]
    fn list_maximum_unbounded_comparisons_are_zero() {
        for lists in [1, 64] {
            for items in [8, 64] {
                unbounded_law(lists, items, false);
            }
        }
    }

    #[test]
    #[should_panic(expected = "unbounded lists need no length comparison")]
    fn list_maximum_unbounded_comparison_seed() {
        unbounded_law(64, 8, true);
    }
}
