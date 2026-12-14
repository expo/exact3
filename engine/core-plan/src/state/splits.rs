//! Pre-flush adaptive split column and modal sheet container layout constraints, plus
//! native `empty=` placeholder activation (`LLP 1212.003` D1, `P1`).
//!
//! Runs inside the same `core.turn(...)` as boot, navigation settlement, viewport resize,
//! foldable hinge updates, or modal sheet container size updates—strictly *before*
//! `layout.flush()`—so split columns, modal sheet routes, and active `empty=` placeholders
//! lay out at exact container bounds with zero second layout turn. Returns immediately in
//! O(1) with no splits, modal bounds or mounted owner reports.
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::vocab::no_std_prelude::*;
use alloc::collections::BTreeMap;
use exact_core::style_ir::{Display, StyleOperand, StylePropId, StyleValue};
use exact_core::{CoreFault, SlotId, Turn};
use exact_core_eval::routes::{active_split_layout, project_stacks_for_viewport, ViewportGeometry};
use exact_plan::{Plan, Value};

pub use exact_core::layout_seam::OwnerBlock;

#[derive(Clone, Default)]
pub(super) struct SavedPane {
    props: [Option<StyleOperand>; 8],
    bounds: Option<(i32, Option<i32>)>,
    compact_width: Option<i32>,
    owner: Option<OwnerBlock>,
    clearance: [i32; 4],
    intrinsic_height: bool,
}

impl SavedPane {
    /// A mounted controller supersedes the route projection until it withdraws its report.
    fn allocation(&self) -> Option<(i32, i32, i32, Option<i32>)> {
        if let Some(owner) = self.owner {
            let [top, right, bottom, left] = self.clearance;
            Some((
                left,
                top,
                owner.size.width - left - right,
                (!self.intrinsic_height).then_some(owner.size.height - top - bottom),
            ))
        } else {
            self.bounds.map(|(w, h)| (0, 0, w, h))
        }
    }

    fn container(&self) -> Option<(i32, Option<i32>)> {
        self.allocation()
            .map(|(_, _, w, h)| (w, h))
            .or_else(|| self.compact_width.map(|w| (w, None)))
    }

    fn overrides(&self) -> [Option<StyleValue>; 8] {
        use StyleValue::{Auto, Keyword, Length};
        let Some((x, y, width, height)) = self.allocation() else {
            return [None; 8];
        };
        [
            Some(Keyword(2)),
            Some(Length(y)),
            Some(Length(x)),
            Some(Auto),
            height.map(|_| Auto),
            Some(Keyword(1)),
            Some(Length(width)),
            height.map(Length),
        ]
    }

    fn apply(
        &mut self,
        turn: &mut Turn<'_>,
        slot: SlotId,
        previous: [Option<StyleValue>; 8],
    ) -> Result<(), CoreFault> {
        let next = self.overrides();
        for (i, prop) in PANE_PROPS.into_iter().enumerate() {
            if previous[i].is_none() && next[i].is_none() {
                continue;
            }
            // Retain reactive writes made while the host controlled this property.
            let live = turn.inline_style_value(slot, prop);
            if previous[i].is_none() || live != previous[i].map(StyleOperand::Value) {
                self.props[i] = live;
            }
            let value = next[i].map(StyleOperand::Value).or(self.props[i]);
            if live != value {
                turn.set_style_value(slot, prop, value)?;
            }
        }
        Ok(())
    }

    fn overwritten(&self, turn: &Turn<'_>, slot: SlotId) -> bool {
        PANE_PROPS
            .into_iter()
            .zip(self.overrides())
            .any(|(prop, value)| {
                value.is_some()
                    && turn.inline_style_value(slot, prop) != value.map(StyleOperand::Value)
            })
    }
}

#[derive(Clone, Default)]
pub(super) struct PaneStyleState {
    pub(super) saved: BTreeMap<SlotId, SavedPane>,
    pub(super) modal_bounds: BTreeMap<u32, (i32, i32)>,
}

impl PaneStyleState {
    pub(super) fn any_saved_pane_overwritten(&self, turn: &Turn<'_>) -> bool {
        self.saved.iter().any(|(&slot, entry)| {
            turn.layout_parent(slot).is_none() || entry.overwritten(turn, slot)
        })
    }
}

impl<const DATA: bool, const SELECT: u32> super::Session<DATA, SELECT> {
    fn ignored_edges(&self, slot: SlotId) -> Option<exact_schema::safe_area::Ignore> {
        let site = self.node_site(slot)?;
        let b = self
            .plan
            .node(site)
            .bindings
            .iter()
            .map(|id| self.plan.binding(id))
            .find(|b| {
                b.kind == exact_plan::BindingKind::Style
                    && b.id == exact_schema::StyleId::SafeArea as u16
            })?;
        let word = crate::direct(self.plan.code(b.expr), exact_plan::Opcode::Str)?;
        exact_schema::safe_area::Ignore::from_plan(self.plan.str(exact_plan::StrId(word)))
    }

    /// A detached result controller may withdraw only an allocation it held.
    pub fn has_content_owner(&self, slot: SlotId) -> bool {
        self.state
            .as_ref()
            .and_then(|s| s.split_saved_styles.saved.get(&slot))
            .is_some_and(|pane| pane.owner.is_some())
    }

    /// Stage one mounted route's allocation in the same transaction as layout.
    pub fn update_owner(
        &mut self,
        slot: SlotId,
        owner: Option<OwnerBlock>,
        modal_route: Option<u32>,
        resize_content: bool,
    ) -> Result<bool, exact_core::CoreVerdict> {
        let Some(state) = self.state.as_ref() else {
            return Ok(false);
        };
        let mut pane = state
            .split_saved_styles
            .saved
            .get(&slot)
            .cloned()
            .unwrap_or_default();
        // A fit detent measures the content. Feeding its current sheet height back
        // as a constraint would lock that measurement to the last selected stop.
        let intrinsic_height = owner.is_some()
            && modal_route.is_some_and(|route| route_uses_fit_content_detent(&self.plan, route));
        let owner = owner.map(|mut block| {
            let ignore = self.ignored_edges(slot).unwrap_or_default();
            block.reserved = if block.cover {
                0
            } else {
                15 & !ignore.container
            };
            if resize_content && !ignore.keyboard {
                block.reserved |= 16;
            }
            block
        });
        if pane.owner == owner && pane.intrinsic_height == intrinsic_height {
            return Ok(false);
        }
        let previous = pane.overrides();
        if let Some(block) = owner {
            pane.clearance = block.band;
            for (edge, depth) in pane.clearance.iter_mut().enumerate() {
                if block.reserved & (1 << edge) == 0 {
                    *depth = 0;
                }
            }
            if block.reserved & 16 != 0 {
                // Physical regions overlap. Preserve the full measurement for
                // readers even if the keyboard covers the entire content box.
                let keys = block
                    .keyboard
                    .unwrap_or_default()
                    .min(block.size.height - pane.clearance[0]);
                pane.clearance[2] = pane.clearance[2].max(keys);
            }
        }
        pane.owner = owner;
        pane.intrinsic_height = intrinsic_height;
        self.core.turn(|turn| {
            pane.apply(turn, slot, previous)?;
            turn.set_owner(slot, owner, pane.container())
        })?;
        let saved = &mut self.state.as_mut().unwrap().split_saved_styles.saved;
        if pane.container().is_none() {
            saved.remove(&slot);
        } else {
            saved.insert(slot, pane);
        }
        Ok(true)
    }

    /// Depth of the nearest reported band's overlap with a box, in layout units.
    pub fn local_safe_area(&self, slot: SlotId) -> Option<[i32; 4]> {
        self.port_observation(slot, None)
            .map(|(overlap, _, _, _)| overlap)
    }

    /// Per-edge overlap, reach and distance from the extended bottom to the owner edge.
    pub fn port_observation(
        &self,
        slot: SlotId,
        document: Option<OwnerBlock>,
    ) -> Option<([i32; 4], [i32; 4], i64, Option<i32>)> {
        let saved = &self.state.as_ref()?.split_saved_styles.saved;
        let mut id = slot;
        let mut layout = self.core.layout_output(id)?;
        let (width, height) = (i64::from(layout.rect.width), i64::from(layout.rect.height));
        let (mut x, mut y) = (0i64, 0i64);
        let mut consumed = false;
        loop {
            x += i64::from(layout.rect.x);
            y += i64::from(layout.rect.y);
            let reported = saved.get(&id).and_then(|pane| pane.owner);
            if let Some(owner) = reported.or_else(|| document.filter(|_| layout.parent.is_none())) {
                if consumed {
                    return Some(([0; 4], [0; 4], i64::MAX, None));
                }
                let overlap = owner.overlap(x, y, width, height);
                let gaps = [
                    y,
                    i64::from(owner.size.width) - x - width,
                    i64::from(owner.size.height) - y - height,
                    x,
                ];
                let mut reach = [0; 4];
                for (i, gap) in gaps.into_iter().enumerate() {
                    if !owner.cover && gap == i64::from(owner.band[i]) {
                        reach[i] = owner.band[i];
                    }
                }
                return Some((
                    overlap,
                    reach,
                    (gaps[2] - i64::from(reach[2])).max(0),
                    owner.keyboard,
                ));
            }
            id = layout.parent?;
            layout = self.core.layout_output(id)?;
            consumed |= self
                .core
                .layout_extended(id)
                .is_some_and(|e| e.scroll.is_some());
        }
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
    compact_width: Option<i32>,
) -> Result<(), CoreFault> {
    if bounds.is_none() && compact_width.is_none() && !saved.contains_key(&slot) {
        return Ok(());
    }
    let pane = saved.entry(slot).or_default();
    let previous = pane.overrides();
    let previous_size = pane.container();
    pane.bounds = bounds;
    pane.compact_width = compact_width;
    if pane.container() != previous_size {
        turn.set_owner(slot, None, pane.container())?;
    }
    pane.apply(turn, slot, previous)?;
    if pane.container().is_none() {
        saved.remove(&slot);
    }
    Ok(())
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
            set_pane_bounds(turn, saved, slot, Some((units, None)), None)
        }
        None => {
            turn.set_style_value(
                slot,
                StylePropId::DISPLAY,
                Some(StyleOperand::Value(StyleValue::Display(Display::None))),
            )?;
            set_pane_bounds(turn, saved, slot, None, None)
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
    let saved = &mut state.split_saved_styles.saved;
    saved.retain(|&slot, _| turn.layout_parent(slot).is_some());
    for (&slot, pane) in saved.iter_mut() {
        if pane.owner.is_some() && pane.overwritten(turn, slot) {
            pane.apply(turn, slot, pane.overrides())?;
        }
    }
    if !has_splits && !has_modal_bounds && saved.values().all(|p| p.bounds.is_none()) {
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
    let mut compact = None;
    if has_splits {
        let primary_outlet = outlet_keyed
            .first()
            .map(|(_, _, o)| *o)
            .or_else(|| outlet_placeholders.first().map(|(_, o)| *o))
            .unwrap_or(sites.outlets[0]);
        let (mut outlet_x, mut outlet_w) = (0u32, geom.width_px);
        let mut outlet_units = None;
        let width = turn.inline_style_value(primary_outlet, StylePropId::WIDTH);
        let auto = matches!(
            width,
            None | Some(
                StyleOperand::Value(StyleValue::Auto) | StyleOperand::Implied(StyleValue::Auto)
            )
        );
        let fills = turn.layout_fills_root(primary_outlet)
            && (auto || width == Some(StyleOperand::Value(StyleValue::Percent(10_000))))
            && turn
                .inline_style_value(primary_outlet, StylePropId::MAX_WIDTH)
                .is_none()
            && turn
                .inline_style_value(primary_outlet, StylePropId::MIN_WIDTH)
                .is_none();
        if !fills {
            if let Ok(rect) = turn.layout_rect(primary_outlet) {
                // A fitted outlet can depend on its own readers. Only an
                // independently sized outlet supplies a compact query axis.
                // Keep subpixels and zero even though projection rounds.
                outlet_units = (!auto).then_some(rect.width.max(0));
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
        if active.columns.len() == 1 {
            // A compact pane keeps its authored layout. Only its container
            // units need the width of a constrained navigation outlet.
            compact = outlet_units.map(|w| (primary_outlet, w));
        } else if active.columns.len() > 1 {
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
    for &(slot, visit, outlet) in &outlet_keyed {
        let bounds = visit_bounds.get(&visit).copied().flatten();
        let width = compact
            .filter(|(id, _)| *id == outlet && !visit_bounds.contains_key(&visit))
            .map(|(_, w)| w);
        set_pane_bounds(turn, saved, slot, bounds, width)?;
    }
    if has_splits || !outlet_placeholders.is_empty() {
        for &(slot, _) in &outlet_placeholders {
            set_placeholder_width(turn, saved, slot, placeholder_width)?;
        }
    }
    Ok(())
}
