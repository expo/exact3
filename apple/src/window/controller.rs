use super::{c_void, Session};

#[macro_export]
macro_rules! controller_entry {
    ($session:ty, $export:meta, $regions:meta) => {
        /// # Safety
        /// The session is live and exclusive. Non-null inputs are readable during this call.
        #[$export]
        pub unsafe extern "C" fn exact_session_update_controller(
            raw: *mut c_void,
            owner: $crate::ContentOwnerId,
            sample: *const $crate::OwnerSample,
            left: f32,
            right: f32,
            keyboard: *const f32,
        ) -> i32 {
            exact_session_update_controller_regions(
                raw,
                owner,
                sample,
                left,
                right,
                keyboard,
                ::core::ptr::null(),
            )
        }

        /// # Safety
        /// The session is live and exclusive. Non-null inputs are readable during this call.
        #[$regions]
        pub unsafe extern "C" fn exact_session_update_controller_regions(
            raw: *mut c_void,
            owner: $crate::ContentOwnerId,
            sample: *const $crate::OwnerSample,
            left: f32,
            right: f32,
            keyboard: *const f32,
            regions: *const $crate::LayoutRegions,
        ) -> i32 {
            #[cfg(not(exact_apple_canvas))]
            {
                let s = &mut *raw.cast::<$session>();
                let Some(&report) = sample.as_ref() else {
                    return -1;
                };
                let result = s.engine().map(|loaded| {
                    loaded.engine.update_controller_regions(
                        owner,
                        report,
                        keyboard.as_ref().copied(),
                        [left, right],
                        regions.as_ref().copied().unwrap_or_default(),
                    )
                });
                s.record_resize_with_insets(result)
            }
            #[cfg(exact_apple_canvas)]
            {
                let _ = (raw, owner, sample, left, right, keyboard, regions);
                -1
            }
        }
    };
}

controller_entry!(
    Session,
    cfg_attr(
        any(not(feature = "captured-archive"), exact_apple_canvas),
        no_mangle
    ),
    cfg_attr(
        any(not(feature = "captured-archive"), exact_apple_canvas),
        no_mangle
    )
);
