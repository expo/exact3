use super::*;

impl ReorderSession {
    pub(super) fn update_target_and_siblings(
        &mut self,
        engine: &mut Engine,
        now_s: f64,
        out: &mut Vec<GestureProgramEvent>,
    ) {
        let Some(drag) = self.active.as_ref() else {
            return;
        };
        let center_x = drag.origin_rect[0] + drag.dx + drag.origin_rect[2] * 0.5;
        let center_y = drag.origin_rect[1] + drag.dy + drag.origin_rect[3] * 0.5;

        // 1. Target list selection.
        let mut target_list_node = drag.target_list_node;
        if let Some(group) = &drag.group {
            for &lid in &self.list_order {
                let Some(l) = self.lists.get(&lid) else {
                    continue;
                };
                if l.group.as_deref() != Some(group.as_str()) {
                    continue;
                }
                if lid != drag.origin_list_node && l.slots.iter().any(|s| s.key == drag.origin_key)
                {
                    continue;
                }
                if point_in_rect(center_x, center_y, l.viewport_origin, l.viewport_size) {
                    target_list_node = lid;
                    break;
                }
            }
        } else {
            target_list_node = drag.origin_list_node;
        }

        // 2. Gap resolution in target list with hysteresis and partial-window guard.
        let Some(target) = self.lists.get(&target_list_node) else {
            return;
        };
        let content_y = (center_y - target.viewport_origin[1]) + target.scroll_y;
        let same_list = target_list_node == drag.origin_list_node;
        let cur_before = if target_list_node == drag.target_list_node {
            drag.target_before_key.as_deref()
        } else {
            None
        };
        let Some(new_before) = resolve_gap(
            target,
            content_y,
            same_list.then_some(drag.origin_key.as_str()),
            cur_before,
        ) else {
            return;
        };

        let changed = {
            let drag = self.active.as_mut().unwrap();
            let c =
                drag.target_list_node != target_list_node || drag.target_before_key != new_before;
            drag.target_list_node = target_list_node;
            drag.target_before_key = new_before;
            c
        };
        if changed {
            out.push(GestureProgramEvent::Haptic(HapticCue {
                node: target_list_node,
                kind: HapticKind::Selection,
            }));
            self.apply_preview_displacements(engine, now_s, false);
        }
    }

    pub(super) fn apply_preview_displacements(
        &mut self,
        engine: &mut Engine,
        now_s: f64,
        newly_mounted_settled: bool,
    ) {
        let Some(drag) = self.active.as_ref() else {
            return;
        };
        let desired = compute_sibling_offsets(&self.lists, drag);
        let t = now_s.max(engine.now());
        let _ = engine.advance(t);

        // First return any previously displaced row no longer displaced to 0.
        let reset_rows: Vec<u64> = self
            .displaced_targets
            .keys()
            .copied()
            .filter(|r| !desired.contains_key(r))
            .collect();
        for row in reset_rows {
            self.displaced_targets.remove(&row);
            let key = REORDER_OFFSET_NODE_BIT | row;
            set_sibling_spring(engine, key);
            let _ = engine.observe(Change {
                node: key,
                property: Property::Translate,
                value: Value::new(0.0, 0.0),
                velocity: None,
            });
        }

        // Apply non-zero targets.
        for (row, dy) in desired {
            let prev = self.displaced_targets.get(&row).copied().unwrap_or(0.0);
            if (prev - dy).abs() < 1e-6 && self.seeded_siblings.contains(&row) {
                continue;
            }
            let key = REORDER_OFFSET_NODE_BIT | row;
            let newly_seen = self.seeded_siblings.insert(row);
            set_sibling_spring(engine, key);
            if newly_seen
                && !newly_mounted_settled
                && engine.value(key, Property::Translate).is_none()
            {
                // Seed at 0 first so the first observation springs smoothly 0 -> ±h.
                let _ = engine.observe(Change {
                    node: key,
                    property: Property::Translate,
                    value: Value::new(0.0, 0.0),
                    velocity: None,
                });
                let _ = engine.frame();
            }
            let _ = engine.observe(Change {
                node: key,
                property: Property::Translate,
                value: Value::new(0.0, dy),
                velocity: None,
            });
            self.displaced_targets.insert(row, dy);
        }
        let _ = engine.frame();
    }

    pub(super) fn commit_or_settle_drop(
        &mut self,
        now_s: f64,
        engine: &mut Engine,
    ) -> Vec<GestureProgramEvent> {
        let mut out = Vec::new();
        let Some(drag) = self.active.as_ref() else {
            return out;
        };
        let target_list_node = drag.target_list_node;
        let same_list = target_list_node == drag.origin_list_node;
        let is_noop = same_list
            && (drag.target_before_key.as_deref() == Some(drag.origin_key.as_str())
                || drag.target_before_key == drag.next_key);
        let to_list_id = self
            .lists
            .get(&target_list_node)
            .map(|l| l.list_id.clone())
            .unwrap_or_default();
        let release_vel = measure_velocity(&drag.samples);

        if is_noop || to_list_id.is_empty() {
            // No-op drop: emit zero commit, spring back cleanly to origin.
            self.spring_all_siblings_zero(engine, now_s);
            if let Some(d) = self.active.as_mut() {
                d.hold_deadline_s = None;
                d.settling = true;
                start_overlay_settle(engine, d, [0.0, 0.0], 1.0, now_s, release_vel);
            }
            if engine.is_still() {
                self.finish_to_idle(engine);
            }
            return out;
        }

        let commit = GestureCommit {
            node: target_list_node,
            kind: GestureCommitKind::ReorderDrop(Box::new(ReorderDropCommit {
                item_key: drag.origin_key.clone(),
                before_key: drag.target_before_key.clone(),
                from_list_id: drag.origin_list_id.clone(),
                to_list_id,
            })),
        };
        if !commit.is_valid() {
            return self.cancel(now_s, engine);
        }

        let dest_delta = compute_destination_delta(&self.lists, drag);
        if let Some(d) = self.active.as_mut() {
            d.hold_deadline_s = Some(now_s + REORDER_HOLD_TIMEOUT_S);
            d.settling = true;
            start_overlay_settle(engine, d, dest_delta, 1.0, now_s, release_vel);
        }
        out.push(GestureProgramEvent::Haptic(HapticCue {
            node: target_list_node,
            kind: HapticKind::Commit,
        }));
        out.push(GestureProgramEvent::Commit(commit));
        out
    }

    pub(super) fn check_hold_outcome(&self) -> Option<HoldOutcome> {
        let drag = self.active.as_ref()?;
        let target = self.lists.get(&drag.target_list_node)?;
        // 1. Check if item is mounted in target list and either at target_before_key
        //    or moved to different neighbors than pre-drop (handles app normalization).
        if let Some(pos) = target.slots.iter().position(|s| s.key == drag.origin_key) {
            let cur_prev = pos
                .checked_sub(1)
                .and_then(|i| target.slots.get(i))
                .map(|s| s.key.as_str());
            let cur_next = target.slots.get(pos + 1).map(|s| s.key.as_str());
            let at_target = cur_next == drag.target_before_key.as_deref();
            let neighbors_changed = target.list_node != drag.origin_list_node
                || cur_prev != drag.prev_key.as_deref()
                || cur_next != drag.next_key.as_deref();
            if at_target || neighbors_changed {
                let s = &target.slots[pos];
                let rect = [
                    target.viewport_origin[0],
                    target.viewport_origin[1] + s.y - target.scroll_y,
                    target.viewport_size[0],
                    s.height,
                ];
                return Some(HoldOutcome::Landed(Some(rect)));
            }
        }
        // 2. Check if item was removed within the mounted span of origin_list
        //    (never fire on virtualization unmount outside mounted span!).
        if let Some(origin) = self.lists.get(&drag.origin_list_node) {
            let missing = !origin.slots.iter().any(|s| s.key == drag.origin_key);
            if missing && index_in_mounted_span(drag.origin_index, &origin.slots) {
                return Some(HoldOutcome::Gone);
            }
        }
        None
    }

    pub(super) fn snap_all_siblings_zero(&mut self, engine: &mut Engine) {
        for &row in &self.seeded_siblings {
            let key = REORDER_OFFSET_NODE_BIT | row;
            let _ = engine.snap(key, Property::Translate, Value::new(0.0, 0.0));
        }
        self.displaced_targets.clear();
        let _ = engine.frame();
    }

    pub(super) fn spring_all_siblings_zero(&mut self, engine: &mut Engine, now_s: f64) {
        let t = now_s.max(engine.now());
        let _ = engine.advance(t);
        for row in self.displaced_targets.keys().copied().collect::<Vec<_>>() {
            let key = REORDER_OFFSET_NODE_BIT | row;
            set_sibling_spring(engine, key);
            let _ = engine.observe(Change {
                node: key,
                property: Property::Translate,
                value: Value::new(0.0, 0.0),
                velocity: None,
            });
        }
        self.displaced_targets.clear();
        let _ = engine.frame();
    }

    pub(super) fn finish_to_idle(&mut self, engine: &mut Engine) {
        self.armed = None;
        self.active = None;
        self.displaced_targets.clear();
        for row in core::mem::take(&mut self.seeded_siblings) {
            engine.remove(REORDER_OFFSET_NODE_BIT | row);
        }
        engine.remove(REORDER_OVERLAY_NODE);
    }
}

pub(super) enum HoldOutcome {
    Landed(Option<[f64; 4]>),
    Gone,
}

pub(super) fn has_duplicate_keys(slots: &[ReorderSlot]) -> bool {
    let mut seen = BTreeSet::new();
    slots.iter().any(|s| !seen.insert(s.key.as_str()))
}

pub(super) fn point_in_rect(x: f64, y: f64, origin: [f64; 2], size: [f64; 2]) -> bool {
    size[0] > 0.0
        && size[1] > 0.0
        && x >= origin[0]
        && x < origin[0] + size[0]
        && y >= origin[1]
        && y < origin[1] + size[1]
}

pub(super) fn index_in_mounted_span(idx: usize, slots: &[ReorderSlot]) -> bool {
    let (Some(first), Some(last)) = (slots.first(), slots.last()) else {
        return false;
    };
    idx >= first.logical_index && idx <= last.logical_index
}

pub(super) fn find_mounted_row_node(
    lists: &BTreeMap<u64, ReorderListDesc>,
    list_node: u64,
    key: &str,
) -> Option<u64> {
    lists
        .get(&list_node)?
        .slots
        .iter()
        .find(|s| s.key == key)
        .map(|s| s.row_node)
}

pub(super) fn find_row_root_rect(
    lists: &BTreeMap<u64, ReorderListDesc>,
    list_node: u64,
    key: &str,
) -> Option<[f64; 4]> {
    let list = lists.get(&list_node)?;
    let slot = list.slots.iter().find(|s| s.key == key)?;
    Some([
        list.viewport_origin[0],
        list.viewport_origin[1] + slot.y - list.scroll_y,
        list.viewport_size[0],
        slot.height,
    ])
}

/// Resolves insertion `before_key` in `target` at unpreviewed `content_y` using
/// multi-slot monotonic scanning, boundary hysteresis, and the partial-window `None` guard.
pub(super) fn resolve_gap(
    target: &ReorderListDesc,
    content_y: f64,
    exclude_key: Option<&str>,
    current_before: Option<&str>,
) -> Option<Option<String>> {
    if target.viewport_size[0] <= 0.0 || target.viewport_size[1] <= 0.0 {
        return None;
    }
    if target.slots.is_empty() {
        // Only certify gap 0 (`None`) when the list is genuinely empty (`total_count == 0`).
        return (target.total_count == 0).then_some(None);
    }
    let others: Vec<&ReorderSlot> = target
        .slots
        .iter()
        .filter(|s| exclude_key != Some(s.key.as_str()))
        .collect();
    if others.is_empty() {
        return Some(None);
    }

    let end_mounted = target
        .slots
        .last()
        .is_some_and(|s| s.logical_index + 1 == target.total_count);
    let cur_pos = match current_before {
        Some(k) => others.iter().position(|s| s.key == k),
        None => Some(others.len()),
    };

    let mut gap = others.len();
    for (i, slot) in others.iter().enumerate() {
        if !slot.height.is_finite() || slot.height <= 0.0 {
            return None;
        }
        let mid = slot.y + slot.height * 0.5;
        let hyst = (slot.height * 0.12).min(5.0);
        let threshold = match cur_pos {
            // Crossing downward past slot `i` requires exceeding mid + hyst.
            Some(cp) if cp <= i => mid + hyst,
            // Crossing upward past slot `i` requires dropping below mid - hyst.
            Some(cp) if cp > i => mid - hyst,
            _ => mid,
        };
        if content_y < threshold {
            gap = i;
            break;
        }
    }

    if gap >= others.len() {
        if end_mounted {
            Some(None)
        } else {
            // Partial-window guard: never teleport to logical end when trailing rows are unmounted!
            Some(others.last().map(|s| s.key.clone()))
        }
    } else {
        Some(Some(others[gap].key.clone()))
    }
}

/// Computes exact Y displacement offsets for all mounted sibling rows in origin and target lists.
pub(super) fn compute_sibling_offsets(
    lists: &BTreeMap<u64, ReorderListDesc>,
    drag: &ActiveDrag,
) -> BTreeMap<u64, f64> {
    let mut out = BTreeMap::new();
    let h = drag.origin_height;
    if drag.target_list_node == drag.origin_list_node {
        let Some(list) = lists.get(&drag.origin_list_node) else {
            return out;
        };
        let origin_idx = drag.origin_index;
        let before_idx = match &drag.target_before_key {
            Some(k) => list
                .slots
                .iter()
                .find(|s| s.key == *k)
                .map_or(list.total_count, |s| s.logical_index),
            None => list.total_count,
        };
        for slot in &list.slots {
            if slot.key == drag.origin_key {
                continue;
            }
            let r = slot.logical_index;
            let offset = if before_idx <= r && r < origin_idx {
                h
            } else if origin_idx < r && r < before_idx {
                -h
            } else {
                0.0
            };
            if offset != 0.0 {
                out.insert(slot.row_node, offset);
            }
        }
    } else {
        // Cross-list: origin rows after origin_index close gap (-h); target rows at/after before open gap (+h).
        if let Some(origin) = lists.get(&drag.origin_list_node) {
            for slot in &origin.slots {
                if slot.key != drag.origin_key && slot.logical_index > drag.origin_index {
                    out.insert(slot.row_node, -h);
                }
            }
        }
        if let Some(target) = lists.get(&drag.target_list_node) {
            let before_idx = match &drag.target_before_key {
                Some(k) => target
                    .slots
                    .iter()
                    .find(|s| s.key == *k)
                    .map_or(target.total_count, |s| s.logical_index),
                None => target.total_count,
            };
            for slot in &target.slots {
                if slot.logical_index >= before_idx {
                    out.insert(slot.row_node, h);
                }
            }
        }
    }
    out
}

pub(super) fn compute_destination_delta(
    lists: &BTreeMap<u64, ReorderListDesc>,
    drag: &ActiveDrag,
) -> [f64; 2] {
    let Some(target) = lists.get(&drag.target_list_node) else {
        return [0.0, 0.0];
    };
    let dest_x = target.viewport_origin[0];
    let dest_y = if target.slots.is_empty() {
        target.viewport_origin[1]
    } else if let Some(before_k) = &drag.target_before_key {
        if let Some(slot) = target.slots.iter().find(|s| s.key == *before_k) {
            let adjust = if drag.target_list_node == drag.origin_list_node
                && slot.logical_index > drag.origin_index
            {
                -drag.origin_height
            } else {
                0.0
            };
            target.viewport_origin[1] + slot.y + adjust - target.scroll_y
        } else {
            target.viewport_origin[1]
        }
    } else {
        let last = target.slots.last().unwrap();
        let adjust = if drag.target_list_node == drag.origin_list_node {
            -drag.origin_height
        } else {
            0.0
        };
        target.viewport_origin[1] + last.y + last.height + adjust - target.scroll_y
    };
    [dest_x - drag.origin_rect[0], dest_y - drag.origin_rect[1]]
}

pub(super) fn set_sibling_spring(engine: &mut Engine, node: u64) {
    let spring = Transition::new(
        TransitionProperty::All,
        0.0,
        TimingFunction::Spring(SIBLING_SPRING),
    );
    let _ = engine.set_transitions(node, Transitions(vec![spring]));
}

pub(super) fn start_overlay_settle(
    engine: &mut Engine,
    drag: &ActiveDrag,
    target_delta: [f64; 2],
    target_opacity: f64,
    now_s: f64,
    release_vel: [f64; 2],
) {
    let t = now_s.max(engine.now());
    let _ = engine.advance(t);
    let spring = Transition::new(
        TransitionProperty::All,
        0.0,
        TimingFunction::Spring(OVERLAY_SETTLE_SPRING),
    );
    let _ = engine.set_transitions(REORDER_OVERLAY_NODE, Transitions(vec![spring]));
    let start_scale = if engine.is_still() {
        1.0
    } else {
        REORDER_LIFT_SCALE
    };
    // Seed current lifted pose before observing destination target.
    for (prop, val) in [
        (Property::Translate, Value::new(drag.dx, drag.dy)),
        (Property::Scale, Value::new(start_scale, 0.0)),
        (Property::Opacity, Value::new(1.0, 0.0)),
    ] {
        if engine.value(REORDER_OVERLAY_NODE, prop).is_none() {
            let _ = engine.observe(Change {
                node: REORDER_OVERLAY_NODE,
                property: prop,
                value: val,
                velocity: None,
            });
        }
    }
    let _ = engine.frame();
    let _ = engine.observe(Change {
        node: REORDER_OVERLAY_NODE,
        property: Property::Translate,
        value: Value::new(target_delta[0], target_delta[1]),
        velocity: Some(Value::new(release_vel[0], release_vel[1])),
    });
    let _ = engine.observe(Change {
        node: REORDER_OVERLAY_NODE,
        property: Property::Scale,
        value: Value::new(1.0, 0.0),
        velocity: None,
    });
    let _ = engine.observe(Change {
        node: REORDER_OVERLAY_NODE,
        property: Property::Opacity,
        value: Value::new(target_opacity, 0.0),
        velocity: None,
    });
    let _ = engine.frame();
}

pub(super) fn retarget_overlay_settle(
    engine: &mut Engine,
    _drag: &ActiveDrag,
    target_delta: [f64; 2],
    now_s: f64,
) {
    let t = now_s.max(engine.now());
    let _ = engine.advance(t);
    let _ = engine.observe(Change {
        node: REORDER_OVERLAY_NODE,
        property: Property::Translate,
        value: Value::new(target_delta[0], target_delta[1]),
        velocity: None,
    });
    let _ = engine.frame();
}

pub(super) fn start_overlay_fade(engine: &mut Engine, drag: &ActiveDrag, now_s: f64) {
    start_overlay_settle(engine, drag, [drag.dx, drag.dy], 0.0, now_s, [0.0, 0.0]);
}

pub(super) fn push_velocity_sample(samples: &mut Vec<(f64, f64, f64)>, t: f64, x: f64, y: f64) {
    samples.push((t, x, y));
    while samples.len() > 6 || (samples.len() > 2 && t - samples[0].0 > 0.08) {
        samples.remove(0);
    }
}

pub(super) fn measure_velocity(samples: &[(f64, f64, f64)]) -> [f64; 2] {
    if samples.len() < 2 {
        return [0.0, 0.0];
    }
    let (t0, x0, y0) = samples[0];
    let (t1, x1, y1) = *samples.last().unwrap();
    let dt = t1 - t0;
    if dt < 1e-4 {
        return [0.0, 0.0];
    }
    [
        ((x1 - x0) / dt).clamp(-4000.0, 4000.0),
        ((y1 - y0) / dt).clamp(-4000.0, 4000.0),
    ]
}
