//! Multi-window `ExactApp`, `NavSnapshot`, `WindowIntent`, auth-fence, and foldable
//! hinge JNI exports (`LLP 1212.003` D3). Gated on `exact_core_product` so unrouted
//! products strip them via `--gc-sections`.

#![cfg(exact_core_product)]

use super::raw::{exception_pending, new_byte_array, read_byte_array, throw_refusal};
use super::{
    call_void_method_a, clear_exception, delete_global_ref, delete_local_ref, env_fn,
    get_method_id, get_object_class, new_global_ref, new_string_array, read_jstring,
    try_read_jstring, JBoolean, JByteArray, JClass, JFloat, JInt, JLong, JMethodId, JNIEnv,
    JObject, JObjectArray, JString, JavaVM, JniMeasure, ScopedEnv, FN_GET_JAVA_VM, JNI_OK,
};
use crate::Session;
use exact_engine_api::{SafeAreaInsets, Viewport};
use std::ptr;

struct JniWakeBox {
    vm: JavaVM,
    global_ref: JObject,
    method: JMethodId,
}

unsafe impl Send for JniWakeBox {}
unsafe impl Sync for JniWakeBox {}

impl JniWakeBox {
    unsafe fn new(env: JNIEnv, wake_obj: JObject) -> Option<Self> {
        if wake_obj.is_null() {
            return None;
        }
        let mut vm: JavaVM = ptr::null();
        let get_vm: extern "C" fn(JNIEnv, *mut JavaVM) -> JInt =
            std::mem::transmute(env_fn(env, FN_GET_JAVA_VM));
        if get_vm(env, &mut vm) != JNI_OK || vm.is_null() {
            return None;
        }
        let cls = get_object_class(env, wake_obj);
        if cls.is_null() || exception_pending(env) {
            if exception_pending(env) {
                clear_exception(env);
            }
            delete_local_ref(env, cls);
            return None;
        }
        let method = get_method_id(env, cls, b"onAuthFenceWake\0", b"()V\0");
        delete_local_ref(env, cls);
        if method.is_null() || exception_pending(env) {
            if exception_pending(env) {
                clear_exception(env);
            }
            return None;
        }
        let global_ref = new_global_ref(env, wake_obj);
        if global_ref.is_null() || exception_pending(env) {
            if exception_pending(env) {
                clear_exception(env);
            }
            return None;
        }
        Some(Self {
            vm,
            global_ref,
            method,
        })
    }

    fn wake(&self) {
        struct LiveWakeOps<'a> {
            env: JNIEnv,
            owner: &'a JniWakeBox,
        }
        impl crate::jni_measure::WakeOps for LiveWakeOps<'_> {
            fn invoke_wake(&mut self) {
                unsafe {
                    call_void_method_a(
                        self.env,
                        self.owner.global_ref,
                        self.owner.method,
                        ptr::null(),
                    );
                }
            }
            fn exception_pending(&mut self) -> bool {
                unsafe { exception_pending(self.env) }
            }
            fn clear_exception(&mut self) {
                unsafe { clear_exception(self.env) };
            }
        }
        unsafe {
            if let Some(guard) = ScopedEnv::attach(self.vm) {
                let mut ops = LiveWakeOps {
                    env: guard.raw(),
                    owner: self,
                };
                crate::jni_measure::guarded_wake(&mut ops);
            }
        }
    }
}

impl Drop for JniWakeBox {
    fn drop(&mut self) {
        unsafe {
            if let Some(guard) = ScopedEnv::attach(self.vm) {
                delete_global_ref(guard.raw(), self.global_ref);
            }
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_appCreate(
    env: JNIEnv,
    _class: JClass,
    plan_bytes: JByteArray,
) -> JLong {
    let Some(bytes) = read_byte_array(env, plan_bytes) else {
        return 0;
    };
    match crate::window::AndroidApp::from_bytes(&bytes) {
        Ok(app) => Box::into_raw(Box::new(app)) as JLong,
        Err(refusal) => {
            throw_refusal(env, &format!("the app refused the plan: {refusal}"));
            0
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_appDestroy(
    _env: JNIEnv,
    _class: JClass,
    app_handle: JLong,
) {
    if app_handle != 0 {
        drop(Box::from_raw(app_handle as *mut crate::window::AndroidApp));
    }
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_appFindWindowByTarget(
    env: JNIEnv,
    _class: JClass,
    app_handle: JLong,
    target: JString,
) -> JLong {
    if app_handle == 0 || target.is_null() {
        return 0;
    }
    let app = &*(app_handle as *const crate::window::AndroidApp);
    let key = read_jstring(env, target);
    app.find_window_by_target(&key).unwrap_or(0) as JLong
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_appAuthEpoch(
    _env: JNIEnv,
    _class: JClass,
    app_handle: JLong,
) -> JLong {
    if app_handle == 0 {
        return 0;
    }
    let app = &*(app_handle as *const crate::window::AndroidApp);
    app.auth_epoch() as JLong
}

#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn Java_exact_android_Native_createInApp(
    env: JNIEnv,
    _class: JClass,
    app_handle: JLong,
    session_id: JLong,
    is_primary: JBoolean,
    rooted: JBoolean,
    initial_url: JString,
    saved_nav: JByteArray,
    kept_bytes: JByteArray,
    width: JFloat,
    height: JFloat,
    font: JFloat,
    inset_top: JFloat,
    inset_right: JFloat,
    inset_bottom: JFloat,
    inset_left: JFloat,
    measurer: JObject,
    wake_obj: JObject,
) -> JLong {
    create_in_app_with_kept_and_ibc_inner(
        env,
        app_handle,
        session_id,
        is_primary,
        rooted,
        initial_url,
        saved_nav,
        kept_bytes,
        ptr::null_mut(),
        false,
        width,
        height,
        font,
        inset_top,
        inset_right,
        inset_bottom,
        inset_left,
        measurer,
        wake_obj,
    )
}

#[cfg(feature = "ibex-carrier")]
#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn Java_exact_android_IbexNative_createInAppWithIbc(
    env: JNIEnv,
    _class: JClass,
    app_handle: JLong,
    session_id: JLong,
    is_primary: JBoolean,
    rooted: JBoolean,
    initial_url: JString,
    saved_nav: JByteArray,
    kept_bytes: JByteArray,
    ibc_bytes: JByteArray,
    width: JFloat,
    height: JFloat,
    font: JFloat,
    inset_top: JFloat,
    inset_right: JFloat,
    inset_bottom: JFloat,
    inset_left: JFloat,
    measurer: JObject,
    wake_obj: JObject,
) -> JLong {
    if ibc_bytes.is_null() {
        throw_refusal(env, "empty app.ibc bytecode");
        return 0;
    }
    create_in_app_with_kept_and_ibc_inner(
        env,
        app_handle,
        session_id,
        is_primary,
        rooted,
        initial_url,
        saved_nav,
        kept_bytes,
        ibc_bytes,
        true,
        width,
        height,
        font,
        inset_top,
        inset_right,
        inset_bottom,
        inset_left,
        measurer,
        wake_obj,
    )
}

#[allow(clippy::too_many_arguments)]
unsafe fn create_in_app_with_kept_and_ibc_inner(
    env: JNIEnv,
    app_handle: JLong,
    session_id: JLong,
    is_primary: JBoolean,
    rooted: JBoolean,
    initial_url: JString,
    saved_nav: JByteArray,
    kept_bytes: JByteArray,
    ibc_bytes: JByteArray,
    require_ibc: bool,
    width: JFloat,
    height: JFloat,
    font: JFloat,
    inset_top: JFloat,
    inset_right: JFloat,
    inset_bottom: JFloat,
    inset_left: JFloat,
    measurer: JObject,
    wake_obj: JObject,
) -> JLong {
    if app_handle == 0 {
        return 0;
    }
    let app = &*(app_handle as *const crate::window::AndroidApp);
    let Some(url) = try_read_jstring(env, initial_url) else {
        return 0;
    };
    let Some(nav) = read_byte_array(env, saved_nav) else {
        return 0;
    };
    let Some(kept) = read_byte_array(env, kept_bytes) else {
        return 0;
    };
    let Some(ibc) = read_byte_array(env, ibc_bytes) else {
        return 0;
    };
    if require_ibc && ibc.is_empty() {
        throw_refusal(env, "empty app.ibc bytecode");
        return 0;
    }
    let kept = (!kept.is_empty()).then_some(kept);
    let ibc = (!ibc.is_empty()).then_some(ibc);
    let Some(measure) = JniMeasure::new(env, measurer) else {
        return 0;
    };
    let wake_box = JniWakeBox::new(env, wake_obj);
    let viewport = Viewport {
        width,
        height,
        font,
    };
    let insets = SafeAreaInsets {
        top: inset_top,
        right: inset_right,
        bottom: inset_bottom,
        left: inset_left,
    };
    let wake_fn = move || {
        if let Some(ref w) = wake_box {
            w.wake();
        }
    };
    #[cfg(all(feature = "tier2-text", exact_tier2_text))]
    let booted = {
        let vm = measure.vm;
        Session::new_in_app_tier2_jni(
            app,
            session_id as u64,
            is_primary != 0,
            rooted != 0,
            &url,
            (!nav.is_empty()).then_some(nav.as_slice()),
            kept.as_deref(),
            ibc,
            viewport,
            insets,
            measure,
            wake_fn,
            vm,
            env,
            measurer,
        )
    };
    #[cfg(not(all(feature = "tier2-text", exact_tier2_text)))]
    let booted = Session::new_in_app_with_kept_and_ibc(
        app,
        session_id as u64,
        is_primary != 0,
        rooted != 0,
        &url,
        (!nav.is_empty()).then_some(nav.as_slice()),
        kept.as_deref(),
        ibc,
        viewport,
        insets,
        measure,
        wake_fn,
    );
    match booted {
        Ok(session) => Box::into_raw(Box::new(session)) as JLong,
        Err(refusal) => {
            throw_refusal(env, &refusal.to_string());
            0
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_open(
    env: JNIEnv,
    _class: JClass,
    handle: JLong,
    url: JString,
    now_ms: JLong,
) -> JBoolean {
    if handle == 0 {
        return 0;
    }
    let session = &mut *(handle as *mut Session);
    let u = read_jstring(env, url);
    u8::from(session.open_url_at(&u, now_ms.max(0) as u64))
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_exportNav(
    env: JNIEnv,
    _class: JClass,
    handle: JLong,
) -> JByteArray {
    if handle == 0 {
        return ptr::null_mut();
    }
    let session = &*(handle as *const Session);
    let Some(bytes) = session.export_nav_snapshot() else {
        return ptr::null_mut();
    };
    new_byte_array(env, &bytes)
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_restoreNav(
    env: JNIEnv,
    _class: JClass,
    handle: JLong,
    bytes: JByteArray,
) -> JBoolean {
    if handle == 0 || bytes.is_null() {
        return 0;
    }
    let session = &mut *(handle as *mut Session);
    let Some(raw) = read_byte_array(env, bytes) else {
        return 0;
    };
    u8::from(session.restore_nav_snapshot(&raw))
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_syncAuthFence(
    _env: JNIEnv,
    _class: JClass,
    handle: JLong,
) -> JBoolean {
    if handle == 0 {
        return 0;
    }
    let session = &mut *(handle as *mut Session);
    u8::from(session.sync_auth_fence())
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_takeWindowIntents(
    env: JNIEnv,
    _class: JClass,
    handle: JLong,
) -> JObjectArray {
    if handle == 0 {
        return ptr::null_mut();
    }
    let session = &mut *(handle as *mut Session);
    let intents = session.take_window_intents();
    if intents.is_empty() {
        return ptr::null_mut();
    }
    let mut flat = Vec::with_capacity(intents.len() * 4);
    for intent in intents {
        match intent {
            exact_engine_api::WindowIntent::Open {
                url,
                target_id,
                reuse,
                ..
            } => {
                flat.push("open".into());
                flat.push(url);
                flat.push(target_id.unwrap_or_default());
                flat.push(if reuse { "1" } else { "0" }.into());
            }
            exact_engine_api::WindowIntent::Close { force, .. } => {
                flat.push("close".into());
                flat.push(String::new());
                flat.push(String::new());
                flat.push(if force { "1" } else { "0" }.into());
            }
        }
    }
    new_string_array(env, &flat)
}

#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn Java_exact_android_Native_setFoldGeometry(
    _env: JNIEnv,
    _class: JClass,
    handle: JLong,
    dual_screen: JBoolean,
    horizontal: JBoolean,
    hinge_x_dp: JInt,
    hinge_w_dp: JInt,
    hinge_y_dp: JInt,
    hinge_h_dp: JInt,
) {
    if handle == 0 {
        return;
    }
    let session = &mut *(handle as *mut Session);
    session.set_viewport_fold(
        dual_screen != 0,
        horizontal != 0,
        hinge_x_dp.max(0) as u32,
        hinge_w_dp.max(0) as u32,
        hinge_y_dp.max(0) as u32,
        hinge_h_dp.max(0) as u32,
    );
}
