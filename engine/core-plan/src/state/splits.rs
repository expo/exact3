//! Pre-flush adaptive split column layout constraints and native `empty=` placeholder
//! activation (`LLP 1212.003` D1, `P1`).
//!
//! Runs inside the same `core.turn(...)` as boot, navigation settlement, viewport resize,
//! or foldable hinge updates—strictly *before* `layout.flush()`—so split columns and active
//! `empty=` placeholders lay out at exact outlet-local column widths with zero second layout
//! turn. Returns immediately in O(1) when `plan.route_splits.is_empty()`.
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::vocab::no_std_prelude::*;
use alloc::collections::BTreeMap;
use exact_core::style_ir::{Display, StyleOperand, StylePropId, StyleValue};
use exact_core::{CoreFault, SlotId, Turn};
use exact_core_eval::routes::{active_split_layout, project_stacks_for_viewport, ViewportGeometry};
use exact_plan::{Plan, Value};

fn enclosing_outlet(turn: &Turn<'_>, mut id: SlotId, outlets: &[SlotId]) -> Option<SlotId> {
    while let Some(parent) = turn.layout_parent(id) {
        if outlets.contains(&parent) {
            return Some(parent);
        }
        id = parent;
    }
    None
}

const SPLIT_PROPS: [StylePropId; 6] = [
    StylePropId::POSITION,
    StylePropId::TOP,
    StylePropId::LEFT,
    StylePropId::RIGHT,
    StylePropId::BOX_SIZING,
    StylePropId::WIDTH,
];

fn set_column_width(
    turn: &mut Turn<'_>,
    saved: &mut BTreeMap<SlotId, [Option<StyleOperand>; 6]>,
    slot: SlotId,
    width_px: Option<u32>,
) -> Result<(), CoreFault> {
    match width_px {
        Some(w) => {
            saved
                .entry(slot)
                .or_insert_with(|| SPLIT_PROPS.map(|prop| turn.inline_style_value(slot, prop)));
            let units = i32::try_from(w.saturating_mul(64)).unwrap_or(i32::MAX);
            turn.set_style_value(
                slot,
                StylePropId::POSITION,
                Some(StyleOperand::Value(StyleValue::Keyword(2))),
            )?;
            turn.set_style_value(
                slot,
                StylePropId::TOP,
                Some(StyleOperand::Value(StyleValue::Length(0))),
            )?;
            turn.set_style_value(
                slot,
                StylePropId::LEFT,
                Some(StyleOperand::Value(StyleValue::Length(0))),
            )?;
            turn.set_style_value(
                slot,
                StylePropId::RIGHT,
                Some(StyleOperand::Value(StyleValue::Auto)),
            )?;
            turn.set_style_value(
                slot,
                StylePropId::BOX_SIZING,
                Some(StyleOperand::Value(StyleValue::Keyword(1))),
            )?;
            turn.set_style_value(
                slot,
                StylePropId::WIDTH,
                Some(StyleOperand::Value(StyleValue::Length(units))),
            )
        }
        None => {
            let Some(prev) = saved.remove(&slot) else {
                return Ok(());
            };
            for (prop, value) in SPLIT_PROPS.into_iter().zip(prev) {
                turn.set_style_value(slot, prop, value)?;
            }
            Ok(())
        }
    }
}

fn set_placeholder_width(
    turn: &mut Turn<'_>,
    saved: &mut BTreeMap<SlotId, [Option<StyleOperand>; 6]>,
    slot: SlotId,
    width_px: Option<u32>,
) -> Result<(), CoreFault> {
    match width_px {
        Some(w) => {
            turn.set_style_value(
                slot,
                StylePropId::DISPLAY,
                Some(StyleOperand::Value(StyleValue::Display(Display::Flex))),
            )?;
            set_column_width(turn, saved, slot, Some(w))
        }
        None => {
            turn.set_style_value(
                slot,
                StylePropId::DISPLAY,
                Some(StyleOperand::Value(StyleValue::Display(Display::None))),
            )?;
            set_column_width(turn, saved, slot, None)
        }
    }
}

/// Apply pre-flush column width constraints to mounted/staged split panes and activate or
/// hide native `empty=` placeholder boxes in the current `turn`.
pub(super) fn apply_column_styles(
    plan: &Plan,
    state: &mut super::State,
    router_override: Option<&Value>,
    turn: &mut Turn<'_>,
    geom: ViewportGeometry,
) -> Result<(), CoreFault> {
    if plan.route_splits.is_empty() {
        return Ok(());
    }
    let Some(routes) = state.routes.as_ref() else {
        return Ok(());
    };
    let Some(router_value) = router_override.or_else(|| {
        plan.router
            .and_then(|slot| state.graph.slots.get(slot.0 as usize).map(|s| &s.value))
    }) else {
        return Ok(());
    };
    let Some(router) = routes.router(router_value) else {
        return Ok(());
    };
    let sites = turn.split_sites(crate::vocab::PropId::NavigationSplit as u16);
    state
        .split_saved_styles
        .retain(|&slot, _| turn.layout_parent(slot).is_some());
    if sites.outlets.is_empty() || (sites.keyed.is_empty() && sites.placeholders.is_empty()) {
        return Ok(());
    }
    // Only panes strictly nested inside an outlet (`NavigationBack`) participate in column layout.
    let mut outlet_keyed: Vec<(SlotId, u64, SlotId)> = Vec::new();
    for &(slot, visit) in &sites.keyed {
        if let Some(outlet) = enclosing_outlet(turn, slot, &sites.outlets) {
            outlet_keyed.push((slot, visit, outlet));
        }
    }
    let mut outlet_placeholders: Vec<(SlotId, SlotId)> = Vec::new();
    for &slot in &sites.placeholders {
        if let Some(outlet) = enclosing_outlet(turn, slot, &sites.outlets) {
            outlet_placeholders.push((slot, outlet));
        }
    }
    if outlet_keyed.is_empty() && outlet_placeholders.is_empty() {
        return Ok(());
    }
    let primary_outlet = outlet_keyed
        .first()
        .map(|(_, _, o)| *o)
        .or_else(|| outlet_placeholders.first().map(|(_, o)| *o))
        .unwrap_or(sites.outlets[0]);
    let (mut outlet_x, mut outlet_w) = (0u32, geom.width_px);
    if !turn.layout_fills_root(primary_outlet) {
        if let Ok(rect) = turn.layout_rect(primary_outlet) {
            let w = u32::try_from((rect.width / 64).max(0)).unwrap_or(0);
            let x = u32::try_from((rect.x / 64).max(0)).unwrap_or(0);
            if w > 0 {
                outlet_x = x;
                outlet_w = w;
            }
        }
    }
    let rtl = turn.is_rtl(primary_outlet);
    let projected = project_stacks_for_viewport(
        &routes.table,
        &router,
        routes.presentations(),
        routes.splits(),
        geom,
    );
    let active = active_split_layout(
        &router,
        &projected,
        routes.splits(),
        geom,
        outlet_x,
        outlet_w,
        rtl,
        !outlet_placeholders.is_empty(),
    );
    let saved = &mut state.split_saved_styles;
    if active.columns.len() <= 1 {
        for &(slot, _, _) in &outlet_keyed {
            set_column_width(turn, saved, slot, None)?;
        }
        for &(slot, _) in &outlet_placeholders {
            set_placeholder_width(turn, saved, slot, None)?;
        }
        return Ok(());
    }
    let mut visit_width = BTreeMap::<u64, Option<u32>>::new();
    for item in &projected[active.active_start..active.active_end] {
        if item.modal_group.is_some() {
            visit_width.insert(item.visit_id, None);
        } else {
            let width = active
                .columns
                .get(usize::from(item.column))
                .filter(|r| r.visible && r.width_px > 0)
                .map(|r| r.width_px);
            visit_width.insert(item.visit_id, width);
        }
    }
    for &(slot, visit, _) in &outlet_keyed {
        let width = visit_width.get(&visit).copied().flatten();
        set_column_width(turn, saved, slot, width)?;
    }
    let placeholder_width = active.placeholder.and_then(|(_, col)| {
        active
            .columns
            .get(usize::from(col))
            .filter(|r| r.visible && r.width_px > 0)
            .map(|r| r.width_px)
    });
    for &(slot, _) in &outlet_placeholders {
        set_placeholder_width(turn, saved, slot, placeholder_width)?;
    }
    Ok(())
}
