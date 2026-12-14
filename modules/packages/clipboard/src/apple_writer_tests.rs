use super::apple_writer::*;
use crate::MAX_CLIPBOARD_BYTES;

#[test]
#[allow(unsafe_code)]
fn a_serial_writer_needs_a_grant_a_foreground_session_and_a_matching_reply() {
    let mut request = 0;
    let text = "diary 🥑".as_bytes();
    // Each writer is exclusively owned until close. Each nonempty buffer is
    // readable for its declared length, except the null input rejected by size.
    unsafe {
        let denied = exact_clipboard_writer_open(1, 2, false);
        assert!(!denied.is_null());
        assert!(!exact_clipboard_writer_begin(
            denied,
            text.as_ptr(),
            text.len(),
            true,
            &mut request
        ));
        exact_clipboard_writer_close(denied);
        let writer = exact_clipboard_writer_open(1, 2, true);
        assert!(!writer.is_null());
        assert!(!exact_clipboard_writer_begin(
            writer,
            text.as_ptr(),
            text.len(),
            false,
            &mut request
        ));
        assert!(!exact_clipboard_writer_begin(
            writer,
            std::ptr::null(),
            MAX_CLIPBOARD_BYTES + 1,
            true,
            &mut request
        ));
        assert!(!exact_clipboard_writer_begin(
            writer,
            [0xff].as_ptr(),
            1,
            true,
            &mut request
        ));
        assert!(exact_clipboard_writer_begin(
            writer,
            text.as_ptr(),
            text.len(),
            true,
            &mut request
        ));
        assert!(!exact_clipboard_writer_finish(writer, request + 1, true));
        assert!(!exact_clipboard_writer_begin(
            writer,
            text.as_ptr(),
            text.len(),
            true,
            &mut request
        ));
        assert!(exact_clipboard_writer_finish(writer, request, true));
        assert!(!exact_clipboard_writer_finish(writer, request, true));
        assert!(exact_clipboard_writer_begin(
            writer,
            std::ptr::null(),
            0,
            true,
            &mut request
        ));
        assert!(exact_clipboard_writer_finish(writer, request, false));
        exact_clipboard_writer_close(writer);
    }
}
