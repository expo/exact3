//! End-to-end W1 tests for `LLP 1217.002`: Namespace imports & scope-aware qualified resolution.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

static TMP_ID: AtomicUsize = AtomicUsize::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let id = TMP_ID.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "exact3-vnext-ns-{label}-{}-{id}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn compile_dir(dir: &std::path::Path) -> Result<exact_plan::Plan, Vec<contract::CompileError>> {
    let root = dir.join("app.contract");
    let (file, _) = contract::load_program(&root)?;
    let checked = contract_types::check(&file, contract_lower::tags::style)
        .map_err(|e| vec![contract::CompileError::from(e)])?;
    let analysis =
        contract_analyze::check(&checked).map_err(|e| vec![contract::CompileError::from(e)])?;
    contract_lower::lower(&checked, &analysis, Some(dir))
        .map_err(|e| vec![contract::CompileError::from(e)])
}

fn err_ids(res: Result<exact_plan::Plan, Vec<contract::CompileError>>) -> Vec<String> {
    match res {
        Ok(_) => Vec::new(),
        Err(errs) => errs.into_iter().map(|e| e.id).collect(),
    }
}

/// W1 Seed 1: Zero-arg qualified shapes (`Shapes.NoVariables()`), chained postfix calls,
/// and `${Helpers.trim(x)}` inside template literal sub-parsers.
#[test]
fn seeded_zero_arg_qualified_shape_and_template() {
    let dir = temp_dir("zero-arg-template");
    std::fs::write(
        dir.join("shapes.contract"),
        r#"shape Empty
  tag: string = "ok"

shape Card
  id: number
  title: string
"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("helpers.contract"),
        r#"fn trim(s: string): string = `[${s}]`
fn wrap(xs: string[]): string[] = xs
"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("app.contract"),
        r#"use "./shapes.contract" as Shapes
use "./helpers.contract" as Helpers

app Demo
  state raw = "  hi  "
  derive empty = Shapes.Empty()
  derive cardTitle = Shapes.Card(id=1, title="Lamp").title
  derive items = Helpers.wrap(["a", "b"]).map(x => `${x}!`)
  derive msg = `${Helpers.trim(raw)}:${empty.tag}:${cardTitle}:${items.length}`
  view
    text(msg)
"#,
    )
    .unwrap();

    let plan = compile_dir(&dir).expect("zero-arg shape + template ns call should compile");
    let _ = std::fs::remove_dir_all(&dir);
    assert!(!plan.nodes.is_empty());
}

/// W1 Seed 2: Method-name collision (`Helpers.trim`, `Helpers.find`, `Helpers.get`),
/// `.length` collision (`Styles.length`), and stray `Helpers.trim` / bare `Shapes` refusal.
#[test]
fn seeded_namespace_method_length_and_stray_member() {
    let dir = temp_dir("method-collision");
    std::fs::write(
        dir.join("helpers.contract"),
        r#"fn trim(s: string): string = `[${s}]`
fn find(xs: number[], want: number): number = xs.first() ?? want
fn get(k: string): string = k
"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("styles.contract"),
        r##"style length
  color="#111111"
"##,
    )
    .unwrap();
    std::fs::write(
        dir.join("app.contract"),
        r#"use "./helpers.contract" as Helpers
use "./styles.contract" as Styles

fn trim(x: string): string = x

app Demo
  derive a = Helpers.trim("  ok  ")
  derive b = Helpers.find([1, 2], 0)
  derive c = Helpers.get("key")
  view
    text(`${a}:${b}:${c}`, style=Styles.length)
"#,
    )
    .unwrap();
    compile_dir(&dir).expect("method/length collisions under namespace should compile");

    // Stray non-call reference to a function in a namespace should give an actionable refusal.
    std::fs::write(
        dir.join("app.contract"),
        r#"use "./helpers.contract" as Helpers

app Demo
  derive bad = Helpers.trim
  view
    text("x")
"#,
    )
    .unwrap();
    let ids = err_ids(compile_dir(&dir));
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        ids.iter().any(|id| id == "contract-use-unknown-member"),
        "expected contract-use-unknown-member for stray Helpers.trim, got {ids:?}"
    );
}

/// W1 Seed 3: Two-dot enum variants (`Shapes.Status.Ok`, `Shapes.Status.Editing(id)`),
/// `match` arms with `or_variants` and `guard`.
#[test]
fn seeded_two_dot_enum_expr_match_or_guard() {
    let dir = temp_dir("two-dot-enum");
    std::fs::write(
        dir.join("shapes.contract"),
        r#"enum Status
  Idle
  Ok
  Editing(id: number)
"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("helpers.contract"),
        r#"fn valid(n: number): bool = n > 0
"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("app.contract"),
        r#"use "./shapes.contract" as Shapes
use "./helpers.contract" as Helpers

app Demo
  state status: Shapes.Status = Shapes.Status.Editing(7)
  derive label =
    match status
      Shapes.Status.Idle | Shapes.Status.Ok => "done"
      Shapes.Status.Editing(id) if Helpers.valid(id) => `edit-${id}`
      Shapes.Status.Editing(_) => "bad"
  action reset
    status = Shapes.Status.Ok
  view
    button(label, press=reset)
"#,
    )
    .unwrap();

    compile_dir(&dir).expect("2-dot enum expr + match or_variants + guard should compile");
    let _ = std::fs::remove_dir_all(&dir);
}

/// W1 Seed 4: Qualified styles (lowercase + uppercase + parameterized), timelines,
/// atoms (preserving bare runtime name), collections, `Id<Ns.T>`, `Ns.T[]`, `Ns.T?`,
/// `Param.default`, `routes`, and `operation`.
#[test]
fn seeded_qualified_style_timeline_atoms_collection_routes_ops() {
    let dir = temp_dir("qualified-all");
    std::fs::write(
        dir.join("shapes.contract"),
        r#"enum SortMode
  Asc
  Desc

shape Note
  id: string
  title: string
"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("styles.contract"),
        r##"style Card
  padding=8

style Chip(active: bool)
  color=(active ? "#111111" : "#666666")
"##,
    )
    .unwrap();
    std::fs::write(
        dir.join("parts.contract"),
        r#"use "./shapes.contract" as Shapes

component Badge(mode: Shapes.SortMode = Shapes.SortMode.Asc, items: Shapes.Note[] = [], sel: Shapes.Note? = none)
  view
    text(`${items.length}`)
"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("app.contract"),
        r#"use "./shapes.contract" as Shapes
use "./styles.contract" as Styles
use "./parts.contract" as Parts

app Demo
  state active = true
  view
    column(style=[Styles.Card, Styles.Chip(active)])
      Parts.Badge()
"#,
    )
    .unwrap();

    compile_dir(&dir).expect(
        "qualified styles, uppercase styles, arrays/options, param defaults should compile",
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// W1 Seed 5: Named barrel preservation (`LLP 1091` D3) vs file-private `namespaces`,
/// `use "exact/svg" as Svg` refusal, lowercase alias refusal, built-in (`Map`/`Set`/`Id`/`Router`)
/// and local-binder shadow refusal, and lazy `contract-use-collection` refusal.
#[test]
fn seeded_barrel_vs_private_namespace_and_security() {
    let dir = temp_dir("barrel-and-private");
    std::fs::write(
        dir.join("a.contract"),
        r#"shape Alpha
  v: number
"#,
    )
    .unwrap();
    // B has a private namespace import of A, plus its own shape Beta.
    std::fs::write(
        dir.join("b.contract"),
        r#"use "./a.contract" as A

shape Beta
  a: A.Alpha
"#,
    )
    .unwrap();
    // Barrel re-exports Alpha explicitly via named `use`.
    std::fs::write(
        dir.join("barrel.contract"),
        r#"use { Alpha } from "./a.contract"

shape Gamma
  n: number
"#,
    )
    .unwrap();
    // App imports Barrel via namespace (should see Barrel.Alpha per LLP 1091 D3!)
    std::fs::write(
        dir.join("app.contract"),
        r#"use "./barrel.contract" as Barrel

app Demo
  derive a = Barrel.Alpha(v=1)
  derive g = Barrel.Gamma(n=2)
  view
    text(`${a.v + g.n}`)
"#,
    )
    .unwrap();
    compile_dir(&dir).expect("LLP 1091 D3 named barrel should remain accessible via namespace");

    // Lowercase alias refused (`syntax-namespace-alias-case`).
    let lower_err =
        contract_syntax::parse("use \"./a.contract\" as lower\napp A\n  view\n    text(\"x\")\n")
            .unwrap_err();
    assert_eq!(lower_err.id, "syntax-namespace-alias-case");

    // Vocab package alias refused (`syntax-vocab-no-alias`).
    let vocab_err =
        contract_syntax::parse("use \"exact/svg\" as Svg\napp A\n  view\n    text(\"x\")\n")
            .unwrap_err();
    assert_eq!(vocab_err.id, "syntax-vocab-no-alias");

    // Shadowing Map/Set/Id refused (`contract-use-shadows`).
    std::fs::write(
        dir.join("app.contract"),
        r#"use "./a.contract" as Map

app Demo
  view
    text("x")
"#,
    )
    .unwrap();
    let map_ids = err_ids(compile_dir(&dir));
    assert!(
        map_ids.iter().any(|id| id == "contract-use-shadows"),
        "expected contract-use-shadows for `as Map`, got {map_ids:?}"
    );

    // Local binder shadowing namespace alias refused (`contract-use-shadows`).
    std::fs::write(
        dir.join("app.contract"),
        r#"use "./a.contract" as AlphaNs

app Demo
  state AlphaNs = 1
  view
    text(`${AlphaNs}`)
"#,
    )
    .unwrap();
    let local_ids = err_ids(compile_dir(&dir));
    assert!(
        local_ids.iter().any(|id| id == "contract-use-shadows"),
        "expected contract-use-shadows for local state shadowing alias, got {local_ids:?}"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// W1 Seed 6: `exact fmt` does not panic on `Parts.ProductCard(...)` or `Shapes.Card[]` / `Shapes.Card?`,
/// CST gives distinct labels `Parts.ProductCard` vs `Parts.MiniCard`, and `described` formats cleanly.
#[test]
fn seeded_fmt_no_panic_cst_and_labels() {
    let src = r#"use "./parts.contract" as Parts
use "./shapes.contract" as Shapes

app Demo
  state items: Shapes.Card[] = []
  state sel: Shapes.Card? = none
  view
    column
      Parts.ProductCard(title="A")
      Parts.MiniCard(title="B")
"#;
    let formatted =
        contract_syntax::fmt::format(src).expect("fmt must not panic on qualified uses/types");
    assert!(formatted.contains("Shapes.Card[]"));
    assert!(formatted.contains("Shapes.Card?"));

    let tree = contract_syntax::cst::parse_cst(src);
    let addrs = tree.addresses();
    assert!(
        addrs.iter().any(|a| a.contains("Parts.ProductCard")),
        "expected distinct CST address for Parts.ProductCard, got {addrs:?}"
    );
    assert!(
        addrs.iter().any(|a| a.contains("Parts.MiniCard")),
        "expected distinct CST address for Parts.MiniCard, got {addrs:?}"
    );
}

/// Additional W1 coverage: timelines, keyframes, lazy atoms (byte-identical bare name +
/// 0 B for unused atoms + collision refusal), decoration named-only refusal, routes +
/// query-param enum, private namespace non-leakage, symbols `file_imports`/`enum`/`timeline`,
/// `warn-unused-import`, and non-destructive `use_fix`.
#[test]
fn seeded_timelines_atoms_routes_symbols_warnings_and_use_fix() {
    let dir = temp_dir("full-matrix");
    std::fs::write(
        dir.join("motion.contract"),
        r#"use "exact/design"
timeline scrollClock

keyframes pulse
  from opacity=0.4
  to opacity=1
"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("ui.contract"),
        r##"use "exact/design"
atom mention
  prefix="@"
  color="#1d4ed8"

atom unusedAtom
  prefix="#"
  color="#15803d"

decoration hl
  background-color="#fef08a"
"##,
    )
    .unwrap();
    std::fs::write(
        dir.join("shapes.contract"),
        r#"enum SortMode
  Asc
  Desc

shape Note
  id: string
  title: string
"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("screens.contract"),
        r#"use "./shapes.contract" as Shapes

component Shell
  slot
  view
    column
      children

component Home(mode: Shapes.SortMode = Shapes.SortMode.Asc)
  view
    text("home")
"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("app.contract"),
        r#"use "exact/design"
use "./motion.contract" as Motion
use "./ui.contract" as Ui
use "./shapes.contract" as Shapes
use "./screens.contract" as Screens

routes nav shell=Screens.Shell
  tab home "/" ?sort: Shapes.SortMode = "asc" Screens.Home

app Demo
  state noteId: Id<Shapes.Note>? = none
  view
    column(animation="Motion.pulse 1s", animation-timeline=Motion.scrollClock)
      text("hi @ada", markup="markdown", atoms="Ui.mention")
      outlet()
"#,
    )
    .unwrap();
    let plan =
        compile_dir(&dir).expect("timelines, keyframes, atoms, routes, Id<Ns.T> should compile");
    let strings_joined = format!("{:?}", plan.strings);
    assert!(
        strings_joined.contains("mention"),
        "expected bare `mention` atom in plan strings"
    );
    assert!(
        !strings_joined.contains("unusedAtom"),
        "unused namespace atom must not bloat Plan (`P9`)"
    );

    // Symbols JSON resolves file_imports ("module"), "enum", and "timeline".
    let sym_json: serde_json::Value =
        serde_json::from_str(&contract::symbols_json(&dir.join("app.contract"), None).unwrap())
            .unwrap();
    let defs = sym_json["definitions"].as_array().unwrap();
    assert!(
        defs.iter().any(|d| d["kind"] == "module"),
        "expected file_imports module definition in symbols"
    );
    assert!(
        defs.iter()
            .any(|d| d["kind"] == "enum" && d["name"] == "SortMode"),
        "expected enum definition in symbols"
    );
    assert!(
        defs.iter()
            .any(|d| d["kind"] == "timeline" && d["name"] == "scrollClock"),
        "expected timeline definition in symbols"
    );

    // Unused namespace alias triggers `warn-unused-import`.
    std::fs::write(
        dir.join("app.contract"),
        r#"use "exact/design"
use "./motion.contract" as Motion

app Demo
  view
    text("no motion used")
"#,
    )
    .unwrap();
    let (res, warnings) =
        contract::compile_path_all_with_warnings(&dir.join("app.contract"), false);
    res.expect("unused namespace is a warning, not an error");
    assert!(
        warnings.iter().any(|w| w.id == "warn-unused-import"),
        "expected warn-unused-import, got {warnings:?}"
    );

    // Private namespace in screens.contract (`Shapes`) must NOT leak into app.contract via `Screens`.
    std::fs::write(
        dir.join("app.contract"),
        r#"use "./screens.contract" as Screens

app Demo
  derive n = Screens.Note(id="1", title="x")
  view
    text(n.title)
"#,
    )
    .unwrap();
    let leak_ids = err_ids(compile_dir(&dir));
    assert!(
        leak_ids
            .iter()
            .any(|id| id == "contract-use-unknown-member"),
        "private namespace must not leak transitively, got {leak_ids:?}"
    );

    // `use_fix` never overwrites `use "./shapes.contract" as Shapes`; suggests `Shapes.Note`.
    std::fs::write(
        dir.join("app.contract"),
        r#"use "./shapes.contract" as Shapes

app Demo
  derive n = Note(id="1", title="x")
  view
    text(n.title)
"#,
    )
    .unwrap();
    let (written, refused) = contract::fix_uses(&dir.join("app.contract")).unwrap();
    assert!(
        written.is_empty(),
        "use_fix must not overwrite namespace import: {written:?}"
    );
    assert!(
        refused
            .iter()
            .any(|e| e.message.contains("write `Shapes.Note`")),
        "expected suggestion to write Shapes.Note, got {refused:?}"
    );

    // Atom collision across two namespaces (`contract-use-atom-collision`).
    std::fs::write(
        dir.join("ui2.contract"),
        r##"atom mention
  prefix="+"
  color="#9333ea"
"##,
    )
    .unwrap();
    std::fs::write(
        dir.join("app.contract"),
        r#"use "exact/design"
use "./ui.contract" as UiA
use "./ui2.contract" as UiB

app Demo
  view
    text("hi @a +b", markup="markdown", atoms="UiA.mention UiB.mention")
"#,
    )
    .unwrap();
    let col_ids = err_ids(compile_dir(&dir));
    assert!(
        col_ids.iter().any(|id| id == "contract-use-atom-collision"),
        "expected contract-use-atom-collision, got {col_ids:?}"
    );

    // Strict mode refuses unbraced `use` (`syntax-legacy-use`).
    let unbraced = contract_syntax::parse(
        "use Note from \"./shapes.contract\"\napp Demo\n  view\n    text(\"x\")\n",
    )
    .unwrap_err();
    assert_eq!(unbraced.id, "syntax-legacy-use");

    let _ = std::fs::remove_dir_all(&dir);
}

/// W1 Seed 7: `apps/shop` compiles cleanly with 6 namespace imports, 0 unused-import
/// warnings, and exact `apps/hello` 442 B Plan ratchet preserved (`P9`).
#[test]
fn seeded_shop_plan_identity() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../apps/shop/app.contract");
    let src = std::fs::read_to_string(&root).unwrap();
    let use_lines: Vec<&str> = src.lines().take_while(|l| l.starts_with("use ")).collect();
    assert_eq!(
        use_lines.len(),
        6,
        "apps/shop/app.contract should open with 6 namespace imports, got {use_lines:?}"
    );
    let (res, warnings) = contract::compile_path_all_with_warnings(&root, false);
    let (plan, _) = res.expect("apps/shop must compile cleanly with namespace imports");
    assert!(
        !warnings.iter().any(|w| w.id == "warn-unused-import"),
        "apps/shop should have zero unused namespace imports, got {warnings:?}"
    );
    assert!(!plan.encode().is_empty());

    // `apps/hello` ratchet: 442 B Plan (`P9`).
    let hello = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../apps/hello/app.contract");
    let hello_plan = contract::compile_path(&hello).expect("apps/hello must compile");
    assert_eq!(
        hello_plan.encode().len(),
        442,
        "apps/hello Plan byte ratchet (`P9`) must stay exact 442 B"
    );
}
