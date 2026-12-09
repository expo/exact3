//! Android Tier-2 JNI helpers (`LLP 1236.000` D4, `P9`).
//!
//! Queries `android.os.Build$VERSION.SDK_INT` dynamically and exports
//! `Java_exact_android_Native_invalidateTier2Env` only when built with
//! `--features tier2-text --cfg exact_tier2_text`.

use super::{delete_local_ref, env_fn, JClass, JInt, JLong, JNIEnv};
use crate::jni::raw::{exception_pending, find_class};
use crate::Session;
use std::ffi::{c_char, c_void};

const FN_EXCEPTION_CLEAR: usize = 17;
const FN_GET_STATIC_FIELD_ID: usize = 144;
const FN_GET_STATIC_INT_FIELD: usize = 150;

unsafe fn clear_if_exception(env: JNIEnv) -> bool {
    if exception_pending(env) {
        let clear: extern "C" fn(JNIEnv) = std::mem::transmute(env_fn(env, FN_EXCEPTION_CLEAR));
        clear(env);
        true
    } else {
        false
    }
}

/// Query `android.os.Build$VERSION.SDK_INT` via JNI, falling back to `29` (minimum
/// hybrid host API level) if the lookup fails.
pub(crate) unsafe fn query_sdk_int(env: JNIEnv) -> i32 {
    if env.is_null() {
        return 29;
    }
    let cls = find_class(env, b"android/os/Build$VERSION\0");
    if cls.is_null() || clear_if_exception(env) {
        if !cls.is_null() {
            delete_local_ref(env, cls);
        }
        return 29;
    }
    let get_sfid: extern "C" fn(JNIEnv, JClass, *const c_char, *const c_char) -> *mut c_void =
        std::mem::transmute(env_fn(env, FN_GET_STATIC_FIELD_ID));
    let fid = get_sfid(
        env,
        cls,
        b"SDK_INT\0".as_ptr().cast(),
        b"I\0".as_ptr().cast(),
    );
    if fid.is_null() || clear_if_exception(env) {
        delete_local_ref(env, cls);
        return 29;
    }
    let get_sint: extern "C" fn(JNIEnv, JClass, *mut c_void) -> JInt =
        std::mem::transmute(env_fn(env, FN_GET_STATIC_INT_FIELD));
    let sdk = get_sint(env, cls, fid);
    let failed = clear_if_exception(env);
    delete_local_ref(env, cls);
    if failed || sdk <= 0 {
        29
    } else {
        sdk
    }
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_invalidateTier2Env(
    _env: JNIEnv,
    _class: JClass,
    handle: JLong,
) -> JLong {
    if handle == 0 {
        return 0;
    }
    let session = &mut *(handle as *mut Session);
    session.invalidate_tier2_env() as JLong
}
