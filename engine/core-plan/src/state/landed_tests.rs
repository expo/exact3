//! A list reply's changed positions, from its decoder to the rows its turn visits (LLP 1190
//! C9.2). Each shape of reply is delivered into a keyed region fed by the resource: the
//! decoder's positions are read, the kept occurrences matching reads are counted, and every
//! row's published text is compared with the reply's. A decoder that names too few
//! positions and one that names none are seeded as links.
use super::*;
use exact_core_data::{FetchLink, TicketState};
use exact_core_eval::{Scope, Trap};
use exact_core_regions::template::{within, Enclosing, Kept, Occurrences};
use exact_plan::{FetchesRow, TypesId};

const ROWS: &str = r#"type Row = {
  id: number,
  title: string,
}
source rows() as shape Row[]:
  url "https://rows.example/rows"
component App:
  resource list = rows() as shape Row[] else empty()
  action again:
    refresh list
  view:
    column testId="rows":
      FOR
"#;
const PLAIN: &str = "for item in list key=item.id\n        text item.title";
const WINDOW: &str = r#"list listStyle="none" virtualized=true estimated-item-height=24 height=96 width=120 testId="list"
        for item in list key=item.id
          text item.title height=24 testId=`row-${item.id}`"#;

/// A row of the reply: its id and title.
type Row = (usize, String);

fn base(n: usize) -> Vec<Row> {
    (1..=n).map(|id| (id, format!("Note {id}"))).collect()
}
fn body(rows: &[Row]) -> Vec<u8> {
    let rows: Vec<String> = (rows.iter())
        .map(|(id, title)| format!(r#"{{"id":{id},"title":"{title}"}}"#))
        .collect();
    format!("[{}]", rows.join(",")).into_bytes()
}

/// The decoder as linked, for any plan: its resources are found as it runs.
fn linked(
    p: &Plan,
    row: &FetchesRow,
    ty: TypesId,
    body: &[u8],
    held: Option<&Value>,
) -> Option<Value> {
    exact_core_fetch::listed(p, row, ty, body, held, asks)
}
fn asks(p: &Plan, resource: u32) -> bool {
    (crate::delivered_regions(p).iter()).any(|fed| fed.1 == resource)
}
/// One that leaves out the last position it found, and one that names none.
fn few(
    p: &Plan,
    row: &FetchesRow,
    ty: TypesId,
    body: &[u8],
    held: Option<&Value>,
) -> Option<Value> {
    let answer = (LINKED.reply)(p, row, ty, body, held)?;
    let Value::Record(landing) = &answer else {
        return Some(answer);
    };
    let mut left = landing.to_vec();
    if let Value::List(places) = &landing[1] {
        left[1] = Value::list(places[..places.len().saturating_sub(1)].to_vec());
    }
    Some(Value::record(left))
}
fn blind(
    p: &Plan,
    row: &FetchesRow,
    ty: TypesId,
    body: &[u8],
    held: Option<&Value>,
) -> Option<Value> {
    exact_core_fetch::listed(p, row, ty, body, held, |_, _| false)
}
const LINKED: FetchLink = exact_core_fetch::listing(exact_core_fetch::FETCHES, linked);
const FEW: FetchLink = FetchLink {
    reply: few,
    ..exact_core_fetch::FETCHES
};
const BLIND: FetchLink = FetchLink {
    reply: blind,
    ..exact_core_fetch::FETCHES
};

/// The regions as linked, for any plan.
const DELIVERING: crate::RegionLinks = crate::delivering(
    crate::keyed_regions_with::<{ crate::UNREAD_ROWS }>(),
    |program, p, region, scope, kept| {
        crate::delivered_rows(program, p, region, scope, kept, |p, region| {
            let fed = crate::delivered_regions(p);
            Some(fed.iter().find(|fed| fed.0 == region)?.1)
        })
    },
);

fn compiled(source: &str) -> Plan {
    Plan::decode(&contract::compile(source).unwrap().encode()).unwrap()
}
fn boot(view: &str, link: FetchLink) -> Session {
    boot_plan(&compiled(&ROWS.replace("FOR", view)), link, DELIVERING)
}
/// Boot any plan with the links a product whose plan delivers is given.
fn boot_plan(plan: &Plan, link: FetchLink, regions: crate::RegionLinks) -> Session {
    let links = crate::Links {
        fetches: Some(link),
        regions: Some(regions),
        property_mask: crate::DYNAMIC.property_mask | crate::DELIVERED,
        ..crate::DYNAMIC
    };
    let mut s = boot_selected(plan, 7, Constraints::new(120 * 64, 96 * 64), "/", 0., links)
        .expect("the plan boots");
    shown(&mut s);
    s
}
/// Take and acknowledge what the session has to publish.
fn shown(s: &mut Session) {
    while let Some(revision) = s.take_revision() {
        s.acknowledge(revision.epoch).unwrap();
    }
}
/// Every row's published text, in the order the column holds them.
fn texts(s: &Session) -> Vec<String> {
    let reader = s.reader();
    let order = reader.child_order(s.target("rows").expect("the column"));
    (0..order.len())
        .map(|at| reader.get(order.get(at).unwrap()).unwrap())
        .map(|node| node.text.try_string().unwrap())
        .collect()
}

/// What one delivered reply did: the positions its decoder kept, whether the body was
/// taken, and the kept occurrences matching read.
struct Landing {
    positions: Option<Vec<u32>>,
    taken: bool,
    visits: u64,
}

/// Deliver `body` as the reply to the list's next request.
fn land(s: &mut Session, body: &[u8]) -> Landing {
    let cap = match s.take_http().pop() {
        Some(issued) => issued.capability,
        None => {
            s.action(ActionsId(0), &[]).unwrap();
            s.take_http().pop().expect("a refreshed request").capability
        }
    };
    let value = s.decode_http(cap, body);
    let positions = s.landed_places(0);
    let before = s.core().table_work().read().rows_visited;
    let taken = value.is_some();
    // A refused body lands as the reply's failure.
    let _ = s.settle_answer(cap, value);
    let visits = s.core().table_work().read().rows_visited - before;
    shown(s);
    Landing {
        positions,
        taken,
        visits,
    }
}

fn titles(rows: &[Row]) -> Vec<String> {
    rows.iter().map(|(_, title)| title.clone()).collect()
}

/// A reply shape: its name, the rows it delivers over `base(n)`, the positions its decoder
/// must name (`None` for a reply that is the held list), and the kept occurrences matching
/// reads.
type Shape = (&'static str, Vec<Row>, Option<Vec<u32>>, u64);

/// The reply shapes C9 names. While the order stands matching reads the occurrences at the
/// named positions and no other. Owed by `1190/cost-laws`: a reply that changes the order
/// is matched as before, and each reading below is one its own fixture gives. Every survivor
/// is compared with the reply's item; an edit at `at` finds `at` keys standing before it,
/// reads each again to number the keys from the first that differs, and copies those.
fn shapes(n: usize) -> Vec<Shape> {
    let all: Vec<u32> = (0..n as u32).collect();
    let rows = n as u64;
    let mut out = vec![("equal", base(n), None, 0)];
    for (name, at) in [("first", 0), ("middle", n / 2), ("last", n - 1)] {
        let mut one = base(n);
        one[at].1.push('x');
        out.push((name, one, Some(vec![at as u32]), 1));
    }
    let every: Vec<Row> = (base(n).into_iter())
        .map(|(id, title)| (id, title + "x"))
        .collect();
    out.push(("every row", every, Some(all.clone()), rows));
    let fresh = (n + 1, format!("Note {}", n + 1));
    for (name, at) in [
        ("insert at the head", 0),
        ("insert in the middle", n / 2),
        ("insert at the tail", n),
    ] {
        let mut longer = base(n);
        longer.insert(at, fresh.clone());
        out.push((name, longer, Some(vec![at as u32]), 0));
    }
    for (name, at) in [
        ("removal at the head", 0),
        ("removal in the middle", n / 2),
        ("removal at the tail", n - 1),
    ] {
        let mut shorter = base(n);
        shorter.remove(at);
        out.push((name, shorter, Some(vec![]), 1));
    }
    let mut moved = base(n);
    let first = moved.remove(0);
    moved.push(first);
    out.push(("keyed move", moved, Some(vec![]), 1));
    // The last row goes and the one before it changes under the key it had: that position
    // is named and the surviving prefix runs are matched without visiting unchanged rows.
    let mut shortened = base(n);
    shortened.pop();
    shortened[n - 2].1.push('x');
    out.push((
        "shortened, its last row changed",
        shortened,
        Some(vec![n as u32 - 2]),
        2,
    ));
    out
}

/// Each shape at `n` rows: the decoder names exactly the changed positions; matching reads
/// the occurrences its shape gives and no other; every row shows the reply's title; and the
/// session that is told no position publishes the same.
fn each_shape(n: usize) {
    for (name, rows, positions, visits) in shapes(n) {
        let mut s = boot(PLAIN, LINKED);
        let mut control = boot(PLAIN, BLIND);
        land(&mut s, &body(&base(n)));
        land(&mut control, &body(&base(n)));
        let landing = land(&mut s, &body(&rows));
        land(&mut control, &body(&rows));
        // The behaviour first: a changed row left unvisited shows its old title here.
        assert_eq!(texts(&s), titles(&rows), "{name} at {n}: rows");
        assert_eq!(texts(&s), texts(&control), "{name} at {n}: control");
        if !cfg!(debug_assertions) {
            continue;
        }
        assert_eq!(landing.positions, positions, "{name} at {n}: positions");
        assert_eq!(landing.visits, visits, "{name} at {n}: visits");
    }
}

#[test]
fn matching_visits_the_changed_positions_and_no_other() {
    for n in [10, 100, 1_000] {
        each_shape(n);
    }
}

#[test]
fn matching_visits_the_changed_positions_and_no_other_at_ten_thousand_rows() {
    each_shape(10_000);
}

/// A body the decoder refuses part way names no position, reads no kept occurrence and
/// leaves every row; the next reply is handed its own positions.
#[test]
fn a_body_refused_part_way_hands_matching_nothing() {
    let n = 100;
    let mut s = boot(PLAIN, LINKED);
    land(&mut s, &body(&base(n)));
    let mut rows = base(n);
    rows[n / 2].1.push('x');
    let whole = body(&rows);
    for cut in [whole.len() / 3, whole.len() - 1] {
        let refused = land(&mut s, &whole[..cut]);
        assert!(!refused.taken && refused.positions.is_none(), "{cut}");
        assert_eq!(refused.visits, 0, "{cut}");
        assert_eq!(texts(&s), titles(&base(n)), "{cut}");
    }
    let landing = land(&mut s, &whole);
    assert_eq!(texts(&s), titles(&rows));
    if cfg!(debug_assertions) {
        assert_eq!(landing.positions, Some(vec![(n / 2) as u32]));
        assert_eq!(landing.visits, 1);
    }
}

/// Seed: a decoder that names one position too few. The row it leaves out keeps its old
/// title, so the comparison of the rows with the reply refuses it: a behaviour, not a
/// count.
#[test]
fn a_decoder_that_names_too_few_positions_shows_a_stale_row() {
    let n = 100;
    let mut rows = base(n);
    rows[3].1.push('x');
    rows[n - 2].1.push('x');
    let mut seeded = boot(PLAIN, FEW);
    land(&mut seeded, &body(&base(n)));
    let landing = land(&mut seeded, &body(&rows));
    if cfg!(debug_assertions) {
        assert_eq!(
            landing.positions,
            Some(vec![3]),
            "the seed names one of two"
        );
    }
    let shown = texts(&seeded);
    assert_ne!(shown, titles(&rows), "the stale row is seen");
    assert_eq!(shown[3], rows[3].1);
    assert_eq!(shown[n - 2], base(n)[n - 2].1, "the row left out is stale");
    // The decoder as linked names both, and both rows show the reply.
    let mut s = boot(PLAIN, LINKED);
    land(&mut s, &body(&base(n)));
    let landing = land(&mut s, &body(&rows));
    if cfg!(debug_assertions) {
        assert_eq!(landing.positions, Some(vec![3, (n - 2) as u32]));
    }
    assert_eq!(texts(&s), titles(&rows));
}

/// Seed: a matching that is told no position reads every kept occurrence, which the
/// count refuses: one changed row, `n` visits.
#[test]
fn a_matching_told_no_position_reads_every_kept_occurrence() {
    if !cfg!(debug_assertions) {
        return;
    }
    for n in [10, 100, 1_000] {
        let mut rows = base(n);
        rows[n - 1].1.push('x');
        let mut seeded = boot(PLAIN, BLIND);
        land(&mut seeded, &body(&base(n)));
        let landing = land(&mut seeded, &body(&rows));
        assert_eq!(landing.positions, None);
        assert_eq!(landing.visits, n as u64, "{n}: the seed reads every row");
        assert_eq!(texts(&seeded), titles(&rows));
    }
}

/// Bring the window to `at` and let its measurements settle.
fn scrolled(s: &mut Session, id: SlotId, mut at: f64) {
    for _ in 0..10 {
        let f = s.report_window(id, at).unwrap();
        shown(s);
        if f.measured && f.offset == at {
            return;
        }
        at = f.offset;
    }
    panic!("fixed rows did not settle");
}

/// The same reply into a windowed list: the changed row is the only one read, mounted or
/// not, and the window brought to it shows the reply's title.
#[test]
fn a_windowed_list_reads_the_changed_row_alone() {
    for n in [10usize, 100, 1_000] {
        for at in [0, n / 2, n - 1] {
            let mut s = boot(WINDOW, LINKED);
            land(&mut s, &body(&base(n)));
            let id = s.target("list").unwrap();
            scrolled(&mut s, id, 0.);
            let mut rows = base(n);
            rows[at].1.push('x');
            let landing = land(&mut s, &body(&rows));
            if cfg!(debug_assertions) {
                assert_eq!(landing.positions, Some(vec![at as u32]), "{n} at {at}");
                assert_eq!(landing.visits, 1, "{n} at {at}");
            }
            let top = (24 * at.min(n - 4)) as f64;
            scrolled(&mut s, id, top);
            for row in at.min(n - 4)..at.min(n - 4) + 4 {
                let node = s
                    .target(&format!("row-{}", row + 1))
                    .expect("a mounted row");
                let text = s.reader().get(node).unwrap().text.try_string().unwrap();
                assert_eq!(text, rows[row].1, "{n} at {at}: row {row}");
            }
        }
    }
}

/// A key computed from the item and its place alone is run at the changed place and no
/// other. One that chooses, or that reads the resource again, may read more at another item:
/// its region can use no place, so its resource is asked for none, and it is matched whole
/// in one pass, which reads each kept row once. Each shows what the session told no position
/// shows.
#[test]
fn a_key_that_reads_or_may_read_more_is_matched_whole() {
    let n = 100;
    for (key, visits) in [
        ("item.id", 1),
        ("max(item.id, 2)", 1),
        ("`k${item.id}`", 1),
        ("`${item.id}:${item.id * 2}`", 1),
        ("i", 1),
        ("(item.id > 50 ? item.id : 0 - item.id)", n),
        ("(list.length > 0 ? item.id : 0)", n),
        ("(item.id + list.length)", n),
    ] {
        let view = format!("for item, i in list key={key}\n        text item.title");
        let mut rows = base(n);
        rows[n / 2].1 = format!("Note {}", n + n / 2);
        let mut s = boot(&view, LINKED);
        let mut control = boot(&view, BLIND);
        for s in [&mut s, &mut control] {
            land(s, &body(&base(n)));
        }
        let landing = land(&mut s, &body(&rows));
        land(&mut control, &body(&rows));
        assert_eq!(texts(&s), titles(&rows), "{key}");
        assert_eq!(texts(&s), texts(&control), "{key}");
        if cfg!(debug_assertions) {
            let positions = (visits == 1).then(|| vec![(n / 2) as u32]);
            assert_eq!(landing.positions, positions, "{key}");
            assert_eq!(landing.visits, visits as u64, "{key}");
        }
    }
}

/// A key of two fields is its item's own: a reply that changes a field outside it is matched
/// at its place, and one that changes a field in it is a change of order, which is matched
/// whole after the place is read.
#[test]
fn a_key_of_two_fields_is_matched_at_its_places() {
    let n = 100;
    let source = ROWS.replace("  title: string,\n", "  title: string,\n  org: string,\n");
    let view = "for item in list key=`${item.org}:${item.id}`\n        text item.title";
    let plan = compiled(&source.replace("FOR", view));
    assert_eq!(crate::delivered_regions(&plan), [(0, 0)]);
    let body = |org: &str, title: &str| {
        let row = |id: usize, org: &str, title: &str| {
            format!(r#"{{"id":{id},"title":"{title}","org":"{org}"}}"#)
        };
        let rows: Vec<String> = (0..n)
            .map(|id| match id == n / 2 {
                true => row(id, org, title),
                false => row(id, "a", "Note"),
            })
            .collect();
        format!("[{}]", rows.join(",")).into_bytes()
    };
    for (org, title) in [("a", "Notes"), ("b", "Note"), ("b", "Notes")] {
        let turn = |link: FetchLink| {
            let mut s = boot_plan(&plan, link, DELIVERING);
            land(&mut s, &body("a", "Note"));
            let landing = land(&mut s, &body(org, title));
            (landing, texts(&s))
        };
        let (landing, shown) = turn(LINKED);
        let (whole, control) = turn(BLIND);
        assert_eq!(shown, control, "{org} {title}");
        assert_eq!(shown[n / 2], title);
        if !cfg!(debug_assertions) {
            continue;
        }
        assert_eq!(landing.positions, Some(vec![n as u32 / 2]), "{org} {title}");
        let visits = if org == "a" { 1 } else { 1 + whole.visits };
        assert_eq!(landing.visits, visits, "{org} {title}");
    }
}

/// A list that is not the one decoded is checked against its type: after a reply is decoded,
/// another list of the wrong elements in its place is refused at the door and leaves every
/// row, and the decoded one is then delivered.
#[test]
fn a_list_that_was_not_decoded_is_checked_at_the_door() {
    let n = 10;
    let mut s = boot(PLAIN, LINKED);
    land(&mut s, &body(&base(n)));
    let mut rows = base(n);
    rows[3].1.push('x');
    s.action(ActionsId(0), &[]).unwrap();
    let cap = s.take_http().pop().expect("a refreshed request").capability;
    let value = s.decode_http(cap, &body(&rows)).expect("a decoded reply");
    let wrong = Value::list(vec![Value::Unit; n]);
    assert!(s.settle_answer(cap, Some(wrong)).is_err());
    assert_eq!(texts(&s), titles(&base(n)));
    s.settle_answer(cap, Some(value))
        .expect("the decoded reply");
    shown(&mut s);
    assert_eq!(texts(&s), titles(&rows));
}

/// An equal reply is the held list, which its decoder answers and the door knows by its
/// allocation: no element is read. Seed: the same list in another allocation, which the
/// door does not know. It reads each of the `n` elements, and the count holds that walk.
#[test]
fn an_equal_reply_is_known_at_the_door() {
    for n in [10, 100, 1_000] {
        let mut s = boot(PLAIN, LINKED);
        land(&mut s, &body(&base(n)));
        let equal = land(&mut s, &body(&base(n)));
        assert!(equal.taken);
        assert_eq!(equal.visits, 0, "{n}");
        s.action(ActionsId(0), &[]).unwrap();
        let cap = s.take_http().pop().expect("a refreshed request").capability;
        let Some(Value::List(held)) = s.decode_http(cap, &body(&base(n))) else {
            panic!("the held list");
        };
        let before = s.core().table_work().read().rows_visited;
        let other = Value::list(held.to_vec());
        s.settle_answer(cap, Some(other)).expect("an equal list");
        let visits = s.core().table_work().read().rows_visited - before;
        if cfg!(debug_assertions) {
            assert_eq!(visits, n as u64, "{n}: the seed's walk is counted");
        }
        shown(&mut s);
        assert_eq!(texts(&s), titles(&base(n)));
    }
}

/// The door counts each element it reads where it reads it: none for a request that is no
/// longer live, one for a list whose first element is refused and as many as it reaches for
/// a later one, each for a list that conforms. Seed: a second conformance walk of the same
/// list, which the same count doubles.
#[test]
fn the_door_counts_the_elements_it_reads() {
    let n = 100;
    let read = |s: &Session| s.core().table_work().read().rows_visited;
    let mut s = boot(PLAIN, LINKED);
    land(&mut s, &body(&base(n)));
    let expired = {
        s.action(ActionsId(0), &[]).unwrap();
        let cap = s.take_http().pop().expect("a refreshed request").capability;
        let value = s.decode_http(cap, &body(&base(n))).expect("a decoded list");
        s.action(ActionsId(0), &[]).unwrap();
        assert!(matches!(s.work_state(cap), TicketState::Cancelled));
        (cap, value)
    };
    let cap = s.take_http().pop().expect("a refreshed request").capability;
    let Some(Value::List(held)) = s.decode_http(cap, &body(&base(n))) else {
        panic!("the held list");
    };
    let before = read(&s);
    assert!(s.settle_answer(expired.0, Some(expired.1)).is_err());
    assert_eq!(read(&s) - before, 0, "a request that is not live");
    for at in [0, 1, n - 1] {
        let mut wrong = held.to_vec();
        wrong[at] = Value::Unit;
        let before = read(&s);
        assert!(s.settle_answer(cap, Some(Value::list(wrong))).is_err());
        if cfg!(debug_assertions) {
            assert_eq!(read(&s) - before, at as u64 + 1, "refused at {at}");
        }
    }
    let ty = s.plan.resources[0].ty;
    let reply: Option<(_, exact_core_data::Answer)> = Some((cap, Ok(Value::list(held.to_vec()))));
    for walks in [1u64, 2] {
        let before = read(&s);
        for _ in 0..walks {
            let Some((_, value)) = delivered::door(&reply, &s.core) else {
                panic!("a reply");
            };
            assert!(value.as_ref().is_ok_and(|v| v.conforms(&s.plan, ty)));
        }
        if cfg!(debug_assertions) {
            assert_eq!(read(&s) - before, walks * n as u64, "{walks} walks");
        }
    }
    assert_eq!(texts(&s), titles(&base(n)));
}

/// The list the resource holds replaced between a reply's decode and its delivery: the
/// places the decoder named are places of another list, so the door reads the reply whole
/// and matching reads every kept occurrence, and each row shows the reply.
#[test]
fn a_held_list_replaced_before_delivery_is_matched_whole() {
    let n = 100;
    let mut rows = base(n);
    rows[3].1.push('x');
    for replaced in [false, true] {
        let mut s = boot(PLAIN, LINKED);
        land(&mut s, &body(&base(n)));
        s.action(ActionsId(0), &[]).unwrap();
        let cap = s.take_http().pop().expect("a refreshed request").capability;
        let value = s.decode_http(cap, &body(&rows)).expect("a decoded reply");
        if replaced {
            let Some(Value::List(held)) = s.resource_value(0) else {
                panic!("the held list");
            };
            let other = Value::list(held.to_vec());
            let cell = exact_core_data::cell(&s.plan, 0, exact_core_eval::ResourcePart::Value);
            s.state.as_mut().unwrap().graph.slots[cell].value = other;
        }
        let before = s.core().table_work().read().rows_visited;
        s.settle_answer(cap, Some(value)).expect("the reply");
        let visits = s.core().table_work().read().rows_visited - before;
        shown(&mut s);
        assert_eq!(texts(&s), titles(&rows), "{replaced}");
        if cfg!(debug_assertions) {
            let whole = 2 * n as u64;
            assert_eq!(visits, if replaced { whole } else { 1 }, "{replaced}");
        }
    }
}

/// A decoded reply is kept while its request lives and no longer: a refresh that retires
/// the request, and a reply that spends it, let go of its lists.
#[test]
fn a_cancelled_request_keeps_no_list() {
    let n = 100;
    let mut rows = base(n);
    rows[3].1.push('x');
    let mut s = boot(PLAIN, LINKED);
    land(&mut s, &body(&base(n)));
    assert_eq!(s.landings(), 0, "a spent request");
    s.action(ActionsId(0), &[]).unwrap();
    let cancelled = s.take_http().pop().expect("a refreshed request").capability;
    s.decode_http(cancelled, &body(&rows))
        .expect("a decoded reply");
    assert_eq!(s.landings(), 1, "a live request keeps what it decoded");
    s.action(ActionsId(0), &[]).unwrap();
    assert!(matches!(s.work_state(cancelled), TicketState::Cancelled));
    assert_eq!(s.landings(), 0, "a cancelled request");
    // And its late answer is decoded for nothing.
    assert!(s.decode_http(cancelled, &body(&rows)).is_none());
    assert_eq!(s.landings(), 0);
    let landing = land(&mut s, &body(&rows));
    assert_eq!(texts(&s), titles(&rows));
    assert_eq!(s.landings(), 0);
    if cfg!(debug_assertions) {
        assert_eq!(landing.visits, 1);
    }
}

/// [`ROWS`] in a routed plan, and a key that asks the router for its item's title, which is
/// no tab: every key that runs is refused with a message of its own.
const ROUTES: &str = "routes nav\n  tab t0 \"/\"\n  tab t1 \"/t1\"\n  notfound\n";
const ROUTED: &str =
    "for item in list key=`${item.id}:${depth(select(nav, item.title))}`\n        text item.title";

/// Seed: a matching that runs the key at the last place before it knows what the key reads,
/// and then matches whole.
fn eager(
    program: &dyn std::any::Any,
    p: &Plan,
    region: u32,
    scope: &mut dyn Scope,
    kept: &dyn Kept,
) -> Result<Occurrences, Trap> {
    let key = exact_core_eval::lower(p.code(p.regions[region as usize].key)).unwrap();
    let Value::List(items) = scope.resource(0, exact_core_eval::ResourcePart::Value, 0)? else {
        panic!("the list");
    };
    if let Some(last) = items.last() {
        let frame = Enclosing {
            region,
            value: Some(last.clone()),
            index: Some(items.len() - 1),
            context: Default::default(),
        };
        within(&[frame], scope, |scope| {
            exact_core_eval::run(&key, p, scope).map(|_| ())
        })?;
    }
    crate::forest(program)?.occurrences(region, p, scope, kept)
}

/// A key that reads beyond its item runs in no turn that does not match its region whole,
/// so what it journals stands in the order whole matching journals it: the head's refusal
/// first. Seed: a matching that runs the last key to learn what it reads puts the last
/// row's refusal at the front.
#[test]
fn a_key_that_journals_is_journaled_in_order() {
    let n = 10;
    let plan = compiled(&format!("{ROUTES}{}", ROWS.replace("FOR", ROUTED)));
    assert!(!crate::delivers(&plan), "its region can use no place");
    let regions = DELIVERING;
    let seeded = crate::delivering(regions, eager);
    let mut rows = base(n);
    rows[n - 1].1.push('x');
    let journal = |link: FetchLink, regions: crate::RegionLinks| {
        let mut s = boot_plan(&plan, link, regions);
        land(&mut s, &body(&base(n)));
        let before = s.journal().len();
        let landing = land(&mut s, &body(&rows));
        assert_eq!(texts(&s), titles(&rows));
        (s.journal()[before..].to_vec(), landing.visits)
    };
    let (whole, _) = journal(BLIND, regions);
    assert_eq!(whole.len(), n, "{whole:?}");
    assert!(whole[0].contains("Note 1"), "{whole:?}");
    assert!(whole[n - 1].contains("Note 10x"), "{whole:?}");
    let (kept, visits) = journal(LINKED, regions);
    assert_eq!(kept, whole);
    if cfg!(debug_assertions) {
        assert_eq!(visits, n as u64, "matched whole, and no key run before it");
    }
    let (seeded, _) = journal(LINKED, seeded);
    assert_ne!(seeded, whole, "the seed is refused");
    assert_eq!(seeded[0], whole[n - 1], "the last row's refusal is first");
}

/// A decoder that refuses a body whose places it is asked to name.
fn unasked(
    p: &Plan,
    row: &FetchesRow,
    ty: TypesId,
    body: &[u8],
    held: Option<&Value>,
) -> Option<Value> {
    let value = exact_core_fetch::listed(p, row, ty, body, held, asks);
    let resource = held.and_then(|held| match held {
        Value::Record(ask) => ask.get(1)?.as_number(),
        _ => None,
    });
    value.filter(|_| !resource.is_some_and(|resource| asks(p, resource as u32)))
}
const UNASKED: FetchLink = FetchLink {
    reply: unasked,
    ..exact_core_fetch::FETCHES
};

/// The places are asked for by the resource whose list feeds a region, read whole, and by
/// no other: not by a list no region reads whole, nor by a family's members. A decoder
/// that refuses an ask sees the first.
#[test]
fn the_places_are_asked_for_by_the_resource_that_uses_them() {
    let n = 10;
    let family = "  resource parts = part(id) for id in ids as shape Row[]\n  action again:\n    refresh list\n    refresh parts\n";
    let source = ROWS
        .replace(
            "component App:\n",
            "source part(id: number) as shape Row[]:\n  url \"https://rows.example/{id}\"\ncomponent App:\n  state ids = [1]\n",
        )
        .replace("  action again:\n    refresh list\n", family)
        .replace("FOR", "for item in list key=item.id\n        text item.title");
    for (view, feeds) in [
        (ROWS.replace("FOR", PLAIN), true),
        (ROWS.replace("FOR", "text `${list.length}`"), false),
        (
            ROWS.replace(
                "FOR",
                "for item in list.filter(i => i.id > 0) key=item.id\n        text item.title",
            ),
            false,
        ),
    ] {
        let plan = compiled(&view);
        assert_eq!(crate::delivers(&plan), feeds);
        let mut s = boot_plan(&plan, UNASKED, DELIVERING);
        let first = land(&mut s, &body(&base(n)));
        assert_eq!(first.taken, !feeds, "{view}");
    }
    // A family beside a list that feeds a region: the list's reply is the one asked.
    let plan = compiled(&source);
    assert!(crate::delivers(&plan));
    let mut s = boot_plan(&plan, UNASKED, DELIVERING);
    let mut taken = std::collections::BTreeMap::new();
    for turn in 0..2 {
        if turn > 0 {
            s.action(ActionsId(0), &[]).unwrap();
        }
        for issued in s.take_http() {
            let value = s.decode_http(issued.capability, &body(&base(n)));
            let member = issued.work.request.url.ends_with("/1");
            taken.insert((turn, member), value.is_some());
            let _ = s.settle_answer(issued.capability, value);
        }
    }
    let each = [(0, false), (0, true), (1, false), (1, true)];
    for (turn, member) in each {
        assert_eq!(taken.get(&(turn, member)), Some(&member), "{turn}");
    }
}

/// The links that name every keyed region whose subject is a resource read whole.
const EVERY: crate::RegionLinks = crate::delivering(
    crate::keyed_regions_with::<{ crate::UNREAD_ROWS }>(),
    |program, p, region, scope, kept| crate::delivered_rows(program, p, region, scope, kept, whole),
);
fn whole(p: &Plan, region: u32) -> Option<u32> {
    let row = &p.regions[region as usize];
    let keyed = row.kind == exact_plan::RegionKind::Each;
    (exact_core_regions::template::delivered::resource(p.code(row.subject))).filter(|_| keyed)
}
fn every(
    p: &Plan,
    row: &FetchesRow,
    ty: TypesId,
    body: &[u8],
    held: Option<&Value>,
) -> Option<Value> {
    exact_core_fetch::listed(p, row, ty, body, held, |_, _| true)
}

/// A plan's regions that match at the places are its kept regions that can, and the links of
/// its product name those and no other: where a region is named its turn reads the named
/// places, and where it is not, no turn could. Seed: the links that name every region with a
/// resource for a subject, under which an unkept region reads what it reads with none named,
/// and its resource is asked for places that nothing reads.
#[test]
fn the_regions_named_are_those_whose_rows_are_kept() {
    let inner = "for item in list key=item.id\n";
    let text = "text item.title";
    let at = |depth: usize, line: &str| format!("{}{line}", "  ".repeat(depth + 3));
    let views: [(&str, String, Vec<(u32, u32)>, u64); 7] = [
        ("the one outer region", PLAIN.into(), vec![(0, 0)], 1),
        (
            "two outer regions",
            format!(
                "{PLAIN}\n{}\n{}",
                at(0, "for n in [1, 2] key=n"),
                at(1, "text `${n}`")
            ),
            vec![],
            0,
        ),
        (
            "a region in a conditional",
            format!(
                "if list.length > 0\n{}\n{}",
                at(1, inner.trim_end()),
                at(2, text)
            ),
            vec![],
            0,
        ),
        (
            "a node's only content in a kept region",
            format!(
                "for n in [1, 2] key=n\n{}\n{}\n{}",
                at(1, "column"),
                at(2, inner.trim_end()),
                at(3, text)
            ),
            vec![(1, 0)],
            2,
        ),
        (
            "beside other content in a kept region",
            format!(
                "for n in [1, 2] key=n\n{}\n{}\n{}\n{}",
                at(1, "column"),
                at(2, "text `${n}`"),
                at(2, inner.trim_end()),
                at(3, text)
            ),
            vec![],
            0,
        ),
        (
            "at the root of a kept region's row",
            format!(
                "for n in [1, 2] key=n\n{}\n{}",
                at(1, inner.trim_end()),
                at(2, text)
            ),
            vec![],
            0,
        ),
        (
            "inside a region kept inside a kept one",
            format!(
                "for n in [1, 2] key=n\n{}\n{}\n{}\n{}\n{}",
                at(1, "column"),
                at(2, "for m in [3] key=m"),
                at(3, "column"),
                at(4, inner.trim_end()),
                at(5, text)
            ),
            vec![(2, 0)],
            2,
        ),
    ];
    let n = 100;
    for (name, view, named, visits) in views {
        let plan = compiled(&ROWS.replace("FOR", &view));
        assert_eq!(crate::delivered_regions(&plan), named, "{name}");
        let each = (0..plan.regions.len() as u32).filter_map(|region| whole(&plan, region));
        assert_eq!(each.count(), 1, "{name}: the seed names its region");
        let mut rows = base(n);
        rows[3].1.push('x');
        let turn = |link: FetchLink, regions: crate::RegionLinks| {
            let mut s = boot_plan(&plan, link, regions);
            land(&mut s, &body(&base(n)));
            let landing = land(&mut s, &body(&rows));
            let nodes = (0..).map_while(|at| s.reader().node_at(at));
            let texts: Vec<String> = nodes.map(|n| n.text.try_string().unwrap()).collect();
            (landing.positions, landing.visits, texts)
        };
        let linked = turn(LINKED, DELIVERING);
        let blind = turn(BLIND, DELIVERING);
        let seeded = turn(EVERY_PLACE, EVERY);
        assert_eq!(linked.2, blind.2, "{name}");
        assert_eq!(seeded.2, blind.2, "{name}");
        assert_eq!(linked.0.is_some(), !named.is_empty(), "{name}: asked");
        assert!(seeded.0.is_some(), "{name}: the seed asks");
        if !cfg!(debug_assertions) {
            continue;
        }
        if named.is_empty() {
            assert_eq!(
                (linked.1, seeded.1),
                (blind.1, blind.1),
                "{name}: no turn could"
            );
        } else {
            assert_eq!((linked.1, seeded.1), (visits, visits), "{name}");
            assert_eq!(blind.1, visits * n as u64, "{name}");
        }
    }
}
const EVERY_PLACE: FetchLink = FetchLink {
    reply: every,
    ..exact_core_fetch::FETCHES
};

/// A list inside an element is conformed and not listed: a reply that changes one row's own
/// list names that row and no place of the list in it.
#[test]
fn the_places_are_of_the_outer_list_alone() {
    let source = ROWS
        .replace(
            "  title: string,\n",
            "  title: string,\n  tags: number[],\n",
        )
        .replace(
            "FOR",
            "for item in list key=item.id\n        text `${item.tags.length}`",
        );
    let mut s = boot_plan(&compiled(&source), LINKED, DELIVERING);
    let rows = |tags: &str| {
        let row = |id: usize, tags: &str| format!(r#"{{"id":{id},"title":"t","tags":{tags}}}"#);
        format!("[{},{}]", row(1, "[1,2,3]"), row(2, tags)).into_bytes()
    };
    land(&mut s, &rows("[1,2,3]"));
    let landing = land(&mut s, &rows("[7,8,9,10]"));
    assert_eq!(landing.positions, Some(vec![1]));
    assert_eq!(texts(&s), ["3", "4"]);
    if cfg!(debug_assertions) {
        assert_eq!(landing.visits, 1);
    }
}

/// A session whose links name no list asks its decoder for no place, so that a decoder that
/// answers none decodes its replies. Seed: the same links with the decoder that lists answer
/// to, whose reply to an ask is no reply.
#[test]
fn a_session_whose_links_name_no_list_asks_for_no_place() {
    let plan = compiled(&ROWS.replace("FOR", PLAIN));
    let links = crate::Links {
        fetches: Some(exact_core_fetch::FETCHES),
        regions: Some(DELIVERING),
        property_mask: crate::DYNAMIC.property_mask & !crate::DELIVERED,
        ..crate::DYNAMIC
    };
    let mut s = boot_selected(
        &plan,
        7,
        Constraints::new(120 * 64, 96 * 64),
        "/",
        0.,
        links,
    )
    .expect("the plan boots");
    shown(&mut s);
    land(&mut s, &body(&base(10)));
    let mut rows = base(10);
    rows[4].1.push('x');
    let landing = land(&mut s, &body(&rows));
    assert!(landing.taken && landing.positions.is_none());
    assert_eq!(texts(&s), titles(&rows));
    // Seed: named, the same decoder is asked, and its answer is no landing.
    let mut s = boot_plan(&plan, exact_core_fetch::FETCHES, DELIVERING);
    land(&mut s, &body(&base(10)));
    assert!(!land(&mut s, &body(&rows)).taken);
}

fn list_regression(source: &str) -> (Plan, Session) {
    let plan = contract::compile(source).unwrap();
    let session = crate::boot(&plan, 1, Constraints::new(120 * 64, 250 * 64)).unwrap();
    (plan, session)
}

#[test]
fn sibling_edits_prepare_a_window_once_before_same_width_scroll() {
    let (_, mut s) = list_regression(
        r#"component App
  state count = 1
  action grow
    count = 2
  view
    column position="relative"
      for group in [1] key=group
        column position="relative"
          column position="relative"
            for first in [1] key=first
              list virtualized=true estimated-item-height=24 height=24 width=120 testId=`window-${count}`
                for i in range(count) key=i
                  view height=24 testId=`item-${i}`
          column position="relative"
            for second in range(count) key=second
              view height=24 testId=`sibling-${second}`
"#,
    );
    let id = s.target("window-1").unwrap();
    scrolled(&mut s, id, 0.);
    s.action(exact_plan::ActionsId(0), &[]).unwrap();
    assert_eq!(s.target("window-2"), Some(id));
    assert!(s.target("sibling-1").is_some());
    scrolled(&mut s, id, 24.);
    assert_eq!(s.window_position(id), Some((24., 24.)));
    assert!(s.target("item-1").is_some());
}

#[test]
fn closing_the_first_siblings_conditional_window_keeps_the_second_sibling() {
    let (_, mut s) = list_regression(
        r#"component App
  state shown = true
  action close
    shown = false
  view
    column position="relative"
      for group in [1] key=group
        column position="relative"
          column position="relative"
            for first in [1] key=first
              column position="relative"
                if shown
                  list virtualized=true estimated-item-height=24 height=96 width=120 testId="window"
                    for i in range(shown ? 32 : 0) key=i
                      view height=24
          column position="relative"
            for second in [1] key=second
              view height=24 testId=(shown ? "before" : "after")
"#,
    );
    let window = s.target("window").unwrap();
    let sibling = s.target("before").unwrap();
    s.action(exact_plan::ActionsId(0), &[]).unwrap();
    assert!(s.target("window").is_none());
    assert!(s.window_position(window).is_none());
    assert_eq!(s.target("after"), Some(sibling));
}

#[test]
fn the_earlier_group_window_refuses_before_the_later_group_region() {
    use exact_core_eval::ReadSite;
    let (plan, mut s) = list_regression(
        r#"component App
  state divisor = 1
  action zero
    divisor = 0
  view
    column position="relative"
      for group in [1, 2] key=group
        column position="relative"
          list virtualized=true estimated-item-height=24 height=96 width=120 testId=`window-${group}`
            for i in range(32) key=(i / (group == 1 ? divisor : 1))
              view height=24
          column
            for i in [3, 5] key=(i / (group == 2 ? divisor : 1))
              view height=24
"#,
    );
    let first = plan
        .regions
        .iter()
        .position(|r| r.parent.is_some_and(|id| crate::lists::enabled(&plan, id)))
        .unwrap() as u32;
    shown(&mut s);
    let epoch = s.reader().epoch();
    let refused = s.action(exact_plan::ActionsId(0), &[]).unwrap_err();
    assert!(
        matches!(refused, ActionError::Trap(Trap::Reader {
        site: ReadSite::Region(region), ref cause,
    }) if region == first && matches!(**cause, Trap::NonFiniteKey { .. })),
        "{refused:?}"
    );
    assert_eq!(s.reader().epoch(), epoch);
    assert!(s.take_revision().is_none());
}

#[test]
fn the_second_window_crosses_the_shared_limit_before_the_third_checks_keys() {
    use exact_core_eval::ReadSite;
    let (plan, mut s) = list_regression(
        r#"component App
  state name = "short"
  state divisor = 1
  action fail(id: string)
    name = id
    divisor = 0
  view
    column
      list virtualized=true estimated-item-height=24 height=96 width=120 testId="first"
        for i in range(32) key=i
          view height=24 testId=name
      list virtualized=true estimated-item-height=24 height=96 width=120 testId="second"
        for i in range(32) key=i
          view height=24 testId=name
      list virtualized=true estimated-item-height=24 height=96 width=120 testId="third"
        for i in range(32) key=(i / divisor)
          view height=24
"#,
    );
    let second = plan
        .regions
        .iter()
        .enumerate()
        .filter(|(_, r)| r.parent.is_some_and(|id| crate::lists::enabled(&plan, id)))
        .nth(1)
        .unwrap()
        .0 as u32;
    shown(&mut s);
    let epoch = s.reader().epoch();
    let before = ["first", "second", "third"].map(|name| s.target(name).unwrap());
    let refused = s
        .action(
            exact_plan::ActionsId(0),
            &[Value::str(&"x".repeat(3 * 1024 * 1024))],
        )
        .unwrap_err();
    assert!(
        matches!(refused, ActionError::Trap(Trap::Reader {
        site: ReadSite::Region(region), ref cause,
    }) if region == second && matches!(**cause, Trap::ValueTooLarge { .. })),
        "{refused:?}"
    );
    assert_eq!(s.reader().epoch(), epoch);
    assert!(s.take_revision().is_none());
    for id in before {
        assert_eq!(s.window_position(id), Some((0., 672.)));
    }
}

#[test]
fn editing_a_retired_row_reader_keeps_the_replacements_measured_zeroes() {
    let (_, mut s) = list_regression(
        r#"component App
  state rows = [0, 1, 2, 3, 4, 5, 6, 7]
  state tall = true
  action replace
    rows = [8, 9, 10, 11, 12, 13, 14, 15]
  action edit
    tall = false
  view
    column
      list virtualized=true estimated-item-height=24 height=24 width=120 testId="window"
        for i in rows key=i
          column
            if i < 8
              if tall
                view height=24 testId=`item-${i}`
              else
                view height=48 testId=`item-${i}`
            else
              view height=0 testId=`item-${i}`
"#,
    );
    let id = s.target("window").unwrap();
    scrolled(&mut s, id, 0.);
    assert!(s.target("item-0").is_some());
    s.action(exact_plan::ActionsId(0), &[]).unwrap();
    assert!(s.target("item-0").is_none());
    for _ in 0..8 {
        scrolled(&mut s, id, 0.);
    }
    assert_eq!(s.window_position(id), Some((0., 0.)));
    let before = s.reader().epoch();
    s.action(exact_plan::ActionsId(1), &[]).unwrap();
    assert_eq!(s.window_position(id), Some((0., 0.)));
    assert_eq!(s.reader().epoch(), before);
}

#[test]
fn mount_and_realization_stop_charging_rows_at_the_byte_limit() {
    use exact_core_eval::ReadSite;
    let input = Value::str(&"x".repeat(24 * 1024 * 1024));
    for initial in ["true", "false"] {
        let (plan, mut s) = list_regression(&format!(
            r#"component App
  state shown = {initial}
  state name = ""
  action show(id: string)
    shown = true
    name = id
  view
    column
      if shown
        list virtualized=true estimated-item-height=24 height=96 width=120 testId="window"
          for i in range(128) key=i
            column height=24 testId=name
              if i == 3 && name != ""
                for j in [1] key=(j / (i - 3))
                  view height=12
"#,
        ));
        let window = plan
            .regions
            .iter()
            .position(|r| r.parent.is_some_and(|id| crate::lists::enabled(&plan, id)))
            .unwrap() as u32;
        shown(&mut s);
        let epoch = s.reader().epoch();
        let before = s.target("window");
        let refused = s
            .action(exact_plan::ActionsId(0), &[input.clone()])
            .unwrap_err();
        assert!(
            matches!(refused, ActionError::Trap(Trap::Reader {
            site: ReadSite::Region(region), ref cause,
        }) if region == window && matches!(**cause, Trap::ValueTooLarge { .. })),
            "{initial}: {refused:?}"
        );
        assert_eq!(s.target("window"), before);
        assert_eq!(s.reader().epoch(), epoch);
        assert!(s.take_revision().is_none());
    }
}

#[test]
fn an_unselected_window_never_reads_the_parent_bindings() {
    let plan = contract::compile(
        "component App\n  view\n    list virtualized=true height=24\n      for i in [1] key=i\n        view height=24\n",
    )
    .unwrap();
    let parent = exact_plan::NodesId(
        (0..plan.nodes.len() as u32)
            .find(|&n| crate::lists::enabled(&plan, exact_plan::NodesId(n)))
            .unwrap(),
    );
    assert!(mount::windowed_parent::<{ crate::WINDOWS }>(&plan, parent));
    assert!(!mount::windowed_parent::<0>(
        &plan,
        exact_plan::NodesId(u32::MAX)
    ));
}

#[test]
fn an_offscreen_measurement_still_subscribes_to_its_rows_readers() {
    let (_, mut s) = list_regression(
        r#"component App
  state collapsed = true
  action expand
    collapsed = false
  view
    column
      list virtualized=true estimated-item-height=24 height=96 width=120 testId="window"
        for i in range(100) key=i
          column
            if i == 0
              if collapsed
                view height=0 testId="zero"
              else
                view height=24
            else
              view height=24
"#,
    );
    let id = s.target("window").unwrap();
    scrolled(&mut s, id, 0.);
    assert_eq!(s.window_position(id), Some((0., 2280.)));
    scrolled(&mut s, id, 1200.);
    assert!(s.target("zero").is_none());
    assert_eq!(s.window_position(id), Some((1200., 2280.)));
    s.action(exact_plan::ActionsId(0), &[]).unwrap();
    assert_eq!(s.window_position(id).unwrap().1, 2304.);
}

#[test]
fn a_window_under_a_shown_arm_reads_only_a_changed_reply_row() {
    let source = ROWS.replace(
        "  resource list",
        "  state shown = true\n  resource list",
    ).replace(
        "FOR",
        r#"if shown
        list listStyle="none" virtualized=true estimated-item-height=24 height=96 width=120 testId="list"
          for item in list key=item.id
            text item.title height=24 testId=`row-${item.id}`"#,
    );
    let plan = compiled(&source);
    let at = exact_core_regions::template::delivered::resource(plan.code(plan.regions[1].subject))
        .unwrap();
    assert_eq!(crate::delivered_regions(&plan), [(1, at)]);
    for n in [1_000, 10_000] {
        let initial = base(n);
        let mut next = initial.clone();
        next[3].1 = "Updated".into();
        for (link, sparse, seed) in [
            (LINKED, true, false),
            (LINKED, true, true),
            (BLIND, false, false),
        ] {
            let mut s = boot_plan(&plan, link, DELIVERING);
            assert!(land(&mut s, &body(&initial)).taken);
            #[cfg(debug_assertions)]
            if seed {
                s.compare_unchanged_window_items(s.target("list").unwrap());
            }
            let row = s.target("row-4").unwrap();
            let before = s.reader().get(row).unwrap().text;
            assert_eq!(before, "Note 4");
            let comparisons = s.core().table_work().read().window_item_comparisons;
            let now = std::time::Instant::now();

            let reply = land(&mut s, &body(&next));
            assert!(reply.taken);
            assert_eq!(s.target("row-4"), Some(row));
            assert_eq!(s.reader().get(row).unwrap().text, "Updated");
            let comparisons = s.core().table_work().read().window_item_comparisons - comparisons;
            eprintln!(
                "{n} rows, sparse={sparse}, seed={seed}: {} post-decode visits and {comparisons} item comparisons in {:?}",
                reply.visits,
                now.elapsed()
            );
            if cfg!(debug_assertions) {
                if sparse {
                    assert_eq!(reply.positions, Some(vec![3]));
                    assert_eq!(reply.visits, 1);
                    assert_eq!(comparisons == 1, !seed, "{comparisons} comparisons");
                } else {
                    assert!(reply.visits >= n as u64);
                }
            }
        }
    }
}

#[test]
fn landed_list_delivery_marks_resource_current_across_refresh_and_failure() {
    let source = "\
type Row = {
  id: number,
  title: string,
}
source rows() as shape Row[]:
  url \"https://rows.example/list\"
component App:
  resource list = rows() as shape Row[] else empty()
  action again:
    refresh list
  view:
    column testId=\"root\":
      text (current(list) ? \"CURRENT\" : \"STALE\") testId=\"status\"
      column testId=\"rows\":
        for item in list key=item.id
          text item.title
";
    let plan = compiled(source);
    assert!(crate::delivers(&plan));
    let mut s = boot_plan(&plan, LINKED, DELIVERING);
    let status = |s: &Session| {
        let node = s.target("status").expect("status node");
        s.reader().get(node).unwrap().text.try_string().unwrap()
    };
    assert_eq!(status(&s), "STALE");

    // First landed HTTP 200 list delivery must update Data::is_current (held.answered).
    assert!(land(&mut s, &body(&base(3))).taken);
    assert_eq!(status(&s), "CURRENT");
    assert!(
        s.is_resource_current(0),
        "landed list delivery must mark resource current"
    );

    // Triggering refresh keeps current(list) == true because held.answered == held.asked.
    s.action(ActionsId(0), &[]).unwrap();
    shown(&mut s);
    assert_eq!(
        status(&s),
        "CURRENT",
        "refresh after landed 200 must remain CURRENT"
    );
    assert!(s.is_resource_current(0));

    // A subsequent HTTP failure leaves the previously landed list CURRENT for the same args.
    let cap = s.take_http().pop().expect("refreshed request").capability;
    s.deliver_answer_unlanded(
        cap,
        Err(exact_core_data::Failure::new("http", "500", "")),
        None,
    )
    .unwrap();
    shown(&mut s);
    assert_eq!(
        status(&s),
        "CURRENT",
        "failure after landed 200 must keep CURRENT"
    );
    assert!(s.is_resource_current(0));
}
