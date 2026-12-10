use crate as contract_syntax;
use crate::{parser, Expr, File, Node, VisitSpans};

fn value_range(source: &str, file: &contract_syntax::File, expr: &contract_syntax::Expr) -> String {
    let (first, last) = file.names.expression(expr).expect("authored range");
    let offset = |line: u32, col: u32| {
        source
            .split_inclusive('\n')
            .take(line as usize - 1)
            .map(str::len)
            .sum::<usize>()
            + col as usize
            - 1
    };
    assert_eq!(first.source_id, last.source_id);
    source[offset(first.line, first.col)..offset(last.line, last.end_col)].to_owned()
}

fn attribute(
    value: &str,
    check: impl FnOnce(&str, &contract_syntax::File, &contract_syntax::Expr),
) {
    let source = format!("component App\n  view\n    column gap={value} // trailing\n");
    let file = parser::parse_source(&source, 17).unwrap();
    let Node::Element { attrs, .. } = &file.components[0].view[0] else {
        panic!("expected an element");
    };
    assert_eq!(attrs[0].value.span().source_id, 17);
    check(&source, &file, &attrs[0].value);
}

#[test]
fn condition_range_includes_the_closing_parenthesis() {
    use contract_syntax::Expr;
    attribute("(!(flag) ? a : b)", |source, file, value| {
        let Expr::Ternary(condition, _, _, _) = value else {
            panic!("expected a conditional");
        };
        assert_eq!(value_range(source, file, condition), "!(flag)");
        let Expr::Unary(_, operand, _) = &**condition else {
            panic!("expected a negated condition");
        };
        assert_eq!(value_range(source, file, operand), "(flag)");
    });
}

#[test]
fn binary_operands_keep_their_own_parentheses() {
    use contract_syntax::Expr;
    attribute("(a) + (b)", |source, file, value| {
        let Expr::Binary(_, left, right, _) = value else {
            panic!("expected a binary expression");
        };
        assert_eq!(value_range(source, file, value), "(a) + (b)");
        assert_eq!(value_range(source, file, left), "(a)");
        assert_eq!(value_range(source, file, right), "(b)");
    });
}

#[test]
fn nested_binary_nodes_sharing_a_head_have_distinct_ranges() {
    use contract_syntax::Expr;
    attribute("((a + b) + c) + d", |source, file, value| {
        let Expr::Binary(_, left, _, _) = value else {
            panic!("expected a binary expression");
        };
        let Expr::Binary(_, inner, _, _) = &**left else {
            panic!("expected a nested binary expression");
        };
        assert_eq!(value_range(source, file, value), "((a + b) + c) + d");
        assert_eq!(value_range(source, file, left), "((a + b) + c)");
        assert_eq!(value_range(source, file, inner), "(a + b)");
    });
}

#[test]
fn a_bare_parenthesized_attribute_keeps_every_delimiter() {
    for text in ["(flag)", "(((flag)))", "-((3))"] {
        attribute(text, |source, file, value| {
            assert_eq!(value_range(source, file, value), text);
        });
    }
}

#[test]
fn calls_include_their_argument_delimiters() {
    for text in ["twice()", "twice(count)", "sum(a, b, c)"] {
        attribute(text, |source, file, value| {
            assert_eq!(value_range(source, file, value), text);
        });
    }
}

#[test]
fn a_method_chain_includes_the_receiver_and_final_member() {
    use contract_syntax::Expr;
    attribute("a.at(c).d", |source, file, value| {
        let Expr::Member(call, _, _) = value else {
            panic!("expected a member access");
        };
        assert_eq!(value_range(source, file, value), "a.at(c).d");
        assert_eq!(value_range(source, file, call), "a.at(c)");
    });
}

#[test]
fn lists_and_some_include_their_closing_delimiters() {
    for text in ["[]", "[a, b]", "[\n      a,\n      b,\n    ]", "some(x)"] {
        attribute(text, |source, file, value| {
            assert_eq!(value_range(source, file, value), text);
        });
    }
}

#[test]
fn a_template_contains_the_whole_token_and_tracks_interpolations() {
    use contract_syntax::{Expr, TemplatePart};
    let text = "`é ${twice((x))}`";
    attribute(text, |source, file, value| {
        let Expr::Template(parts, _) = value else {
            panic!("expected a template");
        };
        let TemplatePart::Expr(inner) = &parts[1] else {
            panic!("expected an interpolation");
        };
        assert_eq!(value_range(source, file, value), text);
        assert_eq!(value_range(source, file, inner), "twice((x))");
    });
}

#[test]
fn conditional_arms_include_their_parentheses() {
    use contract_syntax::Expr;
    let text = "(flag ? (a) : (b))";
    attribute(text, |source, file, value| {
        let Expr::Ternary(condition, yes, no, _) = value else {
            panic!("expected a conditional");
        };
        assert_eq!(value_range(source, file, value), text);
        assert_eq!(value_range(source, file, condition), "flag");
        assert_eq!(value_range(source, file, yes), "(a)");
        assert_eq!(value_range(source, file, no), "(b)");
    });
}

#[test]
fn named_arguments_callbacks_and_matches_have_whole_ranges() {
    use contract_syntax::Expr;
    let text = "f(value=some(1), (x) => match x { case some(v) => (v), case none => 0 })";
    attribute(text, |source, file, value| {
        let Expr::Call(_, args, _) = value else {
            panic!("expected a call");
        };
        let Expr::Arrow { body, .. } = &args[1] else {
            panic!("expected a callback");
        };
        assert_eq!(value_range(source, file, &args[0]), "value=some(1)");
        assert_eq!(
            value_range(source, file, &args[1]),
            "(x) => match x { case some(v) => (v), case none => 0 }"
        );
        assert_eq!(
            value_range(source, file, body),
            "match x { case some(v) => (v), case none => 0 }"
        );
    });
}

#[test]
fn state_step_empty_list_has_both_delimiters() {
    check_state_range("== []", "[]");
}

#[test]
fn state_step_negative_literal_includes_the_number() {
    check_state_range("== -1", "-1");
}

#[test]
fn state_step_bound_starts_at_the_number() {
    check_state_range(">= 1", "1");
}

#[test]
fn state_step_membership_covers_every_literal() {
    check_state_range("in 1 2", "1 2");
}

fn check_state_range(comparison: &str, expected: &str) {
    let source = format!("test \"t\"\n  expect state x {comparison}\n");
    let file = parser::parse(&source).unwrap();
    let contract_syntax::Step::ExpectState { value, .. } = &file.tests[0].steps[0] else {
        panic!("expected a state step");
    };
    assert_eq!(value_range(&source, &file, value), expected);
}

#[test]
fn standalone_parses_refuse_to_merge_equal_source_ids() {
    let first_source = "fn a() -> number = (0)\n";
    let second_source = "fn b() -> number = 0 + 1\n";
    let mut first = parser::parse(first_source).unwrap();
    let second = parser::parse(second_source).unwrap();
    let original = first.names.clone();
    assert_eq!(first.names.extend(second.names), Err(0));
    assert_eq!(first.names, original);
    assert_eq!(value_range(first_source, &first, &first.fns[0].body), "(0)");

    let second = parser::parse_source(second_source, 1).unwrap();
    first.names.extend(second.names).unwrap();
    let contract_syntax::Expr::Binary(_, lhs, _, _) = &second.fns[0].body else {
        panic!("expected an addition");
    };
    assert_eq!(value_range(second_source, &first, lhs), "0");
}

#[test]
fn rebasing_an_expressionless_file_rekeys_its_source_id() {
    let mut file = parser::parse_source("component App\n  view\n    column\n", 5).unwrap();
    file.visit_spans(&mut |span| span.source_id += 2);
    assert_eq!(file.components[0].span.source_id, 7);

    let other = "fn a() -> number = (0)\n";
    let original = file.names.clone();
    assert_eq!(
        file.names
            .extend(parser::parse_source(other, 7).unwrap().names),
        Err(7)
    );
    assert_eq!(file.names, original);

    let other_file = parser::parse_source(other, 5).unwrap();
    file.names.extend(other_file.names).unwrap();
    assert_eq!(value_range(other, &file, &other_file.fns[0].body), "(0)");
}

macro_rules! authored_kinds {
    ($($kind:ident $fields:tt => $sample:literal),+ $(,)?) => {
        const SAMPLES: &[(&str, &str)] = &[$((stringify!($kind), $sample)),+];

        fn kind(expr: &Expr) -> &'static str {
            match expr {
                $(Expr::$kind $fields => stringify!($kind),)+
                Expr::Let { .. } | Expr::Typed(..) => panic!("compiler-only node in parsed file"),
            }
        }
    };
}

authored_kinds! {
    Number(..) => "42",
    Str(..) => "\"text\"",
    Template(..) => "`number ${42}`",
    Bool(..) => "true",
    None(..) => "none",
    List(..) => "[1, 2]",
    Some(..) => "some(1)",
    Ident(..) => "x",
    Member(..) => "x.field",
    RecordUpdate { .. } => "x with { a: 1 }",
    Call(..) => "read(x)",
    NamedArg(..) => "read(value=x)",
    Unary(..) => "-1",
    Binary(..) => "(a) + (b)",
    Ternary(..) => "a ? b : c",
    Match { .. } => "match x { case some(v) => v, case none => 0 }",
    ParseId { .. } => "parseId<Item>(x)",
    EnumVariant { .. } => "Shape.Circle(1)",
    EnumMatch { .. } => "match x { case Circle(r) => r, case Square => 0 }",
    Hole(..) => "?",
    OutcomeIs { .. } => "x is Ok",
    Arrow { .. } => "xs.map((x) => x)",
}

fn check_authored_occurrences(file: &File) -> Result<usize, String> {
    let mut count = 0;
    for (i, &(expected, source)) in SAMPLES.iter().enumerate() {
        let mut seen = false;
        for expr in file.fns[i].body.walk() {
            let kind = kind(expr);
            seen |= kind == expected;
            if file.names.expression(expr).is_none() {
                return Err(format!("{kind} in {source} has no occurrence"));
            }
            count += 1;
        }
        if !seen {
            return Err(format!("{source} did not parse to {expected}"));
        }
    }
    let bare = &file.components[0].provides[0].expr;
    if kind(bare) != "Ident" || file.names.expression(bare).is_none() {
        return Err("bare provide x has no identifier occurrence".into());
    }
    Ok(count + 1)
}

#[test]
fn every_authored_expression_kind_gets_an_occurrence() {
    let mut source = String::new();
    for (i, &(_, expr)) in SAMPLES.iter().enumerate() {
        source.push_str(&format!("fn case{i}() -> number = {expr}\n"));
    }
    source.push_str("component App\n  state x = 1\n  provide\n    x\n  view\n    column\n");
    let mut file = parser::parse_source(&source, 8).unwrap();
    let count = check_authored_occurrences(&file).unwrap();
    assert_eq!(
        value_range(&source, &file, &file.components[0].provides[0].expr),
        "x"
    );

    fn skip_numbers(expr: &mut Expr) {
        if let Expr::Number(_, span) = expr {
            *span = span.token();
        }
        for operand in expr.operands_mut() {
            skip_numbers(operand);
        }
    }
    for function in &mut file.fns {
        skip_numbers(&mut function.body);
    }
    let refusal = check_authored_occurrences(&file).unwrap_err();
    assert_eq!(refusal, "Number in 42 has no occurrence");
    eprintln!(
        "{} authored kinds, {count} occurrences, seed refused: {refusal}",
        SAMPLES.len()
    );
}
