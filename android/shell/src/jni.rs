//! Minimal JNI bridge registering the boundary table and forwarding into `Crossing` (LLP 1183.014 N3, N5).
#![cfg(target_os = "android")]
#![allow(unsafe_code)]

use crate::crossing::{
    Crossing, EndWaitResult, LaunchInfo, LifecycleKind, PressureLevel, WallClock, WindowId,
};
use crate::facts::{RawViewFacts, ViewInsets};
use crate::ndk::{
    self, AAssetManager_fromJava, AInputEvent_release, AKeyEvent_fromJava, AMotionEvent_fromJava,
    ANativeWindow_fromSurface, AssetStore, NativeWindow, ThermalWatcher,
};
use crate::table::{CLASS_NAME, NATIVE_METHODS, TABLE_DIGEST};
use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::{Arc, OnceLock};
use std::thread::JoinHandle;

pub type JInt = i32;
pub type JLong = i64;
pub type JFloat = f32;
pub type JBoolean = u8;
pub type JObject = *mut c_void;
pub type JClass = *mut c_void;
pub type JString = *mut c_void;
pub type JFieldId = *mut c_void;

pub const JNI_VERSION_1_6: JInt = 0x0001_0006;
pub const JNI_OK: JInt = 0;
pub const JNI_ERR: JInt = -1;

/// Raw JNIEnv pointer (`const struct JNINativeInterface* *`).
pub type JniEnv = *const *const *const c_void;
/// Raw JavaVM pointer (`const struct JNIInvokeInterface* *`).
pub type JavaVm = *const *const *const c_void;

// Verified against NDK 27.1 sysroot/usr/include/jni.h:
const IDX_FIND_CLASS: usize = 6;
const IDX_NEW_GLOBAL_REF: usize = 21;
const IDX_DELETE_GLOBAL_REF: usize = 22;
const IDX_GET_STATIC_FIELD_ID: usize = 144;
const IDX_GET_STATIC_INT_FIELD: usize = 150;
const IDX_NEW_STRING_UTF: usize = 167;
const IDX_GET_STRING_UTF_CHARS: usize = 169;
const IDX_RELEASE_STRING_UTF_CHARS: usize = 170;
const IDX_REGISTER_NATIVES: usize = 215;
const VM_IDX_GET_ENV: usize = 6;

#[repr(C)]
struct JniNativeMethod {
    name: *const c_char,
    signature: *const c_char,
    fn_ptr: *const c_void,
}

/// Entry-point function supplied by the linked host (`game/android` or a Vulkan test binary)
/// to run on the frame thread once per Activity instance (N5).
pub type FrameMainFn = fn(Arc<Crossing<NativeWindow>>, Option<Arc<AssetStore>>);

static FRAME_MAIN: OnceLock<FrameMainFn> = OnceLock::new();

struct ActivityShell {
    crossing: Arc<Crossing<NativeWindow>>,
    _thermal: Option<ThermalWatcher>,
    asset_global_ref: JObject,
    frame_thread: Option<JoinHandle<()>>,
}

unsafe fn jni_find_class(env: JniEnv, name: *const c_char) -> JClass {
    let f: unsafe extern "C" fn(JniEnv, *const c_char) -> JClass =
        unsafe { std::mem::transmute(*(*env).add(IDX_FIND_CLASS)) };
    unsafe { f(env, name) }
}

unsafe fn jni_new_global_ref(env: JniEnv, obj: JObject) -> JObject {
    let f: unsafe extern "C" fn(JniEnv, JObject) -> JObject =
        unsafe { std::mem::transmute(*(*env).add(IDX_NEW_GLOBAL_REF)) };
    unsafe { f(env, obj) }
}

unsafe fn jni_delete_global_ref(env: JniEnv, obj: JObject) {
    let f: unsafe extern "C" fn(JniEnv, JObject) =
        unsafe { std::mem::transmute(*(*env).add(IDX_DELETE_GLOBAL_REF)) };
    unsafe { f(env, obj) }
}

unsafe fn jni_get_static_field_id(
    env: JniEnv,
    cls: JClass,
    name: *const c_char,
    sig: *const c_char,
) -> JFieldId {
    let f: unsafe extern "C" fn(JniEnv, JClass, *const c_char, *const c_char) -> JFieldId =
        unsafe { std::mem::transmute(*(*env).add(IDX_GET_STATIC_FIELD_ID)) };
    unsafe { f(env, cls, name, sig) }
}

unsafe fn jni_get_static_int_field(env: JniEnv, cls: JClass, field: JFieldId) -> JInt {
    let f: unsafe extern "C" fn(JniEnv, JClass, JFieldId) -> JInt =
        unsafe { std::mem::transmute(*(*env).add(IDX_GET_STATIC_INT_FIELD)) };
    unsafe { f(env, cls, field) }
}

unsafe fn jni_new_string_utf(env: JniEnv, bytes: *const c_char) -> JString {
    let f: unsafe extern "C" fn(JniEnv, *const c_char) -> JString =
        unsafe { std::mem::transmute(*(*env).add(IDX_NEW_STRING_UTF)) };
    unsafe { f(env, bytes) }
}

unsafe fn jni_read_string(env: JniEnv, jstr: JString) -> Option<String> {
    if jstr.is_null() {
        return None;
    }
    let get: unsafe extern "C" fn(JniEnv, JString, *mut JBoolean) -> *const c_char =
        unsafe { std::mem::transmute(*(*env).add(IDX_GET_STRING_UTF_CHARS)) };
    let release: unsafe extern "C" fn(JniEnv, JString, *const c_char) =
        unsafe { std::mem::transmute(*(*env).add(IDX_RELEASE_STRING_UTF_CHARS)) };
    let chars = unsafe { get(env, jstr, std::ptr::null_mut()) };
    if chars.is_null() {
        return None;
    }
    let text = unsafe { CStr::from_ptr(chars) }
        .to_string_lossy()
        .into_owned();
    unsafe { release(env, jstr, chars) };
    Some(text)
}

unsafe fn jni_register_natives(
    env: JniEnv,
    cls: JClass,
    methods: *const JniNativeMethod,
    count: JInt,
) -> JInt {
    let f: unsafe extern "C" fn(JniEnv, JClass, *const JniNativeMethod, JInt) -> JInt =
        unsafe { std::mem::transmute(*(*env).add(IDX_REGISTER_NATIVES)) };
    unsafe { f(env, cls, methods, count) }
}

/// Register the host's frame-thread entry point and verify `GameActivity.TABLE_DIGEST`
/// at `JNI_OnLoad` (N3, N5).
///
/// # Safety
/// Must be called from `JNI_OnLoad` with the JVM's valid `JavaVM` pointer.
pub unsafe fn on_load(vm: *mut c_void, frame_main: FrameMainFn) -> JInt {
    let _ = FRAME_MAIN.set(frame_main);
    if vm.is_null() {
        return JNI_ERR;
    }
    let jvm = vm as JavaVm;
    let get_env: unsafe extern "C" fn(JavaVm, *mut *mut c_void, JInt) -> JInt =
        unsafe { std::mem::transmute(*(*jvm).add(VM_IDX_GET_ENV)) };
    let mut env_ptr: *mut c_void = std::ptr::null_mut();
    if unsafe { get_env(jvm, &mut env_ptr, JNI_VERSION_1_6) } != JNI_OK || env_ptr.is_null() {
        return JNI_ERR;
    }
    let env = env_ptr as JniEnv;

    let cls_name = CString::new(CLASS_NAME).unwrap();
    let cls = unsafe { jni_find_class(env, cls_name.as_ptr()) };
    if cls.is_null() {
        ndk::log_error("JNI_OnLoad: failed to find org/exact/game/GameActivity");
        return JNI_ERR;
    }

    let digest_field =
        unsafe { jni_get_static_field_id(env, cls, c"TABLE_DIGEST".as_ptr(), c"I".as_ptr()) };
    if digest_field.is_null() {
        ndk::log_error("JNI_OnLoad: missing GameActivity.TABLE_DIGEST");
        return JNI_ERR;
    }
    let java_digest = unsafe { jni_get_static_int_field(env, cls, digest_field) };
    if java_digest != TABLE_DIGEST {
        ndk::log_error(&format!(
            "JNI_OnLoad: TABLE_DIGEST mismatch (Java={java_digest}, Rust={TABLE_DIGEST})"
        ));
        return JNI_ERR;
    }

    let fn_ptrs: [*const c_void; 11] = [
        native_create as *const c_void,
        native_surface_created as *const c_void,
        native_surface_changed as *const c_void,
        native_surface_destroyed as *const c_void,
        native_insets_changed as *const c_void,
        native_lifecycle as *const c_void,
        native_window_focus as *const c_void,
        native_motion_event as *const c_void,
        native_key_event as *const c_void,
        native_trim_memory as *const c_void,
        native_startup_error as *const c_void,
    ];
    debug_assert_eq!(fn_ptrs.len(), NATIVE_METHODS.len());

    let c_names: Vec<CString> = NATIVE_METHODS
        .iter()
        .map(|m| CString::new(m.name).unwrap())
        .collect();
    let c_sigs: Vec<CString> = NATIVE_METHODS
        .iter()
        .map(|m| CString::new(m.signature).unwrap())
        .collect();
    let methods: Vec<JniNativeMethod> = (0..NATIVE_METHODS.len())
        .map(|i| JniNativeMethod {
            name: c_names[i].as_ptr(),
            signature: c_sigs[i].as_ptr(),
            fn_ptr: fn_ptrs[i],
        })
        .collect();

    let rc = unsafe { jni_register_natives(env, cls, methods.as_ptr(), methods.len() as JInt) };
    if rc != JNI_OK {
        ndk::log_error("JNI_OnLoad: RegisterNatives failed");
        return JNI_ERR;
    }
    JNI_VERSION_1_6
}

unsafe fn shell_ref<'a>(handle: JLong) -> Option<&'a ActivityShell> {
    if handle == 0 {
        None
    } else {
        Some(unsafe { &*(handle as *const ActivityShell) })
    }
}

extern "C" fn native_create(
    env: JniEnv,
    _cls: JClass,
    game_name: JString,
    asset_manager: JObject,
    files_dir: JString,
    initial_thermal_status: JInt,
    wall_time_ns: JLong,
    boot_time_ns: JLong,
) -> JLong {
    let game = unsafe { jni_read_string(env, game_name) };
    let files = unsafe { jni_read_string(env, files_dir) }.unwrap_or_default();
    let wall_ns = wall_time_ns.max(0) as u64;
    let boot_ns = if boot_time_ns > 0 {
        boot_time_ns as u64
    } else {
        ndk::boot_time_ns()
    };
    let launch = LaunchInfo {
        game_name: game,
        files_dir: files,
        wall_clock: WallClock::new(wall_ns, boot_ns),
    };
    let crossing = Crossing::new(
        launch,
        PressureLevel::from_ndk_thermal(initial_thermal_status),
    );
    let (ndk_thermal, thermal_watcher) = ThermalWatcher::start(Arc::clone(&crossing));
    crossing.set_thermal(ndk_thermal);

    let asset_global_ref = if asset_manager.is_null() {
        std::ptr::null_mut()
    } else {
        unsafe { jni_new_global_ref(env, asset_manager) }
    };
    let assets = if asset_global_ref.is_null() {
        None
    } else {
        let raw_mgr = unsafe { AAssetManager_fromJava(env as *mut c_void, asset_global_ref) };
        unsafe { AssetStore::from_raw(raw_mgr) }.map(Arc::new)
    };

    let crossing_thread = Arc::clone(&crossing);
    let frame_thread = std::thread::Builder::new()
        .name("exact-frame".into())
        .spawn(move || {
            ndk::set_display_thread_priority();
            if let Some(entry) = FRAME_MAIN.get() {
                entry(Arc::clone(&crossing_thread), assets);
            }
            crossing_thread.mark_frame_thread_exited();
        })
        .ok();

    let boxed = Box::new(ActivityShell {
        crossing,
        _thermal: thermal_watcher,
        asset_global_ref,
        frame_thread,
    });
    Box::into_raw(boxed) as JLong
}

extern "C" fn native_surface_created(
    env: JniEnv,
    _cls: JClass,
    handle: JLong,
    surface: JObject,
    width: JInt,
    height: JInt,
    density: JFloat,
    inset_l: JInt,
    inset_t: JInt,
    inset_r: JInt,
    inset_b: JInt,
    boot_time_ns: JLong,
) -> JLong {
    let Some(shell) = (unsafe { shell_ref(handle) }) else {
        return 0;
    };
    if surface.is_null() {
        return 0;
    }
    let raw_win = unsafe { ANativeWindow_fromSurface(env as *mut c_void, surface) };
    let Some(window) = (unsafe { NativeWindow::from_raw(raw_win) }) else {
        return 0;
    };
    let [fallback_w, fallback_h] = window.dimensions();
    let w = if width > 0 { width as u32 } else { fallback_w };
    let h = if height > 0 {
        height as u32
    } else {
        fallback_h
    };
    let facts = RawViewFacts {
        width_px: w,
        height_px: h,
        density,
        safe_insets_px: ViewInsets {
            left: inset_l.max(0) as u32,
            top: inset_t.max(0) as u32,
            right: inset_r.max(0) as u32,
            bottom: inset_b.max(0) as u32,
        },
    };
    let boot = if boot_time_ns > 0 {
        boot_time_ns as u64
    } else {
        ndk::boot_time_ns()
    };
    shell.crossing.surface_created(window, facts, boot).0 as JLong
}

extern "C" fn native_surface_changed(
    _env: JniEnv,
    _cls: JClass,
    handle: JLong,
    window_id: JLong,
    width: JInt,
    height: JInt,
    density: JFloat,
    inset_l: JInt,
    inset_t: JInt,
    inset_r: JInt,
    inset_b: JInt,
) {
    let Some(shell) = (unsafe { shell_ref(handle) }) else {
        return;
    };
    let facts = RawViewFacts {
        width_px: width.max(0) as u32,
        height_px: height.max(0) as u32,
        density,
        safe_insets_px: ViewInsets {
            left: inset_l.max(0) as u32,
            top: inset_t.max(0) as u32,
            right: inset_r.max(0) as u32,
            bottom: inset_b.max(0) as u32,
        },
    };
    shell
        .crossing
        .surface_changed(WindowId(window_id.max(0) as u64), facts);
}

extern "C" fn native_surface_destroyed(
    _env: JniEnv,
    _cls: JClass,
    handle: JLong,
    window_id: JLong,
) {
    let Some(shell) = (unsafe { shell_ref(handle) }) else {
        return;
    };
    let id = WindowId(window_id.max(0) as u64);
    if shell.crossing.surface_destroyed(id) == EndWaitResult::TimedOut {
        ndk::log_warn(&format!(
            "surfaceDestroyed window {} exceeded 1s wait bound (timeouts={})",
            id.0,
            shell.crossing.window_end_timeouts()
        ));
    }
}

extern "C" fn native_insets_changed(
    _env: JniEnv,
    _cls: JClass,
    handle: JLong,
    density: JFloat,
    inset_l: JInt,
    inset_t: JInt,
    inset_r: JInt,
    inset_b: JInt,
) {
    let Some(shell) = (unsafe { shell_ref(handle) }) else {
        return;
    };
    shell.crossing.insets_changed(
        density,
        ViewInsets {
            left: inset_l.max(0) as u32,
            top: inset_t.max(0) as u32,
            right: inset_r.max(0) as u32,
            bottom: inset_b.max(0) as u32,
        },
    );
}

extern "C" fn native_lifecycle(
    env: JniEnv,
    _cls: JClass,
    handle: JLong,
    kind_ord: JInt,
    boot_time_ns: JLong,
) {
    if handle == 0 {
        return;
    }
    let Some(kind) = LifecycleKind::from_ordinal(kind_ord) else {
        return;
    };
    let boot = if boot_time_ns > 0 {
        boot_time_ns as u64
    } else {
        ndk::boot_time_ns()
    };
    if kind == LifecycleKind::Destroy {
        let mut shell = unsafe { Box::from_raw(handle as *mut ActivityShell) };
        shell.crossing.push_lifecycle(LifecycleKind::Destroy, boot);
        if let Some(join) = shell.frame_thread.take() {
            let _ = join.join();
        }
        if !shell.asset_global_ref.is_null() {
            unsafe { jni_delete_global_ref(env, shell.asset_global_ref) };
            shell.asset_global_ref = std::ptr::null_mut();
        }
        drop(shell);
        return;
    }
    let shell = unsafe { &*(handle as *const ActivityShell) };
    shell.crossing.push_lifecycle(kind, boot);
}

extern "C" fn native_window_focus(
    _env: JniEnv,
    _cls: JClass,
    handle: JLong,
    focused: JBoolean,
    boot_time_ns: JLong,
) {
    let Some(shell) = (unsafe { shell_ref(handle) }) else {
        return;
    };
    let boot = if boot_time_ns > 0 {
        boot_time_ns as u64
    } else {
        ndk::boot_time_ns()
    };
    shell.crossing.set_window_focus(focused != 0, boot);
}

extern "C" fn native_motion_event(env: JniEnv, _cls: JClass, handle: JLong, motion_event: JObject) {
    let Some(shell) = (unsafe { shell_ref(handle) }) else {
        return;
    };
    if motion_event.is_null() {
        return;
    }
    let event = unsafe { AMotionEvent_fromJava(env as *mut c_void, motion_event) };
    if event.is_null() {
        return;
    }
    let mut historical = Vec::new();
    let mut current = Vec::new();
    unsafe {
        ndk::decode_motion_event(event, &mut historical, &mut current);
        AInputEvent_release(event);
    }
    if !historical.is_empty() || !current.is_empty() {
        shell.crossing.push_motion_batch(&historical, &current);
    }
}

extern "C" fn native_key_event(env: JniEnv, _cls: JClass, handle: JLong, key_event: JObject) {
    let Some(shell) = (unsafe { shell_ref(handle) }) else {
        return;
    };
    if key_event.is_null() {
        return;
    }
    let event = unsafe { AKeyEvent_fromJava(env as *mut c_void, key_event) };
    if event.is_null() {
        return;
    }
    let decoded = unsafe {
        let d = ndk::decode_key_event(event);
        AInputEvent_release(event);
        d
    };
    if let Some((key_code, scan_code, action, repeat, time_ns)) = decoded {
        shell
            .crossing
            .push_key(key_code, scan_code, action, repeat, time_ns);
    }
}

extern "C" fn native_trim_memory(_env: JniEnv, _cls: JClass, handle: JLong, level: JInt) {
    let Some(shell) = (unsafe { shell_ref(handle) }) else {
        return;
    };
    shell.crossing.set_trim_memory(level);
}

extern "C" fn native_startup_error(env: JniEnv, _cls: JClass, handle: JLong) -> JString {
    let Some(shell) = (unsafe { shell_ref(handle) }) else {
        return std::ptr::null_mut();
    };
    let Some(err) = shell.crossing.startup_error() else {
        return std::ptr::null_mut();
    };
    let Ok(c_err) = CString::new(err) else {
        return std::ptr::null_mut();
    };
    unsafe { jni_new_string_utf(env, c_err.as_ptr()) }
}
