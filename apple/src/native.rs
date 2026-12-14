//! Optional typed native input; no platform call waits for the engine.
use super::*;
use exact_scene::{NativeDecision, NativeEvent};

#[doc(hidden)]
#[macro_export]
macro_rules! native_input_installers {
    ($prefix:literal, $session:ty, $($name:ident),+ $(,)?) => {$(
        #[export_name = concat!($prefix, stringify!($name))]
        unsafe extern "C" fn $name(raw: *mut ::core::ffi::c_void) -> bool {
            let session = &mut *raw.cast::<$session>();
            let result = session.engine().map(|loaded| loaded.engine.$name());
            session.record(result)
        }
    )+};
}

/// # Safety
/// Value contains len readable UTF-8 bytes.
#[doc(hidden)]
pub unsafe fn native_input(
    target: Target,
    kind: u32,
    request: u64,
    value: *const u8,
    len: usize,
    key_bound: Option<fn(NativeEvent, usize) -> Result<(), &'static str>>,
) -> Result<Event, String> {
    let kind = NativeEvent::of(kind).ok_or("unknown native event; regenerate the scene table")?;
    if let Some(check) = key_bound {
        check(kind, len)?;
    }
    let value = if len == 0 {
        String::new()
    } else {
        super::read(value, len)?.into()
    };
    Ok(Event::Native {
        target,
        kind,
        request,
        value,
    })
}

/// # Safety
/// Session and target are live; value contains len readable UTF-8 bytes.
#[cfg(not(exact_canvas_field_events))]
#[cfg_attr(any(not(feature = "captured-archive"), exact_apple_canvas), no_mangle)]
pub unsafe extern "C" fn exact_session_native(
    raw: *mut c_void,
    target: *const Target,
    kind: u32,
    request: u64,
    value: *const u8,
    len: usize,
) -> bool {
    let s = &mut *raw.cast::<Session>();
    let result = s.engine().and_then(|engine| {
        let input = native_input(
            *target,
            kind,
            request,
            value,
            len,
            engine.engine.key_payload_bound(),
        )?;
        match engine.post(input) {
            Verdict::Queued => Ok(()),
            v => Err(format!("native input {v:?}; inspect the event record")),
        }
    });
    s.record(result)
}

/// # Safety
/// Session is live; output is writable for one typed decision.
#[cfg_attr(any(not(feature = "captured-archive"), exact_apple_canvas), no_mangle)]
pub unsafe extern "C" fn exact_session_native_decision(
    raw: *mut c_void,
    out: *mut NativeDecision,
) -> bool {
    let s = &mut *raw.cast::<Session>();
    match s.engine() {
        Ok(e) => {
            *out = e.engine.native_decision();
            true
        }
        Err(_) => false,
    }
}

#[doc(hidden)]
#[macro_export]
macro_rules! native_entries {
    ($prefix:literal, $engine:ty) => {
        use exact_scene::NativeDecision;

        /// # Safety
        /// Session is exclusive. The target and identity are live and value is readable for len.
        #[export_name = concat!($prefix, "native")]
        pub unsafe extern "C" fn exact_session_native(
            raw: *mut c_void,
            target: *const Target,
            identity: *const ShownIdentity,
            kind: u32,
            request: u64,
            value: *const u8,
            len: usize,
            queued: *mut bool,
        ) -> bool {
            let s = &mut *raw.cast::<$crate::captured_session::Session<$engine>>();
            *queued = false;
            let target = *target;
            let verdict = s.engine().and_then(|loaded| {
                let input = $crate::captured_session::native_input(
                    target,
                    kind,
                    request,
                    value,
                    len,
                    loaded.engine.key_payload_bound(),
                )?;
                Ok(loaded
                    .engine
                    .post_shown(*identity, target.revision, target.generation, input))
            });
            match verdict {
                Ok(Verdict::Queued) => {
                    *queued = true;
                    true
                }
                Ok(Verdict::WrongSession | Verdict::StaleGeneration) => true,
                Ok(v) => s.record(Err(format!("native input {v:?}; inspect the event record"))),
                Err(error) => s.record(Err(error)),
            }
        }

        /// # Safety
        /// Session is live; output is writable for one typed decision.
        #[export_name = concat!($prefix, "native_decision")]
        pub unsafe extern "C" fn exact_session_native_decision(
            raw: *mut c_void,
            out: *mut NativeDecision,
        ) -> bool {
            let s = &mut *raw.cast::<$crate::captured_session::Session<$engine>>();
            match s.engine() {
                Ok(e) => {
                    *out = e.engine.native_decision();
                    true
                }
                Err(_) => false,
            }
        }
    };
}

/// A one-based document id authorizes the shown frame's initial local load. Zero cancels.
/// # Safety
/// Session is exclusive and target points to a readable scene target.
#[cfg(all(exact_host_appkit, not(exact_core_no_std)))]
#[no_mangle]
pub unsafe extern "C" fn exact_session_webview_policy(
    raw: *mut c_void,
    session: u64,
    target: *const Target,
) -> u32 {
    let s = &*raw.cast::<Session>();
    s.engine
        .as_ref()
        .and_then(|loaded| loaded.engine.webview_policy(session, *target))
        .unwrap_or(0)
}

/// # Safety
/// Session is exclusive and target points to a readable scene target.
#[cfg(all(exact_host_appkit, not(exact_core_no_std)))]
#[no_mangle]
pub unsafe extern "C" fn exact_session_webview_sizes(
    raw: *mut c_void,
    session: u64,
    target: *const Target,
    document: u32,
    width: f32,
    height: f32,
) -> bool {
    let s = &mut *raw.cast::<Session>();
    s.engine().is_ok_and(|loaded| {
        loaded
            .engine
            .webview_size(session, *target, document, width, height)
    })
}
