//! Minimal zero-dependency JNI boundary for the Android hybrid host.
//!
//! All session state lives inside the `Session` pointed to by the `jlong` handle (P12).

use crate::gestures::HybridGestureSession;
use crate::{AndroidMeasure, Session};
use exact_engine_api::{Metrics, SafeAreaInsets, Viewport};
use std::ffi::{c_char, c_void, CStr, CString};
use std::ptr;

mod raw;
use raw::{find_class, new_byte_array, read_byte_array, throw_refusal};
#[cfg(all(feature = "tier2-text", exact_tier2_text))]
pub(crate) mod tier2;

type JBoolean = u8;
type JByte = i8;
type JInt = i32;
type JLong = i64;
type JFloat = f32;
type JDouble = f64;
type JSize = i32;
type JObject = *mut c_void;
type JClass = JObject;
type JString = JObject;
type JArray = JObject;
type JByteArray = JArray;
type JIntArray = JArray;
type JLongArray = JArray;
type JFloatArray = JArray;
type JDoubleArray = JArray;
type JObjectArray = JArray;
type JMethodId = *mut c_void;

const JNI_OK: JInt = 0;
const JNI_VERSION_1_6: JInt = 0x0001_0006;

#[repr(C)]
union JValue {
    z: JBoolean,
    i: JInt,
    f: JFloat,
    l: JObject,
}

type JNIEnv = *const *const *const c_void;
type JavaVM = *const *const *const c_void;

// Standard JNI function table indices from Android NDK jni.h.
const FN_NEW_GLOBAL_REF: usize = 21;
const FN_DELETE_GLOBAL_REF: usize = 22;
const FN_DELETE_LOCAL_REF: usize = 23;
const FN_GET_OBJECT_CLASS: usize = 31;
const FN_GET_METHOD_ID: usize = 33;
const FN_CALL_VOID_METHOD_A: usize = 63;
const FN_NEW_STRING_UTF: usize = 167;
const FN_GET_STRING_UTF_CHARS: usize = 169;
const FN_RELEASE_STRING_UTF_CHARS: usize = 170;
const FN_GET_ARRAY_LENGTH: usize = 171;
const FN_NEW_OBJECT_ARRAY: usize = 172;
const FN_SET_OBJECT_ARRAY_ELEMENT: usize = 174;
const FN_NEW_INT_ARRAY: usize = 179;
const FN_NEW_FLOAT_ARRAY: usize = 181;
const FN_NEW_DOUBLE_ARRAY: usize = 182;
const FN_GET_LONG_ARRAY_REGION: usize = 204;
const FN_GET_FLOAT_ARRAY_REGION: usize = 205;
const FN_SET_INT_ARRAY_REGION: usize = 211;
const FN_SET_LONG_ARRAY_REGION: usize = 212;
const FN_SET_FLOAT_ARRAY_REGION: usize = 213;
const FN_SET_DOUBLE_ARRAY_REGION: usize = 214;
const FN_GET_JAVA_VM: usize = 219;

// JNIInvokeInterface function table indices.
const VM_ATTACH_CURRENT_THREAD: usize = 4;
const VM_GET_ENV: usize = 6;

#[inline]
unsafe fn env_fn(env: JNIEnv, index: usize) -> *const c_void {
    *(*env).add(index)
}

#[inline]
unsafe fn vm_fn(vm: JavaVM, index: usize) -> *const c_void {
    *(*vm).add(index)
}

unsafe fn new_global_ref(env: JNIEnv, obj: JObject) -> JObject {
    let f: extern "C" fn(JNIEnv, JObject) -> JObject =
        std::mem::transmute(env_fn(env, FN_NEW_GLOBAL_REF));
    f(env, obj)
}

unsafe fn delete_global_ref(env: JNIEnv, obj: JObject) {
    let f: extern "C" fn(JNIEnv, JObject) = std::mem::transmute(env_fn(env, FN_DELETE_GLOBAL_REF));
    f(env, obj);
}

unsafe fn delete_local_ref(env: JNIEnv, obj: JObject) {
    if !obj.is_null() {
        let f: extern "C" fn(JNIEnv, JObject) =
            std::mem::transmute(env_fn(env, FN_DELETE_LOCAL_REF));
        f(env, obj);
    }
}

unsafe fn get_object_class(env: JNIEnv, obj: JObject) -> JClass {
    let f: extern "C" fn(JNIEnv, JObject) -> JClass =
        std::mem::transmute(env_fn(env, FN_GET_OBJECT_CLASS));
    f(env, obj)
}

unsafe fn get_method_id(env: JNIEnv, cls: JClass, name: &[u8], sig: &[u8]) -> JMethodId {
    let f: extern "C" fn(JNIEnv, JClass, *const c_char, *const c_char) -> JMethodId =
        std::mem::transmute(env_fn(env, FN_GET_METHOD_ID));
    f(env, cls, name.as_ptr().cast(), sig.as_ptr().cast())
}

unsafe fn call_void_method_a(env: JNIEnv, obj: JObject, mid: JMethodId, args: *const JValue) {
    let f: extern "C" fn(JNIEnv, JObject, JMethodId, *const JValue) =
        std::mem::transmute(env_fn(env, FN_CALL_VOID_METHOD_A));
    f(env, obj, mid, args);
}

unsafe fn new_string_utf(env: JNIEnv, s: &str) -> JString {
    let c = CString::new(s).unwrap_or_else(|_| CString::new("").unwrap());
    let f: extern "C" fn(JNIEnv, *const c_char) -> JString =
        std::mem::transmute(env_fn(env, FN_NEW_STRING_UTF));
    f(env, c.as_ptr())
}

unsafe fn try_read_jstring(env: JNIEnv, s: JString) -> Option<String> {
    if s.is_null() {
        return Some(String::new());
    }
    let get: extern "C" fn(JNIEnv, JString, *mut JBoolean) -> *const c_char =
        std::mem::transmute(env_fn(env, FN_GET_STRING_UTF_CHARS));
    let rel: extern "C" fn(JNIEnv, JString, *const c_char) =
        std::mem::transmute(env_fn(env, FN_RELEASE_STRING_UTF_CHARS));
    let ptr = get(env, s, ptr::null_mut());
    if ptr.is_null() {
        return None;
    }
    let out = CStr::from_ptr(ptr).to_string_lossy().into_owned();
    rel(env, s, ptr);
    Some(out)
}

unsafe fn read_jstring(env: JNIEnv, s: JString) -> String {
    try_read_jstring(env, s).unwrap_or_default()
}

unsafe fn new_string_array(env: JNIEnv, items: &[String]) -> JObjectArray {
    let cls = find_class(env, b"java/lang/String\0");
    let mk: extern "C" fn(JNIEnv, JSize, JClass, JObject) -> JObjectArray =
        std::mem::transmute(env_fn(env, FN_NEW_OBJECT_ARRAY));
    let set: extern "C" fn(JNIEnv, JObjectArray, JSize, JObject) =
        std::mem::transmute(env_fn(env, FN_SET_OBJECT_ARRAY_ELEMENT));
    let arr = mk(env, items.len() as JSize, cls, ptr::null_mut());
    delete_local_ref(env, cls);
    if arr.is_null() {
        return ptr::null_mut();
    }
    for (idx, s) in items.iter().enumerate() {
        let js = new_string_utf(env, s);
        set(env, arr, idx as JSize, js);
        delete_local_ref(env, js);
    }
    arr
}

unsafe fn current_env(vm: JavaVM) -> Option<JNIEnv> {
    let mut env: *mut c_void = ptr::null_mut();
    let get: extern "C" fn(JavaVM, *mut *mut c_void, JInt) -> JInt =
        std::mem::transmute(vm_fn(vm, VM_GET_ENV));
    if get(vm, &mut env, JNI_VERSION_1_6) == JNI_OK && !env.is_null() {
        return Some(env.cast());
    }
    let attach: extern "C" fn(JavaVM, *mut *mut c_void, *mut c_void) -> JInt =
        std::mem::transmute(vm_fn(vm, VM_ATTACH_CURRENT_THREAD));
    if attach(vm, &mut env, ptr::null_mut()) == JNI_OK && !env.is_null() {
        return Some(env.cast());
    }
    None
}

struct JniMeasure {
    vm: JavaVM,
    measurer: JObject,
    method: JMethodId,
    out_arr: JFloatArray,
}

impl JniMeasure {
    /// Hold `measurer`'s `measure(String, float, int, float, boolean, float, float[])` and a
    /// reused result array as global references; `None` when the VM, the object or the
    /// method is missing.
    unsafe fn new(env: JNIEnv, measurer: JObject) -> Option<Self> {
        let mut vm: JavaVM = ptr::null();
        let get_vm: extern "C" fn(JNIEnv, *mut JavaVM) -> JInt =
            std::mem::transmute(env_fn(env, FN_GET_JAVA_VM));
        if get_vm(env, &mut vm) != JNI_OK || vm.is_null() || measurer.is_null() {
            return None;
        }
        let cls = get_object_class(env, measurer);
        let method = get_method_id(env, cls, b"measure\0", b"(Ljava/lang/String;FIFZF[F)V\0");
        delete_local_ref(env, cls);
        if method.is_null() {
            return None;
        }
        let mk_float: extern "C" fn(JNIEnv, JSize) -> JFloatArray =
            std::mem::transmute(env_fn(env, FN_NEW_FLOAT_ARRAY));
        let local_arr = mk_float(env, 3);
        if local_arr.is_null() {
            return None;
        }
        let global_measurer = new_global_ref(env, measurer);
        let global_arr = new_global_ref(env, local_arr);
        delete_local_ref(env, local_arr);
        Some(Self {
            vm,
            measurer: global_measurer,
            method,
            out_arr: global_arr,
        })
    }
}

impl AndroidMeasure for JniMeasure {
    fn measure(
        &self,
        text: &str,
        font_size: f32,
        font_weight: u16,
        line_height: f32,
        tabular_nums: bool,
        max_width: f32,
    ) -> Metrics {
        unsafe {
            let Some(env) = current_env(self.vm) else {
                return Metrics {
                    width: 0.0,
                    height: font_size * 1.25,
                    baseline: font_size,
                };
            };
            let jtext = new_string_utf(env, text);
            let args = [
                JValue { l: jtext },
                JValue { f: font_size },
                JValue {
                    i: i32::from(font_weight),
                },
                JValue { f: line_height },
                JValue {
                    z: u8::from(tabular_nums),
                },
                JValue { f: max_width },
                JValue { l: self.out_arr },
            ];
            call_void_method_a(env, self.measurer, self.method, args.as_ptr());
            delete_local_ref(env, jtext);
            let mut out = [0.0f32; 3];
            let read: extern "C" fn(JNIEnv, JFloatArray, JSize, JSize, *mut JFloat) =
                std::mem::transmute(env_fn(env, FN_GET_FLOAT_ARRAY_REGION));
            read(env, self.out_arr, 0, 3, out.as_mut_ptr());
            Metrics {
                width: out[0],
                height: out[1],
                baseline: out[2],
            }
        }
    }
}

impl Drop for JniMeasure {
    fn drop(&mut self) {
        unsafe {
            if let Some(env) = current_env(self.vm) {
                delete_global_ref(env, self.measurer);
                delete_global_ref(env, self.out_arr);
            }
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_launchUrls(
    env: JNIEnv,
    _class: JClass,
    plan_bytes: JByteArray,
    url: JString,
) -> JObjectArray {
    let Some(bytes) = read_byte_array(env, plan_bytes) else {
        return ptr::null_mut();
    };
    let url = read_jstring(env, url);
    let urls = crate::launch_urls(&bytes, &url);
    new_string_array(env, &urls)
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_create(
    env: JNIEnv,
    _class: JClass,
    plan_bytes: JByteArray,
    width: JFloat,
    height: JFloat,
    font: JFloat,
    inset_top: JFloat,
    inset_right: JFloat,
    inset_bottom: JFloat,
    inset_left: JFloat,
    measurer: JObject,
) -> JLong {
    let Some(plan) = read_byte_array(env, plan_bytes) else {
        return 0;
    };
    let Some(measure) = JniMeasure::new(env, measurer) else {
        return 0;
    };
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
    #[cfg(all(feature = "tier2-text", exact_tier2_text))]
    let booted = {
        let vm = measure.vm;
        Session::boot_tier2_jni(&plan, 1, viewport, insets, measure, vm, env)
    };
    #[cfg(not(all(feature = "tier2-text", exact_tier2_text)))]
    let booted = Session::boot(&plan, 1, viewport, insets, measure);
    match booted {
        Ok(session) => Box::into_raw(Box::new(session)) as JLong,
        Err(refusal) => {
            throw_refusal(env, &format!("the session refused the plan: {refusal}"));
            0
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_viewportCover(
    _env: JNIEnv,
    _class: JClass,
    handle: JLong,
) -> JBoolean {
    if handle == 0 {
        return 1;
    }
    let session = &*(handle as *const Session);
    u8::from(session.viewport_cover())
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_takeDelta(
    env: JNIEnv,
    _class: JClass,
    handle: JLong,
) -> JByteArray {
    if handle == 0 {
        return ptr::null_mut();
    }
    let session = &mut *(handle as *mut Session);
    match session.take_delta() {
        Some(bytes) => new_byte_array(env, bytes),
        None => ptr::null_mut(),
    }
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_takeHttpRequests(
    env: JNIEnv,
    _class: JClass,
    handle: JLong,
) -> JByteArray {
    if handle == 0 {
        return ptr::null_mut();
    }
    let session = &mut *(handle as *mut Session);
    let reqs = session.take_http_requests();
    if reqs.is_empty() {
        return ptr::null_mut();
    }
    match crate::encode_http_requests(&reqs) {
        Ok(frame) => new_byte_array(env, &frame),
        Err(refusal) => {
            throw_refusal(env, &refusal);
            ptr::null_mut()
        }
    }
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_completeHttp(
    env: JNIEnv,
    _class: JClass,
    handle: JLong,
    id: JLong,
    status: JInt,
    body: JByteArray,
    now_ms: JLong,
) -> JBoolean {
    if handle == 0 {
        return 0;
    }
    let session = &mut *(handle as *mut Session);
    let Some(bytes) = read_byte_array(env, body) else {
        return 0;
    };
    u8::from(session.complete_http(
        id as u64,
        status as u16,
        vec![("content-type".into(), "application/json".into())],
        bytes,
        now_ms.max(0) as u64,
    ))
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_failHttp(
    _env: JNIEnv,
    _class: JClass,
    handle: JLong,
    id: JLong,
    now_ms: JLong,
) -> JBoolean {
    if handle == 0 {
        return 0;
    }
    let session = &mut *(handle as *mut Session);
    u8::from(session.fail_http(id as u64, now_ms.max(0) as u64))
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_press(
    _env: JNIEnv,
    _class: JClass,
    handle: JLong,
    revision: JLong,
    node: JInt,
    generation: JInt,
    now_ms: JLong,
) -> JBoolean {
    if handle == 0 {
        return 0;
    }
    let session = &mut *(handle as *mut Session);
    u8::from(session.press(
        revision as u64,
        node as u32,
        generation as u32,
        now_ms.max(0) as u64,
    ))
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_text(
    env: JNIEnv,
    _class: JClass,
    handle: JLong,
    revision: JLong,
    node: JInt,
    generation: JInt,
    value: JString,
    now_ms: JLong,
) -> JBoolean {
    if handle == 0 {
        return 0;
    }
    let session = &mut *(handle as *mut Session);
    let text = read_jstring(env, value);
    u8::from(session.text(
        revision as u64,
        node as u32,
        generation as u32,
        text,
        now_ms.max(0) as u64,
    ))
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_nativeEvent(
    env: JNIEnv,
    _class: JClass,
    handle: JLong,
    revision: JLong,
    node: JInt,
    generation: JInt,
    wire_kind: JInt,
    value: JString,
    now_ms: JLong,
) -> JBoolean {
    if handle == 0 || wire_kind < 0 {
        return 0;
    }
    let session = &mut *(handle as *mut Session);
    let payload = read_jstring(env, value);
    u8::from(session.native_event(
        revision as u64,
        node as u32,
        generation as u32,
        wire_kind as u32,
        payload,
        now_ms.max(0) as u64,
    ))
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_scroll(
    _env: JNIEnv,
    _class: JClass,
    handle: JLong,
    node: JInt,
    offset_y: JFloat,
    now_ms: JLong,
) -> JBoolean {
    if handle == 0 {
        return 0;
    }
    let session = &mut *(handle as *mut Session);
    u8::from(session.scroll(node as u32, f64::from(offset_y), now_ms.max(0) as u64))
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_quietInterval(
    env: JNIEnv,
    _class: JClass,
    handle: JLong,
    node: JInt,
    out_arr: JFloatArray,
) -> JBoolean {
    if handle == 0 || out_arr.is_null() {
        return 0;
    }
    let session = &*(handle as *const Session);
    let Some((lo, hi)) = session.quiet_interval(node as u32) else {
        return 0;
    };
    let pair = [lo, hi];
    let set: extern "C" fn(JNIEnv, JFloatArray, JSize, JSize, *const JFloat) =
        std::mem::transmute(env_fn(env, FN_SET_FLOAT_ARRAY_REGION));
    set(env, out_arr, 0, 2, pair.as_ptr());
    1
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_back(
    _env: JNIEnv,
    _class: JClass,
    handle: JLong,
    now_ms: JLong,
) -> JBoolean {
    if handle == 0 {
        return 0;
    }
    let session = &mut *(handle as *mut Session);
    u8::from(session.back(now_ms.max(0) as u64))
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_resize(
    _env: JNIEnv,
    _class: JClass,
    handle: JLong,
    width: JFloat,
    height: JFloat,
    font: JFloat,
    inset_top: JFloat,
    inset_right: JFloat,
    inset_bottom: JFloat,
    inset_left: JFloat,
    now_ms: JLong,
) -> JBoolean {
    if handle == 0 {
        return 0;
    }
    let session = &mut *(handle as *mut Session);
    u8::from(session.resize(
        Viewport {
            width,
            height,
            font,
        },
        SafeAreaInsets {
            top: inset_top,
            right: inset_right,
            bottom: inset_bottom,
            left: inset_left,
        },
        now_ms.max(0) as u64,
    ))
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_setDark(
    _env: JNIEnv,
    _class: JClass,
    handle: JLong,
    dark: JBoolean,
) -> JBoolean {
    if handle == 0 {
        return 0;
    }
    let session = &mut *(handle as *mut Session);
    u8::from(session.set_dark(dark != 0))
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_lastError(
    env: JNIEnv,
    _class: JClass,
    handle: JLong,
) -> JString {
    if handle == 0 {
        return new_string_utf(env, "");
    }
    let session = &*(handle as *const Session);
    new_string_utf(env, session.last_error())
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_setSurfaceRecord(
    env: JNIEnv,
    _class: JClass,
    handle: JLong,
    name: JString,
    json: JString,
) -> JBoolean {
    if handle == 0 || name.is_null() || json.is_null() {
        return 0;
    }
    let session = &mut *(handle as *mut Session);
    let target = read_jstring(env, name);
    let payload = read_jstring(env, json);
    u8::from(session.set_surface_record(&target, &payload))
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_takeSurfaceMessage(
    env: JNIEnv,
    _class: JClass,
    handle: JLong,
) -> JObjectArray {
    if handle == 0 {
        return ptr::null_mut();
    }
    let session = &mut *(handle as *mut Session);
    let Some((target, text)) = session.take_surface_message() else {
        return ptr::null_mut();
    };
    new_string_array(env, &[target, text])
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_destroy(
    _env: JNIEnv,
    _class: JClass,
    handle: JLong,
) {
    if handle != 0 {
        drop(Box::from_raw(handle as *mut Session));
    }
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_gestureCreate(
    _env: JNIEnv,
    _class: JClass,
    scaled_touch_slop_dp: JDouble,
) -> JLong {
    Box::into_raw(Box::new(HybridGestureSession::new(scaled_touch_slop_dp))) as JLong
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_gestureDestroy(
    _env: JNIEnv,
    _class: JClass,
    handle: JLong,
) {
    if handle != 0 {
        drop(Box::from_raw(handle as *mut HybridGestureSession));
    }
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_gestureRegisterDsl(
    env: JNIEnv,
    _class: JClass,
    handle: JLong,
    node_id: JLong,
    dsl: JString,
) -> JInt {
    if handle == 0 {
        return 0;
    }
    let session = &mut *(handle as *mut HybridGestureSession);
    let spec = read_jstring(env, dsl);
    session.register_dsl(node_id as u64, &spec) as JInt
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_gestureScrollArbitration(
    _env: JNIEnv,
    _class: JClass,
    handle: JLong,
    gesture_id: JInt,
    scroller_axes: JInt,
) -> JInt {
    if handle == 0 {
        return 0;
    }
    let session = &*(handle as *const HybridGestureSession);
    session.scroll_arbitration(gesture_id as u32, scroller_axes as u32) as JInt
}

#[no_mangle]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn Java_exact_android_Native_gestureStepPointer(
    env: JNIEnv,
    _class: JClass,
    handle: JLong,
    pointer_id: JInt,
    phase: JInt,
    x: JDouble,
    y: JDouble,
    time_s: JDouble,
    leading_edge: JDouble,
    trailing_edge: JDouble,
    hit_nodes: JLongArray,
) -> JInt {
    if handle == 0 {
        return 0;
    }
    let session = &mut *(handle as *mut HybridGestureSession);
    let mut hit_u64 = Vec::new();
    if !hit_nodes.is_null() {
        let len_fn: extern "C" fn(JNIEnv, JArray) -> JSize =
            std::mem::transmute(env_fn(env, FN_GET_ARRAY_LENGTH));
        let len = len_fn(env, hit_nodes);
        if len > 0 {
            let mut raw = vec![0i64; len as usize];
            let get: extern "C" fn(JNIEnv, JLongArray, JSize, JSize, *mut JLong) =
                std::mem::transmute(env_fn(env, FN_GET_LONG_ARRAY_REGION));
            get(env, hit_nodes, 0, len, raw.as_mut_ptr());
            hit_u64 = raw.into_iter().map(|n| n as u64).collect();
        }
    }
    session.step_pointer(
        pointer_id as u32,
        phase as u32,
        x,
        y,
        time_s,
        leading_edge,
        trailing_edge,
        &hit_u64,
    ) as JInt
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_gestureAdvance(
    _env: JNIEnv,
    _class: JClass,
    handle: JLong,
    now_s: JDouble,
) -> JInt {
    if handle == 0 {
        return 0;
    }
    let session = &mut *(handle as *mut HybridGestureSession);
    session.advance(now_s) as JInt
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_gestureNextDeadline(
    _env: JNIEnv,
    _class: JClass,
    handle: JLong,
) -> JDouble {
    if handle == 0 {
        return -1.0;
    }
    let session = &*(handle as *const HybridGestureSession);
    session.next_deadline()
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_gestureDetachNode(
    _env: JNIEnv,
    _class: JClass,
    handle: JLong,
    node_id: JLong,
) {
    if handle != 0 {
        let session = &mut *(handle as *mut HybridGestureSession);
        session.detach_node(node_id as u64);
    }
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_gestureSampleTransform(
    env: JNIEnv,
    _class: JClass,
    handle: JLong,
    node_id: JLong,
    now_s: JDouble,
    out6: JDoubleArray,
) -> JBoolean {
    if handle == 0 || out6.is_null() {
        return 0;
    }
    let session = &mut *(handle as *mut HybridGestureSession);
    let (vals, active) = session.sample_transform(node_id as u64, now_s);
    let set: extern "C" fn(JNIEnv, JDoubleArray, JSize, JSize, *const JDouble) =
        std::mem::transmute(env_fn(env, FN_SET_DOUBLE_ARRAY_REGION));
    set(env, out6, 0, 6, vals.as_ptr());
    u8::from(active)
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_gestureHandoffBounds(
    env: JNIEnv,
    _class: JClass,
    handle: JLong,
    node_id: JLong,
    out2: JDoubleArray,
) -> JBoolean {
    if handle == 0 || out2.is_null() {
        return 0;
    }
    let session = &*(handle as *const HybridGestureSession);
    let Some((lo, hi)) = session.handoff_bounds(node_id as u64) else {
        return 0;
    };
    let pair = [lo, hi];
    let set: extern "C" fn(JNIEnv, JDoubleArray, JSize, JSize, *const JDouble) =
        std::mem::transmute(env_fn(env, FN_SET_DOUBLE_ARRAY_REGION));
    set(env, out2, 0, 2, pair.as_ptr());
    1
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_gestureTakeHaptics(
    env: JNIEnv,
    _class: JClass,
    handle: JLong,
) -> JIntArray {
    if handle == 0 {
        return ptr::null_mut();
    }
    let session = &mut *(handle as *mut HybridGestureSession);
    let codes = session.take_haptics();
    if codes.is_empty() {
        return ptr::null_mut();
    }
    let mk: extern "C" fn(JNIEnv, JSize) -> JIntArray =
        std::mem::transmute(env_fn(env, FN_NEW_INT_ARRAY));
    let arr = mk(env, codes.len() as JSize);
    if !arr.is_null() {
        let set: extern "C" fn(JNIEnv, JIntArray, JSize, JSize, *const JInt) =
            std::mem::transmute(env_fn(env, FN_SET_INT_ARRAY_REGION));
        set(env, arr, 0, codes.len() as JSize, codes.as_ptr());
    }
    arr
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_gestureTakeCommits(
    env: JNIEnv,
    _class: JClass,
    handle: JLong,
) -> JObjectArray {
    if handle == 0 {
        return ptr::null_mut();
    }
    let session = &mut *(handle as *mut HybridGestureSession);
    let commits = session.take_commits();
    if commits.is_empty() {
        return ptr::null_mut();
    }
    let mut flat = Vec::with_capacity(commits.len() * 3);
    for c in commits {
        flat.push(c.node.to_string());
        flat.push(c.wire_id().to_string());
        flat.push(c.format_payload());
    }
    new_string_array(env, &flat)
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_gestureObserveStyle(
    _env: JNIEnv,
    _class: JClass,
    handle: JLong,
    node_id: JLong,
    prop_code: JInt,
    x: JDouble,
    y: JDouble,
    now_s: JDouble,
) -> JBoolean {
    if handle == 0 || prop_code < 0 {
        return 0;
    }
    let session = &mut *(handle as *mut HybridGestureSession);
    u8::from(session.observe_style(node_id as u64, prop_code as u32, x, y, now_s))
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_gestureSyncReorder(
    env: JNIEnv,
    _class: JClass,
    handle: JLong,
    data: JByteArray,
    now_s: JDouble,
) -> JBoolean {
    if handle == 0 || data.is_null() {
        return 0;
    }
    let Some(bytes) = read_byte_array(env, data) else {
        return 0;
    };
    let session = &mut *(handle as *mut HybridGestureSession);
    u8::from(session.sync_reorder_bytes(&bytes, now_s))
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_gestureReorderStepPointer(
    env: JNIEnv,
    _class: JClass,
    handle: JLong,
    pointer_id: JInt,
    phase: JInt,
    root_x: JDouble,
    root_y: JDouble,
    time_s: JDouble,
    hit_nodes: JLongArray,
) -> JInt {
    if handle == 0 || phase < 0 {
        return 0;
    }
    let mut hit: Vec<u64> = Vec::new();
    if !hit_nodes.is_null() {
        let len_fn: extern "C" fn(JNIEnv, *mut c_void) -> JSize =
            std::mem::transmute(env_fn(env, FN_GET_ARRAY_LENGTH));
        let len = len_fn(env, hit_nodes).max(0) as usize;
        if len > 0 {
            let mut raw = vec![0i64; len];
            let get: extern "C" fn(JNIEnv, JLongArray, JSize, JSize, *mut JLong) =
                std::mem::transmute(env_fn(env, FN_GET_LONG_ARRAY_REGION));
            get(env, hit_nodes, 0, len as JSize, raw.as_mut_ptr());
            hit.extend(raw.into_iter().map(|v| v as u64));
        }
    }
    let session = &mut *(handle as *mut HybridGestureSession);
    session.reorder_step_pointer(
        pointer_id as u32,
        phase as u32,
        root_x,
        root_y,
        time_s,
        &hit,
    ) as JInt
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_gestureReorderStepScroll(
    _env: JNIEnv,
    _class: JClass,
    handle: JLong,
    list_node: JLong,
    scroll_y: JDouble,
    now_s: JDouble,
) -> JBoolean {
    if handle == 0 {
        return 0;
    }
    let session = &mut *(handle as *mut HybridGestureSession);
    u8::from(session.reorder_step_scroll(list_node as u64, scroll_y, now_s))
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_gestureReorderRejectHold(
    _env: JNIEnv,
    _class: JClass,
    handle: JLong,
    now_s: JDouble,
) {
    if handle != 0 {
        let session = &mut *(handle as *mut HybridGestureSession);
        session.reorder_reject_hold(now_s);
    }
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_gestureReorderCancel(
    _env: JNIEnv,
    _class: JClass,
    handle: JLong,
    now_s: JDouble,
) {
    if handle != 0 {
        let session = &mut *(handle as *mut HybridGestureSession);
        session.reorder_cancel(now_s);
    }
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_gestureReorderAutoscroll(
    env: JNIEnv,
    _class: JClass,
    handle: JLong,
    out3: JDoubleArray,
) -> JBoolean {
    if handle == 0 || out3.is_null() {
        return 0;
    }
    let session = &*(handle as *const HybridGestureSession);
    let Some(vals) = session.reorder_autoscroll() else {
        return 0;
    };
    let set: extern "C" fn(JNIEnv, JDoubleArray, JSize, JSize, *const JDouble) =
        std::mem::transmute(env_fn(env, FN_SET_DOUBLE_ARRAY_REGION));
    set(env, out3, 0, 3, vals.as_ptr());
    1
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_gestureReorderLifted(
    env: JNIEnv,
    _class: JClass,
    handle: JLong,
    now_s: JDouble,
    out_nodes4: JLongArray,
    out_vals9: JDoubleArray,
) -> JBoolean {
    if handle == 0 || out_nodes4.is_null() || out_vals9.is_null() {
        return 0;
    }
    let session = &mut *(handle as *mut HybridGestureSession);
    let Some((nodes, vals)) = session.reorder_lifted(now_s) else {
        return 0;
    };
    let set_l: extern "C" fn(JNIEnv, JLongArray, JSize, JSize, *const JLong) =
        std::mem::transmute(env_fn(env, FN_SET_LONG_ARRAY_REGION));
    set_l(env, out_nodes4, 0, 4, nodes.as_ptr());
    let set_d: extern "C" fn(JNIEnv, JDoubleArray, JSize, JSize, *const JDouble) =
        std::mem::transmute(env_fn(env, FN_SET_DOUBLE_ARRAY_REGION));
    set_d(env, out_vals9, 0, 9, vals.as_ptr());
    1
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_gestureReorderSiblingOffsets(
    env: JNIEnv,
    _class: JClass,
    handle: JLong,
    now_s: JDouble,
) -> JDoubleArray {
    if handle == 0 {
        return ptr::null_mut();
    }
    let session = &mut *(handle as *mut HybridGestureSession);
    let vals = session.reorder_sibling_offsets(now_s);
    let mk: extern "C" fn(JNIEnv, JSize) -> JDoubleArray =
        std::mem::transmute(env_fn(env, FN_NEW_DOUBLE_ARRAY));
    let arr = mk(env, vals.len() as JSize);
    if !arr.is_null() {
        let set: extern "C" fn(JNIEnv, JDoubleArray, JSize, JSize, *const JDouble) =
            std::mem::transmute(env_fn(env, FN_SET_DOUBLE_ARRAY_REGION));
        set(env, arr, 0, vals.len() as JSize, vals.as_ptr());
    }
    arr
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_gestureReorderActions(
    env: JNIEnv,
    _class: JClass,
    handle: JLong,
    handle_node: JLong,
) -> JObjectArray {
    if handle == 0 {
        return ptr::null_mut();
    }
    let session = &*(handle as *const HybridGestureSession);
    let avail = session.reorder_available_actions(handle_node as u64);
    let bits = u32::from(avail.can_move_up) | (u32::from(avail.can_move_down) << 1);
    let mut flat = Vec::with_capacity(1 + avail.target_lists.len() * 2);
    flat.push(bits.to_string());
    for (lid, id) in avail.target_lists {
        flat.push(lid.to_string());
        flat.push(id);
    }
    new_string_array(env, &flat)
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_gestureReorderStepAction(
    _env: JNIEnv,
    _class: JClass,
    handle: JLong,
    handle_node: JLong,
    kind: JInt,
    target_list_node: JLong,
    now_s: JDouble,
) -> JBoolean {
    if handle == 0 || kind < 0 {
        return 0;
    }
    let session = &mut *(handle as *mut HybridGestureSession);
    u8::from(session.reorder_step_action(
        handle_node as u64,
        kind as u32,
        target_list_node as u64,
        now_s,
    ))
}

// ---------------------------------------------------------------------------
// Multi-window ExactApp, NavSnapshot, WindowIntent, auth-fence, and foldable
// hinge JNI exports (`LLP 1212.003` D3). Gated on `exact_core_product` so
// unrouted products strip them via `--gc-sections`.
// ---------------------------------------------------------------------------

#[cfg(exact_core_product)]
struct JniWakeBox {
    vm: JavaVM,
    global_ref: JObject,
    method: JMethodId,
}

#[cfg(exact_core_product)]
unsafe impl Send for JniWakeBox {}
#[cfg(exact_core_product)]
unsafe impl Sync for JniWakeBox {}

#[cfg(exact_core_product)]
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
        let method = get_method_id(env, cls, b"onAuthFenceWake\0", b"()V\0");
        delete_local_ref(env, cls);
        if method.is_null() {
            return None;
        }
        let global_ref = new_global_ref(env, wake_obj);
        if global_ref.is_null() {
            return None;
        }
        Some(Self {
            vm,
            global_ref,
            method,
        })
    }

    fn wake(&self) {
        unsafe {
            let mut env: JNIEnv = ptr::null();
            let get_env: extern "C" fn(JavaVM, *mut JNIEnv, JInt) -> JInt =
                std::mem::transmute(vm_fn(self.vm, VM_GET_ENV));
            if get_env(self.vm, &mut env, JNI_VERSION_1_6) != JNI_OK || env.is_null() {
                let attach: extern "C" fn(JavaVM, *mut JNIEnv, *mut c_void) -> JInt =
                    std::mem::transmute(vm_fn(self.vm, VM_ATTACH_CURRENT_THREAD));
                if attach(self.vm, &mut env, ptr::null_mut()) != JNI_OK || env.is_null() {
                    return;
                }
            }
            call_void_method_a(env, self.global_ref, self.method, ptr::null());
        }
    }
}

#[cfg(exact_core_product)]
impl Drop for JniWakeBox {
    fn drop(&mut self) {
        unsafe {
            let mut env: JNIEnv = ptr::null();
            let get_env: extern "C" fn(JavaVM, *mut JNIEnv, JInt) -> JInt =
                std::mem::transmute(vm_fn(self.vm, VM_GET_ENV));
            if get_env(self.vm, &mut env, JNI_VERSION_1_6) == JNI_OK && !env.is_null() {
                delete_global_ref(env, self.global_ref);
            }
        }
    }
}

#[cfg(exact_core_product)]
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

#[cfg(exact_core_product)]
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

#[cfg(exact_core_product)]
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

#[cfg(exact_core_product)]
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

#[cfg(exact_core_product)]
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
            viewport,
            insets,
            measure,
            wake_fn,
            vm,
            env,
        )
    };
    #[cfg(not(all(feature = "tier2-text", exact_tier2_text)))]
    let booted = Session::new_in_app(
        app,
        session_id as u64,
        is_primary != 0,
        rooted != 0,
        &url,
        (!nav.is_empty()).then_some(nav.as_slice()),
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

#[cfg(exact_core_product)]
#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_open(
    env: JNIEnv,
    _class: JClass,
    handle: JLong,
    url: JString,
    _now_ms: JLong,
) -> JBoolean {
    if handle == 0 {
        return 0;
    }
    let session = &mut *(handle as *mut Session);
    let u = read_jstring(env, url);
    u8::from(session.open_url(&u))
}

#[cfg(exact_core_product)]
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

#[cfg(exact_core_product)]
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

#[cfg(exact_core_product)]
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

#[cfg(exact_core_product)]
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

#[cfg(exact_core_product)]
#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_setFoldGeometry(
    _env: JNIEnv,
    _class: JClass,
    handle: JLong,
    dual_screen: JBoolean,
    hinge_x_dp: JInt,
    hinge_w_dp: JInt,
) {
    if handle == 0 {
        return;
    }
    let session = &mut *(handle as *mut Session);
    session.set_fold_geometry(
        dual_screen != 0,
        hinge_x_dp.max(0) as u32,
        hinge_w_dp.max(0) as u32,
    );
}
