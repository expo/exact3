use std::collections::BTreeMap;

use crate::{Edit, Installation, Limits};

pub type Rows = BTreeMap<Vec<u8>, Vec<u8>>;

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Head {
    pub incarnation: u64,
    pub installation: Installation,
    pub last_saved: u64,
    pub frontier: u64,
    pub strict_frontier: u64,
    pub frontier_chain: [u8; 32],
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Kept {
    pub reason: u8,
    pub operation: Vec<u8>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Stored {
    pub head: Option<Head>,
    pub pending: BTreeMap<u64, Vec<u8>>,
    pub kept: BTreeMap<u64, Kept>,
    pub confirmed: Rows,
    pub position: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RowChanges {
    Edit(Vec<Edit>),
    Replace(Rows),
}

impl Default for RowChanges {
    fn default() -> Self {
        Self::Edit(Vec::new())
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Batch {
    pub strict: bool,
    pub head: Option<Head>,
    pub pending: BTreeMap<u64, Option<Vec<u8>>>,
    pub kept: BTreeMap<u64, Option<Kept>>,
    pub confirmed: RowChanges,
    pub position: Option<(u64, u64)>,
    pub device_only: Vec<Edit>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Inadmissible {
    Position {
        expected: u64,
        actual: u64,
        next: u64,
    },
    RelaxedDeviceEdits,
    RowsWithoutPosition,
    StrictFrontier,
    FrontierOrder,
    EntryLimit,
    RowLimit,
    MissingHeadOrPosition,
}

impl Inadmissible {
    pub fn rule(self) -> u8 {
        match self {
            Self::Position { .. } => 1,
            Self::RelaxedDeviceEdits => 2,
            Self::RowsWithoutPosition => 3,
            Self::StrictFrontier => 4,
            Self::FrontierOrder => 5,
            Self::EntryLimit => 6,
            Self::RowLimit => 7,
            Self::MissingHeadOrPosition => 8,
        }
    }
}

impl Stored {
    pub fn last_saved(&self) -> u64 {
        self.head.as_ref().map_or(0, |head| head.last_saved)
    }

    pub fn frontier(&self) -> u64 {
        self.head.as_ref().map_or(0, |head| head.frontier)
    }

    /// The head a strict batch must carry when it makes an earlier frontier durable.
    pub fn head_for_strict_batch(&self) -> Option<Head> {
        let head = self.head.as_ref()?;
        (head.strict_frontier != head.frontier).then(|| Head {
            strict_frontier: head.frontier,
            ..head.clone()
        })
    }

    /// Checks these rules in order before a port is asked to commit a batch.
    ///
    /// 1. A supplied position expects the current position and advances it.
    /// 2. Device-only edits require a strict batch.
    /// 3. A change to confirmed rows requires a position. Point edits use the last edit per key.
    /// 4. After a strict batch the strict frontier equals the frontier. After a relaxed batch
    ///    the strict frontier is unchanged. A missing head has frontier and strict frontier zero.
    /// 5. The resulting strict frontier is at most the frontier, which is at most last saved.
    /// 6. The resulting pending and kept entries together fit `limits.pending`.
    /// 7. The resulting confirmed rows fit `limits.rows`.
    /// 8. Any entry, row or positive position requires a head. Position zero has no rows.
    ///
    /// Work visits only batch records and looks up the keys they touch. A port may still
    /// refuse an admitted batch that exceeds its storage limits.
    pub fn admit(&self, batch: &Batch, limits: Limits) -> Result<(), Inadmissible> {
        use Inadmissible::*;

        if let Some((expected, next)) = batch.position {
            if expected != self.position || next <= expected {
                return Err(Position {
                    expected,
                    actual: self.position,
                    next,
                });
            }
        }
        if !batch.strict && !batch.device_only.is_empty() {
            return Err(RelaxedDeviceEdits);
        }
        let rows = if batch.position.is_none() {
            let (rows, changed) = self.rows_after(&batch.confirmed, true);
            if changed {
                return Err(RowsWithoutPosition);
            }
            Some(rows)
        } else {
            None
        };
        let head = batch.head.as_ref().or(self.head.as_ref());
        let (strict, frontier, last) =
            head.map_or((0, 0, 0), |h| (h.strict_frontier, h.frontier, h.last_saved));
        let required_strict = if batch.strict {
            frontier
        } else {
            self.head.as_ref().map_or(0, |h| h.strict_frontier)
        };
        if strict != required_strict {
            return Err(StrictFrontier);
        }
        if strict > frontier || frontier > last {
            return Err(FrontierOrder);
        }
        let entries =
            count_after(&self.pending, &batch.pending) + count_after(&self.kept, &batch.kept);
        if entries > usize::from(limits.pending) {
            return Err(EntryLimit);
        }
        let rows = rows.unwrap_or_else(|| self.rows_after(&batch.confirmed, false).0);
        if rows > usize::from(limits.rows) {
            return Err(RowLimit);
        }
        let position = batch.position.map_or(self.position, |(_, next)| next);
        if (head.is_none() && (entries != 0 || rows != 0 || position != 0))
            || (position == 0 && rows != 0)
        {
            return Err(MissingHeadOrPosition);
        }
        Ok(())
    }

    /// Folds the records carried by a batch. Call `admit` before committing it.
    pub fn apply(&self, batch: &Batch) -> Self {
        let mut next = self.clone();
        next.apply_in_place(batch);
        next
    }

    /// Folds the records carried by an admitted batch into the current form.
    /// The port applies device-only edits separately, in their supplied order.
    pub fn apply_in_place(&mut self, batch: &Batch) {
        if let Some(head) = &batch.head {
            self.head = Some(head.clone());
        }
        for (&number, operation) in &batch.pending {
            change(&mut self.pending, &number, operation);
        }
        for (&number, kept) in &batch.kept {
            change(&mut self.kept, &number, kept);
        }
        match &batch.confirmed {
            RowChanges::Edit(edits) => {
                for edit in edits {
                    change(&mut self.confirmed, &edit.key, &edit.value);
                }
            }
            RowChanges::Replace(rows) => self.confirmed = rows.clone(),
        }
        if let Some((_, position)) = batch.position {
            self.position = position;
        }
    }

    fn rows_after(&self, changes: &RowChanges, check_change: bool) -> (usize, bool) {
        let edits = match changes {
            RowChanges::Edit(edits) => edits,
            RowChanges::Replace(rows) => {
                return (rows.len(), check_change && rows != &self.confirmed);
            }
        };
        let mut count = self.confirmed.len();
        let mut changed = false;
        let mut visit = |key: &[u8], value: &Option<Vec<u8>>| {
            let before = self.confirmed.get(key);
            count = count + usize::from(value.is_some()) - usize::from(before.is_some());
            changed |= check_change && before != value.as_ref();
        };
        if edits.windows(2).all(|pair| pair[0].key < pair[1].key) {
            for edit in edits {
                visit(&edit.key, &edit.value);
            }
        } else {
            let mut last = BTreeMap::new();
            for edit in edits {
                last.insert(edit.key.as_slice(), &edit.value);
            }
            for (key, value) in last {
                visit(key, value);
            }
        }
        (count, changed)
    }
}

fn count_after<V>(map: &BTreeMap<u64, V>, changes: &BTreeMap<u64, Option<V>>) -> usize {
    changes.iter().fold(map.len(), |count, (key, value)| {
        count + usize::from(value.is_some()) - usize::from(map.contains_key(key))
    })
}

fn change<K: Ord + Clone, V: Clone>(map: &mut BTreeMap<K, V>, key: &K, value: &Option<V>) {
    match value {
        Some(value) => map.insert(key.clone(), value.clone()),
        None => map.remove(key),
    };
}
