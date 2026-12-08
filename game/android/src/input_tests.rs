use super::*;
use crate::KEY_TABLE;
use exact_android_shell::{KeySample, PointerSample};
use std::time::Instant;

fn key(device: i32, code: i32, phase: Phase, at_ns: u64) -> ShellInput {
    ShellInput::Key(KeySample {
        device,
        code,
        scan_code: 30,
        phase,
        at_ns,
        repeat_count: 0,
    })
}

fn pointer(phase: Phase, at_ns: u64, primary: bool) -> ShellInput {
    ShellInput::Pointer(PointerSample {
        id: 3,
        phase,
        at_ns,
        x_px: at_ns as f32,
        y_px: 4.0,
        density: 1.0,
        primary,
    })
}

/// Cost law of one adapter input: it reads at most two pending events (the
/// tail moves a move may replace), one held-key entry and that key's contacts (the
/// keyboards holding it), whatever the pending events `P` and held keys `K`.
/// With `n` keys held by keyboard 1 and their `n` downs pending, `apply`
/// takes six inputs; the result is the records each read.
fn visits_per_input(n: usize, apply: impl Fn(&mut AndroidInputAdapter, ShellInput)) -> Vec<usize> {
    let mut adapter = AndroidInputAdapter::new(1.0);
    adapter.set_resumed(true, HostTime(1), WallTime(1));
    adapter.set_window_focused(true, HostTime(2), WallTime(2));
    let codes: Vec<i32> = KEY_TABLE
        .iter()
        .map(|&(code, _)| code)
        .take(n + 1)
        .collect();
    for (at, &code) in codes[..n].iter().enumerate() {
        apply(&mut adapter, key(1, code, Phase::Down, 10 + at as u64));
    }
    apply(&mut adapter, pointer(Phase::Down, 100, true));
    assert_eq!(adapter.pending.len(), n + 1);
    let started = Instant::now();
    let inputs = [
        pointer(Phase::Move, 110, false),
        key(2, codes[0], Phase::Down, 120),
        key(1, codes[0], Phase::Up, 130),
        key(2, codes[0], Phase::Up, 140),
        key(1, codes[n], Phase::Down, 150),
        pointer(Phase::Up, 160, false),
    ];
    let visits = inputs
        .into_iter()
        .map(|input| {
            let before = adapter.visits;
            apply(&mut adapter, input);
            adapter.visits - before
        })
        .collect();
    println!(
        "{n} held and pending: {visits:?} records read in {:?}",
        started.elapsed()
    );
    assert_eq!(adapter.pending.len(), n + 5);
    visits
}

const BOUND: [usize; 6] = [1, 2, 3, 2, 1, 0];

fn law(n: usize, apply: impl Fn(&mut AndroidInputAdapter, ShellInput)) -> Result<(), Vec<usize>> {
    let visits = visits_per_input(n, apply);
    (visits == BOUND).then_some(()).ok_or(visits)
}

#[test]
fn an_adapter_input_reads_a_bounded_record_count_at_sizes_eightfold_apart() {
    for n in [3, 24] {
        law(n, AndroidInputAdapter::on_shell_input).unwrap();
    }
}

#[test]
fn seeded_scanning_every_held_key_per_input_is_refused() {
    fn scan_pending_tail(
        pending: &[AndroidEvent],
        anchor: [f32; 2],
        points: [f32; 2],
        full: bool,
        visits: &mut usize,
    ) -> Option<usize> {
        *visits += pending.len();
        replaced_moves(pending, anchor, points, full, &mut 0)
    }
    fn scan_held_keys<'a>(
        held_keys: &'a mut HashMap<i32, Vec<KeyContact>>,
        keycode: i32,
        visits: &mut usize,
    ) -> Option<&'a mut Vec<KeyContact>> {
        let mut matched = None;
        for (&code, contacts) in held_keys.iter_mut() {
            *visits += 1;
            if code == keycode {
                matched = Some(contacts);
            } else {
                *visits += contacts.len();
            }
        }
        matched
    }
    let scanning = |adapter: &mut AndroidInputAdapter, input| {
        adapter.on_shell_input_with(input, scan_pending_tail, scan_held_keys);
    };
    assert_eq!(law(3, scanning), Err(vec![4, 6, 7, 6, 4, 0]));
    assert_eq!(law(24, scanning), Err(vec![25, 48, 49, 48, 46, 0]));
}

/// The platform's focus returns, then a key goes down. `restored` makes the
/// adapter's world one restored from a save made while unfocused.
fn focus_then_key(restored: bool) -> Vec<AndroidEvent> {
    let mut adapter = AndroidInputAdapter::new(1.0);
    if restored {
        adapter.forget_world_focus();
    }
    let focus = ShellInput::Focus {
        focused: true,
        at_ns: 5,
        wall_ns: 1_005,
    };
    adapter.on_shell_input(focus);
    let (code, _) = KEY_TABLE[0];
    adapter.on_shell_input(key(1, code, Phase::Down, 10));
    adapter.drain()
}

#[test]
fn a_restored_world_is_given_the_first_focus_the_platform_reports() {
    let drained = focus_then_key(true);
    assert_eq!(
        drained.first(),
        Some(&AndroidEvent::Focus {
            at: HostTime(5),
            wall: WallTime(1_005),
            focused: true,
        })
    );
    assert_eq!(drained.len(), 2, "{drained:?}");
}

#[test]
fn seeded_a_restored_world_assumed_focused_never_hears_focus_return() {
    let drained = focus_then_key(false);
    assert!(
        !drained
            .iter()
            .any(|event| matches!(event, AndroidEvent::Focus { .. })),
        "{drained:?}"
    );
}

fn at(phase: Phase, at_ns: u64, x_px: f32) -> ShellInput {
    ShellInput::Pointer(PointerSample {
        x_px,
        ..match pointer(phase, at_ns, phase == Phase::Down) {
            ShellInput::Pointer(sample) => sample,
            _ => unreachable!(),
        }
    })
}

fn moved(at_ns: u64, x: f32) -> AndroidEvent {
    AndroidEvent::Pointer {
        at: HostTime(at_ns),
        phase: PointerPhase::Move,
        points: [x, 4.0],
    }
}

/// The adapter's events for `inputs` from a focused start, coalesced by `tail`.
fn coalesced(inputs: impl IntoIterator<Item = ShellInput>, tail: TailMove) -> Vec<AndroidEvent> {
    let mut adapter = AndroidInputAdapter::new(1.0);
    adapter.set_resumed(true, HostTime(1), WallTime(1));
    adapter.set_window_focused(true, HostTime(2), WallTime(2));
    for input in inputs {
        adapter.on_shell_input_with(input, tail, lookup_key);
    }
    adapter.drain()
}

/// A contact strays 20 points and returns to where it went down before one
/// drain: the drain keeps the farthest move before the latest, so the world
/// sees it strayed. A later contact that goes farther still keeps only that.
fn out_and_back(tail: TailMove) -> Result<(), String> {
    let drained = coalesced(
        [
            at(Phase::Down, 10, 100.0),
            at(Phase::Move, 11, 105.0),
            at(Phase::Move, 12, 120.0),
            at(Phase::Move, 13, 110.0),
            at(Phase::Move, 14, 100.0),
            at(Phase::Up, 15, 100.0),
            at(Phase::Down, 20, 100.0),
            at(Phase::Move, 21, 110.0),
            at(Phase::Move, 22, 105.0),
            at(Phase::Move, 23, 130.0),
            at(Phase::Up, 24, 130.0),
        ],
        tail,
    );
    let moves: Vec<_> = drained
        .into_iter()
        .filter(|event| matches!(event, AndroidEvent::Pointer { phase, .. } if *phase == PointerPhase::Move))
        .collect();
    if !moves.contains(&moved(12, 120.0)) {
        return Err(format!(
            "the drain lost how far the contact strayed: {moves:?}"
        ));
    }
    (moves == [moved(12, 120.0), moved(14, 100.0), moved(23, 130.0)])
        .then_some(())
        .ok_or(format!("the drain kept {moves:?}"))
}

#[test]
fn a_contact_that_strays_and_returns_before_a_drain_keeps_its_farthest_move() {
    out_and_back(replaced_moves).unwrap();
}

#[test]
fn seeded_replacing_the_tail_move_loses_how_far_the_contact_strayed() {
    fn replace_tail(
        pending: &[AndroidEvent],
        _: [f32; 2],
        _: [f32; 2],
        _: bool,
        v: &mut usize,
    ) -> Option<usize> {
        Some(usize::from(pending.last().is_some_and(|last| {
            *v += 1;
            matches!(last, AndroidEvent::Pointer { phase, .. } if *phase == PointerPhase::Move)
        })))
    }
    let why = out_and_back(replace_tail).unwrap_err();
    assert!(why.starts_with("the drain lost how far"), "{why}");
}

/// Cost law of coalescing: `n` moves swinging 20 points out and back between
/// drains leave at most two pending, at `n` eightfold apart.
fn swinging(n: u64, tail: TailMove) -> Result<(), usize> {
    let swings = (1..=n).map(|i| at(Phase::Move, 10 + i, 100.0 + 20.0 * (i % 2) as f32));
    let drained = coalesced(
        std::iter::once(at(Phase::Down, 10, 100.0)).chain(swings),
        tail,
    );
    println!("{n} swinging moves leave {} pending", drained.len() - 1);
    (drained[1..] == [moved(9 + n, 120.0), moved(10 + n, 100.0)])
        .then_some(())
        .ok_or(drained.len() - 1)
}

#[test]
fn swinging_moves_leave_two_pending_at_eight_and_sixty_four() {
    for n in [8, 64] {
        swinging(n, replaced_moves).unwrap();
    }
}

#[test]
fn seeded_keeping_every_swinging_move_exceeds_the_coalescing_bound() {
    for n in [8, 64] {
        // Within the pending bound, less the held contact's reserved release.
        let kept = swinging(n, |_, _, _, full, _| (!full).then_some(0)).unwrap_err();
        assert_eq!(kept, (n as usize).min(MAX_INPUTS - 2));
    }
}

/// No slot is left: a sealed move, thirty key presses and a move 20 points out
/// fill the pending bound with the held contact's release. A move back toward
/// where the contact went down takes the latest's place, so the world gets
/// the latest position.
fn full_return(tail: TailMove) -> Result<(), String> {
    let mut adapter = AndroidInputAdapter::new(1.0);
    adapter.set_resumed(true, HostTime(1), WallTime(1));
    adapter.set_window_focused(true, HostTime(2), WallTime(2));
    let (code, _) = KEY_TABLE[0];
    let presses = (0..30).flat_map(|i| {
        [Phase::Down, Phase::Up]
            .map(|phase| key(1, code, phase, 20 + 2 * i + u64::from(phase == Phase::Up)))
    });
    let inputs = [at(Phase::Down, 10, 100.0), at(Phase::Move, 11, 110.0)]
        .into_iter()
        .chain(presses)
        .chain([at(Phase::Move, 90, 120.0)]);
    for input in inputs {
        adapter.on_shell_input_with(input, tail, lookup_key);
    }
    assert_eq!(adapter.pending.len() + adapter.active_holds(), MAX_INPUTS);
    adapter.on_shell_input_with(at(Phase::Move, 91, 105.0), tail, lookup_key);
    let drained = adapter.drain();
    match drained.last() {
        Some(last) if *last == moved(91, 105.0) && drained.len() == MAX_INPUTS - 1 => Ok(()),
        last => Err(format!("the drain ended at {last:?}")),
    }
}

#[test]
fn a_full_adapter_takes_a_return_move_in_place_of_the_latest() {
    full_return(replaced_moves).unwrap();
}

#[test]
fn seeded_dropping_a_return_move_at_capacity_loses_the_latest_position() {
    fn refuse_when_full(
        pending: &[AndroidEvent],
        anchor: [f32; 2],
        points: [f32; 2],
        full: bool,
        visits: &mut usize,
    ) -> Option<usize> {
        let replaced = replaced_moves(pending, anchor, points, false, visits)?;
        (replaced != 0 || !full).then_some(replaced)
    }
    let why = full_return(refuse_when_full).unwrap_err();
    assert_eq!(
        why,
        format!("the drain ended at {:?}", Some(moved(90, 120.0)))
    );
}

/// Out, out again a hair farther in `f32` but not in the world's units (or
/// past where `f32` squares overflow), and back: the first is kept.
#[test]
fn a_tail_move_ranks_excursions_as_the_world_does() {
    let anchor = [0.0, 0.0];
    let event = |points| AndroidEvent::Pointer {
        at: HostTime(1),
        phase: PointerPhase::Move,
        points,
    };
    for (out, again) in [
        ([12.0, 1.0 / 64.0], [12.005, 0.0]),
        ([2e20, 0.0], [1e20, 0.0]),
    ] {
        let pending = [event(out)];
        assert_eq!(
            replaced_moves(&pending, anchor, again, false, &mut 0),
            Some(0)
        );
        let pending = [event(out), event(again)];
        assert_eq!(
            replaced_moves(&pending, anchor, anchor, false, &mut 0),
            Some(1)
        );
    }
    let raw = |[x, y]: [f32; 2]| x * x + y * y;
    assert!(raw([12.005, 0.0]) > raw([12.0, 1.0 / 64.0]));
    assert_eq!(raw([2e20, 0.0]), raw([1e20, 0.0]));
}
