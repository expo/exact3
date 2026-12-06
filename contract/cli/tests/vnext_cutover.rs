//! W1 seeded-failure verification tests for `LLP 1217.005` (CST-only `exact migrate --vnext`,
//! per-file `vocab_packages`, `compiled_components` `app` + `component` counting, `T?` Option
//! diagnostics with `unknown?` guard, and `apps/` + `contract/corpus/` strict cutover).

use contract_syntax::migrate::migrate_vnext;
use std::path::PathBuf;

/// W1 Seed 1 (`LLP 1217.005` §4.1): `migrate_vnext` executes strictly over CST/token rewrites
/// with zero legacy `crate::migrate::migrate` dependency, rewrites `and`/`or`/`not` and
/// `pending(x)` inside `` `${...}` `` template interpolations, preserves `disabled=r is Pending`
/// (`next_is_infix`), and is strictly idempotent on `apps/shop/app.contract`.
#[test]
fn seeded_cst_migrator_no_legacy_parse_and_templates() {
    // 1. Template `${...}` interpolations (`apps/duo-lab` & `apps/web-fixture` pattern)
    //    and `disabled=r is Pending` (`is` infix preservation).
    let legacy = r#"
shape Item
  name: string

component Demo
  props
    title: string = "Hi"
  state a = true
  state b = false
  resource items = fetchItems() as shape Item[] else empty()
  view
    column gap=8
      text `${a and not b ? "on" : "off"} (${pending(items) ? "loading" : failed(items) ? "err" : "ok"})`
      button "Refresh" disabled=items is Pending
"#;
    let migrated = migrate_vnext(legacy).expect("migrate_vnext succeeds");
    // Must pass `parse_strict`!
    contract_syntax::parse_strict(&migrated).expect("migrated output must pass parse_strict");
    // Template interpolation must have rewritten `and`, `not`, `pending(items)`, `failed(items)`.
    assert!(
        migrated.contains("a && !b"),
        "expected `&&` and `!` inside template interpolation:\n{migrated}"
    );
    assert!(
        migrated.contains("items is Pending"),
        "expected `items is Pending` inside template interpolation:\n{migrated}"
    );
    assert!(
        migrated.contains("items is Failed"),
        "expected `items is Failed` inside template interpolation:\n{migrated}"
    );
    // `disabled=items is Pending` must NOT be split into `disabled=items, is, Pending`!
    assert!(
        migrated.contains("disabled=items is Pending"),
        "expected `disabled=items is Pending` kept intact:\n{migrated}"
    );
    assert!(
        !migrated.contains("disabled=items, is"),
        "must not corrupt `is` infix:\n{migrated}"
    );
    // `props` section must be migrated into inline header params!
    assert!(
        !migrated.contains("\n  props\n"),
        "standalone `props` section should be folded into component header:\n{migrated}"
    );
    assert!(
        migrated.contains("component Demo(title: string = \"Hi\")"),
        "expected inline params on component header:\n{migrated}"
    );
    // Strict idempotency.
    let twice = migrate_vnext(&migrated).expect("second migrate_vnext succeeds");
    assert_eq!(migrated, twice, "migrate_vnext must be strictly idempotent");

    // 2. Idempotency on real `apps/shop/app.contract`.
    let shop = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../apps/shop/app.contract");
    let shop_src = std::fs::read_to_string(&shop).unwrap();
    let shop_once = migrate_vnext(&shop_src).expect("migrate_vnext on apps/shop");
    let shop_twice = migrate_vnext(&shop_once).expect("second migrate_vnext on apps/shop");
    assert_eq!(
        shop_once, shop_twice,
        "migrate_vnext must be strictly idempotent on apps/shop/app.contract"
    );
    assert_eq!(
        shop_src, shop_once,
        "already-vNext apps/shop/app.contract should be unchanged by migrate_vnext"
    );
}

/// W1 Seed 2 (`LLP 1217.005` §4.2): Preserves action assignments inside `MatchStmtBody`,
/// `::placeholder` / `:active` rows, inline `match` element args, and `operation` `or "code"`;
/// rewrites `after` -> `check after`, `never` -> `check never`, `class=` -> `style=`,
/// unbraced `use`, `Shape(base, ...)`, space-separated test steps, auto-inserts `use "exact/svg"`,
/// and merges `tool` -> `action ... expose(...)` (refusing >1 tool on one action).
#[test]
fn seeded_cst_migrator_preserves_arms_pseudo_and_ops() {
    let legacy = r##"
use Foo, Bar from "./lib.contract"

shape Note
  id: string
  title: string

operation saveNote(id: string)
  require id != "" or "empty-id"

style fieldStyle
  padding=8
  :active
    opacity=0.8
  ::placeholder
    color="#888888"

component Editor
  state cur: option<string> = none
  state note = Note(id="1", title="a")
  state msg = ""
  action apply
    match cur
      case some(v)
        msg = v
      case none
        msg = "empty"
  action rename(next: string)
    note = Note(note, title=next)
  tool rename writes "Rename the current note" = rename
  view
    column
      input value=msg class=fieldStyle
      svg width=16 height=16 viewBox="0 0 16 16"
        path d="M0 0h16v16H0z"
      text match cur { case some(v) => v, case none => "none" }
"##;
    let migrated = migrate_vnext(legacy).expect("migrate_vnext handles full legacy app fixture");
    contract_syntax::parse_strict(&migrated).expect("migrated app must pass parse_strict");

    let legacy_test = r#"
after "rename" "rename updates title"
  expect state msg == "a"

never refuses "editor never refuses"

test "basic"
  size 390x844
  seed 7
  locale "en-US"
  time-zone "UTC"
  clock +100
"#;
    let migrated_test =
        migrate_vnext(legacy_test).expect("migrate_vnext handles legacy test/property fixture");
    contract_syntax::parse_strict(&migrated_test)
        .expect("migrated test file must pass parse_strict");

    // `use Foo, Bar` -> `use { Foo, Bar }` + auto-inserted `use "exact/svg"`.
    assert!(
        migrated.contains("use { Foo, Bar } from \"./lib.contract\""),
        "expected braced use:\n{migrated}"
    );
    assert!(
        migrated.contains("use \"exact/svg\""),
        "expected auto-inserted `use \"exact/svg\"`:\n{migrated}"
    );
    // `operation` `or "empty-id"` preserved verbatim (NEVER `|| "empty-id"`).
    assert!(
        migrated.contains("require id != \"\" or \"empty-id\""),
        "must preserve `or \"code\"` inside operation:\n{migrated}"
    );
    // `:active` and `::placeholder` rows preserved (NEVER `opacity(=, 0.8)`).
    assert!(
        migrated.contains("opacity=0.8") && migrated.contains("color=\"#888888\""),
        "must preserve pseudo-state/part style rows:\n{migrated}"
    );
    // Action assignment inside MatchStmtBody preserved (NEVER `msg(=, v)`).
    assert!(
        migrated.contains("msg = v") && !migrated.contains("msg("),
        "must preserve action assignments inside match arms:\n{migrated}"
    );
    // `Shape(base, k=v)` -> `{ ...base, k: v }`.
    assert!(
        migrated.contains("{ ...note, title: next }"),
        "expected record spread rewrite:\n{migrated}"
    );
    // `class=` -> `style=`.
    assert!(
        migrated.contains("style=fieldStyle") && !migrated.contains("class="),
        "expected `class=` -> `style=`:\n{migrated}"
    );
    // Cross-section `tool` -> `action ... expose(...)`.
    assert!(
        !migrated.contains("\n  tool "),
        "standalone `tool` should be merged into `action ... expose(...)`:\n{migrated}"
    );
    assert!(
        migrated.contains("expose(writes, \"Rename the current note\")"),
        "expected `expose(...)` on target action:\n{migrated}"
    );
    // `after` -> `check after` and `never` -> `check never`.
    assert!(
        migrated_test.contains("check after \"rename\" \"rename updates title\"")
            && migrated_test.contains("check never refuses \"editor never refuses\""),
        "expected `check after` and `check never`:\n{migrated_test}"
    );
    // Space-separated test steps (`world viewport=...`, `advance 100`).
    assert!(
        migrated_test.contains("world viewport=390x844")
            && migrated_test.contains("advance 100")
            && migrated_test.contains("world seed=7")
            && migrated_test.contains("world locale=\"en-US\"")
            && migrated_test.contains("world time-zone=\"UTC\""),
        "expected Exact 3 space-separated test steps:\n{migrated_test}"
    );
    // Strict idempotency on both files.
    assert_eq!(migrated, migrate_vnext(&migrated).unwrap());
    assert_eq!(migrated_test, migrate_vnext(&migrated_test).unwrap());

    // Seeded refusal: >1 standalone `tool` targeting the same action MUST be refused.
    let dup_tool = r#"
component Dup
  state n = 0
  action bump
    n = n + 1
  tool first writes "First alias" = bump
  tool second writes "Second alias" = bump
  view
    text("ok")
"#;
    let err = migrate_vnext(dup_tool).expect_err(">1 tool targeting same action must be refused");
    assert!(
        err.iter()
            .any(|e| e.message.contains("multiple") || e.message.contains("bump")),
        "expected refusal naming duplicate tool target `bump`, got: {err:?}"
    );
}

/// W1 Seed 3 (`LLP 1217.005` §4.3): Per-file `vocab_packages` closes the `sources.rs:1371`
/// multi-file leak (library's `use "exact/svg"` must NOT exempt `app.contract`), and `apps/hello`
/// stays exact 442 B Plan (`P9`).
#[test]
fn seeded_per_file_vocab_packages_and_app_root() {
    let dir = std::env::temp_dir().join(format!("exact-vnext-cutover-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // Library imports `exact/svg` and uses `<svg>`.
    std::fs::write(
        dir.join("icons.contract"),
        r#"use "exact/svg"
component Icon
  view
    svg(width=16, height=16, viewBox="0 0 16 16")
      path(d="M0 0h16v16H0z")
"#,
    )
    .unwrap();

    // Root `app` uses `<svg>` WITHOUT its own `use "exact/svg"`!
    let app_path = dir.join("app.contract");
    std::fs::write(
        &app_path,
        r#"use { Icon } from "./icons.contract"
app Leaky
  view
    column
      Icon()
      svg(width=16, height=16, viewBox="0 0 16 16")
        path(d="M0 0h16v16H0z")
"#,
    )
    .unwrap();

    let err = contract::compile_path(&app_path)
        .expect_err("library's `use \"exact/svg\"` must NOT exempt root app.contract");
    assert_eq!(
        err.id, "lower-vocab-package",
        "expected per-file `lower-vocab-package`, got: {err}"
    );

    let _ = std::fs::remove_dir_all(&dir);

    // `apps/hello` exact 442 B ratchet (`P9`).
    let hello = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../apps/hello/app.contract");
    let hello_plan = contract::compile_path(&hello).expect("apps/hello compiles");
    assert_eq!(hello_plan.encode().len(), 442);
}

/// W1 Seed 4 (`LLP 1217.005` §4.4): `Ty::Option(Ty::Unknown)` formats as `unknown?` (never `??`),
/// `Ty::Option(Ty::Str)` formats as `string?`, and wire signatures (`faces.rs`, `plan_compat.rs`)
/// remain stable.
#[test]
fn seeded_option_display_and_wire_stability() {
    use contract_types::Ty;
    assert_eq!(
        Ty::Option(Box::new(Ty::Unknown)).to_string(),
        "unknown?",
        "Ty::Option(Ty::Unknown) must format as `unknown?`, NEVER `??`"
    );
    assert_eq!(
        Ty::Option(Box::new(Ty::String)).to_string(),
        "string?",
        "Ty::Option(Ty::String) must format as `string?`"
    );
    let te = contract_syntax::TypeExpr::Option(
        Box::new(contract_syntax::TypeExpr::Named(
            "string".into(),
            contract_syntax::Span::default(),
        )),
        contract_syntax::Span::default(),
    );
    assert_eq!(te.to_string(), "string?");

    // Wire signatures in `faces::type_text` must stay `"option<string>"` for digest stability.
    let src = r#"
app Sig
  state label: string? = none
  view
    text(label ?? "")
"#;
    let plan = contract::compile(src).expect("Sig compiles");
    let opt_id = plan
        .types
        .iter()
        .enumerate()
        .find_map(|(i, t)| {
            (t.kind == exact_plan::TypeKind::Option).then_some(exact_plan::TypesId(i as u32))
        })
        .expect("plan has Option type row");
    assert_eq!(
        contract::faces::type_text(&plan, opt_id),
        "option<string>",
        "faces.rs wire signature must stay stable"
    );
}
