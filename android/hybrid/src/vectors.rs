//! Opt-in `EXVC` vector-paint delta wire tail for `android/hybrid` (`vectors.bin`, `P9`).
//!
//! Only compiled when `--cfg exact_vectors` is enabled, keeping zero vector bytes on
//! non-vector Android APKs.

use crate::{rgba_to_argb, MAX_SCENE_DEPTH};
use exact_scene::{Kind, Revision, Snapshot, Table, VectorPaint};
use std::collections::{BTreeMap, BTreeSet};

/// 4-byte magic (`"EXVC"`) identifying the trailing inline-SVG vector paint table in a delta frame.
pub const VECTOR_TAIL_MAGIC: u32 = 0x4558_5643;

/// Per-part dynamic paint override relative to an `<svg>` root's plan site.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VectorPartOverride {
    pub rel_site: u32,
    /// Bit 0 = fill set, bit 1 = stroke set, bit 2 = currentColor set.
    pub flags: u8,
    pub fill_argb: u32,
    pub stroke_argb: u32,
    pub current_argb: u32,
}

/// Decoded vector root row emitted over the `EXVC` delta tail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VectorTailRow {
    pub node: u32,
    pub site: u32,
    /// Bit 0 = effective dark scheme, bit 1 = explicit `currentColor` set.
    pub flags: u8,
    pub current_argb: u32,
    pub overrides: Vec<VectorPartOverride>,
}

fn find_svg_root(snapshot: &Snapshot, start: u32) -> Option<u32> {
    let mut cur = Some(start);
    for _ in 0..MAX_SCENE_DEPTH {
        let id = cur?;
        if snapshot
            .item(id)
            .is_some_and(|item| item.node.kind == Kind::Svg as u32)
        {
            return Some(id);
        }
        cur = snapshot.parent(id);
    }
    None
}

fn build_svg_row(snapshot: &Snapshot, svg_id: u32, dark: bool) -> Option<VectorTailRow> {
    let (root_vp, _) = snapshot.row::<VectorPaint>(svg_id)?;
    let site = root_vp.site;
    let has_current = root_vp.current != 0;
    let current_argb = if has_current {
        rgba_to_argb(if dark { root_vp.dark } else { root_vp.light })
    } else {
        0
    };
    let flags = u8::from(dark) | (u8::from(has_current) << 1);

    let mut overrides_by_site: BTreeMap<u32, VectorPartOverride> = BTreeMap::new();
    let mut visited: BTreeSet<u32> = BTreeSet::new();
    let mut stack: Vec<u32> = vec![svg_id];
    while let Some(nid) = stack.pop() {
        if !visited.insert(nid) {
            continue;
        }
        if let Some((vp, _)) = snapshot.row::<VectorPaint>(nid) {
            if let Some(rel_site) = vp.site.checked_sub(site) {
                let mut pflags = 0u8;
                let fill_argb = if vp.fill != 0 {
                    pflags |= 1;
                    rgba_to_argb(if dark { vp.fill_dark } else { vp.fill_light })
                } else {
                    0
                };
                let stroke_argb = if vp.stroke != 0 {
                    pflags |= 2;
                    rgba_to_argb(if dark {
                        vp.stroke_dark
                    } else {
                        vp.stroke_light
                    })
                } else {
                    0
                };
                let cur_argb = if vp.current != 0 {
                    pflags |= 4;
                    rgba_to_argb(if dark { vp.dark } else { vp.light })
                } else {
                    0
                };
                overrides_by_site.insert(
                    rel_site,
                    VectorPartOverride {
                        rel_site,
                        flags: pflags,
                        fill_argb,
                        stroke_argb,
                        current_argb: cur_argb,
                    },
                );
            }
        }
        if let Some(item) = snapshot.item(nid) {
            for &child in &item.children {
                stack.push(child);
            }
        }
    }

    Some(VectorTailRow {
        node: svg_id,
        site,
        flags,
        current_argb,
        overrides: overrides_by_site.into_values().collect(),
    })
}

/// Encode incremental or whole `VectorPaint` rows for `Kind::Svg` nodes into `buf` as an `EXVC`
/// tail block. Writes 0 bytes when no vector nodes changed.
#[allow(clippy::too_many_arguments)]
pub(crate) fn encode_vector_tail(
    buf: &mut Vec<u8>,
    whole: bool,
    rev: Option<&Revision>,
    snapshot: &Snapshot,
    node_entries: &[(u32, u8)],
    scope_invalidated: &[u32],
    host_dark: bool,
    ignore_colour_scope: bool,
    live_vectors: &mut BTreeSet<u32>,
) {
    let mut upserts: BTreeMap<u32, VectorTailRow> = BTreeMap::new();
    let mut removals: BTreeSet<u32> = BTreeSet::new();

    if whole {
        live_vectors.clear();
        for &(id, _) in node_entries {
            if snapshot
                .item(id)
                .is_some_and(|item| item.node.kind == Kind::Svg as u32)
            {
                let dark = effective_dark(snapshot, id, host_dark, ignore_colour_scope);
                if let Some(row) = build_svg_row(snapshot, id, dark) {
                    live_vectors.insert(id);
                    upserts.insert(id, row);
                }
            }
        }
        if upserts.is_empty() {
            return;
        }
    } else {
        let mut dirty: BTreeSet<u32> = BTreeSet::new();
        if let Some(rev) = rev {
            for row in &rev.vectors {
                if let Some(root_id) = find_svg_root(snapshot, row.node) {
                    dirty.insert(root_id);
                }
            }
            for r in &rev.removals {
                if r.table == Table::VectorPaint as u32 || r.table == Table::Node as u32 {
                    let id = r.key as u32;
                    if live_vectors.contains(&id) && snapshot.row::<VectorPaint>(id).is_none() {
                        live_vectors.remove(&id);
                        removals.insert(id);
                    } else if r.table == Table::VectorPaint as u32 {
                        if let Some(root_id) = find_svg_root(snapshot, id) {
                            dirty.insert(root_id);
                        }
                    }
                }
            }
        }
        for &id in scope_invalidated {
            if snapshot
                .item(id)
                .is_some_and(|item| item.node.kind == Kind::Svg as u32)
            {
                dirty.insert(id);
            }
        }
        for &(id, mask) in node_entries {
            if snapshot
                .item(id)
                .is_some_and(|item| item.node.kind == Kind::Svg as u32)
                && (mask == crate::MASK_ALL || !live_vectors.contains(&id))
            {
                dirty.insert(id);
            }
        }
        for svg_id in dirty {
            let dark = effective_dark(snapshot, svg_id, host_dark, ignore_colour_scope);
            if let Some(row) = build_svg_row(snapshot, svg_id, dark) {
                live_vectors.insert(svg_id);
                removals.remove(&svg_id);
                upserts.insert(svg_id, row);
            }
        }
        if upserts.is_empty() && removals.is_empty() {
            return;
        }
    }

    buf.extend_from_slice(&VECTOR_TAIL_MAGIC.to_le_bytes());
    buf.push(u8::from(whole));
    buf.extend_from_slice(&(removals.len() as u32).to_le_bytes());
    for id in removals {
        buf.extend_from_slice(&id.to_le_bytes());
    }
    buf.extend_from_slice(&(upserts.len() as u32).to_le_bytes());
    for row in upserts.into_values() {
        buf.extend_from_slice(&row.node.to_le_bytes());
        buf.extend_from_slice(&row.site.to_le_bytes());
        buf.push(row.flags);
        buf.extend_from_slice(&row.current_argb.to_le_bytes());
        buf.extend_from_slice(&(row.overrides.len() as u32).to_le_bytes());
        for ov in row.overrides {
            buf.extend_from_slice(&ov.rel_site.to_le_bytes());
            buf.push(ov.flags);
            buf.extend_from_slice(&ov.fill_argb.to_le_bytes());
            buf.extend_from_slice(&ov.stroke_argb.to_le_bytes());
            buf.extend_from_slice(&ov.current_argb.to_le_bytes());
        }
    }
}

/// Decoded `EXVC` vector delta wire tail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VectorTail {
    pub whole: bool,
    pub removals: Vec<u32>,
    pub upserts: Vec<VectorTailRow>,
}

/// Decode an `EXVC` tail starting at its 4-byte magic. Returns `None` on mismatch or truncation.
pub fn decode_vector_tail(bytes: &[u8]) -> Option<VectorTail> {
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
        let slice: [u8; 4] = bytes.get(*at..*at + 4)?.try_into().ok()?;
        *at += 4;
        Some(u32::from_le_bytes(slice))
    };
    if take_u32(&mut at)? != VECTOR_TAIL_MAGIC {
        return None;
    }
    let whole = take_u8(&mut at)? != 0;
    let rem_count = take_u32(&mut at)? as usize;
    let mut removals = Vec::with_capacity(rem_count.min(bytes.len() / 4));
    for _ in 0..rem_count {
        removals.push(take_u32(&mut at)?);
    }
    let upsert_count = take_u32(&mut at)? as usize;
    let mut upserts = Vec::with_capacity(upsert_count.min(bytes.len() / 17));
    for _ in 0..upsert_count {
        let node = take_u32(&mut at)?;
        let site = take_u32(&mut at)?;
        let flags = take_u8(&mut at)?;
        let current_argb = take_u32(&mut at)?;
        let ov_count = take_u32(&mut at)? as usize;
        let mut overrides = Vec::with_capacity(ov_count.min(bytes.len() / 17));
        for _ in 0..ov_count {
            let rel_site = take_u32(&mut at)?;
            let pflags = take_u8(&mut at)?;
            let fill_argb = take_u32(&mut at)?;
            let stroke_argb = take_u32(&mut at)?;
            let cur_argb = take_u32(&mut at)?;
            overrides.push(VectorPartOverride {
                rel_site,
                flags: pflags,
                fill_argb,
                stroke_argb,
                current_argb: cur_argb,
            });
        }
        upserts.push(VectorTailRow {
            node,
            site,
            flags,
            current_argb,
            overrides,
        });
    }
    Some(VectorTail {
        whole,
        removals,
        upserts,
    })
}

fn effective_dark(
    snapshot: &Snapshot,
    node: u32,
    host_dark: bool,
    ignore_colour_scope: bool,
) -> bool {
    #[cfg(exact_native)]
    {
        crate::material::effective_dark(snapshot, node, host_dark, ignore_colour_scope)
    }
    #[cfg(not(exact_native))]
    {
        let _ = (snapshot, node, ignore_colour_scope);
        host_dark
    }
}
