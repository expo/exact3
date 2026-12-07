//! Host-installed CSS math and environment length resolution (`min()`, `max()`,
//! `clamp()`, `env()`). Unlinked products (such as `#![no_std]` `hello`) carry
//! `math: None` and link zero bytes of comparison-tree evaluation.
use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use exact_core::style_ir::{ComputedStyle, StyleValue};
pub use exact_layout::{
    AuthoredPercentage, CalcExpression, CalcFunction, CalcId, CalcOperator, CalcValue, LengthValue,
};

/// Resolve a host-interned CSS math/environment expression (`StyleValue::Math(id)`).
/// Arguments: `(id, safe_area_px, viewport_px, signed, intern)`.
/// Returning `None` means the expression is undefined at computed-value time (e.g.
/// an undefined `viewport-segment-*`), so the property takes its initial value.
pub type MathResolver =
    fn(u32, [f32; 4], [f32; 2], bool, &mut dyn FnMut(CalcValue) -> CalcId) -> Option<LengthValue>;

/// Attach a CSS math/environment length resolver to a `CoreLayoutDriver` or terminal driver.
pub fn with_math(
    mut driver: Box<dyn LayoutDriver>,
    resolver: MathResolver,
) -> Result<Box<dyn LayoutDriver>, String> {
    if let Some(inner) =
        (&mut *driver as &mut dyn core::any::Any).downcast_mut::<CoreLayoutDriver>()
    {
        inner.math = Some(resolver);
        return Ok(driver);
    }
    if let Some(term) = (&mut *driver as &mut dyn core::any::Any)
        .downcast_mut::<crate::terminal::TerminalLayoutDriver>()
    {
        term.0.math = Some(resolver);
        return Ok(driver);
    }
    Err(String::from("math link requires CoreLayoutDriver"))
}

pub(crate) fn has_math(style: &ComputedStyle) -> bool {
    let m = |v: StyleValue| matches!(v, StyleValue::Math(_));
    m(style.width)
        || m(style.height)
        || m(style.flex_basis)
        || style.limits.iter().flatten().copied().any(m)
        || style.insets.iter().copied().any(m)
        || style.padding.iter().copied().any(m)
        || style.margin.iter().copied().any(m)
        || style.gap.iter().copied().any(m)
}

impl CoreLayoutDriver {
    pub(crate) fn resolve_math(
        &mut self,
        id: u32,
        signed: bool,
        initial: LengthValue,
    ) -> Result<LengthValue, CoreFault> {
        let resolver = self.math.ok_or(CoreFault::MalformedStyle)?;
        let safe = [
            self.safe_area[0] as f32 / 64.,
            self.safe_area[1] as f32 / 64.,
            self.safe_area[2] as f32 / 64.,
            self.safe_area[3] as f32 / 64.,
        ];
        let vp = [
            self.viewport_space.width as f32 / 64.,
            self.viewport_space.height as f32 / 64.,
        ];
        let resolved = resolver(id, safe, vp, signed, &mut |val| {
            self.job.intern_calc_value(val)
        });
        Ok(resolved.unwrap_or(initial))
    }

    pub(crate) fn update_safe_area(&mut self, values: [i32; 4]) -> Result<(), CoreFault> {
        if self.safe_area == values {
            return Ok(());
        }
        if self.txn_active && self.safe_area_before.is_none() {
            self.safe_area_before = Some(self.safe_area);
        }
        self.safe_area = values;
        self.restyle_math_nodes()
    }

    pub(crate) fn restyle_math_nodes(&mut self) -> Result<(), CoreFault> {
        if self.math.is_none() {
            return Ok(());
        }
        let slots: Vec<SlotId> = self
            .nodes
            .iter()
            .filter_map(|(bits, meta)| {
                (meta.key.is_some() && has_math(&meta.style)).then_some(SlotId {
                    slot: bits as u32,
                    generation: (bits >> 32) as u32,
                })
            })
            .collect();
        for slot in slots {
            let Some(meta) = self.nodes.find(&slot_key(slot)) else {
                continue;
            };
            let (Some(key), kind, style) = (meta.key, meta.kind, meta.style.clone()) else {
                continue;
            };
            let (_, box_style) = self.styled(kind, &style)?;
            self.job.txn_set_shared_style(key, box_style);
        }
        Ok(())
    }
}
