//! P9 opt-in `EXTF` (`Table::Transform`) delta wire tail (`--cfg exact_transforms`) and
//! owner-authoritative external `href` press dispatch (`--cfg exact_hrefs`) for `android/hybrid`.
//!
//! `EXTF` writes 0 bytes when no non-zero transforms exist or changed (`P9`). External `href`
//! destinations are queried directly from the live `CoreEngine` session on press with zero wire
//! tail or host shadow map (`P9`, `P12`).

#[cfg(exact_transforms)]
use exact_scene::{Revision, Snapshot, Table, Transform};
#[cfg(exact_transforms)]
use std::collections::{BTreeMap, BTreeSet};

/// 4-byte magic (`"EXTF"`) identifying the trailing `Table::Transform` table in a delta frame.
pub const TRANSFORM_TAIL_MAGIC: u32 = 0x4558_5446;

/// Decoded `EXTF` transform tail (translation columns followed by signed planar degrees).
#[derive(Clone, Debug, PartialEq)]
pub struct TransformTail {
    pub whole: bool,
    pub removals: Vec<u32>,
    pub upserts: Vec<(u32, [f32; 6])>,
}

/// Encode incremental or whole `Table::Transform` rows into `buf`.
#[cfg(exact_transforms)]
pub(crate) fn encode_transform_tail(
    buf: &mut Vec<u8>,
    whole: bool,
    rev: Option<&Revision>,
    snapshot: &Snapshot,
    node_entries: &[(u32, u8)],
    live_transforms: &mut BTreeSet<u32>,
) {
    let mut upserts: BTreeMap<u32, [f32; 6]> = BTreeMap::new();
    let mut removals: BTreeSet<u32> = BTreeSet::new();
    let values = |tr: &Transform| {
        let angle = if tr.axis_z < 0. { -tr.angle } else { tr.angle };
        [tr.tx, tr.ty, tr.tx_pct, tr.ty_pct, tr.tz, angle % 360.]
    };

    if whole {
        live_transforms.clear();
        for &(id, _) in node_entries {
            if let Some((tr, _)) = snapshot.row::<Transform>(id) {
                let row = values(tr);
                if row != [0.; 6] {
                    live_transforms.insert(id);
                    upserts.insert(id, row);
                }
            }
        }
        if upserts.is_empty() {
            return;
        }
    } else {
        if let Some(rev) = rev {
            for changed in &rev.transforms {
                if let Some((tr, _)) = snapshot.row::<Transform>(changed.node) {
                    let row = values(tr);
                    if row != [0.; 6] {
                        live_transforms.insert(changed.node);
                    } else {
                        live_transforms.remove(&changed.node);
                    }
                    upserts.insert(changed.node, row);
                }
            }
            for r in &rev.removals {
                if r.table == Table::Transform as u32 || r.table == Table::Node as u32 {
                    let id = r.key as u32;
                    if live_transforms.contains(&id) && snapshot.row::<Transform>(id).is_none() {
                        live_transforms.remove(&id);
                        removals.insert(id);
                    }
                }
            }
        }
        for &(id, mask) in node_entries {
            if !upserts.contains_key(&id)
                && (mask == crate::delta::MASK_ALL || !live_transforms.contains(&id))
            {
                if let Some((tr, _)) = snapshot.row::<Transform>(id) {
                    let row = values(tr);
                    if row != [0.; 6] {
                        live_transforms.insert(id);
                        removals.remove(&id);
                        upserts.insert(id, row);
                    }
                }
            }
        }
        if upserts.is_empty() && removals.is_empty() {
            return;
        }
    }

    buf.extend_from_slice(&TRANSFORM_TAIL_MAGIC.to_le_bytes());
    // A translation-only frame keeps its five-column wire layout.
    let angles = upserts.values().any(|row| row[5] != 0.);
    buf.push(u8::from(whole) | (u8::from(angles) << 1));
    buf.extend_from_slice(&(removals.len() as u32).to_le_bytes());
    for id in removals {
        buf.extend_from_slice(&id.to_le_bytes());
    }
    buf.extend_from_slice(&(upserts.len() as u32).to_le_bytes());
    for (id, row) in upserts {
        buf.extend_from_slice(&id.to_le_bytes());
        for value in &row[..if angles { 6 } else { 5 }] {
            buf.extend_from_slice(&value.to_le_bytes());
        }
    }
}

/// Decode an `EXTF` tail starting at its 4-byte magic. Returns `None` on mismatch or truncation.
pub fn decode_transform_tail(bytes: &[u8]) -> Option<TransformTail> {
    if bytes.len() < 13 {
        return None;
    }
    let mut at = 0usize;
    let take_u8 = |at: &mut usize| -> Option<u8> {
        let b = *bytes.get(*at)?;
        *at += 1;
        Some(b)
    };
    let take_u32 = |at: &mut usize| -> Option<u32> {
        let s: [u8; 4] = bytes.get(*at..*at + 4)?.try_into().ok()?;
        *at += 4;
        Some(u32::from_le_bytes(s))
    };
    let take_f32 = |at: &mut usize| -> Option<f32> { Some(f32::from_bits(take_u32(at)?)) };
    if take_u32(&mut at)? != TRANSFORM_TAIL_MAGIC {
        return None;
    }
    let flags = take_u8(&mut at)?;
    if flags > 3 {
        return None;
    }
    let whole = flags & 1 != 0;
    let angles = flags & 2 != 0;
    let rem_count = take_u32(&mut at)? as usize;
    let mut removals = Vec::with_capacity(rem_count.min(bytes.len() / 4));
    for _ in 0..rem_count {
        removals.push(take_u32(&mut at)?);
    }
    let upsert_count = take_u32(&mut at)? as usize;
    let mut upserts = Vec::with_capacity(upsert_count.min(bytes.len() / 24));
    for _ in 0..upsert_count {
        let id = take_u32(&mut at)?;
        let vals = [
            take_f32(&mut at)?,
            take_f32(&mut at)?,
            take_f32(&mut at)?,
            take_f32(&mut at)?,
            take_f32(&mut at)?,
            if angles { take_f32(&mut at)? } else { 0. },
        ];
        if !vals.iter().all(|v| v.is_finite()) {
            return None;
        }
        upserts.push((id, vals));
    }
    Some(TransformTail {
        whole,
        removals,
        upserts,
    })
}

#[cfg(all(exact_native, exact_hrefs))]
impl crate::Session {
    /// Atomically sync auth-fence, validate target eligibility against the live `CoreEngine`
    /// session (never stale pre-fence or pre-mutation snapshots), and either return the
    /// authoritative external `href` URL (without posting `Event::Press`) or run normal
    /// [`Self::press`]. Compiled only under `--cfg exact_hrefs` (`P9`, `P12`).
    pub fn press_or_external_href(
        &mut self,
        revision: u64,
        node: u32,
        generation: u32,
        now_ms: u64,
    ) -> Option<String> {
        if self.sync_auth_fence_at(now_ms)
            || self.engine.seen_auth_epoch() != self.snapshot_auth_epoch
        {
            return None;
        }
        #[cfg(exact_dialogs)]
        if self.dialogs.blocks_background_node(&self.snapshot, node) {
            return None;
        }
        let target = exact_scene::Target::new(revision, node, generation);
        match self.engine.live_external_href(target) {
            exact_core_engine::ExternalHrefOutcome::External(dest) => Some(dest),
            exact_core_engine::ExternalHrefOutcome::Blocked => None,
            exact_core_engine::ExternalHrefOutcome::NotExternal => {
                let _ = self.press(revision, node, generation, now_ms);
                None
            }
        }
    }
}
