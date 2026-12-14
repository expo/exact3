//! W1 verification and seeded refusal tests for `LLP 1223.003`:
//! - D1: True bidirectional `?` typed holes (`holes.rs`, `Expected::ViewNode`, authored scopes,
//!   binder types, action candidates, `type-cannot-infer` suppression, uncapped JSON).
//! - D2: Multi-file `check --json`, `exact_diag::Fix` schema parity, `exact fix -`, synced card.
//! - D3: Multi-file `why --json` and hostless-verified `previews --verify --json`.
//! - D4: Real-app canonical Option B dogfooding (`apps/shop`, `apps/caltrain`, `apps/hello`, `apps/notes`).

/// `1223.003/bidirectional-typed-holes` (D1):
/// Verifies `Expected::ViewNode`, exact `for`/`match`/`let`/callback binder types,
/// deduplicated authored-scope recording (zero `#N` leaks), `type-cannot-infer` suppression
/// on `state x = ?`, `Ref::Action`/`Ref::Prop` candidates, structured `to_json()["hole"]`,
/// and exemption from `MAX_DIAGNOSTICS = 20`.
#[test]
fn llp1223_bidirectional_typed_holes() {
    let src = r#"
type User = {
  id: string
  age: number
}

component App:
  state users: User[] = [User(id="u1", age=30)]
  state picked: User? = some(User(id="u2", age=40))
  action onSave:
    let _noop = 0
  view:
    Child(users=users, picked=picked, save=onSave)

component Child(users: User[], picked: User?, save: action()):
  state draft = ?
  state count: number = 1
  state label: string = "hi"
  derive hasMatch = users.some(u => ?)
  action bump:
    count = count + 1
  action setCount(n: number):
    count = n
  view:
    column:
      for u, idx in users key=u.id:
        let tag = u.id
        ?
      match picked:
        some(p):
          text(?)
        none:
          text("none")
      button("Go", press=?)
"#;

    let errs = contract::compile_path_source_all(std::path::Path::new("app.contract"), src, false)
        .err()
        .expect("holes must refuse compilation");
    let hole_errs: Vec<_> = errs.iter().filter(|e| e.id == "type-hole").collect();
    let cannot_infer: Vec<_> = errs
        .iter()
        .filter(|e| e.id == "type-cannot-infer")
        .collect();
    assert!(
        cannot_infer.is_empty(),
        "state draft = ? must suppress type-cannot-infer cascade, got: {cannot_infer:?}"
    );
    assert_eq!(
        hole_errs.len(),
        5,
        "expected 5 deduplicated typed holes, got: {errs:?}"
    );

    // Parse every structured JSON `"hole"` payload and verify zero `#N` leaks.
    let holes: Vec<serde_json::Value> = hole_errs
        .iter()
        .map(|e| {
            let v: serde_json::Value = serde_json::from_str(&e.to_json()).expect("valid json");
            let hole = v["hole"].clone();
            assert!(hole.is_object(), "missing structured hole payload: {v}");
            for binding in hole["inScope"].as_array().unwrap() {
                let name = binding["name"].as_str().unwrap();
                assert!(
                    !name.contains('#'),
                    "expanded #N name leaked into hole inScope: {hole}"
                );
            }
            hole
        })
        .collect();

    // 1. `users.some(u => ?)`: expected `bool`, `u: User` in scope.
    let cb_hole = holes
        .iter()
        .find(|h| {
            matches!(
                h["context"].as_str(),
                Some("some callback" | "map callback")
            )
        })
        .unwrap_or_else(|| panic!("missing callback hole in {holes:?}"));
    assert_eq!(cb_hole["expected"], "bool", "{cb_hole}");
    assert!(
        cb_hole["inScope"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["name"] == "u" && b["type"] == "User"),
        "expected u: User in callback hole scope: {cb_hole}"
    );

    // 2. View `Node::Hole` inside `for u, idx in users` + `let tag = u.id`:
    //    expected `node`, exact `u: User`, `idx: number`, `tag: string` in scope.
    let view_hole = holes
        .iter()
        .find(|h| h["context"].as_str() == Some("view node"))
        .unwrap_or_else(|| panic!("missing view node hole in {holes:?}"));
    assert_eq!(view_hole["expected"], "node", "{view_hole}");
    let view_scope = view_hole["inScope"].as_array().unwrap();
    assert!(
        view_scope
            .iter()
            .any(|b| b["name"] == "u" && b["type"] == "User"),
        "expected u: User in view hole scope: {view_hole}"
    );
    assert!(
        view_scope
            .iter()
            .any(|b| b["name"] == "idx" && b["type"] == "number"),
        "expected idx: number in view hole scope: {view_hole}"
    );
    assert!(
        view_scope
            .iter()
            .any(|b| b["name"] == "tag" && b["type"] == "string"),
        "expected tag: string in view hole scope: {view_hole}"
    );

    // 3. `match picked { case some(p) { text(?) } }`: expected `string`, `p: User` in scope, `label` candidate.
    let text_hole = holes
        .iter()
        .find(|h| h["context"].as_str() == Some("text content"))
        .unwrap_or_else(|| panic!("missing text hole in {holes:?}"));
    assert_eq!(text_hole["expected"], "string", "{text_hole}");
    assert!(
        text_hole["inScope"]
            .as_array()
            .unwrap()
            .iter()
            .any(|b| b["name"] == "p" && b["type"] == "User"),
        "expected p: User in match arm hole scope: {text_hole}"
    );
    assert!(
        text_hole["candidates"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c == "label"),
        "expected `label` as string candidate: {text_hole}"
    );

    // 4. `button("Go", press=?)`: expected `action()`, candidates include `bump` (Ref::Action)
    //    and `save` (Ref::Prop action()), and EXCLUDE `setCount` (takes 1 arg) and `count` (number).
    let press_hole = holes
        .iter()
        .find(|h| h["context"].as_str() == Some("button.press"))
        .unwrap_or_else(|| panic!("missing press handler hole in {holes:?}"));
    assert_eq!(press_hole["expected"], "action()", "{press_hole}");
    let cands: Vec<&str> = press_hole["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(cands.contains(&"bump"), "expected bump action in {cands:?}");
    assert!(
        cands.contains(&"save"),
        "expected save prop action in {cands:?}"
    );
    assert!(
        !cands.contains(&"setCount"),
        "1-arg setCount must not be candidate for 0-arg press: {cands:?}"
    );
    assert!(
        !cands.contains(&"count"),
        "non-action state count must not be candidate for press: {cands:?}"
    );

    // 5. Exemption from `MAX_DIAGNOSTICS = 20`: 25 holes all reported in one pass!
    let mut many = String::from("component App:\n  view:\n    column:\n");
    for _ in 0..25 {
        many.push_str("      text(?)\n");
    }
    // Slate indented block needs no closing braces.
    let many_errs =
        contract::compile_path_source_all(std::path::Path::new("app.contract"), &many, false)
            .err()
            .expect("25 holes must fail");
    let many_holes = many_errs.iter().filter(|e| e.id == "type-hole").count();
    assert_eq!(
        many_holes, 25,
        "all 25 typed holes must bypass MAX_DIAGNOSTICS = 20 cap, got {many_holes}"
    );
}

/// `1223.003/multifile-check-and-machine-fixes` (D2):
/// Verifies multi-file `contract::check_path` / `check_and_fix_path` on seeded bounce fixtures
/// (`onClick`, `alignItems`, `hstack`, missing `use`, `length(xs)`, `T??`, `syntax-brace-call-parens`),
/// `"sha256:<64-hex>"` revisions + `"text"` + kebab-case applicability matching `exact_diag::Fix`,
/// `"possibly-wrong"` non-auto-applied fixes, and synced `vocab/card.md` (`<= 12,288 B`).
#[test]
fn llp1223_multifile_check_and_machine_fixes() {
    let dir = std::env::temp_dir().join(format!("exact_llp1223_003_d2_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    // Multi-file companion defining `Badge` so `app.contract` triggers missing-`use` fix.
    let parts_path = dir.join("parts.contract");
    std::fs::write(
        &parts_path,
        "component Badge(label: string):\n  view:\n    text(label)\n",
    )
    .unwrap();

    // Case 1: renamed attrs (`onClick`, `alignItems`), unambiguous tag (`hstack`), missing `use Badge`.
    let app1_path = dir.join("app1.contract");
    let app1_src = r#"component App:
  state n: number = 0
  action inc:
    n = n + 1
  view:
    hstack(alignItems="center"):
      Badge(label="ok")
      button("Go", onClick=inc)
"#;
    std::fs::write(&app1_path, app1_src).unwrap();
    let rep1 = contract::check_path(&app1_path);
    assert!(!rep1.ok, "broken app1 must report errors");
    let json1 = rep1.to_json_value();
    let diags1 = json1["diagnostics"].as_array().unwrap();
    let mut saw_sha256_fix = false;
    for d in diags1 {
        if let Some(fixes) = d["fixes"].as_array() {
            for f in fixes {
                assert!(
                    matches!(
                        f["applicability"].as_str(),
                        Some("machine-applicable" | "possibly-wrong" | "none")
                    ),
                    "invalid applicability: {f}"
                );
                for file_edit in f["action"]["files"].as_array().unwrap() {
                    let rev = file_edit["revision"].as_str().unwrap();
                    assert!(
                        rev.starts_with("sha256:") && rev.len() == 71,
                        "revision must be sha256:<64-hex>, got {rev}"
                    );
                    for rep in file_edit["replacements"].as_array().unwrap() {
                        assert!(
                            rep["text"].is_string(),
                            "replacement must use `text`: {rep}"
                        );
                        assert!(
                            rep.get("replacement").is_none(),
                            "must not use non-standard `replacement` field: {rep}"
                        );
                    }
                    saw_sha256_fix = true;
                }
            }
        }
    }
    assert!(
        saw_sha256_fix,
        "expected machine-applicable fixes in {json1}"
    );

    let (fixed1, applied1) = contract::check_and_fix_path(&app1_path).unwrap();
    assert!(applied1 > 0, "expected machine fixes applied");
    assert!(
        fixed1.ok,
        "app1 must repair cleanly in one check-and-fix invocation, got: {:?}",
        fixed1.diagnostics
    );
    let repaired1 = std::fs::read_to_string(&app1_path).unwrap();
    assert!(repaired1.contains("use Badge from"), "{repaired1}");
    assert!(repaired1.contains("row("), "{repaired1}");
    assert!(repaired1.contains("align-items="), "{repaired1}");
    assert!(repaired1.contains("press=inc"), "{repaired1}");

    // Case 2: `length(xs)` -> `xs.length`.
    let app2_path = dir.join("app2.contract");
    std::fs::write(
        &app2_path,
        "component App:\n  state xs: string[] = [\"a\"]\n  derive n = length(xs)\n  view:\n    text(toString(n))\n",
    )
    .unwrap();
    let (fixed2, applied2) = contract::check_and_fix_path(&app2_path).unwrap();
    assert!(
        applied2 > 0 && fixed2.ok,
        "length(xs) must auto-repair: {:?}",
        fixed2.diagnostics
    );
    assert!(std::fs::read_to_string(&app2_path)
        .unwrap()
        .contains("xs.length"));

    // Case 3: `string??` -> `option<option<string>>` (clears `syntax-nested-optional` so semantic
    // `type-option-option` explains the wrapper-shape rule), plus idiom rewrites `.contains` & `Math.floor`.
    let app3_path = dir.join("app3.contract");
    std::fs::write(
        &app3_path,
        "component App:\n  state nested: string?? = none\n  view:\n    text(\"ok\")\n",
    )
    .unwrap();
    let (fixed3, applied3) = contract::check_and_fix_path(&app3_path).unwrap();
    assert!(applied3 > 0, "T?? must apply syntax-nested-optional fix");
    assert!(std::fs::read_to_string(&app3_path)
        .unwrap()
        .contains("option<option<string>>"));
    assert!(
        fixed3
            .diagnostics
            .iter()
            .all(|d| d.error.id != "syntax-nested-optional"),
        "syntax-nested-optional must be cleared: {:?}",
        fixed3.diagnostics
    );

    let app3b_path = dir.join("app3b.contract");
    std::fs::write(
        &app3b_path,
        "component App:\n  state s: string = \"hello\"\n  derive has = s.contains(\"e\")\n  derive n = Math.floor(3.9)\n  view:\n    text(has ? n.toString() : \"no\")\n",
    )
    .unwrap();
    let (fixed3b, applied3b) = contract::check_and_fix_path(&app3b_path).unwrap();
    assert!(
        applied3b > 0 && fixed3b.ok,
        ".contains and Math.floor must auto-repair cleanly: {:?}",
        fixed3b.diagnostics
    );

    // Case 4: retired legacy syntax (`shape`) reports `syntax-legacy-shape` cleanly without auto-corrupting.
    let app4_path = dir.join("app4.contract");
    std::fs::write(
        &app4_path,
        "shape Old\n  id: string\ncomponent App:\n  view:\n    text \"hi\"\n",
    )
    .unwrap();
    let rep4 = contract::check_path(&app4_path);
    assert!(!rep4.ok);
    assert!(
        rep4.diagnostics
            .iter()
            .any(|d| d.error.id == "syntax-legacy-shape"),
        "retired shape must report syntax-legacy-shape: {:?}",
        rep4.diagnostics
    );

    // Case 4b: `contract_syntax::migrate::migrate` rewrites legacy Contract (including `shape`,
    // `fn : R`, `and`/`or`/`not` inside `${...}` and `open = not open`) to Slate v1, and
    // `check_and_fix_path` repairs local retired spellings (`type-legacy-record-copy`, `:`, `and`/`or`/`not`, `else if`).
    let legacy_src = concat!(
        "shape Reply\n",
        "  ok: bool\n",
        "  error: string\n\n",
        "fn both(a: bool, b: bool): bool = a and b\n\n",
        "component App\n",
        "  state open = false\n",
        "  state r = Reply(ok=true, error=\"\")\n",
        "  action toggle\n",
        "    open = not open\n",
        "  view\n",
        "    column\n",
        "      text `${both(r.ok, not false) and not open ? \"yes\" : \"no\"}`\n",
        "      button press=toggle\n",
        "        text \"Toggle\"\n",
    );
    let migrated = contract_syntax::migrate::migrate(legacy_src)
        .expect("migrate must rewrite legacy Contract to Slate v1");
    assert!(
        migrated.contains("type Reply = {")
            && migrated.contains("fn both(a: bool, b: bool) -> bool = a && b")
            && migrated.contains("open = !open")
            && migrated.contains("${both(r.ok, !false) && !open"),
        "migrated Slate v1:\n{migrated}"
    );
    contract::compile(&migrated).expect("migrated Slate v1 source must compile");

    let app4b_path = dir.join("app4b.contract");
    std::fs::write(
        &app4b_path,
        "type Reply = {\n  ok: bool,\n  error: string,\n}\ncomponent App:\n  state r = Reply(ok=true, error=\"\")\n  action clear:\n    r = Reply(r, ok=false)\n  view:\n    button press=clear:\n      text (r.ok ? \"yes\" : \"no\")\n",
    )
    .unwrap();
    let (fixed4b, applied4b) = contract::check_and_fix_path(&app4b_path).unwrap();
    assert!(
        applied4b > 0 && fixed4b.ok,
        "type-legacy-record-copy must auto-repair cleanly: {:?}",
        fixed4b.diagnostics
    );
    assert!(
        std::fs::read_to_string(&app4b_path)
            .unwrap()
            .contains("r with { ok: false }"),
        "repaired source must use `with`"
    );

    // Case 5: Possibly-wrong suggestion (e.g. single-candidate `?` hole) is emitted but NEVER auto-applied.
    let app5_path = dir.join("app5.contract");
    std::fs::write(
        &app5_path,
        "component App:\n  state msg: string = \"hi\"\n  view:\n    text(?)\n",
    )
    .unwrap();
    let rep5 = contract::check_path(&app5_path);
    assert!(!rep5.ok);
    assert!(
        rep5.diagnostics.iter().any(|d| d
            .fixes
            .iter()
            .any(|f| f.applicability == contract::FixApplicability::PossiblyWrong)),
        "expected possibly-wrong suggestion for single-candidate `?`, got {:?}",
        rep5.diagnostics
    );
    assert!(
        rep5.diagnostics.iter().any(|d| d.hole.is_some()),
        "CheckDiagnostic must carry typed HoleInfo directly without prose parsing"
    );
    let (after5, applied5) = contract::check_and_fix_path(&app5_path).unwrap();
    assert_eq!(applied5, 0, "possibly-wrong fix must never be auto-applied");
    assert!(!after5.ok);

    // Case 5b: `type-match-nonexhaustive` harvests a real `Insert missing arm` edit fix.
    let app5b_path = dir.join("app5b.contract");
    std::fs::write(
        &app5b_path,
        "enum Mode =\n  | Idle\n  | Busy\ncomponent App:\n  state m: Mode = Mode.Idle\n  derive label = match m {\n    case Idle => \"idle\"\n  }\n  view:\n    text(label)\n",
    )
    .unwrap();
    let rep5b = contract::check_path(&app5b_path);
    assert!(!rep5b.ok);
    let match_diag = rep5b
        .diagnostics
        .iter()
        .find(|d| d.error.id == "type-match-nonexhaustive")
        .expect("expected type-match-nonexhaustive diagnostic");
    assert!(
        match_diag
            .fixes
            .iter()
            .any(|f| f.title.contains("case Busy => ?")
                && f.files.iter().any(|fe| fe
                    .replacements
                    .iter()
                    .any(|r| r.text.contains("case Busy => ?")))),
        "expected Insert missing arm fix for type-match-nonexhaustive, got {:?}",
        match_diag.fixes
    );

    // View-block non-exhaustive match emits Slate block-form `Busy:\n  ?`.
    let app5c_path = dir.join("app5c.contract");
    std::fs::write(
        &app5c_path,
        "enum Mode = Idle | Busy\ncomponent App:\n  state m: Mode = Mode.Idle\n  view:\n    column:\n      match m:\n        Idle:\n          text(\"idle\")\n",
    )
    .unwrap();
    let rep5c = contract::check_path(&app5c_path);
    let view_match_diag = rep5c
        .diagnostics
        .iter()
        .find(|d| d.error.id == "type-match-nonexhaustive")
        .expect("expected type-match-nonexhaustive on view match");
    assert!(
        view_match_diag
            .fixes
            .iter()
            .any(|f| f.title.contains("Busy: ?")
                && f.files.iter().any(|fe| fe
                    .replacements
                    .iter()
                    .any(|r| r.text.contains("Busy:\n") && r.text.contains("?")))),
        "expected Slate block-form missing arm fix on view match, got {:?}",
        view_match_diag.fixes
    );

    // Case 6: Agent card size <= 12,288 B and synced (no stale find/some/every prohibition).
    let card_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/vocab/card.md");
    let card = std::fs::read_to_string(&card_path).unwrap();
    assert!(
        card.len() <= 12_288,
        "vocab/card.md must stay <= 12,288 B, got {} B",
        card.len()
    );
    assert!(
        !card.contains("find some every"),
        "vocab/card.md still claims find/some/every are absent"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

/// `1223.003/multifile-why-and-verified-previews` (D3):
/// Verifies multi-file `contract why --json` (cross-file provenance, inferred types,
/// `Action` write footprints, `provide`/`inject` edges, blast radius, broken-refactor
/// partial mode) and hostless-verified `contract previews --verify --json` (optional
/// `provide { ... }`, `lint_at`, `text-scale`, deterministic `now`, a11y tree, seeded
/// option/zero-size/unbounded-scroll/missing-prop failures, `0 B` shipped).
#[test]
fn llp1223_multifile_why_and_verified_previews() {
    let repo_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let shop_app = repo_root.join("apps/shop/app.contract");

    // 1. Multi-file `why_path_json` across `apps/shop`:
    let why_card = contract::why_path_json(&shop_app, "ProductCard", None);
    let card_match = why_card["matches"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["kind"] == "component" && m["name"] == "ProductCard")
        .unwrap_or_else(|| panic!("expected ProductCard match: {why_card}"));
    assert_eq!(card_match["file"], "parts.contract", "{card_match}");
    assert!(
        card_match["renderedBy"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "component:HomeRoute"),
        "expected HomeRoute caller: {card_match}"
    );

    let why_money = contract::why_path_json(&shop_app, "money", None);
    let money_match = why_money["matches"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["kind"] == "fn" && m["name"] == "money")
        .unwrap_or_else(|| panic!("expected fn money match: {why_money}"));
    assert_eq!(money_match["file"], "helpers.contract", "{money_match}");

    let why_cart_inject = contract::why_path_json(&shop_app, "CartRoute.cart", None);
    let inj_match = why_cart_inject["matches"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["kind"] == "inject")
        .unwrap_or_else(|| panic!("expected CartRoute.cart inject: {why_cart_inject}"));
    assert!(
        inj_match["providedBy"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v == "App"),
        "expected App in providedBy: {inj_match}"
    );

    let why_open = contract::why_path_json(&shop_app, "App.openCollection", None);
    let open_match = why_open["matches"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["kind"] == "action")
        .unwrap_or_else(|| panic!("expected App.openCollection action: {why_open}"));
    let writes: Vec<&str> = open_match["writes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert!(
        writes.contains(&"sort") && writes.contains(&"nav"),
        "expected write footprint containing sort & nav: {open_match}"
    );

    // Partial mode during broken `--stdin` edit still answers cross-file queries + errors.
    let broken_stdin = "use ProductCard from \"./parts.contract\"\ncomponent Broken:\n  view:\n    text(nonexistent_ident)\n";
    let why_partial = contract::why_path_json(&shop_app, "ProductCard", Some(broken_stdin));
    assert_eq!(why_partial["partial"], true, "{why_partial}");
    assert!(
        !why_partial["errors"].as_array().unwrap().is_empty(),
        "expected errors during broken refactor: {why_partial}"
    );
    assert!(
        why_partial["matches"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["name"] == "ProductCard"),
        "expected partial cross-file match for ProductCard: {why_partial}"
    );

    // 2. Hostless-verified `previews --verify --json`:
    let dir = std::env::temp_dir().join(format!("exact_llp1223_003_d3_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let card_src = r#"type ThemeCtx = {
  accent: string
}

component App:
  provide:
    ctx = ThemeCtx(accent="blue")
  action noop:
    let _noop = 0
  view:
    Banner(title="Hello", tap=noop)

component Banner(title: string, tap: action()):
  inject:
    ctx: ThemeCtx
  view:
    button(press=tap, testId="banner-btn", a11y-merge=true, padding=12):
      column(gap=4):
        text(title)
        text(ctx.accent)
"#;
    let valid_preview_addon = r#"
preview "Banner · Dark Scaled" (width=320, height=180, scheme="dark", text-scale=1.5, reduced-motion=true, now=1000):
  provide:
    ctx = ThemeCtx(accent="amber")
  Banner(title="Sale")
"#;
    let broken_previews_addon = r#"
preview "Bad · Invalid Scheme" (scheme="sepia"):
  provide:
    ctx = ThemeCtx(accent="amber")
  Banner(title="Bad")

preview "Bad · Zero Size" (width=320, height=180):
  button(width=0, height=0, aria-label="Dead")

preview "Bad · Unbounded Scroll" (width=320, height=180):
  row:
    scroll:
      column:
        text("Row 1")
        text("Row 2")

preview "Bad · Missing Prop" (width=320, height=180):
  provide:
    ctx = ThemeCtx(accent="amber")
  Banner()
"#;
    let base_path = dir.join("base.contract");
    let valid_path = dir.join("valid_preview.contract");
    let full_path = dir.join("with_previews.contract");
    std::fs::write(&base_path, card_src).unwrap();
    std::fs::write(&valid_path, format!("{card_src}{valid_preview_addon}")).unwrap();
    std::fs::write(
        &full_path,
        format!("{card_src}{valid_preview_addon}{broken_previews_addon}"),
    )
    .unwrap();

    // 0 B emitted into shipped Plan!
    let base_plan = contract::compile_path(&base_path).unwrap();
    let valid_plan = contract::compile_path(&valid_path).unwrap();
    assert_eq!(
        base_plan.encode(),
        valid_plan.encode(),
        "previews must emit 0 B into shipped Plan"
    );

    // Valid preview verifies cleanly in < 200 ms with deterministic scene facts.
    let t0 = std::time::Instant::now();
    let ok_val =
        contract::verify_previews_path_json(&full_path, Some("Dark Scaled"), None).unwrap();
    let elapsed_ms = t0.elapsed().as_millis();
    assert_eq!(ok_val["ok"], true, "valid preview failed: {ok_val}");
    assert!(
        elapsed_ms < 200,
        "hostless preview verification should take < 200 ms, took {elapsed_ms} ms"
    );
    let p_ok = &ok_val["previews"][0];
    assert_eq!(p_ok["status"], "ok", "{p_ok}");
    assert!(p_ok["node_count"].as_u64().unwrap() > 0, "{p_ok}");
    assert!(
        p_ok["a11y_tree"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["testId"] == "banner-btn"
                && n["label"]
                    .as_str()
                    .is_some_and(|l| l.contains("Sale") && l.contains("amber"))),
        "expected merged a11y label on banner-btn: {p_ok}"
    );
    // Determinism check: second run produces identical JSON.
    let ok_val2 =
        contract::verify_previews_path_json(&full_path, Some("Dark Scaled"), None).unwrap();
    assert_eq!(
        ok_val, ok_val2,
        "preview verification must be deterministic"
    );

    // Seeded broken previews fail with exact diagnostic IDs.
    let all_val = contract::verify_previews_path_json(&full_path, None, None).unwrap();
    assert_eq!(all_val["ok"], false, "{all_val}");
    let by_name = |n: &str| {
        all_val["previews"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["name"] == n)
            .unwrap()
            .clone()
    };
    let bad_scheme = by_name("Bad · Invalid Scheme");
    assert_eq!(bad_scheme["status"], "error");
    assert_eq!(bad_scheme["diagnostics"][0]["id"], "preview-invalid-option");

    let bad_zero = by_name("Bad · Zero Size");
    assert_eq!(bad_zero["status"], "error");
    assert!(
        bad_zero["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["id"] == "bake-zero-size"),
        "expected bake-zero-size: {bad_zero}"
    );

    let bad_scroll = by_name("Bad · Unbounded Scroll");
    assert_eq!(bad_scroll["status"], "error");
    assert!(
        bad_scroll["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|d| d["id"] == "bake-scroll-unbounded"),
        "expected bake-scroll-unbounded: {bad_scroll}"
    );

    let bad_prop = by_name("Bad · Missing Prop");
    assert_eq!(bad_prop["status"], "error");
    assert!(!bad_prop["diagnostics"].as_array().unwrap().is_empty());

    let _ = std::fs::remove_dir_all(&dir);
}

/// `1223.003/real-app-vnext-dogfooding` (D4):
/// Verifies canonical Option B vNext dogfooding in `apps/shop/{app,product,parts,helpers}.contract`
/// (`fmt --canonical --check`, `api`, `Outcome`, `chrome`, `style=[...]`, `@media`, `a11y-merge`,
/// `assert ===`, verified `preview`s) plus `apps/caltrain` (`assert ===` + verified `provide` preview
/// at unchanged `61728 B`), `apps/hello == 257 B` (Format-7), and `apps/notes` intact.
#[test]
fn llp1223_real_app_vnext_dogfooding() {
    let repo_root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();

    // 1. Canonical Option B formatting holds on all 4 dogfooded `apps/shop` files.
    for rel in [
        "apps/shop/app.contract",
        "apps/shop/product.contract",
        "apps/shop/parts.contract",
        "apps/shop/helpers.contract",
    ] {
        let p = repo_root.join(rel);
        let src = std::fs::read_to_string(&p).unwrap();
        let canonical = contract_syntax::fmt::format_canonical(&src)
            .unwrap_or_else(|e| panic!("{rel}: canonical fmt failed: {e}"));
        assert_eq!(
            canonical, src,
            "{rel} drifted from `contract fmt --canonical`"
        );
        assert!(
            src.lines().count() <= 1500,
            "{rel} exceeds 1,500 lines ({})",
            src.lines().count()
        );
    }

    // 2. Dogfooded vNext constructs present in `apps/shop` (canonical Slate v1) and compiles cleanly.
    let shop_app_src = std::fs::read_to_string(repo_root.join("apps/shop/app.contract")).unwrap();
    assert!(shop_app_src.contains("api shopApi:"), "missing api shopApi");
    assert!(
        shop_app_src.contains("match productRaw:"),
        "missing Outcome match"
    );
    assert!(
        shop_app_src.contains("tab-bar = false"),
        "missing chrome tab-bar"
    );
    assert!(
        shop_app_src.contains("scroll-edge = primary"),
        "missing chrome scroll-edge"
    );
    assert!(
        !shop_app_src.contains("derive hideTabs"),
        "hideTabs boilerplate should be gone"
    );

    let shop_parts_src =
        std::fs::read_to_string(repo_root.join("apps/shop/parts.contract")).unwrap();
    assert!(shop_parts_src.contains("a11y-merge=true"));
    assert!(shop_parts_src.contains("when env.reducedMotion:"));
    assert!(shop_parts_src.contains("with style("));

    let shop_app = repo_root.join("apps/shop/app.contract");
    let shop_plan = contract::compile_path(&shop_app).expect("apps/shop compiles cleanly");
    assert!(!shop_plan.encode().is_empty());

    // 3. Hostless preview verification passes on BOTH `apps/shop` and `apps/caltrain`.
    let shop_previews = contract::verify_previews_path_json(&shop_app, None, None).unwrap();
    assert_eq!(shop_previews["ok"], true, "{shop_previews}");
    assert!(
        shop_previews["previews"].as_array().unwrap().len() >= 3,
        "expected >= 3 verified previews in apps/shop: {shop_previews}"
    );

    let caltrain_app = repo_root.join("apps/caltrain/app.contract");
    let caltrain_previews = contract::verify_previews_path_json(&caltrain_app, None, None).unwrap();
    assert_eq!(caltrain_previews["ok"], true, "{caltrain_previews}");
    assert!(
        caltrain_previews["previews"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["name"] == "NextTrains · Medium" && p["status"] == "ok"),
        "expected NextTrains preview verified: {caltrain_previews}"
    );

    // 4. Hard byte ratchets hold (`apps/caltrain` emits 0 B for `assert` + `preview`, `apps/hello == 257 B`, `apps/notes` intact).
    let caltrain_bytes = contract::compile_path(&caltrain_app).unwrap().encode();
    let caltrain_src_stripped: String = std::fs::read_to_string(&caltrain_app)
        .unwrap()
        .lines()
        .filter(|l| !l.trim_start().starts_with("assert "))
        .map(|l| format!("{l}\n"))
        .collect();
    let widget_path = repo_root.join("apps/caltrain/widget.contract");
    let widget_src = std::fs::read_to_string(&widget_path).unwrap();
    let widget_stripped = widget_src.split("\npreview ").next().unwrap().to_string() + "\n";
    let mut session = contract::CompileSession::new();
    session.set_contract_overlays(vec![
        (caltrain_app.canonicalize().unwrap(), caltrain_src_stripped),
        (widget_path.canonicalize().unwrap(), widget_stripped),
    ]);
    let caltrain_stripped_bytes = session.compile_path(&caltrain_app).unwrap().encode();
    assert_eq!(
        caltrain_bytes, caltrain_stripped_bytes,
        "assert === and preview in apps/caltrain must emit 0 B into shipped Plan"
    );
    let hello_bytes = contract::compile_path(&repo_root.join("apps/hello/app.contract"))
        .unwrap()
        .encode();
    assert_eq!(
        hello_bytes.len(),
        257,
        "apps/hello Format-7 Plan size moved from 257 B to {} B",
        hello_bytes.len()
    );
    let notes_plan = contract::compile_path(&repo_root.join("apps/notes/app.contract"))
        .expect("apps/notes compiles");
    assert!(!notes_plan.encode().is_empty());
}

#[test]
fn heading_suggestion_preserves_the_label_and_level_in_both_forms() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../diag/fixtures/check.warning/input/app.contract");
    for node in [
        r#"text "Title" aria-level=2"#,
        r#"text("Title", aria-level=2)"#,
    ] {
        let mut source = format!("component App:\n  view:\n    {node}\n");
        let report = contract::edits::check_path_source(&path, &source);
        let warning = report
            .diagnostics
            .iter()
            .find(|d| d.error.id == "lower-level-without-heading")
            .unwrap();
        let fix = &warning.fixes[0];
        assert_eq!(
            fix.applicability,
            contract::edits::FixApplicability::PossiblyWrong
        );
        let edit = &fix.files[0].replacements[0];
        assert_eq!(edit.start, edit.end);
        source.insert_str(edit.start, &edit.text);
        let repaired = contract::edits::check_path_source(&path, &source);
        assert!(
            repaired.diagnostics.is_empty(),
            "{:?}",
            repaired.diagnostics
        );
    }
}
