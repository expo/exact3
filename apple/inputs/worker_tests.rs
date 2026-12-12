//! Regression tests for `WorkerSession` inputs, network transport, kept state, and timer wakes.
use super::*;
use exact_scene::{Acknowledgement, Metrics, Revision, Target};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc, Condvar, Mutex,
};
use std::time::{Duration, Instant};

unsafe extern "C" fn measure_fixed(
    bytes: *const u8,
    len: usize,
    size: f32,
    _width: f32,
    out: *mut Metrics,
) {
    let text = if len == 0 {
        ""
    } else {
        std::str::from_utf8(slice::from_raw_parts(bytes, len)).unwrap_or("")
    };
    *out = Metrics {
        width: text.chars().count() as f32 * size * 0.5,
        height: size * 1.2,
        baseline: size * 0.8,
    };
}

struct WakeFlag {
    count: Mutex<usize>,
    cv: Condvar,
}

impl WakeFlag {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            count: Mutex::new(0),
            cv: Condvar::new(),
        })
    }

    fn wait_for_increment(&self, prev: usize, timeout: Duration) -> usize {
        let mut guard = self.count.lock().unwrap();
        let deadline = Instant::now() + timeout;
        while *guard == prev {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            let (g, res) = self.cv.wait_timeout(guard, deadline - now).unwrap();
            guard = g;
            if res.timed_out() {
                break;
            }
        }
        *guard
    }
}

unsafe extern "C" fn wake_cb(ctx: *mut c_void) {
    let flag = &*(ctx as *const WakeFlag);
    let mut c = flag.count.lock().unwrap();
    *c += 1;
    flag.cv.notify_all();
}

unsafe extern "C" fn drop_wake_cb(ctx: *mut c_void) {
    drop(Arc::from_raw(ctx as *const WakeFlag));
}

unsafe fn attach_wake(session: *mut c_void) -> Arc<WakeFlag> {
    let flag = WakeFlag::new();
    let ptr = Arc::into_raw(flag.clone()) as *mut c_void;
    exact_worker_set_wake(session, ptr, Some(wake_cb), Some(drop_wake_cb));
    flag
}

unsafe fn wait_revision(session: *mut c_void, wake: &WakeFlag) -> Box<Revision> {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let prev = *wake.count.lock().unwrap();
        let raw = exact_worker_take(session);
        if !raw.is_null() {
            let rev = Box::from_raw(raw.cast::<Revision>());
            let ack = Acknowledgement {
                session: rev.header.session,
                revision: rev.header.revision,
                generation: rev.header.generation,
            };
            assert!(exact_worker_acknowledge(session, &ack));
            return rev;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for worker revision"
        );
        wake.wait_for_increment(prev, Duration::from_millis(50));
    }
}

fn revision_texts(rev: &Revision) -> Vec<String> {
    rev.texts
        .iter()
        .map(|t| {
            let start = t.text_offset as usize;
            let end = start + t.text_count as usize;
            std::str::from_utf8(&rev.utf8[start..end])
                .unwrap()
                .to_owned()
        })
        .collect()
}

#[test]
fn worker_wakes_for_committed_haptics_without_a_revision() {
    check_haptic_wake(false);
}

#[test]
fn worker_wakes_once_for_a_revision_with_haptics() {
    check_haptic_wake(true);
}

fn check_haptic_wake(redraw: bool) {
    extern "C" fn record(context: *mut c_void, code: u8) {
        unsafe { (*context.cast::<Vec<u8>>()).push(code) }
    }
    let change = if redraw { "    count = count + 1" } else { "" };
    let plan = contract::compile(&format!(
        r#"component App:
  state count = 0
  action confirm:
    haptic("selection")
    haptic("success")
{change}
  view:
    column:
      button "Tap" press=confirm
      text count
"#
    ))
    .unwrap()
    .encode();
    unsafe {
        let session = exact_worker_create_inputs(
            plan.as_ptr(),
            plan.len(),
            104,
            390.0,
            700.0,
            17.0,
            Some(measure_fixed),
            ptr::null_mut(),
        );
        let wake = attach_wake(session);
        let first = wait_revision(session, &wake);
        let button = first
            .nodes
            .iter()
            .find(|n| n.flags & exact_scene::flag::PRESSABLE != 0)
            .unwrap();
        let target = Target::new(first.header.revision, button.node, button.generation);
        // Fence the initial acknowledgement and each press before counting callbacks.
        let fence = || {
            let session = &*session.cast::<WorkerSession>();
            session.worker.as_ref().unwrap().turns(0).unwrap();
        };
        fence();
        let seen = *wake.count.lock().unwrap();
        let mut cues = Vec::<u8>::new();
        let context = ptr::from_mut(&mut cues).cast();
        let mut queued = false;
        assert!(exact_worker_press(
            session,
            &target,
            ptr::null(),
            &mut queued
        ));
        assert!(queued);
        assert!(wake.wait_for_increment(seen, Duration::from_secs(5)) > seen);
        fence();
        assert_eq!(*wake.count.lock().unwrap(), seen + 1);
        let revision = exact_worker_take(session);
        assert_eq!(!revision.is_null(), redraw);
        if redraw {
            drop(Box::from_raw(revision.cast::<Revision>()));
        }
        exact_worker_take_haptics(session, context, Some(record));
        exact_worker_take_haptics(session, context, Some(record));
        let kinds: Vec<_> = cues
            .into_iter()
            .map(|i| exact_plan::HAPTIC_KINDS[i as usize])
            .collect();
        assert_eq!(kinds, ["selection", "success"]);
        exact_worker_free(session);
    }
}

#[test]
fn worker_delivers_press_and_text_inputs_with_shown_identity() {
    let plan = contract::compile(
        r#"component App:
  state count = 0
  state query = "hi"
  action inc:
    count = count + 1
  action edit(v: string):
    query = v
  view:
    column:
      button press=inc:
        text "Tap"
      text `count:${count}`
      input value=query input=edit aria-label="Query"
      text `q:${query}`
"#,
    )
    .unwrap()
    .encode();
    unsafe {
        let session = exact_worker_create_inputs(
            plan.as_ptr(),
            plan.len(),
            101,
            390.0,
            700.0,
            17.0,
            Some(measure_fixed),
            ptr::null_mut(),
        );
        let wake = attach_wake(session);
        let rev1 = wait_revision(session, &wake);
        let id_ptr = exact_worker_shown_identity(session);
        assert!(!id_ptr.is_null());

        let btn = rev1
            .nodes
            .iter()
            .find(|n| n.flags & exact_scene::flag::PRESSABLE != 0)
            .expect("button node");
        let btn_target = Target {
            revision: rev1.header.revision,
            node: btn.node,
            generation: btn.generation,
        };
        let mut queued = false;
        assert!(exact_worker_press(
            session,
            &btn_target,
            id_ptr,
            &mut queued
        ));
        assert!(queued);
        let rev2 = wait_revision(session, &wake);
        assert!(
            revision_texts(&rev2).iter().any(|t| t == "count:1"),
            "press must increment count, got {:?}",
            revision_texts(&rev2)
        );

        let field = rev1
            .nodes
            .iter()
            .find(|n| n.kind == exact_scene::Kind::Field as u32)
            .expect("input node");
        let field_target = Target {
            revision: rev2.header.revision,
            node: field.node,
            generation: field.generation,
        };
        let mut text_queued = false;
        let payload = b"hello";
        assert!(exact_worker_text(
            session,
            &field_target,
            id_ptr,
            payload.as_ptr(),
            payload.len(),
            &mut text_queued,
        ));
        assert!(text_queued);
        let rev3 = wait_revision(session, &wake);
        assert!(
            revision_texts(&rev3).iter().any(|t| t == "q:hello"),
            "text edit must update state, got {:?}",
            revision_texts(&rev3)
        );

        // Clearing the field with (null, 0) must also succeed.
        let field_target_clear = Target {
            revision: rev3.header.revision,
            node: field.node,
            generation: field.generation,
        };
        assert!(exact_worker_text(
            session,
            &field_target_clear,
            id_ptr,
            ptr::null(),
            0,
            &mut text_queued,
        ));
        assert!(text_queued);
        let rev4 = wait_revision(session, &wake);
        assert!(
            revision_texts(&rev4).iter().any(|t| t == "q:"),
            "clearing text must update state, got {:?}",
            revision_texts(&rev4)
        );

        crate::captured::exact_shown_identity_release(id_ptr);
        exact_worker_free(session);
    }
}

#[test]
fn worker_carrier_polls_delivers_and_persists_kept_answers() {
    let plan = contract::compile(
        r#"type Item = {
  title: string,
}

source fetchItem() -> Item:
  url "https://api.example/items"

component App:
  resource item = fetchItem() as shape Item else empty() keep
  view:
    column:
      text (item.title == "" ? "loading" : item.title)
"#,
    )
    .unwrap()
    .encode();

    struct PollState {
        started: Vec<*mut c_void>,
        aborted: Vec<u64>,
    }
    extern "C" fn on_start(ctx: *mut c_void, req: *mut c_void) {
        let state = unsafe { &mut *(ctx as *mut PollState) };
        state.started.push(req);
    }
    extern "C" fn on_abort(ctx: *mut c_void, ticket: u64) {
        let state = unsafe { &mut *(ctx as *mut PollState) };
        state.aborted.push(ticket);
    }

    unsafe {
        let session = exact_worker_create_inputs(
            plan.as_ptr(),
            plan.len(),
            102,
            390.0,
            700.0,
            17.0,
            Some(measure_fixed),
            ptr::null_mut(),
        );
        let wake = attach_wake(session);
        let _rev1 = wait_revision(session, &wake);

        let mut poll = PollState {
            started: Vec::new(),
            aborted: Vec::new(),
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        while poll.started.is_empty() && Instant::now() < deadline {
            exact_worker_carrier_poll(
                session,
                (&mut poll as *mut PollState).cast(),
                on_start,
                on_abort,
            );
            if poll.started.is_empty() {
                std::thread::yield_now();
            }
        }
        assert_eq!(poll.started.len(), 1, "worker must emit HTTP fetch work");
        let req = poll.started.pop().unwrap();
        let mut url_len = 0;
        let url_ptr = exact_worker_carrier_url(req, &mut url_len);
        let url = std::str::from_utf8(slice::from_raw_parts(url_ptr, url_len)).unwrap();
        assert_eq!(url, "https://api.example/items");

        let reply = crate::transport::exact_carrier_response(200);
        let body = br#"{"title":"from-network"}"#;
        crate::transport::exact_carrier_body(reply, body.as_ptr(), body.len());
        let mut v_len = 0;
        let v_ptr = exact_worker_carrier_deliver(session, req, reply, &mut v_len);
        let verdict = std::str::from_utf8(slice::from_raw_parts(v_ptr, v_len)).unwrap();
        assert_eq!(verdict, "Accepted");
        exact_worker_carrier_release(req);

        let rev2 = wait_revision(session, &wake);
        assert!(
            revision_texts(&rev2).iter().any(|t| t == "from-network"),
            "delivered reply must render, got {:?}",
            revision_texts(&rev2)
        );

        let mut kept_len = 0;
        let kept_ptr = exact_worker_carrier_take_kept(session, &mut kept_len);
        assert!(
            !kept_ptr.is_null() && kept_len > 0,
            "keep resource must yield kept bytes"
        );
        let kept_copy = slice::from_raw_parts(kept_ptr, kept_len).to_vec();
        crate::transport::exact_carrier_free_bytes(kept_ptr.cast_mut(), kept_len);
        exact_worker_free(session);

        // Reopen a fresh worker seeded with the persisted kept bytes.
        let non_null_deferred = std::ptr::dangling_mut::<c_void>();
        let session2 = exact_worker_create_inputs(
            plan.as_ptr(),
            plan.len(),
            103,
            390.0,
            700.0,
            17.0,
            Some(measure_fixed),
            non_null_deferred,
        );
        let wake2 = attach_wake(session2);
        let root = b"/";
        assert!(exact_worker_carrier_open_kept(
            session2,
            root.as_ptr(),
            root.len(),
            kept_copy.as_ptr(),
            kept_copy.len(),
        ));
        let rev_seeded = wait_revision(session2, &wake2);
        assert!(
            revision_texts(&rev_seeded)
                .iter()
                .any(|t| t == "from-network"),
            "seeded kept bytes must render immediately on reopen, got {:?}",
            revision_texts(&rev_seeded)
        );
        exact_worker_free(session2);
    }
}

#[test]
fn worker_timer_wake_survives_epoch_alignment_and_concurrent_events() {
    let plan = contract::compile(
        r#"component App:
  state ticks = 0
  state taps = 0
  state armed = false
  action arm:
    armed = true
  action tap:
    taps = taps + 1
  action tick:
    ticks = ticks + 1
  task poll when armed:
    every(100, tick)
  view:
    column:
      button press=arm:
        text "Arm"
      button press=tap:
        text "Tap"
      text `ticks:${ticks} taps:${taps}`
"#,
    )
    .unwrap()
    .encode();

    static HOST_MS: AtomicUsize = AtomicUsize::new(50_000);
    unsafe extern "C" fn host_clock_ms() -> f64 {
        HOST_MS.load(Ordering::Relaxed) as f64
    }

    unsafe {
        let session = exact_worker_create_inputs(
            plan.as_ptr(),
            plan.len(),
            104,
            390.0,
            700.0,
            17.0,
            Some(measure_fixed),
            ptr::null_mut(),
        );
        let wake = attach_wake(session);
        let rev1 = wait_revision(session, &wake);
        assert!(exact_worker_live_clock(session, host_clock_ms));
        let id_ptr = exact_worker_shown_identity(session);
        assert!(!id_ptr.is_null());

        let buttons: Vec<_> = rev1
            .nodes
            .iter()
            .filter(|n| n.flags & exact_scene::flag::PRESSABLE != 0)
            .collect();
        assert_eq!(buttons.len(), 2);
        let arm_btn = buttons[0];
        let tap_btn = buttons[1];

        let mut queued = false;
        let arm_target = Target {
            revision: rev1.header.revision,
            node: arm_btn.node,
            generation: arm_btn.generation,
        };
        assert!(exact_worker_press(
            session,
            &arm_target,
            id_ptr,
            &mut queued
        ));
        // `arm` changes `armed = true` (which is not displayed in view text -> no scene revision!),
        // verifying that `armed_deadline` refreshes even on no-revision turns!
        let arm_deadline = Instant::now() + Duration::from_secs(5);
        let (mut when, mut leeway) = (0.0, 0.0);
        let mut arm_ptr: *mut ArmedDeadline = ptr::null_mut();
        while Instant::now() < arm_deadline {
            if exact_worker_deadline(
                session,
                host_clock_ms(),
                &mut when,
                &mut leeway,
                &mut arm_ptr,
            ) {
                break;
            }
            std::thread::yield_now();
        }
        assert!(
            !arm_ptr.is_null(),
            "no-revision arm turn must publish armed_deadline"
        );
        assert!(
            when >= 50_050.0 && when <= 50_200.0,
            "deadline must align with host clock epoch (~50_100 ms), got {when}"
        );

        // Queue a tap BEFORE firing the wake so an unrelated event runs ahead of the wake;
        // pending_wakes must not be stolen by the tap event.
        let tap_target = Target {
            revision: rev1.header.revision,
            node: tap_btn.node,
            generation: tap_btn.generation,
        };
        assert!(exact_worker_press(
            session,
            &tap_target,
            id_ptr,
            &mut queued
        ));

        let wake_at = (when + 20.0).ceil();
        HOST_MS.store(wake_at as usize, Ordering::Relaxed);
        let mut ran = false;
        assert!(exact_worker_wake(session, arm_ptr, wake_at, &mut ran));
        assert!(ran);
        crate::captured::exact_armed_deadline_release(arm_ptr);

        // Drain revisions until both tap and timer tick are observed, with no worker error.
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut saw_both = false;
        while Instant::now() < deadline {
            let rev = wait_revision(session, &wake);
            if revision_texts(&rev).iter().any(|t| t == "ticks:1 taps:1") {
                saw_both = true;
                break;
            }
        }
        assert!(
            saw_both,
            "expected both tap and timer tick to commit cleanly"
        );
        let mut err_len = 0;
        let err_ptr = exact_worker_error(session, &mut err_len);
        let err = std::str::from_utf8(slice::from_raw_parts(err_ptr, err_len)).unwrap();
        assert!(err.is_empty(), "expected no worker error, got: {err}");

        crate::captured::exact_shown_identity_release(id_ptr);
        exact_worker_free(session);
    }
}

#[test]
fn worker_session_drop_joins_thread_synchronizes_wake_and_avoids_busy_spin() {
    use std::sync::atomic::AtomicBool;

    let plan = contract::compile(
        r#"component App:
  state count = 0
  action inc:
    count = count + 1
  view:
    box:
      button press=inc:
        text "Go"
      text `${count}`
"#,
    )
    .unwrap();
    let bytes = plan.encode();

    struct DropTrack {
        wakes: AtomicUsize,
        dropped: AtomicBool,
        uaf_detected: AtomicBool,
    }
    unsafe extern "C" fn track_wake(ctx: *mut c_void) {
        let t = &*(ctx as *const DropTrack);
        if t.dropped.load(Ordering::SeqCst) {
            t.uaf_detected.store(true, Ordering::SeqCst);
        }
        t.wakes.fetch_add(1, Ordering::SeqCst);
    }
    unsafe extern "C" fn track_drop(ctx: *mut c_void) {
        let arc = Arc::from_raw(ctx as *const DropTrack);
        arc.dropped.store(true, Ordering::SeqCst);
    }

    let tracker = Arc::new(DropTrack {
        wakes: AtomicUsize::new(0),
        dropped: AtomicBool::new(false),
        uaf_detected: AtomicBool::new(false),
    });

    unsafe {
        let session = exact_worker_create_inputs(
            bytes.as_ptr(),
            bytes.len(),
            77,
            390.0,
            844.0,
            16.0,
            Some(measure_fixed),
            ptr::null_mut(),
        );
        assert!(!session.is_null());
        exact_worker_set_wake(
            session,
            Arc::into_raw(tracker.clone()) as *mut c_void,
            Some(track_wake),
            Some(track_drop),
        );

        // Wait for initial revision, then acknowledge so publish_seq advances with no revision.
        let ws = &mut *session.cast::<WorkerSession>();
        let rev = ws
            .take_waiting_ms(2_000)
            .expect("initial revision published");
        let ack = Acknowledgement {
            session: rev.header.session,
            revision: rev.header.revision,
            generation: rev.header.generation,
        };
        assert!(exact_worker_acknowledge(session, &ack));

        // Bump publish_seq while no revision is queued: `take_waiting_ms` must block on the
        // condvar rather than busy-spinning on `publish_seq != start_seq`.
        {
            let mut m = ws.meta.0.lock().unwrap();
            m.publish_seq = m.publish_seq.wrapping_add(1);
        }
        let start = Instant::now();
        let none = ws.take_waiting_ms(15);
        assert!(none.is_none());
        assert!(start.elapsed() >= Duration::from_millis(10));

        // Dropping the session joins the worker thread before releasing the wake context, so
        // no wake callback can execute after `track_drop`.
        exact_worker_free(session);
    }
    assert!(
        tracker.dropped.load(Ordering::SeqCst),
        "drop_fn must run when WorkerSession is freed"
    );
    assert!(
        !tracker.uaf_detected.load(Ordering::SeqCst),
        "wake callback must never observe a dropped context"
    );
}

#[test]
fn carrier_open_kept_strips_per_app_url_scheme() {
    let plan = contract::compile(
        r#"routes nav:
  home "/" Home
  search "/search" Search

component App:
  view:
    box:
      outlet nav

component Home:
  view:
    text "Home"

component Search:
  view:
    text "Search"
"#,
    )
    .unwrap();
    let bytes = plan.encode();
    let kept: &[u8] = &[];
    extern "C" {
        fn exact_clock_shown_create(
            bytes: *const u8,
            len: usize,
            id: u64,
            w: f32,
            h: f32,
            font: f32,
            measure: Option<Measure>,
            links: *mut c_void,
        ) -> *mut c_void;
        fn exact_clock_shown_carrier_open_kept(
            raw: *mut c_void,
            url: *const u8,
            url_len: usize,
            kept: *const u8,
            kept_len: usize,
        ) -> bool;
        fn exact_clock_shown_url(raw: *mut c_void, len: *mut usize) -> *const u8;
        fn exact_clock_shown_free(raw: *mut c_void);
    }
    unsafe {
        let links = crate::captured::exact_links_create_deferred();
        let session = exact_clock_shown_create(
            bytes.as_ptr(),
            bytes.len(),
            88,
            390.0,
            844.0,
            16.0,
            Some(measure_fixed),
            links,
        );
        assert!(!session.is_null());
        let url = b"exact3-shop:///search";
        let opened = exact_clock_shown_carrier_open_kept(
            session,
            url.as_ptr(),
            url.len(),
            kept.as_ptr(),
            kept.len(),
        );
        assert!(
            opened,
            "carrier_open_kept must strip exact3-<slug>:// scheme"
        );
        let mut len = 0usize;
        let ptr = exact_clock_shown_url(session, &mut len);
        let resolved = std::str::from_utf8(slice::from_raw_parts(ptr, len)).unwrap();
        assert_eq!(resolved, "/search");
        exact_clock_shown_free(session);
    }
}

#[test]
fn published_identifiers_come_from_the_taken_worker_revision() {
    extern "C" fn receive(ctx: *mut c_void, _slot: u32, id: u32, bytes: *const u8, len: usize) {
        if !bytes.is_null() {
            let output = unsafe { &mut *ctx.cast::<Vec<(u32, String)>>() };
            let text = unsafe { slice::from_raw_parts(bytes, len) };
            output.push((id, String::from_utf8_lossy(text).into_owned()));
        }
    }
    let bytes = contract::compile("component App:\n  view:\n    text \"Hello\" testId=\"ready\"\n")
        .unwrap()
        .encode();
    unsafe {
        let s = exact_worker_create_inputs(
            bytes.as_ptr(),
            bytes.len(),
            10,
            390.,
            700.,
            16.,
            Some(measure_fixed),
            ptr::null_mut(),
        );
        let wake = attach_wake(s);
        let rev = wait_revision(s, &wake);
        {
            let session = &*s.cast::<WorkerSession>();
            let mut meta = session.meta.0.lock().unwrap();
            let frame = meta.appkit.visible.as_ref().unwrap();
            assert!(frame.shown.is_some());
            assert!(frame.quiet.is_empty(), "static text has no scroll interval");
            // A newer, empty frame must not leak into the current projection.
            meta.appkit.pending = Some(Arc::new(mac::Frame::default()));
        }
        let mut names = Vec::<(u32, String)>::new();
        let ctx = ptr::from_mut(&mut names).cast();
        let cursor = exact_worker_identifiers(s, ptr::null_mut(), ctx, receive);
        let initial = std::mem::take(&mut names);
        let cursor = exact_worker_identifiers(s, cursor, ctx, receive);
        exact_apple_session::identifiers::exact_identifier_cursor_free(cursor.cast());
        exact_worker_free(s);
        assert!(initial
            .iter()
            .any(|(id, name)| name == "ready" && rev.nodes.iter().any(|n| n.node == *id)));
        assert!(names.is_empty(), "repeated an unchanged projection");
    }
}
