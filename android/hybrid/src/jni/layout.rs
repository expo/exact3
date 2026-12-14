//! The canvas observes committed layout once and samples it on the display clock.
use super::{
    env_fn, JBoolean, JClass, JDouble, JDoubleArray, JInt, JLong, JNIEnv, JSize,
    FN_GET_ARRAY_LENGTH, FN_SET_DOUBLE_ARRAY_REGION,
};
use exact_motion::{Engine, Property, TransitionProperty};

#[no_mangle]
pub extern "C" fn Java_exact_android_LayoutNative_create(_: JNIEnv, _: JClass) -> JLong {
    Box::into_raw(Box::new(Engine::new())) as JLong
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_LayoutNative_destroy(
    _: JNIEnv,
    _: JClass,
    handle: JLong,
) {
    if handle != 0 {
        drop(Box::from_raw(handle as *mut Engine));
    }
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_LayoutNative_remove(
    _: JNIEnv,
    _: JClass,
    handle: JLong,
    id: JInt,
) {
    if let Some(engine) = (handle as *mut Engine).as_mut() {
        engine.remove(id as u64);
    }
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_LayoutNative_advance(
    _: JNIEnv,
    _: JClass,
    handle: JLong,
    now: JDouble,
) -> JBoolean {
    let Some(engine) = (handle as *mut Engine).as_mut() else {
        return 0;
    };
    engine.advance(now.max(engine.now())).is_ok().into()
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_LayoutNative_observe(
    _: JNIEnv,
    _: JClass,
    handle: JLong,
    id: JInt,
    x: JDouble,
    y: JDouble,
    width: JDouble,
    height: JDouble,
    curve: JInt,
    duration: JDouble,
    delay: JDouble,
    p1: JDouble,
    p2: JDouble,
    p3: JDouble,
    p4: JDouble,
) -> JBoolean {
    let Some(engine) = (handle as *mut Engine).as_mut() else {
        return 0;
    };
    let timing = if curve < 0 {
        None
    } else {
        let Some(timing) = crate::gestures::android_transition(
            TransitionProperty::All,
            curve,
            duration,
            delay,
            [p1, p2, p3, p4],
        ) else {
            return 0;
        };
        Some(timing)
    };
    crate::layout_motion::observe(engine, id as u64, [x, y, width, height], timing).into()
}

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_LayoutNative_sample(
    env: JNIEnv,
    _: JClass,
    handle: JLong,
    id: JInt,
    out: JDoubleArray,
) -> JBoolean {
    let Some(engine) = (handle as *const Engine).as_ref() else {
        return 0;
    };
    if !engine.is_active(id as u64, Property::Layout) || out.is_null() {
        return 0;
    }
    let length: extern "C" fn(JNIEnv, JDoubleArray) -> JSize =
        std::mem::transmute(env_fn(env, FN_GET_ARRAY_LENGTH));
    if length(env, out) != 4 {
        return 0;
    }
    let Some(v) = engine.sampled_value(id as u64, Property::Layout) else {
        return 0;
    };
    let set: extern "C" fn(JNIEnv, JDoubleArray, JSize, JSize, *const JDouble) =
        std::mem::transmute(env_fn(env, FN_SET_DOUBLE_ARRAY_REGION));
    set(env, out, 0, 4, [v.x, v.y, v.z, v.w].as_ptr());
    1
}
