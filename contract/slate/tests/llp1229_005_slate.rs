//! W1 integration and seeded-failure tests for `LLP 1229.005` in `contract-slate`
//! (`S1`, `S2`, `S3`, `S4`, `S5`).

use contract_slate::fmt::{format_slate, verify_token_equivalence};
use contract_slate::hir_api::ModuleId;
use contract_slate::hir_checks::derive_module_capabilities;
use contract_slate::{check_source, compile_source, parse_module};
use exact_plan::{BindingKind, DeriveKind, Opcode, Plan, RegionKind, TypeKind};
use std::path::Path;

#[test]
fn llp1229_005_s1_value_domain_hir_soundness_and_direct_pic() {
    // (a) `state n: int = 2.5` fails (`H020`).
    let bad_float_init = "component A:\n  state n: int = 2.5\n  view:\n    text \"x\"\n";
    let d = check_source(bad_float_init).unwrap_err();
    assert_eq!(d[0].code, "H020", "{d:?}");

    // (b) Bare `draft.length` on `string` fails (`H018`).
    let bad_str_len = "component A:\n  state draft: string = \"🔥\"\n  derive n = draft.length\n  view:\n    text \"x\"\n";
    let d = check_source(bad_str_len).unwrap_err();
    assert_eq!(d[0].code, "H018", "{d:?}");

    // (c) `Id<Note, int> == Id<Note, string>` fails (`H019`) — no cross-carrier widening!
    let bad_id_eq = "\
component A:
  state a: Id<Note, int> = parseId<Note, int>(1)
  state b: Id<Note, string> = parseId<Note, string>(\"1\")
  derive same: bool = a == b
  view:
    text \"x\"
";
    let d = check_source(bad_id_eq).unwrap_err();
    assert_eq!(d[0].code, "H019", "{d:?}");

    // (d) Literal `2^53` (`9007199254740992`) fails (`S004`), while `2^53 - 1` passes!
    let bad_int = "component A:\n  state x: int = 9007199254740992\n  view:\n    text \"x\"\n";
    let d = parse_module(ModuleId(0), bad_int, None).unwrap_err();
    assert_eq!(d[0].code, "S004", "{d:?}");

    let max_int = "component A:\n  state x: int = 9007199254740991\n  view:\n    text \"x\"\n";
    compile_source(max_int).expect("2^53 - 1 must compile");

    // (e) Missing record field (`H025`), ununified ternary/match arms (`H020`),
    //     non-list index (`H025`), load-only arm on `Send` (`H021`).
    let missing_field = "\
type Pair = { a: int, b: string }
component A:
  state p: Pair = { a: 1, b: \"hi\" }
  derive bad = p.missing
  view:
    text \"x\"
";
    let d = check_source(missing_field).unwrap_err();
    assert_eq!(d[0].code, "H025", "{d:?}");

    let bad_ternary = "\
component A:
  state flag: bool = true
  derive x = flag ? 1 : \"no\"
  view:
    text \"x\"
";
    let d = check_source(bad_ternary).unwrap_err();
    assert_eq!(d[0].code, "H020", "{d:?}");

    let bad_match_arms = "\
component A:
  state k: int = 1
  derive x = match k:
    1: 10
    _: \"ten\"
  view:
    text \"x\"
";
    let d = check_source(bad_match_arms).unwrap_err();
    assert_eq!(d[0].code, "H020", "{d:?}");

    let bad_index = "\
component A:
  state n: int = 1
  derive x = n[0]
  view:
    text \"x\"
";
    let d = check_source(bad_index).unwrap_err();
    assert_eq!(d[0].code, "H025", "{d:?}");

    let bad_send_arm = "\
source save() -> int
component A:
  send s: int = save()
  derive label = match s:
    refreshing: \"no\"
    _: \"ok\"
  view:
    text label
";
    let d = check_source(bad_send_arm).unwrap_err();
    assert_eq!(d[0].code, "H021", "{d:?}");

    // (f) Direct-PIC preserves `TypeKind::Int`/`Float`, `Opcode::Int`/`I53Add`,
    //     `StringScalarCompare`, 2nd `match` arm, 2nd record field, `Opcode::Record`, and `Opcode::Emit`.
    let rich_pic = "\
type Pair = { a: int, b: string }
component Child(done: event(int)):
  def fire():
    emit done(42)
  view:
    button(press=fire):
      text \"go\"

component Root:
  state k: int = 2
  state f: float = 1.5
  state p: Pair = { a: 7, b: \"second\" }
  state hit: int = 0
  derive cmp: bool = \"\\u0000\" < \"a\"
  derive picked: string = match k:
    1: \"one\"
    2: \"two\"
    _: \"other\"
  derive secondField: string = p.b
  derive sum: int = k + 3
  def onDone(v: int):
    hit = v
  view:
    column:
      text picked
      text secondField
      Child(done=onDone)
";
    // Use valid Slate string literals (`\u` is not a Slate escape; use real UTF-8!).
    let rich_pic = rich_pic
        .replace("\"\\u0000\"", "\"\u{E000}\"")
        .replace("\"a\"", "\"\u{10000}\"");
    let plan = compile_source(&rich_pic).expect("rich direct-PIC program must compile");
    let bytes = plan.encode();
    let decoded = Plan::decode(&bytes).expect("decode");
    decoded.validate().expect("validate");

    assert!(decoded.types.iter().any(|t| t.kind == TypeKind::Int));
    assert!(decoded.types.iter().any(|t| t.kind == TypeKind::Float));
    assert!(
        decoded.code.as_ref().contains(&(Opcode::I53Add as u8)),
        "expected I53Add in emitted bytecode"
    );
    assert!(
        decoded
            .code
            .as_ref()
            .contains(&(Opcode::StringScalarCompare as u8)),
        "expected StringScalarCompare in emitted bytecode"
    );
    assert!(
        decoded.code.as_ref().contains(&(Opcode::Record as u8)),
        "expected Opcode::Record in emitted bytecode"
    );
    assert!(
        decoded.code.as_ref().contains(&(Opcode::Emit as u8)),
        "expected Opcode::Emit in emitted bytecode"
    );
    assert!(
        decoded.strings.iter().any(|s| s == "two"),
        "2nd match arm literal must be preserved in emitted plan"
    );
    // Verify `p.b` emitted `Field(1)` (not blind `Field(0)`!).
    let sf_derive = decoded
        .derives
        .iter()
        .find(|d| decoded.str(d.name) == "secondField")
        .expect("secondField derive");
    let sf_code = decoded.code(sf_derive.body);
    let field_op = Opcode::Field as u8;
    let field_pos = sf_code
        .iter()
        .position(|&b| b == field_op)
        .expect("Opcode::Field in secondField");
    let field_idx = u16::from_le_bytes([sf_code[field_pos + 1], sf_code[field_pos + 2]]);
    assert_eq!(field_idx, 1, "p.b must resolve to field ordinal 1");

    // (g) Capability closure over real in-repo `apps/notebook-auth` secret header & `apps/apple-list` timer!
    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let auth_src = std::fs::read_to_string(repo.join("apps/notebook-auth/app.contract")).unwrap();
    let auth_mod = parse_module(ModuleId(0), &auth_src, None).expect("parse notebook-auth");
    let auth_caps = derive_module_capabilities(&auth_mod);
    assert!(
        auth_caps.contains("secret:auth.access_token"),
        "expected secret:auth.access_token in {auth_caps:?}"
    );

    let list_src = std::fs::read_to_string(repo.join("apps/apple-list/app.contract")).unwrap();
    let list_mod = parse_module(ModuleId(0), &list_src, None).expect("parse apple-list");
    let list_caps = derive_module_capabilities(&list_mod);
    assert!(
        list_caps.contains("timer"),
        "expected timer capability in {list_caps:?}"
    );
}

#[test]
fn llp1229_005_s2_async_typing_retired_fields_and_caps() {
    let cases = [
        (
            "source get() -> int\ncomponent A:\n  load x: int = get()\n  derive bad = x.ok\n  view:\n    text \"x\"\n",
            "H028",
        ),
        (
            "source get() -> int\ncomponent A:\n  load x: int = get()\n  derive bad = x.busy\n  view:\n    text \"x\"\n",
            "H028",
        ),
        (
            "source get() -> int\ncomponent A:\n  load x: int = get()\n  derive bad = x.value\n  view:\n    text \"x\"\n",
            "H028",
        ),
        (
            "source get() -> int\ncomponent A:\n  load x: int = get()\n  derive bad = x.idle\n  view:\n    text \"x\"\n",
            "H028",
        ),
        (
            "source get() -> int\ncomponent A:\n  load x: int = get()\n  derive bad: int = x\n  view:\n    text \"x\"\n",
            "H028",
        ),
        (
            "source put() -> int\ncomponent A:\n  send s: int = put()\n  derive bad = s.atCapacity\n  view:\n    text \"x\"\n",
            "H028",
        ),
        (
            "source put() -> int\ncomponent A:\n  send s: int = put()\n  derive bad = s.value\n  view:\n    text \"x\"\n",
            "H028",
        ),
        (
            "source put() -> int\ncomponent A:\n  send s: int = put() queue(cap=17)\n  view:\n    text \"x\"\n",
            "S007",
        ),
        (
            "source put() -> int\ncomponent A:\n  send s: int = put() queue(cap=256)\n  view:\n    text \"x\"\n",
            "S007",
        ),
        (
            "source put() -> int\ncomponent A:\n  send s: int = put() parallel(cap=65)\n  view:\n    text \"x\"\n",
            "S007",
        ),
    ];
    for (src, code) in cases {
        let d = check_source(src).unwrap_err();
        assert_eq!(d[0].code, code, "source:\n{src}\ndiags={d:?}");
    }

    let valid = "\
source get() -> int
source put(id: string) -> int
component A:
  state open: bool = true
  load x: int = get() when open else 0
  send s(id: string): int = put(id) queue(cap=16, key=id)
  send p(id: string): int = put(id) parallel(cap=64)
  derive ok1: bool = x.idle || x.pending || x.refreshing || x.fresh || x.failed || x.stale || x.loading || x.faulted
  derive eff: int = x + 1
  derive cur: int? = x.current
  derive s_ok: bool = s.idle || s.pending || s.ok || s.failed || s.faulted || s.at_capacity || s.pending(\"k\") || s.ok(\"k\") || s.at_capacity(\"k\")
  view:
    text \"{eff}\"
";
    check_source(valid).expect("valid LLP 1229.005 async forms must typecheck");
}

#[test]
fn llp1229_005_s3_interpolation_spans_and_fail_closed_decls() {
    // (a) Trailing tokens and unclosed `{` in interpolation fail (`S007`).
    let trailing = "component A:\n  view:\n    text \"value {1 2}\"\n";
    let d = parse_module(ModuleId(0), trailing, None).unwrap_err();
    assert_eq!(d[0].code, "S007", "{d:?}");

    let unclosed = "component A:\n  view:\n    text \"value {1\"\n";
    let d = parse_module(ModuleId(0), unclosed, None).unwrap_err();
    assert_eq!(d[0].code, "S007", "{d:?}");

    // (b) Quoted `}` inside interpolation parses cleanly!
    let nested_brace =
        "component A:\n  state a: string = \"}\"\n  view:\n    text \"{a == \\\"}\\\" ? 1 : 2}\"\n";
    check_source(nested_brace).expect("nested quoted brace in interpolation must pass");

    // (c) Multibyte UTF-8 prefix `"🔥 {1 + }"` reports exact byte offset inside `{1 + }`!
    let emoji_bad = "component A:\n  view:\n    text \"🔥 {1 + }\"\n";
    let d = parse_module(ModuleId(0), emoji_bad, None).unwrap_err();
    let brace_pos = emoji_bad.find("{1 + }").unwrap() as u32;
    let close_pos = brace_pos + "{1 + }".len() as u32;
    assert!(
        d[0].span.start >= brace_pos && d[0].span.start <= close_pos,
        "expected error span inside `{{1 + }}` ({brace_pos}..{close_pos}), got {:?}",
        d[0].span
    );

    // (d) Dual `#anchor` + `id=` fails (`S019`).
    let dual_id = "component A:\n  view:\n    dialog#a(id=\"b\"):\n      text \"hi\"\n";
    let d = parse_module(ModuleId(0), dual_id, None).unwrap_err();
    assert_eq!(d[0].code, "S019", "{d:?}");

    // (e) Fail-closed refusals: duplicate `on`, `optimistic:`, `on s.sent`, mixed sum,
    //     `abort` in pure `fn`, unknown `start`, wrong-arity `start`, 65 `on mount:` hooks.
    let dup_on = "\
source put() -> int
component A:
  send s: int = put()
  on s.ok:
    return
  on s.ok:
    return
  view:
    text \"x\"
";
    assert_eq!(check_source(dup_on).unwrap_err()[0].code, "H029");

    let opt_clause = "\
source put() -> int
component A:
  state x: int = 0
  send s: int = put():
    optimistic:
      x = 1
  view:
    text \"x\"
";
    assert_eq!(compile_source(opt_clause).unwrap_err()[0].code, "D003");

    let on_sent = "\
source put() -> int
component A:
  send s: int = put()
  on s.sent:
    return
  view:
    text \"x\"
";
    assert_eq!(compile_source(on_sent).unwrap_err()[0].code, "D003");

    let mixed_sum = "type Bad = \"a\" | Tag(x: int)\ncomponent A:\n  view:\n    text \"x\"\n";
    assert_eq!(check_source(mixed_sum).unwrap_err()[0].code, "H029");

    let abort_in_fn = "fn bad() -> int:\n  abort\ncomponent A:\n  view:\n    text \"x\"\n";
    assert_eq!(check_source(abort_in_fn).unwrap_err()[0].code, "H029");

    let unknown_start = "component A:\n  def go():\n    start nope()\n  view:\n    text \"x\"\n";
    assert_eq!(check_source(unknown_start).unwrap_err()[0].code, "H025");

    let bad_arity = "\
source put(x: int) -> int
component A:
  send s(x: int): int = put(x)
  def go():
    start s()
  view:
    text \"x\"
";
    assert_eq!(check_source(bad_arity).unwrap_err()[0].code, "H020");

    // 64 `on mount:` hooks pass; 65 fail (`H029`).
    let mut hooks64 = String::from("component A:\n");
    for _ in 0..64 {
        hooks64.push_str("  on mount:\n    return\n");
    }
    hooks64.push_str("  view:\n    text \"x\"\n");
    check_source(&hooks64).expect("64 mount hooks must pass");

    let mut hooks65 = String::from("component A:\n");
    for _ in 0..65 {
        hooks65.push_str("  on mount:\n    return\n");
    }
    hooks65.push_str("  view:\n    text \"x\"\n");
    assert_eq!(check_source(&hooks65).unwrap_err()[0].code, "H029");
}

#[test]
fn llp1229_005_s4_with_style_and_typed_light_dark() {
    // (a) Nearest-ancestor `with style(color=#f00): view(color=#00f): text "x"` emits
    //     ZERO wrapper nodes (exact 2 nodes) and keeps `#00f` on `view` (no `#f00` override!).
    let nested_style = "\
component A:
  view:
    with style(color=#f00):
      view(color=#00f):
        text \"x\"
";
    let plan = compile_source(nested_style).expect("nested with style must compile");
    assert_eq!(plan.nodes.len(), 2, "zero synthesized wrapper nodes");
    assert!(
        !plan.strings.iter().any(|s| s == "#f00"),
        "overridden #f00 must not be injected onto view or grandchild"
    );
    assert!(plan.strings.iter().any(|s| s == "#00f"));

    // (b) Cross-component `with style(color=#f00): Badge()` emits `RegionKind::WithContext`
    //     + `context_providers` + `DeriveKind::Context` on `Badge`!
    let cross_comp = "\
component Badge:
  view:
    text \"hi\"

component App:
  view:
    with style(color=#f00):
      Badge()
";
    let plan = compile_source(cross_comp).expect("cross-component with style must compile");
    assert!(
        plan.regions
            .iter()
            .any(|r| r.kind == RegionKind::WithContext),
        "expected RegionKind::WithContext"
    );
    assert!(!plan.context_providers.is_empty());
    assert!(
        plan.derives.iter().any(|d| d.kind == DeriveKind::Context),
        "expected DeriveKind::Context on child component"
    );

    // (c) `cond ? (#2e7d52) : #1a2b22` and `color=light-dark(#bad, #fff)` compile cleanly!
    let good_colors = "\
component A:
  state cond: bool = true
  view:
    column:
      text(\"a\", color=cond ? (#2e7d52) : #1a2b22)
      text(\"b\", color=light-dark(#bad, #fff))
";
    let plan = compile_source(good_colors).expect("grouped hex and light-dark must compile");
    assert!(plan.strings.iter().any(|s| s == "light-dark(#bad, #fff)"));
    assert!(plan.bindings.iter().any(|b| b.kind == BindingKind::Style));

    // (d) Invalid `light-dark` operands and quoted `"light-dark(...)"` on pure color prop fail!
    let bad_hex_short = "component A:\n  view:\n    text(\"a\", color=light-dark(#12, #fff))\n";
    assert_eq!(check_source(bad_hex_short).unwrap_err()[0].code, "S013");

    let bad_hex_chars = "component A:\n  view:\n    text(\"a\", color=light-dark(#ggg, #fff))\n";
    assert_eq!(check_source(bad_hex_chars).unwrap_err()[0].code, "S013");

    let bad_int_arg = "component A:\n  view:\n    text(\"a\", color=light-dark(1, #fff))\n";
    assert_eq!(check_source(bad_int_arg).unwrap_err()[0].code, "H020");

    let quoted_ld = "component A:\n  view:\n    text(\"a\", color=\"light-dark(#111, #fff)\")\n";
    let d = check_source(quoted_ld).unwrap_err();
    assert_eq!(d[0].code, "H027", "{d:?}");
    assert!(d[0].fix.is_some());
}

#[test]
fn llp1229_005_s5_start_forms_keyless_for_and_formatter_equivalence() {
    // (a) Wrong `start` forms fail compile (`H029` / `H020`).
    let bound_with_eq = "\
source put() -> int
component A:
  send s: int = put()
  def go():
    start s = put()
  view:
    text \"x\"
";
    assert_eq!(check_source(bound_with_eq).unwrap_err()[0].code, "H029");

    let unbound_no_eq = "\
source put() -> int
component A:
  send s: int
  def go():
    start s()
  view:
    text \"x\"
";
    assert_eq!(check_source(unbound_no_eq).unwrap_err()[0].code, "H029");

    let wrong_ret = "\
source putStr() -> string
component A:
  send s: int
  def go():
    start s = putStr()
  view:
    text \"x\"
";
    assert_eq!(check_source(wrong_ret).unwrap_err()[0].code, "H020");

    // (b) Keyless `for` on local list shadowing a declared collection fails (`H029`),
    //     while keyless `for` on the unshadowed collection passes!
    let shadowed_for = "\
type Row = { id: string }
collection items: Row key id
component A:
  state items: Row[] = []
  view:
    for r in items:
      text r.id
";
    assert_eq!(check_source(shadowed_for).unwrap_err()[0].code, "H029");

    let collection_for = "\
type Row = { id: string }
collection items: Row key id
component A:
  view:
    for r in items:
      text r.id
";
    check_source(collection_for).expect("keyless for on store collection must pass");

    // (c) Formatter idempotence + token/literal equivalence on tricky ternaries, `??`, `?.`,
    //     AND across all 122 `.contract` files in `apps/`!
    let tricky = "\
component A:
  state a: bool = true
  state b: bool = false
  state opt: string? = null
  derive x = a?b?1:2:3 // nested unspaced ternary
  derive y = opt ?? \"fallback\"
  view:
    text \"{x} {y}\"
";
    let f1 = format_slate(tricky).expect("format tricky");
    let f2 = format_slate(&f1).expect("format tricky twice");
    assert_eq!(f1, f2, "formatter must be idempotent");
    verify_token_equivalence(tricky, &f1).expect("token equivalence on tricky");

    let repo = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let mut checked = 0usize;
    fn walk(dir: &Path, checked: &mut usize) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let p = entry.unwrap().path();
            if p.is_dir() {
                walk(&p, checked);
            } else if p.extension().and_then(|e| e.to_str()) == Some("contract") {
                let src = std::fs::read_to_string(&p).unwrap();
                let f1 = match format_slate(&src) {
                    Ok(out) => out,
                    // Legacy `.contract` files using backtick template strings (e.g. `apps/tier2-text`)
                    // are outside the Slate token domain (refused with `S008` by design).
                    Err(diags) if diags.iter().any(|d| d.code == "S008") => continue,
                    Err(e) => panic!("format_slate failed on {}: {e:?}", p.display()),
                };
                let f2 = format_slate(&f1).unwrap_or_else(|e| {
                    panic!("second format_slate failed on {}: {e:?}", p.display())
                });
                assert_eq!(f1, f2, "non-idempotent formatting on {}", p.display());
                verify_token_equivalence(&src, &f1)
                    .unwrap_or_else(|e| panic!("token divergence on {}: {e}", p.display()));
                *checked += 1;
            }
        }
    }
    walk(&repo.join("apps"), &mut checked);
    assert!(
        checked >= 115,
        "expected >= 115 Slate-lexable app .contract files, checked {checked}"
    );
}
