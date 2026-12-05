//! Row mounts reuse the plan's parsed constants. The table only contains wire values
//! that the scalar parser cannot represent on its own.
use crate::prelude::*;
use crate::{translate, Links};
use alloc::collections::BTreeMap;
use exact_core::style_ir::{literal::Literal, StylePropId, StyleValue};
use exact_plan::{BindingKind, Plan};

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

/// The named styles' link a product's style unit holds.
type Names = Option<exact_core::style_ir::named::NamedStyles>;

fn scalar(p: StylePropId, v: &exact_plan::Value, names: Names) -> Option<StyleValue> {
    let literal = match v {
        exact_plan::Value::Number(n) => Literal::Number(*n),
        v => Literal::Str(v.as_str()?),
    };
    exact_core::style_ir::literal::value_in(p, literal, names)
}

/// The table entry a mounted row needs in addition to the scalar parser, where every
/// link is held: what generates a product's links asks this, and no product does.
pub fn selected(
    p: StylePropId,
    v: &exact_plan::Value,
    declaration: &crate::Declaration,
) -> Option<StyleValue> {
    let names = Some(exact_core::style_ir::named::NAMED_STYLES);
    selected_in(p, v, declaration, names)
}

/// The table entry a mounted row needs in addition to the scalar parser of a product
/// whose style unit holds `names`.
fn selected_in(
    p: StylePropId,
    v: &exact_plan::Value,
    declaration: &crate::Declaration,
    names: Names,
) -> Option<StyleValue> {
    if scalar(p, v, names).is_some() {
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
    let names = unit.and_then(|unit| unit.named);
    if scalar(prop, v, names).is_some() {
        return Some(());
    }
    let unit = unit?;
    let decl = (unit.parse)(p, b, v)?;
    if matches!(decl, crate::Declaration::Clear) {
        return Some(());
    }
    unit.baked?;
    selected_in(prop, v, &decl, names).map(drop)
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
    prepare_with::<0>(p, links)
}

/// [`prepare`] for a product whose plan has a guard that makes a call of the admission
/// table's `guards` block ([`crate::guard_calls`]).
pub fn prepare_guarded(
    p: &Plan,
    links: Links,
) -> Option<Box<dyn exact_core::style_ir::literal::Baked>> {
    prepare_with::<{ crate::GUARD_CALLS }>(p, links)
}

fn prepare_with<const SELECT: u16>(
    p: &Plan,
    links: Links,
) -> Option<Box<dyn exact_core::style_ir::literal::Baked>> {
    let mut table = Values::default();
    for node in p.nodes.iter() {
        if p.is_inside_component_def(node.arm) {
            continue;
        }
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
                let unit = links.styles?;
                if let Some(forms) = crate::guarded_forms::<SELECT>(p, &b, unit.parse) {
                    for (v, d) in forms {
                        if let Some(typed) = selected_in(prop, &v, &d, unit.named) {
                            table.insert(prop, b.written, v, typed)?;
                        }
                    }
                }
            }
        }
    }
    (!table.numbers.is_empty() || !table.strings.is_empty()).then(|| Box::new(table) as _)
}
