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

struct Item<'a> {
    region: Option<u32>,
    value: Option<&'a Value>,
    index: usize,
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
    fn item(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        if depth == 0 {
            self.value.cloned().ok_or(Trap::BadScope { pc, depth })
        } else {
            self.outer.item(depth - 1, pc)
        }
    }
    fn index(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        if depth == 0 {
            self.value
                .map(|_| Value::Number(self.index as f64))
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
        region: Option<u32>,
        budget: &mut Budget,
        mut emit: impl FnMut(usize, String, &mut Item<'_>, &mut Budget) -> Result<(), Trap>,
    ) -> Result<(), Trap> {
        let subject = run(&self.subject, p, scope)?;
        let mismatch = Trap::TypeMismatch {
            pc: self.subject.last().map_or(0, |s| s.pc),
            op: Opcode::Return,
        };
        let Some(key) = &self.key else {
            let branch = usize::from(!subject.as_bool().ok_or(mismatch)?);
            return emit(
                branch,
                branch.to_string(),
                &mut Item {
                    region,
                    value: None,
                    index: 0,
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
                region,
                value: Some(value),
                index,
                outer: scope,
                context: Default::default(),
                initializing: BTreeMap::new(),
            };
            let raw = run(key, p, &mut frame)?;
            budget.charge(raw.text_len().saturating_add(24), key)?;
            let text = match raw {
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
            };
            let occurrence = repeats.entry(text.clone()).or_insert(0);
            let identity = if *occurrence == 0 {
                text
            } else {
                format!("d{occurrence}:{text}")
            };
            *occurrence += 1;
            emit(0, identity, &mut frame, budget)?;
        }
        Ok(())
    }
}
pub mod mounted;
