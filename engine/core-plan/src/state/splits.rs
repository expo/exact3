//! Pre-flush adaptive split column and modal sheet container layout constraints, plus
//! native `empty=` placeholder activation (`LLP 1212.003` D1, `P1`).
//!
//! Runs inside the same `core.turn(...)` as boot, navigation settlement, viewport resize,
//! foldable hinge updates, or modal sheet container size updates—strictly *before*
//! `layout.flush()`—so split columns, modal sheet routes, and active `empty=` placeholders
//! lay out at exact container bounds with zero second layout turn. Returns immediately in
//! O(1) when `plan.route_splits.is_empty()` and no modal container bounds are active.
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::vocab::no_std_prelude::*;
use alloc::collections::BTreeMap;
use exact_core::style_ir::{Display, StyleOperand, StylePropId, StyleValue};
use exact_core::{CoreFault, SlotId, Turn};
use exact_core_eval::routes::{active_split_layout, project_stacks_for_viewport, ViewportGeometry};
use exact_plan::{Plan, Value};

#[derive(Clone, Default)]
pub(super) struct SavedPane {
    pub(super) props: [Option<StyleOperand>; 8],
    pub(super) applied_w: i32,
    pub(super) applied_h: Option<i32>,
}

#[derive(Clone, Default)]
pub(super) struct PaneStyleState {
    pub(super) saved: BTreeMap<SlotId, SavedPane>,
    pub(super) modal_bounds: BTreeMap<u32, (i32, i32)>,
}

impl PaneStyleState {
    /// True when any saved pane's current inline style in `turn` drifted from the last
    /// applied pane override (for example because a reactive Contract style binding wrote
    /// `width` or `height` on the keyed route root during settlement).
    pub(super) fn any_saved_pane_overwritten(&self, turn: &Turn<'_>) -> bool {
        self.saved.iter().any(|(&slot, entry)| {
            turn.layout_parent(slot).is_some()
                && (turn.inline_style_value(slot, StylePropId::WIDTH)
                    != Some(StyleOperand::Value(StyleValue::Length(entry.applied_w)))
                    || entry.applied_h.is_some_and(|h| {
                        turn.inline_style_value(slot, StylePropId::HEIGHT)
                            != Some(StyleOperand::Value(StyleValue::Length(h)))
                    }))
        })
    }
}

fn enclosing_outlet(turn: &Turn<'_>, mut id: SlotId, outlets: &[SlotId]) -> Option<SlotId> {
    while let Some(parent) = turn.layout_parent(id) {
        if outlets.contains(&parent) {
            return Some(parent);
        }
        id = parent;
    }
    None
}

const PANE_PROPS: [StylePropId; 8] = [
    StylePropId::POSITION,
    StylePropId::TOP,
    StylePropId::LEFT,
    StylePropId::RIGHT,
    StylePropId::BOTTOM,
    StylePropId::BOX_SIZING,
    StylePropId::WIDTH,
    StylePropId::HEIGHT,
];

fn route_uses_fit_content_detent(plan: &Plan, route_one_based: u32) -> bool {
    let Some(idx) = route_one_based.checked_sub(1) else {
        return false;
    };
    let Some(route) = plan.routes.get(idx as usize) else {
        return false;
    };
    plan.str(route.detents)
        .split(|c: char| c == ',' || c.is_ascii_whitespace())
        .any(|w| w == "fit-content")
}

fn set_pane_bounds(
    turn: &mut Turn<'_>,
    saved: &mut BTreeMap<SlotId, SavedPane>,
    slot: SlotId,
    bounds: Option<(i32, Option<i32>)>,
) -> Result<(), CoreFault> {
    match bounds {
        Some((width_units, height_units)) => {
            let entry = saved.entry(slot).or_insert_with(|| SavedPane {
                props: PANE_PROPS.map(|prop| turn.inline_style_value(slot, prop)),
                applied_w: width_units,
                applied_h: None,
            });
            // If a reactive Contract binding updated width/height before this call, capture
            // the latest authored value so restoring the pane later preserves it.
            let cur_w = turn.inline_style_value(slot, StylePropId::WIDTH);
            if cur_w != Some(StyleOperand::Value(StyleValue::Length(entry.applied_w))) {
                entry.props[6] = cur_w;
            }
            if let Some(prev_h) = entry.applied_h {
                let cur_h = turn.inline_style_value(slot, StylePropId::HEIGHT);
                if cur_h != Some(StyleOperand::Value(StyleValue::Length(prev_h))) {
                    entry.props[7] = cur_h;
                }
            } else if height_units.is_some() {
                // Entering a height override from a width-only split: snapshot live vertical
                // properties so reactive updates since mount are preserved on restore.
                entry.props[4] = turn.inline_style_value(slot, StylePropId::BOTTOM);
                entry.props[7] = turn.inline_style_value(slot, StylePropId::HEIGHT);
            }
            let prev_applied_h = entry.applied_h;
            let restore_bottom = entry.props[4];
            let restore_height = entry.props[7];
            entry.applied_w = width_units;
            entry.applied_h = height_units;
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
                Some(StyleOperand::Value(StyleValue::Length(width_units))),
            )?;
            if let Some(h_units) = height_units {
                turn.set_style_value(
                    slot,
                    StylePropId::BOTTOM,
                    Some(StyleOperand::Value(StyleValue::Auto)),
                )?;
                turn.set_style_value(
                    slot,
                    StylePropId::HEIGHT,
                    Some(StyleOperand::Value(StyleValue::Length(h_units))),
                )?;
            } else if prev_applied_h.is_some() {
                // Transitioning directly from a modal sheet (height override) to a width-only
                // split column: restore the saved vertical properties.
                turn.set_style_value(slot, StylePropId::BOTTOM, restore_bottom)?;
                turn.set_style_value(slot, StylePropId::HEIGHT, restore_height)?;
            }
            Ok(())
        }
        None => {
            let Some(prev) = saved.remove(&slot) else {
                return Ok(());
            };
            for (prop, value) in PANE_PROPS.into_iter().zip(prev.props) {
                if prev.applied_h.is_none()
                    && matches!(prop, StylePropId::BOTTOM | StylePropId::HEIGHT)
                {
                    continue;
                }
                turn.set_style_value(slot, prop, value)?;
            }
            Ok(())
        }
    }
}

fn set_placeholder_width(
    turn: &mut Turn<'_>,
    saved: &mut BTreeMap<SlotId, SavedPane>,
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
            let units = i32::try_from(w.saturating_mul(64)).unwrap_or(i32::MAX);
            set_pane_bounds(turn, saved, slot, Some((units, None)))
        }
        None => {
            turn.set_style_value(
                slot,
                StylePropId::DISPLAY,
                Some(StyleOperand::Value(StyleValue::Display(Display::None))),
            )?;
            set_pane_bounds(turn, saved, slot, None)
        }
    }
}

/// Apply pre-flush column width and modal container bounds constraints to mounted/staged
/// route panes and activate or hide native `empty=` placeholder boxes in the current `turn`.
pub(super) fn apply_column_styles(
    plan: &Plan,
    state: &mut super::State,
    router_override: Option<&Value>,
    turn: &mut Turn<'_>,
    geom: ViewportGeometry,
) -> Result<(), CoreFault> {
    let has_splits = !plan.route_splits.is_empty();
    let has_modal_bounds = !state.split_saved_styles.modal_bounds.is_empty();
    if !has_splits && !has_modal_bounds && state.split_saved_styles.saved.is_empty() {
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
    let projected = project_stacks_for_viewport(
        &routes.table,
        &router,
        routes.presentations(),
        routes.splits(),
        geom,
    );
    // Drop stale modal_bounds entries whose modal_group is no longer projected on the router,
    // even if the outlet is temporarily unmounted.
    let active_groups: alloc::collections::BTreeSet<u32> = projected
        .iter()
        .filter_map(|item| {
            item.modal_group
                .map(|g| u32::try_from(g.saturating_add(1)).unwrap_or(u32::MAX))
        })
        .collect();
    state
        .split_saved_styles
        .modal_bounds
        .retain(|group, _| active_groups.contains(group));

    let sites = turn.split_sites(crate::vocab::PropId::NavigationSplit as u16);
    state
        .split_saved_styles
        .saved
        .retain(|&slot, _| turn.layout_parent(slot).is_some());
    if sites.outlets.is_empty() || (sites.keyed.is_empty() && sites.placeholders.is_empty()) {
        return Ok(());
    }
    // Only panes strictly nested inside an outlet (`NavigationBack`) participate in column/modal bounds layout.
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

    let mut visit_bounds = BTreeMap::<u64, Option<(i32, Option<i32>)>>::new();
    for item in &projected {
        if let Some(group) = item.modal_group {
            let wire_group = u32::try_from(group.saturating_add(1)).unwrap_or(u32::MAX);
            let fit_content = route_uses_fit_content_detent(plan, item.route);
            let modal_size = state
                .split_saved_styles
                .modal_bounds
                .get(&wire_group)
                .map(|&(w, h)| (w, (!fit_content).then_some(h)));
            visit_bounds.insert(item.visit_id, modal_size);
        }
    }

    let mut placeholder_width: Option<u32> = None;
    if has_splits {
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
        if active.columns.len() > 1 {
            for item in &projected[active.active_start..active.active_end] {
                if item.modal_group.is_none() {
                    let width = active
                        .columns
                        .get(usize::from(item.column))
                        .filter(|r| r.visible && r.width_px > 0)
                        .map(|r| {
                            (
                                i32::try_from(r.width_px.saturating_mul(64)).unwrap_or(i32::MAX),
                                None,
                            )
                        });
                    visit_bounds.insert(item.visit_id, width);
                }
            }
            placeholder_width = active.placeholder.and_then(|(_, col)| {
                active
                    .columns
                    .get(usize::from(col))
                    .filter(|r| r.visible && r.width_px > 0)
                    .map(|r| r.width_px)
            });
        }
    }

    let saved = &mut state.split_saved_styles.saved;
    for &(slot, visit, _) in &outlet_keyed {
        let bounds = visit_bounds.get(&visit).copied().flatten();
        set_pane_bounds(turn, saved, slot, bounds)?;
    }
    if has_splits || !outlet_placeholders.is_empty() {
        for &(slot, _) in &outlet_placeholders {
            set_placeholder_width(turn, saved, slot, placeholder_width)?;
        }
    }
    Ok(())
}
