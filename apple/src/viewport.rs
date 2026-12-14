use super::*;

/// C-ABI mirror of settled outlet-local split column geometry (`LLP 1212.003` D1, `LLP 1245.000` S1).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ColumnRectC {
    pub column: u32,
    pub x_px: u32,
    pub width_px: u32,
    pub visible: bool,
}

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
/// The session is live and exclusive; `sample` is non-null and readable.
#[cfg_attr(any(not(feature = "captured-archive"), exact_apple_canvas), no_mangle)]
pub unsafe extern "C" fn exact_session_resize_with_sample(
    raw: *mut c_void,
    sample: *const ViewportSample,
) -> i32 {
    exact_session_resize_placed(raw, sample, 0.)
}

/// # Safety
/// The session is live and exclusive. The sample is readable for this call.
#[cfg_attr(any(not(feature = "captured-archive"), exact_apple_canvas), no_mangle)]
pub unsafe extern "C" fn exact_session_resize_placed(
    raw: *mut c_void,
    sample: *const ViewportSample,
    gap: f32,
) -> i32 {
    let s = &mut *raw.cast::<Session>();
    let result = if sample.is_null() {
        Err("viewport sample pointer must be non-null; pass a valid ExactViewportSample".into())
    } else {
        s.engine().map(|e| e.engine.resize_placed(*sample, gap))
    };
    s.record_resize_with_insets(result)
}

/// # Safety
/// The session is live and exclusive.
#[cfg_attr(any(not(feature = "captured-archive"), exact_apple_canvas), no_mangle)]
pub unsafe extern "C" fn exact_session_keyboard_settled(raw: *mut c_void, height: f32) -> i32 {
    let s = &mut *raw.cast::<Session>();
    let result = s.engine().map(|e| e.engine.keyboard_settled(height));
    s.record_resize_with_insets(result)
}

/// The scroll queries borrow the same current publication. Leave the caller's
/// output untouched when the node or the revision has expired.
#[macro_export]
#[doc(hidden)]
macro_rules! apple_scroll_query {
    ($attr:meta, $name:ident, $session:ty, $query:ident, $output:ty) => {
        /// # Safety
        /// The session is live and exclusive. A non-null output is writable.
        #[$attr]
        pub unsafe extern "C" fn $name(
            raw: *mut c_void,
            revision: u64,
            node: u32,
            out: *mut $output,
        ) -> bool {
            if raw.is_null() || out.is_null() {
                return false;
            }
            #[cfg(not(exact_apple_canvas))]
            {
                let session = &mut *raw.cast::<$session>();
                let Ok(loaded) = session.engine() else {
                    return false;
                };
                let Some(value) = loaded.engine.$query(revision, node) else {
                    return false;
                };
                out.write(value);
                true
            }
            #[cfg(exact_apple_canvas)]
            {
                let _ = (revision, node);
                false
            }
        }
    };
}

apple_scroll_query!(
    cfg_attr(
        any(not(feature = "captured-archive"), exact_apple_canvas),
        no_mangle
    ),
    exact_session_scroll_terms,
    Session,
    scroll_terms,
    ScrollTerms
);
apple_scroll_query!(
    cfg_attr(
        any(not(feature = "captured-archive"), exact_apple_canvas),
        no_mangle
    ),
    exact_session_scroll_padding,
    Session,
    scroll_padding,
    SafeAreaInsets
);
apple_scroll_query!(
    cfg_attr(
        any(not(feature = "captured-archive"), exact_apple_canvas),
        no_mangle
    ),
    exact_session_scroll_clearance,
    Session,
    scroll_clearance,
    ScrollClearance
);

/// Copy up to `cap` settled split column rectangles into `out` and return the number written
/// (`LLP 1245.000` S1). Returns `0` when `raw` is null, `out` is null, or `cap == 0`.
///
/// # Safety
/// `raw` is a live exclusive `Session` pointer; `out` is writable for `cap` elements when non-null.
#[cfg_attr(any(not(feature = "captured-archive"), exact_apple_canvas), no_mangle)]
pub unsafe extern "C" fn exact_session_column_rects(
    raw: *mut c_void,
    out: *mut ColumnRectC,
    cap: usize,
) -> usize {
    if raw.is_null() || out.is_null() || cap == 0 {
        return 0;
    }
    let s = &mut *raw.cast::<Session>();
    #[cfg(not(exact_core_no_std))]
    {
        let Ok(loaded) = s.engine() else {
            return 0;
        };
        let rects = loaded.engine.column_rects();
        let n = rects.len().min(cap);
        for (i, rect) in rects.into_iter().take(n).enumerate() {
            *out.add(i) = ColumnRectC {
                column: u32::from(rect.column),
                x_px: rect.x_px,
                width_px: rect.width_px,
                visible: rect.visible,
            };
        }
        n
    }
    #[cfg(exact_core_no_std)]
    {
        let _ = s;
        0
    }
}

/// # Safety
/// The session is live and exclusive.
#[cfg(exact_native)]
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
        /// The session is live and exclusive; `sample` is non-null and readable.
        #[export_name = concat!($prefix, "resize_with_sample")]
        pub unsafe extern "C" fn exact_session_resize_with_sample(
            raw: *mut c_void,
            sample: *const $crate::ViewportSample,
        ) -> i32 {
            exact_session_resize_placed(raw, sample, 0.)
        }

        /// # Safety
        /// The session is live and exclusive. The sample is readable for this call.
        #[export_name = concat!($prefix, "resize_placed")]
        pub unsafe extern "C" fn exact_session_resize_placed(
            raw: *mut c_void,
            sample: *const $crate::ViewportSample,
            gap: f32,
        ) -> i32 {
            let s = &mut *raw.cast::<$crate::captured_session::Session<$engine>>();
            let result = if sample.is_null() {
                Err(
                    "viewport sample pointer must be non-null; pass a valid ExactViewportSample"
                        .into(),
                )
            } else {
                s.engine().map(|e| e.engine.resize_placed(*sample, gap))
            };
            s.record_resize_with_insets(result)
        }

        /// # Safety
        /// The session is live and exclusive.
        #[export_name = concat!($prefix, "keyboard_settled")]
        pub unsafe extern "C" fn exact_session_keyboard_settled(
            raw: *mut c_void,
            height: f32,
        ) -> i32 {
            let s = &mut *raw.cast::<$crate::captured_session::Session<$engine>>();
            let result = s.engine().map(|e| e.engine.keyboard_settled(height));
            s.record_resize_with_insets(result)
        }

        $crate::apple_scroll_query!(
            export_name = concat!($prefix, "scroll_terms"),
            exact_session_scroll_terms,
            $crate::captured_session::Session<$engine>,
            scroll_terms,
            $crate::ScrollTerms
        );
        $crate::apple_scroll_query!(
            export_name = concat!($prefix, "scroll_padding"),
            exact_session_scroll_padding,
            $crate::captured_session::Session<$engine>,
            scroll_padding,
            SafeAreaInsets
        );
        $crate::apple_scroll_query!(
            export_name = concat!($prefix, "scroll_clearance"),
            exact_session_scroll_clearance,
            $crate::captured_session::Session<$engine>,
            scroll_clearance,
            $crate::ScrollClearance
        );

        /// # Safety
        /// `raw` is a live exclusive session pointer; `out` is writable for `cap` elements.
        #[export_name = concat!($prefix, "column_rects")]
        pub unsafe extern "C" fn exact_session_column_rects(
            raw: *mut c_void,
            out: *mut $crate::ColumnRectC,
            cap: usize,
        ) -> usize {
            if raw.is_null() || out.is_null() || cap == 0 {
                return 0;
            }
            let s = &mut *raw.cast::<$crate::captured_session::Session<$engine>>();
            let Ok(loaded) = s.engine() else {
                return 0;
            };
            let rects = loaded.engine.column_rects();
            let n = rects.len().min(cap);
            for (i, rect) in rects.into_iter().take(n).enumerate() {
                *out.add(i) = $crate::ColumnRectC {
                    column: u32::from(rect.column),
                    x_px: rect.x_px,
                    width_px: rect.width_px,
                    visible: rect.visible,
                };
            }
            n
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
