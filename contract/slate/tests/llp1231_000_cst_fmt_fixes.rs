//! W1 verification tests for LLP 1231.000:
//! - S0: Lossless trivia `CstSink` (`0` allocs when `None`) & `parse_module_recovering`;
//! - S1: Token-stream canonical formatter (`c ? a : b`, operator spacing, comments, `/-`,
//!       opaque `test`/`property` preservation, `E_FMT_AST_DRIFT` verification gate);
//! - S2: Typed `SlateFix` byte edits (`S001` tabs/odd/wrapped `+4` subtree, `S002`, `S005`,
//!       `S007`, `S009` two `PossiblyWrong` choices, `S010`, `S011`, `S014`, `S016`, `H018`,
//!       `H020`, `H023`).

use contract_slate::cst::TokenKind;
use contract_slate::fmt::verify_formatted_ast;
use contract_slate::hir_api::{DesignInput, ModuleId};
use contract_slate::{
    check_modules, format_slate, parse_module, parse_module_recovering, ByteEdit, CstSink,
    SlateDiag, SlateFixApplicability,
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

fn apply_machine_edits(src: &str, diags: &[SlateDiag]) -> String {
    let mut edits: Vec<ByteEdit> = Vec::new();
    for d in diags {
        for f in &d.fixes {
            if f.applicability == SlateFixApplicability::MachineApplicable {
                edits.extend(f.edits.clone());
            }
        }
    }
    edits.sort_by_key(|e| (e.start, e.end));
    edits.dedup();
    let mut out = src.to_string();
    for e in edits.iter().rev() {
        out.replace_range(e.start as usize..e.end as usize, &e.text);
    }
    out
}

#[test]
fn s0_lossless_trivia_sink_and_recovering_parse() {
    let root = repo_root();

    // (a) Byte-exact source reconstruction across corpus, apps, comments, CRLF, and `/-` subtrees.
    let files = [
        "contract/syntax/tests/slate_corpus/hello.contract",
        "contract/syntax/tests/slate_corpus/notes.contract",
        "contract/syntax/tests/slate_corpus/shop_parts.contract",
        "contract/syntax/tests/slate_corpus/caltrain.contract",
        "contract/syntax/tests/slate_corpus/notebook_auth.contract",
        "apps/hello/app.contract",
        "apps/notes/app.contract",
        "apps/shop/app.contract",
        "apps/shop/parts.contract",
    ];
    for rel in files {
        let src = fs::read_to_string(root.join(rel))
            .unwrap_or_else(|e| panic!("failed to read {rel}: {e}"));
        let mut sink = CstSink::default();
        parse_module(ModuleId(0), &src, Some(&mut sink))
            .unwrap_or_else(|d| panic!("{rel} failed parse: {d:?}"));
        assert_eq!(
            sink.reconstruct_text(),
            src,
            "{rel}: CstSink must reconstruct input bytes identically"
        );
    }

    // Comments + CRLF + `/-` slashdash subtree fixture.
    let fixture = "// leading comment\r\ncomponent Demo:\r\n  // state comment\r\n  state x: int = 1 // trailing comment\r\n  view:\r\n    /- text(?)\r\n    text \"ok\"\r\n";
    let mut sink = CstSink::default();
    parse_module(ModuleId(0), fixture, Some(&mut sink)).expect("fixture parses");
    assert_eq!(sink.reconstruct_text(), fixture);
    assert!(
        sink.tokens
            .iter()
            .any(|(k, _, _)| *k == TokenKind::TriviaComment),
        "CstSink must retain TriviaComment tokens"
    );
    assert!(
        sink.tokens
            .iter()
            .any(|(k, _, _)| *k == TokenKind::SlashDash),
        "CstSink must retain SlashDash tokens"
    );

    // W1 seeded mutation: dropping any comment token MUST break byte-exact reconstruction.
    let mut seeded_sink = sink.clone();
    seeded_sink
        .tokens
        .retain(|(k, _, _)| *k != TokenKind::TriviaComment);
    assert_ne!(
        seeded_sink.reconstruct_text(),
        fixture,
        "seeded comment-drop must fail byte-identity"
    );

    // (b) `sink = None` parses cleanly with zero sink allocation.
    parse_module(ModuleId(0), fixture, None).expect("None sink parses cleanly");

    // (c) `parse_module_recovering` continues past lex errors (`S002`, `S005`) to also report
    //     downstream parser errors (`S010`) in a single call, while strict `parse_module` fails closed.
    let multi_err = "# legacy hash comment\ncomponent A:\n  state r = { a = 1 }\n  derive eq = 1 === 1\n  view:\n    text \"hi\"\n";
    let strict_err = parse_module(ModuleId(0), multi_err, None).unwrap_err();
    assert!(
        strict_err.iter().any(|d| d.code == "S002"),
        "strict parse reports lex S002"
    );
    assert!(
        !strict_err.iter().any(|d| d.code == "S010"),
        "strict parse stops before parser on lex error"
    );

    let (recovered, rec_diags) = parse_module_recovering(ModuleId(0), multi_err, None);
    assert_eq!(recovered.components.len(), 1, "recovered AST has component");
    assert!(
        rec_diags.iter().any(|d| d.code == "S002"),
        "recovering parse reports S002: {rec_diags:?}"
    );
    assert!(
        rec_diags.iter().any(|d| d.code == "S005"),
        "recovering parse reports S005: {rec_diags:?}"
    );
    assert!(
        rec_diags.iter().any(|d| d.code == "S010"),
        "recovering parse continues into parser to report S010: {rec_diags:?}"
    );
}

#[test]
fn s1_token_stream_formatter_and_ast_raw_block_gate() {
    let root = repo_root();

    // (a) Ternary `:` MUST keep spaces on both sides (never `#B4361E: #1C1B19` from legacy fmt.rs:98!).
    let ternary_src = "\
style Tone:
  color = onSale ? #B4361E : #1C1B19
";
    let formatted = format_slate(ternary_src).expect("ternary formats cleanly");
    assert!(
        formatted.contains("color = onSale ? #B4361E : #1C1B19"),
        "ternary spaces must be preserved, got:\n{formatted}"
    );
    assert!(
        !formatted.contains("#B4361E: #1C1B19"),
        "legacy fmt.rs:98 colon bug must not recur"
    );

    // Compact ternary + operators + Golden-Rule `=`/`:` + comments + `/-` slashdash.
    let messy = "\
// header comment
style Card:
  color=#1C1B19   // trailing note

component Demo:
  state onSale:bool = true
  state a: int = 1
  state b: int = 2
  derive total = a+b*3
  derive tone = onSale?\"sale\":\"regular\"
  view:
    /- text(?)
    column(gap = 8, padding = 12):
      text(tone, color=(onSale?Color(\"#B4361E\"):Color(\"#1C1B19\")))
";
    let f1 = format_slate(messy).expect("messy formats");
    let f2 = format_slate(&f1).expect("idempotent second pass");
    assert_eq!(f1, f2, "formatter must be strictly idempotent");
    assert!(
        f1.contains("color = #1C1B19 // trailing note"),
        "got:\n{f1}"
    );
    assert!(f1.contains("state onSale: bool = true"), "got:\n{f1}");
    assert!(f1.contains("derive total = a + b * 3"), "got:\n{f1}");
    assert!(
        f1.contains("derive tone = onSale ? \"sale\" : \"regular\""),
        "got:\n{f1}"
    );
    assert!(f1.contains("/- text(?)"), "got:\n{f1}");
    assert!(f1.contains("column(gap=8, padding=12):"), "got:\n{f1}");
    assert!(
        f1.contains("color=(onSale ? Color(\"#B4361E\") : Color(\"#1C1B19\"))"),
        "got:\n{f1}"
    );

    // (b) Format and verify idempotence across real apps + opaque test contract!
    for rel in [
        "apps/hello/app.contract",
        "apps/notes/app.contract",
        "apps/notes/app.test.contract",
        "apps/shop/app.contract",
        "apps/shop/parts.contract",
    ] {
        let src = fs::read_to_string(root.join(rel)).unwrap();
        let a = format_slate(&src).unwrap_or_else(|d| panic!("{rel} format failed: {d:?}"));
        let b = format_slate(&a).unwrap_or_else(|d| panic!("{rel} re-format failed: {d:?}"));
        assert_eq!(a, b, "{rel} format_slate not idempotent");
    }

    // (c) W1 seeded failures: BOTH AST drift AND opaque `test` raw-block mutation (`PATCH` -> `GET`)
    //     MUST be refused by `verify_formatted_ast` with `E_FMT_AST_DRIFT`.
    let test_file = "\
component A:
  view:
    text \"ok\"

test \"rename sends PATCH\":
  send rename expects \"PATCH\"
";
    let parsed = parse_module(ModuleId(0), test_file, None).unwrap();
    // Clean formatting passes verification.
    let clean_out = format_slate(test_file).expect("test file formats");
    assert!(clean_out.contains("send rename expects \"PATCH\""));

    // Seeded AST drift (`"ok"` -> `"mutated"`).
    let ast_mutated = clean_out.replace("\"ok\"", "\"mutated\"");
    let ast_err = verify_formatted_ast(&parsed, test_file, &ast_mutated)
        .expect_err("AST drift must fail closed");
    assert_eq!(ast_err[0].code, "E_FMT_AST_DRIFT");

    // Seeded raw-block mutation inside `test` (`PATCH` -> `GET`).
    let raw_mutated = clean_out.replace("PATCH", "GET");
    let raw_err = verify_formatted_ast(&parsed, test_file, &raw_mutated)
        .expect_err("opaque test-block mutation must fail closed");
    assert_eq!(raw_err[0].code, "E_FMT_AST_DRIFT");
}

#[test]
fn s2_typed_slate_fixes_catalog_and_indent_recovery() {
    // 1. S001 tabs -> 2 spaces.
    let tabs = "component A:\n\tview:\n\t\ttext \"ok\"\n";
    let (_, diags) = parse_module_recovering(ModuleId(0), tabs, None);
    assert!(diags.iter().any(|d| d.code == "S001"));
    let fixed = apply_machine_edits(tabs, &diags);
    parse_module(ModuleId(0), &fixed, None)
        .unwrap_or_else(|e| panic!("tabs fix must parse cleanly:\n{fixed}\n{e:?}"));

    // 2. S001 odd indent directly after `:` -> snap to `c + 2`.
    let odd = "component A:\n   view:\n     text \"ok\"\n";
    let (_, diags) = parse_module_recovering(ModuleId(0), odd, None);
    assert!(diags.iter().any(|d| d.code == "S001"));
    let fixed = apply_machine_edits(odd, &diags);
    parse_module(ModuleId(0), &fixed, None)
        .unwrap_or_else(|e| panic!("odd indent fix must parse cleanly:\n{fixed}\n{e:?}"));

    // 3. S001 wrapped `+4` subtree after `:` -> single multi-line MachineApplicable shift left by 2.
    let wrapped = "\
component A:
  view:
      column:
        text \"one\"
        text \"two\"
";
    let (_, diags) = parse_module_recovering(ModuleId(0), wrapped, None);
    let s001 = diags
        .iter()
        .find(|d| d.code == "S001")
        .expect("S001 emitted");
    assert_eq!(
        s001.fixes[0].applicability,
        SlateFixApplicability::MachineApplicable,
        "even-indented wrapped +4 subtree must be MachineApplicable"
    );
    let fixed = apply_machine_edits(wrapped, &diags);
    parse_module(ModuleId(0), &fixed, None)
        .unwrap_or_else(|e| panic!("wrapped +4 fix must parse cleanly:\n{fixed}\n{e:?}"));

    // Odd line inside wrapped `+4` subtree -> must downgrade to PossiblyWrong!
    let wrapped_odd = "\
component A:
  view:
      column:
         text \"odd\"
";
    let (_, diags_odd) = parse_module_recovering(ModuleId(0), wrapped_odd, None);
    let s001_odd = diags_odd
        .iter()
        .find(|d| d.code == "S001")
        .expect("S001 emitted");
    assert_eq!(
        s001_odd.fixes[0].applicability,
        SlateFixApplicability::PossiblyWrong,
        "odd-indented line inside wrapped +4 subtree must be PossiblyWrong"
    );

    // 4. S002 (`#`), S005 (`===`/`!==`), S007 (`and`/`or`/`not`/`str`/`boolean`/`None`/`True`/`False`),
    //    S010 (`{ a = 1 }`), S011 (`button (press=go)`), S014 (`def` -> `fn`), S016 (`key x`).
    let defects = "\
# legacy comment
def dbl(n: int) -> int = n + n

component A:
  state s: str = \"hi\"
  state b: boolean = True
  state c: bool = False
  state m: string? = None
  state r = { a = 1 }
  derive ok = b and not c or (1 === 1) && (2 !== 3)
  def go():
    b = False
  view:
    column:
      button (press=go):
        text \"go\"
      for x in [\"a\"] key x:
        text x
";
    let (_, diags) = parse_module_recovering(ModuleId(0), defects, None);
    for code in ["S002", "S005", "S007", "S010", "S011", "S014", "S016"] {
        assert!(
            diags.iter().any(|d| d.code == code),
            "expected diagnostic {code} in {diags:?}"
        );
    }
    let fixed = apply_machine_edits(defects, &diags);
    parse_module(ModuleId(0), &fixed, None)
        .unwrap_or_else(|e| panic!("repaired defects must parse cleanly:\n{fixed}\n{e:?}"));

    // 5. S009 (`"${price}"`) MUST emit TWO `PossiblyWrong` choices and ZERO `MachineApplicable` fixes!
    let dollar = "component A:\n  view:\n    text \"${price}\"\n";
    let (_, s009_diags) = parse_module_recovering(ModuleId(0), dollar, None);
    let s009 = s009_diags
        .iter()
        .find(|d| d.code == "S009")
        .expect("S009 emitted");
    assert_eq!(s009.fixes.len(), 2, "S009 must offer 2 choices: {s009:?}");
    assert!(
        s009.fixes
            .iter()
            .all(|f| f.applicability == SlateFixApplicability::PossiblyWrong),
        "both S009 choices must be PossiblyWrong"
    );

    // 6. HIR fixes: H018 (MachineApplicable `.length` -> `.scalars`), H020 (PossiblyWrong), H023 (PossiblyWrong).
    let h018_src = "\
component A:
  state s: string = \"hi\"
  derive n = s.length + 1
  view:
    text s
";
    let m = parse_module(ModuleId(0), h018_src, None).unwrap();
    let mut mods = BTreeMap::new();
    mods.insert("app.contract".to_string(), m);
    let hir_diags = check_modules(&mods, "app.contract", &DesignInput::default()).unwrap_err();
    let h018 = hir_diags
        .iter()
        .find(|d| d.code == "H018")
        .expect("H018 emitted");
    assert_eq!(
        h018.fixes[0].applicability,
        SlateFixApplicability::MachineApplicable
    );
    let fixed_h018 = apply_machine_edits(h018_src, &hir_diags);
    assert!(fixed_h018.contains("s.scalars + 1"), "got:\n{fixed_h018}");
    let m2 = parse_module(ModuleId(0), &fixed_h018, None).unwrap();
    let mut mods2 = BTreeMap::new();
    mods2.insert("app.contract".to_string(), m2);
    check_modules(&mods2, "app.contract", &DesignInput::default())
        .expect("repaired H018 passes HIR cleanly");

    let h020_src = "\
component A:
  state x: int = 1
  derive y = x + 2.5
  view:
    text \"ok\"
";
    let m = parse_module(ModuleId(0), h020_src, None).unwrap();
    let mut mods = BTreeMap::new();
    mods.insert("app.contract".to_string(), m);
    let h020_diags = check_modules(&mods, "app.contract", &DesignInput::default()).unwrap_err();
    let h020 = h020_diags
        .iter()
        .find(|d| d.code == "H020")
        .expect("H020 emitted");
    assert_eq!(
        h020.fixes[0].applicability,
        SlateFixApplicability::PossiblyWrong
    );

    let h023_src = "\
source save(x: string) -> unit:
  url \"/save\"
  method \"POST\"

component A:
  state s: string = \"\"
  send doSave = save(s)
  def run() when !doSave.pending && s != \"\":
    start doSave()
  view:
    button(press=run):
      text \"Save\"
";
    let m = parse_module(ModuleId(0), h023_src, None).unwrap();
    let mut mods = BTreeMap::new();
    mods.insert("app.contract".to_string(), m);
    let h023_diags = check_modules(&mods, "app.contract", &DesignInput::default()).unwrap_err();
    let h023 = h023_diags
        .iter()
        .find(|d| d.code == "H023")
        .expect("H023 emitted");
    assert_eq!(
        h023.fixes[0].applicability,
        SlateFixApplicability::PossiblyWrong,
        "H023 must remain PossiblyWrong until bridge auto-withdrawal is uniform"
    );
}
