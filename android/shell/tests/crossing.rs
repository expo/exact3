use exact_android_shell::*;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

#[cfg(unix)]
mod diagnostics;

const BOUND: Duration = Duration::from_secs(1);

fn raw(width_px: u32) -> RawViewFacts {
    RawViewFacts {
        width_px,
        height_px: 200,
        density: 2.625,
        status: Insets([20, 0, 3, 0]),
        navigation: Insets([0, 0, 0, 17]),
        caption: Insets([0, 10, 0, 0]),
        cutout: Insets([4, 15, 9, 17]),
    }
}

struct Owner(u32, Sender<u32>);

impl Drop for Owner {
    fn drop(&mut self) {
        self.1.send(self.0).unwrap();
    }
}

fn held_window() -> (
    MainHandle<Owner>,
    FrameHandle<Owner>,
    Window<Owner>,
    Receiver<u32>,
) {
    let (main, mut frame) = ShellCrossing::with_bound(BOUND).split();
    let (send, drops) = channel();
    let id = main
        .open_window(Owner(1, send), raw(100), 100, 100)
        .unwrap();
    let window = frame.drain().window.unwrap();
    assert_eq!(window.id(), id);
    (main, frame, window, drops)
}

#[derive(Default)]
struct Latch {
    latched: std::sync::Mutex<bool>,
    ready: std::sync::Condvar,
}

impl Latch {
    fn signal(&self) {
        *self.latched.lock().unwrap() = true;
        self.ready.notify_one();
    }

    fn park(&self, entering: impl FnOnce()) {
        let latched = self.latched.lock().unwrap();
        entering();
        let (mut latched, _) = self
            .ready
            .wait_timeout_while(latched, BOUND, |value| !*value)
            .unwrap();
        assert!(*latched, "window end did not wake the frame");
        *latched = false;
    }
}

#[test]
fn window_end_wakes_before_during_and_after_park() {
    for schedule in ["before", "during", "after"] {
        let (main, frame, window, drops) = held_window();
        let id = window.id();
        let wake = Arc::new(Latch::default());
        let (wake_sent, signalled) = channel();
        let callback = wake.clone();
        frame.register_wake(Arc::new(move || {
            callback.signal();
            let _ = wake_sent.send(());
        }));
        let (ready, entered) = channel();
        let worker = thread::spawn(move || {
            let _frame = frame;
            match schedule {
                "before" => {
                    ready.send(()).unwrap();
                    signalled.recv_timeout(BOUND).unwrap();
                    wake.park(|| {});
                }
                "during" => wake.park(|| ready.send(()).unwrap()),
                "after" => {
                    wake.signal();
                    wake.park(|| {});
                    ready.send(()).unwrap();
                    signalled.recv_timeout(BOUND).unwrap();
                    wake.park(|| {});
                }
                _ => unreachable!(),
            }
            assert!(window.end_requested(), "{schedule}");
            drop(window);
        });
        entered.recv_timeout(BOUND).unwrap();
        let started = Instant::now();
        let outcome = main.surface_destroyed(&id, 200);
        let elapsed = started.elapsed();
        assert_eq!(outcome, WaitOutcome::Completed, "{schedule}");
        assert!(
            elapsed <= BOUND + Duration::from_millis(100),
            "{schedule}: holder took {elapsed:?} against a {BOUND:?} bound"
        );
        assert_eq!(
            drops.try_recv().unwrap(),
            1,
            "{schedule} dropped before reply"
        );
        worker.join().unwrap();
    }
}

fn input(at_ns: u64, id: i32, phase: Phase) -> Input {
    Input::Pointer(PointerSample {
        id,
        phase,
        at_ns,
        x_px: at_ns as f32,
        y_px: 5.0,
        density: 1.0,
        primary: false,
    })
}

fn edge(main: &MainHandle<impl Send + 'static>, event: Lifecycle, at_ns: u64) -> bool {
    main.lifecycle(event, at_ns, at_ns)
}

fn focus(main: &MainHandle<impl Send + 'static>) {
    assert!(edge(main, Lifecycle::Resume, 1));
    assert!(edge(main, Lifecycle::WindowFocus(true), 2));
}

fn fill(main: &MainHandle<impl Send + 'static>) {
    focus(main);
    for id in 0..31 {
        assert!(main.input(input(3, id, Phase::Down)));
    }
    assert!(!main.input(input(4, 31, Phase::Down)));
    for id in 0..31 {
        assert!(main.input(input(5, id, Phase::Up)));
    }
    assert!(edge(main, Lifecycle::Pause, 6));
}

fn key(at_ns: u64, code: i32, scan_code: i32, phase: Phase) -> Input {
    Input::Key(KeySample {
        device: 1,
        code,
        scan_code,
        phase,
        at_ns,
        repeat_count: 0,
    })
}

#[test]
fn key_moves_are_refused_with_or_without_a_hold() {
    let (main, mut frame) = ShellCrossing::<()>::new().split();
    focus(&main);
    frame.drain();
    for scan_code in [0, 42] {
        let movement = key(4, 7, scan_code, Phase::Move);
        assert!(!main.input(movement));
        let down = key(3, 7, scan_code, Phase::Down);
        let up = key(5, 7, scan_code, Phase::Up);
        assert!(main.input(down));
        assert!(!main.input(movement));
        assert!(main.input(up));
        assert_eq!(frame.drain().inputs, [down, up]);
    }
}

#[test]
fn a_held_key_handles_repeat_even_when_the_ring_has_no_room() {
    let (main, mut frame) = ShellCrossing::<()>::new().split();
    focus(&main);
    frame.drain();
    let down = KeySample {
        device: 1,
        code: 0,
        scan_code: 7,
        phase: Phase::Down,
        at_ns: 3,
        repeat_count: 0,
    };
    assert!(main.input(Input::Key(down)));
    let expected = (0..(INPUT_CAPACITY / 2) as i32 - 1)
        .map(|id| input(4, id, Phase::Down))
        .collect::<Vec<_>>();
    for &down in &expected {
        assert!(main.input(down));
    }
    let (wake, signalled) = channel();
    frame.register_wake(Arc::new(move || wake.send(()).unwrap()));
    signalled.recv_timeout(BOUND).unwrap();
    assert!(
        main.input(Input::Key(KeySample {
            at_ns: 5,
            repeat_count: 1,
            ..down
        })),
        "held repeat fell through"
    );
    assert!(!main.input(key(5, 0, 8, Phase::Down)));
    assert!(signalled.try_recv().is_err(), "a repeat signalled work");

    let up = key(6, 0, 7, Phase::Up);
    assert!(main.input(up));
    let events = frame.drain().inputs;
    assert_eq!(
        events.into_iter().collect::<Vec<_>>(),
        [vec![Input::Key(down)], expected, vec![up]].concat()
    );
    assert!(!main.input(up));
}

#[test]
fn a_foreign_window_id_cannot_update_or_end_a_window() {
    let (a, mut frame_a) = ShellCrossing::with_bound(Duration::ZERO).split();
    let (b, mut frame_b) = ShellCrossing::with_bound(Duration::ZERO).split();
    let foreign = a.open_window(1, raw(1), 100, 100).unwrap();
    let local = b.open_window(2, raw(2), 100, 100).unwrap();
    assert!(!b.update_facts(&foreign, raw(99)));
    assert_eq!(
        b.surface_destroyed(&foreign, 200),
        WaitOutcome::UnknownWindow
    );
    let batch = frame_b.drain();
    assert_eq!(batch.facts, Some((local, raw(2))));
    let window = batch.window.unwrap();
    assert!(!window.end_requested());
    assert_eq!(*window.owner(), 2);
    assert_eq!(*frame_a.drain().window.unwrap().owner(), 1);
}

#[test]
fn moves_on_both_sides_of_a_key_are_delivered_in_order() {
    let (main, mut frame) = ShellCrossing::<()>::new().split();
    focus(&main);
    frame.drain();
    let down = input(0, 1, Phase::Down);
    let first = input(10, 1, Phase::Move);
    let key = key(11, 0, 7, Phase::Down);
    let latest = input(20, 1, Phase::Move);
    for event in [down, first, key, latest] {
        assert!(main.input(event));
    }
    assert_eq!(frame.drain().inputs, [down, first, key, latest]);
}

#[test]
fn unknown_logical_keys_release_by_scan_code_and_zero_uses_key_code() {
    let (main, mut frame) = ShellCrossing::<()>::new().split();
    focus(&main);
    frame.drain();
    let identities = [(0, 29), (0, 30), (29, 0), (30, 0)];
    let mut expected = Vec::new();
    for (phase, at) in [(Phase::Down, 3), (Phase::Up, 4)] {
        for (code, scan) in identities {
            let event = key(at, code, scan, phase);
            assert!(main.input(event), "{event:?}");
            expected.push(event);
        }
    }
    assert_eq!(frame.drain().inputs, expected);
}

#[test]
fn full_ring_preserves_both_stamped_focus_transitions() {
    let (main, mut frame) = ShellCrossing::<()>::new().split();
    fill(&main);
    assert!(main.lifecycle(Lifecycle::Resume, 700, 7));
    assert!(main.lifecycle(Lifecycle::Pause, 800, 8));
    assert!(!main.input(input(9, 1, Phase::Down)));
    let full = frame.drain();
    assert_eq!(full.inputs.len(), INPUT_CAPACITY);
    assert_eq!(
        full.inputs.back(),
        Some(&Input::Focus {
            focused: false,
            at_ns: 6,
            wall_ns: 6,
        })
    );
    assert_eq!(
        frame.drain().inputs,
        [
            Input::Focus {
                focused: true,
                at_ns: 7,
                wall_ns: 700,
            },
            Input::Focus {
                focused: false,
                at_ns: 8,
                wall_ns: 800,
            },
        ]
    );
}

#[test]
fn full_lifecycle_fifo_still_revokes_focus_and_releases_keys_and_pointers() {
    let (main, mut frame) = ShellCrossing::<()>::new().split();
    focus(&main);
    frame.drain();
    let pointer_down = input(3, 1, Phase::Down);
    let key_down = key(4, 0, 7, Phase::Down);
    assert!(main.input(pointer_down));
    assert!(main.input(key_down));
    for at in 5..5 + LIFECYCLE_CAPACITY as u64 - 1 {
        assert!(edge(&main, Lifecycle::TrimMemory(1), at));
    }
    assert!(!main.lifecycle(Lifecycle::WindowFocus(false), 700, 70));
    assert!(!main.input(input(71, 2, Phase::Down)));
    assert!(!main.input(key(72, 0, 8, Phase::Down)));
    let overflow = frame.drain();
    assert_eq!(overflow.lifecycle_overflow, 1);
    assert_eq!(overflow.lifecycle.len(), LIFECYCLE_CAPACITY - 1);
    assert_eq!(
        overflow.inputs,
        [
            pointer_down,
            key_down,
            Input::Focus {
                focused: false,
                at_ns: 70,
                wall_ns: 700,
            }
        ]
    );
    assert!(edge(&main, Lifecycle::WindowFocus(true), 73));
    assert!(!main.input(input(74, 1, Phase::Up)));
    assert!(!main.input(key(75, 0, 7, Phase::Up)));
    assert!(main.input(pointer_down));
    assert!(main.input(key_down));
}

#[test]
fn full_input_ring_cannot_delay_a_window_end() {
    let (main, mut frame, window, drops) = held_window();
    let id = window.id();
    fill(&main);
    let wake = Arc::new(Latch::default());
    let signal = wake.clone();
    frame.register_wake(Arc::new(move || signal.signal()));
    wake.park(|| {});
    let (ready, parked) = channel();
    let worker = thread::spawn(move || {
        wake.park(|| ready.send(()).unwrap());
        assert!(window.end_requested());
        assert_eq!(frame.drain().inputs.len(), 64);
        drop(window);
    });
    parked.recv_timeout(BOUND).unwrap();
    assert_eq!(main.surface_destroyed(&id, 200), WaitOutcome::Completed);
    assert_eq!(drops.try_recv().unwrap(), 1);
    worker.join().unwrap();
}

#[test]
fn superseded_unattached_owner_drops_before_the_next_frame() {
    let (main, mut frame) = ShellCrossing::with_bound(BOUND).split();
    let (send, drops) = channel();
    let first = main
        .open_window(Owner(1, send.clone()), raw(101), 100, 100)
        .unwrap();
    let second = main
        .open_window(Owner(2, send), raw(102), 100, 100)
        .unwrap();
    assert!(drops.try_recv().is_err());
    let new = frame.drain().window.unwrap();
    assert_eq!(main.surface_destroyed(&first, 200), WaitOutcome::Completed);
    assert_eq!(drops.try_recv().unwrap(), 1);
    assert_eq!(new.id(), second);
    assert!(drops.try_recv().is_err());
    drop(new);
    assert_eq!(drops.try_recv().unwrap(), 2);
}

#[test]
fn destroy_answers_the_waiting_holder_before_frame_teardown() {
    let (main, mut frame, window, drops) = held_window();
    let id = window.id();
    let (wake, signalled) = channel();
    frame.register_wake(Arc::new(move || {
        let _ = wake.send(());
    }));
    thread::scope(|scope| {
        let waiter = scope.spawn(|| main.surface_destroyed(&id, 200));
        signalled.recv_timeout(BOUND).unwrap();
        assert!(edge(&main, Lifecycle::Destroy, 10));
        assert!(window.end_requested());
        let batch = frame.drain();
        assert_eq!(
            batch.lifecycle,
            [StampedLifecycle {
                edge: Lifecycle::Destroy,
                at_ns: 10,
                input_ns: 10,
            }]
        );
        drop(window);
        assert_eq!(waiter.join().unwrap(), WaitOutcome::Completed);
        assert_eq!(drops.try_recv().unwrap(), 1);
    });
}

#[test]
fn lifecycle_overflow_counts_refusals_and_preserves_destroy() {
    let (main, mut frame) = ShellCrossing::<()>::new().split();
    for at in 0..63 {
        assert!(edge(&main, Lifecycle::TrimMemory(at as i32), at));
    }
    assert!(!edge(&main, Lifecycle::Resume, 63));
    assert!(!edge(&main, Lifecycle::WindowFocus(true), 64));
    assert!(edge(&main, Lifecycle::Destroy, 65));
    assert!(!edge(&main, Lifecycle::Start, 66));
    let batch = frame.drain();
    assert_eq!(batch.lifecycle_overflow, 2);
    assert_eq!(batch.lifecycle.len(), 64);
    for (at_ns, record) in batch.lifecycle.iter().take(63).enumerate() {
        assert_eq!(
            *record,
            StampedLifecycle {
                edge: Lifecycle::TrimMemory(at_ns as i32),
                input_ns: at_ns as u64,
                at_ns: at_ns as u64
            }
        );
    }
    assert_eq!(batch.lifecycle.back().unwrap().edge, Lifecycle::Destroy);
    assert!(batch.inputs.is_empty());
    assert_eq!(frame.drain().lifecycle_overflow, 0);
}

#[test]
fn changed_facts_replace_pending_facts_and_stale_changes_refuse() {
    let (main, mut frame) = ShellCrossing::new().split();
    let first = main.open_window((), raw(1), 100, 100).unwrap();
    assert!(main.update_facts(&first, raw(2)));
    let batch = frame.drain();
    assert_eq!(batch.facts, Some((first.clone(), raw(2))));
    let old = batch.window.unwrap();
    let second = main.open_window((), raw(3), 100, 100).unwrap();
    assert!(!main.update_facts(&first, raw(9)));
    assert!(main.update_facts(&second, raw(4)));
    assert!(old.end_requested());
    let batch = frame.drain();
    assert_eq!(batch.window.unwrap().id(), second);
    assert_eq!(batch.facts, Some((second, raw(4))));
    assert!(frame.drain().facts.is_none());
}

#[test]
fn each_pointer_sample_keeps_its_admission_density_across_a_facts_change() {
    let (main, mut frame) = ShellCrossing::new().split();
    let before = RawViewFacts {
        density: 2.0,
        ..raw(200)
    };
    let id = main.open_window((), before, 100, 100).unwrap();
    focus(&main);
    assert!(main.input(input(100, 1, Phase::Down)));
    let after = RawViewFacts {
        density: 4.0,
        ..before
    };
    assert!(main.update_facts(&id, after));
    assert!(main.input(input(100, 2, Phase::Down)));

    let batch = frame.drain();
    assert_eq!(batch.facts, Some((id, after)));
    let points = batch.inputs.into_iter().filter_map(|input| match input {
        Input::Pointer(p) => Some((p.id, p.points())),
        _ => None,
    });
    assert_eq!(
        points.collect::<Vec<_>>(),
        [(1, [50.0, 2.5]), (2, [25.0, 1.25])]
    );
}

#[test]
fn a_touch_between_holders_keeps_the_last_view_density() {
    let (main, mut frame) = ShellCrossing::with_bound(Duration::ZERO).split();
    let before = RawViewFacts {
        density: 2.0,
        ..raw(200)
    };
    let first = main.open_window((), before, 100, 100).unwrap();
    focus(&main);
    let ready = frame.drain();
    assert_eq!(ready.facts, Some((first.clone(), before)));
    let owner = ready.window.unwrap();
    assert_eq!(main.surface_destroyed(&first, 200), WaitOutcome::TimedOut);

    assert!(main.input(input(100, 1, Phase::Down)));
    let gap = frame.drain();
    assert!(gap.facts.is_none() && gap.window.is_none());
    assert_eq!(gap.inputs.len(), 1);
    let Some(Input::Pointer(sample)) = gap.inputs.front() else {
        panic!("expected one pointer between holders");
    };
    assert_eq!(sample.points(), [50.0, 2.5]);
    drop(owner);

    let after = RawViewFacts {
        density: 4.0,
        ..before
    };
    let second = main.open_window((), after, 300, 300).unwrap();
    assert!(main.input(input(100, 1, Phase::Up)));
    let replacement = frame.drain();
    assert_eq!(replacement.facts, Some((second, after)));
    assert_eq!(replacement.inputs.len(), 1);
    assert!(matches!(
        replacement.inputs.front(),
        Some(Input::Pointer(sample)) if sample.phase == Phase::Up && sample.points() == [25.0, 1.25]
    ));
}

#[test]
fn derived_focus_follows_every_permutation() {
    use Lifecycle::{Pause, Resume, WindowFocus};
    let edges = [Resume, Pause, WindowFocus(true), WindowFocus(false)];
    for a in 0..4 {
        for b in 0..4 {
            for c in 0..4 {
                for d in 0..4 {
                    let order = [a, b, c, d];
                    if !(0..4).all(|i| order.contains(&i)) {
                        continue;
                    }
                    let (main, mut frame) = ShellCrossing::<()>::new().split();
                    for (at, i) in order.into_iter().enumerate() {
                        assert!(edge(&main, edges[i], at as u64));
                    }
                    let mut expected = Vec::new();
                    for i in 0..4 {
                        let prefix = &order[..=i];
                        let focused = prefix.iter().rfind(|&&j| j < 2) == Some(&0)
                            && prefix.iter().rfind(|&&j| j >= 2) == Some(&2);
                        let previously_focused =
                            matches!(expected.last(), Some(Input::Focus { focused: true, .. }));
                        if previously_focused != focused {
                            expected.push(Input::Focus {
                                focused,
                                at_ns: i as u64,
                                wall_ns: i as u64,
                            });
                        }
                    }
                    assert_eq!(frame.drain().inputs, expected, "{order:?}");
                }
            }
        }
    }
}

#[test]
fn a_cancel_releases_all_admitted_pointers() {
    let (main, mut frame) = ShellCrossing::<()>::new().split();
    focus(&main);
    for id in 0..31 {
        assert!(main.input(input(3, id, Phase::Down)));
    }
    for id in 0..30 {
        assert!(main.input(input(4, id, Phase::Up)));
    }
    assert!(main.input(Input::Cancel { at_ns: 5 }));
    assert!(edge(&main, Lifecycle::Pause, 6));
    let events = frame.drain().inputs;
    assert_eq!(events[62], Input::Cancel { at_ns: 5 });
    assert_eq!(
        events[63],
        Input::Focus {
            focused: false,
            at_ns: 6,
            wall_ns: 6,
        }
    );
}

/// Every holder extent with complementary axes, at dyadic and non-dyadic
/// densities. `fact` stands where a consumer reads the derived facts back.
fn holder_pixel_round_trip(
    fact: impl Fn(ViewFacts) -> ViewFacts,
) -> Result<usize, ([u32; 2], [u32; 2])> {
    let mut accepted = 0;
    for density in [1.0, 1.5, 2.0, 2.5, 2.625, 2.75, 3.0, 3.5, 4.0] {
        for size in 1..=8192 {
            let holder = [size, 8193 - size];
            let view = fact(
                RawViewFacts {
                    density,
                    height_px: holder[1],
                    ..raw(holder[0])
                }
                .derive()
                .unwrap(),
            );
            assert_eq!(view.pixels, holder);
            assert_eq!(view.density, density);
            assert_eq!(view.safe_area, [20, 15, 9, 17].map(|p| p as f32 / density));
            let pixels = view.points.map(|side| (side * view.density).round() as u32);
            if pixels != holder {
                return Err((holder, pixels));
            }
            accepted += 1;
        }
    }
    Ok(accepted)
}

#[test]
fn holder_pixels_round_trip_and_safe_area_is_per_side_union() {
    assert_eq!(holder_pixel_round_trip(|fact| fact), Ok(9 * 8192));
    assert!(RawViewFacts {
        density: f32::NAN,
        ..raw(1)
    }
    .derive()
    .is_none());
}

#[test]
fn seeded_wrong_points_break_the_round_trip_at_8192_pixels() {
    let mismatch = holder_pixel_round_trip(|mut fact| {
        if fact.points[1] == 8192.0 && fact.density == 1.0 {
            fact.points[1] -= 1.0;
        }
        fact
    });
    assert_eq!(mismatch, Err(([1, 8192], [1, 8191])));
}

#[test]
#[should_panic(expected = "left: [17.0, 20.0, 15.0, 9.0]")]
fn seeded_rotated_safe_area_sides_are_refused() {
    let _ = holder_pixel_round_trip(|mut fact| {
        fact.safe_area.rotate_right(1);
        fact
    });
}

#[test]
fn refused_and_duplicate_facts_leave_the_next_batch_quiet() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let (main, mut frame) = ShellCrossing::new().split();
    let id = main.open_window((), raw(1), 100, 100).unwrap();
    let initial = frame.drain();
    let wakes = Arc::new(AtomicUsize::new(0));
    let noticed = wakes.clone();
    frame.register_wake(Arc::new(move || {
        noticed.fetch_add(1, Ordering::Relaxed);
    }));
    assert!(!main.update_facts(
        &id,
        RawViewFacts {
            density: f32::NAN,
            ..raw(2)
        }
    ));
    assert!(main.update_facts(&id, raw(1)));
    assert_eq!(wakes.load(Ordering::Relaxed), 0);
    assert!(frame.drain().facts.is_none());
    assert_eq!(initial.facts, Some((id.clone(), raw(1))));
    assert!(main.update_facts(&id, raw(2)));
    assert_eq!(wakes.load(Ordering::Relaxed), 1);
    assert_eq!(frame.drain().facts, Some((id, raw(2))));
}

#[test]
fn subsumed_caption_change_is_delivered_even_with_identical_safe_area() {
    let before = RawViewFacts {
        status: Insets([0, 32, 0, 0]),
        caption: Insets([0, 20, 0, 0]),
        ..raw(100)
    };
    let after = RawViewFacts {
        caption: Insets([0, 24, 0, 0]),
        ..before
    };
    assert_eq!(before.derive(), after.derive());
    let (main, mut frame) = ShellCrossing::new().split();
    let id = main.open_window((), before, 100, 100).unwrap();
    let first = frame.drain();
    assert_eq!(first.facts, Some((id.clone(), before)));
    assert!(main.update_facts(&id, after));
    assert_eq!(frame.drain().facts, Some((id.clone(), after)));
    assert!(main.update_facts(&id, after));
    assert!(frame.drain().facts.is_none());
}

#[test]
fn aborting_the_frame_consumer_drops_a_pending_window_and_answers_its_holder() {
    let (main, frame) = ShellCrossing::new().split();
    let (send, drops) = channel();
    let id = main.open_window(Owner(1, send), raw(1), 100, 100).unwrap();
    drop(frame);
    assert_eq!(main.surface_destroyed(&id, 200), WaitOutcome::Completed);
    assert_eq!(drops.try_recv().unwrap(), 1);
    let (refused, refused_drops) = channel();
    assert!(main
        .open_window(Owner(2, refused), raw(2), 100, 100)
        .is_none());
    assert_eq!(refused_drops.try_recv().unwrap(), 2);
}

#[test]
fn a_full_input_stream_defers_regain_without_booking_a_release() {
    let (main, mut frame) = ShellCrossing::<()>::new().split();
    fill(&main);
    assert!(main.lifecycle(Lifecycle::Resume, 700, 7));
    assert!(!main.input(input(8, 1, Phase::Down)));
    let full = frame.drain();
    assert_eq!(full.inputs.len(), INPUT_CAPACITY);
    assert_eq!(
        full.inputs.back(),
        Some(&Input::Focus {
            focused: false,
            at_ns: 6,
            wall_ns: 6,
        })
    );
    assert_eq!(full.lifecycle.back().unwrap().at_ns, 700);
    assert!(main.input(input(9, 1, Phase::Down)));
    assert!(main.input(input(10, 1, Phase::Up)));
    assert_eq!(
        frame.drain().inputs,
        [
            Input::Focus {
                focused: true,
                at_ns: 7,
                wall_ns: 700,
            },
            input(9, 1, Phase::Down),
            input(10, 1, Phase::Up),
        ],
    );
}

#[test]
fn historical_and_current_samples_coalesce_by_pointer_id() {
    let (main, mut frame) = ShellCrossing::<()>::new().split();
    focus(&main);
    frame.drain();
    for sample in [
        input(10, 4, Phase::Down),
        input(12, 9, Phase::Down),
        input(21, 4, Phase::Move),
        input(21, 9, Phase::Move),
        input(22, 9, Phase::Move),
        input(22, 4, Phase::Move),
    ] {
        assert!(main.input(sample));
    }
    assert!(!main.input(input(20, 4, Phase::Move)));
    assert!(main.input(input(23, 9, Phase::Up)));
    assert!(main.input(input(24, 4, Phase::Up)));
    assert_eq!(
        frame.drain().inputs,
        [
            input(10, 4, Phase::Down),
            input(12, 9, Phase::Down),
            input(22, 9, Phase::Move),
            input(22, 4, Phase::Move),
            input(23, 9, Phase::Up),
            input(24, 4, Phase::Up),
        ],
    );
}

#[test]
fn holder_can_report_surface_destroyed_after_activity_destroy() {
    let (main, mut frame, window, dropped) = held_window();
    let id = window.id();
    let (posted, notice) = channel();
    frame.register_wake(Arc::new(move || posted.send(()).unwrap()));
    assert!(edge(&main, Lifecycle::Destroy, 10));
    notice.recv_timeout(BOUND).unwrap();
    assert!(window.end_requested());
    assert_eq!(frame.drain().lifecycle[0].edge, Lifecycle::Destroy);
    thread::scope(|scope| {
        let waiter = scope.spawn(|| main.surface_destroyed(&id, 200));
        notice.recv_timeout(BOUND).unwrap();
        drop(window);
        assert_eq!(waiter.join().unwrap(), WaitOutcome::Completed);
        assert_eq!(dropped.try_recv().unwrap(), 1);
    });
}

#[test]
fn only_controllers_with_admitted_samples_can_spend_a_removal_slot() {
    let (main, mut frame) = ShellCrossing::<()>::new().split();
    focus(&main);
    frame.drain();
    let axis = Input::PadAxis(PadAxisSample {
        device: 7,
        axis: 0,
        value: 0.75,
        at_ns: 3,
    });
    let removed = |device| Input::PadRemoved { device, at_ns: 4 };
    let button = |device| {
        Input::PadButton(PadButtonSample {
            device,
            button: 0,
            down: true,
            at_ns: 3,
        })
    };
    assert!(!main.input(removed(7)));
    assert!(!main.input(button(-1)));
    assert!(main.input(button(0)));
    assert!(main.input(axis));
    frame.drain();
    for _ in 0..INPUT_CAPACITY - 4 {
        assert!(main.input(axis));
    }
    assert!(!main.input(axis));
    assert!(!main.input(removed(9)));
    assert!(main.input(removed(7)));
    assert!(!main.input(removed(7)));
    assert!(main.input(removed(0)));
    let mut batch = frame.drain().inputs;
    assert_eq!(batch.len(), INPUT_CAPACITY - 2);
    assert_eq!(batch.pop_back(), Some(removed(0)));
    assert_eq!(batch.pop_back(), Some(removed(7)));
}
