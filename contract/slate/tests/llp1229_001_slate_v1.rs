//! Comprehensive W1 verification gate tests for `LLP 1229.001` (S0, S1b, S2, S3)
//! and `LLP 1229.004` (S3a `apps/hello`).

use contract_hir_api::ModuleId;
use contract_slate::hir_checks::{derive_module_capabilities, sound_clamp_interval};
use contract_slate::{check_source, compile_source, format_slate, parse_module};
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

/// Extract every line-start ` ```slate ` fenced block from a Markdown document,
/// stripping any uniform Markdown list indentation.
fn extract_slate_fences(md: &str) -> Vec<(usize, String)> {
    let mut blocks = Vec::new();
    let lines: Vec<&str> = md.lines().collect();
    let mut i = 0;
    while i < lines.len() {
        let trimmed = lines[i].trim_start();
        if trimmed == "```slate" {
            let indent = lines[i].len() - trimmed.len();
            let start_line = i + 2;
            i += 1;
            let mut body = String::new();
            while i < lines.len() {
                if lines[i].trim_start() == "```" {
                    break;
                }
                let line = lines[i];
                let stripped = if line.len() >= indent && line[..indent].chars().all(|c| c == ' ') {
                    &line[indent..]
                } else {
                    line
                };
                body.push_str(stripped);
                body.push('\n');
                i += 1;
            }
            blocks.push((start_line, body));
        }
        i += 1;
    }
    blocks
}

#[test]
fn s0_slate_doc_parse_corpus_and_seeded_mutations() {
    let root = repo_root();

    // 1. Every fenced ```slate block in llp/1229*.rfc.md must parse cleanly & format idempotently.
    let mut fence_count = 0usize;
    let mut first_fence_body = None;
    for entry in fs::read_dir(root.join("llp")).expect("read llp/") {
        let path = entry.unwrap().path();
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if !name.starts_with("1229.") || !name.ends_with(".rfc.md") {
            continue;
        }
        let md = fs::read_to_string(&path).expect("read rfc");
        for (line_no, block) in extract_slate_fences(&md) {
            fence_count += 1;
            if first_fence_body.is_none() {
                first_fence_body = Some(block.clone());
            }
            parse_module(ModuleId(0), &block, None).unwrap_or_else(|diags| {
                panic!(
                    "{name}:{line_no} fenced ```slate block failed to parse: {diags:?}\n---\n{block}"
                )
            });
            let fmt1 = format_slate(&block)
                .unwrap_or_else(|diags| panic!("{name}:{line_no} failed format_slate: {diags:?}"));
            let fmt2 = format_slate(&fmt1).expect("second format pass");
            assert_eq!(fmt1, fmt2, "{name}:{line_no} formatter must be idempotent");
        }
    }
    assert!(
        fence_count >= 3,
        "expected >= 3 ```slate fences in llp/1229*.rfc.md, found {fence_count}"
    );

    // W1 seeded mutation on doc fence: `type Note:` and `a === b` must both fail!
    let mut_type_colon = "type Note:\n  id: string\n";
    let err = parse_module(ModuleId(0), mut_type_colon, None).expect_err("type Note: must fail");
    assert!(!err.is_empty());
    let mut_triple_eq = "fn eq(a: int, b: int) -> bool = a === b\n";
    let err = parse_module(ModuleId(0), mut_triple_eq, None).expect_err("a === b must fail");
    assert_eq!(err[0].code, "S005");

    // 2. All 5 checked-in corpus fixtures in contract/syntax/tests/slate_corpus/ parse & format idempotently.
    let corpus_dir = root.join("contract/syntax/tests/slate_corpus");
    let expected = [
        "hello.contract",
        "notes.contract",
        "shop_parts.contract",
        "caltrain.contract",
        "notebook_auth.contract",
    ];
    for fname in expected {
        let src = fs::read_to_string(corpus_dir.join(fname))
            .unwrap_or_else(|e| panic!("missing corpus fixture {fname}: {e}"));
        parse_module(ModuleId(0), &src, None)
            .unwrap_or_else(|diags| panic!("corpus {fname} failed parse: {diags:?}"));
        let fmt1 = format_slate(&src)
            .unwrap_or_else(|diags| panic!("corpus {fname} failed format_slate: {diags:?}"));
        let fmt2 = format_slate(&fmt1).expect("idempotent second format");
        assert_eq!(fmt1, fmt2, "corpus {fname} format_slate not idempotent");
    }
}

#[test]
fn s0_lexer_and_grammar_refusals_and_positive_anchors() {
    // (b) 1-space / 4-space indent slip, `row:` at EOF, space before `(props)`,
    //     single-line `if flag: p "x"`, invalid style unit `16pxx`, unknown string escape `"\d"`.
    let one_space = "component A:\n view:\n  text \"x\"\n";
    assert_eq!(
        parse_module(ModuleId(0), one_space, None).unwrap_err()[0].code,
        "S001"
    );

    let four_space = "component A:\n    view:\n      text \"x\"\n";
    assert_eq!(
        parse_module(ModuleId(0), four_space, None).unwrap_err()[0].code,
        "S001"
    );

    let eof_colon = "component A:\n  view:\n    row:";
    assert_eq!(
        parse_module(ModuleId(0), eof_colon, None).unwrap_err()[0].code,
        "S001"
    );

    let space_before_props = "component A:\n  view:\n    row (gap=8):\n      text \"x\"\n";
    assert_eq!(
        parse_module(ModuleId(0), space_before_props, None).unwrap_err()[0].code,
        "S011"
    );

    let single_line_if =
        "component A:\n  state flag: bool = true\n  view:\n    if flag: text \"x\"\n";
    assert_eq!(
        parse_module(ModuleId(0), single_line_if, None).unwrap_err()[0].code,
        "S001"
    );

    let invalid_unit = "style Card:\n  padding = 16pxx\n";
    assert_eq!(
        parse_module(ModuleId(0), invalid_unit, None).unwrap_err()[0].code,
        "S004"
    );

    let bad_escape = "component A:\n  view:\n    text \"\\d\"\n";
    assert_eq!(
        parse_module(ModuleId(0), bad_escape, None).unwrap_err()[0].code,
        "S003"
    );

    // (c) Positive lexical & contextual forms parse cleanly, while raw `#bad` in untyped expr fails.
    let positive = r##"fn toneColor(onSale: bool) -> Color =
  onSale ? Color("#2563eb") : Color("#111111")

component FormApp:
  state a: string? = null

  def back():
    focus #2fa

  def save():
    focus #2fa

  view:
    form(submit=save):
      input#2fa(aria-describedby=a ?? #fallback)
      image("hero.png", loading="lazy", alt="")
      text("hi", color=toneColor(false))
      button(press=back):
        text "Back"
"##;
    parse_module(ModuleId(0), positive, None).expect("positive contextual forms must parse");

    let raw_hash_in_expr = "fn f() -> string = #bad\n";
    assert_eq!(
        parse_module(ModuleId(0), raw_hash_in_expr, None).unwrap_err()[0].code,
        "S013"
    );

    // (d) Retired spellings rejected with 1-turn fixes:
    //     top-level `def`, `send s()`, `key "lit"`, `device`, `T.id`, `under Parent`.
    let top_def = "def helper(x: int) -> int = x\n";
    let d = parse_module(ModuleId(0), top_def, None).unwrap_err();
    assert_eq!(d[0].code, "S014");
    assert!(d[0].fix.is_some());

    let retired_device =
        "component A:\n  device theme: string = \"light\"\n  view:\n    text \"x\"\n";
    let d = parse_module(ModuleId(0), retired_device, None).unwrap_err();
    assert_eq!(d[0].code, "S015");
    assert!(d[0].fix.is_some());

    let retired_send_stmt =
        "component A:\n  def goSave():\n    send save()\n  view:\n    text \"x\"\n";
    let d = parse_module(ModuleId(0), retired_send_stmt, None).unwrap_err();
    assert_eq!(d[0].code, "S018");
    assert!(d[0].fix.is_some());

    let retired_key = "component A:\n  state xs: int[] = []\n  view:\n    for x in xs key \"lit\":\n      text \"x\"\n";
    let d = parse_module(ModuleId(0), retired_key, None).unwrap_err();
    assert_eq!(d[0].code, "S016");
    assert!(d[0].fix.is_some());

    let retired_tid = "type Note = {\n  id: Note.id\n}\n";
    let d = parse_module(ModuleId(0), retired_tid, None).unwrap_err();
    assert_eq!(d[0].code, "S019");
    assert!(d[0].fix.is_some());

    let retired_under = "routes nav:\n  home \"/\" Home\n  detail \"/d\" Detail under home\n";
    let d = parse_module(ModuleId(0), retired_under, None).unwrap_err();
    assert_eq!(d[0].code, "S017");
    assert!(d[0].fix.is_some());
}

#[test]
fn s1b_value_domain_string_units_nominal_id_and_explicit_int_to_float() {
    // (a) Bare `s.length` on `string` fails (`H018`) with 1-turn fix to `.scalars`,
    //     while `s.scalars` and `list.length` pass!
    let bad_str_len = r#"component A:
  state s: string = "hi"
  derive n = s.length
  view:
    text "ok"
"#;
    let d = check_source(bad_str_len).unwrap_err();
    assert_eq!(d[0].code, "H018", "{d:?}");
    assert!(d[0].fix.as_deref().unwrap_or("").contains("scalars"));

    let good_units = r#"component A:
  state s: string = "hi"
  state xs: int[] = [1, 2, 3]
  derive a = s.scalars
  derive b = xs.length
  view:
    text "ok"
"#;
    check_source(good_units).expect("s.scalars and xs.length must typecheck");

    // (b) Nominal `Id<T, carrier>` rejects cross-entity `Id<User, string>` and raw `string`.
    let bad_id_brand = r#"component A:
  state nid: Id<Note, string> = parseId<Note, string>("1")
  state uid: Id<User, string> = parseId<User, string>("2")

  def mix():
    nid = uid

  view:
    text "ok"
"#;
    let d = check_source(bad_id_brand).unwrap_err();
    assert_eq!(d[0].code, "H019", "{d:?}");

    let bad_raw_str = r#"component A:
  state nid: Id<Note, string> = parseId<Note, string>("1")

  def mix():
    nid = "raw"

  view:
    text "ok"
"#;
    let d = check_source(bad_raw_str).unwrap_err();
    assert_eq!(d[0].code, "H019", "{d:?}");

    // (c) Implicit int + float fails (`H020`), while `IntToFloat(seededEpoch) + performanceNow()` passes!
    let bad_mix = r#"component A:
  state seededEpoch: int = 1000
  state elapsed: float = 1.5
  derive total = seededEpoch + elapsed
  view:
    text "ok"
"#;
    let d = check_source(bad_mix).unwrap_err();
    assert_eq!(d[0].code, "H020", "{d:?}");

    let good_explicit = r#"component A:
  state seededEpoch: int = 1000
  derive total = IntToFloat(seededEpoch) + performanceNow()
  view:
    text "ok"
"#;
    check_source(good_explicit).expect("IntToFloat(seededEpoch) + performanceNow() must pass");
}

#[test]
fn s2_typechecker_refinements_optimistic_derives_and_capability_closure() {
    // 1. Cell shadowing fails (`H016`).
    let shadow = r#"component A:
  state total: int = 0
  def f():
    let total = 1
  view:
    text "ok"
"#;
    assert_eq!(check_source(shadow).unwrap_err()[0].code, "H016");

    // 2. Sound `clamp` interval returns None (Unproved) when lo_max > hi_min!
    assert_eq!(sound_clamp_interval(Some((5, 20)), Some((0, 10))), None);
    assert_eq!(
        sound_clamp_interval(Some((5, 10)), Some((10, 20))),
        Some((5, 20))
    );

    // 3. Undeclared assignment target `totl = total + 1` fails (`H017`).
    let typo_assign = r#"component A:
  state total: int = 0
  def f():
    totl = total + 1
  view:
    text "ok"
"#;
    assert_eq!(check_source(typo_assign).unwrap_err()[0].code, "H017");

    // 4. Misspelled match arm `pendng:` fails (`H021`).
    let typo_match = r#"component A:
  state status: string = "ok"
  derive label = match status:
    pendng: "wait"
    _: "done"
  view:
    text "ok"
"#;
    assert_eq!(check_source(typo_match).unwrap_err()[0].code, "H021");

    // 5. `if let` binding leaking into `else:` fails (`H017`).
    let if_let_leak = r#"component A:
  state maybe: int? = null
  state out: int = 0
  def f():
    if let v = maybe:
      out = v
    else:
      out = v
  view:
    text "ok"
"#;
    assert_eq!(check_source(if_let_leak).unwrap_err()[0].code, "H017");

    // 6. 65-element literal into `ActivityFact[64]` fails (`H025`).
    let elems = vec!["1"; 65].join(", ");
    let over_cap =
        format!("component A:\n  state xs: int[64] = [{elems}]\n  view:\n    text \"ok\"\n");
    assert_eq!(check_source(&over_cap).unwrap_err()[0].code, "H025");

    // 7. Zero-parameter `on s.sent(v):` fails (`H022`).
    let bad_sent = r#"component A:
  send save = putNote()
  on save.sent(v):
    focus #x
  view:
    text "ok"
"#;
    assert_eq!(check_source(bad_sent).unwrap_err()[0].code, "H022");

    // 8. Transitive optimistic-cell read in handler via derive fails (`H010`).
    let opt_derive = r#"component A:
  state count: int = 0
  state snapshot: int = 0
  derive doubleCount = count + count
  send bump = postBump():
    optimistic:
      count = count + 1
  def copy():
    snapshot = doubleCount
  view:
    text "ok"
"#;
    assert_eq!(check_source(opt_derive).unwrap_err()[0].code, "H010");

    // 9. Table-driven capability closure triggers zero false grants on `./shared.ts` or `WindowFrame()`.
    let benign = r#"use Shared from "./shared.ts"

component WindowFrame:
  view:
    text "hello"
"#;
    let m = parse_module(ModuleId(0), benign, None).expect("parse benign");
    let caps = derive_module_capabilities(&m);
    assert!(
        caps.is_empty(),
        "benign ./shared.ts + WindowFrame must grant 0 caps, got {caps:?}"
    );

    let with_http = r#"source notes() -> string:
  url "https://api.example.com:443/v1/notes"

component App:
  view:
    text "ok"
"#;
    let m2 = parse_module(ModuleId(0), with_http, None).expect("parse http");
    let caps2 = derive_module_capabilities(&m2);
    assert!(
        caps2.contains("http(\"https://api.example.com\")"),
        "{caps2:?}"
    );
}

#[test]
fn s3_guards_route_cold_open_style_scope_and_fragment_cap() {
    // (a) Redundant `!s.pending` / `!s.busy` on handler starting `s` fails (`H023`) with 1-turn fix.
    let redundant_guard = r#"component A:
  send save = putNote()
  def submit() when !save.pending:
    start save()
  view:
    button(press=submit):
      text "Save"
"#;
    let d = check_source(redundant_guard).unwrap_err();
    assert_eq!(d[0].code, "H023", "{d:?}");
    assert!(d[0].fix.is_some());

    // (b) Direct binding of declared `event(string)` prop (`press=open(card.handle)`) compiles!
    let direct_event = r#"component CardRow(handle: string, open: event(string)):
  view:
    button(press=open(handle)):
      text "Open"
"#;
    check_source(direct_event).expect("direct event prop call must typecheck");

    // (c) Cold-open ancestor-param check: `/item/:id` under `/org/:orgId` fails (`H024`),
    //     while `/org/:orgId/item/:id` passes!
    let bad_route = r#"routes nav:
  org "/org/:orgId" OrgShell:
    item "/item/:id" ItemView

component OrgShell:
  view:
    outlet

component ItemView:
  view:
    text "item"
"#;
    assert_eq!(check_source(bad_route).unwrap_err()[0].code, "H024");

    let good_route = r#"routes nav:
  org "/org/:orgId" OrgShell:
    item "/org/:orgId/item/:id" ItemView

component OrgShell:
  view:
    outlet

component ItemView:
  view:
    text "item"
"#;
    check_source(good_route).expect("absolute ancestor-param route must pass");

    // (d) `with style(...)` rejects non-inherited layout props (`H026`) and accepts inherited props.
    let bad_scope = r#"component A:
  view:
    with style(padding=8):
      text "hi"
"#;
    assert_eq!(check_source(bad_scope).unwrap_err()[0].code, "H026");

    let good_scope = r#"component A:
  view:
    with style(color=#111111, font-size=14):
      text "hi"
"#;
    check_source(good_scope).expect("inherited props in with style(...) must pass");

    // (e) `apps/hello` compiles cleanly from canonical Slate v1 without `// slate` pragma!
    let hello = "component Hello:\n  view:\n    text \"Hello world\"\n";
    assert!(contract_slate::is_slate_source(hello));
    let plan = compile_source(hello).expect("canonical Slate hello compiles");
    let bytes = plan.encode();
    assert!(
        bytes.len() <= 250,
        "hello Plan was {} B (> 250 B)",
        bytes.len()
    );
}
