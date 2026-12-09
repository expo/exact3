//! Session-scoped retained terminal surfaces (`LLP 1211.002`).
//!
//! Holds the latest immutable [`SurfaceFrame`] per element `id`, tracks layout
//! geometry and mount generations (`mount_gen`), and provides host-paced
//! presentation acknowledgements (`presented_gen`, `last_flush_ms`) without
//! invoking `CoreEngine::run` on surface-only frame updates (P1, P12, LLP 1172.018).

use crate::color::ColorDepth;
use crate::image::Protocol;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

/// Stride in bytes of one packed cell in [`CellFrame`]:
/// `u32 LE codepoint` (0..4), `fg rgb` (4..7), `flags` (7), `bg rgb` (8..11), `reserved` (11).
pub const CELL_STRIDE: usize = 12;

/// Cell attribute bitflags stored at byte offset 7 of each packed cell.
pub mod cell_flag {
    pub const HAS_FG: u8 = 1 << 0;
    pub const HAS_BG: u8 = 1 << 1;
    pub const BOLD: u8 = 1 << 2;
    pub const FAINT: u8 = 1 << 3;
    pub const ITALIC: u8 = 1 << 4;
    pub const UNDERLINE: u8 = 1 << 5;
    pub const REVERSE: u8 = 1 << 6;
}

/// Terminal capabilities probed at startup and on resize (`TIOCGWINSZ`, `OSC 11`, env).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalCapabilities {
    pub colors: ColorDepth,
    pub graphics: Protocol,
    pub cell_px_w: u16,
    pub cell_px_h: u16,
    pub dark: bool,
}

impl Default for TerminalCapabilities {
    fn default() -> Self {
        Self {
            colors: ColorDepth::TrueColor,
            graphics: Protocol::Blocks,
            cell_px_w: 8,
            cell_px_h: 16,
            dark: true,
        }
    }
}

impl TerminalCapabilities {
    pub fn colors_name(self) -> &'static str {
        match self.colors {
            ColorDepth::TrueColor => "truecolor",
            ColorDepth::Ansi256 => "256",
            ColorDepth::Ansi16 => "16",
            ColorDepth::Monochrome => "mono",
        }
    }
}

/// Byte layout of a [`PixelFrame`] buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelFormat {
    Rgb24,
    Rgba32,
}

impl PixelFormat {
    pub const fn stride(self) -> usize {
        match self {
            Self::Rgb24 => 3,
            Self::Rgba32 => 4,
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "rgb24" | "rgb" => Some(Self::Rgb24),
            "rgba" | "rgba32" => Some(Self::Rgba32),
            _ => None,
        }
    }
}

/// Native host rasterizer mode for [`PixelFrame`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RasterMode {
    /// 2×3 Unicode Legacy Computing sextants (`U+1FB00..=U+1FB3B`).
    Sextant,
    /// 1×2 Unicode upper half-blocks (`▀`) with exact top/bottom RGB.
    HalfBlock,
    /// 2×2 Unicode quadrant block elements (`▖`..`▟`).
    Quadrant,
    /// 2×4 Unicode Braille patterns (`U+2800..=U+28FF`).
    Braille,
    /// Ordered-dithered luminance ASCII ramp with foreground RGB.
    Ascii,
    /// 2×3 subpixel shape-matched ASCII + ANSI glyphs with full fg + bg color solving.
    Shape,
    /// Stylistic Sobel edge-aligned vibrant ANSI + ASCII mosaic art.
    Mosaic,
}

impl RasterMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "sextant" | "sextants" => Some(Self::Sextant),
            "halfblock" | "half-block" | "blocks" => Some(Self::HalfBlock),
            "quadrant" | "quadrants" => Some(Self::Quadrant),
            "braille" => Some(Self::Braille),
            "ascii" => Some(Self::Ascii),
            "shape" | "shapes" | "ansi" => Some(Self::Shape),
            "mosaic" | "art" | "artistic" => Some(Self::Mosaic),
            _ => None,
        }
    }
}

/// Aspect-ratio fit policy when mapping a [`PixelFrame`] into a cell box.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScaleFit {
    /// Preserve aspect ratio using `(cell_px_w, cell_px_h)`, letterboxing if needed.
    Contain,
    /// Preserve aspect ratio and fill the entire box, center-cropping overflow.
    Cover,
    /// Fill the entire box without preserving aspect ratio.
    Stretch,
}

impl ScaleFit {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "contain" => Some(Self::Contain),
            "cover" => Some(Self::Cover),
            "stretch" => Some(Self::Stretch),
            _ => None,
        }
    }
}

/// Resolution-independent RGB24/RGBA32 pixel buffer rasterized natively in `host/terminal`.
#[derive(Debug, Clone)]
pub struct PixelFrame {
    pub width: u32,
    pub height: u32,
    pub format: PixelFormat,
    pub mode: RasterMode,
    pub fit: ScaleFit,
    pub data: Arc<[u8]>,
}

impl PixelFrame {
    pub fn new(
        width: u32,
        height: u32,
        format: PixelFormat,
        mode: RasterMode,
        fit: ScaleFit,
        data: Arc<[u8]>,
    ) -> Result<Self, String> {
        let needed = (width as usize)
            .checked_mul(height as usize)
            .and_then(|n| n.checked_mul(format.stride()))
            .ok_or_else(|| "pixel frame dimensions overflow".to_string())?;
        if width == 0 || height == 0 {
            return Err("pixel frame width and height must be > 0".into());
        }
        if data.len() < needed {
            return Err(format!(
                "pixel buffer too small: got {} bytes, need at least {needed} ({width}x{height} {:?})",
                data.len(),
                format
            ));
        }
        Ok(Self {
            width,
            height,
            format,
            mode,
            fit,
            data,
        })
    }
}

/// Fixed-stride 12-byte packed cell buffer authored directly by a producer.
#[derive(Debug, Clone)]
pub struct CellFrame {
    pub cols: usize,
    pub rows: usize,
    pub data: Arc<[u8]>,
}

impl CellFrame {
    pub fn new(cols: usize, rows: usize, data: Arc<[u8]>) -> Result<Self, String> {
        let needed = cols
            .checked_mul(rows)
            .and_then(|n| n.checked_mul(CELL_STRIDE))
            .ok_or_else(|| "cell frame dimensions overflow".to_string())?;
        if data.len() < needed {
            return Err(format!(
                "cell buffer too small: got {} bytes, need at least {needed} ({cols}x{rows}x{CELL_STRIDE})",
                data.len()
            ));
        }
        Ok(Self { cols, rows, data })
    }
}

/// Retained immutable payload attached to one terminal surface slot.
#[derive(Debug, Clone)]
pub enum SurfaceFrame {
    Pixels(PixelFrame),
    Cells(CellFrame),
}

/// Laid-out inner content geometry of a surface container plus its mount identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SurfaceGeometry {
    pub cols: usize,
    pub rows: usize,
    pub visible: bool,
    pub mount_gen: u64,
}

/// Presentation acknowledgement returned to producers for host-paced backpressure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PresentAck {
    pub submitted_gen: u64,
    pub presented_gen: u64,
    /// True if this call overwrote an earlier unpresented frame or was dropped due to stale `mount_gen`.
    pub dropped: bool,
    pub last_flush_ms: u32,
}

#[derive(Default)]
struct SurfaceSlot {
    frame: Option<Arc<SurfaceFrame>>,
    geometry: SurfaceGeometry,
    node_id: Option<u32>,
    submitted_gen: u64,
    presented_gen: u64,
    last_flush_ms: u32,
}

/// Session-owned registry of active terminal surfaces (zero process-wide globals, P12).
#[derive(Default)]
pub struct SurfaceStore {
    generation: AtomicU64,
    layout_dirty: AtomicBool,
    slots: Mutex<HashMap<String, SurfaceSlot>>,
    capabilities: Mutex<TerminalCapabilities>,
}

impl SurfaceStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Monotonic visual generation bumped on every accepted frame presentation or clear.
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    /// Returns `true` (and clears the flag) if a new surface ID was registered since the
    /// last layout reconciliation so the host can sync its geometry without waiting for a
    /// scene revision.
    pub fn take_layout_dirty(&self) -> bool {
        self.layout_dirty.swap(false, Ordering::AcqRel)
    }

    /// Ensure a surface slot exists for `id` and return its current geometry.
    pub fn register(&self, id: &str) -> SurfaceGeometry {
        let mut slots = self.slots.lock().unwrap();
        let existed = slots.contains_key(id);
        let geom = slots.entry(id.to_string()).or_default().geometry;
        if !existed {
            self.layout_dirty.store(true, Ordering::Release);
        }
        geom
    }

    /// Current known geometry for `id`.
    pub fn geometry(&self, id: &str) -> SurfaceGeometry {
        let slots = self.slots.lock().unwrap();
        slots.get(id).map(|s| s.geometry).unwrap_or_default()
    }

    /// Snapshot of all currently registered surface IDs.
    pub fn registered_ids(&self) -> HashSet<String> {
        let slots = self.slots.lock().unwrap();
        slots.keys().cloned().collect()
    }

    /// Latest retained frame for `id`, if any.
    pub fn get_frame(&self, id: &str) -> Option<Arc<SurfaceFrame>> {
        let slots = self.slots.lock().unwrap();
        slots.get(id).and_then(|s| s.frame.clone())
    }

    /// Atomically replace the retained frame for `id` (last-write-wins).
    ///
    /// If `expected_mount_gen` is provided and does not match the slot's current
    /// `mount_gen`, the stale frame is rejected without bumping the store generation.
    pub fn present(
        &self,
        id: &str,
        frame: SurfaceFrame,
        expected_mount_gen: Option<u64>,
    ) -> PresentAck {
        let mut slots = self.slots.lock().unwrap();
        let slot = slots.entry(id.to_string()).or_default();
        if let Some(expected) = expected_mount_gen {
            if expected != slot.geometry.mount_gen {
                return PresentAck {
                    submitted_gen: slot.submitted_gen,
                    presented_gen: slot.presented_gen,
                    dropped: true,
                    last_flush_ms: slot.last_flush_ms,
                };
            }
        }
        let dropped = slot.submitted_gen > slot.presented_gen;
        slot.submitted_gen = slot.submitted_gen.wrapping_add(1);
        slot.frame = Some(Arc::new(frame));
        let ack = PresentAck {
            submitted_gen: slot.submitted_gen,
            presented_gen: slot.presented_gen,
            dropped,
            last_flush_ms: slot.last_flush_ms,
        };
        drop(slots);
        self.generation.fetch_add(1, Ordering::AcqRel);
        ack
    }

    /// Clear any retained frame for `id` so the element reverts to its background/children.
    pub fn clear(&self, id: &str) {
        let mut slots = self.slots.lock().unwrap();
        if let Some(slot) = slots.get_mut(id) {
            slot.presented_gen = slot.submitted_gen;
            if slot.frame.take().is_some() {
                drop(slots);
                self.generation.fetch_add(1, Ordering::AcqRel);
            }
        }
    }

    /// Reconcile settled layout geometry `(id, node_id, inner_cols, inner_rows)` for all
    /// currently mounted elements. Returns `(id, new_geometry)` for every registered
    /// surface whose geometry, visibility, or `mount_gen` changed.
    pub fn sync_layout(
        &self,
        mounted: &[(String, u32, usize, usize)],
    ) -> Vec<(String, SurfaceGeometry)> {
        let mut slots = self.slots.lock().unwrap();
        if slots.is_empty() {
            return Vec::new();
        }
        let by_id: HashMap<&str, (u32, usize, usize)> = mounted
            .iter()
            .map(|(id, nid, cols, rows)| (id.as_str(), (*nid, *cols, *rows)))
            .collect();

        let mut changed = Vec::new();
        for (id, slot) in slots.iter_mut() {
            match by_id.get(id.as_str()).copied() {
                Some((nid, cols, rows)) => {
                    let visible = cols > 0 && rows > 0;
                    let remounted = slot.node_id != Some(nid) || !slot.geometry.visible && visible;
                    let next_mount = if remounted && visible {
                        // Drop any stale frame only when replacing a *prior* mounted node
                        // (preserve frames presented during module init before first layout).
                        if slot.node_id.is_some() && slot.node_id != Some(nid) {
                            slot.frame = None;
                            slot.presented_gen = slot.submitted_gen;
                        }
                        slot.geometry.mount_gen.wrapping_add(1)
                    } else {
                        slot.geometry.mount_gen
                    };
                    slot.node_id = Some(nid);
                    let next = SurfaceGeometry {
                        cols,
                        rows,
                        visible,
                        mount_gen: next_mount,
                    };
                    if next != slot.geometry {
                        slot.geometry = next;
                        changed.push((id.clone(), next));
                    }
                }
                None => {
                    if slot.geometry.visible || slot.node_id.is_some() {
                        slot.node_id = None;
                        slot.frame = None;
                        slot.presented_gen = slot.submitted_gen;
                        let next = SurfaceGeometry {
                            cols: 0,
                            rows: 0,
                            visible: false,
                            mount_gen: slot.geometry.mount_gen.wrapping_add(1),
                        };
                        slot.geometry = next;
                        changed.push((id.clone(), next));
                    }
                }
            }
        }
        changed
    }

    /// Rebind surface `node_id`s after a live Contract `Plan` reload (LLP 1211.003 D3).
    ///
    /// Unlike [`Self::sync_layout`], a surface that stays mounted and visible across a plan
    /// swap keeps its retained `frame` and `mount_gen` intact even though the new `CoreEngine`
    /// minted a fresh scene `u32` node ID. Surfaces genuinely removed by the new plan are
    /// cleared and unmounted normally.
    pub fn rebind_after_reload(
        &self,
        mounted: &[(String, u32, usize, usize)],
    ) -> Vec<(String, SurfaceGeometry)> {
        let mut slots = self.slots.lock().unwrap();
        if slots.is_empty() {
            return Vec::new();
        }
        let by_id: HashMap<&str, (u32, usize, usize)> = mounted
            .iter()
            .map(|(id, nid, cols, rows)| (id.as_str(), (*nid, *cols, *rows)))
            .collect();

        let mut changed = Vec::new();
        for (id, slot) in slots.iter_mut() {
            match by_id.get(id.as_str()).copied() {
                Some((nid, cols, rows)) => {
                    let visible = cols > 0 && rows > 0;
                    let newly_shown = !slot.geometry.visible && visible;
                    let next_mount = if newly_shown {
                        slot.geometry.mount_gen.wrapping_add(1)
                    } else {
                        slot.geometry.mount_gen
                    };
                    slot.node_id = Some(nid);
                    let next = SurfaceGeometry {
                        cols,
                        rows,
                        visible,
                        mount_gen: next_mount,
                    };
                    if next != slot.geometry {
                        slot.geometry = next;
                        changed.push((id.clone(), next));
                    }
                }
                None => {
                    if slot.geometry.visible || slot.node_id.is_some() {
                        slot.node_id = None;
                        slot.frame = None;
                        slot.presented_gen = slot.submitted_gen;
                        let next = SurfaceGeometry {
                            cols: 0,
                            rows: 0,
                            visible: false,
                            mount_gen: slot.geometry.mount_gen.wrapping_add(1),
                        };
                        slot.geometry = next;
                        changed.push((id.clone(), next));
                    }
                }
            }
        }
        changed
    }

    /// Record that the host flushed the latest frame to the terminal, advancing
    /// `presented_gen` and returning acknowledgements for surfaces that progressed.
    pub fn mark_presented(&self, flush_ms: u32) -> Vec<(String, PresentAck)> {
        let mut slots = self.slots.lock().unwrap();
        let mut acks = Vec::new();
        for (id, slot) in slots.iter_mut() {
            slot.last_flush_ms = flush_ms;
            if slot.presented_gen != slot.submitted_gen {
                slot.presented_gen = slot.submitted_gen;
                acks.push((
                    id.clone(),
                    PresentAck {
                        submitted_gen: slot.submitted_gen,
                        presented_gen: slot.presented_gen,
                        dropped: false,
                        last_flush_ms: flush_ms,
                    },
                ));
            }
        }
        acks
    }

    pub fn capabilities(&self) -> TerminalCapabilities {
        *self.capabilities.lock().unwrap()
    }

    /// Update probed capabilities; returns `true` if any field changed.
    pub fn set_capabilities(&self, caps: TerminalCapabilities) -> bool {
        let mut cur = self.capabilities.lock().unwrap();
        if *cur == caps {
            return false;
        }
        *cur = caps;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one_cell_frame(ch: char) -> SurfaceFrame {
        let mut buf = [0u8; CELL_STRIDE];
        buf[0..4].copy_from_slice(&(ch as u32).to_le_bytes());
        buf[4..7].copy_from_slice(&[255, 128, 64]);
        buf[7] = cell_flag::HAS_FG;
        SurfaceFrame::Cells(CellFrame::new(1, 1, Arc::from(buf)).unwrap())
    }

    #[test]
    fn mount_gen_rejects_stale_frame_after_remount() {
        let store = SurfaceStore::new();
        let _ = store.register("video");
        let ch1 = store.sync_layout(&[("video".into(), 10, 40, 20)]);
        assert_eq!(ch1.len(), 1);
        let gen1 = ch1[0].1.mount_gen;
        assert!(gen1 > 0);

        let ack1 = store.present("video", one_cell_frame('A'), Some(gen1));
        assert!(!ack1.dropped);
        assert_eq!(ack1.submitted_gen, 1);

        // Unmount and remount under a new scene node id at the exact same size.
        let _ = store.sync_layout(&[]);
        let ch2 = store.sync_layout(&[("video".into(), 22, 40, 20)]);
        let gen2 = ch2[0].1.mount_gen;
        assert!(gen2 > gen1);
        assert!(
            store.get_frame("video").is_none(),
            "remount clears old frame"
        );

        // Late frame tagged with stale gen1 must be rejected without bumping generation.
        let before = store.generation();
        let stale = store.present("video", one_cell_frame('X'), Some(gen1));
        assert!(stale.dropped);
        assert_eq!(store.generation(), before);
        assert!(store.get_frame("video").is_none());

        // Frame tagged with gen2 succeeds.
        let ok = store.present("video", one_cell_frame('B'), Some(gen2));
        assert!(!ok.dropped);
        assert!(store.get_frame("video").is_some());
    }

    #[test]
    fn last_write_wins_and_post_flush_pacing_acks() {
        let store = SurfaceStore::new();
        let _ = store.register("video");
        let a1 = store.present("video", one_cell_frame('1'), None);
        assert!(!a1.dropped);
        assert_eq!(a1.submitted_gen, 1);
        assert_eq!(a1.presented_gen, 0);

        // Second write before host flushes overwrites and sets dropped = true.
        let a2 = store.present("video", one_cell_frame('2'), None);
        assert!(a2.dropped);
        assert_eq!(a2.submitted_gen, 2);
        assert_eq!(a2.presented_gen, 0);

        let presented = store.mark_presented(4);
        assert_eq!(presented.len(), 1);
        assert_eq!(presented[0].0, "video");
        assert_eq!(presented[0].1.presented_gen, 2);
        assert_eq!(presented[0].1.last_flush_ms, 4);

        // Subsequent mark_presented with no new writes emits nothing.
        assert!(store.mark_presented(1).is_empty());
    }
}
