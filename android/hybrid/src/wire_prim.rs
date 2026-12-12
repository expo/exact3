//! Primitive little-endian delta wire encoders and scroll extent walk for `android/hybrid`.

use exact_scene::{flag, Snapshot};

pub(crate) fn scroll_extent(snap: &Snapshot, ids: &[u32], ox: f32, oy: f32) -> (f32, f32) {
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
pub(crate) fn rgba_to_argb(rgba: u32) -> u32 {
    if rgba == 0 {
        0
    } else {
        ((rgba & 0xFF) << 24) | (rgba >> 8)
    }
}

#[inline]
pub(crate) fn push_u16(buf: &mut Vec<u8>, v: u16) {
    buf.extend_from_slice(&v.to_le_bytes());
}

#[inline]
pub(crate) fn push_u32(buf: &mut Vec<u8>, v: u32) {
    buf.extend_from_slice(&v.to_le_bytes());
}

#[inline]
pub(crate) fn push_u64(buf: &mut Vec<u8>, v: u64) {
    buf.extend_from_slice(&v.to_le_bytes());
}

#[inline]
pub(crate) fn push_f32(buf: &mut Vec<u8>, v: f32) {
    buf.extend_from_slice(&v.to_le_bytes());
}

#[inline]
pub(crate) fn push_str(buf: &mut Vec<u8>, s: &str) {
    let bytes = s.as_bytes();
    push_u32(buf, bytes.len() as u32);
    buf.extend_from_slice(bytes);
}
