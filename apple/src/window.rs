//! Multi-window `ExactApp` lifecycle, `WindowIntent` drain, auth-fence synchronization,
//! and fenced `NavSnapshot` export/restore C ABI for Apple hosts (`LLP 1212.000` D1, D3, D4).
//!
//! Zero process-wide mutable state (`P12`): every `ExactApp` handle is heap-allocated
//! and owned by the host app instance; every `Session` owns its own reply/output buffers.

use crate::{read, Measure, PlatformMeasure, Session, StyledMeasure};
use core::{ffi::c_void, ptr, slice};
use exact_engine_api::{Engine, Viewport};

/// `Send + Sync` RAII guard wrapping a host C wake callback (`wake_ctx`, `wake_fn`, `wake_drop`)
/// stored inside `Arc<WindowWaker>` so `wake_drop` runs *exactly once* when the last clone
/// (including any in-flight `broadcast_fence` wake) drops (`LLP 1212.003` D1).
pub(crate) struct WakeBox {
    ctx: usize,
    #[cfg_attr(not(exact_core_product), allow(dead_code))]
    wake: Option<unsafe extern "C" fn(*mut c_void)>,
    drop_fn: Option<unsafe extern "C" fn(*mut c_void)>,
}

impl WakeBox {
    fn new(
        ctx: *mut c_void,
        wake: Option<unsafe extern "C" fn(*mut c_void)>,
        drop_fn: Option<unsafe extern "C" fn(*mut c_void)>,
    ) -> Self {
        Self {
            ctx: ctx as usize,
            wake,
            drop_fn,
        }
    }

    #[cfg(exact_core_product)]
    fn call(&self) {
        if let Some(f) = self.wake {
            unsafe { f(self.ctx as *mut c_void) };
        }
    }
}

impl Drop for WakeBox {
    fn drop(&mut self) {
        if let Some(d) = self.drop_fn {
            unsafe { d(self.ctx as *mut c_void) };
        }
    }
}

#[derive(Default)]
#[cfg_attr(not(exact_core_product), allow(dead_code))]
pub struct WindowIo {
    pub intent_url: String,
    pub intent_target: String,
    pub nav_bytes: Vec<u8>,
    #[cfg(not(exact_core_product))]
    pub(crate) wake_guard: Option<WakeBox>,
}

/// Shared CoreEngine-in-ExactApp builder used by both `apple::Session` and
/// `captured_session::Session<CoreEngine>` (`LLP 1212.003` D1/D2).
#[cfg(exact_core_product)]
#[allow(clippy::too_many_arguments)]
pub unsafe fn build_core_in_app(
    app_raw: *mut c_void,
    id: u64,
    primary: bool,
    rooted: bool,
    viewport: Viewport,
    measure: Option<Measure>,
    initial_url: *const u8,
    initial_url_len: usize,
    wake_ctx: *mut c_void,
    wake_fn: Option<unsafe extern "C" fn(*mut c_void)>,
    wake_drop: Option<unsafe extern "C" fn(*mut c_void)>,
) -> Result<(crate::CoreEngine, Option<String>), String> {
    let wake_box = WakeBox::new(wake_ctx, wake_fn, wake_drop);
    let initial = if initial_url.is_null() || initial_url_len == 0 {
        None
    } else {
        Some(read(initial_url, initial_url_len)?.to_owned())
    };
    if app_raw.is_null() {
        return Err("missing ExactApp handle".into());
    }
    let Some(m) = measure else {
        return Err("missing text measurer; supply the platform callback".into());
    };
    let handle = &*app_raw.cast::<AppHandle>();
    let mut engine = crate::exact_engine_selected::engine_in_app(
        handle.app.clone(),
        id,
        Box::new(PlatformMeasure(m)),
        viewport,
        crate::exact_engine_selected::COLUMN,
    )?;
    engine.set_rooted(rooted);
    engine.attach_app(handle.app.clone(), primary, move || wake_box.call());
    Ok((engine, initial))
}

/// Shared styled CoreEngine-in-ExactApp builder used by both `apple::Session` and
/// `captured_session::Session<CoreEngine>` (`LLP 1212.003` D1/D2).
#[cfg(exact_core_product)]
#[allow(clippy::too_many_arguments)]
pub unsafe fn build_core_styled_in_app(
    app_raw: *mut c_void,
    id: u64,
    primary: bool,
    rooted: bool,
    viewport: Viewport,
    measure: StyledMeasure,
    initial_url: *const u8,
    initial_url_len: usize,
    wake_ctx: *mut c_void,
    wake_fn: Option<unsafe extern "C" fn(*mut c_void)>,
    wake_drop: Option<unsafe extern "C" fn(*mut c_void)>,
) -> Result<(crate::CoreEngine, Option<String>), String> {
    let wake_box = WakeBox::new(wake_ctx, wake_fn, wake_drop);
    let initial = if initial_url.is_null() || initial_url_len == 0 {
        None
    } else {
        Some(read(initial_url, initial_url_len)?.to_owned())
    };
    if app_raw.is_null() {
        return Err("missing ExactApp handle".into());
    }
    let handle = &*app_raw.cast::<AppHandle>();
    let mut engine = crate::exact_engine_selected::engine_styled_in_app(
        handle.app.clone(),
        id,
        Box::new(crate::PlatformStyledMeasure(measure)),
        viewport,
        crate::exact_engine_selected::COLUMN,
    )?;
    engine.set_rooted(rooted);
    engine.attach_app(handle.app.clone(), primary, move || wake_box.call());
    Ok((engine, initial))
}

/// # Safety
/// `raw` is a live exclusive `Session` pointer; `bytes` is readable for `len`.
#[cfg_attr(any(not(feature = "captured-archive"), exact_apple_canvas), no_mangle)]
pub unsafe extern "C" fn exact_session_set_webpage_origin(
    raw: *mut c_void,
    bytes: *const u8,
    len: usize,
) {
    let s = &mut *raw.cast::<Session>();
    let origin = if bytes.is_null() || len == 0 {
        None
    } else {
        read(bytes, len).ok().map(str::to_owned)
    };
    #[cfg(exact_core_product)]
    if let Some(loaded) = s.engine.as_mut() {
        loaded.engine.set_webpage_origin(origin);
    }
    #[cfg(not(exact_core_product))]
    let _ = (s, origin);
}

/// # Safety
/// `raw` is a live exclusive `Session` pointer.
/// Delegates to `exact_session_set_fold_geometry(raw, dual_screen, 0, 0)` (normalizing to `hinge: None`).
#[cfg_attr(any(not(feature = "captured-archive"), exact_apple_canvas), no_mangle)]
pub unsafe extern "C" fn exact_session_set_dual_screen(raw: *mut c_void, dual_screen: bool) {
    exact_session_set_fold_geometry(raw, dual_screen, 0, 0);
}

/// # Safety
/// `raw` is a live exclusive `Session` pointer.
/// Configures dual-screen foldable posture and optional vertical hinge bounds (`LLP 1212.003` D1).
#[cfg_attr(any(not(feature = "captured-archive"), exact_apple_canvas), no_mangle)]
pub unsafe extern "C" fn exact_session_set_fold_geometry(
    raw: *mut c_void,
    dual_screen: bool,
    hinge_x: u32,
    hinge_w: u32,
) {
    let s = &mut *raw.cast::<Session>();
    #[cfg(exact_core_product)]
    if let Some(loaded) = s.engine.as_mut() {
        loaded
            .engine
            .set_fold_geometry(dual_screen, hinge_x, hinge_w);
    }
    #[cfg(not(exact_core_product))]
    let _ = (s, dual_screen, hinge_x, hinge_w);
}

/// # Safety
/// `raw` is a live exclusive `Session` pointer; `len` is writable.
/// Returns the canonical `targetContentIdentifier` borrowed until the next session output,
/// or null with `*len = 0` when the active route has no entity key.
#[cfg_attr(any(not(feature = "captured-archive"), exact_apple_canvas), no_mangle)]
pub unsafe extern "C" fn exact_session_target_id(raw: *mut c_void, len: *mut usize) -> *const u8 {
    let s = &mut *raw.cast::<Session>();
    #[cfg(exact_core_product)]
    let target = s
        .engine
        .as_ref()
        .and_then(|loaded| loaded.engine.target_content_identifier());
    #[cfg(not(exact_core_product))]
    let target: Option<String> = None;
    match target {
        Some(value) if !value.is_empty() => {
            s.output = value;
            *len = s.output.len();
            s.output.as_ptr()
        }
        _ => {
            *len = 0;
            ptr::null()
        }
    }
}

/// # Safety
/// `raw` is a live exclusive `Session` pointer.
/// Returns `true` if a cross-window auth-fence reset was applied to this session.
#[cfg_attr(any(not(feature = "captured-archive"), exact_apple_canvas), no_mangle)]
pub unsafe extern "C" fn exact_session_sync_auth_fence(raw: *mut c_void) -> bool {
    let s = &mut *raw.cast::<Session>();
    #[cfg(exact_core_product)]
    if let Some(loaded) = s.engine.as_mut() {
        return loaded.engine.sync_auth_fence();
    }
    #[cfg(not(exact_core_product))]
    let _ = s;
    false
}

/// # Safety
/// `raw` is a live exclusive `Session` pointer; out pointers are writable when non-null.
/// Drains one pending `WindowIntent`: returns `0` if empty, `1` for `Open`, `2` for `Close`.
#[cfg_attr(any(not(feature = "captured-archive"), exact_apple_canvas), no_mangle)]
pub unsafe extern "C" fn exact_session_take_window_intent(
    raw: *mut c_void,
    url_out: *mut *const u8,
    url_len_out: *mut usize,
    target_out: *mut *const u8,
    target_len_out: *mut usize,
    flag_out: *mut bool,
    epoch_out: *mut u64,
) -> u32 {
    let s = &mut *raw.cast::<Session>();
    if !url_out.is_null() {
        *url_out = ptr::null();
    }
    if !url_len_out.is_null() {
        *url_len_out = 0;
    }
    if !target_out.is_null() {
        *target_out = ptr::null();
    }
    if !target_len_out.is_null() {
        *target_len_out = 0;
    }
    if !flag_out.is_null() {
        *flag_out = false;
    }
    if !epoch_out.is_null() {
        *epoch_out = 0;
    }
    #[cfg(exact_core_product)]
    if let Some(loaded) = s.engine.as_mut() {
        if let Some(intent) = loaded.engine.pop_window_intent() {
            match intent {
                exact_engine_api::WindowIntent::Open {
                    url,
                    target_id,
                    reuse,
                    issued_epoch,
                } => {
                    s.window_io.intent_url = url;
                    s.window_io.intent_target = target_id.unwrap_or_default();
                    if !url_out.is_null() {
                        *url_out = s.window_io.intent_url.as_ptr();
                    }
                    if !url_len_out.is_null() {
                        *url_len_out = s.window_io.intent_url.len();
                    }
                    if !s.window_io.intent_target.is_empty() {
                        if !target_out.is_null() {
                            *target_out = s.window_io.intent_target.as_ptr();
                        }
                        if !target_len_out.is_null() {
                            *target_len_out = s.window_io.intent_target.len();
                        }
                    }
                    if !flag_out.is_null() {
                        *flag_out = reuse;
                    }
                    if !epoch_out.is_null() {
                        *epoch_out = issued_epoch;
                    }
                    return 1;
                }
                exact_engine_api::WindowIntent::Close {
                    force,
                    issued_epoch,
                } => {
                    if !flag_out.is_null() {
                        *flag_out = force;
                    }
                    if !epoch_out.is_null() {
                        *epoch_out = issued_epoch;
                    }
                    return 2;
                }
            }
        }
    }
    #[cfg(not(exact_core_product))]
    let _ = s;
    0
}

/// # Safety
/// `raw` is a live exclusive `Session` pointer; `len` is writable.
#[cfg_attr(any(not(feature = "captured-archive"), exact_apple_canvas), no_mangle)]
pub unsafe extern "C" fn exact_session_export_nav(raw: *mut c_void, len: *mut usize) -> *const u8 {
    let s = &mut *raw.cast::<Session>();
    #[cfg(exact_core_product)]
    let exported = s
        .engine
        .as_ref()
        .and_then(|loaded| loaded.engine.export_nav_snapshot());
    #[cfg(not(exact_core_product))]
    let exported: Option<Vec<u8>> = None;
    match exported {
        Some(bytes) if !bytes.is_empty() => {
            s.window_io.nav_bytes = bytes;
            *len = s.window_io.nav_bytes.len();
            s.window_io.nav_bytes.as_ptr()
        }
        _ => {
            *len = 0;
            ptr::null()
        }
    }
}

/// # Safety
/// `raw` is a live exclusive `Session` pointer; `bytes` is readable for `len`.
#[cfg_attr(any(not(feature = "captured-archive"), exact_apple_canvas), no_mangle)]
pub unsafe extern "C" fn exact_session_restore_nav(
    raw: *mut c_void,
    bytes: *const u8,
    len: usize,
) -> bool {
    let s = &mut *raw.cast::<Session>();
    if bytes.is_null() || len == 0 {
        return false;
    }
    let slice = slice::from_raw_parts(bytes, len);
    #[cfg(exact_core_product)]
    {
        let r = s
            .engine()
            .and_then(|loaded| loaded.engine.restore_nav_snapshot(slice));
        return s.record(r);
    }
    #[cfg(not(exact_core_product))]
    {
        let _ = (s, slice);
        false
    }
}

#[cfg(exact_core_product)]
struct AppHandle {
    app: alloc::sync::Arc<exact_core_engine::ExactApp>,
}

#[cfg(not(exact_core_product))]
struct AppHandle {
    plan_bytes: Vec<u8>,
}

/// # Safety
/// `bytes` is readable for `len`. Release with `exact_app_destroy`.
#[no_mangle]
pub unsafe extern "C" fn exact_app_create(bytes: *const u8, len: usize) -> *mut c_void {
    if bytes.is_null() || len == 0 {
        return ptr::null_mut();
    }
    let slice = slice::from_raw_parts(bytes, len);
    #[cfg(exact_core_product)]
    {
        let Ok(plan) = exact_plan::Plan::decode(slice) else {
            return ptr::null_mut();
        };
        let app = exact_core_engine::ExactApp::new(plan);
        Box::into_raw(Box::new(AppHandle { app })).cast()
    }
    #[cfg(not(exact_core_product))]
    {
        Box::into_raw(Box::new(AppHandle {
            plan_bytes: slice.to_vec(),
        }))
        .cast()
    }
}

/// # Safety
/// `raw` was returned by `exact_app_create` and is destroyed at most once.
#[no_mangle]
pub unsafe extern "C" fn exact_app_destroy(raw: *mut c_void) {
    if !raw.is_null() {
        drop(Box::from_raw(raw.cast::<AppHandle>()));
    }
}

/// # Safety
/// `raw` was returned by `exact_app_create`; `target_ptr` is readable for `target_len`.
/// Returns the matching live session ID, or `0` when no live window matches `target`.
#[no_mangle]
pub unsafe extern "C" fn exact_app_find_window_by_target(
    raw: *mut c_void,
    target_ptr: *const u8,
    target_len: usize,
) -> u64 {
    if raw.is_null() || target_ptr.is_null() || target_len == 0 {
        return 0;
    }
    let Ok(target) = read(target_ptr, target_len) else {
        return 0;
    };
    let handle = &*raw.cast::<AppHandle>();
    #[cfg(exact_core_product)]
    {
        handle.app.find_window_by_target(target).unwrap_or(0)
    }
    #[cfg(not(exact_core_product))]
    {
        let _ = (handle, target);
        0
    }
}

/// # Safety
/// `raw` was returned by `exact_app_create`. Returns the monotonic auth-fence epoch, or `0` if null.
#[no_mangle]
pub unsafe extern "C" fn exact_app_auth_epoch(raw: *mut c_void) -> u64 {
    if raw.is_null() {
        return 0;
    }
    let handle = &*raw.cast::<AppHandle>();
    #[cfg(exact_core_product)]
    {
        handle.app.auth_epoch()
    }
    #[cfg(not(exact_core_product))]
    {
        let _ = handle;
        0
    }
}

/// # Safety
/// `app_raw` was returned by `exact_app_create`; `links` is transferred once (matching
/// `exact_session_create`); `initial_url` (when non-null) is readable for `initial_url_len`;
/// `wake_drop(wake_ctx)` is invoked exactly once when the last `Arc<WindowWaker>` drops.
#[cfg_attr(any(not(feature = "captured-archive"), exact_apple_canvas), no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn exact_session_create_in_app(
    app_raw: *mut c_void,
    id: u64,
    primary: bool,
    rooted: bool,
    width: f32,
    height: f32,
    font: f32,
    measure: Option<Measure>,
    links: *mut c_void,
    initial_url: *const u8,
    initial_url_len: usize,
    wake_ctx: *mut c_void,
    wake_fn: Option<unsafe extern "C" fn(*mut c_void)>,
    wake_drop: Option<unsafe extern "C" fn(*mut c_void)>,
) -> *mut c_void {
    let wake_box = WakeBox::new(wake_ctx, wake_fn, wake_drop);
    #[cfg(not(exact_core_product))]
    let links = if links.is_null() {
        crate::links::Registry::core()
    } else {
        crate::links::Registry::take(links)
    };
    #[cfg(exact_core_product)]
    let _ = links;
    let url = if initial_url.is_null() || initial_url_len == 0 {
        Ok(None)
    } else {
        read(initial_url, initial_url_len).map(Some)
    };
    let result: Result<Session, String> = (|| {
        let initial = url?;
        if app_raw.is_null() {
            return Err("missing ExactApp handle".into());
        }
        let Some(m) = measure else {
            return Err("missing text measurer; supply the platform callback".into());
        };
        let handle = &*app_raw.cast::<AppHandle>();
        let viewport = Viewport {
            width,
            height,
            font,
        };
        #[cfg(exact_core_product)]
        {
            let mut engine = crate::exact_engine_selected::engine_in_app(
                handle.app.clone(),
                id,
                Box::new(PlatformMeasure(m)),
                viewport,
                crate::exact_engine_selected::COLUMN,
            )?;
            engine.set_rooted(rooted);
            engine.attach_app(handle.app.clone(), primary, move || wake_box.call());
            if let Some(u) = initial {
                use exact_engine_api::Engine;
                engine.open(u).map_err(|e| format!("{e:?}"))?;
            }
            Session::prepared::<false>(engine)
        }
        #[cfg(not(exact_core_product))]
        {
            let _ = (primary, rooted);
            let mut links = links;
            if initial.is_some() {
                links.open_at_creation = false;
            }
            let mut session = Session::boot_selected::<true>(
                &handle.plan_bytes,
                id,
                viewport,
                Box::new(PlatformMeasure(m)),
                links,
            )?;
            session.window_io.wake_guard = Some(wake_box);
            if let Some(u) = initial {
                session.engine()?.open(u).map_err(|e| format!("{e:?}"))?;
            }
            Ok(session)
        }
    })();
    Box::into_raw(Box::new(result.unwrap_or_else(Session::failed))).cast()
}

/// # Safety
/// `app_raw` was returned by `exact_app_create`; `links` is transferred once (matching
/// `exact_session_create_styled`); `initial_url` (when non-null) is readable for `initial_url_len`;
/// `wake_drop(wake_ctx)` is invoked exactly once when the last `Arc<WindowWaker>` drops.
#[cfg_attr(any(not(feature = "captured-archive"), exact_apple_canvas), no_mangle)]
#[allow(clippy::too_many_arguments)]
pub unsafe extern "C" fn exact_session_create_styled_in_app(
    app_raw: *mut c_void,
    id: u64,
    primary: bool,
    rooted: bool,
    width: f32,
    height: f32,
    font: f32,
    measure: StyledMeasure,
    links: *mut c_void,
    initial_url: *const u8,
    initial_url_len: usize,
    wake_ctx: *mut c_void,
    wake_fn: Option<unsafe extern "C" fn(*mut c_void)>,
    wake_drop: Option<unsafe extern "C" fn(*mut c_void)>,
) -> *mut c_void {
    let wake_box = WakeBox::new(wake_ctx, wake_fn, wake_drop);
    #[cfg(not(exact_core_product))]
    let links = if links.is_null() {
        crate::links::Registry::core()
    } else {
        crate::links::Registry::take(links)
    };
    #[cfg(exact_core_product)]
    let _ = links;
    let url = if initial_url.is_null() || initial_url_len == 0 {
        Ok(None)
    } else {
        read(initial_url, initial_url_len).map(Some)
    };
    let result: Result<Session, String> = (|| {
        let initial = url?;
        if app_raw.is_null() {
            return Err("missing ExactApp handle".into());
        }
        let handle = &*app_raw.cast::<AppHandle>();
        let viewport = Viewport {
            width,
            height,
            font,
        };
        #[cfg(exact_core_product)]
        {
            let mut engine = crate::exact_engine_selected::engine_styled_in_app(
                handle.app.clone(),
                id,
                Box::new(crate::PlatformStyledMeasure(measure)),
                viewport,
                crate::exact_engine_selected::COLUMN,
            )?;
            engine.set_rooted(rooted);
            engine.attach_app(handle.app.clone(), primary, move || wake_box.call());
            if let Some(u) = initial {
                use exact_engine_api::Engine;
                engine.open(u).map_err(|e| format!("{e:?}"))?;
            }
            Session::prepared::<false>(engine)
        }
        #[cfg(not(exact_core_product))]
        {
            let _ = (primary, rooted);
            let mut links = links;
            if initial.is_some() {
                links.open_at_creation = false;
            }
            let mut session = Session::boot_styled_selected::<true>(
                &handle.plan_bytes,
                id,
                viewport,
                Box::new(crate::PlatformStyledMeasure(measure)),
                links,
            )?;
            session.window_io.wake_guard = Some(wake_box);
            if let Some(u) = initial {
                session.engine()?.open(u).map_err(|e| format!("{e:?}"))?;
            }
            Ok(session)
        }
    })();
    Box::into_raw(Box::new(result.unwrap_or_else(Session::failed))).cast()
}

#[cfg(exact_apple_world)]
#[cfg_attr(any(not(feature = "captured-archive"), exact_apple_canvas), no_mangle)]
pub unsafe extern "C" fn exact_session_set_surface_record(
    raw: *mut c_void,
    name: *const u8,
    name_len: usize,
    json: *const u8,
    json_len: usize,
) -> bool {
    let s = &mut *raw.cast::<Session>();
    let Ok(name) = read(name, name_len) else {
        return false;
    };
    let json = if json.is_null() {
        None
    } else {
        let Ok(text) = read(json, json_len) else {
            return false;
        };
        Some(text)
    };
    #[cfg(exact_core_product)]
    if let Some(loaded) = s.engine.as_mut() {
        return loaded.engine.set_surface_record(name, json) == exact_engine_api::Verdict::Accepted;
    }
    #[cfg(not(exact_core_product))]
    let _ = (s, name, json);
    false
}

#[cfg(exact_apple_world)]
#[cfg_attr(any(not(feature = "captured-archive"), exact_apple_canvas), no_mangle)]
pub unsafe extern "C" fn exact_session_take_surface_message(
    raw: *mut c_void,
    target_out: *mut *const u8,
    target_len_out: *mut usize,
    text_out: *mut *const u8,
    text_len_out: *mut usize,
) -> bool {
    let s = &mut *raw.cast::<Session>();
    if !target_out.is_null() {
        *target_out = ptr::null();
    }
    if !target_len_out.is_null() {
        *target_len_out = 0;
    }
    if !text_out.is_null() {
        *text_out = ptr::null();
    }
    if !text_len_out.is_null() {
        *text_len_out = 0;
    }
    #[cfg(exact_core_product)]
    if let Some(loaded) = s.engine.as_mut() {
        if let Some(msg) = loaded.engine.pop_surface_message() {
            s.window_io.intent_target = msg.target;
            s.window_io.intent_url = msg.text;
            if !target_out.is_null() {
                *target_out = s.window_io.intent_target.as_ptr();
            }
            if !target_len_out.is_null() {
                *target_len_out = s.window_io.intent_target.len();
            }
            if !text_out.is_null() {
                *text_out = s.window_io.intent_url.as_ptr();
            }
            if !text_len_out.is_null() {
                *text_len_out = s.window_io.intent_url.len();
            }
            return true;
        }
    }
    #[cfg(not(exact_core_product))]
    let _ = s;
    false
}
