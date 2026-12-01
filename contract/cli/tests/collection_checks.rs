//! The development session's collection compile runs every check the ordinary mapped
//! compile runs: a defect each check finds is refused with the same id by the collection
//! entry on a Notes app and by the ordinary entry on the same app without its collection.
//! The seed is the collection entry as it stood before both shared one path: types,
//! analysis and the port's lowering alone, which admits each defect.

use std::path::{Path, PathBuf};

const NOTES: &str = r#"shape Note
  id: string
  title: string
collection notes: Note key id origin
  order (id)
component Notes
  state draft = ""
  action typeTitle(v: string)
    draft = v
  action add
    write notes.add(Note(title=draft))
  view
    column
      input value=draft input=typeTitle aria-label="New title" testId="draft"
      button "Add note" press=add testId="add"
      list virtualized=true height=384 estimated-item-height=48 testId="notes"
        for n in notes
          row height=48 testId=`row-${n.id}`
            text n.title
"#;

const MANIFEST: &str = r#"{"app": {"id": "dev.exact.notes", "name": "Notes"}}"#;

/// `source` with each replacement made, each anchor matched exactly once.
fn replaced(source: &str, edits: &[(&str, &str)]) -> String {
    let mut source = source.to_owned();
    for (from, to) in edits {
        assert_eq!(source.matches(from).count(), 1, "{from:?} once");
        source = source.replacen(from, to, 1);
    }
    source
}

/// The Notes app without its collection: an ordinary app.
fn plain(source: &str) -> String {
    replaced(
        source,
        &[
            ("collection notes: Note key id origin\n  order (id)\n", ""),
            (
                "    write notes.add(Note(title=draft))\n",
                "    draft = \"\"\n",
            ),
            (
                "        for n in notes\n",
                "        for n in [Note(id=\"a\", title=\"a\")] key=n.id\n",
            ),
        ],
    )
}

/// An app directory holding `source` and `files`, removed when dropped.
struct App(PathBuf);

impl App {
    fn new(name: &str, source: &str, files: &[(&str, &str)]) -> Self {
        let id = std::process::id();
        let dir = std::env::temp_dir().join(format!("contract-collection-checks-{name}-{id}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("app.contract"), source).unwrap();
        for (file, text) in files {
            let path = dir.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        Self(dir)
    }

    fn path(&self) -> PathBuf {
        self.0.join("app.contract")
    }
}

impl Drop for App {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// One defect: its name, the edits that make it in the source, the files beside the
/// source, and the id each entry refuses it by.
type Case = (
    &'static str,
    &'static [(&'static str, &'static str)],
    &'static [(&'static str, &'static str)],
    &'static str,
);

const CASES: [Case; 4] = [
    (
        "unused-component",
        &[(
            "            text n.title\n",
            "            text n.title\ncomponent Unused\n  view\n    text \"New\" color=\"notacolor\"\n",
        )],
        &[("app.json", MANIFEST)],
        "lower-attr-value",
    ),
    (
        "manifest",
        &[],
        &[("app.json", r#"{"app": {"id": "dev.exact.notes"}}"#)],
        "app-manifest",
    ),
    (
        "orientation-lock",
        &[("    column\n", "    column orientationlock=\"portrait\"\n")],
        &[(
            "app.json",
            r#"{"app": {"id": "dev.exact.notes", "name": "Notes"}, "orientation": "landscape"}"#,
        )],
        "orientationlock-outside-manifest",
    ),
    (
        "surface-arguments",
        &[],
        &[("app.json", MANIFEST), (".shells/surfaces.json", "{")],
        "analyze-surface-declaration",
    ),
];

type Collection = fn(&Path) -> Result<(), String>;

/// A case's name, the ordinary entry's outcome and the collection entry's.
type Refusal = (&'static str, Result<(), String>, Result<(), String>);

/// Each case's ids: the ordinary entry's on the plain app and `collection`'s on Notes.
fn refusals(tag: &str, collection: Collection) -> Vec<Refusal> {
    (CASES.iter())
        .map(|&(name, edits, files, _)| {
            let source = replaced(NOTES, edits);
            let notes = App::new(&format!("{tag}-{name}-notes"), &source, files);
            let ordinary = App::new(&format!("{tag}-{name}-plain"), &plain(&source), files);
            let refused = contract::compile_path_mapped(&ordinary.path()).map(drop);
            (name, refused.map_err(|e| e.id), collection(&notes.path()))
        })
        .collect()
}

fn shared(path: &Path) -> Result<(), String> {
    contract::compile_path_collection_mapped(path)
        .map(drop)
        .map_err(|e| e.id)
}

/// The seed: the collection entry before it shared the ordinary path.
fn alone(path: &Path) -> Result<(), String> {
    let source = std::fs::read_to_string(path).unwrap();
    let file = contract_syntax::parse(&source).map_err(|e| format!("{e:?}"))?;
    let checked = contract_types::check_all(&file, true, contract_lower::tags::style, None)
        .map_err(|e| format!("{e:?}"))?;
    let analysis = contract_analyze::check_all(&checked).map_err(|e| format!("{e:?}"))?;
    let root = path.parent();
    contract_lower::lower_with_collection_port_mapped(&checked, &analysis, root)
        .map(drop)
        .map_err(|e| format!("{e:?}"))
}

#[test]
fn every_check_of_the_ordinary_compile_refuses_on_the_collection_entry() {
    let found = refusals("shared", shared);
    for ((name, ordinary, collection), (_, _, _, id)) in found.iter().zip(CASES) {
        assert_eq!(ordinary, &Err(id.to_owned()), "{name}: the ordinary entry");
        assert_eq!(
            collection,
            &Err(id.to_owned()),
            "{name}: the collection entry"
        );
    }
}

#[test]
fn the_collection_entry_alone_admits_each_defect() {
    for (name, _, collection) in refusals("alone", alone) {
        assert_eq!(collection, Ok(()), "{name}: the seed admits it");
    }
}
