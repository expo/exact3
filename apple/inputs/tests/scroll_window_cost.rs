#![cfg(all(target_os = "macos", not(exact_apple_canvas)))]

// These are the exact_clock_shown_* entries selected for a list with a clock.
use exact_apple_inputs::{
    captured::{both as product, exact_links_create, Now},
    transport,
};
use exact_apple_session::{
    exact_revision_header, exact_revision_release, exact_revision_rows, exact_snapshot_all,
    exact_snapshot_apply, exact_snapshot_children, exact_snapshot_create, exact_snapshot_free,
    exact_snapshot_header, exact_snapshot_node, exact_snapshot_text, links,
};
use exact_engine_api::{Acknowledgement, DEFAULT_VIEWPORT};
use exact_engine_cost::{measured, Cost};
use exact_scene::{Array, Header, Kind, Metrics, Removal, Revision, Table, Target, Text};
use serde_json::json;
use std::{collections::BTreeSet, ffi::c_void, ptr, slice};

const PORT: usize = 96;
const ROW: usize = 32;
const START: usize = PORT / ROW;
const WINDOW: usize = 9;

extern "C" {
    fn exact_clock_shown_live_clock(session: *mut c_void, now: Now) -> bool;
    fn exact_clock_shown_carrier_poll(
        session: *mut c_void,
        context: *mut c_void,
        start: extern "C" fn(*mut c_void, *mut c_void),
        abort: extern "C" fn(*mut c_void, u64),
    );
    fn exact_clock_shown_carrier_deliver(
        session: *mut c_void,
        request: *const c_void,
        reply: *mut c_void,
        len: *mut usize,
    ) -> *const u8;
}

unsafe extern "C" fn uptime_ms() -> f64 {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    assert_eq!(libc::clock_gettime(libc::CLOCK_UPTIME_RAW, &mut time), 0);
    time.tv_sec as f64 * 1_000.0 + time.tv_nsec as f64 / 1_000_000.0
}

struct SessionHandle(*mut c_void);
impl Drop for SessionHandle {
    fn drop(&mut self) {
        unsafe { product::exact_session_free(self.0) };
    }
}

struct HeldSnapshot(*mut c_void);
impl Drop for HeldSnapshot {
    fn drop(&mut self) {
        unsafe { exact_snapshot_free(self.0) };
    }
}

struct Taken(*mut c_void);
impl Drop for Taken {
    fn drop(&mut self) {
        unsafe { exact_revision_release(self.0) };
    }
}

struct Request(*mut c_void);
impl Drop for Request {
    fn drop(&mut self) {
        unsafe { transport::exact_carrier_release(self.0) };
    }
}

unsafe fn registry(_plan: &[u8], _source: RowSource) -> *mut c_void {
    let links = exact_links_create();
    transport::requests::exact_links_requests(links);
    links::lists::select(links);
    links
}

unsafe fn deliver_rows(session: *mut c_void, body: &[u8]) {
    #[derive(Default)]
    struct Work {
        requests: Vec<Request>,
        cancelled: Vec<u64>,
    }
    extern "C" fn start(context: *mut c_void, raw: *mut c_void) {
        unsafe { (*context.cast::<Work>()).requests.push(Request(raw)) };
    }
    extern "C" fn abort(context: *mut c_void, ticket: u64) {
        unsafe { (*context.cast::<Work>()).cancelled.push(ticket) };
    }
    let mut work = Work::default();
    exact_clock_shown_carrier_poll(session, ptr::from_mut(&mut work).cast(), start, abort);
    assert!(work.cancelled.is_empty(), "Reply: unexpected cancellation");
    let [request] = <[_; 1]>::try_from(work.requests)
        .ok()
        .expect("Reply: expected one HTTP request");
    let mut len = 0;
    let url = transport::exact_carrier_url(request.0, &mut len);
    assert_eq!(
        slice::from_raw_parts(url, len),
        b"https://cost.example/notes",
        "Reply: request URL"
    );
    let method = transport::exact_carrier_method(request.0, &mut len);
    assert_eq!(
        slice::from_raw_parts(method, len),
        b"GET",
        "Reply: request method"
    );
    let reply = transport::exact_carrier_response(200);
    transport::exact_carrier_body(reply, body.as_ptr(), body.len());
    let verdict = exact_clock_shown_carrier_deliver(session, request.0, reply, &mut len);
    assert_eq!(
        slice::from_raw_parts(verdict, len),
        b"Accepted",
        "Reply: delivery verdict"
    );
}

unsafe extern "C" fn measure_text(
    text: *const u8,
    len: usize,
    size: f32,
    width: f32,
    out: *mut Metrics,
) {
    let text = std::str::from_utf8(slice::from_raw_parts(text, len)).unwrap();
    let natural = text.chars().count() as f32 * size * 0.5;
    let lines = if width > 0. {
        (natural / width).ceil().max(1.)
    } else {
        text.len().max(1) as f32
    };
    *out = Metrics {
        width: natural.min(width),
        height: size * lines,
        baseline: size * 0.8,
    };
}

unsafe fn error(session: *mut c_void) -> String {
    let mut count = 0;
    let bytes = product::exact_session_error(session, &mut count);
    String::from_utf8(slice::from_raw_parts(bytes, count).to_vec()).unwrap()
}

unsafe fn show(session: *mut c_void, held: *mut c_void, revision: &Taken, source: RowSource) {
    let h = *exact_revision_header(revision.0);
    assert!(
        exact_snapshot_apply(held, revision.0),
        "{source:?}: held snapshot refused revision {}",
        h.revision
    );
    let ack = Acknowledgement::new(h.session, h.revision, h.generation);
    assert!(
        product::exact_session_acknowledge(session, &ack),
        "{source:?}: {}",
        error(session)
    );
}

unsafe fn settle(session: *mut c_void, held: *mut c_void, source: RowSource) {
    for _ in 0..64 {
        let revision = Taken(product::exact_session_take(session));
        if revision.0.is_null() {
            assert_eq!(error(session), "", "{source:?}: settling publication");
            return;
        }
        show(session, held, &revision, source);
    }
    panic!("{source:?}: scroll publication did not settle");
}

unsafe fn check_window(
    held: *mut c_void,
    node: u32,
    n: usize,
    offset: usize,
    source: RowSource,
) -> BTreeSet<usize> {
    let mut count = 0;
    let all = exact_snapshot_all(held, &mut count);
    let mut rows = BTreeSet::new();
    for &id in slice::from_raw_parts(all, count) {
        let mut len = 0;
        let text = exact_snapshot_text(held, id, &mut len);
        let text = std::str::from_utf8(slice::from_raw_parts(text, len)).unwrap();
        if let Some(row) = text.strip_prefix("Note ") {
            let row = row.split_once(' ').unwrap().0.parse::<usize>().unwrap();
            assert!(rows.insert(row), "{source:?}: duplicate row {row}");
        }
    }
    let first = offset - START + 1;
    let last = first + WINDOW - 1;
    assert_eq!(
        rows,
        (first..=last).collect(),
        "{source:?}: {n} rows at offset {offset}"
    );
    let list = exact_snapshot_node(held, node)
        .as_ref()
        .expect("missing list in held snapshot");
    assert_eq!(list.height, PORT as f32, "{source:?}: port height");
    exact_snapshot_children(held, node, &mut count);
    assert_eq!(
        count,
        WINDOW + usize::from(first > 1) + usize::from(last < n),
        "{source:?}: window children"
    );
    rows
}

unsafe fn departing_nodes(
    held: *mut c_void,
    list: u32,
    n: usize,
    first: usize,
    entered: usize,
) -> Vec<u64> {
    let mut count = 0;
    let children = exact_snapshot_children(held, list, &mut count);
    let children = slice::from_raw_parts(children, count);
    let leading = usize::from(first > 1);
    let mut pending = children[leading..leading + entered].to_vec();
    if first + WINDOW - 1 + entered == n {
        pending.push(*children.last().unwrap());
    }
    let mut keys = Vec::new();
    while let Some(node) = pending.pop() {
        let record = exact_snapshot_node(held, node)
            .as_ref()
            .expect("missing departing node");
        keys.push(record.key());
        let children = exact_snapshot_children(held, node, &mut count);
        pending.extend_from_slice(slice::from_raw_parts(children, count));
    }
    keys.sort_unstable();
    keys
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Payload {
    items: usize,
    removals: usize,
    sides: usize,
    records: usize,
    list_rows: usize,
    text_rows: usize,
    text_bytes: usize,
    non_text_bytes: usize,
}

unsafe fn payload(revision: &Taken, departing: &[u64], source: RowSource) -> Payload {
    let schema = &*revision.0.cast::<Revision>();
    let mut payload = Payload::default();
    let mut texts: &[Text] = &[];
    let mut utf8: &[u8] = &[];
    let mut removed = Vec::new();
    for array in (0..).map_while(Array::of) {
        let mut count = 0;
        let rows = exact_revision_rows(revision.0, array as u32, &mut count);
        let (expected, expected_count) = schema.array(array);
        assert_eq!(count, expected_count, "{source:?} {array:?}: C array count");
        if count == 0 {
            continue;
        }
        assert_eq!(
            rows,
            expected.cast(),
            "{source:?} {array:?}: C array pointer"
        );
        match array {
            Array::Nodes => payload.items = count,
            Array::Removals => {
                payload.removals = count;
                removed.extend(
                    slice::from_raw_parts(rows.cast::<Removal>(), count)
                        .iter()
                        .filter(|r| r.table == Table::Node as u32)
                        .map(|r| r.key),
                );
            }
            Array::Children => {}
            Array::Utf8 => {
                payload.text_bytes = count;
                utf8 = slice::from_raw_parts(rows.cast(), count);
            }
            Array::Texts => {
                payload.text_rows = count;
                payload.sides += count;
                texts = slice::from_raw_parts(rows.cast(), count);
            }
            _ => payload.sides += count,
        }
    }
    removed.sort_unstable();
    assert_eq!(removed, departing, "{source:?}: C node removals");
    payload.non_text_bytes = schema.size() - payload.text_bytes;
    payload.records = payload.items + payload.removals + payload.sides;
    let utf8 = std::str::from_utf8(utf8).expect("the text arena must be UTF-8");
    payload.list_rows = texts
        .iter()
        .filter(|text| {
            let start = text.text_offset as usize;
            let end = start + text.text_count as usize;
            utf8.get(start..end)
                .expect("text row outside the text arena")
                .starts_with("Note ")
        })
        .count();
    payload
}

struct Reading {
    payload: Payload,
    cost: Cost,
    load: f64,
}

#[derive(Clone, Copy, Debug)]
enum RowSource {
    Reply,
    State,
}

#[derive(Clone, Copy, Debug)]
enum Position {
    First,
    Last,
}

impl Position {
    fn start(self, n: usize, entered: usize) -> usize {
        match self {
            Self::First => START,
            Self::Last => n - WINDOW - entered + START,
        }
    }
}

unsafe fn sample(
    source: RowSource,
    plan: &[u8],
    body: &[u8],
    n: usize,
    entered: usize,
    position: Position,
) -> Reading {
    let v = DEFAULT_VIEWPORT;
    let session = SessionHandle(product::plain_scroll(
        plan.as_ptr(),
        plan.len(),
        7,
        v.width,
        v.height,
        v.font,
        Some(measure_text),
        registry(plan, source),
    ));
    let raw = session.0;
    assert!(
        !raw.is_null(),
        "{source:?}: captured constructor returned no session"
    );
    assert!(
        exact_clock_shown_live_clock(raw, uptime_ms),
        "{source:?}: {}",
        error(raw)
    );
    if matches!(source, RowSource::Reply) {
        deliver_rows(raw, body);
    }
    let held = HeldSnapshot(exact_snapshot_create());
    settle(raw, held.0, source);
    let mut count = 0;
    let all = exact_snapshot_all(held.0, &mut count);
    assert!(
        count > 0 && !all.is_null(),
        "{source:?}: the product showed no nodes"
    );
    let scrolls: Vec<_> = slice::from_raw_parts(all, count)
        .iter()
        .copied()
        .filter(|&id| {
            exact_snapshot_node(held.0, id)
                .as_ref()
                .expect("missing node from snapshot preorder")
                .kind
                == Kind::Scroll as u32
        })
        .collect();
    let [node] = scrolls[..] else {
        panic!("{source:?}: expected one list, shown scroll nodes: {scrolls:?}");
    };
    let start = position.start(n, entered);
    let first = start - START + 1;
    let target = |h: Header| Target {
        revision: h.revision,
        node,
        generation: exact_snapshot_node(held.0, node)
            .as_ref()
            .expect("missing list in held snapshot")
            .generation,
    };
    let h = *exact_snapshot_header(held.0);
    assert!(
        product::scrolled(
            raw,
            h.session,
            h.generation,
            &target(h),
            (start * ROW) as f64,
            (n * ROW - PORT) as f64,
            false,
        ),
        "{source:?}: {}",
        error(raw)
    );
    settle(raw, held.0, source);
    let before = check_window(held.0, node, n, start, source);
    let departing = departing_nodes(held.0, node, n, first, entered);

    let h = *exact_snapshot_header(held.0);
    let target = target(h);
    let offset = (start + entered) * ROW;
    let mut load = 0.0;
    assert_eq!(
        libc::getloadavg(&mut load, 1),
        1,
        "{source:?}: load average"
    );
    let (mut at, mut leeway, mut arm) = (0., 0., ptr::null_mut());
    // All work in this process is synchronous during this bracket.
    let ((posted, armed, revision), cost) = measured(|| {
        let posted = product::scrolled(
            raw,
            h.session,
            h.generation,
            &target,
            offset as f64,
            (n * ROW - PORT) as f64,
            false,
        );
        let armed = product::read_deadline(raw, uptime_ms(), &mut at, &mut leeway, &mut arm);
        (posted, armed, Taken(product::exact_session_take(raw)))
    });
    exact_apple_inputs::captured::exact_armed_deadline_release(arm);
    assert!(
        !armed && arm.is_null(),
        "{source:?}: the idle list must leave no deadline armed"
    );
    assert!(
        posted && !revision.0.is_null(),
        "{source:?}: {}",
        error(raw)
    );
    let delta = *exact_revision_header(revision.0);
    assert_eq!(delta.whole, 0, "{source:?}: expected a delta");
    assert_eq!(delta.base, h.revision, "{source:?}: base revision");
    let payload = payload(&revision, &departing, source);
    show(raw, held.0, &revision, source);
    let after = check_window(held.0, node, n, start + entered, source);
    assert_eq!(
        before.difference(&after).copied().collect::<Vec<_>>(),
        (first..first + entered).collect::<Vec<_>>(),
        "{source:?}: departed rows"
    );
    assert_eq!(
        after.difference(&before).copied().collect::<Vec<_>>(),
        (first + WINDOW..first + WINDOW + entered).collect::<Vec<_>>(),
        "{source:?}: entered rows"
    );
    assert_eq!(payload.list_rows, entered, "{source:?}: entering text rows");
    let remaining = Taken(product::exact_session_take(raw));
    assert!(
        remaining.0.is_null(),
        "{source:?}: one report published more than one revision"
    );
    assert_eq!(error(raw), "", "{source:?}: final take");
    Reading {
        payload,
        cost,
        load,
    }
}

fn plan(rows: RowSource, n: usize) -> Vec<u8> {
    let source = include_str!("../../../engine/cost/fixtures/rows.contract");
    let list_body = "      column\n        for";
    assert_eq!(
        source.matches(list_body).count(),
        1,
        "{rows:?}: find the row fixture's list body"
    );
    let mut source = source.replace(list_body, &format!(
        "      list testId=\"window\" virtualized=true height={PORT} estimated-item-height={ROW} scrollTop=offset\n        for"
    ));
    if matches!(rows, RowSource::State) {
        let reply = "  resource list = rows() as shape Row[] else empty()";
        let refresh = "mutation refreshed as shape Row queue refreshes list";
        for anchor in [reply, refresh] {
            assert_eq!(source.matches(anchor).count(), 1, "{rows:?}: {anchor}");
        }
        source = source
            .replace(
                reply,
                &format!(
                    "  state list: Row[] = range({n}).map(i => Row(id=i + 1, title=`Note ${{i + 1}}`))"
                ),
            )
            .replace(refresh, "mutation refreshed as shape Row queue");
    }
    let plan = contract::compile(&source)
        .unwrap_or_else(|error| panic!("{rows:?}: row fixture did not compile: {error:?}"));
    assert!(
        !plan.fetches.is_empty(),
        "{rows:?}: the fixture must select the HTTP carrier"
    );
    assert!(
        !exact_core_engine::never_wakes(&plan),
        "{rows:?}: the fixture must select the clock entries"
    );
    plan.encode()
}

fn body(n: usize) -> Vec<u8> {
    let rows: Vec<_> = (1..=n)
        .map(|id| json!({"id": id, "title": format!("Note {id}")}))
        .collect();
    let body = serde_json::to_vec(&rows).unwrap();
    assert!(
        body.len() <= transport::exact_carrier_body_ceiling(),
        "Reply: the loader's reply exceeds the carrier body ceiling"
    );
    body
}

fn check_fixture(source: RowSource) -> Vec<String> {
    use Position::{First, Last};
    let mut medians = Vec::new();
    for (position, n, entered) in [
        (First, 11, 1),
        (First, 100, 1),
        (First, 1000, 1),
        (First, 10000, 1),
        (First, 10000, 2),
        (First, 10000, 4),
        (First, 10000, 8),
        (Last, 100, 1),
        (Last, 10000, 1),
    ] {
        let case = format!("{source:?} position={position:?} n={n} entered={entered}");
        println!("reading {case}");
        let plan = plan(source, n);
        let body = match source {
            RowSource::Reply => body(n),
            RowSource::State => Vec::new(),
        };
        for _ in 0..2 {
            unsafe { sample(source, &plan, &body, n, entered, position) };
        }
        let mut samples: Vec<_> = (0..7)
            .map(|_| unsafe { sample(source, &plan, &body, n, entered, position) })
            .collect();
        for reading in &samples {
            assert_eq!(
                reading.payload, samples[0].payload,
                "{case}: sample payload"
            );
            println!(
                "sample {case} instructions={} ns={} load={:.2}",
                reading.cost.instructions, reading.cost.ns, reading.load
            );
        }
        samples.sort_by_key(|r| r.cost.instructions);
        let reading = samples.swap_remove(3);
        println!(
            "median {case} {:?} instructions={} ns={} load={:.2}",
            reading.payload, reading.cost.instructions, reading.cost.ns, reading.load
        );
        medians.push(reading);
    }
    let mut failures = Vec::new();
    // The entering row's label is the same near the top at every length. At the far end it names
    // the row's key and position, which each gain two digits from 100 to 10,000 rows.
    for (position, rows, text_growth, baseline, reading) in [
        (First, 1000, 0, &medians[1], &medians[2]),
        (First, 10000, 0, &medians[1], &medians[3]),
        (Last, 10000, 4, &medians[7], &medians[8]),
    ] {
        let expected = Payload {
            text_bytes: baseline.payload.text_bytes + text_growth,
            ..baseline.payload
        };
        if reading.payload != expected {
            failures.push(format!(
                "{source:?} {position:?}: one-row payload at {rows} rows is {:?}, expected {expected:?}",
                reading.payload
            ));
        }
        if reading.cost.instructions * 100 > baseline.cost.instructions * 110 {
            failures.push(format!(
                "{source:?} {position:?}: one-row scroll from 100 to {rows} list rows rose from {} to {} instructions",
                baseline.cost.instructions, reading.cost.instructions
            ));
        }
    }
    failures
}

#[test]
#[ignore = "reads macOS instructions; run alone in release mode"]
fn scroll_window_cost() {
    assert!(
        !cfg!(debug_assertions),
        "the instruction law holds for optimized code; run with --release"
    );
    let failures: Vec<_> = [RowSource::Reply, RowSource::State]
        .into_iter()
        .flat_map(check_fixture)
        .collect();
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
