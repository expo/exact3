use contract_syntax::migrate::migrate;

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
