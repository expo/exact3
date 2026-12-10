//! Raw zero-bindgen WebAssembly FFI bridge (`exact_os_text`) for browser Worker
//! `OffscreenCanvas` 2D text shaping & glyph rasterization (`"WebCanvas2D"`).
//!
//! Strictly `P12`-clean: zero process-wide mutable state; scratch buffer lives
//! inside [`WebOsTextBridge`] behind a `RefCell` (wasm32 is single-threaded).
//! Host imports write packed little-endian `"EXSL"` / `"EXOG"` packets directly
//! into the caller-owned scratch slice so the host never calls back into WASM
//! allocation during shaping or rasterization.

use exact_game_host::OsTextBridge;
use std::cell::RefCell;

/// Initial and maximum caller-owned FFI scratch buffer capacity (bytes).
/// Covers up to a full `254 × 254 × 4 + 20 = 258,084` byte RGBA8 emoji glyph packet.
const INITIAL_SCRATCH_CAP: usize = 16 * 1024;
const MAX_SCRATCH_CAP: usize = 262_144;

#[link(wasm_import_module = "exact_os_text")]
extern "C" {
    fn shape_line(
        ptr: *const u8,
        len: u32,
        size_px: f32,
        bold: u32,
        out_ptr: *mut u8,
        out_cap: u32,
    ) -> u32;

    fn rasterize_glyph(
        face_index: u32,
        gid: u16,
        size_px: f32,
        out_ptr: *mut u8,
        out_cap: u32,
    ) -> u32;
}

/// Session-owned `OsTextBridge` backed by browser Worker `OffscreenCanvas` 2D
/// (`exact_os_text::{shape_line, rasterize_glyph}`).
pub struct WebOsTextBridge {
    scratch: RefCell<Vec<u8>>,
}

// SAFETY: `wasm32-unknown-unknown` without atomics is single-threaded per Web Worker instance;
// `WebOsTextBridge` is owned by a single session inside that Worker (P12).
unsafe impl Send for WebOsTextBridge {}
unsafe impl Sync for WebOsTextBridge {}

impl Default for WebOsTextBridge {
    fn default() -> Self {
        Self::new()
    }
}

impl WebOsTextBridge {
    /// Creates a new session-scoped Web `OffscreenCanvas` 2D OS text bridge.
    pub fn new() -> Self {
        Self {
            scratch: RefCell::new(vec![0u8; INITIAL_SCRATCH_CAP]),
        }
    }

    fn call_into_scratch(&self, mut call: impl FnMut(*mut u8, u32) -> u32) -> Option<Vec<u8>> {
        let mut buf = self.scratch.borrow_mut();
        let cap = buf.len().min(MAX_SCRATCH_CAP);
        let written = call(buf.as_mut_ptr(), cap as u32) as usize;
        if written == 0 {
            return None;
        }
        if written <= cap {
            return Some(buf[..written].to_vec());
        }
        // Host signaled required byte length (> cap): resize once up to MAX_SCRATCH_CAP and retry.
        if written > MAX_SCRATCH_CAP {
            return None;
        }
        buf.resize(written, 0);
        let retry = call(buf.as_mut_ptr(), written as u32) as usize;
        if retry == 0 || retry > buf.len() {
            return None;
        }
        Some(buf[..retry].to_vec())
    }
}

impl OsTextBridge for WebOsTextBridge {
    fn shape_line(&self, text: &str, size_px: f32, bold: bool) -> Option<Vec<u8>> {
        let bytes = text.as_bytes();
        let len = u32::try_from(bytes.len()).ok()?;
        let bold_u32 = u32::from(bold);
        self.call_into_scratch(|out_ptr, out_cap| {
            // SAFETY: `bytes` is a live UTF-8 slice of length `len`; `out_ptr` points to a
            // valid writable scratch buffer of `out_cap` bytes owned exclusively by `self`.
            unsafe { shape_line(bytes.as_ptr(), len, size_px, bold_u32, out_ptr, out_cap) }
        })
    }

    fn rasterize_glyph(&self, face_index: u32, gid: u16, size_px: f32) -> Option<Vec<u8>> {
        self.call_into_scratch(|out_ptr, out_cap| {
            // SAFETY: `out_ptr` points to a valid writable scratch buffer of `out_cap` bytes
            // owned exclusively by `self`.
            unsafe { rasterize_glyph(face_index, gid, size_px, out_ptr, out_cap) }
        })
    }
}
