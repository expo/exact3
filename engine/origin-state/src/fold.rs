//! The fold (LLP 1172.026.006 §5): the presented run is the committed window with every
//! admitted edit's points applied in admission order, points in statement order.
//!
//! A row's identity is its object. The base keeps its rows' objects across windows and
//! each point carries the row it captured, so a run folded again shares every unchanged
//! row with the run before it, and the keyed region keys and binds only the rows that
//! entered or changed. An ascending key run finds a point by binary search.
//!
//! The projected fold is a separate link target.
use super::{ProjectedOrderLinks, RowKey, MAX_WINDOW};
use exact_core_eval::{equivalent, same};
use exact_plan::{Items, Value};
use std::cell::RefCell;
use std::cmp::Ordering;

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

/// The base plus admitted points. A projected run keeps rows that edits or a larger
/// viewport can reveal, while `shown` limits publication to the known prefix.
#[derive(Clone, Default)]
pub(super) struct Run {
    pub rows: Vec<Value>,
    frontier: Frontier,
}

const _: () =
    assert!(std::mem::size_of::<Run>() <= std::mem::size_of::<(Vec<Value>, Option<String>)>());

#[derive(Clone, Default)]
enum Frontier {
    #[default]
    Open,
    Key(Box<str>),
    Projected {
        cutoff: Option<Items>,
        known: usize,
    },
}

impl Run {
    pub(super) fn whole(rows: Vec<Value>) -> Self {
        Self {
            rows,
            ..Self::default()
        }
    }

    #[inline]
    pub fn end(&self) -> Option<&str> {
        match &self.frontier {
            Frontier::Key(end) => Some(end),
            _ => None,
        }
    }

    #[inline]
    pub fn row_references(&self) -> usize {
        self.rows.len()
            + usize::from(matches!(
                &self.frontier,
                Frontier::Projected {
                    cutoff: Some(_),
                    ..
                }
            ))
    }

    /// The rows the list presents at `limit`.
    #[inline]
    pub fn shown(&self, limit: usize) -> &[Value] {
        let known = match &self.frontier {
            Frontier::Projected { known, .. } => *known,
            _ => self.rows.len(),
        };
        &self.rows[..known.min(limit)]
    }
}

/// Work and visible changes from applying points.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) struct Moved {
    pub probes: usize,
    pub copied: usize,
    pub shifts: usize,
    pub entering: usize,
    pub changed: usize,
    pub leaving: usize,
}

impl Moved {
    #[inline]
    fn shift(&mut self, n: usize) {
        if cfg!(any(test, debug_assertions)) {
            self.shifts += n;
        }
    }
}

impl std::ops::AddAssign for Moved {
    #[inline]
    fn add_assign(&mut self, other: Moved) {
        self.probes += other.probes;
        self.copied += other.copied;
        self.shifts += other.shifts;
        self.entering += other.entering;
        self.changed += other.changed;
        self.leaving += other.leaving;
    }
}

#[derive(Clone, Copy)]
pub(super) struct Order {
    pub index: usize,
    pub descending: bool,
}

impl Order {
    #[inline]
    pub fn position<'a>(self, row: &'a Value, key: usize) -> Option<(RowKey<'a>, &'a str)> {
        let Value::Record(fields) = row else {
            return None;
        };
        self.field_position(fields, key)
    }

    #[inline]
    fn field_position<'a>(self, fields: &'a [Value], key: usize) -> Option<(RowKey<'a>, &'a str)> {
        let key = fields.get(key)?.as_str()?;
        let value = RowKey::from_value(fields.get(self.index)?)?;
        (!matches!(value, RowKey::Number(n) if !n.is_finite())).then_some((value, key))
    }

    #[inline]
    pub fn compare(self, a: (RowKey<'_>, &str), b: (RowKey<'_>, &str)) -> Ordering {
        let field = a.0.partial_cmp(&b.0).expect("order values are finite");
        let field = if self.descending {
            field.reverse()
        } else {
            field
        };
        field.then_with(|| a.1.cmp(b.1))
    }

    #[inline]
    fn checked_position(self, row: &Value, key: usize) -> (RowKey<'_>, &str) {
        self.position(row, key).expect("a checked order field")
    }
}

/// Where a row holds its key and order field, and how many rows the list presents.
#[derive(Clone, Copy)]
pub(super) struct Shape {
    pub key: usize,
    pub limit: usize,
    pub projected: Option<(Order, &'static ProjectedOrderLinks)>,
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
        let frontier = if rows.len() >= asked {
            Frontier::Key(rows.last().map_or("", |row| self.key_of(row)).into())
        } else {
            Frontier::Open
        };
        Run { rows, frontier }
    }

    /// The frontier of `run` after its rows changed in place, as [`Shape::base`] sets it.
    pub fn reframe(self, run: &mut Run, asked: usize) {
        run.frontier = if run.rows.len() >= asked {
            Frontier::Key(run.rows.last().map_or("", |row| self.key_of(row)).into())
        } else {
            Frontier::Open
        };
    }

    #[inline(never)]
    pub(super) fn projected_base(rows: Vec<Value>, asked: usize) -> Run {
        let cutoff = rows.last().filter(|_| rows.len() >= asked).map(|row| {
            let Value::Record(fields) = row else {
                unreachable!("a projected base contains checked rows")
            };
            fields.clone()
        });
        let frontier = Frontier::Projected {
            cutoff,
            known: rows.len(),
        };
        Run { rows, frontier }
    }

    /// Apply `steps` to `run` in order, untrimmed. An add inserts at its key's place, a put
    /// replaces the row with its key, a set changes that row's named fields and a remove
    /// takes it out. An add of a present key, a put, set or remove of an absent key, and an
    /// add past the base's last key when rows past it may exist show nothing: the port
    /// answers them. An add at or before the base's last key is on known ground and shows.
    #[inline]
    pub fn apply(self, run: &mut Run, steps: &[Step]) -> Moved {
        if let Some((order, links)) = self.projected {
            return (links.fold)(self, run, steps, order);
        }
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
            let known = run.end().is_none_or(|end| key <= end);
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

    #[inline(never)]
    pub(super) fn apply_projected(self, run: &mut Run, steps: &[Step], order: Order) -> Moved {
        let mut moved = Moved::default();
        for step in steps {
            let key = match step {
                Step::Add(row) | Step::Put(row) => self.key_of(row),
                Step::Set(key, ..) | Step::Remove(key) => key,
            };
            let from = run.rows.iter().position(|row| {
                moved.probes += 1;
                self.key_of(row) == key
            });
            let next = match (step, from) {
                (Step::Add(row), None) | (Step::Put(row), _) => Some(row.clone()),
                (Step::Set(_, fields, made), Some(at)) => {
                    let row = made.merged(&run.rows[at], fields);
                    if same(&row, &run.rows[at]) {
                        moved.copied += 1;
                        continue;
                    }
                    Some(row)
                }
                (Step::Remove(_), Some(_)) => None,
                _ => continue,
            };
            let before = run.shown(self.limit).len();
            let to = self.place_projected(run, from, next, order, &mut moved);
            let after = run.shown(self.limit).len();
            let was_shown = from.is_some_and(|at| at < before);
            let is_shown = to.is_some_and(|at| at < after);
            moved.changed += usize::from(was_shown && is_shown);
            if was_shown != is_shown {
                moved.entering += usize::from(is_shown || before == after);
                moved.leaving += usize::from(was_shown || before == after);
            }
        }
        moved
    }

    /// Keep a sorted prefix big enough for any viewport and an unordered tail. A
    /// point shifts at most `MAX_WINDOW - 1` prefix references. A promotion can move
    /// two additional retained references: the promoted row and the tail's last row.
    fn place_projected(
        self,
        run: &mut Run,
        from: Option<usize>,
        mut next: Option<Value>,
        order: Order,
        moved: &mut Moved,
    ) -> Option<usize> {
        let Frontier::Projected { known, cutoff } = &mut run.frontier else {
            unreachable!("projected points require a projected base");
        };
        let rows = &mut run.rows;
        let visible = from.filter(|&at| at < *known);
        let mut tail = from.filter(|&at| at >= *known);
        let compare = |a: &Value, b: &Value| {
            order.compare(
                order.checked_position(a, self.key),
                order.checked_position(b, self.key),
            )
        };
        let end = cutoff.as_ref().map(|end| {
            order
                .field_position(end, self.key)
                .expect("a checked order cutoff")
        });
        let within = |row, moved: &mut Moved| {
            end.is_none_or(|end| {
                moved.probes += 1;
                !order
                    .compare(order.checked_position(row, self.key), end)
                    .is_gt()
            })
        };
        moved.copied += usize::from(next.is_some());
        let mut to = next.as_ref().filter(|row| within(row, moved)).map(|row| {
            let place = rows[..*known].partition_point(|other| {
                moved.probes += 1;
                compare(other, row).is_lt()
            });
            place - usize::from(visible.is_some_and(|at| at < place))
        });
        let mut shown = to.filter(|&at| at < MAX_WINDOW);
        if let Some(from) = visible {
            // If the prefix was full, its final slot can belong to a row in the tail.
            if *known == MAX_WINDOW && shown.is_none_or(|at| at == MAX_WINDOW - 1) {
                let mut best = to.and_then(|_| next.as_ref());
                let mut promote = None;
                for (offset, candidate) in rows[*known..].iter().enumerate() {
                    moved.probes += 1;
                    if best.is_none_or(|best| compare(candidate, best).is_lt())
                        && within(candidate, moved)
                    {
                        best = Some(candidate);
                        promote = Some(*known + offset);
                    }
                }
                if let Some(at) = promote {
                    let promoted = rows.swap_remove(at);
                    moved.shift(1 + usize::from(at < rows.len()));
                    rows.extend(next.replace(promoted));
                    to = None;
                    shown = Some(MAX_WINDOW - 1);
                }
            }
            if let Some(at) = shown {
                rows[from] = next.take().expect("a placed row");
                if from < at {
                    rows[from..=at].rotate_left(1);
                } else if at < from {
                    rows[at..=from].rotate_right(1);
                }
                moved.shift(from.abs_diff(at));
            } else {
                rows[from..*known].rotate_left(1);
                moved.shift(*known - from - 1);
                *known -= 1;
                tail = Some(*known);
            }
        } else if let Some(at) = shown {
            let slot = (*known).min(MAX_WINDOW - 1);
            let row = next.take().expect("a placed row");
            if let Some(from) = tail {
                rows[from] = row;
                rows.swap(slot, from);
                moved.shift(usize::from(slot != from));
            } else if slot < rows.len() {
                let displaced = std::mem::replace(&mut rows[slot], row);
                rows.push(displaced);
                moved.shift(1);
            } else {
                rows.push(row);
            }
            *known = (*known + 1).min(MAX_WINDOW);
            rows[at..*known].rotate_right(1);
            moved.shift(*known - at - 1);
        }
        if shown.is_none() {
            match (tail, next) {
                (Some(at), Some(row)) => rows[at] = row,
                (None, Some(row)) => rows.push(row),
                (Some(at), None) => {
                    moved.shift(usize::from(at + 1 < rows.len()));
                    rows.swap_remove(at);
                }
                (None, None) => {}
            }
        }
        // A promotion fills the prefix with a different identity.
        shown.filter(|_| to.is_some())
    }

    /// The run `base` presents with `edits` folded over it, in order, untrimmed.
    #[inline]
    pub fn fold<'e>(self, base: &Run, edits: impl IntoIterator<Item = &'e [Step]>) -> (Run, Moved) {
        let mut run = base.clone();
        let mut moved = Moved {
            copied: base.row_references(),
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
