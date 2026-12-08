use super::*;
use crate::input::{MotionInput, MoveSeed};
use crate::{Phase, PointerSample, INPUT_CAPACITY};
use std::collections::BTreeSet;

#[derive(Default)]
struct Read {
    lifecycle: VecDeque<StampedLifecycle>,
    inputs: VecDeque<Input>,
    visits: usize,
}

trait TestQueue {
    fn edge(&mut self, edge: Lifecycle, at_ns: u64);
    fn input(&mut self, event: Input) -> bool;
    fn drain(&mut self) -> Read;
}

struct Crossing(MainHandle<()>, FrameHandle<()>);

impl Crossing {
    fn new() -> Self {
        let (main, frame) = ShellCrossing::new().split();
        Self(main, frame)
    }
}

impl TestQueue for Crossing {
    fn edge(&mut self, edge: Lifecycle, at_ns: u64) {
        assert!(self.0.lifecycle(edge, at_ns, at_ns));
    }

    fn input(&mut self, event: Input) -> bool {
        self.0.input(event)
    }

    fn drain(&mut self) -> Read {
        let batch = self.1.drain();
        let visits = self.0 .0.shared.drain_visits.swap(0, Ordering::Relaxed);
        Read {
            lifecycle: batch.lifecycle,
            inputs: batch.inputs,
            visits,
        }
    }
}

enum Fault {
    MergeEdges,
    DrainMoves,
    OmitDrainVisits,
    SpendLossSlot,
}

struct FaultyQueue {
    fault: Fault,
    held: BTreeSet<i32>,
    queued: Read,
}

impl FaultyQueue {
    fn new(fault: Fault) -> Self {
        Self {
            fault,
            held: BTreeSet::new(),
            queued: Read::default(),
        }
    }
}

impl TestQueue for FaultyQueue {
    fn edge(&mut self, edge: Lifecycle, at_ns: u64) {
        if matches!(self.fault, Fault::MergeEdges) {
            self.queued.lifecycle.retain(|record| record.edge != edge);
        }
        self.queued.lifecycle.push_back(StampedLifecycle {
            edge,
            at_ns,
            input_ns: at_ns,
        });
        match edge {
            Lifecycle::WindowFocus(true) => {
                self.queued.inputs.push_back(Input::Focus {
                    focused: true,
                    at_ns,
                    wall_ns: at_ns,
                });
            }
            Lifecycle::Pause if self.queued.inputs.len() < INPUT_CAPACITY => {
                self.queued.inputs.push_back(Input::Focus {
                    focused: false,
                    at_ns,
                    wall_ns: at_ns,
                });
            }
            _ => {}
        }
    }

    fn input(&mut self, input: Input) -> bool {
        if matches!(self.fault, Fault::SpendLossSlot) {
            let Input::Pointer(sample) = input else {
                unreachable!()
            };
            let used = self.queued.inputs.len() + self.held.len();
            match sample.phase {
                Phase::Down if used + 2 <= INPUT_CAPACITY && self.held.insert(sample.id) => {}
                Phase::Move if used < INPUT_CAPACITY && self.held.contains(&sample.id) => {}
                Phase::Up if self.held.remove(&sample.id) => {}
                _ => return false,
            }
        }
        self.queued.inputs.push_back(input);
        true
    }

    fn drain(&mut self) -> Read {
        let mut read = std::mem::take(&mut self.queued);
        if matches!(self.fault, Fault::DrainMoves | Fault::OmitDrainVisits) {
            for event in std::mem::take(&mut read.inputs) {
                if matches!(self.fault, Fault::DrainMoves) {
                    read.visits += 1;
                }
                // The open run of moves keeps one per contact, its last.
                let mut run = read.inputs.iter().rev().take_while(|input| is_move(input));
                let same = run.position(|input| contact(input) == contact(&event));
                if let Some(back) = same.filter(|_| is_move(&event)) {
                    read.inputs.remove(read.inputs.len() - 1 - back);
                }
                read.inputs.push_back(event);
            }
        }
        read
    }
}

fn contact(input: &Input) -> Option<i32> {
    match input {
        Input::Pointer(sample) => Some(sample.id),
        _ => None,
    }
}

fn is_move(input: &Input) -> bool {
    matches!(
        input,
        Input::Pointer(PointerSample {
            phase: Phase::Move,
            ..
        })
    )
}

fn pointer(at_ns: u64, id: i32, phase: Phase) -> Input {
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

fn focus(queue: &mut impl TestQueue) {
    queue.edge(Lifecycle::Resume, 1);
    queue.edge(Lifecycle::WindowFocus(true), 2);
}

fn lifecycle_contract(mut queue: impl TestQueue) -> Result<(), &'static str> {
    let edges = [
        Lifecycle::Stop,
        Lifecycle::Start,
        Lifecycle::Stop,
        Lifecycle::Start,
    ];
    let expected = [1, 2, 9, 10]
        .into_iter()
        .zip(edges)
        .map(|(at_ns, edge)| {
            queue.edge(edge, at_ns);
            StampedLifecycle {
                edge,
                at_ns,
                input_ns: at_ns,
            }
        })
        .collect::<Vec<_>>();
    (queue.drain().lifecycle == expected)
        .then_some(())
        .ok_or("lifecycle Stop/Start edges merged or reordered")
}

#[test]
fn stalled_frame_keeps_each_lifecycle_edge_in_order() {
    lifecycle_contract(Crossing::new()).unwrap();
}

#[test]
fn seeded_merges_lifecycle_edges() {
    let reason = lifecycle_contract(FaultyQueue::new(Fault::MergeEdges)).unwrap_err();
    println!("{reason}");
    assert_eq!(reason, "lifecycle Stop/Start edges merged or reordered");
}

fn release_contract(mut queue: impl TestQueue) -> Result<(), &'static str> {
    focus(&mut queue);
    let mut expected = Vec::from([Input::Focus {
        focused: true,
        at_ns: 2,
        wall_ns: 2,
    }]);
    for (phase, at_ns) in [(Phase::Down, 3), (Phase::Up, 5)] {
        for id in 0..31 {
            let sample = pointer(at_ns, id, phase);
            assert!(queue.input(sample));
            expected.push(sample);
        }
        if phase == Phase::Down {
            assert!(!queue.input(pointer(4, 31, Phase::Down)));
            let last_ordinary = pointer(4, 0, Phase::Move);
            assert!(queue.input(last_ordinary));
            expected.push(last_ordinary);
            assert!(!queue.input(pointer(4, 1, Phase::Move)));
        }
    }
    queue.edge(Lifecycle::Pause, 6);
    let loss = Input::Focus {
        focused: false,
        at_ns: 6,
        wall_ns: 6,
    };
    expected.push(loss);
    let mut records = queue.drain().inputs;
    records.extend(queue.drain().inputs);
    if records.back() != Some(&loss) {
        return Err("full input ring lost its reserved FocusLost");
    }
    assert_eq!(records, expected);
    Ok(())
}

#[test]
fn input_reserves_release_and_focus_loss() {
    release_contract(Crossing::new()).unwrap();
}

#[test]
fn seeded_drops_focus_lost_when_full() {
    let reason = release_contract(FaultyQueue::new(Fault::SpendLossSlot)).unwrap_err();
    println!("{reason}");
    assert_eq!(reason, "full input ring lost its reserved FocusLost");
}

#[test]
fn thirty_two_pairs_leave_the_extra_place_for_focus_loss() {
    let mut queue = Crossing::new();
    focus(&mut queue);
    assert_eq!(queue.drain().inputs.len(), 1);
    let mut expected = Vec::new();
    for pair in 0..32 {
        for (at_ns, phase) in [(2 * pair + 3, Phase::Down), (2 * pair + 4, Phase::Up)] {
            let sample = pointer(at_ns, 0, phase);
            assert!(queue.input(sample), "pair {} {phase:?}", pair + 1);
            expected.push(sample);
        }
    }
    assert!(!queue.input(pointer(67, 1, Phase::Down)));
    queue.edge(Lifecycle::Pause, 68);
    let loss = Input::Focus {
        focused: false,
        at_ns: 68,
        wall_ns: 68,
    };
    queue.0 .0.shared.edit(|state| {
        queue.0 .0.shared.apply_lifecycle(state);
        assert_eq!(state.inputs.queued().len(), INPUT_CAPACITY + 1);
        assert_eq!(state.inputs.queued()[INPUT_CAPACITY], loss);
    });
    let first = queue.drain();
    assert_eq!(first.inputs, expected);
    assert_eq!(first.visits, INPUT_CAPACITY);
    let next = queue.drain();
    assert_eq!(next.inputs, [loss]);
    assert_eq!(next.visits, 1);
    let empty = queue.drain();
    assert!(empty.inputs.is_empty());
    assert_eq!(empty.visits, 0);
}

#[test]
fn destroy_is_delivered_after_its_focus_loss_even_when_focus_edges_wait() {
    // At 30 contacts the last loss occupies the extra place. With 31,
    // the resume and final loss wait behind an earlier loss in that place.
    for contacts in [30, 31] {
        let mut queue = Crossing::new();
        focus(&mut queue);
        let mut expected = vec![Input::Focus {
            focused: true,
            at_ns: 2,
            wall_ns: 2,
        }];
        for (at_ns, phase, count) in [
            (3, Phase::Down, contacts),
            (4, Phase::Move, 1),
            (5, Phase::Up, contacts),
        ] {
            for id in 0..count {
                let sample = pointer(at_ns, id, phase);
                assert!(queue.input(sample));
                expected.push(sample);
            }
        }
        for (at_ns, edge, focused) in [
            (6, Lifecycle::Pause, false),
            (7, Lifecycle::Resume, true),
            (8, Lifecycle::Destroy, false),
        ] {
            queue.edge(edge, at_ns);
            expected.push(Input::Focus {
                focused,
                at_ns,
                wall_ns: at_ns,
            });
        }
        let mut received = Vec::new();
        let mut edges = Vec::new();
        for _ in 0..2 {
            let batch = queue.drain();
            assert!(batch.inputs.len() <= INPUT_CAPACITY);
            received.extend(batch.inputs);
            edges.extend(batch.lifecycle);
            if edges
                .last()
                .is_some_and(|edge| edge.edge == Lifecycle::Destroy)
            {
                break;
            }
        }
        assert_eq!(
            edges
                .iter()
                .map(|edge| (edge.at_ns, edge.edge))
                .collect::<Vec<_>>(),
            [
                (1, Lifecycle::Resume),
                (2, Lifecycle::WindowFocus(true)),
                (6, Lifecycle::Pause),
                (7, Lifecycle::Resume),
                (8, Lifecycle::Destroy),
            ]
        );
        assert_eq!(received.last(), expected.last(), "focus at Destroy");
        assert_eq!(
            received, expected,
            "inputs at Destroy with {contacts} contacts"
        );
        let next = queue.drain();
        assert!(next.inputs.is_empty() && next.lifecycle.is_empty());
    }
}

#[test]
fn stalled_focus_edges_respect_the_ordinary_and_exclusive_loss_places() {
    for (contacts, extra_move) in [(31, false), (30, true)] {
        let mut queue = Crossing::new();
        let check_places = |queue: &Crossing, expected| {
            let (len, extra) = queue.0 .0.shared.edit(|state| {
                queue.0 .0.shared.apply_lifecycle(state);
                let records = state.inputs.queued();
                (records.len(), records.get(INPUT_CAPACITY).copied())
            });
            assert_eq!(len, expected, "input places before drain");
            if let Some(extra) = extra {
                assert!(matches!(extra, Input::Focus { focused: false, .. }));
            }
        };
        focus(&mut queue);
        for id in 0..contacts {
            assert!(queue.input(pointer(3, id, Phase::Down)));
        }
        if extra_move {
            assert!(queue.input(pointer(4, 0, Phase::Move)));
        }
        for id in 0..contacts {
            assert!(queue.input(pointer(5, id, Phase::Up)));
        }
        queue.edge(Lifecycle::Pause, 6);
        check_places(&queue, if extra_move { 63 } else { 64 });
        queue.edge(Lifecycle::Resume, 7);
        check_places(&queue, 64);
        queue.edge(Lifecycle::Pause, 8);
        check_places(&queue, if extra_move { 65 } else { 64 });

        let first = queue.drain();
        assert_eq!(first.inputs.len(), INPUT_CAPACITY);
        let next = queue.drain();
        let at_ns = |batch: &Read| {
            batch
                .lifecycle
                .iter()
                .map(|edge| edge.at_ns)
                .collect::<Vec<_>>()
        };
        assert_eq!(at_ns(&first), [1, 2, 6, 7]);
        assert_eq!(at_ns(&next), [8]);
        let remaining = next.inputs;
        let focus_stamps = first
            .inputs
            .iter()
            .chain(&remaining)
            .filter_map(|input| match input {
                Input::Focus { focused, at_ns, .. } => Some((*focused, *at_ns)),
                _ => None,
            });
        assert_eq!(
            focus_stamps.collect::<Vec<_>>(),
            [(true, 2), (false, 6), (true, 7), (false, 8)]
        );
        assert!(queue.drain().inputs.is_empty());
    }
}

#[test]
fn draining_replays_each_deferred_focus_edge_once() {
    for (changes, overflow) in [(4, false), (32, false), (59, true)] {
        focus_replay_contract(changes, overflow, |_, _| {}).unwrap();
    }
}

fn focus_replay_contract(
    changes: u64,
    overflow: bool,
    after_replay: impl FnOnce(&mut Inputs, &[Input]),
) -> Result<(), (usize, usize)> {
    let start = Instant::now();
    let mut queue = Crossing::new();
    focus(&mut queue);
    for (phase, at_ns) in [(Phase::Down, 3), (Phase::Up, 5)] {
        for id in 0..31 {
            assert!(queue.input(pointer(at_ns, id, phase)));
        }
    }
    queue.edge(Lifecycle::Pause, 6);
    let mut expected = Vec::new();
    for i in 0..changes {
        let focused = i % 2 == 0;
        let at_ns = 7 + i;
        assert!(queue.0.lifecycle(
            if focused {
                Lifecycle::Resume
            } else {
                Lifecycle::Pause
            },
            1000 + at_ns,
            at_ns,
        ));
        expected.push(Input::Focus {
            focused,
            at_ns,
            wall_ns: 1000 + at_ns,
        });
    }
    if overflow {
        queue.edge(Lifecycle::TrimMemory(1), 66);
        assert!(!queue.0.lifecycle(Lifecycle::Pause, 6700, 67));
        expected.push(Input::Focus {
            focused: false,
            at_ns: 67,
            wall_ns: 6700,
        });
    }
    let before = queue.0 .0.shared.update(|state| {
        queue.0 .0.shared.apply_lifecycle(state);
        state.inputs.focus_visits
    });
    let first = queue.drain();
    assert_eq!(first.inputs.len(), INPUT_CAPACITY);
    assert_eq!(first.visits, INPUT_CAPACITY);
    let replayed = queue.0 .0.shared.edit(|state| {
        after_replay(Arc::make_mut(&mut state.inputs), &expected);
        state.inputs.focus_visits - before
    });
    if replayed != expected.len() {
        return Err((replayed, expected.len()));
    }
    let second = queue.drain();
    assert_eq!(second.inputs, expected);
    assert_eq!(second.visits, replayed);
    assert!(queue.drain().inputs.is_empty());
    println!(
        "{replayed} deferred focus edges visited once each in {:?}",
        start.elapsed()
    );
    Ok(())
}

#[test]
fn seeded_double_focus_replay_exceeds_the_visit_bound() {
    let (observed, limit) = focus_replay_contract(4, false, |inputs, edges| {
        for &edge in edges {
            let Input::Focus {
                focused,
                at_ns,
                wall_ns,
            } = edge
            else {
                unreachable!()
            };
            assert!(inputs.focus(focused, at_ns, wall_ns));
        }
    })
    .unwrap_err();
    println!("focus replay visited {observed} edges, expected {limit}");
    assert_eq!((observed, limit), (8, 4));
}

fn move_contract<Q: TestQueue>(
    mut queue: Q,
    n: u64,
    release: Input,
    before_drain: impl FnOnce(&mut Q),
) -> Result<(), &'static str> {
    focus(&mut queue);
    queue.drain();
    let start = Instant::now();
    let down = pointer(3, 1, Phase::Down);
    assert!(queue.input(down));
    for stamp in 4..n + 4 {
        assert!(queue.input(pointer(stamp, 1, Phase::Move)));
    }
    assert!(queue.input(release));
    let posted = start.elapsed();
    let start = Instant::now();
    before_drain(&mut queue);
    let read = queue.drain();
    let drained = start.elapsed();
    assert_eq!(read.inputs, [down, pointer(n + 3, 1, Phase::Move), release]);
    println!(
        "{n} move posts {posted:?}, drain {} record visits {drained:?}",
        read.visits
    );
    if read.visits > 3 {
        return Err("drain visits more than one entry for the pointer move flood");
    }
    if read.visits != 3 {
        return Err("drain did not count all three records");
    }
    Ok(())
}

#[test]
fn seeded_omits_drain_visit_count() {
    let reason = move_contract(
        FaultyQueue::new(Fault::OmitDrainVisits),
        8,
        pointer(12, 1, Phase::Up),
        |_| {},
    )
    .unwrap_err();
    assert_eq!(reason, "drain did not count all three records");
}

#[test]
fn coalesced_move_drain_checks_the_same_bound_at_eight_and_sixty_four() {
    for n in [8, 64] {
        for release in [pointer(n + 4, 1, Phase::Up), Input::Cancel { at_ns: n + 4 }] {
            move_contract(Crossing::new(), n, release, |_| {}).unwrap();
        }
    }
}

#[test]
fn seeded_drain_visits_each_uncoalesced_move() {
    for n in [8, 64] {
        let reason = move_contract(
            FaultyQueue::new(Fault::DrainMoves),
            n,
            pointer(n + 4, 1, Phase::Up),
            |_| {},
        )
        .unwrap_err();
        println!("{reason}");
        assert_eq!(
            reason,
            "drain visits more than one entry for the pointer move flood"
        );
    }
}

#[test]
fn seeded_an_extra_traversal_of_the_settled_queue_exceeds_the_drain_bound() {
    for n in [8, 64] {
        assert_eq!(
            move_contract(Crossing::new(), n, pointer(n + 4, 1, Phase::Up), |queue| {
                let shared = &queue.0 .0.shared;
                shared
                    .state
                    .load()
                    .inputs
                    .extra_settled_drain_pass(&shared.drain_visits);
            }),
            Err("drain visits more than one entry for the pointer move flood")
        );
    }
}

fn contended_input_claim(
    groups: usize,
    traverse_before_exchange: bool,
) -> Result<(), (usize, usize)> {
    let mut queue = Crossing::new();
    focus(&mut queue);
    queue.drain();
    let mut expected = Vec::new();
    for group in 0..groups {
        for (offset, phase) in [Phase::Down, Phase::Move, Phase::Up]
            .into_iter()
            .enumerate()
        {
            let event = pointer((group * 3 + offset + 3) as u64, 1, phase);
            assert!(queue.input(event));
            expected.push(event);
        }
    }
    let Crossing(main, mut frame) = queue;
    let shared = &main.0.shared;
    let exchanges = shared.exchanges.load(Ordering::Relaxed);
    let (publish, start) = channel();
    let (posted, resume) = channel();
    let attempts = std::cell::Cell::new(0);
    let began = Instant::now();
    let batch = thread::scope(|scope| {
        let main = &main;
        scope.spawn(move || {
            start.recv_timeout(TEST_WAIT).unwrap();
            assert!(main.background_lifecycle(Lifecycle::Thermal(3), 500, 50));
            posted.send(()).unwrap();
        });
        frame.drain_with_exchange(
            || {},
            || {
                if traverse_before_exchange {
                    shared
                        .state
                        .load()
                        .inputs
                        .extra_settled_drain_pass(&shared.drain_visits);
                }
                if attempts.replace(attempts.get() + 1) == 0 {
                    publish.send(()).unwrap();
                    resume.recv_timeout(TEST_WAIT).unwrap();
                }
            },
        )
    });
    assert_eq!(attempts.get(), 2);
    assert_eq!(shared.exchanges.load(Ordering::Relaxed) - exchanges, 3);
    assert_eq!(batch.inputs, expected);
    assert_eq!(
        batch.lifecycle,
        [StampedLifecycle {
            edge: Lifecycle::Thermal(3),
            at_ns: 500,
            input_ns: 50,
        }]
    );
    assert!(frame.drain().inputs.is_empty());
    let visits = shared.drain_visits.load(Ordering::Relaxed);
    println!(
        "{groups} gesture groups, two claim attempts, {visits} settled input visits in {:?}",
        began.elapsed()
    );
    if visits != expected.len() {
        return Err((visits, expected.len()));
    }
    Ok(())
}

#[test]
fn a_thermal_post_cannot_make_a_drain_revisit_settled_inputs() {
    for groups in [1, 8] {
        contended_input_claim(groups, false).unwrap();
    }
}

#[test]
fn seeded_traversing_inputs_before_claim_exceeds_the_contention_bound() {
    for groups in [1, 8] {
        assert_eq!(
            contended_input_claim(groups, true),
            Err((9 * groups, 3 * groups))
        );
    }
}

#[test]
fn input_refused_by_a_full_snapshot_retries_after_a_concurrent_drain() {
    for (id, phase) in [(2, Phase::Down), (1, Phase::Move)] {
        let mut crossing = Crossing::new();
        focus(&mut crossing);
        crossing.drain();
        let mut expected = vec![pointer(3, 1, Phase::Down)];
        for pair in 0..(INPUT_CAPACITY / 2 - 1) {
            let at = 4 + 2 * pair as u64;
            expected.extend([pointer(at, 2, Phase::Down), pointer(at + 1, 2, Phase::Up)]);
        }
        for &event in &expected {
            assert!(crossing.input(event));
        }
        let event = pointer(100, id, phase);
        let Crossing(main, mut frame) = crossing;
        let (refused, wait_for_refusal) = channel();
        let (drained, wait_for_drain) = channel();
        let wait_for_drain = std::sync::Mutex::new(Some(wait_for_drain));
        thread::scope(|scope| {
            let owner = scope.spawn(move || {
                wait_for_refusal.recv_timeout(TEST_WAIT).unwrap();
                let batch = frame.drain();
                drained.send(()).unwrap();
                (frame, batch)
            });
            let accepted = main.admit_input(move |inputs, _| {
                let result = inputs.post(event, false);
                if let Some(wait_for_drain) = wait_for_drain.lock().unwrap().take() {
                    assert!(matches!(result, Posted::Refused));
                    refused.send(()).unwrap();
                    wait_for_drain.recv_timeout(TEST_WAIT).unwrap();
                }
                result
            });
            let (mut frame, batch) = owner.join().unwrap();
            assert_eq!(batch.inputs, expected);
            assert!(
                accepted,
                "{phase:?} should be admitted after the queue drained"
            );
            assert_eq!(frame.drain().inputs, [event]);
        });
    }
}

fn contended_pause_claim(contacts: i32, walk_before_claim: bool) -> (usize, usize) {
    let mut crossing = Crossing::new();
    focus(&mut crossing);
    for id in 0..contacts {
        assert!(crossing.input(pointer(10, id, Phase::Down)));
    }
    crossing.drain();
    let mut expected: Vec<_> = (0..contacts)
        .map(|id| pointer(20, id, Phase::Move))
        .collect();
    for &event in &expected {
        assert!(crossing.input(event));
    }
    let Crossing(main, mut frame) = crossing;
    assert!(main.lifecycle(Lifecycle::Pause, 300, 30));
    expected.push(Input::Focus {
        focused: false,
        at_ns: 30,
        wall_ns: 300,
    });
    let shared = &main.0.shared;
    let move_visits = shared.state.load().inputs.move_visits();
    let (publish, start) = channel();
    let (posted, resume) = channel();
    let attempts = std::cell::Cell::new(0);
    let before_claim = std::cell::Cell::new(0);
    let began = Instant::now();
    let batch = thread::scope(|scope| {
        let main = &main;
        scope.spawn(move || {
            start.recv_timeout(TEST_WAIT).unwrap();
            assert!(main.background_lifecycle(Lifecycle::Thermal(3), 400, 40));
            posted.send(()).unwrap();
        });
        frame.drain_with_exchange(
            || {},
            || {
                if walk_before_claim {
                    shared.state.load().inputs.extra_pending_move_drain_pass();
                }
                before_claim.set(move_visits.load(Ordering::Relaxed));
                if attempts.replace(attempts.get() + 1) == 0 {
                    publish.send(()).unwrap();
                    resume.recv_timeout(TEST_WAIT).unwrap();
                }
            },
        )
    });
    assert_eq!(attempts.get(), 2);
    assert_eq!(batch.inputs, expected);
    assert_eq!(
        batch.lifecycle,
        [
            StampedLifecycle {
                edge: Lifecycle::Pause,
                at_ns: 300,
                input_ns: 30,
            },
            StampedLifecycle {
                edge: Lifecycle::Thermal(3),
                at_ns: 400,
                input_ns: 40,
            },
        ],
    );
    assert!(frame.drain().inputs.is_empty());
    assert_eq!(shared.drain_visits.load(Ordering::Relaxed), expected.len());
    let counts = (before_claim.get(), move_visits.load(Ordering::Relaxed));
    println!("{contacts} pending moves with pause and a thermal post: {} visits before claim, {} total in {:?}", counts.0, counts.1, began.elapsed());
    counts
}

#[test]
fn a_contended_pause_claim_visits_pending_moves_only_after_the_exchange() {
    for contacts in [1, 8] {
        assert_eq!(
            contended_pause_claim(contacts, false),
            (0, contacts as usize)
        );
    }
}

#[test]
fn seeded_walking_pending_moves_before_pause_claim_exceeds_the_bound() {
    for contacts in [1, 8] {
        let n = contacts as usize;
        assert_eq!(contended_pause_claim(contacts, true), (2 * n, 3 * n));
    }
}

fn move_admission_contract(
    contacts: i32,
    mut post: impl FnMut(&mut Crossing, Input) -> bool,
) -> Result<(), (usize, usize)> {
    let mut queue = Crossing::new();
    focus(&mut queue);
    queue.drain();
    let ids = (0..contacts as u32)
        .map(|index| 31 - (index.reverse_bits() >> 27) as i32)
        .collect::<Vec<_>>();
    for &id in &ids {
        assert!(queue.input(pointer(3, id, Phase::Down)));
    }
    assert_eq!(queue.drain().inputs.len(), contacts as usize);

    let attempts = 4 * contacts as usize;
    // At most an ID check and two indexed slot reads per move.
    let limit = 3 * attempts;
    let prior_checks = queue.0 .0.shared.state.load().inputs.pointer_index_checks;
    let order = |shift| ids.iter().copied().cycle().skip(shift).take(ids.len());
    let start = Instant::now();
    for round in 0..4 {
        for id in order(round) {
            assert!(post(&mut queue, pointer(4 + round as u64, id, Phase::Move)));
        }
    }
    let admission = start.elapsed();
    let (checks, samples, projections, admit_slots) = {
        let state = queue.0 .0.shared.state.load();
        (
            state.inputs.pointer_index_checks - prior_checks,
            state.inputs.move_sample_checks,
            state.inputs.projection_checks - contacts as usize,
            state.inputs.move_link_slots(),
        )
    };
    let move_visits = queue.0 .0.shared.state.load().inputs.move_visits();
    let start = Instant::now();
    let read = queue.drain();
    let drain = start.elapsed();
    assert_eq!(move_visits.load(Ordering::Relaxed), contacts as usize);
    let expected = order(3)
        .map(|id| pointer(7, id, Phase::Move))
        .collect::<Vec<_>>();
    assert_eq!(read.inputs, expected);
    assert_eq!(read.visits, contacts as usize);
    assert!(queue.drain().inputs.is_empty());
    println!("{contacts} contacts, {attempts} moves, {checks}/{limit} index checks, {samples} sample checks, {projections} coordinate checks, and {admit_slots} link slots in {admission:?}, {} drain visits in {drain:?}", read.visits);
    if checks > limit {
        return Err((checks, limit));
    }
    assert_eq!(samples, attempts - contacts as usize);
    assert_eq!(projections, attempts);
    assert_eq!(checks, limit, "index work went uncounted");
    assert!(admit_slots <= 4 * attempts);
    Ok(())
}

#[test]
fn malformed_pointer_ids_cannot_alias_a_held_pointer_or_its_pending_move() {
    let mut queue = Crossing::new();
    focus(&mut queue);
    queue.drain();
    for id in [0, 31] {
        assert!(queue.input(pointer(3, id, Phase::Down)));
        assert!(queue.input(pointer(4, id, Phase::Move)));
    }
    for id in [i32::MIN, -32, -1, 32, 63, i32::MAX] {
        for phase in [Phase::Down, Phase::Move, Phase::Up, Phase::Cancel] {
            assert!(!queue.input(pointer(5, id, phase)), "{id} {phase:?}");
        }
    }
    assert!(queue.input(pointer(6, 0, Phase::Up)));
    assert!(queue.input(pointer(7, 31, Phase::Cancel)));
    assert_eq!(
        queue.drain().inputs,
        [
            pointer(3, 0, Phase::Down),
            pointer(4, 0, Phase::Move),
            pointer(3, 31, Phase::Down),
            pointer(4, 31, Phase::Move),
            pointer(6, 0, Phase::Up),
            pointer(7, 31, Phase::Cancel),
        ]
    );
}

#[test]
fn move_admission_work_tracks_move_posts_at_four_and_thirty_two_contacts() {
    for contacts in [4, 32] {
        move_admission_contract(contacts, Crossing::input).unwrap();
    }
}

#[test]
fn seeded_move_admission_scan_exceeds_the_work_bound() {
    for contacts in [4, 32] {
        let (checks, limit) =
            move_admission_contract(contacts, |queue, input| {
                matches!(
                    queue.0 .0.shared.edit(|state| {
                        Arc::make_mut(&mut state.inputs).post_with_held_scan(input)
                    }),
                    Posted::Queued
                )
            })
            .unwrap_err();
        assert!(checks > limit, "{checks} against {limit}");
    }
}

fn append_work(pairs: usize, copy_queue: bool) -> Result<(), usize> {
    let mut crossing = Crossing::new();
    focus(&mut crossing);
    crossing.drain();
    let shared = crossing.0 .0.shared.clone();
    let started = Instant::now();
    let before_exchanges = crossing.0.snapshot_exchanges();
    let mut expected = VecDeque::new();
    let mut copies = 0;
    for pair in 0..pairs as u64 {
        for (index, phase) in [Phase::Down, Phase::Up].into_iter().enumerate() {
            let input = pointer(10 + pair * 2 + index as u64, 0, phase);
            let before = shared.state.load_full();
            assert!(crossing.input(input));
            if copy_queue {
                shared.edit(|state| Arc::make_mut(&mut state.inputs).copy_settled_records());
            }
            let after = shared.state.load();
            assert_eq!(after.inputs.len(), before.inputs.len() + 1);
            copies += after.inputs.settled_copies_since(&before.inputs);
            expected.push_back(input);
        }
    }
    let exchanges = crossing.0.snapshot_exchanges() - before_exchanges;
    assert_eq!(exchanges, 2 * pairs);
    assert_eq!(crossing.drain().inputs, expected);
    println!(
        "{pairs} pairs: {exchanges} input exchanges and {copies} retained records copied in {:?}",
        started.elapsed()
    );
    (copies == 0).then_some(()).ok_or(copies)
}

#[test]
fn appending_down_and_up_shares_previously_queued_input() {
    for pairs in [4, 32] {
        append_work(pairs, false).unwrap();
    }
}

#[test]
fn seeded_copying_the_input_queue_exceeds_the_append_work_bound() {
    for pairs in [4, 32] {
        assert_eq!(append_work(pairs, true), Err(pairs * (2 * pairs - 1)));
    }
}

fn interleaved_append_work(pairs: usize, copy_lifecycle: bool) -> Result<(), usize> {
    let mut crossing = Crossing::new();
    focus(&mut crossing);
    crossing.drain();
    let shared = &crossing.0 .0.shared;
    let before_exchanges = crossing.0.snapshot_exchanges();
    let before_visits = shared.lifecycle_visits.load(Ordering::Relaxed);
    let mut expected_edges = VecDeque::new();
    let mut expected_input = VecDeque::new();
    let mut copies = 0;
    let started = Instant::now();
    for pair in 0..pairs as u64 {
        let before_trim = shared.state.load_full();
        let edge = Lifecycle::TrimMemory(pair as i32);
        assert!(crossing.0.lifecycle(edge, pair, pair));
        expected_edges.push_back(StampedLifecycle {
            edge,
            at_ns: pair,
            input_ns: pair,
        });
        if copy_lifecycle {
            shared.edit(|state| {
                let stamps = state.lifecycle.take_prefix(None);
                for stamp in stamps {
                    state.lifecycle.push(stamp);
                }
            });
        }
        let after_trim = shared.state.load_full();
        assert_eq!(before_trim.lifecycle.len(), after_trim.lifecycle.len());
        for (old, retained) in before_trim
            .lifecycle
            .newest_first()
            .zip(after_trim.lifecycle.newest_first())
        {
            assert_eq!(old, retained);
            copies += usize::from(!std::ptr::eq(old, retained));
        }
        let down = pointer(10 + pair * 2, 0, Phase::Down);
        let up = pointer(11 + pair * 2, 0, Phase::Up);
        assert!(crossing.0.input(down));
        let current = shared.state.load_full();
        assert_eq!(after_trim.lifecycle.len() + 1, current.lifecycle.len());
        let old = after_trim.lifecycle.newest_first();
        let retained = current.lifecycle.newest_first().skip(1);
        for (old, retained) in old.zip(retained) {
            assert_eq!(old, retained);
            copies += usize::from(!std::ptr::eq(old, retained));
        }
        assert!(crossing.0.input(up));
        let released = shared.state.load_full();
        assert_eq!(current.lifecycle.len(), released.lifecycle.len());
        for (old, retained) in current
            .lifecycle
            .newest_first()
            .zip(released.lifecycle.newest_first())
        {
            assert_eq!(old, retained);
            copies += usize::from(!std::ptr::eq(old, retained));
        }
        expected_input.extend([down, up]);
    }
    let exchanges = crossing.0.snapshot_exchanges() - before_exchanges;
    let visits = shared.lifecycle_visits.load(Ordering::Relaxed) - before_visits;
    assert_eq!(exchanges, 3 * pairs);
    assert_eq!(visits, pairs);
    let batch = crossing.1.drain();
    assert_eq!(batch.inputs, expected_input);
    assert_eq!(batch.lifecycle, expected_edges);
    assert_eq!(batch.lifecycle_overflow, 0);
    println!(
        "{pairs} trim/down/up groups: {exchanges} exchanges, {visits} edge applications,          {copies} retained lifecycle records copied in {:?}",
        started.elapsed()
    );
    (copies == 0).then_some(()).ok_or(copies)
}

#[test]
fn interleaved_trims_and_input_share_the_entire_applied_lifecycle_prefix() {
    for pairs in [4, 32] {
        interleaved_append_work(pairs, false).unwrap();
    }
}

#[test]
fn seeded_copying_the_applied_lifecycle_prefix_exceeds_the_append_bound() {
    for pairs in [4, 32] {
        assert_eq!(
            interleaved_append_work(pairs, true),
            Err(pairs * (pairs - 1) / 2)
        );
    }
}

fn at_x(at_ns: u64, id: i32, phase: Phase, x_px: f32) -> Input {
    Input::Pointer(PointerSample {
        id,
        phase,
        at_ns,
        x_px,
        y_px: 5.0,
        density: 1.0,
        primary: false,
    })
}

/// One contact strays 20 points and returns to where it went down while a
/// second moves, all before one drain: the drain keeps the first contact's
/// farthest move where it was admitted and its latest after the second's, so a
/// reader sees it strayed. A later contact that goes farther keeps only that.
fn excursion_contract(mut queue: impl TestQueue) -> Result<(), (String, VecDeque<Input>)> {
    focus(&mut queue);
    assert!(queue.input(at_x(3, 2, Phase::Down, 0.0)));
    queue.drain();
    let posted = [
        at_x(10, 1, Phase::Down, 100.0),
        at_x(11, 1, Phase::Move, 105.0),
        at_x(12, 1, Phase::Move, 120.0),
        at_x(13, 2, Phase::Move, 10.0),
        at_x(14, 1, Phase::Move, 110.0),
        at_x(15, 1, Phase::Move, 100.0),
        at_x(16, 1, Phase::Up, 100.0),
    ];
    for input in posted {
        assert!(queue.input(input), "{input:?}");
    }
    let read = queue.drain();
    if !read.inputs.contains(&posted[2]) {
        let why = "the drain lost how far the contact strayed".to_string();
        return Err((why, read.inputs));
    }
    let kept = [posted[0], posted[2], posted[3], posted[5], posted[6]];
    if read.inputs != kept {
        return Err(("the drain kept other moves".into(), read.inputs));
    }
    let farther = [
        at_x(20, 1, Phase::Down, 100.0),
        at_x(21, 1, Phase::Move, 110.0),
        at_x(22, 1, Phase::Move, 105.0),
        at_x(23, 1, Phase::Move, 130.0),
        at_x(24, 1, Phase::Up, 130.0),
    ];
    for input in farther {
        assert!(queue.input(input), "{input:?}");
    }
    let read = queue.drain();
    let kept = [farther[0], farther[3], farther[4]];
    (read.inputs == kept)
        .then_some(())
        .ok_or(("the drain kept other moves".into(), read.inputs))
}

#[test]
fn a_contact_that_strays_and_returns_before_a_drain_keeps_its_farthest_move() {
    excursion_contract(Crossing::new()).unwrap();
}

#[test]
fn seeded_replacing_the_last_move_loses_how_far_the_contact_strayed() {
    let (why, read) = excursion_contract(FaultyQueue::new(Fault::DrainMoves)).unwrap_err();
    assert_eq!(why, "the drain lost how far the contact strayed");
    // The seed replaces within a contact: the second's interleaved move stays.
    assert!(read.contains(&at_x(13, 2, Phase::Move, 10.0)), "{read:?}");
}

/// Cost law of coalescing: `n` moves swinging 20 points out and back before a
/// drain leave the contact's farthest and latest, and the drain visits those
/// and the down only, at `n` eightfold apart.
fn swinging_contract(mut queue: impl TestQueue, n: u64) -> Result<(), String> {
    focus(&mut queue);
    queue.drain();
    let down = at_x(3, 1, Phase::Down, 100.0);
    assert!(queue.input(down));
    for i in 1..=n {
        let x = 100.0 + 20.0 * (i % 2) as f32;
        assert!(queue.input(at_x(3 + i, 1, Phase::Move, x)));
    }
    let read = queue.drain();
    println!("{n} swinging moves: {} drain visits", read.visits);
    if read.visits > 3 {
        return Err(format!("drain visits {} records", read.visits));
    }
    let kept = [
        down,
        at_x(2 + n, 1, Phase::Move, 120.0),
        at_x(3 + n, 1, Phase::Move, 100.0),
    ];
    (read.inputs == kept && read.visits == 3)
        .then_some(())
        .ok_or(format!("the drain kept {:?}", read.inputs))
}

#[test]
fn swinging_moves_leave_two_at_eight_and_sixty_four() {
    for n in [8, 64] {
        swinging_contract(Crossing::new(), n).unwrap();
    }
}

#[test]
fn seeded_visiting_each_swinging_move_exceeds_the_drain_bound() {
    for n in [8, 64] {
        let why = swinging_contract(FaultyQueue::new(Fault::DrainMoves), n).unwrap_err();
        assert_eq!(why, format!("drain visits {} records", n + 1));
    }
}

fn sample_at(at_ns: u64, id: i32, phase: Phase, x_px: f32, y_px: f32) -> PointerSample {
    PointerSample {
        id,
        phase,
        at_ns,
        x_px,
        y_px,
        density: 1.0,
        primary: false,
    }
}

/// A queue with no slot free: 62 records queued and two releases reserved.
/// Contact 1 went down at 100 and holds its farthest move (120) and its
/// latest (110); contact 2 went down at 200 and holds its latest (210).
fn full_queue(seed: Option<MoveSeed>) -> Crossing {
    let mut queue = Crossing::new();
    focus(&mut queue);
    queue.drain();
    queue.0 .0.shared.edit(|state| {
        Arc::make_mut(&mut state.inputs).move_seed = seed;
    });
    let opening = [
        at_x(10, 1, Phase::Down, 100.0),
        at_x(11, 1, Phase::Move, 105.0),
        at_x(12, 2, Phase::Down, 200.0),
    ];
    let pairs = (0..28).flat_map(|i| {
        let at = 13 + 2 * i;
        [
            at_x(at, 3, Phase::Down, 0.0),
            at_x(at + 1, 3, Phase::Up, 0.0),
        ]
    });
    let moves = [
        at_x(70, 1, Phase::Move, 120.0),
        at_x(71, 1, Phase::Move, 110.0),
        at_x(72, 2, Phase::Move, 210.0),
    ];
    for input in opening.into_iter().chain(pairs).chain(moves) {
        assert!(queue.input(input), "{input:?}");
    }
    let queued = queue.0 .0.shared.edit(|state| state.inputs.queued().len());
    assert_eq!(queued, 62);
    assert!(
        !queue.input(at_x(73, 4, Phase::Down, 0.0)),
        "no slot is free"
    );
    queue
}

/// With no slot free, contact 2's move back toward where it went down takes
/// the place of its latest, by one sample or in a batch: the queue keeps the
/// latest position and loses nothing else.
fn full_return_contract(seed: Option<MoveSeed>, batch: bool) -> Result<(), String> {
    let mut queue = full_queue(seed);
    let back = sample_at(80, 2, Phase::Move, 205.0, 5.0);
    let posted = match batch {
        true => queue.0.post_motion(MotionInput::Moves(vec![back])),
        false => queue.input(Input::Pointer(back)),
    };
    if !posted {
        return Err("a full queue refused the return move".into());
    }
    let read = queue.drain();
    let tail = [
        at_x(70, 1, Phase::Move, 120.0),
        at_x(71, 1, Phase::Move, 110.0),
        Input::Pointer(back),
    ];
    (read.inputs.len() == 62 && read.inputs.range(59..).eq(tail.iter()))
        .then_some(())
        .ok_or(format!("the drain ended {:?}", read.inputs.range(58..)))
}

#[test]
fn a_full_queue_takes_a_return_move_in_place_of_the_latest() {
    for batch in [false, true] {
        full_return_contract(None, batch).unwrap();
    }
}

#[test]
fn seeded_refusing_a_return_move_at_capacity_loses_the_latest_position() {
    for batch in [false, true] {
        let why = full_return_contract(Some(MoveSeed::RefuseFullReturn), batch).unwrap_err();
        assert_eq!(why, "a full queue refused the return move");
    }
}

/// With no slot free, one batch moves contact 1 past its farthest (freeing a
/// slot) and contact 2 back toward where it went down (needing one): the batch
/// fits, contact 1 keeps its new farthest and contact 2 its farthest and latest.
fn net_batch_contract(seed: Option<MoveSeed>) -> Result<(), String> {
    let mut queue = full_queue(seed);
    let batch = vec![
        sample_at(80, 1, Phase::Move, 130.0, 5.0),
        sample_at(80, 2, Phase::Move, 205.0, 5.0),
    ];
    if !queue.0.post_motion(MotionInput::Moves(batch.clone())) {
        return Err("the batch was refused".into());
    }
    let read = queue.drain();
    let tail = [
        at_x(72, 2, Phase::Move, 210.0),
        Input::Pointer(batch[0]),
        Input::Pointer(batch[1]),
    ];
    (read.inputs.len() == 62 && read.inputs.range(59..).eq(tail.iter()))
        .then_some(())
        .ok_or(format!("the drain ended {:?}", read.inputs.range(58..)))
}

#[test]
fn a_batch_credits_the_slots_its_contacts_free_before_others_take_them() {
    net_batch_contract(None).unwrap();
}

#[test]
fn seeded_a_batch_without_merge_credit_loses_the_returning_contacts_farthest() {
    let why = net_batch_contract(Some(MoveSeed::NoMergeCredit)).unwrap_err();
    assert!(why.starts_with("the drain ended"), "{why}");
    assert!(!why.contains("x_px: 210.0"), "{why}");
}

/// Two samples the world rounds to one sixty-fourth of a point apart rank as
/// it does, and finite coordinates whose squares overflow `f32` still rank.
#[test]
fn excursions_rank_in_world_units_and_never_overflow() {
    let o = [0.0, 0.0];
    let (a, b) = ([12.0, 1.0 / 64.0], [12.005, 0.0]);
    assert!(
        b[0] * b[0] > a[0] * a[0] + a[1] * a[1],
        "raw f32 ranks b farther"
    );
    assert!(crate::strays_farther(o, a, b) && !crate::strays_farther(o, b, a));
    let (far, near) = ([2e20, 0.0], [1e20, 0.0]);
    assert_eq!(far[0] * far[0], f32::INFINITY);
    assert!(crate::strays_farther(o, far, near) && !crate::strays_farther(o, near, far));
    // Through the queue: each pair goes out, out again and back before a drain.
    for (out, again) in [(a, b), (far, near)] {
        let mut queue = Crossing::new();
        focus(&mut queue);
        queue.drain();
        let posted = [
            sample_at(10, 1, Phase::Down, 0.0, 0.0),
            sample_at(11, 1, Phase::Move, out[0], out[1]),
            sample_at(12, 1, Phase::Move, again[0], again[1]),
            sample_at(13, 1, Phase::Move, 0.0, 0.0),
        ];
        for sample in posted {
            assert!(queue.input(Input::Pointer(sample)), "{sample:?}");
        }
        let kept = [posted[0], posted[1], posted[3]].map(Input::Pointer);
        assert_eq!(queue.drain().inputs, kept);
    }
    // Density projection matches the adapter's f32 division (2.65f32: 31.820703 -> 769 vs 31.8 -> 768).
    let mut queue = Crossing::new();
    focus(&mut queue);
    queue.drain();
    let d = 2.65f32;
    let at_d = |at_ns, phase, x_px| PointerSample {
        id: 1,
        phase,
        at_ns,
        x_px,
        y_px: 0.0,
        density: d,
        primary: phase == Phase::Down,
    };
    let posted = [
        at_d(10, Phase::Down, 0.0),
        at_d(11, Phase::Move, 31.820703),
        at_d(12, Phase::Move, 31.8),
        at_d(13, Phase::Move, 0.0),
    ];
    for sample in posted {
        assert!(queue.input(Input::Pointer(sample)), "{sample:?}");
    }
    let kept = [posted[0], posted[1], posted[3]].map(Input::Pointer);
    assert_eq!(queue.drain().inputs, kept);
}

/// One slot is free: contact 2 went down at 200 and holds its latest (210),
/// contact 1 went down at 100 and holds no move. One batch moves contact 2
/// back toward where it went down and contact 1 for the first time: contact
/// 1's move takes the slot, and contact 2's takes its latest's place.
fn first_moves_first_contract(seed: Option<MoveSeed>) -> Result<(), String> {
    let mut queue = Crossing::new();
    focus(&mut queue);
    queue.drain();
    queue.0 .0.shared.edit(|state| {
        Arc::make_mut(&mut state.inputs).move_seed = seed;
    });
    let opening = [
        at_x(10, 1, Phase::Down, 100.0),
        at_x(11, 2, Phase::Down, 200.0),
    ];
    let pairs = (0..29).flat_map(|i| {
        let at = 12 + 2 * i;
        [
            at_x(at, 3, Phase::Down, 0.0),
            at_x(at + 1, 3, Phase::Up, 0.0),
        ]
    });
    let held = at_x(70, 2, Phase::Move, 210.0);
    for input in opening.into_iter().chain(pairs).chain([held]) {
        assert!(queue.input(input), "{input:?}");
    }
    let queued = queue.0 .0.shared.edit(|state| state.inputs.queued().len());
    assert_eq!(queued, 61);
    let batch = vec![
        sample_at(80, 2, Phase::Move, 205.0, 5.0),
        sample_at(80, 1, Phase::Move, 130.0, 5.0),
    ];
    if !queue.0.post_motion(MotionInput::Moves(batch.clone())) {
        return Err("the batch was refused".into());
    }
    let read = queue.drain();
    let tail = [Input::Pointer(batch[0]), Input::Pointer(batch[1])];
    (read.inputs.len() == 62 && read.inputs.range(60..).eq(tail.iter()))
        .then_some(())
        .ok_or(format!("the drain ended {:?}", read.inputs.range(59..)))
}

#[test]
fn a_batch_gives_first_moves_their_slots_before_return_moves() {
    first_moves_first_contract(None).unwrap();
}

#[test]
fn seeded_slots_given_in_batch_order_refuse_the_batch() {
    let why = first_moves_first_contract(Some(MoveSeed::BatchOrder)).unwrap_err();
    assert_eq!(why, "the batch was refused");
}
