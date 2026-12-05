//! A NaN's bits (LLP 1190 C10). The current engine keeps the bits a NaN was computed
//! with, which are the processor's and the compiler's: its canonical bytes hold them for
//! a match binding, a row's item and a number property. The core holds one NaN, quiet,
//! with a clear sign and no payload, wherever it retains or encodes a number.
use exact_core_link::{admit, boot};
use exact_plan::Plan;

const ONE_NAN: u64 = 0x7ff8_0000_0000_0000;

/// Every NaN in `bytes`, by its bits: a quiet NaN of either sign with no payload, which
/// is all an operator makes of numbers.
fn nans(bytes: &[u8]) -> Vec<u64> {
    bytes
        .windows(8)
        .map(|w| u64::from_le_bytes(w.try_into().unwrap()))
        .filter(|bits| bits & !(1 << 63) == ONE_NAN)
        .collect()
}

fn compile(body: &str) -> Plan {
    let source = format!("shape Pair\n  n: number\n\ncomponent App\n  state z = 0\n  state flip = false\n  action turn\n    flip = not flip\n  view\n    view\n{body}");
    let p = contract::compile(&source).unwrap_or_else(|e| panic!("{e:?}\n{source}"));
    let p = Plan::decode(&p.encode()).unwrap();
    let missing = admit(&p).unwrap().missing;
    assert!(missing.is_empty(), "{missing:?}\n{source}");
    p
}

/// Where a number is retained with no check that it is finite: each place, as a view
/// over the expression `E`.
const RETAINED: [(&str, &str); 6] = [
    ("a match binding", "      match some(E)\n        case some(v)\n          text `held ${v}`\n        case none\n          text \"none\"\n"),
    ("a list in a match binding", "      match some([E])\n        case some(v)\n          text `held ${v.length}`\n        case none\n          text \"none\"\n"),
    ("a record in a match binding", "      match some(Pair(n=E))\n        case some(v)\n          text `held ${v.n}`\n        case none\n          text \"none\"\n"),
    ("a row's item", "      for n, i in [E, 1] key=i\n        text `row ${n}`\n"),
    ("a record in a row's item", "      for n, i in [Pair(n=E)] key=i\n        text `row ${n.n}`\n"),
    ("a number property", "      view volume=(E)\n        text \"x\"\n"),
];

/// The core retains one canonical NaN across every place a number can be held,
/// so a NaN and its negation publish identical bytes with no sign-bit divergence.
#[test]
fn the_current_engine_keeps_the_sign_a_nan_was_computed_with() {
    for (place, view) in RETAINED {
        let mut plain = boot(
            &compile(&view.replace('E', "max(z % z, 0)")),
            1,
            Default::default(),
            exact_core_plan::StyleColumn::Web,
        )
        .unwrap();
        let mut negated = boot(
            &compile(&view.replace('E', "-max(z % z, 0)")),
            2,
            Default::default(),
            exact_core_plan::StyleColumn::Web,
        )
        .unwrap();
        let a = plain.take_revision().unwrap().delta.encode().unwrap();
        let b = negated.take_revision().unwrap().delta.encode().unwrap();
        assert_eq!(a, b, "{place}: canonical bytes differ on NaN sign");
        assert!(
            nans(&a).iter().all(|&bits| bits == ONE_NAN),
            "{place}: non-canonical NaN bits"
        );
    }
}

/// The bytes the core gives a host hold the one NaN, whatever sign the NaN was computed
/// with: a number property is the place a published revision carries a number's bits.
#[test]
fn a_revision_carries_the_one_nan() {
    let view = RETAINED[5].1;
    for expression in [
        "max(z % z, 0)",
        "-max(z % z, 0)",
        "z % z",
        "-(z % z)",
        "z / z",
    ] {
        let p = compile(&view.replace('E', expression));
        let mut s = boot(&p, 1, Default::default(), exact_core_plan::StyleColumn::Web).unwrap();
        let bytes = s.take_revision().unwrap().delta.encode().unwrap();
        assert_eq!(nans(&bytes), [ONE_NAN], "{expression}");
    }
}

/// A keyed row's number property holds the one NaN where the core caches the evaluated
/// field as on the wire: the cache is what a later render is compared with, so a NaN of
/// another sign there would be a second NaN the core holds.
#[test]
fn a_row_caches_the_one_nan_it_publishes() {
    for expression in ["max(z % z, 0)", "-max(z % z, 0)", "-(z % z)"] {
        let view =
            "      for n, i in [1, 2] key=i\n        view volume=(E)\n          text `row ${n}`\n";
        let p = compile(&view.replace('E', expression));
        let mut s = boot(&p, 1, Default::default(), exact_core_plan::StyleColumn::Web).unwrap();
        let bytes = s.take_revision().unwrap().delta.encode().unwrap();
        assert_eq!(nans(&bytes), [ONE_NAN; 2], "{expression}: the wire");
        let scene = s.reader();
        let cached: Vec<u64> = (0..)
            .map_while(|i| scene.node_at(i))
            .flat_map(|node| s.row_fields(node.id))
            .filter_map(|(_, value)| match value {
                Some(exact_plan::Value::Number(n)) if n.is_nan() => Some(n.to_bits()),
                _ => None,
            })
            .collect();
        assert_eq!(cached, [ONE_NAN; 2], "{expression}: the cache");
    }
}

/// A row's item is retained as the one NaN, so a turn that changes only the sign its
/// NaN is computed with changes no item and renders no row.
#[test]
fn a_turn_that_changes_only_a_nans_sign_renders_no_row() {
    let p = compile(
        "      button \"turn\" press=turn\n        for n, i in [flip ? z % z : -(z % z), 1] key=i\n          text `row ${n}`\n",
    );
    let mut s = boot(&p, 1, Default::default(), exact_core_plan::StyleColumn::Web).unwrap();
    let before = s.core().table_work().read().rows_rendered;
    s.action(exact_plan::ActionsId(0), &[]).unwrap();
    assert_eq!(s.core().table_work().read().rows_rendered - before, 0);
}

/// The one NaN in every place a value holds a number, and a value with no other NaN
/// returned as it is: the same allocation, not a copy.
#[test]
fn a_retained_value_holds_the_one_nan() {
    use exact_core_eval::one_nan;
    use exact_plan::Value;
    let other = f64::from_bits(ONE_NAN | 1 << 63);
    let bits = |value: &Value| match value {
        Value::Number(n) => n.to_bits(),
        other => panic!("{other:?}"),
    };
    assert_eq!(bits(&one_nan(Value::Number(other))), ONE_NAN);
    assert_eq!(bits(&one_nan(Value::Number(-0.))), (-0f64).to_bits());
    let held = one_nan(Value::list(vec![
        Value::Number(1.),
        Value::some(Value::record(vec![
            Value::str("x"),
            Value::list(vec![Value::Number(other)]),
        ])),
    ]));
    let Value::List(items) = &held else { panic!() };
    let Value::Option(Some(inner)) = &items[1] else {
        panic!()
    };
    let Value::Record(fields) = &**inner else {
        panic!()
    };
    let Value::List(deep) = &fields[1] else {
        panic!()
    };
    assert_eq!((bits(&items[0]), bits(&deep[0])), (1f64.to_bits(), ONE_NAN));
    let plain = Value::list(vec![Value::Number(f64::from_bits(ONE_NAN)), Value::NONE]);
    let (Value::List(before), Value::List(after)) = (&plain, &one_nan(plain.clone())) else {
        panic!()
    };
    assert!(exact_plan::Items::ptr_eq(before, after));
}

/// Only what holds another NaN is made again: each record of a list beside the one that
/// holds it is the allocation it was, so a reply's unchanged rows are still the kept rows
/// when one row of the list holds a NaN of another sign. A pass that makes every record
/// again leaves none of them the kept one.
#[test]
fn a_value_beside_a_nan_keeps_its_allocation() {
    use exact_core_eval::one_nan;
    use exact_plan::{Items, Value};
    let other = f64::from_bits(ONE_NAN | 1 << 63);
    let row = |id: f64, n: f64| {
        Value::record(vec![Value::Number(id), Value::list(vec![Value::Number(n)])])
    };
    let mut rows: Vec<Value> = (0..4).map(|id| row(f64::from(id), 1.)).collect();
    rows.insert(2, row(-1., other));
    let held = one_nan(Value::list(rows.clone()));
    let Value::List(held) = &held else { panic!() };
    for (index, (was, is)) in rows.iter().zip(held.iter()).enumerate() {
        let (Value::Record(was), Value::Record(is)) = (was, is) else {
            panic!()
        };
        assert_eq!(Items::ptr_eq(was, is), index != 2, "row {index}");
        // Beside the NaN inside the made record, its other field is shared too.
        let (Value::List(was), Value::List(is)) = (&was[1], &is[1]) else {
            panic!()
        };
        assert_eq!(Items::ptr_eq(was, is), index != 2, "row {index}'s list");
    }
    let Value::Record(made) = &held[2] else {
        panic!()
    };
    let Value::List(deep) = &made[1] else {
        panic!()
    };
    assert!(matches!(deep[0], Value::Number(n) if n.to_bits() == ONE_NAN));
}

/// A row's field that holds the one NaN is the cached field at its next render: the row
/// is rendered again by a turn that changes its text, and the turn stages the text's
/// write alone, as it does for a row whose field is finite. A cache that compares numbers
/// as an operator does finds no NaN equal to itself and stages the field's write again
/// for each row.
#[cfg(debug_assertions)]
#[test]
fn a_row_stages_no_write_for_the_nan_it_holds() {
    let view = "      button \"turn\" press=turn\n        for n, i in [1, 2] key=i\n          view volume=(E)\n            text `row ${n} ${flip}`\n";
    let staged = |expression: &str| {
        let p = compile(&view.replace('E', expression));
        let mut s = boot(&p, 1, Default::default(), exact_core_plan::StyleColumn::Web).unwrap();
        let first = s.take_revision().unwrap();
        s.acknowledge(first.epoch).unwrap();
        let before = s.core().counters().arena_row_visits;
        s.action(exact_plan::ActionsId(0), &[]).unwrap();
        s.core().counters().arena_row_visits - before
    };
    let finite = staged("1");
    assert!(finite >= 2, "each row's text is written: {finite}");
    for expression in ["max(z % z, 0)", "-max(z % z, 0)", "-(z % z)"] {
        assert_eq!(staged(expression), finite, "{expression}");
    }
}
