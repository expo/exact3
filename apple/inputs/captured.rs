//! Direct UIKit publications borrow a construction token from their selected engine.
use exact_apple_session::captured_session::{read, Session};
#[cfg(not(any(exact_apple_canvas, exact_core_product)))]
use exact_apple_session::links::Registry;
use exact_apple_session::SessionLoader;
#[cfg(not(exact_apple_canvas))]
use exact_apple_session::{Measure, PlatformMeasure, PlatformStyledMeasure, StyledMeasure};
use exact_engine_api::*;
#[cfg(not(any(exact_apple_canvas, exact_core_product)))]
use exact_engine_interim::SelectedLinks;
#[cfg(not(exact_core_product))]
use exact_engine_interim::{Answering, Calling};
use exact_loader::Exchange;
use exact_scene::Target;
use serde_json::json;
use std::{ffi::c_void, ptr, slice};

#[cfg(all(not(exact_core_product), not(exact_app_calls)))]
pub type SelectedSource<const CLOCK: bool, const SHOWN: bool> =
    exact_engine_interim::CapturedInputs<CLOCK, SHOWN>;
#[cfg(all(not(exact_core_product), exact_app_calls))]
pub type SelectedSource<const CLOCK: bool, const SHOWN: bool> =
    exact_engine_interim::CapturedAppSources<CLOCK, SHOWN>;
#[cfg(not(exact_core_product))]
pub type Selected<const CLOCK: bool, const SHOWN: bool> = Calling<SelectedSource<CLOCK, SHOWN>>;
#[cfg(exact_core_product)]
pub type Selected<const CLOCK: bool, const SHOWN: bool> = exact_apple_session::CoreEngine;
pub type Now = unsafe extern "C" fn() -> f64;

#[cfg(not(exact_core_product))]
type Source = SelectedSource<{ !cfg!(feature = "shown-archive") }, true>;
#[cfg(not(any(exact_apple_canvas, exact_core_product)))]
pub type ArchiveRegistry = Registry<Source>;
#[cfg(all(exact_apple_canvas, not(exact_core_product)))]
pub type ArchiveRegistry = exact_apple_session::links::FixedRegistry;

/// # Safety
/// Transfer the returned registry once to the captured constructor.
#[cfg(not(any(exact_apple_canvas, exact_core_product)))]
#[no_mangle]
pub unsafe extern "C" fn exact_links_create() -> *mut c_void {
    ArchiveRegistry::core().into_raw()
}

/// # Safety
/// Transfer the returned registry once to the session constructor and open its URL.
#[cfg(not(any(exact_apple_canvas, exact_core_product)))]
#[no_mangle]
pub unsafe extern "C" fn exact_links_create_deferred() -> *mut c_void {
    let mut links = ArchiveRegistry::core();
    links.open_at_creation = false;
    links.into_raw()
}

/// # Safety
/// Selection belongs to this captured archive and is live and exclusive.
#[cfg(not(any(exact_apple_canvas, exact_core_product)))]
#[no_mangle]
pub unsafe extern "C" fn exact_links_lists(raw: *mut c_void) {
    (*raw.cast::<ArchiveRegistry>()).select_lists();
}

/// # Safety
/// Selection belongs to this captured archive and is live and exclusive.
#[cfg(not(any(exact_apple_canvas, exact_core_product)))]
#[no_mangle]
pub unsafe extern "C" fn exact_links_list_seek(raw: *mut c_void) {
    (*raw.cast::<ArchiveRegistry>()).select_seek();
}

#[cfg(not(exact_apple_canvas))]
fn create<E: Engine>(engine: Result<E, String>, open: bool) -> *mut c_void {
    let session = engine
        .and_then(|engine| Session::prepare(engine, open))
        .unwrap_or_else(Session::failed);
    Box::into_raw(Box::new(session)).cast()
}

#[cfg(not(any(exact_apple_canvas, exact_core_product)))]
unsafe fn engine_from_plan<S: Answering, E>(
    (bytes, len): (*const u8, usize),
    links: *mut c_void,
    construct: impl FnOnce(&[u8], SelectedLinks<S>) -> Result<E, String>,
) -> Result<E, String> {
    let links = Registry::<S>::take(links).selected();
    if bytes.is_null() || len == 0 {
        Err("empty plan; embed a compiled plan".into())
    } else {
        construct(slice::from_raw_parts(bytes, len), links)
    }
}

/// # Safety
/// Plan bytes and callback are live. Links transfers exactly once.
#[cfg(not(any(exact_apple_canvas, exact_core_product)))]
pub unsafe fn unstyled_engine<S: Answering, const SCROLL: bool>(
    plan: (*const u8, usize),
    id: u64,
    viewport: Viewport,
    measure: Option<Measure>,
    links: *mut c_void,
) -> Result<Calling<S>, String> {
    engine_from_plan(plan, links, |bytes, links| {
        let measure = measure.ok_or("missing text measurer; supply the platform callback")?;
        Calling::from_plan_selected::<SCROLL>(
            bytes,
            id,
            Box::new(PlatformMeasure(measure)),
            viewport,
            links,
        )
        .map(|mut engine| {
            engine.set_row_reuse(true);
            engine
        })
    })
}

/// # Safety
/// Plan bytes and callback are live. Links transfers exactly once.
#[cfg(not(any(exact_apple_canvas, exact_core_product)))]
pub unsafe fn styled_engine<S: Answering, const SCROLL: bool>(
    plan: (*const u8, usize),
    id: u64,
    viewport: Viewport,
    measure: StyledMeasure,
    links: *mut c_void,
) -> Result<Calling<S>, String> {
    engine_from_plan(plan, links, |bytes, links| {
        Calling::from_styled_plan_selected::<SCROLL>(
            bytes,
            id,
            Box::new(PlatformStyledMeasure(measure)),
            viewport,
            links,
        )
        .map(|mut engine| {
            engine.set_row_reuse(true);
            engine
        })
    })
}

/// # Safety
/// Plan bytes and callback are live.
#[cfg(exact_core_product)]
unsafe fn core_unstyled_engine(
    (bytes, len): (*const u8, usize),
    id: u64,
    viewport: Viewport,
    measure: Option<Measure>,
) -> Result<exact_apple_session::CoreEngine, String> {
    if bytes.is_null() || len == 0 {
        return Err("empty plan; embed a compiled plan".into());
    }
    let measure = measure.ok_or("missing text measurer; supply the platform callback")?;
    exact_apple_session::core_engine(
        slice::from_raw_parts(bytes, len),
        id,
        Box::new(PlatformMeasure(measure)),
        viewport,
    )
}

/// # Safety
/// Plan bytes and callback are live.
#[cfg(exact_core_product)]
unsafe fn core_styled_engine(
    (bytes, len): (*const u8, usize),
    id: u64,
    viewport: Viewport,
    measure: StyledMeasure,
) -> Result<exact_apple_session::CoreEngine, String> {
    if bytes.is_null() || len == 0 {
        return Err("empty plan; embed a compiled plan".into());
    }
    exact_apple_session::core_styled_engine(
        slice::from_raw_parts(bytes, len),
        id,
        Box::new(PlatformStyledMeasure(measure)),
        viewport,
    )
}

pub fn capture_shown<E: ShownInputs>(session: &mut Session<E>) -> *mut ShownIdentity {
    session.engine().map_or(ptr::null_mut(), |e| {
        Box::into_raw(Box::new(e.engine.shown_identity()))
    })
}

fn post_shown<E: ShownInputs>(
    session: &mut Session<E>,
    target: Target,
    shown: ShownIdentity,
    input: impl Into<ShownInput>,
    queued: &mut bool,
) -> bool {
    *queued = false;
    let result = session.engine().map(|e| {
        e.engine
            .post_shown(shown, target.revision, target.generation, input)
    });
    match result {
        Ok(Verdict::Queued) => {
            *queued = true;
            session.record(Ok(()))
        }
        Ok(Verdict::WrongSession | Verdict::StaleGeneration) => true,
        Ok(v) => session.record(Err(format!(
            "post shown {v:?}; check the displayed target and queue"
        ))),
        Err(error) => session.record(Err(error)),
    }
}

pub fn lend<E: Deadlines>(session: &mut Session<E>, now: Now) -> bool {
    let result = session.engine().and_then(|e| {
        match e.engine.live_clock(Box::new(move || unsafe { now() })) {
            Verdict::Accepted => Ok(()),
            v => Err(format!(
                "live clock {v:?}; select a live clock when building the session"
            )),
        }
    });
    session.record(result)
}

pub fn deadline<E: Deadlines>(
    session: &mut Session<E>,
    now: f64,
    when: &mut f64,
    leeway: &mut f64,
) -> *mut ArmedDeadline {
    let Some(arm) = session
        .engine()
        .ok()
        .and_then(|e| e.engine.armed_deadline())
    else {
        return ptr::null_mut();
    };
    (*when, *leeway) =
        crate::entries::arm(Some(arm.time), now).expect("an armed deadline has timing");
    Box::into_raw(Box::new(arm))
}

pub fn run_captured<E: Engine>(
    session: &mut Session<E>,
    run: impl FnOnce(&mut SessionLoader<E>) -> Verdict,
) -> Result<(Verdict, bool), String> {
    let settle = session.settler();
    Ok(run_recorded(session.engine()?, settle, run))
}

pub fn run_recorded<E: Engine>(
    loaded: &mut SessionLoader<E>,
    settle: impl FnOnce(&mut SessionLoader<E>),
    run: impl FnOnce(&mut SessionLoader<E>) -> Verdict,
) -> (Verdict, bool) {
    let before = loaded.engine.next_turn_index();
    let verdict = run(loaded);
    let recorded = loaded.engine.next_turn_index() != before;
    if recorded {
        settle(loaded);
    }
    (verdict, recorded)
}

/// Handle one queued clock or shown input at a time, leaving settlement to the session.
pub fn drain<E: Engine>(session: &mut Session<E>, ran: &mut bool) -> Result<(), String> {
    loop {
        let (verdict, recorded) = run_captured(session, Engine::run)?;
        *ran |= recorded;
        match verdict {
            Verdict::Idle => return Ok(()),
            Verdict::Accepted
            | Verdict::Dropped
            | Verdict::WrongSession
            | Verdict::StaleGeneration
            | Verdict::OwnerGone => {}
            v => return Err(format!("turn {v:?}; inspect the engine record")),
        }
    }
}

pub fn run_wake<E: Engine + Deadlines>(
    session: &mut Session<E>,
    arm: ArmedDeadline,
    now: f64,
    ran: &mut bool,
) -> bool {
    let result = (|| {
        let verdict = session.engine()?.engine.post_deadline(arm, now);
        let verdict = if verdict == Verdict::Queued {
            let (verdict, recorded) = run_captured(session, Engine::run)?;
            *ran |= recorded;
            verdict
        } else {
            verdict
        };
        match verdict {
            Verdict::Accepted => Ok(true),
            Verdict::WrongSession | Verdict::StaleGeneration | Verdict::OwnerGone => Ok(false),
            v => Err(format!("wake {v:?}; inspect the clock input and queue")),
        }
    })();
    match result {
        Ok(false) => true,
        Ok(true) => session.record(Ok(())),
        Err(error) => session.record(Err(error)),
    }
}

/// Both tokens own a copy of the authority. The native source keeps its original token.
///
/// # Safety
/// Both pointers must refer to live arms returned by the deadline query and remain readable during the comparison.
#[cfg(not(feature = "shown-archive"))]
#[no_mangle]
pub unsafe extern "C" fn exact_armed_deadline_same(
    first: *const ArmedDeadline,
    second: *const ArmedDeadline,
) -> bool {
    (*first).construction == (*second).construction && (*first).owner == (*second).owner
}

/// # Safety
/// The pointer is an unfreed arm from the deadline query, or null when it returned no arm.
#[cfg(not(feature = "shown-archive"))]
#[no_mangle]
pub unsafe extern "C" fn exact_armed_deadline_release(raw: *mut ArmedDeadline) {
    if !raw.is_null() {
        drop(Box::from_raw(raw));
    }
}

/// # Safety
/// Pass an owned, non-null pointer returned by a shown-identity query exactly once, after all borrows have ended.
#[no_mangle]
pub unsafe extern "C" fn exact_shown_identity_release(raw: *mut ShownIdentity) {
    drop(Box::from_raw(raw));
}

/// # Safety
/// Both identities are owned by live publications for the duration of this call.
#[cfg(exact_native)]
#[no_mangle]
pub unsafe extern "C" fn exact_shown_identity_same(
    first: *const ShownIdentity,
    second: *const ShownIdentity,
) -> bool {
    *first == *second
}

#[cfg(all(exact_native, not(exact_core_product)))]
pub fn live_alert_target<S: Answering>(engine: &Calling<S>, target: Target) -> bool {
    engine
        .image_read(|kernel, _, _| {
            kernel
                .node(target.node)
                .is_some_and(|node| node.key.generation == target.generation)
        })
        .unwrap_or(false)
}

#[cfg(all(exact_native, exact_core_product))]
pub fn live_alert_target(engine: &exact_apple_session::CoreEngine, target: Target) -> bool {
    engine.live_alert_target(target)
}

#[cfg(not(any(exact_apple_canvas, exact_core_product)))]
macro_rules! constructors {
    ($prefix:literal, $($name:ident: $suffix:literal, $factory:ident, $measure:ty, $scroll:literal $(, $select:path)?);+ $(;)?) => {
        $(
            /// # Safety
            /// Nonempty plan bytes must be readable for `len` bytes during this call, and a supplied
            /// measurement callback must remain callable on the session thread until the session is freed.
            /// Transfer an owned registry from this archive exactly once.
            #[export_name = concat!($prefix, $suffix)]
            pub unsafe extern "C" fn $name(
                bytes: *const u8,
                len: usize,
                id: u64,
                width: f32,
                height: f32,
                font: f32,
                measure: $measure,
                links: *mut c_void,
            ) -> *mut c_void {
                let open = (*links.cast::<Registry<Source>>()).open_at_creation;
                create($factory::<Source, $scroll>(
                    (bytes, len), id, Viewport { width, height, font }, measure, links,
                )$(.and_then($select))?, open)
            }
        )+
    };
}

#[cfg(exact_core_product)]
macro_rules! core_constructors {
    ($prefix:literal, $($name:ident: $suffix:literal, $factory:ident, $measure:ty $(, $select:path)?);+ $(;)?) => {
        $(
            /// # Safety
            /// Nonempty plan bytes must be readable for `len` bytes during this call, and a supplied
            /// measurement callback must remain callable on the session thread until the session is freed.
            #[export_name = concat!($prefix, $suffix)]
            pub unsafe extern "C" fn $name(
                bytes: *const u8,
                len: usize,
                id: u64,
                width: f32,
                height: f32,
                font: f32,
                measure: $measure,
                links: *mut c_void,
            ) -> *mut c_void {
                let open = links.is_null();
                create($factory((bytes, len), id, Viewport { width, height, font }, measure)$(.and_then($select))?, open)
            }
        )+
    };
}

macro_rules! shown_entries {
    ($prefix:literal, $e:ty) => {
        #[cfg(exact_native)]
        #[export_name = concat!($prefix, "alert_target")]
        unsafe extern "C" fn alert_target(raw: *mut c_void, target: *const Target) -> bool {
            (&mut *raw.cast::<Session<$e>>()).engine().is_ok_and(|e| live_alert_target(&e.engine, *target))
        }

        #[export_name = concat!($prefix, "run_shown")]
        pub(crate) unsafe extern "C" fn run_shown(raw: *mut c_void, ran: *mut bool) -> bool {
            let session = &mut *raw.cast::<Session<$e>>();
            *ran = false;
            match run_captured(session, Engine::run) {
                Ok((Verdict::Dropped | Verdict::WrongSession | Verdict::StaleGeneration, _)) => true,
                Ok((verdict, recorded)) => {
                    *ran = recorded;
                    session.record(match verdict {
                        Verdict::Accepted | Verdict::Idle => Ok(()),
                        v => Err(format!("turn {v:?}; inspect the engine record")),
                    })
                }
                Err(error) => session.record(Err(error)),
            }
        }

        #[export_name = concat!($prefix, "shown_identity")]
        unsafe extern "C" fn shown_identity(raw: *mut c_void) -> *mut ShownIdentity {
            capture_shown(&mut *raw.cast::<Session<$e>>())
        }

        #[export_name = concat!($prefix, "press")]
        unsafe extern "C" fn press(raw: *mut c_void, target: *const Target, identity: *const ShownIdentity, queued: *mut bool) -> bool {
            post_shown(&mut *raw.cast::<Session<$e>>(), *target, *identity, Event::Press { node: (*target).node }, &mut *queued)
        }

        #[export_name = concat!($prefix, "text")]
        pub(crate) unsafe extern "C" fn text(raw: *mut c_void, target: *const Target, identity: *const ShownIdentity, bytes: *const u8, len: usize, queued: *mut bool) -> bool {
            let session = &mut *raw.cast::<Session<$e>>();
            *queued = false;
            match read(bytes, len) {
                Ok(value) => post_shown(session, *target, *identity, Event::Text { node: (*target).node, text: value.into() }, &mut *queued),
                Err(error) => session.record(Err(error)),
            }
        }
    }
}

#[cfg(not(feature = "shown-archive"))]
macro_rules! clock_entries {
    ($prefix:literal, $shown:literal) => {
        #[export_name = concat!($prefix, "live_clock")]
        unsafe extern "C" fn live(raw: *mut c_void, now: Now) -> bool {
            lend(&mut *raw.cast::<Session<Selected<true, $shown>>>(), now)
        }

        /// # Safety
        /// Call on the owning thread with a live, exclusive session of this constructor family.
        /// The three output pointers must be aligned, writable and disjoint from one another and the session.
        #[export_name = concat!($prefix, "deadline")]
        pub unsafe extern "C" fn read_deadline(
            raw: *mut c_void,
            now: f64,
            at: *mut f64,
            leeway: *mut f64,
            arm: *mut *mut ArmedDeadline,
        ) -> bool {
            *arm = deadline(
                &mut *raw.cast::<Session<Selected<true, $shown>>>(),
                now,
                &mut *at,
                &mut *leeway,
            );
            !(*arm).is_null()
        }

        /// # Safety
        /// Call on the owning thread with a live, exclusive session of this constructor family.
        /// The queried arm must remain readable and `ran` must be writable without aliasing it or the session.
        #[export_name = concat!($prefix, "wake")]
        pub unsafe extern "C" fn fire(
            raw: *mut c_void,
            arm: *const ArmedDeadline,
            now: f64,
            ran: *mut bool,
        ) -> bool {
            let session = &mut *raw.cast::<Session<Selected<true, $shown>>>();
            *ran = false;
            match drain(session, &mut *ran) {
                Ok(()) => run_wake(session, *arm, now, &mut *ran),
                Err(error) => session.record(Err(error)),
            }
        }
    };
}

macro_rules! host_entries {
    ($prefix:literal, $e:ty) => {
        /// # Safety
        /// Call on the owning thread with a live, exclusive session of this constructor family
        /// and a readable, aligned target record outside the session's storage.
        /// Pass the publication generation captured with the target.
        #[export_name = concat!($prefix, "scrolled")]
        pub unsafe extern "C" fn scrolled(
            raw: *mut c_void,
            session: u64,
            publication_generation: u32,
            target: *const Target,
            offset: f64,
        ) -> bool {
            let s = &mut *raw.cast::<Session<$e>>();
            let t = *target;
            let value = offset.to_string().into_bytes();
            let record = Observation {
                session,
                revision: t.revision,
                generation: publication_generation,
                node: t.node,
                node_generation: t.generation,
                interaction: 0,
                kind: exact_scene::Observed::Scroll as u32,
                phase: exact_scene::Phase::Changed as u32,
                value_offset: 0,
                value_count: value.len() as u32,
            };
            match drain(s, &mut false) {
                Ok(()) => s.post(Event::Observed { record, value }) && s.run(),
                Err(error) => s.record(Err(error)),
            }
        }
        /// # Safety
        /// Session is live and exclusive; `min` and `max` are writable.
        #[export_name = concat!($prefix, "scroll_quiet")]
        pub unsafe extern "C" fn scroll_quiet(
            raw: *mut c_void,
            node: u32,
            min: *mut f64,
            max: *mut f64,
        ) -> bool {
            let s = &mut *raw.cast::<Session<$e>>();
            let Some((lo, hi)) = s
                .engine()
                .ok()
                .and_then(|e| e.engine.scroll_quiet_interval(node))
            else {
                return false;
            };
            *min = lo;
            *max = hi;
            true
        }
        /// # Safety
        /// Session is live and exclusive.
        #[export_name = concat!($prefix, "scroll_interactive")]
        pub unsafe extern "C" fn scroll_interactive(raw: *mut c_void, active: bool) {
            let s = &mut *raw.cast::<Session<$e>>();
            if let Ok(e) = s.engine() {
                e.engine.set_scroll_interactive(active);
            }
        }
        /// # Safety
        /// Session is live and exclusive; `emit` may be called for each renewed node id.
        #[export_name = concat!($prefix, "take_renewed")]
        pub unsafe extern "C" fn take_renewed(
            raw: *mut c_void,
            context: *mut c_void,
            emit: extern "C" fn(*mut c_void, u32),
        ) {
            let s = &mut *raw.cast::<Session<$e>>();
            let Ok(e) = s.engine() else { return };
            for id in e.engine.take_renewed_views() {
                emit(context, id);
            }
        }

        #[export_name = concat!($prefix, "carrier_poll")]
        unsafe extern "C" fn carrier_poll(
            raw: *mut c_void,
            context: *mut c_void,
            start: extern "C" fn(*mut c_void, *mut c_void),
            abort: extern "C" fn(*mut c_void, u64),
        ) {
            let s = &mut *raw.cast::<Session<$e>>();
            let e = s.engine().expect("transport session did not boot; recreate it with a valid plan");
            for ticket in e.take_cancelled() {
                abort(context, ticket);
            }
            for request in e.take_work() {
                start(context, Box::into_raw(Box::new(request)).cast());
            }
        }

        #[export_name = concat!($prefix, "carrier_deliver")]
        unsafe extern "C" fn carrier_deliver(raw: *mut c_void, request: *const c_void, reply: *mut c_void, len: *mut usize) -> *const u8 {
            let s = &mut *raw.cast::<Session<$e>>();
            let reply = *Box::from_raw(reply.cast::<Reply>());
            let value = match s.engine() {
                Ok(e) => format!("{:?}", e.deliver(&(*request.cast::<Work<Exchange>>()).capability, reply)),
                Err(e) => e,
            };
            let bytes = s.output(value);
            *len = bytes.len();
            bytes.as_ptr()
        }
    }
}

macro_rules! host {
    ($module:ident, $prefix:literal, $clock:literal, $shown:literal; $($extra:ident $(($flag:literal))?),*) => {
        pub mod $module {
            use super::*;
            #[cfg(not(exact_core_product))]
            pub type Source = SelectedSource<$clock, $shown>;
            pub type E = Selected<$clock, $shown>;
            exact_apple_session::core_entries!($prefix, E);
            host_entries!($prefix, E);
            exact_apple_session::drive_entries!($prefix, E);
            exact_apple_session::window_entries!($prefix, E);
            #[cfg(exact_native)]
            exact_apple_session::viewport_entries!($prefix, E);
            $(enable!($extra, $prefix $(, $flag)?);)*
            #[cfg(not(any(exact_apple_canvas, exact_core_product)))]
            constructors!($prefix,
                plain: "create", unstyled_engine, Option<Measure>, false;
                styled: "create_styled", styled_engine, StyledMeasure, false;
                plain_scroll: "create_inputs", unstyled_engine, Option<Measure>, true;
                styled_scroll: "create_styled_inputs", styled_engine, StyledMeasure, true;
            );
            #[cfg(exact_core_product)]
            core_constructors!($prefix,
                plain: "create", core_unstyled_engine, Option<Measure>;
                styled: "create_styled", core_styled_engine, StyledMeasure;
                plain_scroll: "create_inputs", core_unstyled_engine, Option<Measure>;
                styled_scroll: "create_styled_inputs", core_styled_engine, StyledMeasure;
            );
            #[cfg(all(exact_core_product, not(exact_apple_canvas)))]
            #[export_name = concat!($prefix, "create_in_app")]
            #[allow(clippy::too_many_arguments)]
            pub unsafe extern "C" fn create_in_app(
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
                let open_default = links.is_null();
                let res = exact_apple_session::window::build_core_in_app(
                    app_raw,
                    id,
                    primary,
                    rooted,
                    Viewport { width, height, font },
                    measure,
                    initial_url,
                    initial_url_len,
                    wake_ctx,
                    wake_fn,
                    wake_drop,
                )
                .and_then(|(engine, initial)| {
                    let url = initial.as_deref().or_else(|| open_default.then_some("/"));
                    Session::prepare_with_url(engine, url)
                });
                Box::into_raw(Box::new(res.unwrap_or_else(Session::failed))).cast()
            }
            #[cfg(all(exact_core_product, not(exact_apple_canvas)))]
            #[export_name = concat!($prefix, "create_styled_in_app")]
            #[allow(clippy::too_many_arguments)]
            pub unsafe extern "C" fn create_styled_in_app(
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
                let open_default = links.is_null();
                let res = exact_apple_session::window::build_core_styled_in_app(
                    app_raw,
                    id,
                    primary,
                    rooted,
                    Viewport { width, height, font },
                    measure,
                    initial_url,
                    initial_url_len,
                    wake_ctx,
                    wake_fn,
                    wake_drop,
                )
                .and_then(|(engine, initial)| {
                    let url = initial.as_deref().or_else(|| open_default.then_some("/"));
                    Session::prepare_with_url(engine, url)
                });
                Box::into_raw(Box::new(res.unwrap_or_else(Session::failed))).cast()
            }
        }
    }
}

macro_rules! enable {
    (shown, $prefix:literal) => {
        shown_entries!($prefix, E);
        #[cfg(exact_native)]
        exact_apple_session::native_entries!($prefix, E);
        #[cfg(all(exact_native, not(exact_core_product)))]
        exact_apple_session::native_input_installers!(
            $prefix,
            Session<E>,
            install_field_policy,
            install_key_receiver,
            install_hover_receiver,
            install_gesture_receiver,
        );
    };
    (clock, $prefix:literal, $shown:literal) => {
        clock_entries!($prefix, $shown);
    };
}

#[cfg(not(feature = "shown-archive"))]
host!(both, "exact_clock_shown_", true, true; shown, clock(true));
#[cfg(feature = "shown-archive")]
host!(shown, "exact_clock_shown_", false, true; shown);

type FieldSession = Session<Selected<{ !cfg!(feature = "shown-archive") }, true>>;

/// # Safety
/// Session is live and exclusive.
#[no_mangle]
pub unsafe extern "C" fn exact_clock_shown_field_edit_queued(
    raw: *mut c_void,
    node: u32,
    generation: u32,
) -> bool {
    (*raw.cast::<FieldSession>()).field_edit_queued(Target::new(0, node, generation))
}

#[cfg(exact_native)]
#[no_mangle]
unsafe extern "C" fn exact_clock_shown_submit(
    raw: *mut c_void,
    target: *const Target,
    identity: *const ShownIdentity,
    queued: *mut bool,
) -> bool {
    let target = *target;
    post_shown(
        &mut *raw.cast::<FieldSession>(),
        target,
        *identity,
        Event::Submit { target },
        &mut *queued,
    )
}

#[cfg(all(exact_native, not(exact_core_product)))]
exact_apple_session::native_input_installers!(
    "exact_clock_shown_",
    FieldSession,
    install_field_submit,
);

#[cfg(all(exact_native, not(exact_core_product)))]
pub fn deliver_dialog_commands(
    commands: Vec<DialogCommand>,
    context: *mut c_void,
    receive: extern "C" fn(*mut c_void, u32, bool),
) -> Result<(), String> {
    if commands.iter().any(|command| {
        !matches!(
            command.action,
            DialogAction::ShowModal | DialogAction::Close
        )
    }) {
        return Err(
            "dialog acknowledgement returned a popover action; publish ShowModal or Close".into(),
        );
    }
    for command in commands {
        receive(
            context,
            command.target,
            command.action == DialogAction::ShowModal,
        );
    }
    Ok(())
}

#[cfg(all(exact_native, not(exact_core_product)))]
pub fn select_dialog_carrier<S: Answering>(mut engine: Calling<S>) -> Result<Calling<S>, String> {
    engine.select_dialog_commands()?;
    Ok(engine)
}

#[cfg(all(exact_native, not(exact_core_product)))]
pub(crate) mod dialogs {
    use super::*;

    type DialogSession = Session<Selected<{ !cfg!(feature = "shown-archive") }, true>>;

    macro_rules! constructor {
        ($name:ident, $factory:ident, $measure:ty, $scroll:literal) => {
            #[cfg(not(exact_apple_canvas))]
            #[no_mangle]
            pub(crate) unsafe extern "C" fn $name(
                bytes: *const u8,
                len: usize,
                id: u64,
                width: f32,
                height: f32,
                font: f32,
                measure: $measure,
                links: *mut c_void,
            ) -> *mut c_void {
                let open = (*links.cast::<ArchiveRegistry>()).open_at_creation;
                create(
                    $factory::<SelectedSource<{ !cfg!(feature = "shown-archive") }, true>, $scroll>(
                        (bytes, len),
                        id,
                        Viewport { width, height, font },
                        measure,
                        links,
                    )
                    .and_then(select_dialog_carrier),
                    open,
                )
            }
        };
    }

    constructor!(
        exact_clock_shown_create_dialogs,
        unstyled_engine,
        Option<Measure>,
        false
    );
    constructor!(
        exact_clock_shown_create_inputs_dialogs,
        unstyled_engine,
        Option<Measure>,
        true
    );
    constructor!(
        exact_clock_shown_create_styled_dialogs,
        styled_engine,
        StyledMeasure,
        false
    );
    constructor!(
        exact_clock_shown_create_styled_inputs_dialogs,
        styled_engine,
        StyledMeasure,
        true
    );

    #[no_mangle]
    unsafe extern "C" fn exact_clock_shown_acknowledge_dialogs(
        raw: *mut c_void,
        ack: *const Acknowledgement,
        context: *mut c_void,
        receive: extern "C" fn(*mut c_void, u32, bool),
    ) -> bool {
        let session = &mut *raw.cast::<DialogSession>();
        let result = session.engine().and_then(|loaded| {
            loaded.engine.acknowledge_dialogs(*ack).map_err(|verdict| {
                format!("dialog acknowledgement {verdict:?}; acknowledge the applied revision")
            })
        });
        session.record_acknowledgement(
            result.and_then(|commands| deliver_dialog_commands(commands, context, receive)),
        )
    }

    #[no_mangle]
    unsafe extern "C" fn exact_clock_shown_set_presented_dialogs(
        raw: *mut c_void,
        nodes: *const u32,
        count: usize,
    ) {
        let session = &mut *raw.cast::<DialogSession>();
        let loaded = session
            .engine()
            .expect("report the dialog stack to a live session");
        let open = if count == 0 {
            &[]
        } else {
            slice::from_raw_parts(nodes, count)
        };
        loaded.engine.set_presented_dialogs(open);
    }
}

#[cfg(exact_core_product)]
pub fn select_back_guard_carrier(
    mut engine: exact_apple_session::CoreEngine,
) -> Result<exact_apple_session::CoreEngine, String> {
    engine.select_back_guards()?;
    Ok(engine)
}

#[cfg(all(exact_core_product, not(exact_apple_canvas)))]
mod back_guards {
    use super::*;

    core_constructors!("exact_clock_shown_",
        plain: "create_back_guards", core_unstyled_engine, Option<Measure>, select_back_guard_carrier;
        styled: "create_styled_back_guards", core_styled_engine, StyledMeasure, select_back_guard_carrier;
        plain_scroll: "create_inputs_back_guards", core_unstyled_engine, Option<Measure>, select_back_guard_carrier;
        styled_scroll: "create_styled_inputs_back_guards", core_styled_engine, StyledMeasure, select_back_guard_carrier;
    );
}

#[cfg(not(exact_core_product))]
pub fn select_back_guard_carrier<S: Answering>(
    mut engine: Calling<S>,
) -> Result<Calling<S>, String> {
    engine.select_back_guards()?;
    Ok(engine)
}

#[cfg(not(any(exact_apple_canvas, exact_core_product)))]
mod back_guards {
    use super::*;
    type Source = SelectedSource<{ !cfg!(feature = "shown-archive") }, true>;

    constructors!("exact_clock_shown_",
        plain: "create_back_guards", unstyled_engine, Option<Measure>, false, select_back_guard_carrier;
        styled: "create_styled_back_guards", styled_engine, StyledMeasure, false, select_back_guard_carrier;
        plain_scroll: "create_inputs_back_guards", unstyled_engine, Option<Measure>, true, select_back_guard_carrier;
        styled_scroll: "create_styled_inputs_back_guards", styled_engine, StyledMeasure, true, select_back_guard_carrier;
    );
}

/// # Safety
/// The session is live and exclusive. The target and identity must be readable,
/// the text must contain `len` readable bytes, and `queued` must be writable.
#[cfg(exact_native)]
#[no_mangle]
pub unsafe extern "C" fn exact_clock_shown_text_with_capture(
    raw: *mut c_void,
    target: *const Target,
    identity: *const ShownIdentity,
    bytes: *const u8,
    len: usize,
    secure_at_capture: bool,
    queued: *mut bool,
) -> bool {
    let session = &mut *raw.cast::<FieldSession>();
    *queued = false;
    match read(bytes, len) {
        Ok(text) => post_shown(
            session,
            *target,
            *identity,
            ShownInput::text((*target).node, text.into(), secure_at_capture),
            &mut *queued,
        ),
        Err(error) => session.record(Err(error)),
    }
}

/// # Safety
/// The session must be live and exclusive and must have issued a shown identity.
/// The target and identity must be readable, the arena must contain `len` readable
/// bytes with the settled value at `offset`, and `queued` must be writable.
#[cfg(all(exact_native, not(exact_core_product)))]
#[no_mangle]
pub unsafe extern "C" fn exact_clock_shown_field_completed(
    raw: *mut c_void,
    target: *const Target,
    shown: *const ShownIdentity,
    generation: u32,
    interaction: u32,
    offset: u32,
    bytes: *const u8,
    len: usize,
    secure_at_capture: bool,
    queued: *mut bool,
) -> bool {
    let session = &mut *raw.cast::<FieldSession>();
    *queued = false;
    let result = session.engine().and_then(|e| {
        let shown = *shown;
        let current = e.engine.shown_identity();
        if current.construction.session != shown.construction.session {
            return Err("field completion WrongSession; use the issuing session".into());
        }
        if current != shown {
            return Err("field completion StaleGeneration; use the issuing construction".into());
        }
        let text = read(bytes, len)?;
        let settled = text
            .get(offset as usize..)
            .ok_or("field completion offset must separate the starting and settled UTF-8 values")?;
        let value_count = u32::try_from(settled.len()).map_err(|_| {
            "field value exceeds the observation arena; report a smaller editor value"
        })?;
        let target = *target;
        let record = Observation {
            session: shown.construction.session,
            revision: target.revision,
            generation,
            node: target.node,
            node_generation: target.generation,
            interaction,
            kind: exact_scene::Observed::Value as u32,
            phase: exact_scene::Phase::Completed as u32,
            value_offset: offset,
            value_count,
        };
        let verdict = e.engine.post_observation(ShownInput::observation(
            record,
            text.as_bytes().to_vec(),
            secure_at_capture,
        ));
        if verdict != Verdict::Queued {
            return Err(format!(
                "post field completion {verdict:?}; check the field and input queue"
            ));
        }
        *queued = true;
        Ok(())
    });
    session.record(result)
}

/// # Safety
/// The pointers have the same requirements as a field completion post. The
/// writable cursor names the first possible turn of the queued interaction.
#[cfg(all(exact_native, not(feature = "shown-archive"), not(exact_core_product)))]
#[no_mangle]
pub unsafe extern "C" fn exact_clock_shown_field_completed_with_cursor(
    raw: *mut c_void,
    target: *const Target,
    shown: *const ShownIdentity,
    generation: u32,
    interaction: u32,
    offset: u32,
    bytes: *const u8,
    len: usize,
    secure_at_capture: bool,
    queued: *mut bool,
    cursor: *mut usize,
) -> bool {
    let session = &mut *raw.cast::<FieldSession>();
    let from = session
        .engine()
        .map_or(0, |loaded| loaded.engine.next_turn_index());
    let accepted = exact_clock_shown_field_completed(
        raw,
        target,
        shown,
        generation,
        interaction,
        offset,
        bytes,
        len,
        secure_at_capture,
        queued,
    );
    if *queued {
        (*raw.cast::<FieldSession>()).read_turns();
        *cursor = from as usize;
    }
    accepted
}

/// # Safety
/// The session must be live and exclusive. The writable cursor starts at the
/// value returned by the post for this interaction. The outcome is written only
/// when that interaction has run.
#[cfg(all(exact_native, not(feature = "shown-archive"), not(exact_core_product)))]
#[no_mangle]
pub unsafe extern "C" fn exact_clock_shown_field_verdict(
    raw: *mut c_void,
    interaction: u32,
    cursor: *mut usize,
    accepted: *mut bool,
) -> bool {
    let session = &mut *raw.cast::<FieldSession>();
    let Ok(loaded) = session.engine() else {
        return false;
    };
    // Heads borrow the cause and verdict; exporting a record would encode its written values.
    let found = loaded
        .engine
        .call_turn_heads(*cursor as u64)
        .find(|turn| {
            *cursor = turn.index as usize + 1;
            matches!(turn.cause, Cause::Event(Event::Observed { record, .. })
                if record.interaction == interaction
                    && record.kind == exact_scene::Observed::Value as u32
                    && record.phase == exact_scene::Phase::Completed as u32)
        })
        .map(|turn| turn.verdict);
    let Some(verdict) = found else { return false };
    *accepted = verdict == Verdict::Accepted;
    session.finish_reading_turns();
    true
}
