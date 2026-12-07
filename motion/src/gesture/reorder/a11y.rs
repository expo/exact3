use super::*;

impl ReorderSession {
    /// Begins an interactive keyboard reorder session on `handle_node` (`Space`).
    pub fn key_begin(
        &mut self,
        handle_node: u64,
        now_s: f64,
        engine: &mut Engine,
    ) -> Vec<GestureProgramEvent> {
        if self.phase() == ReorderPhase::Settling {
            self.finish_to_idle(engine);
        }
        if self.phase() != ReorderPhase::Idle {
            return Vec::new();
        }
        let Some(handle) = self
            .handles
            .get(&handle_node)
            .filter(|h| !h.disabled)
            .cloned()
        else {
            return Vec::new();
        };
        let Some(list) = self.lists.get(&handle.list_node) else {
            return Vec::new();
        };
        let Some(pos) = list
            .slots
            .iter()
            .position(|s| s.row_node == handle.row_node)
        else {
            return Vec::new();
        };
        let slot = &list.slots[pos];
        if !slot.height.is_finite() || slot.height <= 0.0 {
            return Vec::new();
        }
        let prev_key = pos
            .checked_sub(1)
            .and_then(|i| list.slots.get(i))
            .map(|s| s.key.clone());
        let next_key = list.slots.get(pos + 1).map(|s| s.key.clone());
        let row_node = slot.row_node;
        self.active = Some(ActiveDrag {
            pointer_id: None,
            grab: [0.0, 0.0],
            pointer: [0.0, 0.0],
            origin_list_node: list.list_node,
            origin_list_id: list.list_id.clone(),
            origin_row_node: slot.row_node,
            origin_key: slot.key.clone(),
            origin_index: slot.logical_index,
            origin_height: slot.height,
            origin_rect: [
                list.viewport_origin[0],
                list.viewport_origin[1] + slot.y - list.scroll_y,
                list.viewport_size[0],
                slot.height,
            ],
            group: list.group.clone(),
            prev_key,
            next_key: next_key.clone(),
            target_list_node: list.list_node,
            target_before_key: next_key,
            dx: 0.0,
            dy: 0.0,
            samples: Vec::new(),
            hold_deadline_s: None,
            settling: false,
            key_mode: true,
            fading_out: false,
        });
        self.apply_preview_displacements(engine, now_s, false);
        vec![GestureProgramEvent::Haptic(HapticCue {
            node: row_node,
            kind: HapticKind::ImpactMedium,
        })]
    }

    /// Steps the active keyboard reorder session (`ArrowUp` / `ArrowDown` / `ArrowLeft` / `ArrowRight`).
    pub fn key_step(
        &mut self,
        dir: ReorderKeyDir,
        now_s: f64,
        engine: &mut Engine,
    ) -> Vec<GestureProgramEvent> {
        if self.phase() != ReorderPhase::KeyActive {
            return Vec::new();
        }
        let Some(drag) = self.active.as_ref() else {
            return Vec::new();
        };
        let mut next_list = drag.target_list_node;
        let next_before;
        match dir {
            ReorderKeyDir::Up | ReorderKeyDir::Down => {
                let Some(target) = self.lists.get(&drag.target_list_node) else {
                    return Vec::new();
                };
                // Build ordered non-origin keys in the target list.
                let others: Vec<&ReorderSlot> = target
                    .slots
                    .iter()
                    .filter(|s| {
                        !(target.list_node == drag.origin_list_node && s.key == drag.origin_key)
                    })
                    .collect();
                let at_end_allowed = target.slots.is_empty() && target.total_count == 0
                    || target
                        .slots
                        .last()
                        .is_some_and(|s| s.logical_index + 1 == target.total_count);
                let cur_idx = match &drag.target_before_key {
                    Some(k) => others
                        .iter()
                        .position(|s| s.key == *k)
                        .unwrap_or(others.len()),
                    None => others.len(),
                };
                let new_idx = match dir {
                    ReorderKeyDir::Up => cur_idx.saturating_sub(1),
                    ReorderKeyDir::Down => {
                        let max_idx = if at_end_allowed {
                            others.len()
                        } else {
                            others.len().saturating_sub(1)
                        };
                        (cur_idx + 1).min(max_idx)
                    }
                    _ => cur_idx,
                };
                next_before = others.get(new_idx).map(|s| s.key.clone());
            }
            ReorderKeyDir::PrevList | ReorderKeyDir::NextList => {
                let Some(group) = &drag.group else {
                    return Vec::new();
                };
                let peer_lists: Vec<u64> = self
                    .list_order
                    .iter()
                    .copied()
                    .filter(|id| {
                        self.lists.get(id).is_some_and(|l| {
                            l.group.as_deref() == Some(group.as_str())
                                && (*id == drag.origin_list_node
                                    || !l.slots.iter().any(|s| s.key == drag.origin_key))
                        })
                    })
                    .collect();
                let Some(cur) = peer_lists
                    .iter()
                    .position(|&id| id == drag.target_list_node)
                else {
                    return Vec::new();
                };
                let next_pos = match dir {
                    ReorderKeyDir::PrevList => cur.saturating_sub(1),
                    ReorderKeyDir::NextList => (cur + 1).min(peer_lists.len().saturating_sub(1)),
                    _ => cur,
                };
                if next_pos == cur {
                    return Vec::new();
                }
                next_list = peer_lists[next_pos];
                let dest = &self.lists[&next_list];
                next_before = dest
                    .slots
                    .iter()
                    .find(|s| !(next_list == drag.origin_list_node && s.key == drag.origin_key))
                    .map(|s| s.key.clone());
            }
        }
        let changed = {
            let drag = self.active.as_mut().unwrap();
            let c = drag.target_list_node != next_list || drag.target_before_key != next_before;
            drag.target_list_node = next_list;
            drag.target_before_key = next_before;
            c
        };
        if !changed {
            return Vec::new();
        }
        self.apply_preview_displacements(engine, now_s, false);
        vec![GestureProgramEvent::Haptic(HapticCue {
            node: next_list,
            kind: HapticKind::Selection,
        })]
    }

    /// Commits the active keyboard reorder session (`Space` / `Enter`).
    pub fn key_drop(&mut self, now_s: f64, engine: &mut Engine) -> Vec<GestureProgramEvent> {
        if self.phase() != ReorderPhase::KeyActive {
            return Vec::new();
        }
        if let Some(drag) = self.active.as_mut() {
            drag.key_mode = false;
        }
        let evs = self.commit_or_settle_drop(now_s, engine);
        if self.phase() == ReorderPhase::Settling {
            self.finish_to_idle(engine);
        }
        evs
    }

    /// Cancels the active keyboard reorder session (`Escape`) with zero commit.
    pub fn key_cancel(&mut self, now_s: f64, engine: &mut Engine) -> Vec<GestureProgramEvent> {
        if self.phase() != ReorderPhase::KeyActive {
            return Vec::new();
        }
        self.cancel(now_s, engine)
    }

    /// Computes available atomic screen-reader actions for `handle_node`.
    pub fn available_actions(&self, handle_node: u64) -> ReorderAvailableActions {
        let Some(handle) = self.handles.get(&handle_node).filter(|h| !h.disabled) else {
            return ReorderAvailableActions::default();
        };
        let Some(list) = self.lists.get(&handle.list_node) else {
            return ReorderAvailableActions::default();
        };
        let Some(slot) = list.slots.iter().find(|s| s.row_node == handle.row_node) else {
            return ReorderAvailableActions::default();
        };
        let can_move_up = slot.logical_index > 0;
        let can_move_down = slot.logical_index + 1 < list.total_count;
        let target_lists = match &list.group {
            Some(group) => self
                .list_order
                .iter()
                .filter_map(|id| self.lists.get(id))
                .filter(|l| {
                    l.list_node != list.list_node
                        && l.group.as_deref() == Some(group.as_str())
                        && !l.slots.iter().any(|s| s.key == slot.key)
                })
                .map(|l| (l.list_node, l.list_id.clone()))
                .collect(),
            None => Vec::new(),
        };
        ReorderAvailableActions {
            can_move_up,
            can_move_down,
            target_lists,
        }
    }

    /// Executes one atomic screen-reader reorder action and returns the resulting commit event.
    pub fn step_action(
        &mut self,
        handle_node: u64,
        action: ReorderStepAction,
        _now_s: f64,
        _engine: &mut Engine,
    ) -> Option<GestureProgramEvent> {
        let handle = self.handles.get(&handle_node).filter(|h| !h.disabled)?;
        let list = self.lists.get(&handle.list_node)?;
        let pos = list
            .slots
            .iter()
            .position(|s| s.row_node == handle.row_node)?;
        let slot = &list.slots[pos];
        let (target_list_node, to_list_id, before_key) = match action {
            ReorderStepAction::MoveUp => {
                if pos == 0 {
                    return None;
                }
                (
                    list.list_node,
                    list.list_id.clone(),
                    Some(list.slots[pos - 1].key.clone()),
                )
            }
            ReorderStepAction::MoveDown => {
                if pos + 1 >= list.slots.len() {
                    return None;
                }
                let before = if pos + 2 < list.slots.len() {
                    Some(list.slots[pos + 2].key.clone())
                } else if list.slots[pos + 1].logical_index + 1 == list.total_count {
                    None
                } else {
                    return None;
                };
                (list.list_node, list.list_id.clone(), before)
            }
            ReorderStepAction::MoveToList(dest_node) => {
                let group = list.group.as_deref()?;
                let dest = self.lists.get(&dest_node)?;
                if dest.list_node == list.list_node
                    || dest.group.as_deref() != Some(group)
                    || dest.slots.iter().any(|s| s.key == slot.key)
                {
                    return None;
                }
                let at_end = dest.slots.is_empty() && dest.total_count == 0
                    || dest
                        .slots
                        .last()
                        .is_some_and(|s| s.logical_index + 1 == dest.total_count);
                let before = if at_end {
                    None
                } else {
                    dest.slots.first().map(|s| s.key.clone())
                };
                (dest.list_node, dest.list_id.clone(), before)
            }
        };
        let commit = GestureCommit {
            node: target_list_node,
            kind: GestureCommitKind::ReorderDrop(Box::new(ReorderDropCommit {
                item_key: slot.key.clone(),
                before_key,
                from_list_id: list.list_id.clone(),
                to_list_id,
            })),
        };
        if !commit.is_valid() {
            return None;
        }
        Some(GestureProgramEvent::Commit(commit))
    }
}
