//! Compact optional navigation `entries` tail block for Android hybrid `delta_buf`,
//! per-column occlusion helpers, and selected-tab root-aware Predictive Back logic
//! (`LLP 1212.003` D3).
//!
//! Emits **0 bytes** when `entries` is empty so unrouted apps pay nothing (`P9`).

use exact_route::{ColumnRect, PLACEHOLDER_VISIT_BIT};

/// Little-endian magic tag `"ENTR"` identifying the optional navigation entries tail block.
pub const ENTRIES_TAIL_MAGIC: u32 = 0x454E_5452;

/// One serialized navigation entry row in Android `delta_buf`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EntryDeltaRow {
    pub visit: u64,
    pub node_id: u32,
    pub outlet: u32,
    pub col_x: f32,
    pub col_w: f32,
    pub order: u32,
    pub modal_group: u32,
    pub column: u8,
    pub presentation: u8,
    pub selected: bool,
    pub back_guarded: bool,
}

impl EntryDeltaRow {
    /// True when this row represents an active native `empty=` split placeholder sentinel.
    #[inline]
    pub const fn is_placeholder(self) -> bool {
        self.visit & PLACEHOLDER_VISIT_BIT != 0
    }
}

/// Extract navigation entries from a settled `Snapshot` together with outlet-local split
/// column rectangles (`LLP 1212.003` D1, D3).
pub fn extract_entries(
    snapshot: &crate::exact_scene::Snapshot,
    col_rects: &[ColumnRect],
) -> Vec<EntryDeltaRow> {
    let raw = snapshot.entries();
    if raw.is_empty() {
        return Vec::new();
    }
    #[cfg(exact_native)]
    let tabbed = raw.iter().any(|(e, _)| e.stack().is_some());
    let multi_col = col_rects.len() > 1;
    let mut out = Vec::with_capacity(raw.len());
    for (entry, _) in raw {
        #[cfg(exact_native)]
        let selected = !tabbed || entry.stack().is_some();
        #[cfg(not(exact_native))]
        let selected = entry.node != 0;
        let col = u8::try_from(entry.column).unwrap_or(0);
        let (col_x, col_w) = if multi_col && entry.modal_group == 0 {
            col_rects
                .iter()
                .find(|r| r.column == col && r.visible)
                .map_or((0.0, 0.0), |r| (r.x_px as f32, r.width_px as f32))
        } else {
            (0.0, 0.0)
        };
        out.push(EntryDeltaRow {
            visit: entry.visit,
            node_id: entry.node,
            outlet: entry.outlet,
            col_x,
            col_w,
            order: entry.order,
            modal_group: entry.modal_group,
            column: col,
            presentation: u8::try_from(entry.presentation).unwrap_or(0),
            selected,
            back_guarded: entry.back_guarded(),
        });
    }
    out
}

/// Hostless `exact_scene::Snapshot` extractor used by macOS/Linux `CoreEngine` unit tests.
#[cfg(test)]
pub fn extract_core_entries(
    snapshot: &::exact_scene::Snapshot,
    col_rects: &[ColumnRect],
    selected_orders: Option<core::ops::Range<u32>>,
) -> Vec<EntryDeltaRow> {
    let raw = snapshot.entries();
    if raw.is_empty() {
        return Vec::new();
    }
    #[cfg(exact_native)]
    let tabbed = raw.iter().any(|(e, _)| e.stack().is_some());
    let multi_col = col_rects.len() > 1;
    let mut out = Vec::with_capacity(raw.len());
    for (entry, _) in raw {
        #[cfg(exact_native)]
        let selected = {
            let _ = &selected_orders;
            !tabbed || entry.stack().is_some()
        };
        #[cfg(not(exact_native))]
        let selected = selected_orders
            .as_ref()
            .is_none_or(|range| range.contains(&entry.order));
        let col = u8::try_from(entry.column).unwrap_or(0);
        let (col_x, col_w) = if multi_col && entry.modal_group == 0 {
            col_rects
                .iter()
                .find(|r| r.column == col && r.visible)
                .map_or((0.0, 0.0), |r| (r.x_px as f32, r.width_px as f32))
        } else {
            (0.0, 0.0)
        };
        out.push(EntryDeltaRow {
            visit: entry.visit,
            node_id: entry.node,
            outlet: entry.outlet,
            col_x,
            col_w,
            order: entry.order,
            modal_group: entry.modal_group,
            column: col,
            presentation: u8::try_from(entry.presentation).unwrap_or(0),
            selected,
            back_guarded: entry.back_guarded(),
        });
    }
    out
}

/// Append the optional compact `entries` block to `delta_buf`. Writes **0 bytes** when
/// `entries` is empty (`P9`).
pub fn encode_entries_tail(buf: &mut Vec<u8>, entries: &[EntryDeltaRow]) {
    if entries.is_empty() {
        return;
    }
    buf.extend_from_slice(&ENTRIES_TAIL_MAGIC.to_le_bytes());
    buf.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    for row in entries {
        let flags = u8::from(row.selected)
            | (u8::from(row.back_guarded) << 1)
            | (u8::from(row.is_placeholder()) << 2);
        buf.extend_from_slice(&row.visit.to_le_bytes());
        buf.extend_from_slice(&row.node_id.to_le_bytes());
        buf.extend_from_slice(&row.outlet.to_le_bytes());
        buf.extend_from_slice(&row.col_x.to_le_bytes());
        buf.extend_from_slice(&row.col_w.to_le_bytes());
        buf.extend_from_slice(&row.order.to_le_bytes());
        buf.extend_from_slice(&row.modal_group.to_le_bytes());
        buf.push(row.column);
        buf.push(row.presentation);
        buf.push(flags);
        buf.push(0);
    }
}

/// Decode a previously encoded `entries` tail slice (mirroring `Scene.kt`'s decoder).
pub fn decode_entries_tail(bytes: &[u8]) -> Option<Vec<EntryDeltaRow>> {
    if bytes.len() < 8 {
        return None;
    }
    let magic = u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
    if magic != ENTRIES_TAIL_MAGIC {
        return None;
    }
    let count = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    let mut pos = 8usize;
    let mut out = Vec::with_capacity(count.min(256));
    for _ in 0..count {
        if pos + 36 > bytes.len() {
            return None;
        }
        let visit = u64::from_le_bytes(bytes[pos..pos + 8].try_into().ok()?);
        let node_id = u32::from_le_bytes(bytes[pos + 8..pos + 12].try_into().ok()?);
        let outlet = u32::from_le_bytes(bytes[pos + 12..pos + 16].try_into().ok()?);
        let col_x = f32::from_le_bytes(bytes[pos + 16..pos + 20].try_into().ok()?);
        let col_w = f32::from_le_bytes(bytes[pos + 20..pos + 24].try_into().ok()?);
        let order = u32::from_le_bytes(bytes[pos + 24..pos + 28].try_into().ok()?);
        let modal_group = u32::from_le_bytes(bytes[pos + 28..pos + 32].try_into().ok()?);
        let column = bytes[pos + 32];
        let presentation = bytes[pos + 33];
        let flags = bytes[pos + 34];
        pos += 36;
        out.push(EntryDeltaRow {
            visit,
            node_id,
            outlet,
            col_x,
            col_w,
            order,
            modal_group,
            column,
            presentation,
            selected: flags & 1 != 0,
            back_guarded: flags & 2 != 0,
        });
    }
    Some(out)
}

/// Selected-tab root-aware API 33+ `OnBackInvokedCallback` enable predicate (`LLP 1212.003` D3).
///
/// Counts ONLY real visits on the selected tab (`selected == true`, excluding
/// `PLACEHOLDER_VISIT_BIT` `empty=` sentinels) or active modals, so Back at depth 1 on a
/// multi-tab or open-split app yields cleanly to the Android Launcher.
pub fn predictive_back_enabled(entries: &[EntryDeltaRow]) -> bool {
    let mut selected_real = 0usize;
    for row in entries {
        if !row.selected || row.is_placeholder() {
            continue;
        }
        if row.modal_group != 0 {
            return true;
        }
        selected_real += 1;
        if selected_real > 1 {
            return true;
        }
    }
    false
}

/// True when two sibling entry subtrees belong to the same outlet but distinct split columns
/// so a later sibling in column 1 never falsely occludes a native `EditText` in column 0
/// (`LLP 1212.003` D3).
pub fn columns_disjoint_for_occlusion(
    a: Option<&EntryDeltaRow>,
    b: Option<&EntryDeltaRow>,
) -> bool {
    match (a, b) {
        (Some(ea), Some(eb)) => {
            ea.modal_group == 0
                && eb.modal_group == 0
                && ea.outlet != 0
                && ea.outlet == eb.outlet
                && ea.column != eb.column
        }
        _ => false,
    }
}
