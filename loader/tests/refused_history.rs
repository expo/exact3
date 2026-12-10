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
