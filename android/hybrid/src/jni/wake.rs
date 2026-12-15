use super::*;

/// Called on the engine owner after taking a revision, including a revision with no visual delta.
#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_power_WakeNative_takeDelta(
    env: JNIEnv,
    _class: JClass,
    handle: JLong,
    stamp: JLongArray,
) -> JByteArray {
    let Some(session) = (handle as *mut Session).as_mut() else {
        return ptr::null_mut();
    };
    let length: extern "C" fn(JNIEnv, JArray) -> JSize =
        std::mem::transmute(env_fn(env, FN_GET_ARRAY_LENGTH));
    if stamp.is_null() || length(env, stamp) != 3 {
        throw_refusal(env, "wake record requires three words");
        return ptr::null_mut();
    }
    let delta = match session.take_delta() {
        Some(bytes) => {
            let array = new_byte_array(env, bytes);
            if array.is_null() {
                return array;
            }
            array
        }
        None => ptr::null_mut(),
    };
    let wake = session.engine.wakelock();
    let set: extern "C" fn(JNIEnv, JLongArray, JSize, JSize, *const JLong) =
        std::mem::transmute(env_fn(env, FN_SET_LONG_ARRAY_REGION));
    let words = [
        wake.incarnation as JLong,
        wake.revision as JLong,
        JLong::from(wake.held),
    ];
    set(env, stamp, 0, 3, words.as_ptr());
    delta
}
