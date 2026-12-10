//! A scroll of a routed page with nothing pending allocates nothing to learn whether a
//! navigation entry covers its list, however many visits the router holds.
use exact_core_engine::{CoreEngine, HostInputs};
use exact_engine_api::*;
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

struct Counting;
thread_local! {
    static ALLOCATIONS: Cell<Option<usize>> = const { Cell::new(None) };
}
fn counted() {
    let _ = ALLOCATIONS.try_with(|c| c.set(c.get().map(|n| n + 1)));
}
// SAFETY: every call forwards to the system allocator unchanged.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        counted();
        System.alloc(layout)
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        System.dealloc(ptr, layout)
    }
    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        counted();
        System.realloc(ptr, layout, size)
    }
}
#[global_allocator]
static COUNTING: Counting = Counting;

struct Fixed;
impl StyledPlatform for Fixed {
    fn measure(&self, _: &exact_scene::text::Measurement<'_>) -> Metrics {
        Metrics::new(20., 10., 8.)
    }
}

fn source(tab: &str) -> String {
    format!(
        "routes nav\n  {tab}home \"/\"\n    item \"/item/:id\"\n  {tab}away \"/away\"\n  notfound\ncomponent App\n  action open\n    nav = push(nav, \"/item/1\")\n  action pick(name: string)\n    nav = select(nav, name)\n  view\n    main navigationKey=`${{top(nav).id}}`\n      button press=open testId=\"open\"\n        text \"open\"\n      button press=pick(\"home\") testId=\"home\"\n        text \"home\"\n      button press=pick(\"away\") testId=\"away\"\n        text \"away\"\n      for t in nav.tabs key=t.name\n        for e in t.stack key=e.id\n          column navigationKey=`${{e.id}}`\n            if e.name == \"home\"\n              list height=40 overflow-y=\"auto\" testId=\"rows\"\n                text \"row\"\n"
    )
}

/// The same list on a page with no router.
const PLAIN: &str = "component App\n  view\n    main\n      list height=40 overflow-y=\"auto\" testId=\"rows\"\n        text \"row\"\n";

fn find(engine: &mut CoreEngine, id: &str) -> u32 {
    let question = Question::Find { test_id: id.into() };
    match engine.sync(question) {
        Ok(Answered::Node(Some(node))) => node,
        other => panic!("{id}: {other:?}"),
    }
}

fn settle(engine: &mut CoreEngine) {
    while let Some(revision) = engine.take_revision().unwrap() {
        let h = revision.header;
        let shown = Acknowledgement::new(h.session, h.revision, h.generation);
        assert_eq!(engine.acknowledge(shown), Verdict::Accepted);
    }
}

/// The allocations of one scroll turn of the page's list, after `presses` are presented.
fn scroll(source: &str, presses: &[&str], verdict: Verdict) -> usize {
    let plan = contract::compile(source).unwrap();
    let host = HostInputs {
        viewport: Viewport {
            width: 320.,
            height: 640.,
            font: 16.,
        },
        platform: Box::new(Fixed),
        column: exact_kernel_style::style::metrics::Column::Web,
    };
    let mut engine = CoreEngine::new(&plan, 7, host).unwrap();
    engine.open("/").unwrap();
    settle(&mut engine);
    for id in presses {
        let node = find(&mut engine, id);
        engine.post(Event::Press { node });
        assert_eq!(engine.run(), Verdict::Accepted);
    }
    settle(&mut engine);
    let node = find(&mut engine, "rows");
    // The first turns apply what the last revisions left behind and give the turn list room.
    let mut made = 0;
    for _ in 0..8 {
        engine.forget_turns(u64::MAX);
        let event = Event::Scroll {
            node,
            motion: ScrollMotion::Offset(0.),
            position: None,
        };
        ALLOCATIONS.with(|c| c.set(Some(0)));
        engine.post(event);
        let answered = engine.run();
        made = ALLOCATIONS.with(|c| c.replace(None)).unwrap();
        assert_eq!(answered, verdict);
    }
    made
}

#[test]
fn a_clean_scroll_allocates_nothing_for_what_was_visited() {
    let plain = scroll(PLAIN, &[], Verdict::Accepted);
    let mut read = Vec::new();
    for visits in [1, 8, 64] {
        let pushed = vec!["open"; visits];
        // A list of the selected tab under its pushed pages, of the selected tab beside
        // another's, and of a router that declares no tab.
        read.push(scroll(&source("tab "), &pushed, Verdict::Dropped));
        let beside = [&["away"], &*pushed, &["home"]].concat();
        read.push(scroll(&source("tab "), &beside, Verdict::Accepted));
        read.push(scroll(&source(""), &pushed, Verdict::Dropped));
    }
    println!("{plain} without a router; by visits {read:?}");
    let accepted = |at: usize| at % 3 == 1;
    let dropped: Vec<_> = (0..9)
        .filter(|at| !accepted(*at))
        .map(|at| read[at])
        .collect();
    assert!(dropped.iter().all(|n| *n <= plain), "{plain}: {read:?}");
    let taken: Vec<_> = (0..9)
        .filter(|at| accepted(*at))
        .map(|at| read[at])
        .collect();
    assert!(taken.iter().all(|n| *n == plain), "{plain}: {read:?}");
}
