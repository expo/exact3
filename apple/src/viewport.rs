use super::*;

impl<E: Engine> SessionState<E> {
    #[doc(hidden)]
    pub fn record_resize_with_insets(&mut self, result: Result<Verdict, String>) -> i32 {
        match result.and_then(|verdict| match verdict {
            Verdict::Accepted => Ok(1),
            Verdict::Idle => Ok(0),
            verdict => Err(format!(
                "viewport update {verdict:?}; supply finite dimensions and insets and check viewport resources"
            )),
        }) {
            Ok(0) => 0,
            Ok(status) => {
                self.record(Ok(()));
                status
            }
            Err(error) => {
                self.record(Err(error));
                -1
            }
        }
    }
}

/// # Safety
/// The session is live and exclusive.
#[cfg_attr(any(not(feature = "captured-archive"), exact_apple_canvas), no_mangle)]
pub unsafe extern "C" fn exact_session_resize_with_insets(
    raw: *mut c_void,
    width: f32,
    height: f32,
    font: f32,
    insets: SafeAreaInsets,
) -> i32 {
    let s = &mut *raw.cast::<Session>();
    let viewport = Viewport {
        width,
        height,
        font,
    };
    let result = s
        .engine()
        .map(|e| e.engine.resize_with_insets(viewport, insets));
    s.record_resize_with_insets(result)
}

/// # Safety
/// The session is live and exclusive.
#[cfg_attr(any(not(feature = "captured-archive"), exact_apple_canvas), no_mangle)]
pub unsafe extern "C" fn exact_session_viewport_cover(raw: *mut c_void) -> bool {
    (*raw.cast::<Session>())
        .engine
        .as_ref()
        .is_some_and(|e| e.engine.viewport_cover())
}

/// # Safety
/// The session is live and exclusive.
#[cfg_attr(any(not(feature = "captured-archive"), exact_apple_canvas), no_mangle)]
pub unsafe extern "C" fn exact_session_viewport_layout_pass(raw: *mut c_void) -> u64 {
    (*raw.cast::<Session>())
        .engine()
        .map_or(0, |e| e.engine.viewport_layout_pass())
}

#[doc(hidden)]
#[macro_export]
macro_rules! viewport_entries {
    ($prefix:literal, $engine:ty) => {
        /// # Safety
        /// The session is live and exclusive.
        #[export_name = concat!($prefix, "resize_with_insets")]
        pub unsafe extern "C" fn exact_session_resize_with_insets(
            raw: *mut c_void,
            width: f32,
            height: f32,
            font: f32,
            insets: SafeAreaInsets,
        ) -> i32 {
            let s = &mut *raw.cast::<$crate::captured_session::Session<$engine>>();
            let viewport = Viewport {
                width,
                height,
                font,
            };
            let result = s
                .engine()
                .map(|e| e.engine.resize_with_insets(viewport, insets));
            s.record_resize_with_insets(result)
        }

        /// # Safety
        /// The session is live and exclusive.
        #[export_name = concat!($prefix, "viewport_cover")]
        pub unsafe extern "C" fn exact_session_viewport_cover(raw: *mut c_void) -> bool {
            (*raw.cast::<$crate::captured_session::Session<$engine>>())
                .engine()
                .is_ok_and(|e| e.engine.viewport_cover())
        }

        /// # Safety
        /// The session is live and exclusive.
        #[export_name = concat!($prefix, "viewport_layout_pass")]
        pub unsafe extern "C" fn exact_session_viewport_layout_pass(raw: *mut c_void) -> u64 {
            (*raw.cast::<$crate::captured_session::Session<$engine>>())
                .engine()
                .map_or(0, |e| e.engine.viewport_layout_pass())
        }
    };
}
