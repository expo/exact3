//! Optional transport calls borrow the loader's own records; all calls are on its owner turn.
#[cfg(not(feature = "captured-carrier"))]
use exact_apple_session::Session;
use exact_apple_session::BODY_CEILING;
use exact_engine_api::*;
use exact_loader::Exchange;
#[cfg(not(feature = "captured-carrier"))]
use std::collections::BTreeMap;
use std::{
    ffi::{c_char, c_void, CStr},
    ptr, slice,
};
type Request = Work<Exchange>;
/// The session's Loader is constructed with this ceiling. Admission precedes each Swift append.
#[no_mangle]
pub extern "C" fn exact_carrier_body_ceiling() -> usize {
    BODY_CEILING
}
/// # Safety
/// Session is exclusive; start takes ownership of each request and abort borrows its ticket.
#[cfg(not(feature = "captured-carrier"))]
#[no_mangle]
pub unsafe extern "C" fn exact_carrier_poll(
    raw: *mut c_void,
    context: *mut c_void,
    start: extern "C" fn(*mut c_void, *mut c_void),
    abort: extern "C" fn(*mut c_void, u64),
) {
    let s = &mut *raw.cast::<Session>();
    s.advance_live_clock();
    let e = s
        .engine()
        .expect("transport session did not boot; recreate it with a valid plan");
    for ticket in e.take_cancelled() {
        abort(context, ticket);
    }
    for request in e.take_work() {
        start(context, Box::into_raw(Box::new(request)).cast());
    }
}
/// # Safety
/// Request is an owned, unfreed Work from poll, with no remaining borrowers.
#[no_mangle]
pub unsafe extern "C" fn exact_carrier_release(raw: *mut c_void) {
    drop(Box::from_raw(raw.cast::<Request>()));
}
/// # Safety
/// Request remains live throughout the call.
#[no_mangle]
pub unsafe extern "C" fn exact_carrier_ticket(raw: *const c_void) -> u64 {
    (*raw.cast::<Request>()).capability.info().ticket
}
macro_rules! bytes {
    ($name:ident, $field:ident) => {
        /// # Safety
        /// Request is live; len is writable. Bytes are borrowed from the request.
        #[no_mangle]
        pub unsafe extern "C" fn $name(raw: *const c_void, len: *mut usize) -> *const u8 {
            let value = &(*raw.cast::<Request>()).$field;
            *len = value.len();
            value.as_ptr()
        }
    };
}
bytes!(exact_carrier_url, url);
bytes!(exact_carrier_method, method);
bytes!(exact_carrier_request_body, body);
/// # Safety
/// Request is live.
#[no_mangle]
pub unsafe extern "C" fn exact_carrier_header_count(raw: *const c_void) -> usize {
    (*raw.cast::<Request>()).headers.len()
}
macro_rules! header {
    ($name:ident,$index:tt) => {
        /// # Safety
        /// Request is live; index is below header_count, len is writable.
        #[no_mangle]
        pub unsafe extern "C" fn $name(
            raw: *const c_void,
            index: usize,
            len: *mut usize,
        ) -> *const u8 {
            let value = &(&(*raw.cast::<Request>()).headers)[index].$index;
            *len = value.len();
            value.as_ptr()
        }
    };
}
header!(exact_carrier_header_name, 0);
header!(exact_carrier_header_value, 1);
/// # Safety
/// Transfer the result once to deliver.
#[no_mangle]
pub unsafe extern "C" fn exact_carrier_response(status: u16) -> *mut c_void {
    Box::into_raw(Box::new(Reply::Response {
        status,
        headers: vec![],
        body: vec![],
    }))
    .cast()
}
/// # Safety
/// Reply is exclusive, strings are null-terminated UTF-8.
#[no_mangle]
pub unsafe extern "C" fn exact_carrier_header(
    raw: *mut c_void,
    name: *const c_char,
    value: *const c_char,
) {
    if let Reply::Response { headers, .. } = &mut *raw.cast::<Reply>() {
        headers.push((
            CStr::from_ptr(name).to_string_lossy().into_owned(),
            CStr::from_ptr(value).to_string_lossy().into_owned(),
        ));
    }
}
/// # Safety
/// Reply is exclusive; bytes are readable for len, already admitted by the carrier.
#[no_mangle]
pub unsafe extern "C" fn exact_carrier_body(raw: *mut c_void, bytes: *const u8, len: usize) {
    if let Reply::Response { body, .. } = &mut *raw.cast::<Reply>() {
        if len > 0 {
            *body = slice::from_raw_parts(bytes, len).to_vec();
        }
    }
}
/// # Safety
/// Message is null-terminated UTF-8. Transfer the result once to deliver.
#[no_mangle]
pub unsafe extern "C" fn exact_carrier_failure(message: *const c_char, kind: u32) -> *mut c_void {
    let kind = match kind {
        0 => FailureKind::Network,
        1 => FailureKind::Refused,
        2 => FailureKind::Timeout,
        _ => panic!("unknown carrier failure; use network, refused or timeout"),
    };
    Box::into_raw(Box::new(Reply::Failed {
        kind,
        message: CStr::from_ptr(message).to_string_lossy().into_owned(),
    }))
    .cast()
}
/// # Safety
/// Session is exclusive on its owner turn; request is live; reply transfers ownership.
#[cfg(not(feature = "captured-carrier"))]
#[no_mangle]
pub unsafe extern "C" fn exact_carrier_deliver(
    raw: *mut c_void,
    request: *const c_void,
    reply: *mut c_void,
    len: *mut usize,
) -> *const u8 {
    let s = &mut *raw.cast::<Session>();
    s.advance_live_clock();
    let reply = *Box::from_raw(reply.cast::<Reply>());
    let value = match s.engine() {
        Ok(e) => format!(
            "{:?}",
            e.deliver(&(*request.cast::<Request>()).capability, reply)
        ),
        Err(e) => e,
    };
    let bytes = s.output(value);
    *len = bytes.len();
    bytes.as_ptr()
}
/// Open `session` at `url` seeded with an optional persisted `EXKP` kept-answers image
/// (`LLP 1240.002` D4). Falls back cleanly on corrupt/mismatched kept bytes.
///
/// # Safety
/// `raw` is an exclusive `Session`; `url` and `kept` are readable for their lengths when non-null.
#[cfg(not(feature = "captured-carrier"))]
#[no_mangle]
pub unsafe extern "C" fn exact_carrier_open_kept(
    raw: *mut c_void,
    url: *const u8,
    url_len: usize,
    kept: *const u8,
    kept_len: usize,
) -> bool {
    let s = &mut *raw.cast::<Session>();
    let Ok(original) = std::str::from_utf8(if url.is_null() || url_len == 0 {
        b"/"
    } else {
        slice::from_raw_parts(url, url_len)
    }) else {
        return false;
    };
    let kept_slice = if kept.is_null() || kept_len == 0 {
        &[]
    } else {
        slice::from_raw_parts(kept, kept_len)
    };
    let settle = s.settler();
    let stripped = original
        .strip_prefix("exact3://")
        .or_else(|| original.strip_prefix("exact://"))
        .unwrap_or(original);
    let result = s.engine().and_then(|e| {
        e.open_kept(stripped, kept_slice)
            .map_err(|err| format!("unknown location {original}: {err:?}; open exact3:///"))?;
        settle(e);
        Ok(())
    });
    s.record(result)
}
/// Drain the updated `EXKP` kept-answers image from `session` if a committed turn changed a
/// `keep` resource (`LLP 1240.002` D4). Caller frees non-null result via `exact_carrier_free_bytes`.
///
/// # Safety
/// `raw` is an exclusive `Session`; `len` is writable.
#[cfg(not(feature = "captured-carrier"))]
#[no_mangle]
pub unsafe extern "C" fn exact_carrier_take_kept(raw: *mut c_void, len: *mut usize) -> *const u8 {
    let s = &mut *raw.cast::<Session>();
    let Some(bytes) = s.engine().ok().and_then(|e| e.take_kept()) else {
        *len = 0;
        return ptr::null();
    };
    let mut boxed = bytes.into_boxed_slice();
    *len = boxed.len();
    let ptr = boxed.as_mut_ptr();
    std::mem::forget(boxed);
    ptr
}
/// Free an owned byte buffer returned by `exact_carrier_take_kept`.
///
/// # Safety
/// `ptr` and `len` came from a prior `exact_carrier_take_kept` call and are freed once.
#[no_mangle]
pub unsafe extern "C" fn exact_carrier_free_bytes(ptr: *mut u8, len: usize) {
    if !ptr.is_null() && len > 0 {
        let _ = Box::from_raw(ptr::slice_from_raw_parts_mut(ptr, len));
    }
}
/// # Safety
/// `plan` and `url` are readable for their lengths; `emit` borrows each resolved method, URL,
/// NUL-delimited header pairs (`name\0value\0...`), and body bytes for the duration of the call
/// (`LLP 1240.002` D2).
#[no_mangle]
pub unsafe extern "C" fn exact_carrier_launch_requests(
    plan: *const u8,
    plan_len: usize,
    url: *const u8,
    url_len: usize,
    context: *mut c_void,
    emit: extern "C" fn(
        *mut c_void,
        *const u8,
        usize,
        *const u8,
        usize,
        *const u8,
        usize,
        *const u8,
        usize,
    ),
) {
    if plan.is_null() || plan_len == 0 || url.is_null() {
        return;
    }
    let bytes = slice::from_raw_parts(plan, plan_len);
    let Ok(location) = std::str::from_utf8(slice::from_raw_parts(url, url_len)) else {
        return;
    };
    for req in exact_loader::launch::requests(bytes, location) {
        if req.method != "GET" && req.method != "POST" {
            continue;
        }
        let mut headers = Vec::new();
        for (name, value) in &req.headers {
            headers.extend_from_slice(name.as_bytes());
            headers.push(0);
            headers.extend_from_slice(value.as_bytes());
            headers.push(0);
        }
        emit(
            context,
            req.method.as_ptr(),
            req.method.len(),
            req.url.as_ptr(),
            req.url.len(),
            headers.as_ptr(),
            headers.len(),
            req.body.as_ptr(),
            req.body.len(),
        );
    }
}
#[path = "tests/bridge.rs"]
mod checks;

#[cfg(not(exact_core_product))]
pub use registry::*;

#[cfg(not(exact_core_product))]
mod registry {
    use super::*;
    use crate::ArchiveRegistry;

    include!("../link_table.rs");
    macro_rules! request_exports {
        (@one core $name:ident => $field:ident) => {};
        (@one request requests => requests) => {
            pub mod requests {
                use super::*;
                /// # Safety
                /// Selection is exclusive and belongs to this archive's constructor.
                #[no_mangle]
                pub unsafe extern "C" fn exact_links_requests(raw: *mut c_void) {
                    (*raw.cast::<ArchiveRegistry>()).select_requests();
                }
            }
        };
        (@one request requests_account => requests) => {
            pub mod requests_account {
                use super::*;
                /// # Safety
                /// Selection is exclusive and belongs to this archive's constructor.
                #[no_mangle]
                pub unsafe extern "C" fn exact_links_requests_account(raw: *mut c_void) {
                    (*raw.cast::<ArchiveRegistry>()).select_account_requests();
                }
            }
        };
        (@one request $name:ident => $field:ident) => {
            pub mod $name {
                use super::*;
                /// # Safety
                /// Selection is exclusive and transferred once to the session constructor.
                #[export_name = concat!("exact_links_", stringify!($name))]
                pub unsafe extern "C" fn select(raw: *mut c_void) {
                    (*raw.cast::<ArchiveRegistry>()).transport = true;
                }
            }
        };
        ($($name:ident => $field:ident [$catalogue:ident $($selection:tt)*]),*) => {
            $(request_exports!(@one $catalogue $name => $field);)*
        };
    }
    apple_links!(request_exports);
}
