use super::*;
use alloc::collections::{BTreeMap, BTreeSet, VecDeque};

impl Turn<'_> {
    /// Reconcile a complete snapshot of string-keyed rows at one mounted parent.
    pub fn replace_keyed(
        &mut self,
        parent: SlotId,
        rows: Vec<Vec<Scalar>>,
    ) -> Result<(), CoreFault> {
        let current = self.collection(parent).ok_or(CoreFault::InvalidPlan)?;
        let key = current.schema.key_field;
        let string_key = |fields: &[Scalar]| match fields.get(key) {
            Some(Scalar::Utf8(s)) => Ok(s.clone()),
            _ => Err(CoreFault::TypeMismatch),
        };
        // Each key's occurrences, in collection order: the nth wanted row with a key takes
        // its nth current occurrence, and occurrences beyond the wanted count are deleted.
        let mut old = BTreeMap::<_, VecDeque<_>>::new();
        for (index, id) in current.iter().enumerate() {
            let fields = current.row(id).ok_or(CoreFault::StaleBase)?.fields();
            old.entry(string_key(fields)?)
                .or_default()
                .push_back((index, id, fields));
        }
        let mut wanted = BTreeMap::<_, usize>::new();
        // Each current row's key is read once and each wanted row's twice.
        self.table_work().count(|c| {
            let current = old.values().map(VecDeque::len).sum::<usize>();
            c.keys_compared += (current + 2 * rows.len()) as u64
        });
        for row in &rows {
            *wanted.entry(string_key(row)?).or_default() += 1;
        }
        let mut retired = Vec::new();
        let mut remaining = BTreeSet::new();
        for (key, occurrences) in &mut old {
            let keep = wanted.get(key).copied().unwrap_or(0);
            for (position, id, _) in occurrences.drain(keep.min(occurrences.len())..) {
                retired.push((position, id));
            }
            remaining.extend(occurrences.iter().map(|(index, ..)| *index));
        }
        // Retirement follows the previous display order, also after rows have moved.
        retired.sort_unstable_by_key(|(position, _)| *position);
        let mut edits: Vec<_> = retired
            .into_iter()
            .map(|(_, id)| KeyedEdit::Delete(id))
            .collect();
        for (i, row) in rows.into_iter().enumerate() {
            let at = u32::try_from(i).map_err(|_| CoreFault::IntegerOverflow)?;
            let reused = old
                .get_mut(&string_key(&row)?)
                .and_then(VecDeque::pop_front);
            if let Some((before, id, fields)) = reused {
                if remaining.first() != Some(&before) {
                    edits.push(KeyedEdit::Move {
                        id,
                        dest_after_removal: at,
                    });
                }
                remaining.remove(&before);
                if fields != row {
                    edits.push(KeyedEdit::Update { id, fields: row });
                }
            } else {
                edits.push(KeyedEdit::Insert { at, fields: row });
            }
        }
        if edits.is_empty() {
            return Ok(());
        }
        let base = current.base();
        self.apply_keyed(KeyedReceipt { base, edits })
    }
}
