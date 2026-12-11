//! Syntax, desugaring, and formatter round-trip tests for LLP 1259.000 & 1259.002.

use contract_syntax::fmt_slate::format_slate;
use contract_syntax::{parse, Expr, Node};

#[test]
fn option_predicates_desugar_and_round_trip() {
    let src = "component App:\n  state x: string? = none\n  derive has = x.isSome()\n  derive empty = x.isNone()\n  view:\n    text (has ? \"y\" : \"n\")\n";
    let file = parse(src).expect("parse option predicates");
    let c = &file.components[0];
    assert!(matches!(c.derives[0].expr, Expr::Match { .. }));
    assert!(matches!(c.derives[1].expr, Expr::Match { .. }));

    // Formatter round-trip stays lossless.
    let formatted = format_slate(src).expect("format option predicates");
    assert!(formatted.contains("x.isSome()"), "{formatted}");
    assert!(formatted.contains("x.isNone()"), "{formatted}");

    // Non-zero arguments fail closed (P13).
    let bad = "component App:\n  state x: string? = none\n  derive has = x.isSome(1)\n  view:\n    text \"x\"\n";
    assert!(parse(bad).is_err(), "isSome(1) must fail closed");
}

#[test]
fn list_helpers_desugar_hygienically_and_fail_closed() {
    let src = "component App:\n  state xs: number[8] = []\n  action a:\n    xs = xs.prepend(1, 8)\n  action b:\n    xs = xs.toggle(1, 8).toggle(2, 8)\n  action c:\n    xs = xs.append(3)\n  view:\n    text \"ok\"\n";
    let file = parse(src).expect("parse list helpers");
    assert_eq!(file.components[0].actions.len(), 3);

    // Formatter round-trip stays lossless.
    let formatted = format_slate(src).expect("format list helpers");
    assert!(formatted.contains("xs.prepend(1, 8)"), "{formatted}");
    assert!(
        formatted.contains("xs.toggle(1, 8).toggle(2, 8)"),
        "{formatted}"
    );
    assert!(formatted.contains("xs.append(3)"), "{formatted}");

    // Negative cases (P13): 2-arg append, cap <= 0, non-literal cap.
    for bad in [
        "component App:\n  state xs: number[] = []\n  action a:\n    xs = xs.append(1, 8)\n  view:\n    text \"x\"\n",
        "component App:\n  state xs: number[] = []\n  action a:\n    xs = xs.prepend(1, 0)\n  view:\n    text \"x\"\n",
        "component App:\n  state xs: number[] = []\n  state n = 8\n  action a:\n    xs = xs.toggle(1, n)\n  view:\n    text \"x\"\n",
    ] {
        assert!(parse(bad).is_err(), "must fail closed: {bad}");
    }
}

#[test]
fn view_match_optional_none_parses_and_formats() {
    let src = "component App:\n  state x: string? = none\n  view:\n    match x:\n      some(v):\n        text v\n";
    let file = parse(src).expect("parse optional-none view match");
    match &file.components[0].view[0] {
        Node::Match { none, .. } => assert!(none.is_empty()),
        other => panic!("expected Node::Match, got {other:?}"),
    }
    let formatted = format_slate(src).expect("format optional-none view match");
    assert!(formatted.contains("some(v):"), "{formatted}");
    assert!(!formatted.contains("none:"), "{formatted}");
}
