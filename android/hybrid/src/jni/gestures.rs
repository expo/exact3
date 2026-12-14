//! Gesture and drag-to-reorder JNI entry points for the Android hybrid host.

use super::raw::read_byte_array;
use super::{
    env_fn, new_string_array, read_jstring, JArray, JBoolean, JByteArray, JClass, JDouble,
    JDoubleArray, JInt, JIntArray, JLong, JLongArray, JNIEnv, JObjectArray, JSize, JString,
    FN_GET_ARRAY_LENGTH, FN_GET_LONG_ARRAY_REGION, FN_NEW_DOUBLE_ARRAY, FN_NEW_INT_ARRAY,
    FN_SET_DOUBLE_ARRAY_REGION, FN_SET_INT_ARRAY_REGION, FN_SET_LONG_ARRAY_REGION,
};
use crate::gestures::HybridGestureSession;
use std::ffi::c_void;
use std::ptr;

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
    height_handle: JBoolean,
) -> JInt {
    if handle == 0 {
        return 0;
    }
    let session = &mut *(handle as *mut HybridGestureSession);
    if height_handle != 0 {
        return session.register_height_handle(node_id as u64) as JInt;
    }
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

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_Native_gestureSetScale(
    _env: JNIEnv,
    _class: JClass,
    handle: JLong,
    node: JLong,
    scale: JDouble,
    curve: JInt,
    duration: JDouble,
    delay: JDouble,
    stiffness: JDouble,
    damping: JDouble,
    mass: JDouble,
    now: JDouble,
) -> JBoolean {
    if handle == 0 {
        return 0;
    }
    let session = &mut *(handle as *mut HybridGestureSession);
    session.set_scale(
        node as u64,
        scale,
        curve,
        duration,
        delay,
        stiffness,
        damping,
        mass,
        now,
    ) as JBoolean
}
