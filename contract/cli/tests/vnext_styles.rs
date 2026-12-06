//! W1 seeded-failure tests for LLP 1217.003: canonical CSS logical box
//! shorthands, recursive `style=` pass parity, `style`-in-`style` composition,
//! Forma `var(--token)` bug fixes, and control-chrome alignment.

use exact_kernel::{Dimension, Kernel, PropId, PropValue, RowValue, StyleId, ViewId};
use exact_plan::Plan;
use exact_runner::{DataError, DataSource, Runner, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

static TMP_ID: AtomicUsize = AtomicUsize::new(0);

struct EmptyData;
impl DataSource for EmptyData {
    fn query(&mut self, source: &str, _args: &[Value]) -> Result<Value, DataError> {
        Err(DataError::Unavailable(source.into()))
    }
}

fn temp_dir(label: &str) -> PathBuf {
    let id = TMP_ID.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "exact3-vnext-styles-{label}-{}-{id}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn compile_err(src: &str) -> (String, String) {
    match contract::compile(src) {
        Ok(_) => panic!("expected compile error, but compiled cleanly:\n{src}"),
        Err(e) => (e.id, e.message),
    }
}

fn compile_with_forma(
    label: &str,
    contract_src: &str,
    forma_src: &str,
) -> Result<Plan, contract::CompileError> {
    let dir = temp_dir(label);
    let app = dir.join("app.contract");
    std::fs::write(&app, contract_src).unwrap();
    std::fs::write(dir.join("app.forma"), forma_src).unwrap();
    contract::compile_path(&app)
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

fn find_view(runner: &Runner<EmptyData>, test_id: &str) -> ViewId {
    fn walk(runner: &Runner<EmptyData>, view: ViewId, test_id: &str) -> Option<ViewId> {
        let node = runner.kernel().node(view)?;
        if matches!(node.props.get(PropId::TestId), Some(PropValue::Str(s)) if s.as_str() == test_id)
        {
            return Some(view);
        }
        for child in node.children() {
            if let Some(found) = walk(runner, child, test_id) {
                return Some(found);
            }
        }
        None
    }
    runner
        .kernel()
        .roots()
        .iter()
        .find_map(|&root| walk(runner, root, test_id))
        .unwrap_or_else(|| panic!("missing testId `{test_id}`"))
}

fn style_bindings_for_test_id(plan: &Plan, test_id: &str) -> Vec<(StyleId, bool)> {
    let runner = boot(plan.clone());
    let view = find_view(&runner, test_id);
    let style = &runner.kernel().node(view).unwrap().style;
    StyleId::ALL
        .iter()
        .copied()
        .filter(|id| style.mask.has(*id))
        .map(|id| (id, style.written.has(id)))
        .collect()
}

fn static_style_str(plan: &Plan, test_id: &str, want: StyleId) -> Option<String> {
    let runner = boot(plan.clone());
    let view = find_view(&runner, test_id);
    let style = &runner.kernel().node(view).unwrap().style;
    if !style.mask.has(want) {
        return None;
    }
    Some(match style.get(want) {
        RowValue::Dimension(Dimension::Points(n)) => format!("{n}"),
        RowValue::Enum(s) => s.to_string(),
        RowValue::Number(n) => format!("{n}"),
        other => format!("{other:?}"),
    })
}

/// Seed 1: Canonical CSS logical box shorthands, cascade overrides, conflicts,
/// and P17 refusal of non-CSS aliases.
#[test]
fn seeded_logical_box_shorthands_cascade_and_rtl() {
    let src = r#"
style base
  padding-inline=16
  margin-block=8

app LogicalDemo
  view
    column(style=[base], padding-inline-start=24, margin-inline="4px 12px", testId="box")
      view(position="absolute", inset-inline=10, inset-block=8, testId="abs")
        text("Hi")
"#;
    let plan = contract::compile(src).expect("logical box shorthands must compile");
    let abs_styles = style_bindings_for_test_id(&plan, "abs");
    assert!(
        abs_styles
            .iter()
            .any(|(id, _)| *id == StyleId::InsetBlockStart),
        "inset-block must lower to InsetBlockStart: {abs_styles:?}"
    );
    assert!(
        abs_styles
            .iter()
            .any(|(id, _)| *id == StyleId::InsetBlockEnd),
        "inset-block must lower to InsetBlockEnd: {abs_styles:?}"
    );
    assert!(
        abs_styles
            .iter()
            .any(|(id, _)| *id == StyleId::InsetInlineStart),
        "inset-inline must lower to InsetInlineStart: {abs_styles:?}"
    );
    assert!(
        abs_styles
            .iter()
            .any(|(id, _)| *id == StyleId::InsetInlineEnd),
        "inset-inline must lower to InsetInlineEnd: {abs_styles:?}"
    );
    let pad_start = StyleId::from_name("padding_inline_start")
        .expect("padding_inline_start must exist in StyleId");
    let pad_end =
        StyleId::from_name("padding_inline_end").expect("padding_inline_end must exist in StyleId");
    assert_eq!(
        static_style_str(&plan, "box", pad_start),
        Some("24".into()),
        "padding-inline-start override must win over style=[base] padding-inline=16"
    );
    assert_eq!(
        static_style_str(&plan, "box", pad_end),
        Some("16".into()),
        "padding-inline-end must inherit 16 from base"
    );
    assert_eq!(
        static_style_str(&plan, "box", StyleId::MarginTop),
        Some("8".into())
    );
    assert_eq!(
        static_style_str(&plan, "box", StyleId::MarginBottom),
        Some("8".into())
    );

    // Physical + logical conflict on padding or margin must be refused.
    let (id, _) = compile_err(
        r#"
app ConflictPad
  view
    view(padding-inline=16, padding-left=8)
      text("x")
"#,
    );
    assert_eq!(id, "lower-attr-value");

    let (id, _) = compile_err(
        r#"
app ConflictMargin
  view
    view(margin-inline=16, margin-right=8)
      text("x")
"#,
    );
    assert_eq!(id, "lower-attr-value");

    // Non-CSS alias `px` remains permanently refused (P17).
    let (id, _) = compile_err(
        r#"
app NonCss
  view
    view(px=16)
      text("x")
"#,
    );
    assert_ne!(id, "");
}

/// Seed 2: Recursive `style=` pass parity in `inline.rs`, `lint_unused`,
/// compiled-once `placed` safety, `Expr::EnumMatch`, and `symbols`.
#[test]
fn seeded_style_inline_capture_lint_and_placed_safety() {
    let dir = temp_dir("inline-style");
    let src = r#"
enum Tone
  Warm
  Cool

style chip
  padding-inline=12

style on
  opacity=1

style warm
  opacity=0.9

style cool
  opacity=0.6

style pad(active: bool)
  padding-top=(active ? 10 : 4)

style toneStyle(tone: Tone)
  style=match tone
    Warm => warm
    Cool => cool

component Badge(chip: string, active: bool, tone: Tone)
  view
    row(
      style=[
        chip,
        active ? on : none,
        pad(active),
        toneStyle(tone),
      ],
      testId="badge",
    )
      text(chip)

app App
  state active = true
  state tone = Tone.Warm
  view
    column
      Badge(chip="Hello", active=active, tone=tone)
"#;
    let app_path = dir.join("app.contract");
    std::fs::write(&app_path, src).unwrap();

    let plan = contract::compile(src).expect("recursive style= substitution & EnumMatch must pass");
    assert!(!plan.nodes.is_empty());

    let (_, warnings) = contract::compile_warned(src);
    assert!(
        !warnings.iter().any(|w| w.id == "lower-unknown-attr"),
        "style=[...] must never trigger lower-unknown-attr: {warnings:?}"
    );

    // Pure display component using `style=[placedStyle]` carrying a `placed` attr
    // (`listStyle="none"`) must NOT bypass `components.rs:114`!
    let placed_src = r#"
style placedStyle
  listStyle="none"

component ListWrap(label: string)
  view
    column(style=[placedStyle])
      text(label)

app PlacedApp
  view
    column
      ListWrap(label="a")
      ListWrap(label="b")
"#;
    // Must not falsely compile `ListWrap` into a component_def that leaks `listStyle` onto column!
    let placed_plan = contract::compile(placed_src);
    let inline_plan = contract::compile_inline(placed_src);
    assert_eq!(
        placed_plan.is_ok(),
        inline_plan.is_ok(),
        "compiled-once and inline lowering must agree on style=[placedStyle]"
    );

    let sym_json: serde_json::Value =
        serde_json::from_str(&contract::symbols_json(&app_path, None).unwrap()).unwrap();
    let refs = sym_json["references"].as_array().unwrap();
    assert!(
        refs.iter().any(|r| r["name"].as_str() == Some("chip")),
        "symbols must record reference to `chip` inside `style=[...]`: {refs:?}"
    );
}

/// Seed 3: `style`-in-`style` composition with params, `:hover` state
/// layer merging, param-vs-style-name shadowing protection, and cycle refusal.
#[test]
fn seeded_style_in_style_params_states_and_cycle() {
    let src = r##"
style chipBase
  padding-inline=14
  border-radius=999
  :hover
    opacity=0.85

style chipOn
  background-color="#1C1B19"

style optionChip(active: bool, chipBase: number)
  style=[chipBase, active ? chipOn : none]
  padding-inline-start=chipBase

app ComposedStyles
  state active = true
  action noop
    active = !active
  view
    column
      button(press=noop, style=optionChip(active, 20), testId="opt")
        text("Pick")
"##;
    let plan = contract::compile(src).expect("style-in-style composition must compile");
    assert!(
        !plan.looks.is_empty(),
        "composed style must inherit `:hover` look layer from chipBase"
    );
    let pad_end =
        StyleId::from_name("padding_inline_end").expect("padding_inline_end must exist in StyleId");
    assert_eq!(
        static_style_str(&plan, "opt", pad_end),
        Some("14".into()),
        "composed style must inherit padding-inline-end=14 from chipBase"
    );

    // Cyclic `style a` <-> `style b` must fail with `lower-style-cycle`.
    let (id, _) = compile_err(
        r#"
style a
  style=b
  padding=4

style b
  style=a
  margin=4

app CycleApp
  view
    view(style=a)
      text("loop")
"#,
    );
    assert_eq!(id, "lower-style-cycle");
}

/// Seed 4 (compiler side): 3 `var_tokens.rs` bugs + `border` length token + `apps/hello` 442 B.
#[test]
fn seeded_forma_var_bugs_and_hello_ratchet() {
    let forma = r##"forma demo

theme
  ink = light-dark(#1C1B19, #F5F2EC)
  surface = #FFFFFF  scheme=fixed
  line = #E6E1D9  scheme=fixed
  accent = #B4361E  scheme=fixed
  border.hairline = 1px
  type.body = 400 1rem/1.4
"##;
    let src = r#"
enum Mode
  Primary
  Muted

style chip(bg: string = "var(--surface)")
  background-color=bg
  border="var(--border.hairline) solid var(--line)"

app VarBugs
  state mode = Mode.Primary
  derive modeColor =
    match mode
      Primary => "var(--ink)"
      Muted => "var(--accent)"
  view
    column(
      style=chip("var(--ink)"),
      font="var(--type.body)",
      color=modeColor,
      testId="root",
    )
      view(style=chip(), testId="defaulted")
        text("ok")
"#;
    let plan = compile_with_forma("var-bugs", src, forma).expect(
        "var(--...) in style call args, style defaults, EnumMatch, and border width must work",
    );
    assert!(!plan.theme.is_empty());

    // `apps/hello` stays byte-identical 442 B Plan with empty theme (P9).
    let hello = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/hello/app.contract");
    let hello_plan = contract::compile_path(&hello).expect("apps/hello must compile");
    assert_eq!(
        hello_plan.encode().len(),
        442,
        "apps/hello Plan must remain 442 bytes (P9)"
    );
    assert!(hello_plan.theme.is_empty());
}

/// Seed 5: Native button preservation when face uses `style=`, native
/// `symbol:` icon button preservation (LLP 1115 D1), and bare container-button
/// `text-align: start`.
#[test]
fn seeded_controls_style_face_and_container_align() {
    let src = r#"
style labelStyle
  font-weight=600

app ControlsDemo
  state n = 0
  action bump
    n = n + 1
  view
    column
      button(press=bump, testId="styled-face")
        text("Save", style=labelStyle)
      button(aria-label="Back", press=bump, testId="sym-btn")
        image("symbol:chevron.left")
      button(press=bump, testId="card-btn")
        column
          text("Card title")
"#;
    let (res, warnings) = contract::compile_warned(src);
    let plan = res.expect("controls demo must compile");
    assert!(
        !warnings.iter().any(|w| w.id == "lower-button-style-attr"),
        "text face using style= must not demote native button: {warnings:?}"
    );
    assert_ne!(
        static_style_str(&plan, "styled-face", StyleId::Appearance).as_deref(),
        Some("none"),
        "button with text(style=...) must stay native"
    );
    assert_ne!(
        static_style_str(&plan, "sym-btn", StyleId::Appearance).as_deref(),
        Some("none"),
        "button with image(\"symbol:...\") must stay native (LLP 1115 D1)"
    );
    assert_eq!(
        static_style_str(&plan, "card-btn", StyleId::TextAlign).as_deref(),
        Some("start"),
        "bare container button must default text-align: start"
    );
}
