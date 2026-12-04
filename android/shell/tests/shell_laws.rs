//! Build-host concurrency, boundary-table, geometry, and input tests for `android/shell` (LLP 1183.014 S0).

use exact_android_shell::{
    compute_view_facts, verify_java_source, Crossing, EndWaitResult, FocusTracker, InputItem,
    InputQueue, KeyAction, LaunchInfo, LifecycleKind, PointerPhase, PointerSample, PressureLevel,
    RawViewFacts, ViewInsets, WallClock, WindowId, MAX_INPUT_QUEUE, MAX_LIFECYCLE_EDGES,
};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Barrier, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

fn test_launch() -> LaunchInfo {
    LaunchInfo {
        game_name: Some("drift".into()),
        files_dir: "/tmp/exact-android-test".into(),
        wall_clock: WallClock::new(1_700_000_000_000_000_000, 1_000_000_000),
    }
}

fn raw_facts(w: u32, h: u32, density: f32) -> RawViewFacts {
    RawViewFacts {
        width_px: w,
        height_px: h,
        density,
        safe_insets_px: ViewInsets {
            left: 0,
            top: 84,
            right: 0,
            bottom: 42,
        },
    }
}

#[test]
fn java_class_matches_native_table_and_digest() {
    let java_src = include_str!("../java/org/exact/game/GameActivity.java");
    verify_java_source(java_src).expect("GameActivity.java must match Rust JNI table and digest");
}

#[test]
fn seeded_java_table_mismatch_is_refused() {
    let java_src = include_str!("../java/org/exact/game/GameActivity.java");
    let broken_digest = java_src.replace("TABLE_DIGEST = ", "TABLE_DIGEST = 1 + ");
    assert!(verify_java_source(&broken_digest).is_err());

    let broken_sig = java_src.replace(
        "nativeSurfaceDestroyed(long shell, long windowId)",
        "nativeSurfaceDestroyed(long shell, int windowId)",
    );
    assert!(verify_java_source(&broken_sig).is_err());
}

#[test]
fn view_facts_exact_pixels_across_all_sizes_and_phone_densities() {
    // LLP 1183.014 N7: walk every pixel dimension 1..=8192 across phone densities.
    let densities: &[f32] = &[
        1.0, 1.25, 1.33, 1.5, 1.75, 2.0, 2.25, 2.5, 2.625, 2.75, 3.0, 3.25, 3.5, 4.0,
    ];
    for &density in densities {
        for px in 1u32..=8192 {
            let computed = compute_view_facts(RawViewFacts {
                width_px: px,
                height_px: px,
                density,
                safe_insets_px: ViewInsets::default(),
            });
            let round_w = (computed.points[0] * computed.scale).round() as u32;
            let round_h = (computed.points[1] * computed.scale).round() as u32;
            assert_eq!(
                round_w, px,
                "width mismatch at px={px}, density={density}: points={}",
                computed.points[0]
            );
            assert_eq!(round_h, px);
        }
    }

    // Union by side of system bars and cutout (N7).
    let bars = ViewInsets {
        left: 0,
        top: 72,
        right: 0,
        bottom: 48,
    };
    let cutout = ViewInsets {
        left: 16,
        top: 96,
        right: 12,
        bottom: 0,
    };
    let union = ViewInsets::union(bars, cutout);
    assert_eq!(
        union,
        ViewInsets {
            left: 16,
            top: 96,
            right: 12,
            bottom: 48
        }
    );
}

struct LevelWake {
    pair: (Mutex<bool>, Condvar),
}

impl LevelWake {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            pair: (Mutex::new(false), Condvar::new()),
        })
    }

    fn signal(&self) {
        let (lock, cv) = &self.pair;
        *lock.lock().unwrap() = true;
        cv.notify_all();
    }

    fn wait_and_clear(&self, timeout: Duration) -> bool {
        let (lock, cv) = &self.pair;
        let mut guard = lock.lock().unwrap();
        let deadline = Instant::now() + timeout;
        while !*guard {
            let now = Instant::now();
            if now >= deadline {
                return false;
            }
            let (g, _) = cv.wait_timeout(guard, deadline - now).unwrap();
            guard = g;
        }
        *guard = false;
        true
    }
}

#[test]
fn window_end_wake_before_during_and_after_park() {
    // Test all three wake timings (before park, during park, after park) with real threads (S0, N4).
    for mode in 0..3 {
        let crossing = Crossing::<u32>::with_bound(
            test_launch(),
            PressureLevel::Nominal,
            Duration::from_millis(500),
        );
        let wake = LevelWake::new();
        let wake_cb = Arc::clone(&wake);
        crossing.register_wake(Arc::new(move || wake_cb.signal()));

        let win_id = crossing.surface_created(42, raw_facts(1080, 2400, 2.75), 2_000_000_000);
        let batch = crossing.poll_frame_batch();
        assert_eq!(batch.new_window.unwrap().id, win_id);
        // Drain initial wake before entering phase-specific test.
        let _ = wake.wait_and_clear(Duration::from_millis(10));

        let barrier = Arc::new(Barrier::new(2));
        let crossing_f = Arc::clone(&crossing);
        let wake_f = Arc::clone(&wake);
        let barrier_f = Arc::clone(&barrier);

        let frame = thread::spawn(move || {
            if mode == 0 {
                // Before park: main thread signals first, frame thread parks afterwards.
                barrier_f.wait();
                thread::sleep(Duration::from_millis(15));
                assert!(wake_f.wait_and_clear(Duration::from_millis(300)));
            } else if mode == 1 {
                // During park: frame thread enters park right as main thread signals.
                barrier_f.wait();
                assert!(wake_f.wait_and_clear(Duration::from_millis(300)));
            } else {
                // After park: frame thread is already parked before main signals.
                barrier_f.wait();
                assert!(wake_f.wait_and_clear(Duration::from_millis(300)));
            }
            let b = crossing_f.poll_frame_batch();
            assert_eq!(b.pending_end, Some(win_id));
            crossing_f.complete_window_end(win_id);
        });

        barrier.wait();
        if mode == 2 {
            thread::sleep(Duration::from_millis(15));
        }
        assert_eq!(crossing.surface_destroyed(win_id), EndWaitResult::Released);
        frame.join().unwrap();
        assert_eq!(crossing.pending_end(), None);
    }
}

#[test]
fn lifecycle_edges_ordered_and_never_merged_under_stalled_frame_thread() {
    // LLP 1183.014 N5: stop@1, start@2, stop@9, start@10 while frame thread is stalled
    // must arrive as 4 separate edges in exact order with monotonic wall times.
    let crossing = Crossing::<u32>::new(test_launch(), PressureLevel::Nominal);
    crossing.push_lifecycle(LifecycleKind::Stop, 1_000_000_001);
    crossing.push_lifecycle(LifecycleKind::Start, 1_000_000_002);
    crossing.push_lifecycle(LifecycleKind::Stop, 1_000_000_009);
    crossing.push_lifecycle(LifecycleKind::Start, 1_000_000_010);

    let batch = crossing.poll_frame_batch();
    assert_eq!(batch.lifecycle_overflow, 0);
    let kinds: Vec<_> = batch.lifecycle.iter().map(|e| e.kind).collect();
    assert_eq!(
        kinds,
        vec![
            LifecycleKind::Stop,
            LifecycleKind::Start,
            LifecycleKind::Stop,
            LifecycleKind::Start,
        ]
    );
    let wall_deltas: Vec<_> = batch
        .lifecycle
        .iter()
        .map(|e| e.wall_time_ns - 1_700_000_000_000_000_000)
        .collect();
    assert_eq!(wall_deltas, vec![1, 2, 9, 10]);
}

#[test]
fn lifecycle_overflow_law_never_silently_drops() {
    let crossing = Crossing::<u32>::new(test_launch(), PressureLevel::Nominal);
    crossing.push_lifecycle(LifecycleKind::Stop, 1_000_000_001);
    for i in 0..(MAX_LIFECYCLE_EDGES + 10) {
        let kind = if i % 2 == 0 {
            LifecycleKind::Start
        } else {
            LifecycleKind::Stop
        };
        crossing.push_lifecycle(kind, 1_000_000_002 + i as u64);
    }
    crossing.push_lifecycle(LifecycleKind::Destroy, 2_000_000_000);

    let batch = crossing.poll_frame_batch();
    assert!(
        batch.destroyed,
        "Destroy must remain sticky even on overflow"
    );
    assert_eq!(batch.lifecycle.len(), MAX_LIFECYCLE_EDGES);
    assert_eq!(batch.lifecycle_overflow, 12);
    assert_eq!(batch.lifecycle[0].kind, LifecycleKind::Stop);
    assert_eq!(batch.lifecycle.last().unwrap().kind, LifecycleKind::Destroy);
}

#[test]
fn superseded_window_and_missed_bound_laws() {
    // N4: missed bound leaves pending_end true, counts timeout; late completion of
    // an older window never acknowledges a newer window.
    let crossing = Crossing::<u32>::with_bound(
        test_launch(),
        PressureLevel::Nominal,
        Duration::from_millis(30),
    );
    let w1 = crossing.surface_created(1, raw_facts(800, 600, 2.0), 1_000_000_100);
    let _ = crossing.poll_frame_batch(); // Frame thread owns w1.

    // Frame thread is stalled -> surfaceDestroyed(w1) hits bound.
    assert_eq!(crossing.surface_destroyed(w1), EndWaitResult::TimedOut);
    assert_eq!(crossing.window_end_timeouts(), 1);
    assert_eq!(crossing.pending_end(), Some(w1));

    // Newer window w2 arrives while w1 is still ending.
    let w2 = crossing.surface_created(2, raw_facts(1080, 2400, 3.0), 1_000_000_200);
    assert!(w2 > w1);

    // Frame thread finishes releasing w1 and then attaches w2.
    crossing.complete_window_end(w1);
    assert_eq!(crossing.pending_end(), None);
    let batch = crossing.poll_frame_batch();
    assert_eq!(batch.new_window.unwrap().id, w2);

    // Now w2 is destroyed on a background thread; calling complete_window_end(w1)
    // again must NOT wake w2's waiter!
    let c2 = Arc::clone(&crossing);
    let waiter = thread::spawn(move || c2.surface_destroyed(w2));
    thread::sleep(Duration::from_millis(10));
    crossing.complete_window_end(w1);
    assert_eq!(crossing.pending_end(), Some(w2));
    crossing.complete_window_end(w2);
    assert_eq!(waiter.join().unwrap(), EndWaitResult::Released);
}

#[test]
fn input_queue_coalesces_moves_reserves_releases_and_preserves_focus_loss() {
    let mut q = InputQueue::new();
    // Push a Down and 50 Moves for pointer 0 -> Moves coalesce to 1 entry.
    assert!(q.push_pointer(PointerSample {
        pointer_id: 0,
        phase: PointerPhase::Down,
        x_px: 10.0,
        y_px: 20.0,
        time_ns: 100,
    }));
    for i in 1..=50 {
        assert!(q.push_pointer(PointerSample {
            pointer_id: 0,
            phase: PointerPhase::Move,
            x_px: 10.0 + i as f32,
            y_px: 20.0,
            time_ns: 100 + i,
        }));
    }
    assert_eq!(q.len(), 2, "50 pending moves must coalesce into 1");

    // Fill queue with distinct key downs until capacity reservation stops new downs.
    let mut admitted_keys = Vec::new();
    for k in 1..=MAX_INPUT_QUEUE as i32 {
        if q.push_key(k, k, KeyAction::Down, 0, 1000 + k as u64) {
            admitted_keys.push(k);
        }
    }
    assert!(
        q.dropped_downs() > 0,
        "new downs must be refused before exhausting release room"
    );

    // Every admitted key's Up and pointer 0's Up must still fit!
    assert!(q.push_pointer(PointerSample {
        pointer_id: 0,
        phase: PointerPhase::Up,
        x_px: 60.0,
        y_px: 20.0,
        time_ns: 5000,
    }));
    for k in admitted_keys {
        assert!(
            q.push_key(k, k, KeyAction::Up, 0, 6000 + k as u64),
            "reserved release for key {k} must never be dropped"
        );
    }

    // Focus loss ALWAYS fits in stream order using the reserved loss slot.
    assert!(q.push_focus(false, 9000));
    let mut drained = Vec::new();
    q.drain(&mut drained);
    assert_eq!(
        drained.last(),
        Some(&InputItem::Focus {
            focused: false,
            time_ns: 9000
        })
    );
}

#[test]
fn focus_derived_from_resumed_and_window_focus_in_any_order() {
    // Order A: Resume then WindowFocus(true) -> single Focus(true); WindowFocus(false) -> Focus(false).
    let mut f = FocusTracker::new();
    assert_eq!(f.set_resumed(true), None);
    assert_eq!(f.set_window_focused(true), Some(true));
    assert_eq!(f.set_window_focused(false), Some(false));
    assert_eq!(f.set_resumed(false), None);

    // Order B: WindowFocus(true) then Resume -> single Focus(true); Pause -> Focus(false).
    let mut f2 = FocusTracker::new();
    assert_eq!(f2.set_window_focused(true), None);
    assert_eq!(f2.set_resumed(true), Some(true));
    assert_eq!(f2.set_resumed(false), Some(false));
    assert_eq!(f2.set_window_focused(false), None);
}

#[test]
fn q5_interleaved_race_schedule_both_orders() {
    // LLP 1183.014 §5 Q5: stop; stop without start; old window end + timeout; new window while
    // resting; Activity recreated/destroyed — verify in both race orders that an old completion
    // never releases the new window and every wait ends within its bound.
    for new_window_first in [false, true] {
        let crossing = Crossing::<u32>::with_bound(
            test_launch(),
            PressureLevel::Nominal,
            Duration::from_millis(25),
        );
        let wake_hits = Arc::new(AtomicUsize::new(0));
        let wake_hits_cb = Arc::clone(&wake_hits);
        crossing.register_wake(Arc::new(move || {
            wake_hits_cb.fetch_add(1, Ordering::SeqCst);
        }));

        // Initial window attached by frame thread.
        let w1 = crossing.surface_created(1, raw_facts(720, 1280, 2.0), 1_000_000_010);
        let b0 = crossing.poll_frame_batch();
        assert_eq!(b0.new_window.unwrap().id, w1);

        // Stop with no start yet, then w1 ends and times out because frame thread is busy.
        crossing.push_lifecycle(LifecycleKind::Stop, 1_000_000_020);
        assert_eq!(crossing.surface_destroyed(w1), EndWaitResult::TimedOut);

        let w2 = if new_window_first {
            // New window created before frame thread finishes w1's detach.
            let w2 = crossing.surface_created(2, raw_facts(1080, 2400, 3.0), 1_000_000_030);
            crossing.complete_window_end(w1);
            w2
        } else {
            // Frame thread finishes w1's detach, rests, then w2 arrives.
            crossing.complete_window_end(w1);
            crossing.surface_created(2, raw_facts(1080, 2400, 3.0), 1_000_000_030)
        };

        // Frame thread drains w2 and processes Stop.
        let b1 = crossing.poll_frame_batch();
        assert_eq!(b1.new_window.unwrap().id, w2);
        assert!(b1.lifecycle.iter().any(|e| e.kind == LifecycleKind::Stop));

        // Frame thread thread exits on Destroy while a surfaceDestroyed(w2) is waiting.
        let c_frame = Arc::clone(&crossing);
        let exiting = Arc::new(AtomicBool::new(false));
        let exiting_f = Arc::clone(&exiting);
        let t = thread::spawn(move || {
            while !exiting_f.load(Ordering::SeqCst) {
                thread::sleep(Duration::from_millis(2));
            }
            c_frame.complete_window_end(w2);
            c_frame.mark_frame_thread_exited();
        });
        exiting.store(true, Ordering::SeqCst);
        assert_eq!(crossing.surface_destroyed(w2), EndWaitResult::Released);
        crossing.push_lifecycle(LifecycleKind::Destroy, 1_000_000_040);
        t.join().unwrap();
        assert!(wake_hits.load(Ordering::SeqCst) > 0);
        assert_eq!(crossing.pending_end(), None);
        assert_eq!(WindowId(w2.0), w2);
    }
}
