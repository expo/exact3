use super::*;

#[test]
fn java_strings_use_utf16_string_operations() {
    extern "C" fn string_length(_: JNIEnv, _: JString) -> JSize {
        3
    }
    extern "C" fn wrong_object_kind(_: JNIEnv, _: JArray) -> JSize {
        -1
    }
    extern "C" fn pending(_: JNIEnv) -> JBoolean {
        0
    }
    extern "C" fn region(_: JNIEnv, text: JString, start: JSize, len: JSize, out: *mut u16) {
        unsafe {
            ptr::copy_nonoverlapping(text.cast::<u16>().add(start as usize), out, len as usize)
        }
    }

    let mut table = [ptr::null::<c_void>(); 229];
    table[164] = string_length as *const c_void;
    table[171] = wrong_object_kind as *const c_void;
    table[220] = region as *const c_void;
    table[228] = pending as *const c_void;
    let units = [0x0000u16, 0xd83d, 0xde80];
    let actual =
        unsafe { try_read_jstring_utf16(&table.as_ptr(), units.as_ptr().cast_mut().cast()) };
    assert_eq!(actual.as_deref(), Some("\0🚀"));
}
