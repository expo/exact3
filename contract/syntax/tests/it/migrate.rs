use contract_syntax::migrate::migrate;

#[test]
fn slate_format_distinguishes_optional_types_from_comparisons() {
    let source = r#"fn empty(values: option<number>[], handle: option<action(string)>) -> option<number> = none

component App:
  state option = 1
  state limit = 2
  state count = 3
  state floor = 0
  state selected: option<number> = none
  derive shown = option<limit && count>floor
  view:
    text `${option<limit && count>floor ? "yes" : "no"}`
"#;
    let expected = source
        .replace(" -> option<number>", " -> number?")
        .replace("selected: option<number>", "selected: number?");
    let canonical = contract_syntax::fmt_slate::format_slate(&expected).unwrap();
    let actual = contract_syntax::fmt_slate::format_slate(source).unwrap();
    assert_eq!(actual, canonical);
    assert!(actual.contains("option<number>[]"));
    assert!(actual.contains("option<action(string)>"));
    let legacy = source.replace(" && ", " and ");
    assert_eq!(migrate(&legacy).unwrap(), canonical);
}

#[test]
fn template_migration_treats_test_step_names_as_expression_operands() {
    let canonical = r#"component App:
  state open = true
  state old = false
  action flip:
    open = !old
  view:
    text `é and \${open and old} ${open && !old} ${open ? `nested ${open || old}` : "} and"}`
"#;
    let legacy = canonical
        .replace("open = !old", "open = not old")
        .replace("open && !old", "open and not old")
        .replace("open || old", "open or old");
    contract_syntax::parse(canonical).unwrap();
    assert_eq!(migrate(&legacy).unwrap(), canonical);
    assert_eq!(migrate(canonical).unwrap(), canonical);
    let property = "after \"flip\" \"flips open\":\n  expect state open == not old\n";
    assert!(contract_syntax::fmt_slate::format_slate(property)
        .unwrap()
        .contains("expect state open == not old"));
}

#[test]
fn string_match_default_migrates_with_the_original_subject_and_arms() {
    let canonical = r#"fn label(s: string) -> string = match s.trim() { case "a" => "else =>", case _ => "other" }
"#;
    let legacy = canonical.replace("case _", "else");
    let error = contract_syntax::parse(&legacy).unwrap_err();
    assert_eq!(error.id, "syntax-match-default");
    let start = (error.span.col - 1) as usize;
    assert_eq!(&legacy[start..(error.span.end_col - 1) as usize], "else");
    assert_eq!(migrate(&legacy).unwrap(), canonical);
    assert_eq!(migrate(canonical).unwrap(), canonical);

    let old_function = legacy.replace(") -> string", "): string");
    let converted = migrate(&old_function).unwrap();
    assert!(contract_syntax::fmt::semantic_eq(
        contract_syntax::parse(canonical).unwrap(),
        contract_syntax::parse(&converted).unwrap(),
    ));
    assert!(migrate(&legacy.replace("else => \"other\"", "else => )")).is_err());
}

#[test]
fn press_migration_keeps_continued_attributes_on_the_element() {
    for (name, value) in [
        ("color", "\"#111\""),
        ("padding", "8"),
        ("padding", "(true ?\n            8 : 12)"),
    ] {
        let base = format!("{name}={value}");
        let paint = "-exact-press-background-color=\"#eee\"";
        for rows in [
            format!("{base}\n          {paint}"),
            format!("{paint}\n          {base}"),
        ] {
            let before = format!(
                r##"component App
  state n = 0
  action up()
    n = n + 1
  view
    column
      row press=up
          {rows}
        text "Go"
"##
            );
            let after = migrate(&before).unwrap();
            let file = contract_syntax::parse(&after).unwrap();
            let contract_syntax::Node::Element { children, .. } = &file.components[0].view[0]
            else {
                panic!("{after}");
            };
            let contract_syntax::Node::Element {
                attrs, children, ..
            } = &children[0]
            else {
                panic!("{after}");
            };
            // The part stands where the retired row did.
            let want = if rows.starts_with(&base) {
                ["press", name, ":active background-color"]
            } else {
                ["press", ":active background-color", name]
            };
            assert_eq!(
                attrs.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(),
                want,
                "{after}"
            );
            assert_eq!(children.len(), 1, "{after}");
            assert_eq!(migrate(&after).unwrap(), after);
        }
    }
}

#[test]
fn press_paints_move_into_one_active_block_without_rewriting_literals() {
    let before = r##"// -exact-press-color is mentioned here.
style Card
  -exact-press-color = "#ffffff" padding=8
  :active
    opacity = 0.8
component App
  state on = false
  view
    column -exact-press-background-color=(on ? "#111111" : none) testId="paint"
      -exact-press-color="#222222" // Keep this comment.
      text "-exact-press-color is text"
"##;
    let after = migrate(before).unwrap();
    assert_eq!(
        after,
        r##"// -exact-press-color is mentioned here.
style Card
  padding=8
  :active
    color = "#ffffff"
    opacity = 0.8
component App
  state on = false
  view
    column
      :active
        background-color=(on ? "#111111" : none)
        color="#222222"
      testId="paint"
      // Keep this comment.
      text "-exact-press-color is text"
"##
    );
    assert_eq!(migrate(&after).unwrap(), after);
}

#[test]
fn press_migration_preserves_multiline_values_and_other_repairs() {
    let before = r##"component App
  state text = " x "
  view
    column -exact-press-color=(true ?
      trim(text) : "#111111")
      text text
"##;
    let after = migrate(before).unwrap();
    assert!(after.contains(":active\n"), "{after}");
    assert!(
        after.contains("color=(true ?\n      (text).trim() : \"#111111\")"),
        "{after}"
    );
    assert_eq!(migrate(&after).unwrap(), after);
}

#[test]
fn press_migration_refuses_conflicts_and_unsupported_targets() {
    for before in [
        "component App\n  view\n    column -exact-press-color=\"#ff0000\"\n      :active\n        color=\"#ffffff\"\n      text \"x\"\n",
        "component App\n  view\n    select appearance=\"auto\" -exact-press-color=\"#ff0000\"\n      option \"x\"\n",
        "component App\n  view\n    text\n      text \"x\" -exact-press-color=\"#ff0000\"\n",
    ] {
        assert!(migrate(before).is_err(), "{before}");
    }
}

#[test]
fn press_migration_keeps_native_buttons_native() {
    let before = "component App\n  view\n    button appearance=\"auto\" -exact-press-color=\"#ff0000\"\n      text \"Go\"\n";
    let after = migrate(before).unwrap();
    assert!(after.contains("button appearance=\"auto\""), "{after}");
    assert!(
        after.contains(":active\n        color=\"#ff0000\""),
        "{after}"
    );
    assert_eq!(migrate(&after).unwrap(), after);
}

#[test]
fn press_migration_keeps_indentation_positionals_and_line_endings() {
    for before in [
        "component App\n    view\n        text -exact-press-color=\"red\" \"title\"\n            testId=\"title\"\n",
        "component App\r\n  view\r\n    column -exact-press-background-color=\"red\"\r\n      text \"héllo\"\r\n",
        "component App\n  view\n    column -exact-press-background-color=\"red\"",
    ] {
        let after = migrate(before).unwrap();
        assert!(after.contains(":active"), "{after}");
        assert!(!after.contains("-exact-press-"), "{after}");
        if before.contains("\r\n") { assert!(!after.replace("\r\n", "").contains('\n'), "{after:?}"); }
        assert_eq!(migrate(&after).unwrap(), after);
    }
}

#[test]
fn press_rows_already_in_an_active_part_are_renamed_in_place() {
    let before = r##"style Card
  padding=8
  :active
    opacity = 0.8
    -exact-press-color = "#222222"
component App
  view
    column class=Card
      button testId="go"
        :active
          background-color="#eeeeee"
          -exact-press-scale=(true ? 0.9 : 1)
          -exact-press-color="#111111"
        text "Go"
"##;
    let after = migrate(before).unwrap();
    assert_eq!(
        after,
        r##"style Card
  padding=8
  :active
    opacity = 0.8
    color = "#222222"
component App
  view
    column class=Card
      button testId="go"
        :active
          background-color="#eeeeee"
          scale=(true ? 0.9 : 1)
          color="#111111"
        text "Go"
"##
    );
    assert_eq!(migrate(&after).unwrap(), after);
    // A renamed row that would say a paint twice is refused, the source kept.
    for twice in [
        "component App\n  view\n    button\n      :active\n        scale=0.9\n        -exact-press-scale=0.8\n      text \"x\"\n",
        "component App\n  view\n    button -exact-press-scale=0.9\n      :active\n        -exact-press-scale=0.8\n      text \"x\"\n",
    ] {
        assert!(migrate(twice).is_err(), "{twice}");
    }
}

/// The part stands where the first retired row did: what followed it on its
/// line continues below the part, and a later line of rows deeper than the
/// part starts at its depth, so none is read as the part's.
#[test]
fn press_rows_move_into_a_part_where_the_first_stood() {
    for (before, after) in [
        (
            "component App\n  view\n    button testId=\"a\" -exact-press-scale=0.8 width=200 -exact-press-color=\"#fff\" height=80\n      text \"x\"\n",
            "component App\n  view\n    button testId=\"a\"\n      :active\n        scale=0.8\n        color=\"#fff\"\n      width=200 height=80\n      text \"x\"\n",
        ),
        (
            "component App\n  view\n    button testId=\"a\" -exact-press-scale=0.8 -exact-press-color=\"#fff\" width=200\n      text \"x\"\n",
            "component App\n  view\n    button testId=\"a\"\n      :active\n        scale=0.8\n        color=\"#fff\"\n      width=200\n      text \"x\"\n",
        ),
        (
            "component App\n  view\n    button testId=\"a\" -exact-press-scale=0.8\n        width=200\n        -exact-press-color=\"#fff\" height=80\n      text \"x\"\n",
            "component App\n  view\n    button testId=\"a\"\n      :active\n        scale=0.8\n        color=\"#fff\"\n      width=200\n      height=80\n      text \"x\"\n",
        ),
        (
            "component App\n  view\n    button testId=\"a\"\n        -exact-press-scale=0.8\n        width=200\n      text \"x\"\n",
            "component App\n  view\n    button testId=\"a\"\n      :active\n        scale=0.8\n      width=200\n      text \"x\"\n",
        ),
        (
            "style Card\n  -exact-press-color = \"#fff\" padding=8\ncomponent App\n  view\n    column class=Card\n      text \"x\"\n",
            "style Card\n  :active\n    color = \"#fff\"\n  padding=8\ncomponent App\n  view\n    column class=Card\n      text \"x\"\n",
        ),
    ] {
        let got = migrate(before).unwrap_or_else(|e| panic!("{before}: {e:?}"));
        assert_eq!(got, after, "{before}");
        assert_eq!(migrate(&got).unwrap(), got);
    }
}

/// A retired `-exact-press-scale` was a factor over the owner's own `scale`;
/// `:active`'s `scale` is the scale held, so over a resting scale other than
/// 1 the part holds their product. A rest the file does not state refuses
/// the migration, naming why, and writes nothing.
#[test]
fn a_press_factor_becomes_the_scale_it_held() {
    let node = |rows: &str| {
        format!("component App\n  state on = true\n  view\n    button testId=\"a\"{rows}\n      text \"x\"\n")
    };
    for (rows, held) in [
        (" -exact-press-scale=0.8", "scale=0.8"),
        (" -exact-press-scale=(on ? 0.5 : 1)", "scale=(on ? 0.5 : 1)"),
        (" scale=1 -exact-press-scale=0.8", "scale=0.8"),
        (" scale=2 -exact-press-scale=0.5", "scale=1"),
        (
            " scale=3 -exact-press-scale=0.1",
            "scale=0.30000000000000004",
        ),
        (" -exact-press-scale=0.5 scale=2", "scale=1"),
        (
            " scale=2\n      :active\n        -exact-press-scale=0.4",
            "scale=0.8",
        ),
    ] {
        let after = migrate(&node(rows)).unwrap_or_else(|e| panic!("{rows}: {e:?}"));
        assert!(
            after.contains(&format!(":active\n        {held}\n")),
            "{rows}: {after}"
        );
        assert!(!after.contains("-exact-press-"), "{after}");
    }
    // Round-trip digits: a product far under 1e-12 is written, not 0.
    let tiny = migrate(&node(" scale=0.000001 -exact-press-scale=0.0000001")).unwrap();
    let held = tiny
        .split(":active\n        scale=")
        .nth(1)
        .unwrap()
        .lines()
        .next()
        .unwrap();
    let held: f64 = held.parse().unwrap_or_else(|e| panic!("{held}: {e}"));
    assert!(held > 0.0 && (held / 1e-13 - 1.0).abs() < 1e-12, "{tiny}");
    for (before, why) in [
        (node(" scale=(on ? 2 : 1) -exact-press-scale=0.5"), "its own `scale` is computed"),
        (node(" scale=2 -exact-press-scale=(on ? 0.5 : 1)"), "the factor is computed"),
        (node(" scale=0 -exact-press-scale=0.5"), "rests at a `scale` of 0"),
        (
            format!("style Big\n  scale = 2\n{}", node(" class=Big -exact-press-scale=0.5")),
            "its class `Big` writes `scale`",
        ),
        (node(" class=Elsewhere -exact-press-scale=0.5"), "not declared in this file"),
        (
            format!("style Big\n  padding = 2\n{}", node(" class=(on ? Big : Other) -exact-press-scale=0.5")),
            "its class `Other` is not declared",
        ),
        // A style's: a node in another file may name it over its own
        // `scale`, which this file does not show, stated base or none.
        (
            "style Pressy\n  -exact-press-scale = 0.5\n".to_string(),
            "may name the style `Pressy`",
        ),
        (
            "style Pressy\n  scale = 2\n  -exact-press-scale = 0.5\n".to_string(),
            "may name the style `Pressy`",
        ),
        (
            "style Pressy\n  :active\n    -exact-press-scale = 0.5\ncomponent App\n  view\n    button class=Pressy\n      text \"x\"\n".to_string(),
            "may name the style `Pressy`",
        ),
        (node(" scale=1e-200 -exact-press-scale=1e-200"), "is not a positive number"),
        (node(" scale=2\n      :active\n        -exact-press-scale=(on ? 0.5 : 1)"), "the factor is computed"),
    ] {
        let Err(errors) = migrate(&before) else {
            panic!("{before} migrated");
        };
        assert!(errors.iter().any(|e| e.message.contains(why)), "{before}: {errors:?}");
    }
}

/// Two retired rows side by side share the blank between them: they leave
/// as one run, at a line's end, at the end of a file without a newline, and
/// into an `:active` part the owner already has, no line joined.
#[test]
fn adjacent_press_rows_leave_as_one_run() {
    let rows = "-exact-press-color=\"red\" -exact-press-scale=0.5";
    let head = "component App\n  view\n    button testId=\"a\"";
    for (before, after) in [
        (
            format!("{head} {rows}\n      :active\n        opacity=0.5\n      text \"x\"\n"),
            format!("{head}\n      :active\n        color=\"red\"\n        scale=0.5\n        opacity=0.5\n      text \"x\"\n"),
        ),
        (
            format!("{head}\n      :active\n        opacity=0.5\n      {rows}"),
            format!("{head}\n      :active\n        color=\"red\"\n        scale=0.5\n        opacity=0.5\n"),
        ),
        (
            format!("{head} {rows}"),
            format!("{head}\n      :active\n        color=\"red\"\n        scale=0.5\n"),
        ),
        (
            format!("{head} -exact-press-background-color=\"blue\" width=10\n      {rows}"),
            format!("{head}\n      :active\n        background-color=\"blue\"\n        color=\"red\"\n        scale=0.5\n      width=10\n"),
        ),
        (
            format!("{head} \"label\" {rows}"),
            format!("{head} \"label\"\n      :active\n        color=\"red\"\n        scale=0.5\n"),
        ),
    ] {
        let got = migrate(&before).unwrap_or_else(|e| panic!("{before}: {e:?}"));
        assert_eq!(got, after, "{before}");
        assert_eq!(migrate(&got).unwrap(), got);
    }
}

/// The part's rows keep a state's block whole: a `:hover` written below the
/// owner's line keeps its rows under it.
#[test]
fn a_state_block_keeps_its_rows_when_a_press_moves() {
    let before = "component App\n  view\n    button appearance=\"none\" -exact-press-scale=0.5\n      :hover\n        scale=3\n      text \"x\"\n";
    let after = migrate(before).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(
        after,
        "component App\n  view\n    button appearance=\"none\"\n      :active\n        scale=0.5\n      :hover\n        scale=3\n      text \"x\"\n"
    );
    assert_eq!(migrate(&after).unwrap(), after);
}

#[test]
fn scroll_attributes_migrate_as_expressions() {
    let src = "component App\n  view\n    scroll width=(true or not false ? \"100%\" : \"10px\")\n      text \"or not\"\n";
    let slate = migrate(src).unwrap();
    assert!(slate.contains("true || !false") && slate.contains("\"or not\""));
    assert_eq!(migrate(&slate).unwrap(), slate);
}

#[test]
fn migration_keeps_safe_area_captures_on_their_declaring_boxes() {
    let source = r#"component App
  view
    main testId="app" --window-top="var(--exact-safe-area-inset-top, 0px)"
      column position="absolute"
        --map-top="var(--exact-safe-area-inset-top, 0px)" --map-left="var(--exact-safe-area-inset-left, 0px)"
        text "Map" padding-top="var(--map-top)"
"#;
    let slate = migrate(source).unwrap();
    let file = contract_syntax::parse(&slate).unwrap();
    let contract_syntax::Node::Element {
        attrs, children, ..
    } = &file.components[0].view[0]
    else {
        panic!("{slate}");
    };
    assert_eq!(attrs[1].name, "--window-top");
    let contract_syntax::Node::Element {
        attrs, children, ..
    } = &children[0]
    else {
        panic!("{slate}");
    };
    assert_eq!(attrs[1].name, "--map-top");
    assert_eq!(attrs[2].name, "--map-left");
    assert_eq!(children.len(), 1);
    assert_eq!(migrate(&slate).unwrap(), slate);
    for expression in ["x--", "--x", "--x == 1"] {
        assert!(contract_syntax::parse(&format!(
            "component App:\n  state x = 1\n  view:\n    text ({expression})\n"
        ))
        .is_err());
    }
}

#[test]
fn list_projection_migrates_once_and_keeps_other_owners() {
    let before = r#"component App:
  view:
    main viewport-fit="cover":
      list id="pages" appearance="auto" listStyle="inset-grouped" keyboardDismissMode="interactive":
        section:
          row:
            text "appearance=auto"
      if true:
        list appearance="auto":
          section:
            row:
              text "Info"
      list appearance="none" testId="favorites":
        button "Add" appearance="auto"
      // list appearance="auto"
      list listStyle="plain" appearance="auto":
        section:
          row:
            text "Search"
"#;
    let expected = before
        .replace(r#"appearance="auto" listStyle="#, "listStyle=")
        .replace(
            r#"list appearance="auto":"#,
            r#"list listStyle="inset-grouped":"#,
        )
        .replace(r#"list appearance="none""#, r#"list listStyle="none""#)
        .replace(
            r#"listStyle="plain" appearance="auto""#,
            r#"listStyle="plain""#,
        );
    let after = migrate(before).unwrap();
    assert_eq!(after, expected);
    assert_eq!(migrate(&after).unwrap(), after);
}

#[test]
fn list_projection_does_not_guess_conflicting_or_dynamic_choices() {
    for attrs in [
        r#"appearance=choice"#,
        "appearance=`auto` listStyle=\"plain\"",
        "appearance=`none`",
        r#"appearance="none" listStyle="plain""#,
        r#"appearance="auto" listStyle="none""#,
        r#"appearance="auto" listStyle=choice"#,
        r#"appearance="auto" class=Cards"#,
        r#"appearance="auto" listStyle="sidebar""#,
    ] {
        let source = format!("component App:\n  view:\n    list {attrs}\n");
        assert_eq!(migrate(&source).unwrap(), source);
    }
}

#[test]
fn list_projection_preserves_continuations_and_trivia() {
    for attrs in [
        "id=\"café\" appearance=(\"auto\") listStyle=\"plain\"",
        "id=\"café\"\n        appearance=\"auto\"\n        listStyle=\"plain\"",
        "id=\"café\" listStyle=\"plain\"\n        appearance=\"auto\"",
        "id=\"café\" listStyle=\"plain\" appearance=\"auto\" // keep",
    ] {
        let before = format!("component App\n  view\n    list {attrs}\n      section\n        row\n          text \"Info\"\n").replace('\n', "\r\n");
        let after = migrate(&before).unwrap();
        assert!(!after.contains("appearance="), "{after}");
        assert!(after.contains("listStyle=\"plain\"") && after.contains("café"));
        assert_eq!(after.contains("// keep"), before.contains("// keep"));
        assert_eq!(migrate(&after).unwrap(), after);
    }
}

#[test]
fn list_projection_keeps_argument_separators_valid() {
    for args in [
        r#"appearance="auto", listStyle="plain""#,
        r#"listStyle="plain", appearance="auto""#,
        r#"listStyle="plain", appearance="auto", height=240"#,
    ] {
        let source = format!("component App:\n  view:\n    list({args}):\n      section:\n        row:\n          text \"Info\"\n");
        let output = migrate(&source).unwrap();
        let want = if args.contains("height") {
            r#"listStyle="plain", height=240"#
        } else {
            r#"listStyle="plain""#
        };
        assert_eq!(output, source.replace(args, want));
    }
}

#[test]
fn list_projection_keeps_grouping_and_comments() {
    for (source, expected) in [
        ("appearance=((\"auto\"))", "listStyle=((\"inset-grouped\"))"),
        (
            "appearance=( // keep\n      \"none\")",
            "listStyle=( // keep\n      \"none\")",
        ),
    ] {
        let before = format!("component App:\n  view:\n    list {source}\n");
        let after = migrate(&before).unwrap();
        assert_eq!(after, before.replace(source, expected));
        assert_eq!(migrate(&after).unwrap(), after);
    }
}

#[test]
fn list_projection_keeps_comments_next_to_commas() {
    for args in [
        "appearance=\"auto\" // keep\n      , listStyle=\"plain\"",
        "listStyle=\"plain\", // keep\n      appearance=\"auto\"",
        "appearance=( // keep\n        \"auto\"), listStyle=\"plain\"",
    ] {
        let before = format!("component App:\n  view:\n    list({args}):\n      section:\n        row:\n          text \"Info\"\n");
        let after = migrate(&before).unwrap();
        assert!(after.contains("// keep") && after.contains("listStyle=\"plain\""));
        assert!(!after.contains("appearance") && !after.contains(','));
        assert_eq!(migrate(&after).unwrap(), after);
    }
}

#[test]
fn list_projection_leaves_template_and_press_edits_separate() {
    let source = "component App\n  view\n    list listStyle=\"plain\" appearance=`auto` -exact-press-color=\"red\"\n";
    let after = migrate(source).unwrap();
    assert!(
        after.contains("appearance=`auto`\n      :active\n        color=\"red\""),
        "{after}"
    );
    assert_eq!(migrate(&after).unwrap(), after);
}

#[test]
fn list_projection_keeps_the_colon_on_the_list() {
    for attrs in [
        "listStyle=\"plain\" appearance=( // keep\n      \"auto\")",
        "appearance=( // keep\n      \"auto\") listStyle=\"plain\"",
    ] {
        let source = format!("component App:\n  view:\n    list {attrs}:\n      section:\n        row:\n          text \"Info\"\n");
        let after = migrate(&source).unwrap();
        assert!(after.contains("// keep") && after.contains("listStyle=\"plain\":"));
        assert!(!after.contains("appearance"));
        assert_eq!(migrate(&after).unwrap(), after);
    }
}

#[test]
fn list_projection_handles_a_final_attribute_without_a_newline() {
    let src = "component App:\n  view:\n    list listStyle=\"plain\" appearance=\"auto\"";
    assert_eq!(
        migrate(src).unwrap(),
        src.trim_end_matches(" appearance=\"auto\"")
    );
}

#[test]
fn migration_refusals_locate_the_authored_expressions() {
    let source = "// original\r\nshape Meal\r\n  label: string\r\n\r\ncomponent First\r\n  view\r\n    text \"été\" color=(1 + )\r\n\r\ncomponent Second\r\n  view\r\n    text \"été\" color=(1 + )\r\n";
    let errors = migrate(source).unwrap_err();
    let positions: Vec<_> = errors
        .iter()
        .map(|e| (e.id, e.span.line, e.span.col, e.span.end_col))
        .collect();
    let col = (source.lines().nth(6).unwrap().find(')').unwrap() + 1) as u32;
    assert_eq!(
        positions,
        [
            ("syntax-expected-expression", 7, col, col + 1),
            ("syntax-expected-expression", 11, col, col + 1)
        ]
    );

    let source = "shape Item\n  id: string\ncomponent App\n  state on = true\n  derive invalid = not on and )\n";
    let error = migrate(source).unwrap_err().remove(0);
    let col = (source.lines().last().unwrap().find(')').unwrap() + 1) as u32;
    assert_eq!(
        (error.span.line, error.span.col, error.span.end_col),
        (5, col, col + 1)
    );
}

#[test]
fn migrated_shape_fields_and_enum_variants_keep_their_source_ranges() {
    for (source, token) in [
        (
            "shape Meal\n  name: string\n  cost: [wrong]\n  served: bool\n",
            "[",
        ),
        ("enum Course\n  Starter\n  Main(!)\n  Dessert\n", "!"),
        (
            "enum Course // menu\n  Starter\n  Main(!)\n  Dessert\n",
            "!",
        ),
    ] {
        let error = migrate(source).unwrap_err().remove(0);
        let col = (source.lines().nth(2).unwrap().find(token).unwrap() + 1) as u32;
        assert_eq!(
            (error.span.line, error.span.col, error.span.end_col),
            (3, col, col + 1),
            "{error}"
        );
    }
}

#[test]
fn press_migration_refuses_the_conflicting_paint_in_the_authored_file() {
    let body = "component App\n  view\n    column opacity=length([1]) -exact-press-color=\"red\"\n      :active\n        color=\"blue\"\n      text \"x\"\n";
    for prefix in ["", "shape Meal\n  title: string\n"] {
        let source = format!("{prefix}{body}");
        let error = migrate(&source).unwrap_err().remove(0);
        assert_eq!(error.id, "syntax-migrate-press");
        let row = prefix.lines().count() + 2;
        let col = source.lines().nth(row).unwrap().find("-exact").unwrap() as u32 + 1;
        assert_eq!((error.span.line, error.span.col), (row as u32 + 1, col));
    }
}
