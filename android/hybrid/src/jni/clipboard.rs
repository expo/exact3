use super::*;
use crate::clipboard::Mount;

/// The owner supplies one writable ticket slot and retains the session through this call.
#[no_mangle]
pub unsafe extern "system" fn Java_exact_android_ClipboardNative_next(
    env: JNIEnv,
    _: JClass,
    handle: JLong,
    lifecycle: JLong,
    account: JLong,
    stamp: JLongArray,
) -> JString {
    let Some(session) = (handle as *mut Session).as_mut() else {
        return ptr::null_mut();
    };
    let length: extern "C" fn(JNIEnv, JArray) -> JSize =
        std::mem::transmute(env_fn(env, FN_GET_ARRAY_LENGTH));
    if stamp.is_null() || length(env, stamp) != 1 {
        return ptr::null_mut();
    }
    let header = session.snapshot.header;
    let writes = &mut session.clipboard;
    writes.observe(Mount {
        session: header.session,
        generation: header.generation,
        lifecycle,
        account,
    });
    session
        .engine
        .take_clipboard_writes(|text| writes.push(text));
    let next = writes.next();
    let set: extern "C" fn(JNIEnv, JLongArray, JSize, JSize, *const JLong) =
        std::mem::transmute(env_fn(env, FN_SET_LONG_ARRAY_REGION));
    set(env, stamp, 0, 1, &(writes.active_ticket() as JLong));
    let Some((ticket, text)) = next else {
        return ptr::null_mut();
    };
    let value = new_jstring(env, &text);
    if value.is_null() {
        writes.finish(ticket, false);
    }
    value
}

#[no_mangle]
pub unsafe extern "system" fn Java_exact_android_ClipboardNative_finish(
    _: JNIEnv,
    _: JClass,
    handle: JLong,
    ticket: JLong,
    success: JBoolean,
) {
    if let Some(session) = (handle as *mut Session).as_mut() {
        session.clipboard.finish(ticket as u64, success != 0);
    }
}
