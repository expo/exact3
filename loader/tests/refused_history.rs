use exact_core_engine::{CoreEngine, HostInputs};
use exact_engine_api::*;
use exact_loader::{faults::Faults, Loaded};

#[test]
fn a_refused_completion_does_not_materialize_history() {
    check_history(&refused_completion_history(|e| {
        e.next_turn_index() as usize
    }));
}

#[test]
#[should_panic(expected = "a refusal needs only the turn count")]
fn a_refusal_that_clones_history_exceeds_the_budget() {
    let seeded = refused_completion_history(|engine| engine.turns(0).len());
    assert_eq!(seeded, [8, 64, 512], "the seed copies the full record");
    check_history(&seeded);
}

fn check_history(materialized: &[usize]) {
    assert_eq!(materialized, [0; 3], "a refusal needs only the turn count");
}

// The host's included copy uses this name to access the same allocator.
use self::turn_allocations as history_allocations;

mod turn_allocations {
    use super::Turn;
    use std::{
        alloc::{GlobalAlloc, Layout, System},
        cell::Cell,
        mem::{align_of, size_of},
    };

    thread_local! {
        static HISTORY: Cell<(usize, usize)> = const { Cell::new((0, 0)) };
    }

    struct Counting;
    #[global_allocator]
    static ALLOCATOR: Counting = Counting;

    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
            count(layout.size(), layout.align());
            unsafe { System.alloc(layout) }
        }
        unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
            count(size, layout.align());
            unsafe { System.realloc(ptr, layout, size) }
        }
        unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
            unsafe { System.dealloc(ptr, layout) }
        }
    }

    fn count(size: usize, align: usize) {
        if align == align_of::<Turn>() {
            let _ = HISTORY.try_with(|history| {
                let (retained, copied) = history.get();
                if retained != 0 && size == retained * size_of::<Turn>() {
                    history.set((retained, copied + retained));
                }
            });
        }
    }

    pub(super) fn measure<R>(retained: usize, during: impl FnOnce() -> R) -> (R, usize) {
        HISTORY.set((retained, 0));
        let result = during();
        (result, HISTORY.replace((0, 0)).1)
    }
}

fn reply_fixture() -> (CoreEngine, Reply) {
    struct Measure;
    impl StyledPlatform for Measure {
        fn measure(&self, _: &Measurement<'_>) -> Metrics {
            Metrics {
                width: 10.0,
                height: 10.0,
                baseline: 8.0,
            }
        }
    }
    let plan = contract::compile(
        "type Item = {\n  value: string,\n}\nsource read() -> Item:\n  url \"https://items.example/item\"\ncomponent App:\n  resource item = read() as shape Item else empty()\n  state counter = 0\n  action increment:\n    counter = counter + 1\n  view:\n    column:\n      text item.value\n      button press=increment testId=\"turn\":\n        text `${counter}`\n",
    )
    .unwrap();
    let reply = Reply::Response {
        status: 200,
        headers: vec![],
        body: br#"{"value":"done"}"#.to_vec(),
    };
    let engine = CoreEngine::new(
        plan,
        1,
        HostInputs {
            viewport: Viewport {
                width: 390.,
                height: 844.,
                font: 17.,
            },
            platform: Box::new(Measure),
            column: exact_kernel_style::style::metrics::column(),
        },
    )
    .unwrap();
    (engine, reply)
}

#[test]
fn a_duplicate_reply_after_forgetting_uses_the_absolute_index() {
    let (engine, reply) = reply_fixture();
    let mut loaded = Loaded::new(engine, Faults::default(), 1024);
    loaded.open("/").unwrap();
    let work = loaded.take_work().pop().expect("open issues the request");
    assert_eq!(
        loaded.deliver(&work.capability, reply.clone()),
        Verdict::Accepted
    );
    loaded.forget_turns(1);
    assert_eq!(loaded.engine.turns(0)[0].index, 1);
    assert_eq!(loaded.deliver(&work.capability, reply), Verdict::Consumed);
    assert_eq!(
        loaded
            .turns(2)
            .iter()
            .map(|turn| (turn.index, turn.verdict))
            .collect::<Vec<_>>(),
        [(2, Verdict::Consumed)],
        "the duplicate reply must follow the accepted delivery"
    );
    assert_eq!(loaded.next_turn_index(), 3);
    let Ok(Answered::Node(Some(node))) = loaded.sync(Question::Find {
        test_id: "turn".into(),
    }) else {
        panic!("expected the increment button");
    };
    assert_eq!(loaded.post(Event::Press { node }), Verdict::Queued);
    assert_eq!(loaded.run(), Verdict::Accepted);
    loaded.forget_turns(3);
    assert_eq!(loaded.engine.turns(0)[0].index, 2);
    assert_eq!(
        loaded
            .turns(2)
            .iter()
            .map(|turn| (turn.index, turn.verdict))
            .collect::<Vec<_>>(),
        [(2, Verdict::Consumed), (3, Verdict::Accepted)]
    );
    assert_eq!(loaded.next_turn_index(), 4);
}

#[test]
fn loaded_forget_turns_prunes_refused_and_preserves_indices() {
    // Scenario A: interleaved refusals and engine turns with periodic forget_turns(next_turn_index()).
    let (engine, reply) = reply_fixture();
    let mut loaded = Loaded::new(engine, Faults::default(), 1024);
    loaded.open("/").unwrap();
    let work = loaded.take_work().pop().expect("open issues the request");
    assert_eq!(
        loaded.deliver(&work.capability, reply.clone()),
        Verdict::Accepted
    );
    let Ok(Answered::Node(Some(node))) = loaded.sync(Question::Find {
        test_id: "turn".into(),
    }) else {
        panic!("expected increment button");
    };
    let mut expected_next = loaded.next_turn_index();
    for step in 0..200u64 {
        assert_eq!(
            loaded.deliver(&work.capability, reply.clone()),
            Verdict::Consumed
        );
        expected_next += 1;
        assert_eq!(loaded.next_turn_index(), expected_next);
        if step % 3 == 0 {
            assert_eq!(loaded.post(Event::Press { node }), Verdict::Queued);
            assert_eq!(loaded.run(), Verdict::Accepted);
            expected_next += 1;
            assert_eq!(loaded.next_turn_index(), expected_next);
        }
        loaded.forget_turns(loaded.next_turn_index());
        assert!(
            loaded.retained_refused_len() <= 2,
            "step {step}: retained refused {} exceeded bound 2",
            loaded.retained_refused_len()
        );
        let from_zero = loaded.turns(0);
        assert!(
            !from_zero.is_empty(),
            "turns(0) must keep at least the newest record"
        );
        assert_eq!(
            from_zero.last().unwrap().index,
            expected_next - 1,
            "step {step}: newest turn index mismatch"
        );
        for pair in from_zero.windows(2) {
            assert!(
                pair[0].index < pair[1].index,
                "step {step}: non-monotonic merged indices {:?} vs {:?}",
                pair[0].index,
                pair[1].index
            );
        }
    }

    // Scenario B: 200 consecutive refusals at the same `at == engine_count` with zero engine turns,
    // followed by advancing engine turns and checking turns(0) / turns(from) against exact indices.
    let (engine, reply) = reply_fixture();
    let mut loaded = Loaded::new(engine, Faults::default(), 1024);
    loaded.open("/").unwrap();
    let work = loaded.take_work().pop().expect("open issues the request");
    assert_eq!(
        loaded.deliver(&work.capability, reply.clone()),
        Verdict::Accepted
    );
    let Ok(Answered::Node(Some(node))) = loaded.sync(Question::Find {
        test_id: "turn".into(),
    }) else {
        panic!("expected increment button");
    };
    let initial_engine_turn = loaded.next_turn_index() - 1;
    let mut expected_next = loaded.next_turn_index();
    for i in 0..200u64 {
        assert_eq!(
            loaded.deliver(&work.capability, reply.clone()),
            Verdict::Consumed
        );
        expected_next += 1;
        loaded.forget_turns(loaded.next_turn_index());
        assert!(
            loaded.retained_refused_len() <= 2,
            "trailing refusal {i}: retained {} exceeded bound 2",
            loaded.retained_refused_len()
        );
        let turns = loaded.turns(0);
        // Once forget_turns has moved past the engine turn (index 1) and pruned refusal index 2,
        // `turns(0)` must start at the oldest still-kept record (never returning forgotten turns or
        // shifting index 1 into the refused range).
        assert!(
            !turns.is_empty(),
            "trailing refusal {i}: turns(0) must keep at least the newest record"
        );
        for pair in turns.windows(2) {
            assert!(
                pair[0].index < pair[1].index,
                "trailing refusal {i}: non-monotonic merged indices {:?} vs {:?}",
                pair[0].index,
                pair[1].index
            );
        }
        assert_eq!(
            turns.last().unwrap().index,
            expected_next - 1,
            "trailing refusal {i}: newest refusal index mismatch"
        );
        assert_eq!(
            turns.last().unwrap().verdict,
            Verdict::Consumed,
            "trailing refusal {i}: newest record must be the Consumed refusal"
        );
        // Even if the underlying engine still retains its last turn (`initial_engine_turn`),
        // `turns(initial_engine_turn)` must never shift `initial_engine_turn` to a later index.
        for t in &turns {
            if matches!(t.verdict, Verdict::Accepted) {
                assert_eq!(
                    t.index, initial_engine_turn,
                    "trailing refusal {i}: kept engine turn shifted from {initial_engine_turn} to {}",
                    t.index
                );
            }
        }
    }
    // Now advance the engine: the new engine turn must land at `expected_next`, folding the tail cleanly.
    assert_eq!(loaded.post(Event::Press { node }), Verdict::Queued);
    assert_eq!(loaded.run(), Verdict::Accepted);
    let press_idx = expected_next;
    expected_next += 1;
    assert_eq!(loaded.next_turn_index(), expected_next);
    let turns = loaded.turns(press_idx);
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].index, press_idx);
    assert_eq!(turns[0].verdict, Verdict::Accepted);
    loaded.forget_turns(loaded.next_turn_index());
    assert!(loaded.retained_refused_len() <= 2);
    let after_fold = loaded.turns(0);
    assert_eq!(after_fold.last().unwrap().index, press_idx);
    assert_eq!(after_fold.last().unwrap().verdict, Verdict::Accepted);

    // Scenario C: engine with no-op `forget_turns` still produces strictly monotonic valid turns(0).
    #[derive(Default)]
    struct NoOpForgetEngine {
        next: u64,
        turns: Vec<Turn>,
        work: Vec<Work<CapabilityInfo>>,
    }
    impl Engine for NoOpForgetEngine {
        type Capability = CapabilityInfo;
        fn info(c: &CapabilityInfo) -> CapabilityInfo {
            c.clone()
        }
        fn post(&mut self, _: Event) -> Verdict {
            Verdict::Queued
        }
        fn run(&mut self) -> Verdict {
            let idx = self.next;
            self.next += 1;
            self.turns.push(Turn {
                index: idx,
                cause: Cause::Open("/".into()),
                writes: vec![],
                reads: vec![],
                verdict: Verdict::Accepted,
                released: vec![],
                cancelled: vec![],
                url: "/".into(),
                arrival: None,
            });
            Verdict::Accepted
        }
        fn sync(&mut self, _: Question) -> Result<Answered, Verdict> {
            Err(Verdict::Ended)
        }
        fn resize(&mut self, _: Viewport) -> Verdict {
            Verdict::Accepted
        }
        fn refuse(&mut self, _: Acknowledgement) -> Verdict {
            Verdict::Accepted
        }
        fn acknowledge(&mut self, _: Acknowledgement) -> Verdict {
            Verdict::Accepted
        }
        fn deliver(&mut self, _: &CapabilityInfo, _: Reply) -> Verdict {
            self.run()
        }
        fn take_work(&mut self) -> Vec<Work<CapabilityInfo>> {
            std::mem::take(&mut self.work)
        }
        fn take_cancelled(&mut self) -> Vec<Ticket> {
            vec![]
        }
        fn take_revision(&mut self) -> Result<Option<Revision>, String> {
            Ok(None)
        }
        fn open(&mut self, url: &str) -> Result<String, Refusal> {
            self.run();
            self.work.push(Work {
                capability: CapabilityInfo {
                    ticket: 1,
                    session: 1,
                    generation: 1,
                    owner: 1,
                    kind: exact_model::Kind::OneShot,
                },
                target: "t".into(),
                method: "GET".into(),
                url: "https://noop.example/a".into(),
                headers: vec![],
                body: vec![],
                forced: false,
                cacheable: true,
            });
            Ok(url.into())
        }
        fn url(&self) -> String {
            "/".into()
        }
        fn turns(&self, from: u64) -> Vec<Turn> {
            self.turns
                .iter()
                .filter(|t| t.index >= from)
                .cloned()
                .collect()
        }
        fn next_turn_index(&self) -> u64 {
            self.next
        }
        // Uses default no-op `forget_turns`.
    }
    let mut noop_loaded = Loaded::new(NoOpForgetEngine::default(), Faults::default(), 1024);
    noop_loaded.open("/").unwrap();
    let w = noop_loaded.take_work().pop().unwrap();
    assert_eq!(
        noop_loaded.deliver(&w.capability, reply.clone()),
        Verdict::Accepted
    );
    for _ in 0..10 {
        assert_eq!(
            noop_loaded.deliver(&w.capability, reply.clone()),
            Verdict::Consumed
        );
        noop_loaded.run();
        noop_loaded.forget_turns(noop_loaded.next_turn_index());
        assert!(noop_loaded.retained_refused_len() <= 2);
        let ts = noop_loaded.turns(0);
        for pair in ts.windows(2) {
            assert!(pair[0].index < pair[1].index);
        }
        assert_eq!(ts.last().unwrap().index, noop_loaded.next_turn_index() - 1);
    }
}

fn refused_completion_history(count: fn(&CoreEngine) -> usize) -> Vec<usize> {
    use std::time::Instant;

    let mut copies = Vec::new();
    for retained in [8, 64, 512] {
        let (engine, reply) = reply_fixture();
        let mut loaded = Loaded::with_turn_count(engine, Faults::default(), 1024, count);
        loaded.open("/").unwrap();
        let work = loaded
            .take_work()
            .pop()
            .expect("opening issues the request");
        assert_eq!(
            loaded.deliver(&work.capability, reply.clone()),
            Verdict::Accepted
        );
        let Ok(Answered::Node(Some(node))) = loaded.sync(Question::Find {
            test_id: "turn".into(),
        }) else {
            panic!("the turn control is shown");
        };
        for _ in loaded.engine.next_turn_index()..retained as u64 {
            assert_eq!(loaded.engine.post(Event::Press { node }), Verdict::Queued);
            assert_eq!(loaded.engine.run(), Verdict::Accepted);
        }
        assert_eq!(loaded.engine.turns(0).len(), retained);
        let start = Instant::now();
        let (verdict, materialized) =
            history_allocations::measure(retained, || loaded.deliver(&work.capability, reply));
        assert_eq!(verdict, Verdict::Consumed);
        let elapsed = start.elapsed();
        let turns = loaded.turns(retained as u64);
        assert_eq!(turns.len(), 1);
        assert_eq!(turns[0].index, retained as u64);
        assert_eq!(turns[0].verdict, Verdict::Consumed);
        println!(
            "{retained} retained turns | {} materialized | {} µs",
            materialized,
            elapsed.as_micros()
        );
        copies.push(materialized);
    }
    copies
}
