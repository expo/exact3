//! Minimal zero-dependency JNI boundary for the Android hybrid host.
//!
//! All session state lives inside the `Session` pointed to by the `jlong` handle (P12).

use crate::gestures::HybridGestureSession;
use crate::{AndroidMeasure, Session};
use exact_engine_api::{Metrics, SafeAreaInsets, Viewport};
use std::ffi::{c_char, c_void, CStr, CString};
use std::ptr;
use std::slice;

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
const JNI_ABORT: JInt = 2;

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
const FN_FIND_CLASS: usize = 6;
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
const FN_NEW_BYTE_ARRAY: usize = 176;
const FN_NEW_INT_ARRAY: usize = 179;
const FN_NEW_FLOAT_ARRAY: usize = 181;
const FN_GET_BYTE_ARRAY_ELEMENTS: usize = 184;
const FN_RELEASE_BYTE_ARRAY_ELEMENTS: usize = 192;
const FN_GET_LONG_ARRAY_REGION: usize = 204;
const FN_GET_FLOAT_ARRAY_REGION: usize = 205;
const FN_SET_BYTE_ARRAY_REGION: usize = 208;
const FN_SET_INT_ARRAY_REGION: usize = 211;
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

unsafe fn find_class(env: JNIEnv, name: &[u8]) -> JClass {
    let f: extern "C" fn(JNIEnv, *const c_char) -> JClass =
        std::mem::transmute(env_fn(env, FN_FIND_CLASS));
    f(env, name.as_ptr().cast())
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

unsafe fn read_jstring(env: JNIEnv, s: JString) -> String {
    if s.is_null() {
        return String::new();
    }
    let get: extern "C" fn(JNIEnv, JString, *mut JBoolean) -> *const c_char =
        std::mem::transmute(env_fn(env, FN_GET_STRING_UTF_CHARS));
    let rel: extern "C" fn(JNIEnv, JString, *const c_char) =
        std::mem::transmute(env_fn(env, FN_RELEASE_STRING_UTF_CHARS));
    let ptr = get(env, s, ptr::null_mut());
    if ptr.is_null() {
        return String::new();
    }
    let out = CStr::from_ptr(ptr).to_string_lossy().into_owned();
    rel(env, s, ptr);
    out
}

unsafe fn read_byte_array(env: JNIEnv, arr: JByteArray) -> Vec<u8> {
    if arr.is_null() {
        return Vec::new();
    }
    let len_fn: extern "C" fn(JNIEnv, JArray) -> JSize =
        std::mem::transmute(env_fn(env, FN_GET_ARRAY_LENGTH));
    let len = len_fn(env, arr);
    if len <= 0 {
        return Vec::new();
    }
    let get: extern "C" fn(JNIEnv, JByteArray, *mut JBoolean) -> *mut JByte =
        std::mem::transmute(env_fn(env, FN_GET_BYTE_ARRAY_ELEMENTS));
    let rel: extern "C" fn(JNIEnv, JByteArray, *mut JByte, JInt) =
        std::mem::transmute(env_fn(env, FN_RELEASE_BYTE_ARRAY_ELEMENTS));
    let ptr = get(env, arr, ptr::null_mut());
    if ptr.is_null() {
        return Vec::new();
    }
    let bytes = slice::from_raw_parts(ptr.cast::<u8>(), len as usize).to_vec();
    rel(env, arr, ptr, JNI_ABORT);
    bytes
}

unsafe fn new_byte_array(env: JNIEnv, data: &[u8]) -> JByteArray {
    let mk: extern "C" fn(JNIEnv, JSize) -> JByteArray =
        std::mem::transmute(env_fn(env, FN_NEW_BYTE_ARRAY));
    let set: extern "C" fn(JNIEnv, JByteArray, JSize, JSize, *const JByte) =
        std::mem::transmute(env_fn(env, FN_SET_BYTE_ARRAY_REGION));
    let arr = mk(env, data.len() as JSize);
    if !arr.is_null() && !data.is_empty() {
        set(env, arr, 0, data.len() as JSize, data.as_ptr().cast());
    }
    arr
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
    let bytes = read_byte_array(env, plan_bytes);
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
    let mut vm: JavaVM = ptr::null();
    let get_vm: extern "C" fn(JNIEnv, *mut JavaVM) -> JInt =
        std::mem::transmute(env_fn(env, FN_GET_JAVA_VM));
    if get_vm(env, &mut vm) != JNI_OK || vm.is_null() || measurer.is_null() {
        return 0;
    }
    let cls = get_object_class(env, measurer);
    let method = get_method_id(env, cls, b"measure\0", b"(Ljava/lang/String;FIFZF[F)V\0");
    delete_local_ref(env, cls);
    if method.is_null() {
        return 0;
    }
    let mk_float: extern "C" fn(JNIEnv, JSize) -> JFloatArray =
        std::mem::transmute(env_fn(env, FN_NEW_FLOAT_ARRAY));
    let local_arr = mk_float(env, 3);
    if local_arr.is_null() {
        return 0;
    }
    let global_measurer = new_global_ref(env, measurer);
    let global_arr = new_global_ref(env, local_arr);
    delete_local_ref(env, local_arr);

    let measure = JniMeasure {
        vm,
        measurer: global_measurer,
        method,
        out_arr: global_arr,
    };
    let plan = read_byte_array(env, plan_bytes);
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
    match Session::boot(&plan, 1, viewport, insets, measure) {
        Ok(session) => Box::into_raw(Box::new(session)) as JLong,
        Err(_) => 0,
    }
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
) -> JObjectArray {
    if handle == 0 {
        return ptr::null_mut();
    }
    let session = &mut *(handle as *mut Session);
    let reqs = session.take_http_requests();
    if reqs.is_empty() {
        return ptr::null_mut();
    }
    let mut flat = Vec::with_capacity(reqs.len() * 3);
    for r in reqs {
        flat.push(r.id.to_string());
        flat.push(r.method);
        flat.push(r.url);
    }
    new_string_array(env, &flat)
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
    let bytes = read_byte_array(env, body);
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
