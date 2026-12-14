//! Serial write calls from a linked Apple clipboard presenter (LLP 1172.008 E2).
#![allow(unsafe_code)]

use crate::{schema, MAX_CLIPBOARD_BYTES, PACKAGE_ID};
use exact_module_door::lease::{Admission, HostCoordinatorRegistry};
use exact_module_door::{Binding, CallOrigin, ModuleDoor, PermissionState, SessionGrants};
use exact_module_schema::Target;
use serde_json::Value;

pub struct AppleWriter {
    door: ModuleDoor,
    coordinators: HostCoordinatorRegistry,
    owner: u64,
}

/// The host creates one writer for a mounted session and its compiled grant closure.
#[no_mangle]
pub extern "C" fn exact_clipboard_writer_open(
    session: u64,
    generation: u64,
    granted: bool,
) -> *mut AppleWriter {
    let mut grants = SessionGrants::default();
    if granted {
        grants.allow_capability("clipboard.write");
    }
    let target = if cfg!(target_os = "macos") {
        Target::Macos
    } else {
        Target::Ios
    };
    let Ok(mut door) = ModuleDoor::new(session, generation, target, vec![schema()], grants, false)
    else {
        return std::ptr::null_mut();
    };
    if door
        .bind_package(
            PACKAGE_ID,
            "default",
            Binding::Real,
            ["core".into()].into(),
            true,
            PermissionState::Granted,
        )
        .is_err()
    {
        return std::ptr::null_mut();
    }
    Box::into_raw(Box::new(AppleWriter {
        door,
        coordinators: Default::default(),
        owner: session,
    }))
}

/// # Safety
/// The writer is live and exclusive. The UTF-8 input is readable for this call
/// and `request` is writable. A successful begin requires one matching finish.
#[no_mangle]
pub unsafe extern "C" fn exact_clipboard_writer_begin(
    writer: *mut AppleWriter,
    text: *const u8,
    len: usize,
    foreground: bool,
    request: *mut u64,
) -> bool {
    let (Some(w), Some(out)) = (writer.as_mut(), request.as_mut()) else {
        return false;
    };
    if len > MAX_CLIPBOARD_BYTES || (len != 0 && text.is_null()) || w.door.pending_call_count() != 0
    {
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
    let args = [("text".to_owned(), Value::String(text.into()))].into();
    let Ok((ctx, Admission::Acquired(_))) = w.door.admit_call(
        &mut w.coordinators,
        PACKAGE_ID,
        "writeText",
        &args,
        w.owner,
        CallOrigin::App,
        false,
        foreground,
        false,
        None,
        None,
    ) else {
        return false;
    };
    *out = ctx.request_id;
    true
}

/// # Safety
/// The serial presenter owns the writer and reports the outcome of this request.
#[no_mangle]
pub unsafe extern "C" fn exact_clipboard_writer_finish(
    writer: *mut AppleWriter,
    request: u64,
    succeeded: bool,
) -> bool {
    let Some(w) = writer.as_mut() else {
        return false;
    };
    let reply = if succeeded {
        Ok(Value::Null)
    } else {
        Err("PASTEBOARD_WRITE_FAILED".into())
    };
    w.door
        .deliver_reply(&mut w.coordinators, request, &reply)
        .is_ok()
}

/// # Safety
/// The caller relinquishes the writer after its last call.
#[no_mangle]
pub unsafe extern "C" fn exact_clipboard_writer_close(writer: *mut AppleWriter) {
    if !writer.is_null() {
        let mut w = Box::from_raw(writer);
        w.door.destroy(&mut w.coordinators);
    }
}
