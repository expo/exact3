//! End-to-end execution tests for Contract vNext Slice 1 (`LLP 1216.000` D1, D3, D5, F1, F3, F4):
//! Option A′ `tag(attrs...)`, component header params with defaults + shorthand, `T?` with
//! implicit `T -> T?` lifting, `?.`, `??`, `if let`, unified brace-free `match` (option, enum,
//! scalar, `|`, `if` guards, `_`, `empty`), multiline `"""..."""` strings & templates, grouped
//! `use { ... }` & namespace `use "..." as Alias`, CST round-trip, `fmt`, and `migrate_vnext`.

use exact_kernel::{Kernel, PropId, PropValue, ViewId};
use exact_plan::Plan;
use exact_runner::{DataError, DataSource, Event, Runner, Value};
use std::collections::BTreeMap;

struct EmptyData;
impl DataSource for EmptyData {
    fn query(&mut self, source: &str, _args: &[Value]) -> Result<Value, DataError> {
        Err(DataError::Unavailable(source.into()))
    }
}

fn compile_source(src: &str) -> Plan {
    let file = contract_syntax::parse(src).expect("parse vNext source");
    let checked =
        contract_types::check(&file, contract_lower::tags::style).expect("typecheck vNext source");
    let analysis = contract_analyze::check(&checked).expect("analyze vNext source");
    contract_lower::lower(&checked, &analysis, None).expect("lower vNext source")
}

fn boot(plan: Plan) -> Runner<EmptyData> {
    Runner::boot(
        plan,
        EmptyData,
        Kernel::with_monospace(),
        Default::default(),
        "/",
    )
    .expect("boot runner")
}

fn texts_by_testid(runner: &Runner<EmptyData>) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    fn walk(runner: &Runner<EmptyData>, view: ViewId, out: &mut BTreeMap<String, String>) {
        let Some(node) = runner.kernel().node(view) else {
            return;
        };
        if let Some(PropValue::Str(id)) = node.props.get(PropId::TestId) {
            let label = if let Some(PropValue::Str(t)) = node.props.get(PropId::Text) {
                t.to_string()
            } else {
                node.children()
                    .iter()
                    .filter_map(|&cid| {
                        let c = runner.kernel().node(cid)?;
                        match c.props.get(PropId::Text) {
                            Some(PropValue::Str(s)) => Some(s.to_string()),
                            _ => None,
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("")
            };
            out.insert(id.to_string(), label);
        }
        for child in node.children() {
            walk(runner, child, out);
        }
    }
    for root in runner.roots() {
        walk(runner, root, &mut out);
    }
    out
}

fn find_testid(runner: &Runner<EmptyData>, target: &str) -> ViewId {
    fn walk(runner: &Runner<EmptyData>, view: ViewId, target: &str) -> Option<ViewId> {
        let node = runner.kernel().node(view)?;
        if let Some(PropValue::Str(s)) = node.props.get(PropId::TestId) {
            if s.as_str() == target {
                return Some(view);
            }
        }
        for child in node.children() {
            if let Some(found) = walk(runner, child, target) {
                return Some(found);
            }
        }
        None
    }
    runner
        .roots()
        .into_iter()
        .find_map(|r| walk(runner, r, target))
        .unwrap_or_else(|| panic!("missing testId `{target}`"))
}

#[test]
fn option_a_prime_syntax_defaults_shorthand_optional_ops_and_unified_match_run_end_to_end() {
    let src = r#"
shape Profile
  name: string
  bio: string?

shape User
  profile: Profile
  nickname: string?

enum LoadState
  Idle
  Loading
  Ready(count: number, label: string)
  Failed(reason: string)

fn describe(code: number, pinned: bool): string =
  let prefix = pinned ? "[PIN] " : ""
  match code
    0 => `${prefix}none`
    1 | 2 => `${prefix}few`
    -1 => `${prefix}error`
    _ => `${prefix}many`

component App
  state draft: string? = none
  state user: User? = some(User(profile=Profile(name="Ada", bio=none), nickname=none))
  state load: LoadState = LoadState.Ready(3, "ok")
  state status: string = "draft"
  state pinned: bool = true

  derive title = draft ?? user?.nickname ?? user?.profile.name ?? "Anonymous"
  derive bioText = user?.profile.bio ?? "No bio"
  derive badgeText = describe(2, pinned)
  derive loadSummary = match load
    Idle | Loading => "busy"
    Ready(n, lbl) if n > 0 => `${lbl}:${n}`
    _ => "other"
  derive noteDoc = """
    line one
      indented
    line two
  """

  action setDraft(next: string)
    // Implicit T -> T? lifting on assignment.
    draft = next
    match status
      "draft" | "new" =>
        status = "published"
      _ =>
        status = "archived"

  action clearDraft
    draft = none
    if let u = user
      load = LoadState.Failed(u.profile.name)

  action bump
    match load
      Ready(n, lbl) =>
        load = LoadState.Ready(n + 1, lbl)
      Failed(_) =>
        load = LoadState.Idle
      _ =>
        pinned = !pinned

  view
    column(gap=8, padding=16)
      Badge(title=title, testId="title-badge")
      Badge(title=bioText, size=12, testId="bio-badge")
      text(badgeText, testId="fn-match")
      text(loadSummary, testId="enum-match")
      text(noteDoc, testId="multiline")
      if let d = draft
        text(d, testId="draft-live")
      else
        empty
      match status
        "draft" => text("STATE:draft", testId="status-view")
        "published" => text("STATE:published", testId="status-view")
        _ => empty
      match load
        Ready(n, lbl) => text(`VIEW:${lbl}:${n}`, testId="enum-view")
        Failed(r) => text(`ERR:${r}`, testId="enum-view")
        _ => empty
      button(
        "Apply",
        press=setDraft("Custom"),
        testId="apply-btn",
      )
      button("Bump", press=bump, testId="bump-btn")
      button("Clear", press=clearDraft, testId="clear-btn")
      link("Docs", href="https://exact.example/docs", testId="docs-link")

component Badge(title: string, size: number = 14, testId: string = "badge")
  view
    text(title, font-size=size, testId)
"#;

    // 1. Lossless CST round-trip holds byte-for-byte.
    let cst = contract_syntax::cst::parse_cst(src);
    assert_eq!(cst.text(), src);

    // 2. Compile to Plan and boot on Rust VM.
    let plan = compile_source(src);
    let mut runner = boot(plan);

    let map = texts_by_testid(&runner);
    assert_eq!(map["title-badge"], "Ada");
    assert_eq!(map["bio-badge"], "No bio");
    assert_eq!(map["fn-match"], "[PIN] few");
    assert_eq!(map["enum-match"], "ok:3");
    assert_eq!(map["multiline"], "line one\n  indented\nline two");
    assert!(!map.contains_key("draft-live"), "`empty` renders no node");
    assert_eq!(map["status-view"], "STATE:draft");
    assert_eq!(map["enum-view"], "VIEW:ok:3");
    assert_eq!(map["docs-link"], "Docs");

    // 3. Tap Apply: tests implicit `T -> T?` lift + scalar action `match` + `if let` view + view scalar `match`.
    let apply_id = find_testid(&runner, "apply-btn");
    runner.dispatch(apply_id, Event::Press).expect("apply");
    let map = texts_by_testid(&runner);
    assert_eq!(map["title-badge"], "Custom");
    assert_eq!(map["draft-live"], "Custom");
    assert_eq!(map["status-view"], "STATE:published");

    // 4. Tap Bump: tests enum action `match` with payload bindings + view enum `match`.
    let bump_id = find_testid(&runner, "bump-btn");
    runner.dispatch(bump_id, Event::Press).expect("bump");
    let map = texts_by_testid(&runner);
    assert_eq!(map["enum-match"], "ok:4");
    assert_eq!(map["enum-view"], "VIEW:ok:4");

    // 5. Tap Clear: tests `if let` in action + enum transition + `draft = none`.
    let clear_id = find_testid(&runner, "clear-btn");
    runner.dispatch(clear_id, Event::Press).expect("clear");
    let map = texts_by_testid(&runner);
    assert_eq!(map["title-badge"], "Ada");
    assert!(!map.contains_key("draft-live"));
    assert_eq!(map["enum-match"], "other");
    assert_eq!(map["enum-view"], "ERR:Ada");
}

#[test]
fn match_inside_brackets_and_wildcard_imports_and_implicit_unwrap_are_refused() {
    // Indented match inside (...) is refused with fix-it.
    let err = contract_syntax::parse(
        "component A\n  state x = 1\n  view\n    text(match x\n      1 => \"a\"\n      _ => \"b\"\n    )\n",
    )
    .unwrap_err();
    assert_eq!(err.id, "syntax-match-in-brackets", "{err}");

    // Wildcard import is refused.
    let err = contract_syntax::parse(
        "use * from \"./a.contract\"\ncomponent A\n  view\n    text(\"x\")\n",
    )
    .unwrap_err();
    assert_eq!(err.id, "syntax-no-wildcard-import", "{err}");

    // Implicit unwrap T? -> T is still refused by the typechecker.
    let file = contract_syntax::parse(
        "component A\n  state x: string? = none\n  state y: string = \"hi\"\n  action bad\n    y = x\n  view\n    text(y)\n",
    )
    .unwrap();
    let err = contract_types::check(&file, contract_lower::tags::style)
        .err()
        .expect("implicit T? -> T unwrap must be refused");
    assert_eq!(err.id, "type-assign", "{err}");
}

#[test]
fn grouped_multiline_use_and_namespace_use_compile_and_run() {
    let dir = std::env::temp_dir().join(format!("exact3-vnext-ns-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("shapes.contract"),
        r#"
shape Item
  title: string

fn labelOf(item: Item): string = `Item: ${item.title}`

component ItemView(item: Item, testId: string)
  view
    text(labelOf(item), testId)
"#,
    )
    .unwrap();
    let root = dir.join("app.contract");
    std::fs::write(
        &root,
        r#"
use {
  Item,
  labelOf,
} from "./shapes.contract"
use "./shapes.contract" as Shapes

component App
  state item = Shapes.Item(title="Mug")
  derive viaGrouped = labelOf(item)
  derive viaNamespace = Shapes.labelOf(item)
  view
    column(gap=4)
      text(viaGrouped, testId="grouped")
      text(viaNamespace, testId="ns")
      Shapes.ItemView(item=item, testId="comp")
"#,
    )
    .unwrap();

    let (file, _) = contract::load_program(&root).expect("load multi-file vNext uses");
    let checked = contract_types::check(&file, contract_lower::tags::style).expect("typecheck");
    let analysis = contract_analyze::check(&checked).expect("analyze");
    let plan = contract_lower::lower(&checked, &analysis, Some(&dir)).expect("lower");
    let runner = boot(plan);
    let map = texts_by_testid(&runner);
    assert_eq!(map["grouped"], "Item: Mug");
    assert_eq!(map["ns"], "Item: Mug");
    assert_eq!(map["comp"], "Item: Mug");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn migrate_vnext_rewrites_legacy_syntax_preserving_comments() {
    let legacy = "\
// Keep this comment
component Legacy
  state x: option<string> = none
  state on = true
  derive ready = on and not false
  view
    column gap=8
      text \"Title\" role=\"heading\" aria-level=2
      match x
        case some(v)
          text v
        case none
          text \"Empty\"
      button \"Go\" press=noop autofocus
  action noop
    on = not on
";
    let migrated = contract_syntax::migrate::migrate_vnext(legacy).expect("migrate_vnext");
    assert!(migrated.contains("// Keep this comment"), "{migrated}");
    assert!(migrated.contains("state x: string? = none"), "{migrated}");
    assert!(migrated.contains("on && !false"), "{migrated}");
    assert!(migrated.contains("h2(\"Title\")"), "{migrated}");
    assert!(migrated.contains("column(gap=8)"), "{migrated}");
    assert!(migrated.contains("some(v) =>"), "{migrated}");
    assert!(migrated.contains("none =>"), "{migrated}");
    assert!(
        migrated.contains("button(\"Go\", press=noop, autofocus=true)"),
        "{migrated}"
    );
    // Migrated output passes strict Exact 3 P17 parsing AND compiles end-to-end!
    contract_syntax::parse_strict(&migrated)
        .unwrap_or_else(|e| panic!("migrated output failed strict P17 parse: {e}\n{migrated}"));
    let _plan = compile_source(&migrated);
}

#[test]
fn w1_strict_p17_cutover_refuses_every_legacy_spelling_in_app_and_strict_mode() {
    let cases: &[(&str, &str)] = &[
        (
            "syntax-legacy-bool",
            "app BoolApp\n  state a = true\n  derive b = a and true\n  view\n    text(`${b}`)\n",
        ),
        (
            "syntax-legacy-bool",
            "app BoolOrApp\n  state a = true\n  derive b = a or false\n  view\n    text(`${b}`)\n",
        ),
        (
            "syntax-legacy-bool",
            "app BoolNotApp\n  state a = true\n  derive b = not a\n  view\n    text(`${b}`)\n",
        ),
        (
            "syntax-legacy-option",
            "app OptApp\n  state x: option<string> = none\n  view\n    text(x ?? \"\")\n",
        ),
        (
            "syntax-legacy-match",
            "app MatchBraceApp\n  state x: string? = none\n  derive y = match x { case some(v) => v, case none => \"\" }\n  view\n    text(y)\n",
        ),
        (
            "syntax-legacy-match",
            "app MatchCaseViewApp\n  state x: string? = none\n  view\n    match x\n      case some(v)\n        text(v)\n      case none\n        text(\"empty\")\n",
        ),
        (
            "syntax-legacy-attrs",
            "app BareAttrsApp\n  view\n    text \"hello\" color=\"#111111\"\n",
        ),
        (
            "syntax-legacy-tool",
            "app ToolApp\n  state n = 0\n  action bump\n    n = n + 1\n  tool bump writes \"Bump\" -> bump\n  view\n    text(`${n}`)\n",
        ),
        (
            "syntax-legacy-props",
            "app PropsApp\n  props\n    label: string\n  view\n    text(label)\n",
        ),
        (
            "syntax-legacy-predicate",
            "shape Item\n  id: string\n\napp PredApp\n  mutation save as shape Item\n  derive busy = pending(save)\n  view\n    text(`${busy}`)\n",
        ),
        (
            "syntax-legacy-property",
            "always \"legacy\"\n  state count >= 0\n",
        ),
    ];

    for (expected_id, src) in cases {
        let err = if src.contains("app ") {
            contract_syntax::parse(src).unwrap_err()
        } else {
            contract_syntax::parse_strict(src).unwrap_err()
        };
        assert_eq!(
            err.id, *expected_id,
            "expected `{expected_id}` for:\n{src}\ngot: {err}"
        );
    }
}
