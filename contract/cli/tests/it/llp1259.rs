//! End-to-end compiler integration tests for LLP 1259.000–1259.004.

#[test]
fn llp1259_view_match_optional_none_and_option_predicates() {
    let src = r#"component App:
  state note: string? = some("hi")
  derive has = note.isSome()
  derive empty = note.isNone()
  view:
    column:
      text (has ? "yes" : "no")
      text (empty ? "empty" : "filled")
      match note:
        some(v):
          text v
"#;
    let plan = contract::compile(src).expect("compile optional-none match and isSome/isNone");
    assert!(!plan.nodes.is_empty());

    // Non-Option receiver on isSome() fails closed in typechecker.
    let bad = "component App:\n  state x = 1\n  derive h = x.isSome()\n  view:\n    text \"x\"\n";
    assert!(contract::compile(bad).is_err());
}

#[test]
fn llp1259_string_match_exhaustive_and_fail_closed() {
    let src = r#"component App:
  state tab = "home"
  derive title = match tab {
    case "home" => "Home",
    case "about" | "info" => "Info",
    case _ => "Other",
  }
  action next:
    match tab:
      "home":
        tab = "about"
      _:
        tab = "home"
  view:
    column:
      text title
      match tab:
        "home":
          text "Welcome"
        "about" | "info":
          text "About"
        _:
          text "Fallback"
      button "Next" press=next
"#;
    contract::compile(src).expect("compile exhaustive string match across expr, stmt, and view");

    // Missing `_` fails closed with type-match-nonexhaustive (P13).
    let non_exhaustive = r#"component App:
  state tab = "home"
  derive title = match tab {
    case "home" => "Home",
  }
  view:
    text title
"#;
    let err = contract::compile(non_exhaustive).unwrap_err();
    assert_eq!(err.id, "type-match-nonexhaustive", "{err:?}");

    // Duplicate string literal fails closed with type-match-duplicate.
    let dup = r#"component App:
  state tab = "home"
  derive title = match tab {
    case "home" => "A",
    case "home" => "B",
    case _ => "C",
  }
  view:
    text title
"#;
    let err = contract::compile(dup).unwrap_err();
    assert_eq!(err.id, "type-match-duplicate", "{err:?}");
}

#[test]
fn llp1259_scalar_text_coercion() {
    let src = r#"routes nav:
  home "/" render=build
component App:
  state count = 42
  action inc:
    count = count + 1
  view:
    column navigationKey=top(nav).id:
      h1 count
      p count
      text count
      button count press=inc
"#;
    contract::compile(src).expect("compile number on text/h1/p/button/navigationKey");

    // Non-number scalar (bool) and compound types (list) remain refused (P13).
    let bad_bool = "component App:\n  state flag = true\n  view:\n    text flag\n";
    assert_eq!(
        contract::compile(bad_bool).unwrap_err().id,
        "lower-attr-type"
    );
    let bad_list = "component App:\n  state xs = [1, 2]\n  view:\n    text xs\n";
    assert_eq!(
        contract::compile(bad_list).unwrap_err().id,
        "lower-attr-type"
    );
}

#[test]
fn llp1259_list_helpers_bounded() {
    let src = r#"component App:
  state tags: number[8] = [1, 2]
  action add(x: number):
    tags = tags.prepend(x, 8)
  action flip(x: number):
    tags = tags.toggle(x, 8)
  view:
    column:
      text tags.length
      button "Add" press=add(3)
      button "Flip" press=flip(1)
"#;
    contract::compile(src).expect("compile bounded list prepend and toggle");
}

#[test]
fn llp1259_control_bind_and_fail_closed() {
    let src = r#"component App:
  state name = ""
  state bio = ""
  state done = false
  state switched = false
  state level = 5
  state kind = "a"
  state day = "2026-12-11"
  view:
    column:
      input type="text" bind=name aria-label="Name"
      textarea bind=bio aria-label="Bio"
      input type="checkbox" bind=done aria-label="Done"
      input type="checkbox" switch bind=switched aria-label="Switch"
      input type="range" min=0 max=10 bind=level aria-label="Level"
      select bind=kind aria-label="Kind":
        option value="a" "A"
        option value="b" "B"
      input type="date" bind=day aria-label="Day"
"#;
    contract::compile(src).expect("compile bind= across admitted control types");

    // Negative fail-closed cases (P13).
    for bad in [
        // Non-control tag
        "component App:\n  state s = \"\"\n  view:\n    text \"hi\" bind=s\n",
        // Non-state target (derive)
        "component App:\n  derive d = \"hi\"\n  view:\n    input type=\"text\" bind=d aria-label=\"D\"\n",
        // Conflicting explicit value=
        "component App:\n  state s = \"\"\n  view:\n    input type=\"text\" bind=s value=s aria-label=\"S\"\n",
        // Unsupported input type="radio" / "file" / "number"
        "component App:\n  state s = \"\"\n  view:\n    input type=\"radio\" bind=s aria-label=\"R\"\n",
        "component App:\n  state s = \"\"\n  view:\n    input type=\"file\" bind=s aria-label=\"F\"\n",
        "component App:\n  state n = 0\n  view:\n    input type=\"number\" bind=n aria-label=\"N\"\n",
    ] {
        assert!(contract::compile(bad).is_err(), "must fail closed: {bad}");
    }
}

#[test]
fn llp1259_builtin_host_shapes() {
    let src = r#"component App:
  resource clock = exactTime()
  resource acct = exactAccount()
  view:
    column:
      text clock.timeZone
      text clock.utcOffset
      text acct.state
"#;
    contract::compile(src).expect("compile exactTime() and exactAccount() without as shape");

    // User-shadowed ExactTime still compiles cleanly.
    let shadowed = r#"type ExactTime = { epochAtZero: number }
component App:
  resource clock = exactTime()
  view:
    text clock.epochAtZero
"#;
    contract::compile(shadowed).expect("compile user-shadowed ExactTime");

    // Omitting `as shape` on exactViewport() and external sources remains refused (P9/P13).
    let bad_vp = "component App:\n  resource vp = exactViewport()\n  view:\n    text \"x\"\n";
    assert!(contract::compile(bad_vp).is_err());
    let bad_ext = "component App:\n  resource items = fetchItems()\n  view:\n    text \"x\"\n";
    assert!(contract::compile(bad_ext).is_err());
}
