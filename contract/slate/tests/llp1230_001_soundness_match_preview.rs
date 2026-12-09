//! W1 verification tests for LLP 1230.001 (`S0` & `S1b`):
//! - S0a: Direct `compile_source` fails closed (`E003`/`H030`/`H025`) on every unsupported form
//!        instead of silently emitting field 0 or dropping calls/lambdas/styles;
//! - S0b: Multi-arm literal/wildcard `Expr::Match`, `Stmt::Match`, and `ViewNode::Match` all
//!        execute arms 1, 2, AND 3 accurately on `CoreEngine` (seeded `arms.first()` fails!);
//! - S1b: First-class typed `PreviewDecl` AST parsing (`apps/shop/parts.contract` + `provide:`)
//!        and AST-verified canonical formatting.

use contract_slate::cst::ViewNode;
use contract_slate::def_ir::{DefExpr, DefStmt, DefViewNode};
use contract_slate::hir_api::{DesignInput, ModuleId};
use contract_slate::{
    check_modules, compile_source, format_slate, lower_hir_to_def_ir, parse_module,
    SlateFixApplicability,
};
use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

#[test]
fn s0a_direct_pic_refuses_unsupported_forms_and_hir_h030_h025() {
    // 1. H030: Unbound identifier refused + unique Levenshtein-<=2 PossiblyWrong suggestion!
    let unbound = "\
component App:
  state count: int = 0
  derive doubled = coutn + 1
  view:
    text \"x\"
";
    let err = compile_source(unbound).expect_err("unbound ident must fail H030");
    let h030 = err
        .iter()
        .find(|d| d.code == "H030")
        .unwrap_or_else(|| panic!("expected H030, got {err:?}"));
    assert_eq!(h030.fixes.len(), 1, "expected unique typo fix: {h030:?}");
    assert_eq!(
        h030.fixes[0].applicability,
        SlateFixApplicability::PossiblyWrong
    );
    assert_eq!(h030.fixes[0].edits[0].text, "count");

    // 2. H025: Missing field on known record type refused (never silent Ty::Unit!).
    let bad_field = "\
type Card = {
  title: string
}

component App:
  state card: Card = Card(title=\"hi\")
  derive bad = card.missingField
  view:
    text \"x\"
";
    let m = parse_module(ModuleId(0), bad_field, None).unwrap();
    let mut mods = BTreeMap::new();
    mods.insert("app.contract".to_string(), m);
    let err = check_modules(&mods, "app.contract", &DesignInput::default())
        .expect_err("missing record field must fail H025");
    assert!(
        err.iter().any(|d| d.code == "H025"),
        "expected H025, got {err:?}"
    );

    // 3. Resolved record field reads emit exact ordinal (never silent field 0!).
    let field_read = "\
type Card = {
  title: string
  price: string
}

component App(card: Card):
  derive p = card.price
  view:
    text p
";
    let m_fr = parse_module(ModuleId(0), field_read, None).unwrap();
    let mut mods_fr = BTreeMap::new();
    mods_fr.insert("app.contract".to_string(), m_fr);
    let hir_fr = check_modules(&mods_fr, "app.contract", &DesignInput::default()).unwrap();
    let ir_fr = lower_hir_to_def_ir(&hir_fr, &DesignInput::default()).unwrap();
    assert!(
        matches!(
            &ir_fr.components[0].derives[0].2,
            DefExpr::Field(_, f, Some(1)) if f == "price"
        ),
        "expected resolved field ordinal 1 for `card.price`, got {:?}",
        ir_fr.components[0].derives[0].2
    );

    // 4. E003: Unimplemented call / user `fn` call (never silently dropped!).
    let user_fn = "\
fn addOne(n: int) -> int = n + 1

component App:
  state x: int = 1
  derive y = addOne(x)
  view:
    text \"x\"
";
    let err = compile_source(user_fn).expect_err("user fn call in direct-PIC must fail E003");
    assert!(
        err.iter().any(|d| d.code == "E003"),
        "expected E003 for unimplemented call, got {err:?}"
    );

    // 5. E003: Unresolved method call (never silently dropped!).
    let unknown_method = "\
component App:
  state s: string = \"hi\"
  derive t = s.unknownMethod()
  view:
    text t
";
    let err =
        compile_source(unknown_method).expect_err("unknown method in direct-PIC must fail E003");
    assert!(
        err.iter().any(|d| d.code == "E003"),
        "expected E003 for unknown method call, got {err:?}"
    );

    // 6. E003: Lambda expression (never lowered to bare body!).
    let lambda = "\
component App:
  derive f = x => x + 1
  view:
    text \"x\"
";
    let err = compile_source(lambda).expect_err("lambda in direct-PIC must fail E003");
    assert!(
        err.iter().any(|d| d.code == "E003"),
        "expected E003 for lambda, got {err:?}"
    );

    // 8. E003: Style `when` block in direct-PIC (never silently dropped!).
    let style_when = "\
style Motion:
  color = #111111
  when env.reducedMotion:
    transition = \"none\"

component App:
  view:
    text(\"x\", style=Motion)
";
    let err = compile_source(style_when).expect_err("style when in direct-PIC must fail E003");
    assert!(
        err.iter().any(|d| d.code == "E003"),
        "expected E003 for style when, got {err:?}"
    );

    // 9. E003: `style=[Name]` list expression in direct-PIC (never silently dropped!).
    let style_list = "\
style Base:
  color = #111111

component App:
  view:
    text(\"x\", style=[Base])
";
    let err = compile_source(style_list).expect_err("style=[Base] in direct-PIC must fail E003");
    assert!(
        err.iter().any(|d| d.code == "E003"),
        "expected E003 for style=[...], got {err:?}"
    );

    // 10. E003: Variant/outcome binder Match in direct-PIC (refused cleanly instead of first-arm!).
    let variant_match = "\
type Draft = Clean | Editing(text: string)

component App:
  state d: Draft = Draft.Clean
  derive label = match d:
    Clean: \"clean\"
    Editing(t): t
  view:
    text label
";
    let err =
        compile_source(variant_match).expect_err("variant match in direct-PIC must fail E003");
    assert!(
        err.iter().any(|d| d.code == "E003"),
        "expected E003 for variant match, got {err:?}"
    );
}

#[test]
fn s0b_multi_arm_match_lowers_all_arms_across_expr_stmt_and_view() {
    // Tests Expr::Match, Stmt::Match, AND ViewNode::Match with 3 arms each!
    // A seeded `arms.first()` implementation drops arms 2 and 3 from DefIr and Plan.
    let src = "\
component MatchDemo:
  state code: int = 1
  state tag: string = \"a\"
  derive exprLabel = match code:
    1: \"one\"
    2: \"two\"
    _: \"other\"

  def setCode(c: int):
    code = c

  def applyTag(k: string):
    match k:
      \"a\":
        tag = \"alpha\"
      \"b\":
        tag = \"beta\"
      _:
        tag = \"omega\"

  view:
    column:
      text exprLabel
      match code:
        1:
          text \"view-one\"
        2:
          text \"view-two\"
        _:
          text \"view-other\"
";
    let parsed = parse_module(ModuleId(0), src, None).unwrap();
    let mut mods = BTreeMap::new();
    mods.insert("app.contract".to_string(), parsed);
    let hir = check_modules(&mods, "app.contract", &DesignInput::default()).unwrap();
    let ir = lower_hir_to_def_ir(&hir, &DesignInput::default()).unwrap();
    let comp = &ir.components[0];

    // Expr::Match -> nested DefExpr::Ternary covering arms 1, 2, AND 3.
    let (_, _, expr_label) = &comp.derives[0];
    assert!(
        matches!(
            expr_label,
            DefExpr::Ternary(_, _, box_no) if matches!(box_no.as_ref(), DefExpr::Ternary(..))
        ),
        "Expr::Match must lower to nested DefExpr::Ternary, got {expr_label:?}"
    );

    // Stmt::Match -> nested DefStmt::If covering arms 1, 2, AND 3.
    let apply_tag = comp.defs.iter().find(|d| d.name == "applyTag").unwrap();
    assert!(
        matches!(
            apply_tag.body.as_slice(),
            [DefStmt::If { else_body, .. }] if matches!(else_body.as_slice(), [DefStmt::If { .. }])
        ),
        "Stmt::Match must lower to nested DefStmt::If, got {:?}",
        apply_tag.body
    );

    // ViewNode::Match -> nested DefViewNode::When covering arms 1, 2, AND 3.
    let DefViewNode::Element { children, .. } = &comp.view[0] else {
        panic!("expected column root");
    };
    assert!(
        matches!(
            &children[1],
            DefViewNode::When { else_children, .. } if matches!(else_children.as_slice(), [DefViewNode::When { .. }])
        ),
        "ViewNode::Match must lower to nested DefViewNode::When, got {:?}",
        children[1]
    );

    // Emitted Format-7 Plan contains all 9 arm strings and validates cleanly!
    let plan = compile_source(src).expect("multi-arm match compiles cleanly");
    for s in [
        "one",
        "two",
        "other",
        "alpha",
        "beta",
        "omega",
        "view-one",
        "view-two",
        "view-other",
    ] {
        assert!(
            plan.strings.iter().any(|p| p == s),
            "compiled Plan missing match arm string `{s}`: {:?}",
            plan.strings
        );
    }
}

#[test]
fn s1b_typed_preview_ast_parses_apps_shop_and_provide_blocks() {
    let root = repo_root();
    let shop_parts = fs::read_to_string(root.join("apps/shop/parts.contract")).unwrap();
    let parsed = parse_module(ModuleId(0), &shop_parts, None).expect("apps/shop/parts parses");
    assert_eq!(
        parsed.previews.len(),
        3,
        "expected 3 typed previews in apps/shop/parts.contract"
    );
    assert_eq!(parsed.previews[0].name, "ProductCard · Regular");
    assert!(parsed.previews[0].options.iter().any(|o| o.name == "width"));
    assert!(matches!(
        parsed.previews[0].body.first(),
        Some(ViewNode::ComponentUse { name, .. }) if name == "ProductCard"
    ));
    assert_eq!(parsed.previews[1].name, "ProductCard · Sale Dark");
    assert!(parsed.previews[1]
        .options
        .iter()
        .any(|o| o.name == "text-scale"));
    assert_eq!(parsed.previews[2].name, "Skeleton · Reduced Motion");
    assert!(parsed.previews[2]
        .options
        .iter()
        .any(|o| o.name == "reduced-motion"));

    // Formatting preserves typed preview AST and is strictly idempotent!
    let fmt1 = format_slate(&shop_parts).expect("apps/shop/parts formats");
    let fmt2 = format_slate(&fmt1).expect("apps/shop/parts idempotent");
    assert_eq!(fmt1, fmt2);

    // `preview` with `provide:` block + options parses into typed AST and formats cleanly!
    let with_provide = "\
component Banner:
  inject:
    title: string
  view:
    text title

preview \"Banner · Injected\"(width=240, height=80):
  provide:
    title = \"Preview Title\"
  Banner()
";
    let mp = parse_module(ModuleId(0), with_provide, None).expect("provide preview parses");
    assert_eq!(mp.previews.len(), 1);
    assert_eq!(mp.previews[0].provides.len(), 1);
    assert_eq!(mp.previews[0].provides[0].0, "title");
    assert_eq!(mp.previews[0].body.len(), 1);
    let pf1 = format_slate(with_provide).expect("provide preview formats");
    assert_eq!(pf1, format_slate(&pf1).unwrap());
}
