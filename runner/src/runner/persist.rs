//! Persisted state (LLP 1116 D5): `state … persist` kept across launches.
//!
//! The value lives in the store (LLP 1018) under `exact.state.<name>`, a
//! runner-owned name beside the kept answers, as JSON text: a number as
//! JSON's (non-finite ones as `"NaN"`, `"Infinity"`, `"-Infinity"`), a
//! string, a bool, an option as `null` or its value, a list as an array.
//! At boot a stored value that decodes to the slot's type replaces the
//! initializer's; anything else keeps it and is journaled. After every
//! commit that stands — the boot's too — changed values within the limit
//! are kept. An oversized value leaves the store intact and is journaled
//! only when it changes.

use super::*;
use exact_plan::{TypeKind, TypesId};

#[cfg(feature = "observe")]
pub use exact_plan_observe::decode_observed;
pub(crate) use exact_plan_observe::decode_string;
#[cfg(feature = "state-schema")]
pub use exact_plan_observe::state_schema;
pub use exact_plan_observe::{decode, encode, PERSIST_LIMIT};

/// The store's name for persisted state `name`.
pub(crate) fn state_name(name: &str) -> String {
    let mut key = String::from(Store::STATE);
    key.push_str(name);
    key
}

impl<D: DataSource> Runner<D> {
    /// Slot `i`'s boot value: the store's, when slot `i` is persisted and the
    /// stored text decodes to its type; else `v`, the initializer's.
    pub(super) fn restore_persisted(&mut self, i: usize, v: Value) -> Value {
        let row = &self.plan.slots[i];
        if !row.persist {
            return v;
        }
        let name = self.plan.str(row.name);
        let Some(text) = self.store.kept(&state_name(name)) else {
            return v;
        };
        let stored = (text.len() <= PERSIST_LIMIT)
            .then(|| decode(&self.plan, row.ty, text))
            .flatten()
            .filter(|stored| stored.conforms(&self.plan, row.ty));
        match stored {
            Some(stored) => stored,
            None => {
                let line = format!(
                    "persisted state {name}: the stored value does not fit {}: the initial value stands",
                    type_name(&self.plan, row.ty)
                );
                self.log(line);
                v
            }
        }
    }

    /// After a commit stands, keep changed persisted values and report
    /// oversized ones once until they change.
    pub(super) fn persist_slots(&mut self) {
        for i in 0..self.plan.slots.len() {
            if !self.plan.slots[i].persist {
                continue;
            }
            let mut text = String::new();
            encode(&self.slots[i], &mut text);
            let name = self.plan.str(self.plan.slots[i].name);
            if text.len() > PERSIST_LIMIT {
                if self.persist_oversized.get(&i) == Some(&text) {
                    continue;
                }
                let line = format!(
                    "persisted state {name}: {} bytes is over the {PERSIST_LIMIT} a persisted \
                     value may hold: not kept (the store keeps its last value)",
                    text.len()
                );
                self.persist_oversized.insert(i, text);
                self.log(line);
                continue;
            }
            self.persist_oversized.remove(&i);
            let key = state_name(name);
            if self.store.kept(&key) == Some(text.as_bytes()) {
                continue;
            }
            self.store.keep(&key, text.into_bytes());
        }
    }

    /// [`Runner::persist_slots`] at boot, journaled.
    pub(super) fn persist_boot(&mut self) {
        let since = self.store.writes().len();
        self.persist_slots();
        self.log_store_writes(since);
    }

    /// What the store keeps for persisted state `name`, decoded: `None` when
    /// `name` is not a persisted root slot, or nothing decodable is kept.
    pub fn persisted(&self, name: &str) -> Option<Value> {
        let row = self
            .plan
            .slots
            .iter()
            .find(|s| s.persist && self.plan.str(s.name) == name)?;
        decode(&self.plan, row.ty, self.store.kept(&state_name(name))?)
    }
}

/// A type as the journal names it.
fn type_name(plan: &Plan, ty: TypesId) -> String {
    let t = plan.type_(ty);
    let elem = || t.elem.map(|e| type_name(plan, e)).unwrap_or_default();
    match t.kind {
        TypeKind::Number => "number".into(),
        TypeKind::String if t.fields.is_empty() => "string".into(),
        // An enum's members are its string type's fields.
        TypeKind::String => {
            let members: Vec<String> = (t.fields.iter())
                .map(|f| format!("{:?}", plan.str(plan.field(f).name)))
                .collect();
            format!("enum<{}>", members.join(", "))
        }
        TypeKind::Bool => "bool".into(),
        TypeKind::Option => format!("option<{}>", elem()),
        TypeKind::List => match plan.list_maximum(ty) {
            Some(maximum) => format!("{}[{maximum}]", elem()),
            None => format!("{}[]", elem()),
        },
        _ => "value of its type".into(),
    }
}
