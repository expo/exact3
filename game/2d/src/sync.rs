//! Synchronization state, glyph payload caching, and sprite/part record updates.

use super::*;

#[derive(Default)]
pub(crate) struct GlyphCache {
    #[cfg(debug_assertions)]
    indexed: Vec<u8>,
    pub(crate) slots: Vec<(PayloadId, [u8; PAYLOAD])>,
}

impl GlyphCache {
    pub(crate) fn get(&self, id: PayloadId) -> Option<&[u8; PAYLOAD]> {
        self.slots
            .binary_search_by_key(&id, |(held, _)| *held)
            .ok()
            .map(|at| &self.slots[at])
            .map(|(_, bytes)| bytes)
    }

    pub(crate) fn insert(&mut self, id: PayloadId, bytes: [u8; PAYLOAD], _indexed: bool) {
        #[cfg(debug_assertions)]
        if _indexed {
            self.indexed.resize(id.index() as usize + 1, 0);
        }
        match self.slots.binary_search_by_key(&id, |(held, _)| *held) {
            Ok(at) => self.slots[at] = (id, bytes),
            Err(at) => self.slots.insert(at, (id, bytes)),
        }
    }

    pub(crate) fn remove(&mut self, id: PayloadId) {
        if let Ok(at) = self.slots.binary_search_by_key(&id, |(held, _)| *held) {
            self.slots.remove(at);
        }
        if self.slots.is_empty() {
            self.slots.shrink_to_fit();
            #[cfg(debug_assertions)]
            {
                self.indexed = Vec::new();
            }
        }
    }

    #[cfg(debug_assertions)]
    pub(crate) fn allocated(&self) -> usize {
        self.slots.capacity() + self.indexed.capacity()
    }

    #[cfg(debug_assertions)]
    pub(crate) fn digest(&self) -> u64 {
        self.slots
            .iter()
            .flat_map(|(_, bytes)| bytes)
            .fold(0, |hash, byte| {
                (hash ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3)
            })
    }
}

#[derive(Clone, Copy)]
pub(crate) struct GlyphStyle {
    pub blend: Blend,
    pub order: Order,
    pub layer: i16,
    pub sort: u64,
    pub parallax: u32,
}

pub(crate) struct GlyphRecord {
    pub part: u32,
    pub kind: u32,
    pub aux: u8,
    pub word0: [u8; 4],
    pub size_pivot: [f32; 4],
    pub uv: [f32; 4],
    pub offset: [f32; 2],
}

impl SyncState<'_> {
    pub(crate) fn fault(&self, fault: Fault2d) -> bool {
        has_fault(self.faults, fault)
    }

    pub(crate) fn faults(&self) -> u32 {
        self.faults
    }

    #[cfg(debug_assertions)]
    pub(crate) fn report_glyph_cache(&self, live: usize, allocated: usize, digest: u64) {
        if let Some(count) = &self.debug.glyph_cache {
            count.set(match self.debug.glyph_metric {
                1 => allocated,
                2 => digest as usize,
                _ => live,
            });
        }
    }

    pub(crate) fn sort_key(&self, blend: Blend, layer: i16, order: Order, y: f32) -> u64 {
        let faults = self.faults();
        let (eff_layer, eff_order) =
            if has_fault(faults, Fault2d::BlendedEntityOrder) && blend != Blend::Opaque {
                (0, Order::Key(0))
            } else if has_fault(faults, Fault2d::OrderByEntityIndex) && matches!(order, Order::Y) {
                (layer, Order::Key(0))
            } else {
                (layer, order)
            };
        if has_fault(faults, Fault2d::TruncatedOrder) {
            let order = match eff_order {
                Order::Key(k) => Order::Key(k.clamp(-16_777_216, 16_777_215)),
                Order::Y => Order::Y,
            };
            return sort::pack(blend, eff_layer, order, y) & !127;
        }
        sort::pack(blend, eff_layer, eff_order, y)
    }

    pub(crate) fn parallax_bits(&self, pixel: Option<&dyn Kind2d>, layer: i16) -> u32 {
        pixel.map_or(0, |p| p.parallax(layer, self.faults()).to_bits())
    }

    pub(crate) fn set_part(
        &mut self,
        out: &mut Records<'_>,
        owner: &Owner,
        part: u32,
        sort: u64,
        payload: PayloadId,
        words: [u32; 2],
    ) {
        #[cfg(debug_assertions)]
        if self.fault(Fault2d::OneDrawPerRecord) {
            self.debug.keys.insert(sort);
        }
        let faults = self.faults();
        out.set(
            owner,
            part,
            Draw::new(sort)
                .payload(payload)
                .words(words)
                .ordered_by_pose(
                    (words[1] & FLAG_ORDER_Y) != 0
                        && !has_fault(faults, Fault2d::FullResort)
                        && !has_fault(faults, Fault2d::OwnerPoseNotifications),
                ),
        );
    }

    pub(crate) fn note_y(&mut self, order: Order, owner: &Owner) {
        #[cfg(debug_assertions)]
        if matches!(order, Order::Y) {
            self.debug.y_owners.insert(owner.clone());
        }
        #[cfg(not(debug_assertions))]
        let _ = (order, owner);
    }

    pub(crate) fn remove_part(out: &mut Records<'_>, owner: &Owner, part: u32) {
        if let Some(id) = out.remove(owner, part).and_then(|r| r.payload) {
            out.free_payload(id);
        }
    }

    pub(crate) fn glyph_style(
        &self,
        blend: Blend,
        order: Order,
        layer: i16,
        pixel: Option<&dyn Kind2d>,
        y: f32,
    ) -> GlyphStyle {
        GlyphStyle {
            blend,
            order,
            layer,
            sort: self.sort_key(blend, layer, order, y),
            parallax: self.parallax_bits(pixel, layer),
        }
    }

    #[inline(never)]
    pub(crate) fn put_glyph(
        &mut self,
        cache: &mut GlyphCache,
        out: &mut Records<'_>,
        owner: &Owner,
        style: &GlyphStyle,
        rec: &GlyphRecord,
    ) -> PayloadId {
        let bytes = encode_payload(rec.size_pivot, rec.uv, rec.offset, 0, style.parallax);
        let words = [
            u32::from_le_bytes(rec.word0),
            pack_word1(rec.kind, style.blend, style.order, rec.aux, style.layer),
        ];
        let existing = out.record(owner, rec.part);
        let rewrite = self.fault(if rec.kind == KIND_DIGIT {
            Fault2d::RewriteAllGlyphs
        } else {
            Fault2d::RewriteAllText
        });
        let same = !rewrite
            && existing.is_some_and(|r| {
                r.sort == style.sort
                    && r.words == words
                    && r.payload.and_then(|id| cache.get(id)) == Some(&bytes)
            });
        if !same {
            let payload = Self::upsert(out, existing.and_then(|r| r.payload), &bytes);
            cache.insert(payload, bytes, self.fault(Fault2d::PayloadIndexedText));
            self.set_part(out, owner, rec.part, style.sort, payload, words);
            payload
        } else {
            existing.and_then(|r| r.payload).expect("glyph payload")
        }
    }

    pub(crate) fn remove_glyph_part(
        &mut self,
        cache: &mut GlyphCache,
        out: &mut Records<'_>,
        owner: &Owner,
        part: u32,
    ) {
        if let Some(id) = out.remove(owner, part).and_then(|r| r.payload) {
            if !self.fault(Fault2d::LeakTextCache) {
                cache.remove(id);
            }
            out.free_payload(id);
        }
    }

    pub(super) fn sync_sprite(
        &mut self,
        out: &mut Records<'_>,
        owner: &Owner,
        sprite: Option<&Sprite>,
        extra: u32,
        extras: Option<&dyn Extras>,
        y: f32,
    ) {
        self.sprite_part(
            out,
            owner,
            PART_SPRITE,
            sprite,
            Vec2::ZERO,
            y,
            extra,
            extras,
        );
    }

    /// Writes an atlas sprite for a producer's stable part at a local offset.
    /// The producer owns the part namespace and removes every part it retires.
    #[allow(clippy::too_many_arguments)]
    pub fn sprite_part(
        &mut self,
        out: &mut Records<'_>,
        owner: &Owner,
        part: u32,
        sprite: Option<&Sprite>,
        offset: Vec2,
        y: f32,
        extra: u32,
        extras: Option<&dyn Extras>,
    ) -> Option<PayloadId> {
        let held = out.record(owner, part).and_then(|r| r.payload);
        let pending = self.layers.and_then(|l| l.pending());
        if let (Some(pending), Some(id)) = (pending, held) {
            pending.replace(out, id, None, sprite.is_none());
        }
        let Some(s) = sprite else {
            Self::remove_part(out, owner, part);
            return None;
        };
        if !self.fault(Fault2d::SkipRefusals) {
            opaque_alpha("Sprite tint", s.blend, s.tint[3]);
        }
        let (region, mut pivot, flip) = if self.fault(Fault2d::IgnoreFlipPivotRegion) {
            (Region::Cell(0), Vec2::new(0.5, 0.5), [false, false])
        } else {
            (s.region, s.pivot, s.flip)
        };
        // A layer's sprite adds its kind and its layer to the record's word; a
        // picture's is placed where it arrived, and draws nothing until it has.
        let placed = self.resolve_region(region, flip, &mut pivot);
        let (uv, sample, picture) = placed.unwrap_or_else(|| {
            let picture = self.layers.map_or(13, |l| l.picture_word(region));
            (
                [
                    0.0,
                    0.0,
                    0.0,
                    if cfg!(debug_assertions) { 1.0 } else { 0.0 },
                ],
                [0; 4],
                picture,
            )
        });
        let extra_word = if extra != 0 {
            extra
        } else if let Some(extras) = extras {
            extras.parallax(s.layer, self.faults()).to_bits()
        } else {
            0
        };
        let bytes = encode_payload(
            [s.size.x, s.size.y, pivot.x, pivot.y],
            uv,
            [offset.x, offset.y],
            u32::from_le_bytes(sample),
            extra_word,
        );
        let payload = Self::upsert(out, held, &bytes);
        if let Some(pending) = pending.filter(|_| placed.is_none()) {
            pending.replace(
                out,
                payload,
                Some(late::PicturePayload {
                    region,
                    flip,
                    bytes,
                }),
                false,
            );
        }
        let mut sort = self.sort_key(s.blend, s.layer, s.order, y);
        if self.fault(Fault2d::BatchPerBinding) {
            sort |= u64::from((picture & 0xF).saturating_sub(10)) << 46;
        }
        let words = [
            u32::from_le_bytes(s.tint),
            pack_word1(KIND_SPRITE, s.blend, s.order, 0, s.layer) | picture,
        ];
        self.set_part(out, owner, part, sort, payload, words);
        self.note_y(s.order, owner);
        Some(payload)
    }

    pub(crate) fn upsert(
        out: &mut Records<'_>,
        held: Option<PayloadId>,
        bytes: &[u8; PAYLOAD],
    ) -> PayloadId {
        match held {
            Some(id) => {
                out.update_payload(id, bytes);
                id
            }
            None => out.payload(bytes),
        }
    }

    #[cfg(debug_assertions)]
    fn rekey_part(
        &mut self,
        out: &mut Records<'_>,
        owner: &Owner,
        part: u32,
        y: f32,
        force: bool,
        ignore_y: bool,
    ) -> bool {
        let Some(rec) = out.record(owner, part) else {
            return false;
        };
        if (rec.words[1] & FLAG_ORDER_Y) != 0 {
            let next = if ignore_y {
                rec.sort
            } else {
                sort::rekey_y(rec.sort, y)
            };
            if force || next != rec.sort {
                self.set_part(
                    out,
                    owner,
                    part,
                    next,
                    rec.payload.expect("payload"),
                    rec.words,
                );
            }
        }
        true
    }

    #[cfg(debug_assertions)]
    pub(super) fn rekey_owner_y(
        &mut self,
        extras: Option<&dyn Extras>,
        out: &mut Records<'_>,
        owner: &Owner,
        y: f32,
        force: bool,
    ) {
        let ignore = self.fault(Fault2d::OrderByEntityIndex);
        self.rekey_part(out, owner, PART_SPRITE, y, force, ignore);
        self.rekey_part(out, owner, PART_SHAPE, y, force, ignore);
        self.rekey_part(out, owner, PART_RIM, y, force, ignore);
        let mut idx = 0;
        while self.rekey_part(out, owner, PART_NUMBER_BASE + idx, y, force, ignore) {
            idx += 1;
        }
        if let Some(meta) = out.record(owner, PART_TEXT_META).and_then(|r| r.payload) {
            self.rekey_part(out, owner, PART_TEXT_META, y, force, ignore);
            if let Some(parts) = extras.and_then(|e| e.text_parts(meta)) {
                for part in parts {
                    self.rekey_part(out, owner, part, y, force, ignore);
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn sync_parts(
    atlas: &Atlas,
    layers: Option<&dyn layers::Pictures>,
    debug: &mut DebugState,
    extras: &mut Option<Box<dyn Extras>>,
    faults: u32,
    extra: u32,
    changes: &Changes<'_>,
    out: &mut Records<'_>,
) {
    let mut state = SyncState {
        atlas,
        layers,
        faults,
        debug,
    };
    for (owner, sprite) in changes.of::<Sprite>() {
        state.sync_sprite(
            out,
            owner,
            sprite,
            extra,
            extras.as_deref(),
            changes.translation(owner).y,
        );
    }
    if let Some(extras) = extras {
        extras.sync(&mut state, changes, out);
    }
    #[cfg(debug_assertions)]
    if state.fault(Fault2d::FullResort) && changes.changed_poses().next().is_some() {
        for owner in state.debug.y_owners.iter().cloned().collect::<Vec<_>>() {
            state.rekey_owner_y(extras.as_deref(), out, &owner, 0.0, true);
        }
        return;
    }
    #[cfg(debug_assertions)]
    for (owner, _) in changes.changed_poses() {
        let y = changes.translation(owner).y;
        state.rekey_owner_y(extras.as_deref(), out, owner, y, false);
    }
}
