use super::*;
use std::cell::Cell;

thread_local! {
    /// The comparisons made by the decode that runs on this thread.
    static COMPARED: Cell<u64> = const { Cell::new(0) };
}

/// A comparison of a value with the held one, counted where it is made.
pub(crate) fn compared() {
    COMPARED.with(|c| c.set(c.get() + 1));
}

/// The comparisons `f` makes, and its answer.
fn counted<T>(f: impl FnOnce() -> T) -> (u64, T) {
    COMPARED.with(|c| c.set(0));
    let answer = f();
    (COMPARED.with(Cell::get), answer)
}

fn plan() -> Plan {
    let source =
        "type Row = {\n  id: number,\n  title: string,\n}\nsource rows() -> Row[]:\n  url \
                  \"https://rows.example/rows\"\ncomponent App:\n  resource list = rows() as shape \
                  Row[] else empty()\n  view:\n    text `${list.length}`\n";
    Plan::decode(&contract::compile(source).unwrap().encode()).unwrap()
}

fn body(n: usize, changed: impl Fn(usize) -> bool) -> Vec<u8> {
    let rows: Vec<String> = (0..n)
        .map(|id| {
            let x = if changed(id) { "x" } else { "" };
            format!(r#"{{"id":{id},"title":"Note {id}{x}"}}"#)
        })
        .collect();
    format!("[{}]", rows.join(",")).into_bytes()
}

/// [`listed`] with a second traversal of the two lists, which finds the places again.
fn again(
    plan: &Plan,
    row: &FetchesRow,
    ty: TypesId,
    body: &[u8],
    held: Option<&Value>,
) -> Option<Value> {
    let answer = listed(plan, row, ty, body, held, |_, _| true)?;
    let Value::Record(landing) = &answer else {
        panic!("a landing");
    };
    let [Value::List(items), _, Value::List(kept), resource] = &landing[..] else {
        panic!("two lists");
    };
    let shared = |(i, item)| (kept.get(i)).is_some_and(|kept| select::identical(item, kept));
    let places = (items.iter().enumerate())
        .filter(|&place| !shared(place))
        .map(|(i, _)| Value::Number(i as f64))
        .collect();
    Some(Value::record(vec![
        landing[0].clone(),
        Value::list(places),
        landing[2].clone(),
        resource.clone(),
    ]))
}

/// The places are named by the traversal that conformance makes: a reply whose places are
/// asked for compares what the same reply compares unasked. Seed: a decoder that traverses the
/// two lists again to find the same places, which the same count refuses at every size.
#[test]
fn an_asked_reply_traverses_the_lists_no_more_than_an_unasked_one() {
    let plan = plan();
    let (row, ty) = (&plan.fetches[0], plan.resources[0].ty);
    for n in [10, 100, 1_000] {
        let held = reply(&plan, row, ty, &body(n, |_| false), None).expect("the held list");
        let ask = Value::record(vec![held.clone(), Value::Number(3.)]);
        let shapes: [(&str, Vec<u32>); 4] = [
            ("first", vec![0]),
            ("middle", vec![n as u32 / 2]),
            ("last", vec![n as u32 - 1]),
            ("every row", (0..n as u32).collect()),
        ];
        for (name, at) in shapes {
            let changed = body(n, |i| at.contains(&(i as u32)));
            let linked = |p: &Plan, row: &_, ty, body: &_, held: Option<&_>| {
                listed(p, row, ty, body, held, |_, r| r == 3)
            };
            let (plain, unasked) = counted(|| reply(&plan, row, ty, &changed, Some(&held)));
            let (compared, answer) = counted(|| linked(&plan, row, ty, &changed, Some(&ask)));
            let (seeded, twice) = counted(|| again(&plan, row, ty, &changed, Some(&ask)));
            assert_eq!(
                answer, twice,
                "{name} at {n}: the seed names the same places"
            );
            let Some(Value::Record(landing)) = answer else {
                panic!("{name} at {n}: a landing");
            };
            assert_eq!(Some(&landing[0]), unasked.as_ref(), "{name} at {n}");
            let places: Vec<u32> = match &landing[1] {
                Value::List(places) => places
                    .iter()
                    .map(|p| p.as_number().unwrap() as u32)
                    .collect(),
                other => panic!("{other:?}"),
            };
            assert_eq!(places, at, "{name} at {n}");
            assert_eq!(compared, plain, "{name} at {n}");
            let seed = "the seed's traversal is counted";
            assert_eq!(seeded, plain + n as u64, "{name} at {n}: {seed}");
        }
    }
}

/// A resource the links do not name is answered by a landing without places, and so is an
/// equal reply, which is the held list. Each landing holds what it was decoded against, and a
/// target that holds no list is answered by the reply.
#[test]
fn a_reply_no_region_asked_for_names_no_place() {
    let plan = plan();
    let (row, ty) = (&plan.fetches[0], plan.resources[0].ty);
    let held = reply(&plan, row, ty, &body(10, |_| false), None).expect("the held list");
    let ask = Value::record(vec![held.clone(), Value::Number(3.)]);
    let (same, changed) = (body(10, |_| false), body(10, |i| i == 4));
    for (body, equal, named) in [(&changed, false, 2), (&same, true, 3)] {
        let asks: fn(&Plan, u32) -> bool = if named == 2 {
            |_, r| r == 2
        } else {
            |_, r| r == 3
        };
        let Some(Value::Record(landing)) = listed(&plan, row, ty, body, Some(&ask), asks) else {
            panic!("a landing");
        };
        let [reply, Value::Unit, against, Value::Number(3.)] = &landing[..] else {
            panic!("{landing:?}");
        };
        assert!(select::identical(against, &held));
        assert_eq!(select::identical(reply, &held), equal);
    }
    let alone = listed(&plan, row, ty, &changed, None, |_, _| true);
    assert!(matches!(alone, Some(Value::List(_))), "{alone:?}");
}

/// The places are the outer list's alone: a list of lists whose third list's second element
/// changes names the third place, and not the second.
#[test]
fn the_places_of_a_list_of_lists_are_the_outer_lists() {
    let source =
        "source grid() as shape number[][]\n  url \"https://rows.example/grid\"\ncomponent App\n  \
                  resource list = grid() as shape number[][] else empty()\n  view\n    text \
                  `${list.length}`\n";
    let plan = Plan::decode(&contract::compile(source).unwrap().encode()).unwrap();
    let (row, ty) = (&plan.fetches[0], plan.resources[0].ty);
    let held = reply(&plan, row, ty, b"[[1,2],[3,4],[5,6]]", None).expect("the held list");
    let ask = Value::record(vec![held, Value::Number(0.)]);
    let body = b"[[1,2],[3,4],[5,7]]";
    let Some(Value::Record(landing)) = listed(&plan, row, ty, body, Some(&ask), |_, _| true) else {
        panic!("a landing");
    };
    assert_eq!(landing[1], Value::list(vec![Value::Number(2.)]));

    let grown = b"[[7],[8],[1,2],[3,4],[5,6]]";
    let Some(Value::Record(landing)) = listed(&plan, row, ty, grown, Some(&ask), |_, _| true)
    else {
        panic!("a landing")
    };
    let numbers = |v: &[f64]| Value::list(v.iter().copied().map(Value::Number).collect());
    assert_eq!(landing[1], numbers(&[0., 1.]));
    assert_eq!(landing[4], numbers(&[0., 2., 3.]));
}
