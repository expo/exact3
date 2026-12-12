//! Scene delta wire encoding for [`Session`].

use exact_scene::{
    flag, state, Authored, ClipRect, Font, Heading, Kind, Label, Paint, Revision, Role, Snapshot,
    Table, Text, TextColour, TextStyle,
};
#[cfg(all(exact_native, exact_scene_admission))]
use exact_scene::{ColourScope, ScopeScheme};
#[cfg(exact_native)]
use exact_scene::{Effect, FieldHints, Gesture, Material};
#[cfg(exact_canvas_images)]
use exact_scene::{ImageSource, ImageStyle};
use std::collections::{BTreeSet, HashMap};

#[cfg(exact_native)]
use crate::material;
use crate::{Session, FLAG_COVERED, FLAG_DIALOG_ROOT, MAX_SCENE_DEPTH};

pub(crate) const MASK_GEOM: u8 = 1 << 0;
const KIND_VIDEO: u8 = 7;
pub(crate) const MASK_PAINT: u8 = 1 << 1;
pub(crate) const MASK_TEXT_STYLE: u8 = 1 << 2;
pub(crate) const MASK_CLIP: u8 = 1 << 3;
pub(crate) const MASK_SCROLL: u8 = 1 << 4;
pub(crate) const MASK_CHILDREN: u8 = 1 << 5;
pub(crate) const MASK_TEXT_STR: u8 = 1 << 6;
pub(crate) const MASK_META_STR: u8 = 1 << 7;
pub(crate) const MASK_ALL: u8 = 0xFF;

impl Session {
    pub(crate) fn encode_whole_from_snapshot(&mut self, revision: u64, generation: u32) {
        self.sent_nodes.clear();
        self.sent_children.clear();
        #[cfg(all(exact_native, exact_scene_admission))]
        self.sent_schemes.clear();
        self.cover_roots = self.snapshot.cover_roots().collect();
        let mut node_ids = Vec::new();
        for id in self.snapshot.all_reading_order() {
            node_ids.push((id, MASK_ALL));
            #[cfg(all(exact_native, exact_scene_admission))]
            if let Some((scope, _)) = self.snapshot.row::<ColourScope>(id) {
                if scope.scheme != ScopeScheme::Inherit as u32 {
                    self.sent_schemes.insert(id, scope.scheme);
                }
            }
        }
        #[allow(unused_mut)]
        let mut gestures: Vec<(u32, String)> = Vec::new();
        #[cfg(exact_native)]
        for &(id, _) in &node_ids {
            if let Some((_, spec)) = self.snapshot.row::<Gesture>(id) {
                if !spec.is_empty() {
                    gestures.push((id, spec.clone()));
                }
            }
        }
        #[cfg(all(exact_native, exact_dialogs))]
        let _ = self.dialogs.update_hidden_roots(&self.snapshot, None, true);
        self.encode_nodes(
            revision,
            generation,
            true,
            None,
            &[],
            &[],
            &node_ids,
            &gestures,
            &[],
        );
    }

    #[cfg(all(exact_native, exact_dialogs))]
    pub(crate) fn encode_dialog_tail_only(&mut self, revision: u64, generation: u32) {
        self.encode_nodes(revision, generation, false, None, &[], &[], &[], &[], &[]);
    }

    pub(crate) fn encode_delta(&mut self, rev: &Revision, renewed: &[u32], force_whole: bool) {
        let whole = rev.header.whole != 0 || force_whole;
        let removed: Vec<u32> = rev
            .removals
            .iter()
            .filter(|r| r.table == Table::Node as u32)
            .map(|r| r.key as u32)
            .collect();
        if whole {
            self.sent_nodes.clear();
            self.sent_children.clear();
            #[cfg(all(exact_native, exact_scene_admission))]
            self.sent_schemes.clear();
            self.scrollables.clear();
            for id in self.snapshot.all_reading_order() {
                if self
                    .snapshot
                    .item(id)
                    .is_some_and(|i| i.node.flags & flag::SCROLLS != 0)
                {
                    self.scrollables.insert(id);
                }
                #[cfg(all(exact_native, exact_scene_admission))]
                if let Some((scope, _)) = self.snapshot.row::<ColourScope>(id) {
                    if scope.scheme != ScopeScheme::Inherit as u32 {
                        self.sent_schemes.insert(id, scope.scheme);
                    }
                }
            }
        } else {
            for &id in &removed {
                self.sent_nodes.remove(&id);
                self.sent_children.remove(&id);
                #[cfg(all(exact_native, exact_scene_admission))]
                self.sent_schemes.remove(&id);
                self.scrollables.remove(&id);
            }
            for n in &rev.nodes {
                if n.flags & flag::SCROLLS != 0 {
                    self.scrollables.insert(n.node);
                } else {
                    self.scrollables.remove(&n.node);
                }
            }
        }

        let covered = self.snapshot.cover_roots().collect();
        #[cfg(all(exact_native, exact_dialogs))]
        let flipped_dialogs = self
            .dialogs
            .update_hidden_roots(&self.snapshot, Some(rev), whole);
        let snapshot = &self.snapshot;
        let mut masks: HashMap<u32, u8> = HashMap::with_capacity(rev.nodes.len() + 16);
        let mut order: Vec<u32> = Vec::with_capacity(rev.nodes.len() + 16);
        let mut add_mask = |id: u32, bit: u8| {
            if snapshot.item(id).is_none() {
                return;
            }
            let entry = masks.entry(id).or_insert_with(|| {
                order.push(id);
                0
            });
            *entry |= bit;
        };

        if !whole {
            for &id in self.cover_roots.symmetric_difference(&covered) {
                add_mask(id, MASK_GEOM);
            }
            #[cfg(all(exact_native, exact_dialogs))]
            for id in flipped_dialogs {
                add_mask(id, MASK_GEOM);
            }
            for &id in renewed {
                add_mask(id, MASK_ALL);
            }
            // Only re-encode scrollables whose descendants changed, after removals, or when quiet
            // intervals shifted; avoids walking unchanged subtrees on unrelated single-node edits.
            let mut touched_scrolls: BTreeSet<u32> = BTreeSet::new();
            if removed.is_empty() {
                for n in &rev.nodes {
                    let mut cur = n.node;
                    for _ in 0..MAX_SCENE_DEPTH {
                        if let Some(item) = snapshot.item(cur) {
                            if item.node.flags & flag::SCROLLS != 0 {
                                touched_scrolls.insert(cur);
                            }
                        }
                        let Some(p) = snapshot.parent(cur) else {
                            break;
                        };
                        if p == 0 {
                            break;
                        }
                        cur = p;
                    }
                }
            }
            let scrollable_ids: Vec<u32> = self.scrollables.iter().copied().collect();
            for id in scrollable_ids {
                if snapshot.item(id).is_some() {
                    let q = self
                        .quiet_interval(id)
                        .unwrap_or((f32::INFINITY, f32::NEG_INFINITY));
                    let qbits = (q.0.to_bits(), q.1.to_bits());
                    let quiet_changed = self.prev_quiet.insert(id, qbits) != Some(qbits);
                    if !removed.is_empty() || quiet_changed || touched_scrolls.contains(&id) {
                        add_mask(id, MASK_SCROLL);
                    }
                }
            }
            for n in &rev.nodes {
                add_mask(n.node, MASK_GEOM | MASK_CHILDREN);
            }
            for row in &rev.roles {
                add_mask(row.node, MASK_GEOM);
            }
            for row in &rev.paints {
                add_mask(row.node, MASK_PAINT);
            }
            for row in &rev.colours {
                add_mask(row.node, MASK_TEXT_STYLE);
            }
            for row in &rev.fonts {
                add_mask(row.node, MASK_TEXT_STYLE);
            }
            for row in &rev.headings {
                add_mask(row.node, MASK_TEXT_STYLE);
            }
            for row in &rev.typography {
                add_mask(row.node, MASK_TEXT_STYLE);
            }
            #[cfg(exact_native)]
            for row in &rev.effects {
                add_mask(row.node, MASK_TEXT_STYLE);
            }
            #[cfg(exact_native)]
            for row in &rev.materials {
                add_mask(row.node, MASK_PAINT);
            }
            #[cfg(all(exact_native, exact_scene_admission))]
            for id in material::collect_scope_invalidations(snapshot, rev, &mut self.sent_schemes) {
                add_mask(id, MASK_PAINT | MASK_TEXT_STYLE | MASK_META_STR);
            }
            #[cfg(exact_canvas_images)]
            for row in &rev.images {
                add_mask(row.node, MASK_META_STR);
            }
            for row in &rev.clips {
                add_mask(row.node, MASK_CLIP);
            }
            for row in &rev.texts {
                add_mask(row.node, MASK_TEXT_STR);
            }
            for row in &rev.labels {
                add_mask(row.node, MASK_META_STR);
            }
            #[cfg(exact_native)]
            for row in &rev.fields {
                add_mask(row.node, MASK_META_STR);
            }
            #[cfg(exact_canvas_images)]
            for row in &rev.imagery {
                add_mask(row.node, MASK_TEXT_STYLE);
            }
            for r in &rev.removals {
                let id = r.key as u32;
                let bit = match r.table {
                    t if t == Table::Authored as u32 => MASK_GEOM,
                    t if t == Table::Paint as u32 => MASK_PAINT,
                    t if t == Table::TextColour as u32
                        || t == Table::Font as u32
                        || t == Table::Heading as u32
                        || t == Table::TextStyle as u32 =>
                    {
                        MASK_TEXT_STYLE
                    }
                    #[cfg(exact_native)]
                    t if t == Table::Effect as u32 => MASK_TEXT_STYLE,
                    #[cfg(exact_native)]
                    t if t == Table::Material as u32 => MASK_PAINT,
                    #[cfg(exact_canvas_images)]
                    t if t == Table::ImageStyle as u32 => MASK_TEXT_STYLE,
                    t if t == Table::ClipRect as u32 => MASK_CLIP,
                    t if t == Table::Text as u32 => MASK_TEXT_STR,
                    t if t == Table::Label as u32 => MASK_META_STR,
                    #[cfg(exact_native)]
                    t if t == Table::FieldHints as u32 => MASK_META_STR,
                    #[cfg(exact_canvas_images)]
                    t if t == Table::ImageSource as u32 => MASK_META_STR,
                    _ => 0,
                };
                if bit != 0 {
                    add_mask(id, bit);
                }
            }
        }
        self.cover_roots = covered;

        self.roots.clear();
        let root_count = (rev.header.roots as usize).min(rev.children.len());
        self.roots.extend_from_slice(&rev.children[..root_count]);

        let mut node_entries: Vec<(u32, u8)> = Vec::with_capacity(order.len().max(rev.nodes.len()));
        if whole {
            let mut seen: BTreeSet<u32> = BTreeSet::new();
            let mut stack: Vec<u32> = self.roots.iter().rev().copied().collect();
            while let Some(id) = stack.pop() {
                if seen.insert(id) {
                    node_entries.push((id, MASK_ALL));
                    if let Some(item) = self.snapshot.item(id) {
                        for &c in item.children.iter().rev() {
                            stack.push(c);
                        }
                    }
                }
            }
        } else {
            #[cfg(test)]
            let force_full = self.seed_force_full_delta;
            #[cfg(not(test))]
            let force_full = false;
            for id in order {
                let Some(item) = self.snapshot.item(id) else {
                    continue;
                };
                let mut mask = masks.get(&id).copied().unwrap_or(0);
                let is_new = self.sent_nodes.get(&id) != Some(&item.node.generation);
                if force_full || is_new {
                    mask = MASK_ALL;
                } else {
                    if mask & MASK_CHILDREN != 0
                        && self.sent_children.get(&id).map(Vec::as_slice)
                            == Some(item.children.as_slice())
                    {
                        mask &= !MASK_CHILDREN;
                    }
                    if item.node.flags & flag::SCROLLS != 0 {
                        mask |= MASK_SCROLL;
                    }
                }
                if mask != 0 {
                    node_entries.push((id, mask));
                }
            }
        }

        #[allow(unused_mut)]
        let mut gesture_updates: Vec<(u32, String)> = Vec::new();
        #[allow(unused_mut)]
        let mut removed_gestures: Vec<u32> = Vec::new();
        #[cfg(exact_native)]
        {
            if whole {
                for &(id, _) in &node_entries {
                    if let Some((_, spec)) = self.snapshot.row::<Gesture>(id) {
                        if !spec.is_empty() {
                            gesture_updates.push((id, spec.clone()));
                        }
                    }
                }
            } else {
                let mut g_seen: BTreeSet<u32> = BTreeSet::new();
                for row in &rev.gestures {
                    if g_seen.insert(row.node) {
                        if let Some((_, spec)) = self.snapshot.row::<Gesture>(row.node) {
                            gesture_updates.push((row.node, spec.clone()));
                        }
                    }
                }
                for &(id, mask) in &node_entries {
                    if mask == MASK_ALL && g_seen.insert(id) {
                        if let Some((_, spec)) = self.snapshot.row::<Gesture>(id) {
                            if !spec.is_empty() {
                                gesture_updates.push((id, spec.clone()));
                            }
                        }
                    }
                }
                for r in &rev.removals {
                    if r.table == Table::Gesture as u32 {
                        let id = r.key as u32;
                        if self.snapshot.row::<Gesture>(id).is_none() {
                            removed_gestures.push(id);
                        }
                    }
                }
            }
        }

        self.encode_nodes(
            rev.header.revision,
            rev.header.generation,
            whole,
            Some(rev),
            &removed,
            renewed,
            &node_entries,
            &gesture_updates,
            &removed_gestures,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_nodes(
        &mut self,
        revision: u64,
        generation: u32,
        whole: bool,
        _rev: Option<&Revision>,
        removed: &[u32],
        renewed: &[u32],
        node_entries: &[(u32, u8)],
        gesture_updates: &[(u32, String)],
        removed_gestures: &[u32],
    ) {
        // The engine reads every identifier in the scene, so ask only for a delta that writes one.
        let writes_ids = (node_entries.iter()).any(|&(_, mask)| mask & MASK_META_STR != 0);
        #[cfg(all(exact_native, exact_dialogs))]
        let writes_ids = writes_ids || !self.dialogs.hidden_roots.is_empty();
        if writes_ids {
            let mut fresh = HashMap::new();
            let next = (self.engine).test_identifiers(self.test_id_cursor, |_, id, name| {
                fresh.insert(id, name.to_owned());
            });
            if let Some(cursor) = next {
                (self.test_id_cursor, self.test_ids) = (Some(cursor), fresh);
            }
        }
        let host_dark = self.dark;
        #[cfg(test)]
        let ignore_colour_scope = self.seed_ignore_colour_scope;
        #[cfg(not(test))]
        let ignore_colour_scope = false;
        let mut buf = std::mem::take(&mut self.delta_buf);
        buf.clear();
        push_u64(&mut buf, revision);
        push_u32(&mut buf, generation);
        buf.push(u8::from(whole));

        push_u32(&mut buf, self.roots.len() as u32);
        for &r in &self.roots {
            push_u32(&mut buf, r);
        }

        push_u32(&mut buf, removed.len() as u32);
        for &id in removed {
            push_u32(&mut buf, id);
        }

        push_u32(&mut buf, renewed.len() as u32);
        for &id in renewed {
            push_u32(&mut buf, id);
        }

        push_u32(&mut buf, node_entries.len() as u32);
        for &(id, mask) in node_entries {
            let Some(item) = self.snapshot.item(id) else {
                continue;
            };
            let n = &item.node;
            self.sent_nodes.insert(id, n.generation);
            if mask & MASK_CHILDREN != 0 {
                self.sent_children.insert(id, item.children.clone());
            }

            push_u32(&mut buf, id);
            buf.push(mask);
            let dark = if mask & (MASK_PAINT | MASK_TEXT_STYLE | MASK_META_STR) != 0 {
                #[cfg(exact_native)]
                {
                    material::effective_dark(&self.snapshot, id, host_dark, ignore_colour_scope)
                }
                #[cfg(not(exact_native))]
                {
                    let _ = ignore_colour_scope;
                    host_dark
                }
            } else {
                host_dark
            };

            if mask & MASK_GEOM != 0 {
                let role = wire_role(self.snapshot.role(id).unwrap_or(Role::None));
                let parent = self.snapshot.parent(id).unwrap_or(0);
                let ax = self
                    .snapshot
                    .row::<Authored>(id)
                    .map_or(0, |(a, _)| a.state);
                #[cfg(all(exact_native, exact_dialogs))]
                let is_dialog_root = self.dialogs.hidden_roots.contains(&id);
                #[cfg(not(all(exact_native, exact_dialogs)))]
                let is_dialog_root = false;
                let covered = self.cover_roots.contains(&id);
                let wire_flags = n.flags
                    | (u32::from(ax & state::SELECTED != 0) << 20)
                    | (u32::from(ax & state::CHECKED != 0) << 21)
                    | (u32::from(ax & state::PRESSED != 0) << 22)
                    | (u32::from(ax & state::EXPANDED != 0) << 23)
                    | (u32::from(ax & state::HIDDEN != 0) << 24)
                    | if covered { FLAG_COVERED } else { 0 }
                    | if is_dialog_root { FLAG_DIALOG_ROOT } else { 0 };
                let wire_kind = if n.kind == Kind::Video as u32 {
                    KIND_VIDEO
                } else {
                    match n.kind {
                        k if k == Kind::Box as u32 => 0,
                        k if k == Kind::Text as u32 => 1,
                        k if k == Kind::Pressable as u32 => 2,
                        k if k == Kind::Button as u32 => 3,
                        k if k == Kind::Field as u32 => 4,
                        k if k == Kind::Scroll as u32 => 5,
                        #[cfg(exact_canvas_images)]
                        k if k == Kind::Image as u32 => 6,
                        _ => 0,
                    }
                };
                push_u32(&mut buf, n.generation);
                buf.push(wire_kind);
                buf.push(role);
                push_u32(&mut buf, wire_flags);
                push_u32(&mut buf, parent);
                push_f32(&mut buf, n.x);
                push_f32(&mut buf, n.y);
                push_f32(&mut buf, n.width);
                push_f32(&mut buf, n.height);
                buf.push(u8::from(covered || self.snapshot.authored_inert(id)));
            }

            if mask & MASK_PAINT != 0 {
                #[allow(unused_mut)]
                let (
                    mut bg,
                    mut top,
                    mut right,
                    mut bottom,
                    mut left,
                    mut bt,
                    mut br,
                    mut bb,
                    mut bl,
                    tl_x,
                    tr_x,
                    br_x,
                    bl_x,
                ) = if let Some((p, _)) = self.snapshot.row::<Paint>(id) {
                    (
                        if dark {
                            p.background_dark
                        } else {
                            p.background_light
                        },
                        p.top,
                        p.right,
                        p.bottom,
                        p.left,
                        if dark { p.top_dark } else { p.top_light },
                        if dark { p.right_dark } else { p.right_light },
                        if dark { p.bottom_dark } else { p.bottom_light },
                        if dark { p.left_dark } else { p.left_light },
                        p.top_left_x,
                        p.top_right_x,
                        p.bottom_right_x,
                        p.bottom_left_x,
                    )
                } else {
                    (0, 0.0, 0.0, 0.0, 0.0, 0, 0, 0, 0, 0.0, 0.0, 0.0, 0.0)
                };
                #[cfg(exact_native)]
                if let Some((mat, _)) = self.snapshot.row::<Material>(id) {
                    material::apply_material_fallback(
                        mat,
                        dark,
                        &mut bg,
                        &mut top,
                        &mut right,
                        &mut bottom,
                        &mut left,
                        &mut bt,
                        &mut br,
                        &mut bb,
                        &mut bl,
                    );
                }
                if bg == 0 && n.kind == Kind::Field as u32 {
                    bg = if dark { 0x1E29_3BFF } else { 0xF1F5_F9FF };
                }
                push_u32(&mut buf, rgba_to_argb(bg));
                push_f32(&mut buf, top);
                push_f32(&mut buf, right);
                push_f32(&mut buf, bottom);
                push_f32(&mut buf, left);
                push_u32(&mut buf, rgba_to_argb(bt));
                push_u32(&mut buf, rgba_to_argb(br));
                push_u32(&mut buf, rgba_to_argb(bb));
                push_u32(&mut buf, rgba_to_argb(bl));
                push_f32(&mut buf, tl_x);
                push_f32(&mut buf, tr_x);
                push_f32(&mut buf, br_x);
                push_f32(&mut buf, bl_x);
            }

            if mask & MASK_TEXT_STYLE != 0 {
                let mut text_color = self.snapshot.row::<TextColour>(id).map_or(0u32, |(c, _)| {
                    rgba_to_argb(if dark { c.dark } else { c.light })
                });
                let font_size = self
                    .snapshot
                    .row::<Font>(id)
                    .map(|(f, _)| f.size)
                    .or_else(|| self.snapshot.row::<Heading>(id).map(|(h, _)| h.size))
                    .unwrap_or(0.0);
                let mut font_weight: u16 = self
                    .snapshot
                    .row::<Heading>(id)
                    .map_or(400, |(h, _)| h.weight as u16);
                #[allow(unused_mut)]
                let mut line_height = 0.0f32;
                let mut text_align = 0u8;
                #[allow(unused_mut)]
                let mut tabular_nums = 0u8;
                #[allow(unused_mut)]
                let mut font_family = 0u16;
                #[allow(unused_mut)]
                let mut italic = 0u8;
                #[allow(unused_mut)]
                let mut opacity = 1.0f32;
                #[cfg(exact_canvas_images)]
                let object_fit = self.snapshot.row::<ImageStyle>(id).map_or(0u8, |(s, _)| {
                    if s.tint != 0 {
                        text_color = rgba_to_argb(if dark { s.dark } else { s.light });
                    }
                    s.fit.saturating_sub(1) as u8
                });
                #[cfg(exact_canvas_images)]
                if text_color == 0
                    && n.kind == Kind::Image as u32
                    && self
                        .snapshot
                        .row::<ImageSource>(id)
                        .is_some_and(|(src, _)| src.kind == 2)
                {
                    text_color = if dark { 0xFFF8FAFC } else { 0xFF0F172A };
                }
                #[cfg(not(exact_canvas_images))]
                let object_fit = 0u8;

                if let Some((ts, _)) = self.snapshot.row::<TextStyle>(id) {
                    if ts.weight != 0 {
                        font_weight = ts.weight as u16;
                    }
                    text_align = match ts.alignment {
                        2 => 1,
                        3 | 6 => 2,
                        _ => 0,
                    };
                    #[cfg(exact_typography)]
                    {
                        if ts.line_height_set != 0 {
                            line_height = ts.line_height;
                        }
                        if ts.numeric & 1 != 0 {
                            tabular_nums = 1;
                        }
                        font_family = ts.family.min(u32::from(u16::MAX)) as u16;
                        if ts.slant != 0 {
                            italic = 1;
                        }
                    }
                }
                #[cfg(exact_native)]
                if let Some((ef, _)) = self.snapshot.row::<Effect>(id) {
                    opacity = ef.opacity;
                }
                if text_color == 0 && (n.kind == Kind::Text as u32 || n.kind == Kind::Field as u32)
                {
                    text_color = if dark { 0xFFF8FAFC } else { 0xFF0F172A };
                }

                push_u32(&mut buf, text_color);
                push_f32(&mut buf, font_size);
                push_u16(&mut buf, font_weight);
                push_f32(&mut buf, line_height);
                buf.push(text_align);
                buf.push(tabular_nums | (italic << 1));
                push_f32(&mut buf, opacity);
                buf.push(object_fit);
                push_u16(&mut buf, font_family);
            }

            if mask & MASK_CLIP != 0 {
                if let Some((clip, _)) = self.snapshot.row::<ClipRect>(id) {
                    buf.push(1);
                    push_f32(&mut buf, clip.x);
                    push_f32(&mut buf, clip.y);
                    push_f32(&mut buf, clip.width);
                    push_f32(&mut buf, clip.height);
                } else {
                    buf.push(0);
                    for _ in 0..4 {
                        push_f32(&mut buf, 0.0);
                    }
                }
            }

            if mask & MASK_SCROLL != 0 {
                let (content_w, content_h, quiet_lo, quiet_hi) = if n.flags & flag::SCROLLS != 0 {
                    let (ew, eh) = scroll_extent(&self.snapshot, &item.children, 0.0, 0.0);
                    let (lo, hi) = self
                        .quiet_interval(id)
                        .unwrap_or((f32::INFINITY, f32::NEG_INFINITY));
                    (ew.max(n.width), eh.max(n.height), lo, hi)
                } else {
                    (0.0, 0.0, f32::INFINITY, f32::NEG_INFINITY)
                };
                push_f32(&mut buf, content_w);
                push_f32(&mut buf, content_h);
                push_f32(&mut buf, quiet_lo);
                push_f32(&mut buf, quiet_hi);
            }

            if mask & MASK_CHILDREN != 0 {
                push_u32(&mut buf, item.children.len() as u32);
                for &c in &item.children {
                    push_u32(&mut buf, c);
                }
            }

            if mask & MASK_TEXT_STR != 0 {
                let text = self
                    .snapshot
                    .row::<Text>(id)
                    .map_or("", |(_, s)| s.as_str());
                push_str(&mut buf, text);
            }

            if mask & MASK_META_STR != 0 {
                let label = self
                    .snapshot
                    .row::<Label>(id)
                    .map_or("", |(_, s)| s.as_str());
                let test_id = self.test_ids.get(&id).map_or("", String::as_str);
                #[cfg(exact_canvas_images)]
                let encoded_symbol: Option<String> =
                    self.snapshot.row::<ImageSource>(id).and_then(|(src, s)| {
                        if src.kind == 2 {
                            Some(crate::symbols::encode_symbol(s).unwrap_or_default())
                        } else {
                            None
                        }
                    });
                #[cfg(exact_canvas_images)]
                let image_url = match encoded_symbol.as_deref() {
                    Some(vec_spec) => vec_spec,
                    None => self
                        .snapshot
                        .row::<ImageSource>(id)
                        .map_or("", |(_, s)| s.as_str()),
                };
                #[cfg(not(exact_canvas_images))]
                let image_url = "";
                #[cfg(exact_native)]
                let placeholder = self
                    .snapshot
                    .row::<FieldHints>(id)
                    .map_or("", |(_, s)| s.as_str());
                #[cfg(not(exact_native))]
                let placeholder = "";
                push_str(&mut buf, label);
                push_str(&mut buf, test_id);
                push_str(&mut buf, image_url);
                push_str(&mut buf, placeholder);
                crate::fields::encode_field_hints(&mut buf, &self.snapshot, id, dark, false);
            }
        }

        crate::gestures::encode_gesture_tail(
            &mut buf,
            whole,
            removed,
            gesture_updates,
            removed_gestures,
            &mut self.gesture_nodes,
            &mut self.prev_gesture_styles,
            &self.snapshot,
        );
        let col_rects = self.column_rects();
        let entry_rows = crate::entries_delta::extract_entries(&self.snapshot, &col_rects);
        crate::entries_delta::encode_entries_tail(&mut buf, &entry_rows);
        #[cfg(all(feature = "tier2-text", exact_tier2_text))]
        crate::tier2_text::encode_glyph_lines_tail(
            &mut buf,
            whole,
            _rev,
            &self.snapshot,
            &self.engine,
            &node_entries,
            &mut self.tier2_delta,
        );
        #[cfg(all(exact_native, exact_video))]
        crate::video::encode_video_tail(
            &mut buf,
            whole,
            _rev,
            &self.snapshot,
            &node_entries,
            &mut self.live_videos,
        );
        #[cfg(all(exact_native, exact_dialogs))]
        {
            let force_emit = self.dialogs.pending_tail_sync;
            self.dialogs.pending_tail_sync = false;
            crate::dialogs::encode_dialog_tail(
                &mut buf,
                whole,
                force_emit,
                &self.snapshot,
                &self.test_ids,
                &mut self.dialogs,
            );
        }

        self.delta_buf = buf;
    }
}

fn scroll_extent(snap: &Snapshot, ids: &[u32], ox: f32, oy: f32) -> (f32, f32) {
    let mut mw = 0.0f32;
    let mut mh = 0.0f32;
    for &id in ids {
        let Some(item) = snap.item(id) else {
            continue;
        };
        let x = ox + item.node.x;
        let y = oy + item.node.y;
        mw = mw.max(x + item.node.width);
        mh = mh.max(y + item.node.height);
        if item.node.flags & flag::SCROLLS == 0 && !item.children.is_empty() {
            let (iw, ih) = scroll_extent(snap, &item.children, x, y);
            mw = mw.max(iw);
            mh = mh.max(ih);
        }
    }
    (mw, mh)
}

#[inline]
pub fn wire_role(role: Role) -> u8 {
    let raw = role as u8;
    #[cfg(not(exact_canvas_images))]
    if raw >= 6 {
        return raw + 1;
    }
    raw
}

#[inline]
pub(crate) fn rgba_to_argb(rgba: u32) -> u32 {
    if rgba == 0 {
        0
    } else {
        ((rgba & 0xFF) << 24) | (rgba >> 8)
    }
}

#[inline]
fn push_u16(buf: &mut Vec<u8>, v: u16) {
    buf.extend_from_slice(&v.to_le_bytes());
}

#[inline]
fn push_u32(buf: &mut Vec<u8>, v: u32) {
    buf.extend_from_slice(&v.to_le_bytes());
}

#[inline]
fn push_u64(buf: &mut Vec<u8>, v: u64) {
    buf.extend_from_slice(&v.to_le_bytes());
}

#[inline]
fn push_f32(buf: &mut Vec<u8>, v: f32) {
    buf.extend_from_slice(&v.to_le_bytes());
}

#[inline]
fn push_str(buf: &mut Vec<u8>, s: &str) {
    let bytes = s.as_bytes();
    push_u32(buf, bytes.len() as u32);
    buf.extend_from_slice(bytes);
}
