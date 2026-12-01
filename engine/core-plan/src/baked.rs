//! Row mounts reuse the plan's parsed constants. The table only contains wire values
//! that the scalar parser cannot represent on its own.
use crate::{translate, Links};
use exact_core::style_ir::{literal::Literal, StylePropId, StyleValue};
use exact_plan::{BindingKind, Plan};
use std::collections::BTreeMap;

/// A plan without retained style operands carries only the absent pointer.
pub(crate) struct Mounted {
    pub(crate) paint: Option<crate::paint::PaintRows>,
    pub(crate) values: Option<Box<dyn exact_core::style_ir::literal::Baked>>,
}
pub(crate) trait Operands {
    fn paint(&self) -> Option<&crate::paint::PaintRows>;
    fn values(&self) -> Option<&dyn exact_core::style_ir::literal::Baked>;
}
impl Operands for Mounted {
    fn paint(&self) -> Option<&crate::paint::PaintRows> {
        self.paint.as_ref()
    }
    fn values(&self) -> Option<&dyn exact_core::style_ir::literal::Baked> {
        self.values.as_deref()
    }
}
#[inline(never)]
pub(crate) fn mount_operands(p: &Plan, links: Links, stateful: bool) -> Option<Box<dyn Operands>> {
    let unit = links.styles?;
    let paint = unit.paint.and_then(|paint| (paint.prepare)(p, unit.parse));
    let values = if stateful {
        unit.baked.and_then(|prepare| prepare(p, links))
    } else {
        None
    };
    (paint.is_some() || values.is_some()).then(|| Box::new(Mounted { paint, values }) as _)
}

pub type Prepare = fn(&Plan, Links) -> Option<Box<dyn exact_core::style_ir::literal::Baked>>;

#[derive(Default)]
struct Values {
    numbers: BTreeMap<(StylePropId, bool, u64), StyleValue>,
    strings: BTreeMap<(StylePropId, bool), BTreeMap<String, StyleValue>>,
}
impl exact_core::style_ir::literal::Baked for Values {
    fn get(&self, p: StylePropId, written: bool, value: Literal<'_>) -> Option<StyleValue> {
        match value {
            Literal::Number(n) => self.numbers.get(&(p, written, n.to_bits())),
            Literal::Str(s) => self.strings.get(&(p, written))?.get(s),
            _ => None,
        }
        .copied()
    }
}

fn scalar(p: StylePropId, v: &exact_plan::Value) -> Option<StyleValue> {
    let literal = match v {
        exact_plan::Value::Number(n) => Literal::Number(*n),
        v => Literal::Str(v.as_str()?),
    };
    exact_core::style_ir::literal::value(p, literal)
}

/// The table entry a mounted row needs in addition to the scalar parser.
pub fn selected(
    p: StylePropId,
    v: &exact_plan::Value,
    declaration: &crate::Declaration,
) -> Option<StyleValue> {
    if scalar(p, v).is_some() {
        return None;
    }
    match declaration {
        crate::Declaration::Set(value) => Some(*value),
        _ => None,
    }
}

pub(crate) fn region_value(
    p: &Plan,
    b: &exact_plan::BindingsRow,
    prop: StylePropId,
    v: &exact_plan::Value,
    unit: Option<&'static crate::StyleUnit>,
) -> Option<()> {
    if scalar(prop, v).is_some() {
        return Some(());
    }
    let unit = unit?;
    unit.baked?;
    selected(prop, v, &(unit.parse)(p, b, v)?).map(drop)
}

impl Values {
    fn insert(
        &mut self,
        prop: StylePropId,
        written: bool,
        v: exact_plan::Value,
        typed: StyleValue,
    ) -> Option<()> {
        match v {
            exact_plan::Value::Number(n) => {
                self.numbers.insert((prop, written, n.to_bits()), typed);
            }
            s => {
                self.strings
                    .entry((prop, written))
                    .or_default()
                    .insert(s.as_str()?.into(), typed);
            }
        }
        Some(())
    }
}

pub fn prepare(p: &Plan, links: Links) -> Option<Box<dyn exact_core::style_ir::literal::Baked>> {
    let mut table = Values::default();
    for node in p.nodes.iter() {
        for b in node
            .bindings
            .iter()
            .map(|id| p.binding(id))
            .filter(|b| b.kind == BindingKind::Style)
        {
            let Some(prop) =
                crate::support::lookup(&crate::binding_name(&b)).and_then(|r| r.style())
            else {
                continue;
            };
            if let Some(typed) = translate::linked_literal(p, &b, links) {
                table.insert(prop, b.written, crate::literal_value(p, &b)?, typed)?;
            } else if node.arm.is_some() && crate::literal_value(p, &b).is_none() {
                for (v, d) in crate::forms(p, &b, links.styles?.parse)? {
                    if let Some(typed) = selected(prop, &v, &d) {
                        table.insert(prop, b.written, v, typed)?;
                    }
                }
            }
        }
    }
    (!table.numbers.is_empty() || !table.strings.is_empty()).then(|| Box::new(table) as _)
}
