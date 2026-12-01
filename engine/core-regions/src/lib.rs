//! Contract text rows at a keyed scene parent.
#![forbid(unsafe_code)]
pub mod template;
use exact_core_eval::{Scope, Step, Trap};
use exact_plan::{Plan, Value};
struct Region {
    subject: Vec<Step>,
    key: Option<Vec<Step>>,
}
pub use exact_core::keyed::text::{attach, find, role, views};
pub type Row = exact_core::keyed::text::Row<Value>;
use exact_core::{layout_seam::Constraints, CoreFault, SlotId, Turn};
pub fn mount(turn: &mut Turn<'_>, space: Constraints, rows: Vec<Row>) -> Result<SlotId, CoreFault> {
    exact_core::keyed::text::mount(turn, space, rows, Value::text)
}
pub fn reconcile(turn: &mut Turn<'_>, parent: SlotId, rows: Vec<Row>) -> Result<(), CoreFault> {
    exact_core::keyed::text::reconcile(turn, parent, rows, Value::text)
}
use exact_core_eval::run;
use exact_plan::{Opcode, SlotsId};
use std::collections::BTreeMap;

pub(crate) struct Item<'a> {
    region: Option<u32>,
    value: Option<&'a Value>,
    index: Option<usize>,
    outer: &'a mut dyn Scope,
    context: exact_core::keyed::instances::Context<Value>,
    initializing: BTreeMap<u32, Value>,
}
impl Scope for Item<'_> {
    fn slot(&mut self, id: SlotsId, pc: usize) -> Result<Value, Trap> {
        if let Some(v) = self.initializing.get(&id.0) {
            return Ok(v.clone());
        }
        if let Some((_, v)) = self.context.owner_slot(id.0) {
            return Ok(v.clone());
        }
        self.outer.slot(id, pc)
    }
    fn derive(&mut self, id: u32, pc: usize) -> Result<Value, Trap> {
        self.outer.derive(id, pc)
    }
    fn resource(
        &mut self,
        index: u32,
        part: exact_core_eval::ResourcePart,
        pc: usize,
    ) -> Result<Value, Trap> {
        self.outer.resource(index, part, pc)
    }
    fn mutation(&mut self, index: usize, failed: bool, pc: usize) -> Result<Value, Trap> {
        self.outer.mutation(index, failed, pc)
    }
    fn resource_failure(&mut self, index: usize, pc: usize) -> Result<Value, Trap> {
        self.outer.resource_failure(index, pc)
    }
    fn mutation_failure(&mut self, index: usize, pc: usize) -> Result<Value, Trap> {
        self.outer.mutation_failure(index, pc)
    }
    fn executable(&self, id: u32) -> Option<std::rc::Rc<[Step]>> {
        self.outer.executable(id)
    }
    fn cut(&self, region: Option<u32>) -> Option<u16> {
        if region.is_some() && self.region == region {
            Some(0)
        } else {
            self.outer.cut(region)?.checked_add(1)
        }
    }
    fn clock(&mut self) -> Option<f64> {
        self.outer.clock()
    }
    fn routes(&self) -> Option<&exact_core_eval::routes::Routes> {
        self.outer.routes()
    }
    fn refuse(&mut self, intent: &str, message: &str) {
        self.outer.refuse(intent, message)
    }
    fn bound(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        if depth == 0 {
            self.value
                .filter(|_| self.index.is_none())
                .cloned()
                .ok_or(Trap::BadScope { pc, depth })
        } else {
            self.outer.bound(depth - 1, pc)
        }
    }
    fn item(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        if depth == 0 {
            self.value
                .filter(|_| self.index.is_some())
                .cloned()
                .ok_or(Trap::BadScope { pc, depth })
        } else {
            self.outer.item(depth - 1, pc)
        }
    }
    fn reads(&mut self) -> Option<&mut std::collections::BTreeSet<usize>> {
        self.outer.reads()
    }
    fn index(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        if depth == 0 {
            self.index
                .map(|i| Value::Number(i as f64))
                .ok_or(Trap::BadScope { pc, depth })
        } else {
            self.outer.index(depth - 1, pc)
        }
    }
}
/// The bytes every row of one candidate materializes, together.
struct Budget(usize);
impl Budget {
    fn charge(&mut self, bytes: usize, body: &[Step]) -> Result<(), Trap> {
        self.0 = self.0.saturating_add(bytes);
        if self.0 > exact_plan::strings::MAX_STRING {
            return Err(Trap::ValueTooLarge {
                pc: body.last().map_or(0, |s| s.pc),
            });
        }
        Ok(())
    }
}
/// A text or test-id binding the reference refuses is unset, not a failure.
fn text(
    body: &[Step],
    plan: &Plan,
    scope: &mut dyn Scope,
    budget: &mut Budget,
) -> Result<Option<Value>, Trap> {
    let value = match run(body, plan, scope) {
        Err(e) if e.refused() => return Ok(None),
        value => value?,
    };
    if !value.is_str() {
        return Err(Trap::TypeMismatch {
            pc: body.last().map_or(0, |s| s.pc),
            op: Opcode::Return,
        });
    }
    budget.charge(value.text_len(), body)?;
    Ok(Some(value))
}
impl Region {
    fn visit(
        &self,
        p: &Plan,
        scope: &mut dyn Scope,
        region: u32,
        budget: &mut Budget,
        mut emit: impl FnMut(usize, String, &mut Item<'_>, &mut Budget) -> Result<(), Trap>,
    ) -> Result<(), Trap> {
        let subject = run(&self.subject, p, scope)?;
        let mismatch = Trap::TypeMismatch {
            pc: self.subject.last().map_or(0, |s| s.pc),
            op: Opcode::Return,
        };
        let Some(key) = &self.key else {
            let (branch, value) = match p.regions[region as usize].kind {
                exact_plan::RegionKind::Match => match &subject {
                    Value::Option(some) => (usize::from(some.is_none()), some.as_deref()),
                    _ => return Err(mismatch),
                },
                _ => (usize::from(!subject.as_bool().ok_or(mismatch)?), None),
            };
            return emit(
                branch,
                branch.to_string(),
                &mut Item {
                    region: Some(region),
                    value,
                    index: None,
                    outer: scope,
                    context: Default::default(),
                    initializing: BTreeMap::new(),
                },
                budget,
            );
        };
        let Value::List(items) = subject else {
            return Err(mismatch);
        };
        let mut repeats = BTreeMap::new();
        for (index, value) in items.iter().enumerate() {
            let mut frame = Item {
                region: Some(region),
                value: Some(value),
                index: Some(index),
                outer: scope,
                context: Default::default(),
                initializing: BTreeMap::new(),
            };
            let (identity, _) = self.identity(key, p, &mut frame, &mut repeats, budget)?;
            emit(0, identity, &mut frame, budget)?;
        }
        Ok(())
    }
    /// An item's identity among the region's keys: its typed key, numbered from its second
    /// occurrence on, with the bytes the key charges.
    fn identity(
        &self,
        key: &[Step],
        p: &Plan,
        frame: &mut Item<'_>,
        repeats: &mut BTreeMap<String, usize>,
        budget: &mut Budget,
    ) -> Result<(String, usize), Trap> {
        let (raw, bytes) = self.raw(key, p, frame, budget)?;
        Ok((numbered(typed(key, raw)?, repeats), bytes))
    }
    /// An item's key, with the bytes it charges.
    fn raw(
        &self,
        key: &[Step],
        p: &Plan,
        frame: &mut Item<'_>,
        budget: &mut Budget,
    ) -> Result<(Value, usize), Trap> {
        let raw = run(key, p, frame)?;
        let bytes = raw.text_len().saturating_add(24);
        budget.charge(bytes, key)?;
        Ok((raw, bytes))
    }
    /// Each item of a keyed region with its identity, its key and the key's bytes,
    /// charged to one budget as a whole render charges them. While `kept` names the
    /// identity an earlier render gave the same key at the same index, that identity is the
    /// item's and no count of repeated keys is kept.
    fn keys(
        &self,
        p: &Plan,
        scope: &mut dyn Scope,
        region: Option<u32>,
        kept: &dyn Fn(usize, &Value) -> Option<String>,
        mut each: impl FnMut(String, Value, &Value, usize) -> Result<(), Trap>,
    ) -> Result<(), Trap> {
        let subject = run(&self.subject, p, scope)?;
        let mismatch = Trap::TypeMismatch {
            pc: self.subject.last().map_or(0, |s| s.pc),
            op: Opcode::Return,
        };
        let (Value::List(items), Some(key)) = (subject, &self.key) else {
            return Err(mismatch);
        };
        // The typed keys of the items before the first that differs from the kept order.
        let mut repeats: Option<BTreeMap<String, usize>> = None;
        let mut earlier = Vec::new();
        let mut budget = Budget(0);
        for (index, value) in items.iter().enumerate() {
            let mut frame = Item {
                region,
                value: Some(value),
                index: Some(index),
                outer: scope,
                context: Default::default(),
                initializing: BTreeMap::new(),
            };
            let (raw, bytes) = self.raw(key, p, &mut frame, &mut budget)?;
            let identity = match &mut repeats {
                None => match kept(index, &raw) {
                    Some(identity) => {
                        earlier.push(identity.clone());
                        identity
                    }
                    None => {
                        let counts = std::mem::take(&mut earlier).into_iter().map(|t| (t, 1));
                        numbered(typed(key, raw.clone())?, repeats.insert(counts.collect()))
                    }
                },
                Some(repeats) => numbered(typed(key, raw.clone())?, repeats),
            };
            each(identity, raw, value, bytes)?;
        }
        Ok(())
    }
}

/// A key's typed text: its kind and its value.
fn typed(key: &[Step], raw: Value) -> Result<String, Trap> {
    Ok(match raw {
        Value::Number(n) if n.is_finite() => {
            format!("n:{}", exact_num::Shortest(if n == 0. { 0. } else { n }))
        }
        Value::Bool(b) => format!("b:{b}"),
        v if v.is_str() => format!("s:{}", v.text()),
        Value::Number(_) => {
            return Err(Trap::NonFiniteKey {
                pc: key.last().map_or(0, |s| s.pc),
            })
        }
        _ => {
            return Err(Trap::TypeMismatch {
                pc: key.last().map_or(0, |s| s.pc),
                op: Opcode::Return,
            })
        }
    })
}

/// A typed key's identity: itself at its first occurrence, numbered after.
fn numbered(text: String, repeats: &mut BTreeMap<String, usize>) -> String {
    let occurrence = repeats.entry(text.clone()).or_insert(0);
    let identity = if *occurrence == 0 {
        text
    } else {
        format!("d{occurrence}:{text}")
    };
    *occurrence += 1;
    identity
}
pub mod mounted;
