//! The fold (LLP 1172.026.006 §5): the presented run is the committed window with every
//! admitted edit's points applied in admission order, points in statement order.
//!
//! A row's identity is its object. The base keeps its rows' objects across windows and
//! each point carries the row it captured, so a run folded again shares every unchanged
//! row with the run before it, and the keyed region keys and binds only the rows that
//! entered or changed. A point finds its key's place by binary search over the run.
//!
//! Every function here is `#[inline]`, as the rest of the module's non-generic code is, so
//! a product with no collection compiles none of it.
use crate::compare::{equivalent, same};
use exact_plan::Value;
use std::cell::RefCell;

/// One point as the fold applies it. A row carries its key at the declared key field.
#[derive(Clone)]
pub(super) enum Step {
    Add(Value),
    Put(Value),
    /// The row's key and its named fields as `(place, value)`: a place in the row, never
    /// a field's number in the port's descriptor; and the row it last made.
    Set(String, Vec<(u32, Value)>, Made),
    Remove(String),
}

/// `row` with a set's `(place, value)` pairs at their places in the row; the others stay.
/// When every named field already holds an equivalent value, `row` itself: a set that
/// changes nothing keeps the row's object, as an unchanged row keeps it across windows.
/// The fold indexes by place and assumes the point was checked at capture (ascending,
/// distinct places of the shape's fields, never the key's), as an add's or put's row is.
#[inline]
pub(super) fn merged(row: &Value, fields: &[(u32, Value)]) -> Value {
    let Value::Record(items) = row else {
        unreachable!("a row reaches the fold checked")
    };
    let held = |(place, value): &(u32, Value)| equivalent(&items[*place as usize], value);
    if fields.iter().all(held) {
        return row.clone();
    }
    let mut items = items.to_vec();
    for (place, value) in fields {
        items[*place as usize] = value.clone();
    }
    Value::record(items)
}

/// The row a set last made and the row object it made it from. A fold that meets the same
/// object again takes the same row, so a set's row keeps its object when the edits are
/// folded again and the row it names did not change (an unrelated edit refused).
#[derive(Clone, Default)]
pub(super) struct Made(RefCell<Option<(Value, Value)>>);

impl Made {
    #[inline]
    pub(super) fn merged(&self, row: &Value, fields: &[(u32, Value)]) -> Value {
        let mut made = self.0.borrow_mut();
        if let Some((_, set)) = made.as_ref().filter(|(from, _)| same(from, row)) {
            return set.clone();
        }
        let set = merged(row, fields);
        *made = Some((row.clone(), set.clone()));
        set
    }
}

/// A run: the base's rows with every admitted edit's points applied, untrimmed, in
/// strictly ascending key order, and the base's last key when rows past it may exist
/// (`end`: the base's read filled its limit). The list presents its first `limit` rows
/// ([`Run::shown`]), taken when it is presented and again when the limit changes, so no
/// row the fold knows is lost to a trim.
#[derive(Clone, Default)]
pub(super) struct Run {
    pub rows: Vec<Value>,
    pub end: Option<String>,
}

impl Run {
    /// The rows the list presents at `limit`.
    #[inline]
    pub fn shown(&self, limit: usize) -> &[Value] {
        &self.rows[..self.rows.len().min(limit)]
    }
}

/// What applying points did: the rows a binary search read (`probes`), the row references
/// copied, and the rows that entered, changed and left the presented rows.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) struct Moved {
    pub probes: usize,
    pub copied: usize,
    pub entering: usize,
    pub changed: usize,
    pub leaving: usize,
}

impl std::ops::AddAssign for Moved {
    #[inline]
    fn add_assign(&mut self, other: Moved) {
        self.probes += other.probes;
        self.copied += other.copied;
        self.entering += other.entering;
        self.changed += other.changed;
        self.leaving += other.leaving;
    }
}

/// Where a row holds its key, and how many rows the list presents.
#[derive(Clone, Copy)]
pub(super) struct Shape {
    pub key: usize,
    pub limit: usize,
}

impl Shape {
    /// A row's key. Rows reach the fold checked (at capture, or by the door's check of a
    /// window's ascending keys), so every row has one.
    #[inline]
    pub fn key_of(self, row: &Value) -> &str {
        match row {
            Value::Record(fields) => fields.get(self.key).and_then(Value::as_str),
            _ => None,
        }
        .unwrap_or_default()
    }

    /// The run a read of `asked` rows presents: rows past its last may exist when it
    /// filled what it asked for.
    #[inline]
    pub fn base(self, rows: Vec<Value>, asked: usize) -> Run {
        let end = (rows.len() >= asked)
            .then(|| rows.last().map_or("", |row| self.key_of(row)).to_owned());
        Run { rows, end }
    }

    /// Apply `steps` to `run` in order, untrimmed. An add inserts at its key's place, a put
    /// replaces the row with its key, a set changes that row's named fields and a remove
    /// takes it out. An add of a present key, a put, set or remove of an absent key, and an
    /// add past the base's last key when rows past it may exist show nothing: the port
    /// answers them. An add at or before the base's last key is on known ground and shows.
    #[inline]
    pub fn apply(self, run: &mut Run, steps: &[Step]) -> Moved {
        let mut moved = Moved::default();
        for step in steps {
            let key = match step {
                Step::Add(row) | Step::Put(row) => self.key_of(row),
                Step::Set(key, ..) | Step::Remove(key) => key,
            };
            let place = run.rows.binary_search_by(|row| {
                moved.probes += 1;
                self.key_of(row).cmp(key)
            });
            let known = run.end.as_deref().is_none_or(|end| key <= end);
            match (step, place) {
                (Step::Add(row), Err(at)) if known => {
                    run.rows.insert(at, row.clone());
                    moved.copied += 1;
                    if at < self.limit {
                        moved.entering += 1;
                        moved.leaving += usize::from(run.rows.len() > self.limit);
                    }
                }
                (Step::Put(row), Ok(at)) => {
                    run.rows[at] = row.clone();
                    moved.copied += 1;
                    moved.changed += usize::from(at < self.limit);
                }
                (Step::Set(_, fields, made), Ok(at)) => {
                    let set = made.merged(&run.rows[at], fields);
                    moved.copied += 1;
                    if !same(&set, &run.rows[at]) {
                        run.rows[at] = set;
                        moved.changed += usize::from(at < self.limit);
                    }
                }
                (Step::Remove(_), Ok(at)) => {
                    run.rows.remove(at);
                    if at < self.limit {
                        moved.leaving += 1;
                        moved.entering += usize::from(run.rows.len() >= self.limit);
                    }
                }
                _ => {}
            }
        }
        moved
    }

    /// The run `base` presents with `edits` folded over it, in order, untrimmed.
    #[inline]
    pub fn fold<'e>(self, base: &Run, edits: impl IntoIterator<Item = &'e [Step]>) -> (Run, Moved) {
        let mut run = base.clone();
        let mut moved = Moved {
            copied: base.rows.len(),
            ..Moved::default()
        };
        for steps in edits {
            moved += self.apply(&mut run, steps);
        }
        (run, moved)
    }
}

#[cfg(test)]
#[path = "fold_tests.rs"]
mod tests;
