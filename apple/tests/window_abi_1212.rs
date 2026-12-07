//! Headless C-ABI verification for `ExactApp`, `exact_session_create_in_app`,
//! RAII `wake_drop`, `exact_app_find_window_by_target`, `exact_app_auth_epoch`,
//! and `exact_session_set_fold_geometry` (`LLP 1212.003` D1, W1).

use core::ffi::c_void;
use core::ptr;
use exact_apple_session::{
    exact_app_auth_epoch, exact_app_create, exact_app_destroy, exact_app_find_window_by_target,
    exact_session_create_in_app, exact_session_error, exact_session_free, exact_session_open,
    exact_session_set_dual_screen, exact_session_set_fold_geometry, exact_session_url,
};
use exact_scene::Metrics;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

unsafe extern "C" fn fixed_measure(
    _bytes: *const u8,
    len: usize,
    size: f32,
    width: f32,
    out: *mut Metrics,
) {
    let w = (len as f32 * size * 0.5).min(width);
    *out = Metrics::new(w, size * 1.2, size * 0.8);
}

struct WakeState {
    wakes: AtomicUsize,
    drops: Arc<AtomicUsize>,
}

unsafe extern "C" fn on_wake(ctx: *mut c_void) {
    let state = &*ctx.cast::<WakeState>();
    state.wakes.fetch_add(1, Ordering::SeqCst);
}

unsafe extern "C" fn on_wake_drop(ctx: *mut c_void) {
    let boxed = Box::from_raw(ctx.cast::<WakeState>());
    boxed.drops.fetch_add(1, Ordering::SeqCst);
}

fn hello_plan_bytes() -> Vec<u8> {
    let source =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../apps/hello/app.contract");
    contract::compile_path_mapped(&source)
        .expect("hello compiles")
        .0
        .encode()
}

#[test]
fn exact_app_c_abi_raii_wake_drop_runs_exactly_once_on_success_and_error_1212_003() {
    let plan = hello_plan_bytes();
    unsafe {
        let app = exact_app_create(plan.as_ptr(), plan.len());
        assert!(!app.is_null());
        assert_eq!(exact_app_auth_epoch(app), 0);
        assert_eq!(exact_app_auth_epoch(ptr::null_mut()), 0);
        assert_eq!(
            exact_app_find_window_by_target(app, b"exact:entity:missing".as_ptr(), 20),
            0
        );
        assert_eq!(
            exact_app_find_window_by_target(ptr::null_mut(), b"x".as_ptr(), 1),
            0
        );

        // 1. Error path (null app handle): wake_drop MUST still run exactly once (zero leak).
        let err_drops = Arc::new(AtomicUsize::new(0));
        let err_ctx = Box::into_raw(Box::new(WakeState {
            wakes: AtomicUsize::new(0),
            drops: err_drops.clone(),
        }))
        .cast::<c_void>();
        let bad = exact_session_create_in_app(
            ptr::null_mut(),
            1,
            true,
            false,
            390.0,
            844.0,
            16.0,
            Some(fixed_measure),
            ptr::null_mut(),
            ptr::null(),
            0,
            err_ctx,
            Some(on_wake),
            Some(on_wake_drop),
        );
        assert!(!bad.is_null());
        let mut err_len = 0usize;
        assert!(!exact_session_error(bad, &mut err_len).is_null());
        assert!(err_len > 0);
        assert_eq!(
            err_drops.load(Ordering::SeqCst),
            1,
            "error path must invoke wake_drop exactly once"
        );
        exact_session_free(bad);
        assert_eq!(err_drops.load(Ordering::SeqCst), 1);

        // 2. Success path: wake_drop must NOT run prematurely while session is live, and MUST
        // run exactly once when the session is freed.
        let ok_drops = Arc::new(AtomicUsize::new(0));
        let ok_ctx = Box::into_raw(Box::new(WakeState {
            wakes: AtomicUsize::new(0),
            drops: ok_drops.clone(),
        }))
        .cast::<c_void>();
        let session = exact_session_create_in_app(
            app,
            2,
            true,
            false,
            832.0,
            800.0,
            16.0,
            Some(fixed_measure),
            ptr::null_mut(),
            b"/".as_ptr(),
            1,
            ok_ctx,
            Some(on_wake),
            Some(on_wake_drop),
        );
        assert!(!session.is_null());
        let mut ok_err_len = 0usize;
        let ok_err_ptr = exact_session_error(session, &mut ok_err_len);
        assert_eq!(
            ok_err_len,
            0,
            "session creation in app must succeed, got: {}",
            String::from_utf8_lossy(core::slice::from_raw_parts(ok_err_ptr, ok_err_len))
        );
        assert_eq!(
            ok_drops.load(Ordering::SeqCst),
            0,
            "wake_drop must not run while session is live"
        );
        assert!(exact_session_open(session, b"/".as_ptr(), 1));
        let mut url_len = 0usize;
        let url_ptr = exact_session_url(session, &mut url_len);
        assert!(!url_ptr.is_null());
        assert_eq!(core::slice::from_raw_parts(url_ptr, url_len), b"/");

        // Foldable hinge and dual-screen delegate must not fault.
        exact_session_set_fold_geometry(session, true, 400, 32);
        exact_session_set_dual_screen(session, false);

        exact_session_free(session);
        assert_eq!(
            ok_drops.load(Ordering::SeqCst),
            1,
            "wake_drop must run exactly once on session teardown"
        );
        exact_app_destroy(app);
    }
}
