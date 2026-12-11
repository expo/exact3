//! Zero-dependency JNI bridge calling `exact/android/Tier2Shaper` on Android
//! (`LLP 1186.003`, `P12`).
//!
//! Compiled strictly on `target_os = "android"`. Holds only a session-owned
//! `JavaVM` pointer and a global reference to the `Tier2Shaper` class; zero
//! process-wide mutable state exists.
use crate::{decode_packed_run, AndroidShaperBridge, HostShapeRequest, HostShapedRun};
use exact_layout::FontMetrics;
use std::ffi::{c_char, c_void, CString};
use std::ptr;

type JBoolean = u8;
type JByte = i8;
type JInt = i32;
type JFloat = f32;
type JSize = i32;
type JObject = *mut c_void;
type JClass = JObject;
type JString = JObject;
type JArray = JObject;
type JByteArray = JArray;
type JIntArray = JArray;
type JFloatArray = JArray;
type JMethodId = *mut c_void;

type JNIEnv = *const *const *const c_void;
type JavaVM = *const *const *const c_void;

const JNI_OK: JInt = 0;
const JNI_VERSION_1_6: JInt = 0x0001_0006;

// Standard Android NDK JNI function table indices (`jni.h`).
const FN_EXCEPTION_CHECK: usize = 228;
const FN_EXCEPTION_CLEAR: usize = 17;
const FN_NEW_GLOBAL_REF: usize = 21;
const FN_DELETE_GLOBAL_REF: usize = 22;
const FN_DELETE_LOCAL_REF: usize = 23;
const FN_GET_OBJECT_CLASS: usize = 31;
const FN_GET_METHOD_ID: usize = 33;
const FN_CALL_OBJECT_METHOD_A: usize = 36;
const FN_NEW_STRING: usize = 163;
const FN_GET_ARRAY_LENGTH: usize = 171;
const FN_GET_BYTE_ARRAY_REGION: usize = 200;
const FN_GET_INT_ARRAY_REGION: usize = 203;
const FN_GET_FLOAT_ARRAY_REGION: usize = 205;

#[repr(C)]
union JValue {
    z: JBoolean,
    i: JInt,
    f: JFloat,
    l: JObject,
}

/// Session-owned JNI bridge to a per-session `exact.android.Tier2Shaper` instance (`P12`).
pub struct JniAndroidShaperBridge {
    vm: JavaVM,
    shaper_obj: JObject,
    m_shape_run: JMethodId,
    m_font_metrics: JMethodId,
    m_word_boundaries: JMethodId,
    api_version: String,
}

impl JniAndroidShaperBridge {
    /// Creates a session-owned bridge from a live `JavaVM`, current thread's `JNIEnv`, and
    /// session-owned `Tier2Shaper` object reference.
    ///
    /// # Safety
    /// `vm`, `env`, and `shaper_local` must be valid, attached Android JNI pointers on the
    /// calling thread.
    pub unsafe fn new(
        vm: JavaVM,
        env: JNIEnv,
        shaper_local: JObject,
        api_level: i32,
    ) -> Option<Self> {
        if vm.is_null() || env.is_null() || shaper_local.is_null() {
            return None;
        }
        let get_cls: unsafe extern "C" fn(JNIEnv, JObject) -> JClass =
            std::mem::transmute(*(*env).add(FN_GET_OBJECT_CLASS));
        let local_cls = get_cls(env, shaper_local);
        if local_cls.is_null() || clear_if_exception(env) {
            return None;
        }
        let new_global: unsafe extern "C" fn(JNIEnv, JObject) -> JObject =
            std::mem::transmute(*(*env).add(FN_NEW_GLOBAL_REF));
        let del_local: unsafe extern "C" fn(JNIEnv, JObject) =
            std::mem::transmute(*(*env).add(FN_DELETE_LOCAL_REF));
        let get_mid: unsafe extern "C" fn(
            JNIEnv,
            JClass,
            *const c_char,
            *const c_char,
        ) -> JMethodId = std::mem::transmute(*(*env).add(FN_GET_METHOD_ID));
        let lookup = |name: &str, sig: &str| -> Option<JMethodId> {
            let n = CString::new(name).ok()?;
            let s = CString::new(sig).ok()?;
            let id = get_mid(env, local_cls, n.as_ptr(), s.as_ptr());
            if id.is_null() || clear_if_exception(env) {
                None
            } else {
                Some(id)
            }
        };
        let m_shape_run = lookup(
            "shapeRun",
            "(Ljava/lang/String;IILjava/lang/String;FIZLjava/lang/String;)[B",
        );
        let m_font_metrics = lookup("fontMetrics", "(Ljava/lang/String;FI)[F");
        let m_word_boundaries =
            lookup("wordBoundaries", "(Ljava/lang/String;Ljava/lang/String;)[I");
        del_local(env, local_cls);
        let (m_shape_run, m_font_metrics, m_word_boundaries) =
            (m_shape_run?, m_font_metrics?, m_word_boundaries?);
        let shaper_obj = new_global(env, shaper_local);
        if shaper_obj.is_null() || clear_if_exception(env) {
            return None;
        }
        Some(Self {
            vm,
            shaper_obj,
            m_shape_run,
            m_font_metrics,
            m_word_boundaries,
            api_version: format!("Android-API-{api_level}"),
        })
    }

    unsafe fn env(&self) -> Option<JNIEnv> {
        let get_env: unsafe extern "C" fn(JavaVM, *mut *mut c_void, JInt) -> JInt =
            std::mem::transmute(*(*self.vm).add(6));
        let mut raw: *mut c_void = ptr::null_mut();
        if get_env(self.vm, &mut raw, JNI_VERSION_1_6) == JNI_OK && !raw.is_null() {
            Some(raw as JNIEnv)
        } else {
            None
        }
    }
}

impl Drop for JniAndroidShaperBridge {
    fn drop(&mut self) {
        // SAFETY: `shaper_obj` is a global reference owned solely by this struct.
        unsafe {
            if let Some(env) = self.env() {
                let del_global: unsafe extern "C" fn(JNIEnv, JObject) =
                    std::mem::transmute(*(*env).add(FN_DELETE_GLOBAL_REF));
                del_global(env, self.shaper_obj);
            }
        }
    }
}

unsafe fn clear_if_exception(env: JNIEnv) -> bool {
    let check: unsafe extern "C" fn(JNIEnv) -> JBoolean =
        std::mem::transmute(*(*env).add(FN_EXCEPTION_CHECK));
    if check(env) != 0 {
        let clear: unsafe extern "C" fn(JNIEnv) =
            std::mem::transmute(*(*env).add(FN_EXCEPTION_CLEAR));
        clear(env);
        true
    } else {
        false
    }
}

/// Create a Java `String` via JNI `NewString` (UTF-16), avoiding ART's `NewStringUTF`
/// Modified-UTF-8 rejection of 4-byte supplementary scalars (emoji, SMP scripts).
unsafe fn new_jstring(env: JNIEnv, s: &str) -> JString {
    let units: Vec<u16> = s.encode_utf16().collect();
    let f: unsafe extern "C" fn(JNIEnv, *const u16, JSize) -> JString =
        std::mem::transmute(*(*env).add(FN_NEW_STRING));
    let ptr = if units.is_empty() {
        ptr::null()
    } else {
        units.as_ptr()
    };
    let out = f(env, ptr, units.len() as JSize);
    if clear_if_exception(env) {
        ptr::null_mut()
    } else {
        out
    }
}

impl AndroidShaperBridge for JniAndroidShaperBridge {
    fn shape_run(&mut self, req: &HostShapeRequest<'_>) -> HostShapedRun {
        // SAFETY: calls static `Tier2Shaper.shapeRun` with valid local JNI strings and
        // releases all local references before returning.
        unsafe {
            let Some(env) = self.env() else {
                return HostShapedRun::default();
            };
            let j_ctx = new_jstring(env, req.context);
            let j_face = new_jstring(env, req.face_key);
            let j_lang = new_jstring(env, req.lang_tag);
            let del_local: unsafe extern "C" fn(JNIEnv, JObject) =
                std::mem::transmute(*(*env).add(FN_DELETE_LOCAL_REF));
            if j_ctx.is_null() || j_face.is_null() || j_lang.is_null() {
                if !j_ctx.is_null() {
                    del_local(env, j_ctx);
                }
                if !j_face.is_null() {
                    del_local(env, j_face);
                }
                if !j_lang.is_null() {
                    del_local(env, j_lang);
                }
                return HostShapedRun::default();
            }
            let call: unsafe extern "C" fn(JNIEnv, JObject, JMethodId, *const JValue) -> JObject =
                std::mem::transmute(*(*env).add(FN_CALL_OBJECT_METHOD_A));
            let args = [
                JValue { l: j_ctx },
                JValue {
                    i: req.target_utf16_start as JInt,
                },
                JValue {
                    i: req.target_utf16_len as JInt,
                },
                JValue { l: j_face },
                JValue { f: req.size },
                JValue {
                    i: i32::from(req.weight),
                },
                JValue {
                    z: u8::from(req.rtl),
                },
                JValue { l: j_lang },
            ];
            let arr = call(env, self.shaper_obj, self.m_shape_run, args.as_ptr()) as JByteArray;
            del_local(env, j_ctx);
            del_local(env, j_face);
            del_local(env, j_lang);
            if arr.is_null() || clear_if_exception(env) {
                if !arr.is_null() {
                    del_local(env, arr);
                }
                return HostShapedRun::default();
            }
            let get_len: unsafe extern "C" fn(JNIEnv, JArray) -> JSize =
                std::mem::transmute(*(*env).add(FN_GET_ARRAY_LENGTH));
            let len = get_len(env, arr).max(0) as usize;
            let mut buf = vec![0u8; len];
            if len > 0 {
                let copy: unsafe extern "C" fn(JNIEnv, JByteArray, JSize, JSize, *mut JByte) =
                    std::mem::transmute(*(*env).add(FN_GET_BYTE_ARRAY_REGION));
                copy(env, arr, 0, len as JSize, buf.as_mut_ptr().cast::<JByte>());
            }
            del_local(env, arr);
            decode_packed_run(&buf).unwrap_or_default()
        }
    }

    fn font_metrics(&mut self, face_key: &str, size: f32, weight: u16) -> FontMetrics {
        let fallback = FontMetrics {
            ascent: size * 0.82,
            descent: size * 0.22,
            line_gap: 0.,
            x_height: size * 0.50,
            alphabetic_baseline: 0.,
            ideographic_baseline: -(size * 0.22),
            hanging_baseline: size * 0.82,
        };
        // SAFETY: invokes `Tier2Shaper.fontMetrics` returning a 4-float array
        // `[ascent, descent, leading, x_height]` and releases local references.
        unsafe {
            let Some(env) = self.env() else {
                return fallback;
            };
            let j_face = new_jstring(env, face_key);
            let del_local: unsafe extern "C" fn(JNIEnv, JObject) =
                std::mem::transmute(*(*env).add(FN_DELETE_LOCAL_REF));
            if j_face.is_null() {
                return fallback;
            }
            let call: unsafe extern "C" fn(JNIEnv, JObject, JMethodId, *const JValue) -> JObject =
                std::mem::transmute(*(*env).add(FN_CALL_OBJECT_METHOD_A));
            let args = [
                JValue { l: j_face },
                JValue { f: size },
                JValue {
                    i: i32::from(weight),
                },
            ];
            let arr = call(env, self.shaper_obj, self.m_font_metrics, args.as_ptr()) as JFloatArray;
            del_local(env, j_face);
            if arr.is_null() || clear_if_exception(env) {
                if !arr.is_null() {
                    del_local(env, arr);
                }
                return fallback;
            }
            let get_len: unsafe extern "C" fn(JNIEnv, JArray) -> JSize =
                std::mem::transmute(*(*env).add(FN_GET_ARRAY_LENGTH));
            let len = get_len(env, arr);
            let mut vals = [0.0f32; 4];
            if len >= 4 {
                let copy: unsafe extern "C" fn(JNIEnv, JFloatArray, JSize, JSize, *mut JFloat) =
                    std::mem::transmute(*(*env).add(FN_GET_FLOAT_ARRAY_REGION));
                copy(env, arr, 0, 4, vals.as_mut_ptr());
            }
            del_local(env, arr);
            FontMetrics {
                ascent: vals[0],
                descent: vals[1],
                line_gap: vals[2],
                x_height: vals[3],
                alphabetic_baseline: 0.,
                ideographic_baseline: -vals[1],
                hanging_baseline: vals[0],
            }
        }
    }

    fn word_boundaries(&mut self, text: &str, lang_tag: &str) -> Option<Vec<usize>> {
        // SAFETY: invokes `Tier2Shaper.wordBoundaries` returning UTF-8 byte offsets
        // and releases local references before returning.
        unsafe {
            let env = self.env()?;
            let j_text = new_jstring(env, text);
            let j_lang = new_jstring(env, lang_tag);
            let del_local: unsafe extern "C" fn(JNIEnv, JObject) =
                std::mem::transmute(*(*env).add(FN_DELETE_LOCAL_REF));
            if j_text.is_null() || j_lang.is_null() {
                if !j_text.is_null() {
                    del_local(env, j_text);
                }
                if !j_lang.is_null() {
                    del_local(env, j_lang);
                }
                return None;
            }
            let call: unsafe extern "C" fn(JNIEnv, JObject, JMethodId, *const JValue) -> JObject =
                std::mem::transmute(*(*env).add(FN_CALL_OBJECT_METHOD_A));
            let args = [JValue { l: j_text }, JValue { l: j_lang }];
            let arr =
                call(env, self.shaper_obj, self.m_word_boundaries, args.as_ptr()) as JIntArray;
            del_local(env, j_text);
            del_local(env, j_lang);
            if arr.is_null() || clear_if_exception(env) {
                if !arr.is_null() {
                    del_local(env, arr);
                }
                return None;
            }
            let get_len: unsafe extern "C" fn(JNIEnv, JArray) -> JSize =
                std::mem::transmute(*(*env).add(FN_GET_ARRAY_LENGTH));
            let len = get_len(env, arr).max(0) as usize;
            let mut raw = vec![0i32; len];
            if len > 0 {
                let copy: unsafe extern "C" fn(JNIEnv, JIntArray, JSize, JSize, *mut JInt) =
                    std::mem::transmute(*(*env).add(FN_GET_INT_ARRAY_REGION));
                copy(env, arr, 0, len as JSize, raw.as_mut_ptr());
            }
            del_local(env, arr);
            Some(
                raw.into_iter()
                    .filter_map(|v| usize::try_from(v).ok())
                    .collect(),
            )
        }
    }

    fn provider_version(&self) -> String {
        self.api_version.clone()
    }
}
