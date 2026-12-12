//! Opt-in `EXNV` native-view delta wire tail for `android/hybrid` (`LLP 1024`, `P9`).
//!
//! Only compiled when `--cfg exact_native_views` is enabled, keeping zero native-view bytes on
//! Android APKs that declare no `Kind::NativeView` nodes.

use exact_scene::{Kind, NativeViewData, Revision, Snapshot, Table};
use std::collections::{BTreeMap, BTreeSet};

/// 4-byte magic (`"EXNV"`) identifying the trailing native-view table in a delta frame.
pub const NATIVE_VIEW_TAIL_MAGIC: u32 = 0x4558_4E56;

/// Decoded `EXNV` native-view delta tail.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeViewTail {
    pub whole: bool,
    pub removals: Vec<u32>,
    pub upserts: Vec<(u32, String, String)>,
}

fn split_payload(payload: &str) -> (&str, &str) {
    match payload.split_once('\0') {
        Some((tag, props)) => (tag, if props.is_empty() { "{}" } else { props }),
        None => (payload, "{}"),
    }
}

/// Encode incremental or whole `NativeViewData` rows into `buf` as an `EXNV` tail block.
/// Writes 0 bytes when no native views changed.
pub(crate) fn encode_native_view_tail(
    buf: &mut Vec<u8>,
    whole: bool,
    rev: Option<&Revision>,
    snapshot: &Snapshot,
    node_entries: &[(u32, u8)],
    live_native_views: &mut BTreeSet<u32>,
) {
    let mut upserts: BTreeMap<u32, (String, String)> = BTreeMap::new();
    let mut removals: BTreeSet<u32> = BTreeSet::new();

    if whole {
        live_native_views.clear();
        for &(id, _) in node_entries {
            if snapshot
                .item(id)
                .is_some_and(|item| item.node.kind == Kind::NativeView as u32)
            {
                if let Some((_, payload)) = snapshot.row::<NativeViewData>(id) {
                    if !payload.is_empty() {
                        let (tag, props) = split_payload(payload);
                        live_native_views.insert(id);
                        upserts.insert(id, (tag.to_owned(), props.to_owned()));
                    }
                }
            }
        }
        if upserts.is_empty() {
            return;
        }
    } else {
        if let Some(rev) = rev {
            for row in &rev.native_views {
                if let Some((_, payload)) = snapshot.row::<NativeViewData>(row.node) {
                    if !payload.is_empty() {
                        let (tag, props) = split_payload(payload);
                        live_native_views.insert(row.node);
                        upserts.insert(row.node, (tag.to_owned(), props.to_owned()));
                    } else if live_native_views.remove(&row.node) {
                        removals.insert(row.node);
                    }
                }
            }
            for r in &rev.removals {
                if r.table == Table::NativeViewData as u32 || r.table == Table::Node as u32 {
                    let id = r.key as u32;
                    if live_native_views.contains(&id)
                        && snapshot.row::<NativeViewData>(id).is_none()
                    {
                        live_native_views.remove(&id);
                        removals.insert(id);
                    }
                }
            }
        }
        for &(id, mask) in node_entries {
            if snapshot
                .item(id)
                .is_some_and(|item| item.node.kind == Kind::NativeView as u32)
                && !upserts.contains_key(&id)
                && (mask == crate::MASK_ALL || !live_native_views.contains(&id))
            {
                if let Some((_, payload)) = snapshot.row::<NativeViewData>(id) {
                    if !payload.is_empty() {
                        let (tag, props) = split_payload(payload);
                        live_native_views.insert(id);
                        removals.remove(&id);
                        upserts.insert(id, (tag.to_owned(), props.to_owned()));
                    }
                }
            }
        }
        if upserts.is_empty() && removals.is_empty() {
            return;
        }
    }

    buf.extend_from_slice(&NATIVE_VIEW_TAIL_MAGIC.to_le_bytes());
    buf.push(u8::from(whole));
    buf.extend_from_slice(&(removals.len() as u32).to_le_bytes());
    for id in removals {
        buf.extend_from_slice(&id.to_le_bytes());
    }
    buf.extend_from_slice(&(upserts.len() as u32).to_le_bytes());
    for (id, (tag, props)) in upserts {
        buf.extend_from_slice(&id.to_le_bytes());
        let tb = tag.as_bytes();
        buf.extend_from_slice(&(tb.len() as u32).to_le_bytes());
        buf.extend_from_slice(tb);
        let pb = props.as_bytes();
        buf.extend_from_slice(&(pb.len() as u32).to_le_bytes());
        buf.extend_from_slice(pb);
    }
}

/// Decode an `EXNV` tail starting at its 4-byte magic. Returns `None` on mismatch or truncation.
pub fn decode_native_view_tail(bytes: &[u8]) -> Option<NativeViewTail> {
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
    let take_str = |at: &mut usize| -> Option<String> {
        let len = take_u32(at)? as usize;
        let end = at.checked_add(len)?;
        let text = std::str::from_utf8(bytes.get(*at..end)?).ok()?.to_owned();
        *at = end;
        Some(text)
    };
    if take_u32(&mut at)? != NATIVE_VIEW_TAIL_MAGIC {
        return None;
    }
    let whole = take_u8(&mut at)? != 0;
    let rem_count = take_u32(&mut at)? as usize;
    let mut removals = Vec::with_capacity(rem_count.min(bytes.len() / 4));
    for _ in 0..rem_count {
        removals.push(take_u32(&mut at)?);
    }
    let upsert_count = take_u32(&mut at)? as usize;
    let mut upserts = Vec::with_capacity(upsert_count.min(bytes.len() / 12));
    for _ in 0..upsert_count {
        let id = take_u32(&mut at)?;
        let tag = take_str(&mut at)?;
        let props = take_str(&mut at)?;
        upserts.push((id, tag, props));
    }
    Some(NativeViewTail {
        whole,
        removals,
        upserts,
    })
}
