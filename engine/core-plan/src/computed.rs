//! Closed style alternatives are parsed before mount. Settlement selects the retained
//! declaration by its evaluated number or string and never parses CSS.
use crate::code::closed_values;
use exact_core::{
    style_ir::{StyleOperand, StyleValue},
    CoreFault, SlotId, Turn,
};
use exact_plan::{BindingsRow, Plan, Value};
use std::collections::BTreeMap;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Declaration {
    Set(StyleValue),
    Clear,
    EmptyShadow,
    Shadows(crate::paint::ShadowList),
    Paint(crate::paint::PaintOp),
    PlaceholderColour([u32; 2]),
    Invalid(String),
}

pub type Bind = fn(&Plan, &BindingsRow, StyleLink) -> Option<Box<dyn BoundStyle>>;
pub type StyleLink = fn(&Plan, &BindingsRow, &Value) -> Option<Declaration>;

/// The generated product supplies the parser's answers for its own wire rows. Only
/// a product with a dynamic declaration takes the evaluator for a bound style.
#[derive(Clone, Copy)]
pub struct StyleUnit {
    pub metric: Option<fn(&Plan, &BindingsRow, &Value, crate::StyleColumn) -> Option<StyleValue>>,
    pub baked: Option<crate::baked::Prepare>,
    pub paint: Option<&'static crate::paint::PaintUnit>,
    pub parse: StyleLink,
    pub bind: Option<Bind>,
}
impl StyleUnit {
    pub(crate) fn prepare(
        self,
        p: &Plan,
        b: &BindingsRow,
        paint: bool,
    ) -> Option<Box<dyn BoundStyle>> {
        (if paint { self.paint?.bind } else { self.bind })?(p, b, self.parse)
    }
}
pub trait BoundStyle {
    fn publish(
        &self,
        turn: &mut Turn<'_>,
        site: SlotId,
        field: exact_core::scene_delta::Field,
        value: &Value,
        journal: &mut Vec<String>,
        view: u32,
    ) -> Result<(), CoreFault>;
}
// A product selecting both ordinary and physical-edge bindings keeps each link root.
#[inline(never)]
pub fn bind_style(p: &Plan, b: &BindingsRow, parse: StyleLink) -> Option<Box<dyn BoundStyle>> {
    Some(Box::new(alternatives(p, b, parse)?))
}

#[derive(Default)]
pub(crate) struct Alternatives {
    numbers: BTreeMap<u64, Declaration>,
    strings: BTreeMap<String, Declaration>,
}

/// A changed border can leave the frame unchanged. Its selected scalar also belongs
/// to the immutable host row used to decide whether to publish paint.
pub fn bind_painted_style(
    p: &Plan,
    b: &BindingsRow,
    parse: StyleLink,
) -> Option<Box<dyn BoundStyle>> {
    let property = crate::support::lookup(&crate::binding_name(b))?.style()?;
    if property.border_width_side().is_none() && property.border_style_side().is_none() {
        return bind_style(p, b, parse);
    }
    bind_border(p, b, parse)
}

/// The product selected a bound physical edge by its schema ordinal.
#[inline(never)]
pub fn bind_border(p: &Plan, b: &BindingsRow, parse: StyleLink) -> Option<Box<dyn BoundStyle>> {
    Some(Box::new(BorderBinding(b.id, alternatives(p, b, parse)?)))
}

struct BorderBinding(u16, Alternatives);

impl Alternatives {
    fn get(&self, value: &Value) -> Result<&Declaration, CoreFault> {
        match value {
            Value::Number(n) => self.numbers.get(&n.to_bits()),
            v => v.as_str().and_then(|s| self.strings.get(s)),
        }
        .ok_or(CoreFault::InvalidPlan)
    }
}

impl BoundStyle for BorderBinding {
    fn publish(
        &self,
        turn: &mut Turn<'_>,
        site: SlotId,
        field: crate::support::Field,
        value: &Value,
        journal: &mut Vec<String>,
        view: u32,
    ) -> Result<(), CoreFault> {
        let d = self.1.get(value)?;
        let scalar = match d {
            Declaration::Set(v) => v.edge_scalar().ok_or(CoreFault::InvalidPlan)?,
            Declaration::Clear | Declaration::Invalid(_) => u32::MAX,
            _ => return Err(CoreFault::InvalidPlan),
        };
        d.publish(turn, site, field, journal, view)?;
        turn.set_style_choice(site, self.0, scalar)
    }
}

impl BoundStyle for Alternatives {
    fn publish(
        &self,
        turn: &mut Turn<'_>,
        site: SlotId,
        field: crate::support::Field,
        value: &Value,
        journal: &mut Vec<String>,
        view: u32,
    ) -> Result<(), CoreFault> {
        self.get(value)?.publish(turn, site, field, journal, view)
    }
}

impl Declaration {
    fn publish(
        &self,
        turn: &mut Turn<'_>,
        site: SlotId,
        field: crate::support::Field,
        journal: &mut Vec<String>,
        view: u32,
    ) -> Result<(), CoreFault> {
        let crate::support::Field::Style(property, written) = field else {
            return Err(CoreFault::InvalidPlan);
        };
        let operand = match self {
            Declaration::Set(v) => Some(StyleOperand::binding(*v, written)),
            Declaration::Clear => None,
            Declaration::Paint(_)
            | Declaration::PlaceholderColour(_)
            | Declaration::Shadows(_)
            | Declaration::EmptyShadow => return Err(CoreFault::InvalidPlan),
            Declaration::Invalid(detail) => {
                journal.push(format!("view {view}: {detail}"));
                None
            }
        };
        turn.set_style_value(site, property, operand)
    }
}

pub(crate) fn alternatives(p: &Plan, b: &BindingsRow, parse: StyleLink) -> Option<Alternatives> {
    let mut out = Alternatives::default();
    closed_values(p, b, |v: Value| {
        let d = parse(p, b, &v)?;
        // A repeated tree may allocate intervening view identities.
        if matches!(d, Declaration::Invalid(_)) && !p.regions.is_empty() {
            return None;
        }
        match v {
            Value::Number(n) => out.numbers.insert(n.to_bits(), d),
            s => out.strings.insert(s.as_str()?.to_owned(), d),
        };
        Some(())
    })?;
    Some(out)
}

/// Each closed alternative of a computed style binding and its parsed declaration, in
/// the order the generated link lists them; `None` when the domain is open.
pub fn forms(p: &Plan, b: &BindingsRow, parse: StyleLink) -> Option<Vec<(Value, Declaration)>> {
    let a = alternatives(p, b, parse)?;
    let numbers = a
        .numbers
        .into_iter()
        .map(|(n, d)| (Value::Number(f64::from_bits(n)), d));
    Some(
        numbers
            .chain(a.strings.into_iter().map(|(s, d)| (Value::str(&s), d)))
            .collect(),
    )
}

/// The display keywords the plan's display bindings name: a literal's, and each closed
/// alternative of a computed one. `None` where a binding's domain is open, so that any
/// keyword may arrive and a product links every solver. A measured leaf's display names
/// no solver: a text, field or native button is laid out as a leaf whatever it says.
pub fn display_forms(p: &Plan) -> Option<std::collections::BTreeSet<String>> {
    let mut forms = std::collections::BTreeSet::new();
    let display = exact_kernel::StyleId::Display as u16;
    let leaf = |kind: exact_core::layout_seam::LayoutKind| {
        kind.is_text() || kind == exact_core::layout_seam::LayoutKind::Button
    };
    let boxes = p
        .nodes
        .iter()
        .filter(|n| !crate::regions::layout_kind(p, n).is_some_and(leaf));
    for b in boxes.flat_map(|n| n.bindings.iter().map(|id| p.binding(id))) {
        if b.kind != exact_plan::BindingKind::Style || b.id != display {
            continue;
        }
        match crate::direct(p.code(b.expr), exact_plan::Opcode::Str) {
            Some(id) => {
                forms.insert(p.str(exact_plan::StrId(id)).to_owned());
            }
            None => closed_values(p, &b, |v| {
                forms.insert(v.as_str()?.to_owned());
                Some(())
            })?,
        }
    }
    Some(forms)
}

/// The typed literal a generated style link answers for, including numeric paint rows.
pub fn literal_value(p: &Plan, b: &BindingsRow) -> Option<Value> {
    Some(
        match crate::code::Scan::default().literal(p.code(b.expr)).ok()? {
            crate::code::Value::Number(n) => Value::Number(n),
            crate::code::Value::Bool(v) => Value::Bool(v),
            crate::code::Value::Str(s) => Value::str(p.str(s)),
        },
    )
}
