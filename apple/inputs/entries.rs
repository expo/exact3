//! Scroll observations for the plain reference and timing for the native wake.
#[cfg(any(not(target_os = "ios"), exact_apple_canvas))]
use exact_apple_session::{exact_session_run, Session};
#[cfg(exact_apple_canvas)]
#[cfg(exact_canvas_seek)]
use exact_engine_api::ArmedDeadline;
use exact_engine_api::Deadline;
#[cfg(exact_apple_canvas)]
use exact_engine_api::{Deadlines, Engine, Verdict};
#[cfg(any(not(target_os = "ios"), exact_apple_canvas))]
use {
    exact_engine_api::Event,
    exact_scene::{Observation, Observed, Phase, Target},
    std::ffi::c_void,
};

/// # Safety
/// Session is live and exclusive; target is readable. Posts the offset a scroll view shows
/// along its main axis, aimed at the node as presented, and runs its turn. The caller
/// coalesces: one report a frame for each scroller, its newest offset.
/// Pass the publication generation captured with the target.
#[cfg(any(not(target_os = "ios"), exact_apple_canvas))]
#[cfg_attr(exact_apple_canvas, no_mangle)]
pub unsafe extern "C" fn exact_session_scrolled(
    raw: *mut c_void,
    session: u64,
    publication_generation: u32,
    target: *const Target,
    offset: f64,
) -> bool {
    let s = &mut *raw.cast::<Session>();
    let t = *target;
    let value = offset.to_string().into_bytes();
    let record = Observation {
        session,
        revision: t.revision,
        generation: publication_generation,
        node: t.node,
        node_generation: t.generation,
        interaction: 0,
        kind: Observed::Scroll as u32,
        phase: Phase::Changed as u32,
        value_offset: 0,
        value_count: value.len() as u32,
    };
    s.post(Event::Observed { record, value }) && exact_session_run(raw)
}

/// # Safety
/// Session is live and exclusive; `min` and `max` are writable.
#[cfg(any(not(target_os = "ios"), exact_apple_canvas))]
#[cfg_attr(exact_apple_canvas, no_mangle)]
pub unsafe extern "C" fn exact_session_scroll_quiet(
    raw: *mut c_void,
    node: u32,
    min: *mut f64,
    max: *mut f64,
) -> bool {
    #[cfg(exact_core_product)]
    {
        let _ = (raw, node, min, max);
        false
    }
    #[cfg(not(exact_core_product))]
    {
        let s = &mut *raw.cast::<Session>();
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
}

/// # Safety
/// Session is live and exclusive.
#[cfg(any(not(target_os = "ios"), exact_apple_canvas))]
#[cfg_attr(exact_apple_canvas, no_mangle)]
pub unsafe extern "C" fn exact_session_scroll_interactive(raw: *mut c_void, active: bool) {
    #[cfg(exact_core_product)]
    let _ = (raw, active);
    #[cfg(not(exact_core_product))]
    {
        let s = &mut *raw.cast::<Session>();
        if let Ok(e) = s.engine() {
            e.engine.set_scroll_interactive(active);
        }
    }
}

/// # Safety
/// Session is live and exclusive; `emit` may be called for each renewed node id.
#[cfg(any(not(target_os = "ios"), exact_apple_canvas))]
#[cfg_attr(exact_apple_canvas, no_mangle)]
pub unsafe extern "C" fn exact_session_take_renewed(
    raw: *mut c_void,
    context: *mut c_void,
    emit: extern "C" fn(*mut c_void, u32),
) {
    #[cfg(exact_core_product)]
    let _ = (raw, context, emit);
    #[cfg(not(exact_core_product))]
    {
        let s = &mut *raw.cast::<Session>();
        let Ok(e) = s.engine() else { return };
        for id in e.engine.take_renewed_views() {
            emit(context, id);
        }
    }
}

/// The wake to arm for a deadline read at `now`: when, on the host's clock, and how late it
/// may come. The leeway is the timers' declared tolerance, or a tenth of the wait (the
/// platform's guidance for timer tolerance), whichever is larger.
pub fn arm(deadline: Option<Deadline>, now: f64) -> Option<(f64, f64)> {
    let d = deadline?;
    let wait = (d.at_ms - now).max(0.0);
    Some((d.at_ms, d.tolerance_ms.max(wait / 10.0)))
}

/// # Safety
/// Session is live and exclusive; `now` stays callable until the session is freed. From here
/// every turn reads the host's clock (a release host's; the development host keeps a seek clock).
#[cfg(exact_apple_canvas)]
#[no_mangle]
pub unsafe extern "C" fn exact_session_live_clock(
    raw: *mut c_void,
    now: crate::captured::Now,
) -> bool {
    let s = &mut *raw.cast::<Session>();
    let r = s
        .engine()
        .and_then(|e| match e.engine.live_clock(Box::new(move || now())) {
            Verdict::Accepted => Ok(()),
            v => Err(format!(
                "live clock {v:?}; lend the clock after the session opens"
            )),
        });
    s.record(r)
}

/// # Safety
/// Session is live and exclusive; `at` and `leeway` are writable. Reads the deadline after the
/// last turn: true with when to wake and its leeway, false when no wake may be armed.
#[cfg(exact_apple_canvas)]
#[cfg(not(exact_canvas_seek))]
#[no_mangle]
pub unsafe extern "C" fn exact_session_deadline(
    raw: *mut c_void,
    now: f64,
    at: *mut f64,
    leeway: *mut f64,
) -> bool {
    let s = &mut *raw.cast::<Session>();
    let Some((when, late)) = s.engine().ok().and_then(|e| arm(e.engine.deadline(), now)) else {
        return false;
    };
    (*at, *leeway) = (when, late);
    true
}

/// # Safety
/// Session is live and exclusive. A wake: the clock's reading `now` enters through the
/// session's queue as a `Clock` interval from where the last turn left the session clock, and
/// runs as its own turn. A wake that comes early moves the clock and fires nothing.
#[cfg(exact_apple_canvas)]
#[cfg(not(exact_canvas_seek))]
#[no_mangle]
pub unsafe extern "C" fn exact_session_wake(raw: *mut c_void, now: f64) -> bool {
    let s = &mut *raw.cast::<Session>();
    let Some(from) = s
        .engine()
        .ok()
        .and_then(|e| e.engine.deadline())
        .map(|d| d.now_ms)
    else {
        // Nothing is due: the wake outlived its deadline, and nothing enters.
        return true;
    };
    s.post(Event::Clock {
        by_ms: Some((now - from).max(0.0)),
    }) && exact_session_run(raw)
}

/// # Safety
/// Session is live and exclusive. All outputs are writable. The caller releases a returned arm.
#[cfg(exact_apple_canvas)]
#[cfg(exact_canvas_seek)]
#[no_mangle]
pub unsafe extern "C" fn exact_canvas_deadline(
    raw: *mut c_void,
    now: f64,
    at: *mut f64,
    leeway: *mut f64,
    token: *mut *mut ArmedDeadline,
) -> bool {
    let session = &mut *raw.cast::<Session>();
    let Some(next) = session
        .engine()
        .ok()
        .and_then(|e| e.engine.armed_deadline())
    else {
        return false;
    };
    (*at, *leeway) = arm(Some(next.time), now).expect("an armed deadline has timing");
    *token = Box::into_raw(Box::new(next));
    true
}

#[cfg(exact_apple_canvas)]
#[cfg(exact_canvas_seek)]
fn run_canvas_turn(session: &mut Session) -> Result<(Verdict, bool), String> {
    let settle = session.settler();
    let loaded = session.engine()?;
    let before = loaded.engine.next_turn_index();
    let verdict = loaded.run();
    let recorded = loaded.engine.next_turn_index() != before;
    if recorded {
        settle(loaded);
    }
    Ok((verdict, recorded))
}

/// # Safety
/// Session is live and exclusive, the token is owned by the caller, and ran is writable.
#[cfg(exact_apple_canvas)]
#[cfg(exact_canvas_seek)]
#[no_mangle]
pub unsafe extern "C" fn exact_canvas_wake(
    raw: *mut c_void,
    token: *const ArmedDeadline,
    now: f64,
    ran: *mut bool,
) -> bool {
    let session = &mut *raw.cast::<Session>();
    *ran = false;
    loop {
        let (verdict, recorded) = match run_canvas_turn(session) {
            Ok(step) => step,
            Err(error) => return session.record(Err(error)),
        };
        *ran |= recorded;
        match verdict {
            Verdict::Idle => break,
            Verdict::Accepted
            | Verdict::Dropped
            | Verdict::WrongSession
            | Verdict::StaleGeneration
            | Verdict::OwnerGone => {}
            verdict => {
                return session.record(Err(format!("turn {verdict:?}; inspect the engine record")));
            }
        }
    }
    let result = (|| {
        let verdict = session.engine()?.engine.post_deadline(*token, now);
        let verdict = if verdict == Verdict::Queued {
            let (verdict, recorded) = run_canvas_turn(session)?;
            *ran |= recorded;
            verdict
        } else {
            verdict
        };
        match verdict {
            Verdict::Accepted => Ok(true),
            Verdict::WrongSession | Verdict::StaleGeneration | Verdict::OwnerGone => Ok(false),
            verdict => Err(format!(
                "wake {verdict:?}; inspect the clock input and queue"
            )),
        }
    })();
    match result {
        Ok(false) => true,
        Ok(true) => session.record(Ok(())),
        Err(error) => session.record(Err(error)),
    }
}
