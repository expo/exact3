//! W1 CLI & multi-file attribution tests for LLP 1230.000 D3 (`S2`):
//! - Single-phase Slate fixes apply in 1 pass via `check_path` -> `apply_machine_fixes`;
//! - Cross-phase Slate fixes (lex `S002` + HIR `H018`) repair cleanly in `<= 2` passes via `check_and_fix_path`;
//! - `S009` (`"${price}"`) emits 2 `PossiblyWrong` fixes never auto-applied by `--fix`;
//! - Multi-file attribution: a defect inside an **imported** `./parts.contract` targets ONLY
//!   `./parts.contract` with its own SHA-256 revision and leaves entry `app.contract` byte-identical.

use contract::edits::{
    apply_machine_fixes, check_and_fix_path, check_path, sha256_revision, FixApplicability,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "exact3-llp1230-000-{tag}-{}-{id}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn s2_single_phase_and_cross_phase_slate_fixes_and_s009_refusal() {
    let dir = TempDir::new("fixes");

    // (a) Single-phase Slate defects (`S001` wrapped `+4` + `S002` + `S005` + `S007` + `S011`)
    //     repair in ONE pass of check -> apply_machine_fixes to a fresh clean check.
    let single = dir.path().join("single.contract");
    fs::write(
        &single,
        "\
# legacy comment
component Counter:
  state n: int = 0
  state active: boolean = True
  derive ready = active and (n === 0)
  def inc():
    n = n + 1
  view:
      column:
        button (press=inc):
          text \"Inc\"
",
    )
    .unwrap();
    let rep1 = check_path(&single);
    assert!(!rep1.ok, "broken file must fail check");
    let applied = apply_machine_fixes(&rep1).expect("apply machine fixes");
    assert!(applied >= 5, "expected >= 5 edits applied, got {applied}");
    let rep2 = check_path(&single);
    assert!(
        rep2.ok,
        "single-phase Slate file must be clean after 1 fix pass: {:?}",
        rep2.diagnostics
    );

    // (b) Cross-phase defect (`S002` lex + `H018` HIR `.length`) repairs cleanly in <= 2 passes
    //     via `check_and_fix_path` (`contract check --fix`).
    let cross = dir.path().join("cross.contract");
    fs::write(
        &cross,
        "\
# legacy comment
component Cross:
  state s: string = \"hello\"
  derive n = s.length
  view:
    text s
",
    )
    .unwrap();
    let (final_rep, total_applied) = check_and_fix_path(&cross).expect("cross-phase fix succeeds");
    assert!(
        final_rep.ok,
        "cross-phase file must be clean after <= 2 passes: {:?}",
        final_rep.diagnostics
    );
    assert!(
        total_applied >= 2,
        "expected >= 2 edits, got {total_applied}"
    );
    let repaired_text = fs::read_to_string(&cross).unwrap();
    assert!(repaired_text.contains("// legacy comment"));
    assert!(repaired_text.contains("s.scalars"));

    // (c) `S009` (`"${price}"`) emits 2 `PossiblyWrong` choices and is NEVER auto-applied.
    let dollar = dir.path().join("dollar.contract");
    let dollar_src = "component Price:\n  view:\n    text \"${price}\"\n";
    fs::write(&dollar, dollar_src).unwrap();
    let drep = check_path(&dollar);
    assert!(!drep.ok);
    let s009 = drep
        .diagnostics
        .iter()
        .find(|d| d.error.id == "S009")
        .expect("S009 diagnostic present");
    assert_eq!(s009.fixes.len(), 2, "S009 must emit 2 choices");
    assert!(
        s009.fixes
            .iter()
            .all(|f| f.applicability == FixApplicability::PossiblyWrong),
        "both S009 choices must be PossiblyWrong"
    );
    let (after_fix, n_applied) = check_and_fix_path(&dollar).expect("check_and_fix runs");
    assert_eq!(n_applied, 0, "S009 must never be auto-applied");
    assert!(!after_fix.ok);
    assert_eq!(
        fs::read_to_string(&dollar).unwrap(),
        dollar_src,
        "file with only PossiblyWrong fixes must remain untouched"
    );
}

#[test]
fn s2_multifile_imported_slate_defect_targets_only_imported_file() {
    // 1. Direct-PIC multi-file fixture with an imported HIR `H018` defect in `./parts.contract`.
    //    Previously `slate_bridge.rs:167` wrongly attributed every HIR error to `app.contract`!
    let dir1 = TempDir::new("mf1");
    let entry1 = dir1.path().join("app.contract");
    let parts1 = dir1.path().join("parts.contract");
    let entry1_src = "\
use Badge from \"./parts.contract\"

component App:
  view:
    Badge(label=\"hi\")
";
    let parts1_src = "\
export component Badge(label: string):
  derive n = label.length
  view:
    text label
";
    fs::write(&entry1, entry1_src).unwrap();
    fs::write(&parts1, parts1_src).unwrap();

    let rep1 = check_path(&entry1);
    assert!(!rep1.ok, "imported H018 must fail check");
    let h018 = rep1
        .diagnostics
        .iter()
        .find(|d| d.error.id == "H018")
        .expect("H018 reported");
    let err_file = h018
        .error
        .file
        .as_deref()
        .expect("H018 has file attribution");
    assert!(
        err_file.ends_with("parts.contract"),
        "imported H018 must attribute to parts.contract, NOT app.contract: got {}",
        err_file.display()
    );
    assert!(!h018.fixes.is_empty(), "imported H018 must carry SlateFix");
    let fix_file = &h018.fixes[0].files[0];
    assert!(
        fix_file.file.ends_with("parts.contract"),
        "fix must target parts.contract, got {}",
        fix_file.file
    );
    assert_eq!(
        fix_file.revision,
        sha256_revision(parts1_src),
        "fix revision must match parts.contract's exact SHA-256"
    );

    let applied = apply_machine_fixes(&rep1).expect("apply imported fix");
    assert_eq!(applied, 1);
    assert_eq!(
        fs::read_to_string(&entry1).unwrap(),
        entry1_src,
        "entry app.contract must stay byte-identical"
    );
    assert!(
        fs::read_to_string(&parts1)
            .unwrap()
            .contains("label.scalars"),
        "parts.contract must be repaired"
    );
    assert!(
        check_path(&entry1).ok,
        "re-check after repairing parts.contract must succeed"
    );

    // 2. Imported syntax defects (`S002` + `S005` + `S011`) in `./parts.contract`.
    let dir2 = TempDir::new("mf2");
    let entry2 = dir2.path().join("app.contract");
    let parts2 = dir2.path().join("parts.contract");
    let entry2_src = "\
use Card from \"./parts.contract\"

component App:
  view:
    Card()
";
    let parts2_src = "\
# legacy comment in imported file
export component Card:
  state n: int = 0
  derive isZero = n === 0
  def ping():
    n = n + 1
  view:
    button (press=ping):
      text \"card\"
";
    fs::write(&entry2, entry2_src).unwrap();
    fs::write(&parts2, parts2_src).unwrap();

    let rep2 = check_path(&entry2);
    assert!(!rep2.ok);
    for code in ["S002", "S005", "S011"] {
        let diag = rep2
            .diagnostics
            .iter()
            .find(|d| d.error.id == code)
            .unwrap_or_else(|| panic!("expected {code} in {:?}", rep2.diagnostics));
        assert!(
            diag.error
                .file
                .as_deref()
                .is_some_and(|p| p.ends_with("parts.contract")),
            "{code} must target parts.contract"
        );
        assert_eq!(
            diag.fixes[0].files[0].revision,
            sha256_revision(parts2_src),
            "{code} fix revision must match parts.contract"
        );
    }
    let applied2 = apply_machine_fixes(&rep2).expect("apply imported syntax fixes");
    assert_eq!(applied2, 3);
    assert_eq!(
        fs::read_to_string(&entry2).unwrap(),
        entry2_src,
        "entry app.contract must stay byte-identical"
    );
    assert!(
        check_path(&entry2).ok,
        "multi-file app must pass cleanly after fixing imported parts.contract: {:?}",
        check_path(&entry2).diagnostics
    );
}
