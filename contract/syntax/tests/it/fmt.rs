//! Source preservation is independent of AST equivalence: the AST discards
//! comments, and numbers lose their spelling.
use contract_syntax::{fmt::format, Lexer, TokenKind};

fn trivia(src: &str) -> Vec<String> {
    let tokens = Lexer::tokenize(src, 1).unwrap();
    let mut count = 0;
    let mut out = Vec::new();
    for (i, line) in src.lines().enumerate() {
        let code: Vec<_> = tokens
            .iter()
            .filter(|t| {
                t.span.line as usize == i + 1
                    && !matches!(
                        t.kind,
                        TokenKind::Newline | TokenKind::Indent | TokenKind::Dedent | TokenKind::Eof
                    )
            })
            .collect();
        count += code.len();
        if line.trim().is_empty() {
            out.push(format!("blank:{count}"));
        } else {
            let suffix = code
                .last()
                .map_or(line, |t| &line[t.span.end_col as usize - 1..]);
            if suffix.trim_start().starts_with("//") {
                out.push(format!(
                    "comment:{count}:{}:{}",
                    !code.is_empty(),
                    suffix.trim_start()
                ));
            }
        }
    }
    out
}

fn preserved(src: &str) -> String {
    let after = format(src).unwrap();
    assert_eq!(
        trivia(src),
        trivia(&after),
        "comment anchors or blanks changed:\n{after}"
    );
    assert_eq!(format(&after).unwrap(), after, "not idempotent");
    after
}

#[test]
fn formatting_preserves_a_leading_byte_order_mark() {
    for prefix in [
        "",
        "// comment\n",
        "  // comment\n",
        "    // comment\n",
        "\n",
        "  \n",
        "  // comment\r\n",
    ] {
        let src = format!("\u{feff}{prefix}component App\n    view\n        text \"\u{feff}\"\n");
        let expected = format!("\u{feff}{}", format(&src['\u{feff}'.len_utf8()..]).unwrap());
        assert_eq!(format(&src).unwrap(), expected);
        assert_eq!(format(&expected).unwrap(), expected);
    }
    assert_eq!(format("\u{feff}").unwrap(), "\u{feff}\n");
}

#[test]
fn resource_context_preserves_the_call_boundary_nested_values_and_else() {
    use contract_syntax::{parse, Span, VisitSpans};
    let src = r#"component App
    resource plain=source(car,minute) as shape Status
    resource one=source(car) with minute as shape Status
    resource zero=source() with (minute+1) as shape Status
    resource many=source(car,account) with max(minute,1),some(clock) as shape Status else preview("cached") // stale
    resource nested=source(car) with max(
        minute, // current sample
        1
    ),(ready ? 2 : 3) as shape Status
    view
        text "ready"
"#;
    let formatted = preserved(src);
    assert!(formatted.contains("source() with (minute + 1) as shape Status"));
    assert!(formatted.contains("source(car, account) with max(minute, 1), some(clock) as shape Status else preview(\"cached\")"));
    let mut before = parse(src).unwrap();
    let mut after = parse(&formatted).unwrap();
    before.visit_spans(&mut |span| *span = Span::point(1, 1));
    after.visit_spans(&mut |span| *span = Span::point(1, 1));
    assert_eq!(before, after);
}

#[test]
fn comments_on_branches_continuations_and_arguments_keep_their_anchors() {
    let src = r#"
// header
component A
    state n=0 // state
    action go
        if n > 0
            n=0
        // the other case
        else // else comment
            n=1
        match some(n)
            case some(x) // some statement
                n=x
            case none // none statement
                n=2
    view
        if n > 0
            button "Go" press=go // header attribute
                testId="go" // continued attribute
                aria-label="A very long aria label that will make this element need attribute wrapping" // last attribute
                // child
                text "child"
        else // view else
            match some(n)
                case some(x) // some node
                    text x
                case none // none node
                    text "none"
        Row( // use header
            first="A rather long argument with a // string and escaped \" quote", // first argument
            // second argument's comment
            second="another long argument value that cannot fit on the same line" // second argument
        ) // close use

// trailer

"#;
    let after = preserved(src);
    assert!(after.contains("    else // else comment"));
    assert!(after.contains("      case some(x) // some statement"));
    assert!(after.contains("      testId=\"go\" // continued attribute"));
    assert!(after.contains("    ) // close use"));
}

#[test]
fn raw_literals_survive() {
    let huge = "9".repeat(300); // still finite: the largest double has 309 digits
    let src = format!(
        r#"
font "Brand" = "fonts/brand.ttf"
routes screen
    home "/"
        story "/:id"
    notfound
component A
    state n = 1.00
    derive enormous = {huge}
    derive sub = n - n
    derive property = 1 . field
    derive message = `unchanged ${{n+2}} ${{`nested ${{"}}"}}`}}`
    view
        text "a\t\n\`\$" font-size=12
"#
    );
    let after = preserved(&src);
    assert!(after.contains("1.00"));
    assert!(after.contains(&huge));
    assert!(after.contains("1 .field"));
    assert!(after.contains(r#"text "a\t\n\`\$" font-size=12"#));
    assert!(after.contains("`unchanged ${n+2} ${`nested ${\"}\"}`}`"));
}

#[test]
fn template_escapes_keep_their_spelling_and_meaning() {
    use contract_syntax::parse;
    let src =
        "component A\n  state x = 1\n  view\n    text   `a\\${x} \\` \\\\${x} \\t\\n\\\"\\$`\n";
    let after = preserved(src);
    assert!(
        after.contains(r#"text `a\${x} \` \\${x} \t\n\"\$`"#),
        "{after}"
    );
    // Only the spacing before the template changed; its escapes still decode.
    assert_eq!(after, src.replace("text   `", "text `"));
    let view = format!("{:?}", parse(&after).unwrap().components[0].view);
    assert!(view.contains(r#"Text("a${x} ` \\")"#), "{view}");
}

#[test]
fn long_headers_break_only_at_parser_attribute_and_argument_boundaries() {
    let src = "component A\n  view\n    input value=\"\" placeholder=\"A long placeholder for a field\" aria-label=\"A long label for the field\" testId=\"field\"\n    Row(first=\"a long argument value here\", second=\"another long argument value\", third=\"and a third one\")\n";
    let expected = "component A\n  view\n    input value=\"\"\n      placeholder=\"A long placeholder for a field\"\n      aria-label=\"A long label for the field\"\n      testId=\"field\"\n    Row(\n      first=\"a long argument value here\",\n      second=\"another long argument value\",\n      third=\"and a third one\"\n    )\n";
    assert_eq!(preserved(src), expected);
    let multiline = "component A\n  view\n    text \"x\" width=(\n        1+2\n      )\n      height=30\n      opacity=(true ? 1 : 0) // last\n";
    preserved(multiline);
    preserved("component A\n  view\n    input value=\"a very long first attribute value to make this header wrap at one hundred columns\" width=(\n        1+2\n      ) height=30\n");
}

#[test]
fn empty_files_blank_groups_and_eof_are_stable() {
    for src in [
        "",
        "\n",
        "\n\n",
        "// only",
        "\n// only\n\n\n",
        "component A\n  view\n    text \"x\"",
    ] {
        let after = preserved(src);
        assert_eq!(
            after,
            if src.is_empty() || src.ends_with('\n') {
                src.to_owned()
            } else {
                format!("{src}\n")
            }
        );
    }
}

#[test]
fn nested_multiline_values_stay_stable_when_attribute_wrapping_adds_a_level() {
    for width in [2, 4, 7] {
        let indent = " ".repeat(width);
        for closes in [")))", ")\nCLOSE))"] {
            let src = format!("component A\n{indent}view\n{indent}{indent}text \"x\" label=\"{}\" width=(outer(\nDEEPinner(\nDEEPEST1+2 // sum\nCLOSE{closes} height=20\n", "long".repeat(30))
                .replace("DEEPEST", &indent.repeat(5))
                .replace("DEEP", &indent.repeat(4))
                .replace("CLOSE", &indent.repeat(3));
            preserved(&src);
        }
    }
}

#[test]
fn an_empty_list_is_spelled_without_a_space() {
    let src = "component A\n  state flag = true\n  derive xs = flag ? [ ] : []\n  action clear\n    picked = [   ]\n  state picked = []\n  view\n    text xs.join(\",\")\n";
    let after = preserved(src);
    assert!(!after.contains("[ "), "{after}");
    assert_eq!(after.matches("[]").count(), 4, "{after}");
    assert!(after.contains("    picked = []\n"), "{after}");
    // Only spans move; every `[]` is still the empty list.
    let empties = |src: &str| {
        let file = contract_syntax::parse(src).unwrap();
        let c = &file.components[0];
        (
            matches!(&c.states[1].expr, contract_syntax::Expr::List(items, _) if items.is_empty()),
            matches!(
                &c.derives[0].expr,
                contract_syntax::Expr::Ternary(_, a, b, _)
                    if matches!(&**a, contract_syntax::Expr::List(items, _) if items.is_empty())
                        && matches!(&**b, contract_syntax::Expr::List(items, _) if items.is_empty())
            ),
        )
    };
    assert_eq!(empties(src), (true, true));
    assert_eq!(empties(&after), (true, true));
}

#[test]
fn authored_test_steps_and_nested_types_keep_their_values() {
    let src = r#"shape Record
  values:option<string>[]
fn advance(clock:number):number = clock+1
fn choose(x:option<number>):number = match x { case some(n) => n, case none => -1 }
test "é test"
  tap "open" // click
  type "input" "😃\n\t"
  type "input" key "Enter"
  clock +120
  clock + 16 real
  clock settle
  expect state value == 1
  expect text "result" == "hello"
  expect tree has "result"
  screenshot "result.png"
"#;
    let after = preserved(src);
    assert!(after.contains("values: option<string>[]"));
    assert!(
        after.contains("clock +120\n  clock +16 real\n  clock settle"),
        "{after}"
    );
    assert!(after.contains("clock + 1"), "{after}");
    let original = contract_syntax::parse(src).unwrap();
    let formatted = contract_syntax::parse(&after).unwrap();
    assert_eq!(
        original.tests[0].steps.len(),
        formatted.tests[0].steps.len()
    );
}

#[test]
fn numeric_path_indices_stay_tight() {
    let src = "test \"indexed path\"\n  expect state nav.tabs.0.stack.3.name == \"home\"\n  expect state matrix.0.1 == \"x\"\n  expect state rows.1.0 == 3\n  clock until state rows.0.ready == true within 1000\n";
    assert_eq!(preserved(src), src);
    let spaced = "test \"indexed path\"\n  expect state rows.0 .id == \"a\"\n  expect state rows.0 .1 == 2\n";
    assert_eq!(
        preserved(spaced),
        "test \"indexed path\"\n  expect state rows.0.id == \"a\"\n  expect state rows.0.1 == 2\n"
    );
}

#[test]
fn typed_states_keep_their_types_in_components_and_members() {
    use contract_syntax::{parse, Span, VisitSpans};
    for (header, view) in [
        ("component App", "  view\n    text \"ready\"\n"),
        ("members App", ""),
    ] {
        for (ty, value) in [
            ("number", "0"),
            ("option<string>", "none"),
            ("option<option<string>>", "none"),
            ("option<number[]>", "none"),
            ("option<option<number[]>[]>", "none"),
            ("option<string>[]", "[]"),
            ("option<enum<\"a\", \"b\">[]>", "none"),
        ] {
            let src = format!("{header}\n  state picked:{ty} = {value}\n{view}");
            let after = preserved(&src);
            assert_eq!(
                after,
                format!("{header}\n  state picked: {ty} = {value}\n{view}")
            );
            let mut before = parse(&src).unwrap();
            let mut formatted = parse(&after).unwrap();
            before.visit_spans(&mut |span| *span = Span::default());
            formatted.visit_spans(&mut |span| *span = Span::default());
            assert_eq!(before, formatted);
        }
    }
}

#[test]
fn nested_list_types_keep_their_brackets_tight() {
    for ty in [
        "number[]",
        "option<number[]>",
        "string[][]",
        "option<string>[]",
        "number[][][]",
        "option<number[][]>",
        "option<option<number[]>[]>[]",
        "enum<\"a\", \"b\">[][]",
    ] {
        let src = format!(
            r#"shape Record
  values: {ty}

fn identity(values: {ty}): {ty} = values

component App
  props
    values: {ty}
  inject
    other: {ty}
  resource rows = source() as shape {ty}
  mutation result as shape {ty}
  action set(next: {ty})
    values = next
  view
    text "ready"
"#
        );
        assert_eq!(preserved(&src), src, "type: {ty}");
    }
}

#[test]
fn loop_and_gate_keys_use_attribute_spacing() {
    let src = r#"component App
  state xs = [1, 2]
  state on = true
  state key = 0
  action tick
    key = key + 1
  resource rows = source(x) for x in xs key=x as shape Row
  resource selected = source(x) for x in select(key=key) key=x as shape Row
  resource unkeyed = source(x) for x in xs as shape Row
  task t when on key=key
    after(1000, tick)
  task keyed key=key
    after(1000, tick)
  task conditional when check(key=key) key=(key + 1)
    after(1000, tick)
  task mounted mount
    after(1000, tick)
  sequence s when on key=key
    play(xs, bpm=120)
  sequence keyed key=key
    play(xs, bpm=120)
  sequence conditional when check(key=key) key=(key + 1)
    play(xs, bpm=120)
  sequence unkeyed when on
    play(xs, bpm=120)
  view
    column
      for x in xs key=x
        text `${x}${key}`
      for x, i in select(key=key) key=(x + i)
        for y in xs key=(
          x + y
        )
          text y
"#;
    assert_eq!(preserved(src), src);
    assert_eq!(preserved(&src.replace("key=", "key = ")), src);
}

#[test]
fn argument_equals_on_the_next_line_keeps_attribute_spacing() {
    let src = "component A\n  view\n    Row(\n      first\n      = \"雪\",\n      second\n      = 2\n    )\n";
    let expected = "component A\n  view\n    Row(\n      first\n      =\"雪\",\n      second\n      =2\n    )\n";
    assert_eq!(preserved(src), expected);
}

#[test]
fn positionals_after_named_attributes_stay_on_the_elements_head() {
    let long = "A long accessible label that pushes this otherwise valid element header beyond one hundred columns";
    for tag in ["text", "button"] {
        let src = format!("component A\n  view\n    {tag} width=120 aria-label=\"{long}\" \"label\" height=40 opacity=1\n");
        let after = preserved(&src);
        assert!(
            after.contains(&format!(
                "{tag} width=120 aria-label=\"{long}\" \"label\"\n      height=40\n      opacity=1"
            )),
            "{after}"
        );
    }
}

#[test]
fn send_as_a_name_and_the_send_statement_both_round_trip() {
    // `send` spaces like any other name: `who` beside it gets the same
    // treatment. A named argument's `=` stays against its name, in a call as
    // at a use (LLP 1035.005.000 D3: `Shape(field=value)`).
    let src = "component A\n  props\n    send: action\n  mutation session as shape Session\n  action go\n    send()\n    send session = login(who=1, send=2)\n  view\n    Row(who=go, send=go)\n";
    assert_eq!(preserved(src), src);
    let spaced = src.replace("login(who=1, send=2)", "login(who = 1, send = 2)");
    assert_eq!(preserved(&spaced), src);
}

#[test]
fn a_provide_section_spaces_like_bindings() {
    // LLP 1035.005.000 D9: a bare name stays bare; a binding spaces like a state's.
    let src = "component A\n  state a = 1\n  provide\n    // the value itself\n    a\n    b   =   a+1\n  view\n    text \"x\"\n";
    let expected = src.replace("b   =   a+1", "b = a + 1");
    assert_eq!(preserved(src), expected);
}

#[test]
fn an_elements_tag_keeps_its_space_before_a_parenthesized_positional() {
    // `text (on ? "yes" : "no")` is a tag and its expression, not a call `text(…)`;
    // a call inside a positional stays tight.
    let src = "component A\n  state on = false\n  view\n    column\n      text (on ? \"yes\" : \"no\") testId=\"a\"\n      text max(1, 2).toString()\n";
    let after = preserved(src);
    assert!(
        after.contains("      text (on ? \"yes\" : \"no\") testId=\"a\"\n"),
        "{after}"
    );
    assert!(
        after.contains("      text max(1, 2).toString()\n"),
        "{after}"
    );
}

/// LLP 1116.010 D3: a negative literal and an exponent keep their spelling,
/// and the spaced negation (`- 1`) the printer closes up is the same literal.
#[test]
fn a_negative_literal_and_an_exponent_keep_their_spelling() {
    let src = "component App\n  view\n    input min=-1e300 max=2.5E-3 step=4e+2 margin-top=- 8\n";
    let after = preserved(src);
    assert!(after.contains("min=-1e300 max=2.5E-3 step=4e+2"), "{after}");
    assert!(after.contains("margin-top=-8"), "{after}");
}

#[test]
fn midi_hex_bytes_stay_whole() {
    let src = r#"test "MIDI bytes"
    tap midi "keys" 90 3c 00 08 4C 0e ff
    expect midi sent "synth" 90 3c 64 at 500
    expect midi missing "synth" 80 4c 00
    tap midi "clock" clock 120 2000
"#;
    let out = preserved(src);
    assert!(out.contains("90 3c 00 08 4C 0e ff"));
    assert!(out.contains("90 3c 64 at 500"));
    assert!(out.contains("80 4c 00"));
}

#[test]
fn separated_negations_stay_separate() {
    let src = "component A\n  derive x = - -3\n  view\n    text x\n";
    assert!(preserved(src).contains("- -3"));
}

#[test]
fn route_clauses_query_colons_and_break_only_wrapping_preserve_ast_1212_002() {
    use contract_syntax::{parse, Span, VisitSpans};
    let src = r#"routes nav shell=Shell pending=Splash
  folders "/" split FoldersList width=240 minWidth=600 minPane=180 maxPane=420 empty=NoFolder window=reuse
    folder "/folders/:fid: uint" ?edit: bool = false & sort: string = "asc" split NotesList
      width=300
      minWidth=960
      minPane=220
      maxPane=480
      empty=NoNote
      note "/folders/:fid: uint/notes/:id: uint" NoteDetail
        ?tab: string = "body"
        when ready else redirect folders
        window=reuse
component App
  state ready = true
  view
    outlet
"#;
    let after = preserved(src);
    assert!(
        after.contains("routes nav shell=Shell pending=Splash"),
        "routes.fields must stay tight:\n{after}"
    );
    assert!(
        after.contains("?edit: bool = false"),
        "route query param must not format as ternary `?edit : bool`:\n{after}"
    );
    assert!(
        after.contains("        ?tab: string = \"body\""),
        "indented ?query param must keep `?` attached and colon tight:\n{after}"
    );
    assert!(
        after.contains("    width=240\n    minWidth=600\n    minPane=180\n    maxPane=420"),
        "long route header (>100 cols) must wrap field=value attributes onto indented lines:\n{after}"
    );
    let mut before_ast = parse(src).unwrap();
    let mut after_ast = parse(&after).unwrap();
    before_ast.visit_spans(&mut |span| *span = Span::point(1, 1));
    after_ast.visit_spans(&mut |span| *span = Span::point(1, 1));
    assert_eq!(before_ast, after_ast, "formatting must preserve route AST");
}

#[test]
fn llp1223_single_lexer_brace_newlines() {
    use contract_syntax::{Lexer, TokenKind};
    let src = "component App {\n  state n: number = 1\n  view {\n    column(gap=14px, width=100%, margin-top=-8px) {\n      /- text(\"off\")\n      text(\"ok\")\n    }\n  }\n}\n";
    let tokens = Lexer::tokenize(src, 1).unwrap();
    // Compound tokens and touching physical units are indivisible.
    assert!(tokens
        .iter()
        .any(|t| matches!(t.kind, TokenKind::Unit(14.0, "px"))));
    assert!(tokens
        .iter()
        .any(|t| matches!(t.kind, TokenKind::Punct("/-"))));
    // Inside `{ ... }`, Newline is preserved while Indent/Dedent are suppressed.
    assert!(tokens.iter().any(|t| matches!(t.kind, TokenKind::Newline)));
    assert!(!tokens
        .iter()
        .any(|t| matches!(t.kind, TokenKind::Indent | TokenKind::Dedent)));
    // Hex bytes (`3c`) and `1200x800` do not fuse into Unit tokens.
    let no_unit = Lexer::tokenize(
        "test \"x\"\n  size 1200x800\n  tap midi \"k\" 90 3c 40\n",
        1,
    )
    .unwrap();
    assert!(!no_unit
        .iter()
        .any(|t| matches!(t.kind, TokenKind::Unit(..))));
    // `??`, `?.`, `===`, `::` lex as single compound tokens.
    let ops = Lexer::tokenize("assert a?.b ?? 1 === 1\n", 1).unwrap();
    assert!(ops.iter().any(|t| t.kind == TokenKind::Punct("?.")));
    assert!(ops.iter().any(|t| t.kind == TokenKind::Punct("??")));
    assert!(ops.iter().any(|t| t.kind == TokenKind::Punct("===")));
}

#[test]
fn llp1223_complete_option_b_and_slashdash() {
    use contract_syntax::{parse, parse_cst};
    // Complete Option B `{ ... }` across component, shape, enum, style, api (empty-body endpoint),
    // routes (recursive braced children), action (`if`/`else`/`match`), view (`match`, `:hover`, `::placeholder`),
    // and universal `/-` slashdash (including `/- text(?)` not leaking typed holes!).
    let src = r##"shape Item {
  id: string
  /- secret: string
}

enum Mode {
  Fast
  /- Legacy
  Slow(ms: number)
}

style Card {
  padding=12px
  :hover {
    opacity=0.9
  }
  /- margin=99px
}

api shop {
  url "https://shop.example/graphql"
  method "POST"
  source home() -> Item[]
}

routes nav {
  tab home "/" Home {
    detail "/item/:id" Detail
  }
}

/- component Disabled {
  view {
    text(?)
  }
}

component Home {
  state maybe: string? = none
  /- state dead: number = ?
  action toggle() {
    if true {
      maybe = some("ok")
    } /- else {
      maybe = none
    }
  }
  view {
    column(gap=8px) {
      /- text(?)
      match maybe {
        case some(v) {
          text(v)
        }
        case none {
          input(value="") {
            ::placeholder {
              color="#666666"
            }
            :focus-visible {
              opacity=1
            }
          }
        }
      }
    }
  }
}

component Detail {
  view {
    text("detail")
  }
}
"##;
    let file = parse(src).expect("complete Option B + universal slashdash must parse");
    // Disabled `/-` nodes/members/decls MUST NOT leak holes or components!
    assert_eq!(file.components.len(), 2);
    assert!(
        file.vnext().map_or(true, |v| v.holes.is_empty()),
        "slashdashed `?` leaked!"
    );
    assert_eq!(file.routes.as_ref().unwrap().rows.len(), 2);
    assert_eq!(file.routes.as_ref().unwrap().rows[1].parent, Some(0));
    assert_eq!(file.sources.len(), 1);
    assert_eq!(parse_cst(src).text(), src);

    // Seeded W1 refusal: bare unparenthesized args inside `{ ... }` fail with `syntax-brace-call-parens`.
    let bad = "component A {\n  view {\n    text \"bare\"\n  }\n}\n";
    let err = parse(bad).unwrap_err();
    assert_eq!(err.id, "syntax-brace-call-parens", "{err}");

    // Seeded W1 refusal: `/-` as binary operand fails with `syntax-slashdash-placement`.
    let bad_sd = "component A {\n  derive x = 1 + /- 2\n  view {\n    text(\"a\")\n  }\n}\n";
    let err2 = parse(bad_sd).unwrap_err();
    assert_eq!(err2.id, "syntax-slashdash-placement", "{err2}");
}

#[test]
fn llp1223_cst_formatter_and_canonical() {
    use contract_syntax::fmt::{format, format_canonical, semantic_eq};
    use contract_syntax::parse;

    let vnext_src = r#"app App uses [routes]

fn add(a: number, b: number): number = a + b
assert add(2, 3) === 5

style Pill(active: bool) {
  padding=8px
  border-radius=100%
  margin-top=-4px
  &:hover {
    opacity=0.9
  }
}

component App(name: string? = none) {
  state flag: bool = true
  derive shown = name ?? "anon"
  derive label = flag ? shown : "off"
  view {
    column(gap=14px, width=100%) {
      /- text("disabled", gap=8px)
      text(label)
    }
  }
}
"#;
    let formatted = format(vnext_src).expect("vNext source must format cleanly");
    assert!(formatted.contains("padding=8px"), "{formatted}");
    assert!(formatted.contains("border-radius=100%"), "{formatted}");
    assert!(formatted.contains("margin-top=-4px"), "{formatted}");
    assert!(formatted.contains("assert add(2, 3) === 5"), "{formatted}");
    assert!(formatted.contains("name: string? = none"), "{formatted}");
    assert!(formatted.contains("name ?? \"anon\""), "{formatted}");
    assert!(formatted.contains("flag ? shown : \"off\""), "{formatted}");
    assert!(
        formatted.contains("column(gap=14px, width=100%)"),
        "{formatted}"
    );
    assert!(
        formatted.contains("/- text(\"disabled\", gap=8px)"),
        "{formatted}"
    );
    assert_eq!(
        format(&formatted).unwrap(),
        formatted,
        "fmt must be idempotent"
    );
    assert!(semantic_eq(
        parse(vnext_src).unwrap(),
        parse(&formatted).unwrap()
    ));

    // Canonicalization converts legacy `option<T>`, `and`/`or`/`not`, `&:hover`, `div(`,
    // and indented blocks into Option B while preserving semantic AST equality.
    let legacy = r#"style Chip
  padding=8px
  &:hover { opacity=0.9 }

component App
  state opt: option<string> = none
  derive ok = not false and true
  view
    div(gap=8px)
      text("hi")
"#;
    let canon = format_canonical(legacy).expect("canonical format must succeed");
    assert!(canon.contains("state opt: string? = none"), "{canon}");
    assert!(canon.contains("!false && true"), "{canon}");
    assert!(canon.contains(":hover"), "{canon}");
    assert!(canon.contains("view(gap=8px)"), "{canon}");
    assert!(canon.contains("component App {"), "{canon}");
    assert_eq!(
        format(&canon).unwrap(),
        canon,
        "canonical output must be idempotent"
    );
    assert!(semantic_eq(parse(legacy).unwrap(), parse(&canon).unwrap()));

    // Regression: post-order CST interval nesting (`Attr` wrapping `TernaryExpr`), `@media (`
    // spacing, and packed Option B `tag(\n  ...\n) {` wrapping.
    let ternary_and_media = r#"style Smooth {
  @media(prefers-reduced-motion: reduce) { transition="none" }
}
component App(ready: bool, a: string, b: string) {
  view {
    text(ready ? a : b, role="heading", aria-level=1, flex=1, min-width=0, text-align="center", font-size=17, font-weight=600)
  }
}
"#;
    let fmt_tm = format(ternary_and_media).expect("format must succeed");
    assert!(
        fmt_tm.contains("@media (prefers-reduced-motion: reduce)"),
        "expected space after @media:\n{fmt_tm}"
    );
    assert!(
        fmt_tm.contains("ready ? a : b,"),
        "expected space before ternary colon:\n{fmt_tm}"
    );
    assert!(
        fmt_tm.contains("    text(\n      ready ? a : b,"),
        "expected clean block-wrapped tag(...):\n{fmt_tm}"
    );
    assert!(
        fmt_tm.contains("\n    )\n"),
        "expected closing `)` aligned at tag indent:\n{fmt_tm}"
    );
    assert_eq!(
        format(&fmt_tm).unwrap(),
        fmt_tm,
        "packed fmt must be idempotent"
    );

    // Regression: `format_canonical` handles `apps/hello`-style bare elements and legacy
    // `props` / `in` / `event` headers cleanly, fail-closed by `semantic_eq`.
    let hello_legacy = "// smallest app\ncomponent Hello\n  view\n    text \"Hello world\"\n";
    let hello_canon = format_canonical(hello_legacy).expect("hello must canonicalize");
    assert_eq!(
        hello_canon,
        "// smallest app\ncomponent Hello {\n  view {\n    text(\"Hello world\")\n  }\n}\n"
    );
    assert!(semantic_eq(
        parse(hello_legacy).unwrap(),
        parse(&hello_canon).unwrap()
    ));

    let props_legacy = r#"component Card
  props
    title: string
    subtitle: string = ""
  in active: bool = false
  event pick(id: string)
  view
    button title press=pick("x")
"#;
    let props_canon = format_canonical(props_legacy).expect("legacy headers must canonicalize");
    assert!(
        props_canon.contains(
            "component Card(title: string, subtitle: string = \"\", active: bool = false, pick: action(string)) {"
        ),
        "{props_canon}"
    );
    assert!(
        props_canon.contains("button(title, press=pick(\"x\"))"),
        "{props_canon}"
    );
    assert!(semantic_eq(
        parse(props_legacy).unwrap(),
        parse(&props_canon).unwrap()
    ));
}
