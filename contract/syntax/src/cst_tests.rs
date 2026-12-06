use super::*;
use std::path::Path;

const SAMPLE: &str = "\
// Header comment
shape Note
  id: number
  title: string

component NoteDetail(id: number)
  // State comment
  state draft: string? = none
  action save
    draft = none
  view
    // Main stack
    column(gap=8, padding=16)
      // Title field
      input(value=title, aria-label=\"Title\", testId=\"title\")
      button(\"Save\", press=save, testId=\"save\")
      text(\"1.00\", color=#fff)
";

#[test]
fn lossless_round_trip_preserves_every_byte_and_comment() {
    let cst = parse_cst(SAMPLE);
    assert_eq!(cst.text(), SAMPLE);
    let root = cst.root();
    assert_eq!(root.kind(), SyntaxKind::SourceFile);
    assert_eq!(root.range(), TextRange::new(0, SAMPLE.len()));
}

#[test]
fn stable_addresses_locate_and_edit_nodes_without_dropping_trivia() {
    let cst = parse_cst(SAMPLE);
    assert!(cst.find_by_address("Shape.Note/field.title").is_some());
    assert!(cst
        .find_by_address("Component.NoteDetail/action.save")
        .is_some());
    assert!(cst
        .find_by_address("Component.NoteDetail/view/column[0]/button[0]")
        .is_some());

    let replaced = cst
        .replace_at(
            "Component.NoteDetail/view/column[0]/button[0]",
            "button(\"Update\", press=save, testId=\"save\")",
        )
        .expect("replace succeeds");
    assert!(replaced.contains("// Header comment"));
    assert!(replaced.contains("// Title field"));
    assert!(replaced.contains("      button(\"Update\", press=save, testId=\"save\")\n"));
    assert_eq!(parse_cst(&replaced).text(), replaced);

    let inserted = cst
        .insert_child_at(
            "Component.NoteDetail/view/column[0]",
            1,
            "text(\"Inserted\", testId=\"ins\")",
        )
        .expect("insert succeeds");
    assert!(inserted.contains("      text(\"Inserted\", testId=\"ins\")\n"));
    assert_eq!(parse_cst(&inserted).text(), inserted);
}

#[test]
fn move_node_relocates_subtree_with_comments_intact() {
    let src = "\
component App
  view
    column(gap=8)
      row(gap=4)
        text(\"Moved\")
      row(gap=4)
        text(\"Stay\")
";
    let cst = parse_cst(src);
    let moved = cst
        .move_node(
            "Component.App/view/column[0]/row[0]/text[0]",
            "Component.App/view/column[0]/row[1]",
            0,
        )
        .expect("move succeeds");
    assert_eq!(parse_cst(&moved).text(), moved);
    let after = parse_cst(&moved);
    let first_in_row1 = after
        .find_by_address("Component.App/view/column[0]/row[1]/text[0]")
        .expect("moved text at row[1]/text[0]");
    assert!(first_in_row1.text().contains("\"Moved\""));
}

#[test]
fn multiline_strings_and_templates_round_trip_losslessly() {
    let src = "\
component Doc
  derive body = \"\"\"
    line one
    line two
  \"\"\"
  derive tpl = `hello
    ${name}`
  view
    text(body)
";
    let cst = parse_cst(src);
    assert_eq!(cst.text(), src);
}

#[test]
fn error_recovery_preserves_unrecognized_bytes() {
    let broken = "component Bad\n  view\n    text(@#$% \"unterminated\n";
    let cst = parse_cst(broken);
    assert_eq!(cst.text(), broken);
}

// ---- W1 seeded failure tests (LLP 1177.010) ----

#[derive(Clone, Copy)]
enum SeededFault {
    None,
    DropComment,
    AlterLiteral,
    ShiftAddress,
}

fn verify_invariants(src: &str, fault: SeededFault) -> Result<(), String> {
    let cst = parse_cst(src);
    let mut rendered = cst.text();
    match fault {
        SeededFault::None => {}
        SeededFault::DropComment => {
            rendered = rendered.replace("// Title field", "");
        }
        SeededFault::AlterLiteral => {
            rendered = rendered.replace("\"1.00\"", "\"1\"");
        }
        SeededFault::ShiftAddress => {
            let shifted = "Component.NoteDetail/view/column[0]/button[1]";
            if cst.find_by_address(shifted).is_none() {
                return Err(format!("shifted address `{shifted}` missed"));
            }
        }
    }
    if rendered != src {
        return Err("lossless CST round-trip diverged from source".into());
    }
    if cst
        .find_by_address("Component.NoteDetail/view/column[0]/button[0]")
        .is_none()
    {
        return Err("expected button[0] address missing".into());
    }
    Ok(())
}

#[test]
fn w1_seeded_cst_faults_are_refused() {
    assert!(verify_invariants(SAMPLE, SeededFault::None).is_ok());
    assert!(verify_invariants(SAMPLE, SeededFault::DropComment).is_err());
    assert!(verify_invariants(SAMPLE, SeededFault::AlterLiteral).is_err());
    assert!(verify_invariants(SAMPLE, SeededFault::ShiftAddress).is_err());
}

#[test]
fn apps_corpus_round_trips_byte_exact_and_fast() {
    let apps_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps");
    let mut files = Vec::new();
    fn collect(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                collect(&path, out);
            } else if path.extension().and_then(|e| e.to_str()) == Some("contract") {
                out.push(path);
            }
        }
    }
    collect(&apps_dir, &mut files);
    assert!(
        !files.is_empty(),
        "expected tracked .contract files in apps/"
    );
    for path in &files {
        let src = std::fs::read_to_string(path).expect("read contract file");
        let started = std::time::Instant::now();
        let cst = parse_cst(&src);
        let elapsed = started.elapsed();
        assert_eq!(
            cst.text(),
            src,
            "lossless round-trip failed on {}",
            path.display()
        );
        assert!(
            elapsed.as_millis() < 200,
            "CST parse of {} took {:?}",
            path.display(),
            elapsed
        );
    }
}
