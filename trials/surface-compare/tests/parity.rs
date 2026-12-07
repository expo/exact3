//! The shared passes refuse what the canonical compiler refuses, with the
//! same diagnostics: the text profile's admission (a lock inside a dialog
//! or popover, a picker's `accept` and target), and the lowering lint
//! reported beside a type refusal.

use contract::CompileError;
use surface_compare::compile::compile_contract;
use surface_compare::compile_tsx;

/// Contract texts the canonical compiler refuses.
const REFUSED: &[(&str, &str)] = &[
    (
        "a lock inside a dialog",
        "component App\n  view\n    column\n      dialog id=\"d\"\n        column orientationlock=\"landscape\"\n",
    ),
    (
        "a lock inside a popover",
        "component App\n  view\n    column\n      column popover=\"auto\" id=\"p\"\n        text \"x\" orientationlock=\"portrait\"\n",
    ),
    (
        "a type error beside a lowering error",
        "component App\n  state n = 0\n  action go\n    n = \"many\"\n  view\n    column\n      text \"x\" color=\"notacolor\"\n      button \"Go\" press=go\n",
    ),
    (
        "a picker that accepts text",
        "component App\n  view\n    column\n      input type=\"file\" accept=\"text/plain\" id=\"f\"\n",
    ),
    (
        "a picker shown by an id no input has",
        "component App\n  action pick\n    showPicker(\"other\")\n  view\n    column\n      input type=\"file\" id=\"f\"\n      button \"Pick\" press=pick\n",
    ),
];

fn key(e: &CompileError) -> (String, u32, u32, String) {
    (e.id.clone(), e.span.line, e.span.col, e.message.clone())
}

/// Each refusal is the canonical compiler's: its first diagnostic is the
/// one `contract::compile` reports, and the list is the one the compiler
/// reports for the same text as a file.
#[test]
fn the_shared_passes_refuse_as_the_compiler_does() {
    let dir = std::env::temp_dir().join(format!("surface-compare-parity-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for (what, text) in REFUSED {
        let first = contract::compile(text).expect_err(what);
        let ours = compile_contract(text).expect_err(what);
        assert_eq!(key(&ours[0]), key(&first), "{what}");
        let path = dir.join("app.contract");
        std::fs::write(&path, text).unwrap();
        let all = contract::compile_path_source_all(&path, text, false).err().expect(what);
        let (a, b): (Vec<_>, Vec<_>) =
            (ours.iter().map(key).collect(), all.iter().map(key).collect());
        assert_eq!(a, b, "{what}");
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The two refusals the canonical text compiler adds beyond the passes:
/// the lock in a dialog, and the lint beside a type error, which are
/// refusals of their own here.
#[test]
fn the_admission_and_the_lint_are_reported() {
    let lock = compile_contract(REFUSED[0].1).expect_err("a lock inside a dialog");
    assert_eq!(
        lock.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
        ["orientationlock-in-top-layer"]
    );
    let both = compile_contract(REFUSED[2].1).expect_err("two errors");
    let ids: Vec<&str> = both.iter().map(|e| e.id.as_str()).collect();
    assert_eq!(ids.len(), 2, "{ids:?}");
    assert!(ids[0].starts_with("type-") && !ids[1].starts_with("type-"), "{ids:?}");
}

/// The trial surface's spelling of the same programs is refused alike,
/// with the same ids at the same places in its own text.
#[test]
fn the_trial_surface_is_refused_alike() {
    let lock = "function App() {\n  return (\n    <column>\n      <dialog id=\"d\">\n        <column orientationlock=\"landscape\" />\n      </dialog>\n    </column>\n  );\n}\n";
    let err = compile_tsx(lock).expect_err("a lock inside a dialog");
    assert_eq!((err[0].id.as_str(), err[0].span.line), ("orientationlock-in-top-layer", 5));
    let both = "function App() {\n  const n = state(0);\n\n  function go() {\n    n = \"many\";\n  }\n\n  return (\n    <column>\n      <text color=\"notacolor\">x</text>\n      <button onPress={go}>Go</button>\n    </column>\n  );\n}\n";
    let err = compile_tsx(both).expect_err("two errors");
    let found: Vec<(&str, u32)> = err.iter().map(|e| (e.id.as_str(), e.span.line)).collect();
    let canonical = compile_contract(REFUSED[2].1).unwrap_err();
    assert_eq!(found.len(), 2, "{found:?}");
    assert_eq!(found[0].0, canonical[0].id);
    assert_eq!(found[1].0, canonical[1].id);
    assert_eq!((found[0].1, found[1].1), (5, 10));
}
