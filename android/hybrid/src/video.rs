//! Opt-in `EXVD` video-node delta wire tail for `android/hybrid` (`LLP 1042`, `P9`).
//!
//! Only compiled when `--cfg exact_video` is enabled (and `exact_native` carries
//! `Table::VideoMedia`), keeping zero video bytes on non-video Android APKs.

use exact_scene::{Kind, Revision, Snapshot, Table, VideoMedia};
use std::collections::{BTreeMap, BTreeSet};

/// 4-byte magic (`"EXVD"`, little-endian) identifying the trailing video table in a delta frame.
pub const VIDEO_TAIL_MAGIC: u32 = 0x4558_5644;

/// Decoded video row emitted over the `EXVD` delta tail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoTailRow {
    pub node: u32,
    pub flags: u32,
    pub fit: u8,
    pub src: String,
}

/// Decoded `EXVD` delta tail payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VideoTail {
    pub whole: bool,
    pub upserts: Vec<VideoTailRow>,
    pub removals: Vec<u32>,
}

/// Encode incremental or whole `VideoMedia` rows into `buf` as an `EXVD` tail block.
///
/// Always appends the tail when `whole` is true or any video node was added/updated/removed,
/// and appends zero bytes when no video nodes exist on a delta frame.
pub(crate) fn encode_video_tail(
    buf: &mut Vec<u8>,
    whole: bool,
    rev: Option<&Revision>,
    snapshot: &Snapshot,
    node_entries: &[(u32, u8)],
    live_videos: &mut BTreeSet<u32>,
) {
    let mut upserts: BTreeMap<u32, (u32, u8, String)> = BTreeMap::new();
    let mut removals: BTreeSet<u32> = BTreeSet::new();

    if whole {
        live_videos.clear();
        for &(id, _) in node_entries {
            if let Some(item) = snapshot.item(id) {
                if item.node.kind == Kind::Video as u32 {
                    if let Some((row, src)) = snapshot.row::<VideoMedia>(id) {
                        live_videos.insert(id);
                        // Wire fit matches `SceneVideoMedia.fit`: 0 = default (contain),
                        // 1 = fill, 2 = contain, 3 = cover, 4 = none, 5 = scale-down.
                        upserts.insert(id, (row.flags, row.fit as u8, src.clone()));
                    }
                }
            }
        }
        if upserts.is_empty() {
            return;
        }
    } else {
        if let Some(rev) = rev {
            for row in &rev.videos {
                if let Some((v, src)) = snapshot.row::<VideoMedia>(row.node) {
                    live_videos.insert(row.node);
                    upserts.insert(row.node, (v.flags, v.fit as u8, src.clone()));
                }
            }
            for r in &rev.removals {
                if r.table == Table::VideoMedia as u32 || r.table == Table::Node as u32 {
                    let id = r.key as u32;
                    if live_videos.contains(&id) && snapshot.row::<VideoMedia>(id).is_none() {
                        live_videos.remove(&id);
                        removals.insert(id);
                    }
                }
            }
        }
        for &(id, _) in node_entries {
            if let Some(item) = snapshot.item(id) {
                if item.node.kind == Kind::Video as u32 && !upserts.contains_key(&id) {
                    if let Some((v, src)) = snapshot.row::<VideoMedia>(id) {
                        if live_videos.insert(id) {
                            upserts.insert(id, (v.flags, v.fit as u8, src.clone()));
                        }
                    }
                }
            }
        }
        if upserts.is_empty() && removals.is_empty() {
            return;
        }
    }

    buf.extend_from_slice(&VIDEO_TAIL_MAGIC.to_le_bytes());
    buf.push(u8::from(whole));
    buf.extend_from_slice(&(removals.len() as u32).to_le_bytes());
    for id in removals {
        buf.extend_from_slice(&id.to_le_bytes());
    }
    buf.extend_from_slice(&(upserts.len() as u32).to_le_bytes());
    for (id, (flags, fit, src)) in upserts {
        buf.extend_from_slice(&id.to_le_bytes());
        buf.extend_from_slice(&flags.to_le_bytes());
        buf.push(fit);
        let bytes = src.as_bytes();
        buf.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        buf.extend_from_slice(bytes);
    }
}

/// Decode an `EXVD` tail block starting at `slice[0..]` (for hostless tests and wire checks).
pub fn decode_video_tail(slice: &[u8]) -> Option<VideoTail> {
    if slice.len() < 13 {
        return None;
    }
    let magic = u32::from_le_bytes(slice[0..4].try_into().ok()?);
    if magic != VIDEO_TAIL_MAGIC {
        return None;
    }
    let whole = slice[4] != 0;
    let mut off = 5usize;
    let rem_count =
        u32::from_le_bytes(slice.get(off..off.checked_add(4)?)?.try_into().ok()?) as usize;
    off = off.checked_add(4)?;
    let mut removals = Vec::with_capacity(rem_count.min(1024));
    for _ in 0..rem_count {
        let next = off.checked_add(4)?;
        removals.push(u32::from_le_bytes(slice.get(off..next)?.try_into().ok()?));
        off = next;
    }
    let upsert_count =
        u32::from_le_bytes(slice.get(off..off.checked_add(4)?)?.try_into().ok()?) as usize;
    off = off.checked_add(4)?;
    let mut upserts = Vec::with_capacity(upsert_count.min(1024));
    for _ in 0..upsert_count {
        let node = u32::from_le_bytes(slice.get(off..off.checked_add(4)?)?.try_into().ok()?);
        off = off.checked_add(4)?;
        let flags = u32::from_le_bytes(slice.get(off..off.checked_add(4)?)?.try_into().ok()?);
        off = off.checked_add(4)?;
        let fit = *slice.get(off)?;
        off = off.checked_add(1)?;
        let slen =
            u32::from_le_bytes(slice.get(off..off.checked_add(4)?)?.try_into().ok()?) as usize;
        off = off.checked_add(4)?;
        let end = off.checked_add(slen)?;
        let sbytes = slice.get(off..end)?;
        off = end;
        let src = std::str::from_utf8(sbytes).ok()?.to_owned();
        upserts.push(VideoTailRow {
            node,
            flags,
            fit,
            src,
        });
    }
    if off != slice.len() {
        return None;
    }
    Some(VideoTail {
        whole,
        upserts,
        removals,
    })
}
