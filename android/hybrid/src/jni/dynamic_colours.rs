//! Opt-in JNI entry point for pushing the device's Material You dynamic palette into one
//! Android hybrid `Session` (`P9`, `P12`, `P13`).
//!
//! Only compiled when `--cfg exact_dynamic_colours` is enabled (`has_colour_roles == 1`).

use super::raw::{read_int_array, throw_refusal};
use super::{JBoolean, JClass, JIntArray, JLong, JNIEnv};
use crate::dynamic_colours::DYNAMIC_PALETTE_WORDS;
use crate::Session;

#[no_mangle]
pub unsafe extern "C" fn Java_exact_android_DynamicPaletteNative_setDynamicPalette(
    env: JNIEnv,
    _class: JClass,
    handle: JLong,
    roles24: JIntArray,
) -> JBoolean {
    if handle == 0 {
        return 0;
    }
    let Some(words) = read_int_array::<DYNAMIC_PALETTE_WORDS>(env, roles24, "dynamic-palette")
    else {
        return 0;
    };
    let session = &mut *(handle as *mut Session);
    match session.set_dynamic_palette(&words) {
        Ok(changed) => u8::from(changed),
        Err(msg) => {
            throw_refusal(env, msg);
            0
        }
    }
}
