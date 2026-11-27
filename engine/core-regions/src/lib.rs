//! Contract text rows at a keyed scene parent.
#![forbid(unsafe_code)]
pub mod template;
use exact_core_eval::{Scope, Step, Trap};
use exact_plan::{Plan, Value};
pub struct TextArm {
    pub text: Vec<Step>,
    pub test_id: Option<Vec<Step>>,
}
pub struct Region {
    pub subject: Vec<Step>,
    pub key: Option<Vec<Step>>,
    pub arms: Vec<Option<TextArm>>,
}
/// A row shares its evaluated payloads until the whole candidate fits.
pub struct Row {
    key: String,
    text: Option<Value>,
    test_id: Option<Value>,
}
use exact_core::{
    codec::{FieldDesc, TypeDesc, WireKind},
    keyed::{KeyedEdit, KeyedReceipt, RowBinding, RowSchema, Scalar},
    layout_seam::{Constraints, LayoutKind},
    style_ir::StyleSite,
    CoreFault, CoreSession, SlotId, Turn,
};
use exact_core_eval::run;
use exact_plan::{Opcode, SlotsId};
use std::collections::{BTreeMap, BTreeSet};

struct Item<'a> {
    value: &'a Value,
    index: usize,
    outer: &'a mut dyn Scope,
}
impl Scope for Item<'_> {
    fn slot(&mut self, id: SlotsId, pc: usize) -> Result<Value, Trap> {
        self.outer.slot(id, pc)
    }
    fn derive(&mut self, id: u32, pc: usize) -> Result<Value, Trap> {
        self.outer.derive(id, pc)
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
            Ok(self.value.clone())
        } else {
            self.outer.item(depth - 1, pc)
        }
    }
    fn index(&self, depth: u16, pc: usize) -> Result<Value, Trap> {
        if depth == 0 {
            Ok(Value::Number(self.index as f64))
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
impl TextArm {
    fn row(
        &self,
        key: String,
        p: &Plan,
        scope: &mut dyn Scope,
        budget: &mut Budget,
    ) -> Result<Row, Trap> {
        let shown = text(&self.text, p, scope, budget)?;
        let test_id = match &self.test_id {
            Some(body) => text(body, p, scope, budget)?,
            None => None,
        };
        Ok(Row {
            key,
            text: shown,
            test_id,
        })
    }
}
impl Region {
    pub fn rows(&self, p: &Plan, scope: &mut dyn Scope) -> Result<Vec<Row>, Trap> {
        let budget = &mut Budget(0);
        let subject = run(&self.subject, p, scope)?;
        let mismatch = Trap::TypeMismatch {
            pc: self.subject.last().map_or(0, |s| s.pc),
            op: Opcode::Return,
        };
        let Some(key) = &self.key else {
            let branch = usize::from(!subject.as_bool().ok_or(mismatch)?);
            return self
                .arms
                .get(branch)
                .and_then(Option::as_ref)
                .map(|arm| arm.row(branch.to_string(), p, scope, budget))
                .into_iter()
                .collect();
        };
        let Value::List(items) = subject else {
            return Err(mismatch);
        };
        let mut repeats = BTreeMap::new();
        let mut rows = Vec::new();
        // An arm that contributes no node still evaluates every key.
        let arm = self.arms.first().and_then(Option::as_ref);
        for (index, value) in items.iter().enumerate() {
            let mut frame = Item {
                value,
                index,
                outer: scope,
            };
            let raw = run(key, p, &mut frame)?;
            budget.charge(raw.text_len().saturating_add(24), key)?;
            let text = match raw {
                Value::Number(n) if n.is_finite() => {
                    format!("n:{}", exact_num::Shortest(if n == 0. { 0. } else { n }))
                }
                Value::Bool(b) => format!("b:{b}"),
                v if v.is_str() => format!("s:{}", v.text()),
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
            if let Some(arm) = arm {
                rows.push(arm.row(identity, p, &mut frame, budget)?);
            }
        }
        Ok(rows)
    }
}
const fn field(id: u16, wire_kind: WireKind) -> FieldDesc {
    FieldDesc {
        id,
        wire_kind,
        offset: 0,
        max_len: u32::MAX,
    }
}
const ROW: RowSchema = RowSchema {
    desc: TypeDesc {
        tag: 1,
        version: 1,
        fields: &[
            field(0, WireKind::Utf8),
            field(1, WireKind::Utf8),
            field(2, WireKind::Bool),
            field(3, WireKind::Utf8),
            field(4, WireKind::Bool),
        ],
    },
    key_field: 0,
};
impl Row {
    fn fields(self) -> Vec<Scalar> {
        let text = |v: Option<&Value>| v.map_or_else(String::new, |v| v.text().into());
        vec![
            Scalar::Utf8(self.key),
            Scalar::Utf8(text(self.text.as_ref())),
            Scalar::Bool(self.test_id.is_some()),
            Scalar::Utf8(text(self.test_id.as_ref())),
            Scalar::Bool(self.text.is_some()),
        ]
    }
}
pub fn mount(turn: &mut Turn<'_>, space: Constraints, rows: Vec<Row>) -> Result<SlotId, CoreFault> {
    let parent = turn.layout_node("", None, LayoutKind::Container, space, StyleSite::default())?;
    turn.mount_collection(parent, ROW, RowBinding::text(1))?;
    reconcile(turn, parent, rows)?;
    Ok(parent)
}
pub fn reconcile(turn: &mut Turn<'_>, parent: SlotId, rows: Vec<Row>) -> Result<(), CoreFault> {
    let current = turn.collection(parent).ok_or(CoreFault::InvalidPlan)?;
    let mut old = BTreeMap::new();
    for (index, id) in current.iter().enumerate() {
        let fields = current.row(id).ok_or(CoreFault::StaleBase)?.fields();
        let Scalar::Utf8(key) = &fields[0] else {
            return Err(CoreFault::TypeMismatch);
        };
        old.insert(key.as_str(), (index, id, fields));
    }
    let wanted: BTreeSet<_> = rows.iter().map(|row| row.key.as_str()).collect();
    let mut edits = Vec::new();
    let mut remaining = BTreeSet::new();
    for (key, (index, id, _)) in &old {
        if wanted.contains(key) {
            remaining.insert(*index);
        } else {
            edits.push(KeyedEdit::Delete(*id));
        }
    }
    for (i, row) in rows.into_iter().enumerate() {
        let at = u32::try_from(i).map_err(|_| CoreFault::IntegerOverflow)?;
        if let Some(&(before, id, fields)) = old.get(row.key.as_str()) {
            if remaining.first() != Some(&before) {
                edits.push(KeyedEdit::Move {
                    id,
                    dest_after_removal: at,
                });
            }
            remaining.remove(&before);
            let after = row.fields();
            if fields != after {
                edits.push(KeyedEdit::Update { id, fields: after });
            }
        } else {
            edits.push(KeyedEdit::Insert {
                at,
                fields: row.fields(),
            });
        }
    }
    if edits.is_empty() {
        return Ok(());
    }
    let base = current.base();
    turn.apply_keyed(KeyedReceipt { base, edits })
}
/// A row shows text; its test identifier is a row field the scene does not publish.
pub fn role(core: &CoreSession, parent: SlotId, id: SlotId) -> Option<(bool, Option<&str>)> {
    match core.collection(parent)?.row(id)?.fields() {
        [_, _, Scalar::Bool(named), Scalar::Utf8(name), Scalar::Bool(shown)] => {
            Some((*shown, named.then_some(name.as_str())))
        }
        _ => None,
    }
}
pub fn views(
    core: &CoreSession,
    parent: SlotId,
) -> impl Iterator<Item = (&str, Option<exact_core::scene_delta::Text>)> {
    let collection = core.collection(parent).expect("mounted text region");
    let scene = core.reader();
    collection.iter().filter_map(move |id| {
        let [_, _, Scalar::Bool(true), Scalar::Utf8(name), _] = collection.row(id)?.fields() else {
            return None;
        };
        Some((name.as_str(), Some(scene.get(id)?.text)))
    })
}
