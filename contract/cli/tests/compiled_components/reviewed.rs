//! Programs on which a shared body once differed from inline expansion: each must compile
//! identically, or be refused identically, on both paths (LLP 1191 S4a). Their `test`
//! blocks are replayed step by step.

pub const PROGRAMS: &[(&str, &str)] = &[
    (
        "display-uses-follow-taps",
        r#"component App
  state on = false
  action flip
    on = not on
  view
    column
      button "flip" press=flip testId="flip"
      Badge(label="a", disabled=on)
      Badge(label="b", disabled=not on)
component Badge
  props
    label: string
    disabled: bool
  derive caption = disabled ? `${label} (off)` : label
  view
    row gap=4
      if label == "a"
        text caption testId="a"
      else
        text caption testId="b"
      if disabled
        text "off"
test "flip"
  tap "flip"
  expect text "a" == "a (off)"
  tap "flip"
  tap "flip"
"#,
    ),
    (
        "class-choice-beside-compiled-uses",
        r#"style A
  gap=3
style B
  gap=4
component App
  state flag = true
  derive wide = flag
  action flip
    flag = not flag
  view
    column class=(wide ? A : B)
      button "flip" press=flip testId="flip"
      Badge(label="a")
      Badge(label="b")
component Badge
  props
    label: string
  view
    text label class=(label == "a" ? A : B)
test "flip"
  tap "flip"
  tap "flip"
"#,
    ),
    (
        "display-uses-follow-typing",
        r#"component App
  state name = "x"
  action rename(v: string)
    name = v
  view
    column
      Label(text=name)
      Label(text=`${name}!`)
      input value=name change=rename testId="name" aria-label="Name"
component Label
  props
    text: string
  view
    text text
test "typing reaches both uses"
  type "name" "yo"
"#,
    ),
    (
        "stateful-uses-reload",
        r#"component App
  view
    column
      Counter(tag="a")
      Counter(tag="b")
component Counter
  props
    tag: string
  state n = 0
  action bump
    n = n + 1
  view
    button press=bump testId=tag
      text `${tag}:${n}`
test "reload keeps the second counter"
  tap "b"
  reload
  tap "a"
"#,
    ),
    (
        "scroll-root-under-row",
        r#"component App
  view
    row height=100
      Pane()
      Pane()
component Pane
  view
    scroll
      text "body"
"#,
    ),
    (
        "scroll-root-under-unbounded-row",
        r#"component App
  view
    row
      Pane()
      Pane()
component Pane
  view
    scroll
      text "body"
"#,
    ),
    (
        "handler-capture-evaluated-at-dispatch",
        r#"component App
  state n = -1
  view
    column
      Child(values=range(n), tag="a")
      Child(values=range(n), tag="b")
component Child
  props
    values: number[]
    tag: string
  state k = 0
  action inc
    k = k + 1
  view
    button press=inc testId=tag
      text `${k}`
test "press"
  tap "a"
"#,
    ),
    (
        "unreached-declaration-uses",
        r#"component App
  view
    text "Hello"
component Unused
  view
    column
      Badge(label="a")
      Badge(label="b")
component Badge
  props
    label: string
  view
    text label
"#,
    ),
    (
        "wrap-flow-under-column",
        r#"component App
  view
    column
      Floater()
      Floater()
component Floater
  view
    view wrap-flow="both" position="absolute"
      text "x"
"#,
    ),
    (
        "wrap-flow-through-a-class",
        r#"style Float
  wrap-flow="both"
  position="absolute"
component App
  view
    column
      Floater()
      Floater()
component Floater
  view
    view
      view class=Float
        text "x"
"#,
    ),
    (
        "menu-remove-root",
        r#"component App
  view
    column
      Bar()
      Bar()
component Bar
  view
    view -exact-menu-remove="close-all"
      text "x"
"#,
    ),
    (
        "context-target-sibling",
        r#"component App
  view
    column
      Card()
      Card()
component Card
  view
    view position="absolute"
      view
        text "a"
      view contextTarget="mark"
        text "b"
    view id="mark"
      text "c"
"#,
    ),
    (
        "native-button-under-popover-child",
        r#"component App
  view
    column
      column popover="auto" id="menu"
        view
          Item()
          Item()
component Item
  view
    button appearance="auto"
      text "x"
"#,
    ),
];

/// A component whose derives alias one another `links` deep, used twice.
pub fn alias_chain(links: usize) -> String {
    let mut s =
        String::from("component App\n  view\n    column\n      Chain(x=1)\n      Chain(x=2)\n");
    s.push_str("component Chain\n  props\n    x: number\n  derive d0 = x + 1\n");
    for i in 1..links {
        s.push_str(&format!("  derive d{i} = d{}\n", i - 1));
    }
    s.push_str(&format!("  view\n    text `${{d{}}}`\n", links - 1));
    s
}

mod checks {
    use super::super::*;
    use super::{alias_chain, PROGRAMS};

    fn program(name: &str) -> &'static str {
        PROGRAMS.iter().find(|(n, _)| *n == name).unwrap().1
    }

    #[test]
    fn a_queued_choice_compiles_under_its_own_declaration() {
        // The root's class choice is queued, then a body is lowered, then the choices
        // compile: each must see its own declaration's slots and props.
        let dir = std::env::temp_dir().join(format!("compiled-choice-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("app.contract");
        let src = program("class-choice-beside-compiled-uses");
        std::fs::write(&path, src.split("\ntest ").next().unwrap()).unwrap();
        let capture = contract_lower::CaptureSites::Selection;
        let (plan, map) = contract::SourceMap::compile_path_capturing(&path, capture).unwrap();
        assert_eq!(plan.component_defs.len(), 1, "Badge is compiled once");
        assert!(map.is_some());
        let (compiled, inline) = accepted(src);
        assert!(!compiled.component_defs.is_empty() && inline.component_defs.is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_use_inside_its_own_definition_is_refused_before_indexing() {
        let src = "component App\n  view\n    column\n      Pair(a=\"x\")\n      Pair(a=\"y\")\ncomponent Pair\n  props\n    a: string\n  view\n    text a\n";
        let (mut plan, _) = accepted(src);
        assert!(plan.redecode().is_ok());
        // Hand-built cycle: the first use moves into the definition it names.
        let def_arm = plan.component_defs[0].arm;
        plan.component_uses[0].parent = None;
        plan.component_uses[0].arm = Some(def_arm);
        let err = plan.redecode().expect_err("a cyclic use must be refused");
        let said = format!("{err:?}");
        assert!(
            said.contains("\"component_uses\"") && said.contains("\"arm\""),
            "{said}"
        );
    }

    #[test]
    fn a_deep_alias_chain_stays_inline_and_renders_on_both_paths() {
        let src = alias_chain(66);
        let (compiled, inline) = accepted(&src);
        let shared = !compiled.component_defs.is_empty();
        let (a, b) = (boot(compiled).unwrap(), boot(inline).unwrap());
        for (path, runner) in [("compiled", &a), ("inline", &b)] {
            let root = runner.kernel().node(runner.roots()[0]).unwrap();
            let view = root.children()[1];
            let text = runner.kernel().node(view).unwrap().props.get(PropId::Text);
            assert!(
                matches!(text, Some(PropValue::Str(s)) if s.as_str() == "3"),
                "{path}: {text:?}"
            );
        }
        assert!(!shared, "past the call depth: inline");
        // A short chain still compiles once.
        assert!(!accepted(&alias_chain(4)).0.component_defs.is_empty());
    }

    #[test]
    fn declarations_the_entry_never_reaches_select_no_component_runtime() {
        let (compiled, inline) = accepted(program("unreached-declaration-uses"));
        assert!(compiled.component_defs.is_empty());
        assert_eq!(compiled.encode(), inline.encode());
        assert!(compiled.component_uses.is_empty());
    }

    #[test]
    fn props_used_by_static_edit_targets_keep_the_component_inline() {
        let source = |body: &str| {
            format!(
                "component App\n  view\n    column\n      Badge(label=\"a\", alpha=0.5)\n      Badge(label=\"b\", alpha=1)\ncomponent Badge\n  props\n    label: string\n    alpha: number\n  derive id = `badge-${{label}}`\n  view\n    column\n{body}\n"
            )
        };
        // The style edit path requires an authored literal, even when a prop is constant.
        let (control, _) = accepted(&source("      text label testId=\"literal\" opacity=alpha"));
        assert_eq!(control.component_uses.len(), 2);
        for body in [
            "      text label testId=label",
            "      text label testId=id",
            "      for item in [label] key=item\n        text item testId=item",
        ] {
            let source = source(body);
            let (default, warnings) = contract::compile_warned(&source);
            let plan = default.unwrap();
            assert!(plan.component_defs.is_empty(), "{body} must stay inline");
            assert_eq!(
                plan.encode(),
                contract::compile_inline(&source).unwrap().encode()
            );
            assert!(
                warnings.iter().any(|warning| {
                    warning.id == "lower-component-inline"
                        && warning.message.contains("Badge")
                        && warning.message.contains("testId")
                        && warning.message.contains("prop")
                }),
                "{body}: {warnings:?}"
            );
        }
    }

    #[test]
    fn render_bounds_count_every_use_and_its_enclosing_rows() {
        use contract_lower::{termination_bounds, Bound, Site};
        let src = r#"component App
  derive xs = [1, 2, 3]
  view
    column
      for x in xs key=x
        column
          Badge(label="a")
          Badge(label="b")
      Badge(label="c")
component Badge
  props
    label: string
  view
    row
      text label
"#;
        let total = |plan: &Plan| {
            let mut sum = 0;
            for e in termination_bounds(plan) {
                if let (Site::RenderNode(n), Bound::AtMost(k)) = (e.site, e.instances) {
                    if plan.node(n).node_type == exact_scene_schema::NodeType::Text as u8 {
                        sum += k;
                    }
                }
            }
            sum
        };
        let (compiled, inline) = accepted(src);
        assert_eq!(compiled.component_uses.len(), 3);
        assert_eq!(total(&inline), 7);
        assert_eq!(total(&compiled), 7, "two uses in three rows, and one");
        let (compiled, _) = accepted(&fixture_source(400));
        assert!(termination_bounds(&compiled).iter().any(|e| {
            matches!(e.site, Site::RenderNode(n) if compiled.node(n).node_type == exact_scene_schema::NodeType::Text as u8)
                && e.instances == Bound::AtMost(400)
        }));
    }
}
