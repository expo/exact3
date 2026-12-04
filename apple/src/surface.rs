//! Apple session surface record and `postMessage` bridge for hosted worlds
//! (LLP 1187.000 U3, A6). Dead-stripped by `-dead_strip` for apps without worlds.

use super::{c_void, slice, Session};

impl Session {
    /// Deliver a plain JSON record from a mounted world surface into the runner.
    pub fn set_surface_record(&mut self, name: &str, json: Option<&str>) -> bool {
        let result = self
            .engine()
            .and_then(|loaded| loaded.engine.set_surface_record(name, json));
        match result {
            Ok(_) => true,
            Err(why) => {
                self.error = why;
                false
            }
        }
    }

    /// Drain queued `postMessage(text, surface)` commands as a JSON array of
    /// `[surface, text]` pairs into `self.output` (zero extra stored fields).
    pub fn take_surface_posts_json(&mut self) -> &[u8] {
        let posts = match self.engine() {
            Ok(loaded) => loaded.engine.take_surface_posts(),
            Err(_) => Vec::new(),
        };
        if posts.is_empty() {
            self.output.clear();
            return self.output.as_bytes();
        }
        let encoded = serde_json::to_string(&posts).unwrap_or_default();
        self.output(encoded)
    }
}

/// # Safety
/// `raw` is a live exclusive `Session`; `name` and `json` are valid UTF-8 byte slices.
#[cfg_attr(any(not(feature = "captured-archive"), exact_apple_canvas), no_mangle)]
pub unsafe extern "C" fn exact_session_set_surface_record(
    raw: *mut c_void,
    name: *const u8,
    name_len: usize,
    json: *const u8,
    json_len: usize,
) -> bool {
    if raw.is_null() || name.is_null() || name_len == 0 {
        return false;
    }
    let s = &mut *raw.cast::<Session>();
    let Ok(surface) = std::str::from_utf8(slice::from_raw_parts(name, name_len)) else {
        return false;
    };
    let text = if json.is_null() {
        None
    } else {
        match std::str::from_utf8(slice::from_raw_parts(json, json_len)) {
            Ok(t) => Some(t),
            Err(_) => return false,
        }
    };
    s.set_surface_record(surface, text)
}

/// # Safety
/// `raw` is a live exclusive `Session` and `len` is writable; returned pointer is
/// borrowed until the next session output call.
#[cfg_attr(any(not(feature = "captured-archive"), exact_apple_canvas), no_mangle)]
pub unsafe extern "C" fn exact_session_take_surface_posts(
    raw: *mut c_void,
    len: *mut usize,
) -> *const u8 {
    if raw.is_null() || len.is_null() {
        return std::ptr::null();
    }
    let s = &mut *raw.cast::<Session>();
    let bytes = s.take_surface_posts_json();
    *len = bytes.len();
    bytes.as_ptr()
}
