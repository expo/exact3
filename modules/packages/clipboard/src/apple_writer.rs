//! Serial write calls from a linked Apple clipboard presenter (LLP 1172.008 E2).
#![allow(unsafe_code)]

use crate::{writer::ClipboardWriter, MAX_CLIPBOARD_BYTES};
use exact_module_schema::Target;

/// The host creates one writer for a mounted session and its compiled grant closure.
#[no_mangle]
pub extern "C" fn exact_clipboard_writer_open(
    session: u64,
    generation: u64,
    granted: bool,
) -> *mut ClipboardWriter {
    let target = if cfg!(target_os = "macos") {
        Target::Macos
    } else {
        Target::Ios
    };
    ClipboardWriter::open(session, generation, target, granted)
        .map_or(std::ptr::null_mut(), |writer| {
            Box::into_raw(Box::new(writer))
        })
}

/// # Safety
/// The writer is live and exclusive. The UTF-8 input is readable for this call
/// and `request` is writable. A successful begin requires one matching finish.
#[no_mangle]
pub unsafe extern "C" fn exact_clipboard_writer_begin(
    writer: *mut ClipboardWriter,
    text: *const u8,
    len: usize,
    foreground: bool,
    request: *mut u64,
) -> bool {
    let (Some(w), Some(out)) = (writer.as_mut(), request.as_mut()) else {
        return false;
    };
    if len > MAX_CLIPBOARD_BYTES || (len != 0 && text.is_null()) {
        return false;
    }
    let bytes = if len == 0 {
        &[]
    } else {
        std::slice::from_raw_parts(text, len)
    };
    let Ok(text) = std::str::from_utf8(bytes) else {
        return false;
    };
    let Some(id) = w.begin(text, foreground) else {
        return false;
    };
    *out = id;
    true
}

/// # Safety
/// The serial presenter owns the writer and reports the outcome of this request.
#[no_mangle]
pub unsafe extern "C" fn exact_clipboard_writer_finish(
    writer: *mut ClipboardWriter,
    request: u64,
    succeeded: bool,
) -> bool {
    writer
        .as_mut()
        .is_some_and(|writer| writer.finish(request, succeeded))
}

/// # Safety
/// The caller relinquishes the writer after its last call.
#[no_mangle]
pub unsafe extern "C" fn exact_clipboard_writer_close(writer: *mut ClipboardWriter) {
    if !writer.is_null() {
        drop(Box::from_raw(writer));
    }
}
