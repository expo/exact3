#![allow(dead_code)]
//! Host-testable JNI exception-safe measurement guard (`LLP 1247.000` D4).
//!
//! Keeps the JNI pending-exception check testable on macOS/Linux hosts (without compiling the
//! full `#[cfg(target_os = "android")]` `jni` module) while sharing the exact invocation path
//! with `JniMeasure::measure`.

use exact_engine_api::Metrics;

/// Minimal operations required to invoke `TextMeasurer.measure(...)` safely across JNI.
pub(crate) trait MeasureOps {
    type JString;
    fn new_string(&mut self, text: &str) -> Option<Self::JString>;
    #[allow(clippy::too_many_arguments)]
    fn invoke_measure(
        &mut self,
        jtext: &Self::JString,
        font_size: f32,
        font_weight: u16,
        font_family: u16,
        italic: bool,
        line_height: f32,
        tabular_nums: bool,
        max_width: f32,
    );
    fn delete_local_ref(&mut self, jtext: Self::JString);
    fn exception_pending(&mut self) -> bool;
    fn clear_exception(&mut self);
    fn read_out_array(&mut self, out: &mut [f32; 3]);
}

#[inline]
pub(crate) fn fallback_metrics(font_size: f32) -> Metrics {
    Metrics {
        width: 0.0,
        height: font_size * 1.25,
        baseline: font_size,
    }
}

/// Invoke `TextMeasurer.measure` through `ops`, clearing any pending Java exception and
/// returning deterministic fallback metrics without calling `GetFloatArrayRegion` when an
/// exception is pending.
#[allow(clippy::too_many_arguments)]
pub(crate) fn guarded_measure<O: MeasureOps>(
    ops: &mut O,
    text: &str,
    font_size: f32,
    font_weight: u16,
    font_family: u16,
    italic: bool,
    line_height: f32,
    tabular_nums: bool,
    max_width: f32,
) -> Metrics {
    let Some(jtext) = ops.new_string(text) else {
        if ops.exception_pending() {
            ops.clear_exception();
        }
        return fallback_metrics(font_size);
    };
    if ops.exception_pending() {
        ops.clear_exception();
        ops.delete_local_ref(jtext);
        return fallback_metrics(font_size);
    }
    ops.invoke_measure(
        &jtext,
        font_size,
        font_weight,
        font_family,
        italic,
        line_height,
        tabular_nums,
        max_width,
    );
    if ops.exception_pending() {
        ops.clear_exception();
        ops.delete_local_ref(jtext);
        return fallback_metrics(font_size);
    }
    ops.delete_local_ref(jtext);
    let mut out = [0.0f32; 3];
    ops.read_out_array(&mut out);
    if ops.exception_pending() {
        ops.clear_exception();
        return fallback_metrics(font_size);
    }
    Metrics {
        width: out[0],
        height: out[1],
        baseline: out[2],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct FakeOps {
        throw_on_new_string: bool,
        throw_on_invoke: bool,
        pending: bool,
        cleared: usize,
        deleted: usize,
        array_reads: usize,
        panic_on_array_read: bool,
        result: [f32; 3],
    }

    impl MeasureOps for FakeOps {
        type JString = u64;
        fn new_string(&mut self, _text: &str) -> Option<Self::JString> {
            if self.throw_on_new_string {
                self.pending = true;
                return None;
            }
            Some(42)
        }
        fn invoke_measure(
            &mut self,
            _jtext: &Self::JString,
            _font_size: f32,
            _font_weight: u16,
            _font_family: u16,
            _italic: bool,
            _line_height: f32,
            _tabular_nums: bool,
            _max_width: f32,
        ) {
            if self.throw_on_invoke {
                self.pending = true;
            }
        }
        fn delete_local_ref(&mut self, _jtext: Self::JString) {
            self.deleted += 1;
        }
        fn exception_pending(&mut self) -> bool {
            self.pending
        }
        fn clear_exception(&mut self) {
            self.cleared += 1;
            self.pending = false;
        }
        fn read_out_array(&mut self, out: &mut [f32; 3]) {
            assert!(
                !self.panic_on_array_read,
                "GetFloatArrayRegion must never be called while a JNI exception is pending"
            );
            self.array_reads += 1;
            *out = self.result;
        }
    }

    #[test]
    fn jni_measure_guard_clears_pending_exception_and_skips_array_read() {
        // 1. Java exception thrown inside `TextMeasurer.measure`: must clear exception,
        //    release local string ref, skip `GetFloatArrayRegion`, and return fallback metrics.
        let mut ops = FakeOps {
            throw_on_new_string: false,
            throw_on_invoke: true,
            pending: false,
            cleared: 0,
            deleted: 0,
            array_reads: 0,
            panic_on_array_read: true,
            result: [100.0, 20.0, 16.0],
        };
        let got = guarded_measure(&mut ops, "hello", 16.0, 400, 0, false, 0.0, false, 300.0);
        assert_eq!(got, fallback_metrics(16.0));
        assert_eq!(ops.cleared, 1);
        assert_eq!(ops.deleted, 1);
        assert_eq!(ops.array_reads, 0);
        assert!(!ops.pending);

        // 2. NewStringUTF OOM/null failure with pending exception clears cleanly.
        let mut oom_ops = FakeOps {
            throw_on_new_string: true,
            throw_on_invoke: false,
            pending: false,
            cleared: 0,
            deleted: 0,
            array_reads: 0,
            panic_on_array_read: true,
            result: [0.0; 3],
        };
        assert_eq!(
            guarded_measure(
                &mut oom_ops,
                "hello",
                12.0,
                400,
                0,
                false,
                0.0,
                false,
                300.0
            ),
            fallback_metrics(12.0)
        );
        assert_eq!(oom_ops.cleared, 1);
        assert_eq!(oom_ops.array_reads, 0);

        // 3. Normal non-throwing call reads the float array and returns measured metrics.
        let mut ok_ops = FakeOps {
            throw_on_new_string: false,
            throw_on_invoke: false,
            pending: false,
            cleared: 0,
            deleted: 0,
            array_reads: 0,
            panic_on_array_read: false,
            result: [88.5, 22.0, 17.5],
        };
        let measured =
            guarded_measure(&mut ok_ops, "hello", 16.0, 400, 0, false, 0.0, false, 300.0);
        assert_eq!(
            measured,
            Metrics {
                width: 88.5,
                height: 22.0,
                baseline: 17.5,
            }
        );
        assert_eq!(ok_ops.cleared, 0);
        assert_eq!(ok_ops.deleted, 1);
        assert_eq!(ok_ops.array_reads, 1);
    }

    #[test]
    fn hybrid_jni_uses_utf16_new_string_and_get_string_region_for_all_strings() {
        let jni_src = include_str!("jni.rs");
        assert!(
            !jni_src.contains("FN_NEW_STRING_UTF")
                && !jni_src.contains("FN_GET_STRING_UTF_CHARS")
                && !jni_src.contains("FN_RELEASE_STRING_UTF_CHARS")
                && !jni_src.contains("new_string_utf("),
            "android/hybrid/src/jni.rs must use UTF-16 NewString/GetStringRegion instead of NewStringUTF/GetStringUTFChars"
        );
        assert!(jni_src.contains("const FN_NEW_STRING: usize = 163;"));
        assert!(jni_src.contains("const FN_GET_STRING_REGION: usize = 220;"));
        assert!(jni_src.contains("unsafe fn new_jstring("));
        // Round-trip 4-byte supplementary scalars (emoji, math, CJK Ext B) and embedded NUL through UTF-16.
        for sample in [
            "Hello 🚀 world",
            "Math 𝕳 and CJK 𠀀",
            "with\0nul\0bytes",
            "",
        ] {
            let units: Vec<u16> = sample.encode_utf16().collect();
            assert_eq!(
                crate::fields::decode_utf16_strict(&units).as_deref(),
                Some(sample)
            );
        }
    }
}
