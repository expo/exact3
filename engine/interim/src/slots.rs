use super::*;
use crate::record::{KeptValue, KeptWrite};
use exact_plan::StrId;
use exact_runner::compare::same;

type SlotValue = (StrId, Value);

type SlotValues = Vec<SlotValue>;

#[derive(Default)]
pub(super) struct SlotSnapshot {
    sequence: Option<u64>,
    // Root slots in plan declaration order.
    values: SlotValues,
}

#[cfg(any(debug_assertions, exact_slot_tests))]
#[derive(Default)]
pub(super) struct Work {
    pub counts: std::cell::Cell<[usize; 2]>,
    pub uncached: bool,
    #[cfg(test)]
    pub ignore_reset: bool,
    #[cfg(test)]
    pub ignore_commit: bool,
    #[cfg(test)]
    pub keep_after_write_hook: bool,
    #[cfg(test)]
    pub eager_records: bool,
}

impl<S: Answering> Interim<S> {
    #[inline(never)]
    pub(super) fn refresh_slots(&mut self, _before: bool) -> Option<SlotValues> {
        let sequence = self.runner.as_ref().map(Runner::seq);
        let current = self.slot_snapshot.sequence == sequence;
        #[cfg(any(debug_assertions, exact_slot_tests))]
        let current = current && !self.slot_work.uncached;
        #[cfg(all(test, any(debug_assertions, exact_slot_tests)))]
        let current = current
            || (self.slot_work.ignore_reset && sequence.is_none())
            || (self.slot_work.ignore_commit && !_before);
        if current {
            return None;
        }
        let values = self.runner.as_ref().map_or_else(Vec::new, |runner| {
            self.plan
                .slots
                .iter()
                .filter_map(|slot| {
                    let value = runner.slot(self.plan.str(slot.name))?;
                    #[cfg(any(debug_assertions, exact_slot_tests))]
                    if self.slot_work.uncached {
                        let encoded = json(value);
                        self.slot_work.encoded(&self.at, &encoded);
                        std::hint::black_box(encoded);
                    }
                    Some((slot.name, value.clone()))
                })
                .collect()
        });
        self.slot_snapshot.sequence = sequence;
        Some(std::mem::replace(&mut self.slot_snapshot.values, values))
    }

    pub(super) fn slot_writes(
        &mut self,
        old_values: &mut Vec<Option<KeptValue>>,
    ) -> Vec<KeptWrite> {
        let assignments = self
            .runner
            .as_mut()
            .map(|runner| runner.take_assignment_writes())
            .unwrap_or_default();
        let Some(before) = self.refresh_slots(false) else {
            return Vec::new();
        };
        let mut journal = Journal {
            plan: &self.plan,
            at: &mut self.at,
            map: self.map.as_deref(),
            assignments: &assignments,
            #[cfg(any(debug_assertions, exact_slot_tests))]
            work: &self.slot_work,
        };
        let after = &self.slot_snapshot.values;
        let counts = self
            .runner
            .as_ref()
            .and_then(|r| r.data_ref().slot_encoding_counts());
        if let Some(counts) = counts {
            journal.writes(&before, after, old_values, |text| {
                count_encoding(counts, text)
            })
        } else {
            journal.writes(&before, after, old_values, |_| {})
        }
    }

    pub(super) fn recheck_slots_after_write(&mut self) {
        let recheck = S::CALLS;
        #[cfg(all(test, any(debug_assertions, exact_slot_tests)))]
        let recheck = recheck && !self.slot_work.keep_after_write_hook;
        if recheck {
            // A write hook can adopt a store snapshot without advancing the
            // sequence. The values go too: a runner taken before the next turn
            // also reads as no sequence, and its successor's boot must record
            // every slot.
            self.slot_snapshot = SlotSnapshot::default();
        }
    }

    #[doc(hidden)]
    pub fn take_slot_work(&self) -> [usize; 2] {
        let counts = self
            .runner
            .as_ref()
            .and_then(|r| r.data_ref().slot_encoding_counts());
        #[cfg(any(debug_assertions, exact_slot_tests))]
        let counts = counts.or(Some(&self.slot_work.counts));
        counts
            .expect("select a measured data source to count release slot encodings")
            .take()
    }

    #[cfg(any(debug_assertions, exact_slot_tests))]
    #[doc(hidden)]
    pub fn retained_slot_storage(&self) -> [usize; 3] {
        let values = &self.slot_snapshot.values;
        let heap = values.capacity().saturating_mul(size_of::<SlotValue>());
        [values.len(), 0, heap]
    }

    #[cfg(any(debug_assertions, exact_slot_tests))]
    #[doc(hidden)]
    pub fn seed_uncached_slots(&mut self) {
        self.slot_work.uncached = true;
    }
}

struct Journal<'a> {
    plan: &'a Plan,
    at: &'a mut Ledger,
    map: Option<&'a build::Sites>,
    assignments: &'a [(u64, u32, Value)],
    #[cfg(any(debug_assertions, exact_slot_tests))]
    work: &'a Work,
}

impl Journal<'_> {
    #[inline(never)]
    fn writes(
        &mut self,
        before: &[SlotValue],
        after: &[SlotValue],
        old_values: &mut Vec<Option<KeptValue>>,
        observe: impl Fn(&str),
    ) -> Vec<KeptWrite> {
        let mapped = self.map.is_some();
        #[cfg(all(test, any(debug_assertions, exact_slot_tests)))]
        let eager = self.work.eager_records;
        #[cfg(not(all(test, any(debug_assertions, exact_slot_tests))))]
        let eager = false;
        let mut writes = Vec::new();
        for (index, (name, current)) in after.iter().enumerate() {
            let prior = before.get(index).map(|(_, value)| value);
            if prior.is_some_and(|old| same(old, current)) {
                continue;
            }
            let old_text = prior
                .filter(|old| (eager && mapped) || !certainly_different(old, current))
                .map(|old| self.encode(old, &observe));
            let mut text = (old_text.is_some() || eager).then(|| self.encode(current, &observe));
            if old_text.is_some() && old_text == text {
                continue;
            }
            let slot = self.plan.str(*name);
            if mapped {
                old_values.push(prior.map(|old| kept_value(old, old_text)));
            }
            // The runner observes assignments in development builds.
            let source = if cfg!(debug_assertions) && mapped {
                self.assignments
                    .iter()
                    .rev()
                    .find(|(_, s, assigned)| {
                        self.plan.str(self.plan.slots[*s as usize].name) == slot
                            && (same(assigned, current)
                                || (prior.is_none_or(|old| !same(assigned, old))
                                    && self.encode(assigned, &observe)
                                        == *text
                                            .get_or_insert_with(|| self.encode(current, &observe))))
                    })
                    .and_then(|(pc, _, _)| self.map?.at(build::At::Write(*pc), &mut self.at.files))
            } else {
                None
            };
            writes.push(KeptWrite {
                source,
                slot: slot.into(),
                value: kept_value(current, text),
            });
        }
        writes
    }

    fn encode(&self, value: &Value, observe: &impl Fn(&str)) -> String {
        let encoded = json(value);
        observe(&encoded);
        #[cfg(any(debug_assertions, exact_slot_tests))]
        self.work.encoded(self.at, &encoded);
        encoded
    }
}

fn kept_value(value: &Value, text: Option<String>) -> KeptValue {
    match text {
        Some(text) => KeptValue::Text(text),
        None => KeptValue::Value(value.clone()),
    }
}

#[cfg(any(debug_assertions, exact_slot_tests))]
impl Work {
    pub(super) fn encoded(&self, _at: &Ledger, value: &str) {
        #[cfg(debug_assertions)]
        if _at.scroll_work.get()[3] != usize::MAX {
            layout::count(&_at.scroll_work, 3);
        }
        count_encoding(&self.counts, value);
    }
}

pub(super) fn count_encoding(counts: &std::cell::Cell<[usize; 2]>, value: &str) {
    let [encodings, bytes] = counts.get();
    counts.set([
        encodings.saturating_add(1),
        bytes.saturating_add(value.len()),
    ]);
}

// The untyped encoder writes every field in order, escapes text losslessly,
// and gives finite numbers round-tripping text. Some different kinds share JSON.
#[inline(never)]
pub(super) fn certainly_different(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::List(left), Value::List(right)) | (Value::Record(left), Value::Record(right)) => {
            left.len() != right.len()
                || (!same(a, b)
                    && left
                        .iter()
                        .zip(right.iter())
                        .any(|(a, b)| certainly_different(a, b)))
        }
        // The encoder writes a present option as its content.
        (Value::Option(Some(a)), Value::Option(Some(b))) => certainly_different(a, b),
        (Value::Option(None), Value::Option(Some(value)))
        | (Value::Option(Some(value)), Value::Option(None)) => certainly_not_null(value),
        (Value::Number(a), Value::Number(b)) => a.is_finite() && b.is_finite() && a != b,
        (Value::Bool(a), Value::Bool(b)) => a != b,
        (exact_plan::str_value!(), exact_plan::str_value!()) => a != b,
        _ => false,
    }
}

fn certainly_not_null(value: &Value) -> bool {
    match value {
        Value::Number(n) | Value::Float(n) => n.is_finite(),
        Value::Int(_)
        | Value::Bool(_)
        | exact_plan::str_value!()
        | Value::List(_)
        | Value::Record(_) => true,
        Value::Unit | Value::Option(_) => false,
    }
}
