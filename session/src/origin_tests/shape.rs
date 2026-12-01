//! The catalog knows the collection's shape by a digest of its declaration: a start whose
//! declaration of the shape differs from the one that wrote the rows is refused by name,
//! the rows untouched and shown again when the source is restored, and a shape the
//! collection does not hold changes nothing. The seed is a catalog that knows the shape by
//! its type id, which admits a reorder and refuses an unrelated shape.

use super::*;
use exact_collection_api::Descriptor;
use exact_plan::collection::CollectionPlan;

const BASE: &str = r#"shape Note
  id: string
  title: string
  body: string
collection notes: Note key id origin
  order (id)
component Notes
  state draft = ""
  action typeTitle(v: string)
    draft = v
  action add
    write notes.add(Note(title=draft, body="b"))
  view
    column
      input value=draft input=typeTitle aria-label="Title" testId="draft"
      button "Add note" press=add testId="add"
      if failed(notes)
        text "Unavailable" testId="failed"
      if current(notes)
        text "Ready" testId="ready"
      list virtualized=true height=384 estimated-item-height=48 testId="notes"
        for n in notes
          row height=48
            text n.title
"#;

const REFUSED: &str = "the collection `notes` was written by another declaration of its \
                       shape; this build has no migration yet";

/// The refusal of a start on `data`, which another declaration wrote: it names the rows.
fn refused(data: &Path) -> String {
    let at = data.display();
    let remedy = "restore that declaration, or move or delete them to start with none";
    format!("{REFUSED}; its rows are in `{at}`: {remedy}")
}

/// Each edit of the base source, as replacements that must each match exactly once.
const EDITS: [(&str, &[(&str, &str)]); 7] = [
    (
        "reorder",
        &[(
            "  title: string\n  body: string\n",
            "  body: string\n  title: string\n",
        )],
    ),
    (
        "rename",
        &[
            ("  body: string\n", "  text: string\n"),
            ("body=\"b\"", "text=\"b\""),
        ],
    ),
    (
        "kind",
        &[
            ("  body: string\n", "  body: number\n"),
            ("body=\"b\"", "body=1"),
        ],
    ),
    (
        "added",
        &[
            ("  body: string\n", "  body: string\n  more: string\n"),
            ("body=\"b\"", "body=\"b\", more=\"m\""),
        ],
    ),
    ("removed", &[("  body: string\n", ""), (", body=\"b\"", "")]),
    (
        "key",
        &[
            ("key id", "key body"),
            ("order (id)", "order (body)"),
            (
                "Note(title=draft, body=\"b\")",
                "Note(id=\"i\", title=draft)",
            ),
        ],
    ),
    (
        "unrelated",
        &[(
            "shape Note\n",
            "shape Other\n  x: number\n  y: string\nshape Note\n",
        )],
    ),
];

/// The base source with `edits` made, each anchor matched exactly once.
fn edited(edits: &[(&str, &str)]) -> String {
    let mut source = BASE.to_owned();
    for (from, to) in edits {
        assert_eq!(
            source.matches(from).count(),
            1,
            "{from:?} once in the source"
        );
        source = source.replacen(from, to, 1);
    }
    source
}

/// An app directory holding `source` under the fixture's manifest.
fn app_with(source: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("app.contract"), source).unwrap();
    std::fs::copy(app().join("app.json"), dir.path().join("app.json")).unwrap();
    dir
}

/// The counted writer, its catalog knowing the shape by its type id: the seed.
struct TypeId(Counting);

impl Door for TypeId {
    fn post(
        &self,
        work: Posted<CollectionCapability>,
    ) -> Result<(), Box<NotPosted<CollectionCapability>>> {
        Door::post(&self.0, work)
    }
    fn pumped(&self) {
        Door::pumped(&self.0)
    }
    fn schema(plan: &CollectionPlan, app_id: &str) -> Result<Descriptor<'static>, String> {
        exact_engine_origin::catalog(plan, app_id, plan.declaration().shape.0)
    }
}

/// An edit's name and its start's outcome: the titles shown, or the refusal.
type Outcome = (&'static str, Result<Vec<String>, String>);

/// Each start's outcome on a directory the base wrote one note to, by edit, and the titles
/// the base shows when started again after every edit was tried.
fn started<D: Door>(
    door: fn(Worker<CollectionCapability>, Shared) -> D,
) -> (Vec<Outcome>, Vec<String>, PathBuf) {
    let data = tempfile::tempdir().unwrap();
    let data = data.path().canonicalize().unwrap();
    let titles = |launched: Hostless<D>| launched.window().into_iter().map(|(_, t)| t).collect();
    let base = app_with(BASE);
    let mut first = launched_at(base.path(), &data, door).unwrap();
    first.add("kept");
    first.settle();
    drop(first);
    let outcomes = (EDITS.iter())
        .map(|(name, edits)| {
            let app = app_with(&edited(edits));
            (*name, launched_at(app.path(), &data, door).map(titles))
        })
        .collect();
    let restored = launched_at(base.path(), &data, door).unwrap();
    (outcomes, titles(restored), data)
}

#[test]
fn another_declaration_of_the_shape_is_refused_and_the_rows_kept() {
    let (outcomes, restored, data) = started(Counting);
    for (name, outcome) in &outcomes {
        match *name {
            "unrelated" => assert_eq!(outcome, &Ok(vec!["kept".to_owned()]), "{name}"),
            _ => assert_eq!(outcome, &Err(refused(&data)), "{name}"),
        }
    }
    assert_eq!(restored, ["kept"], "the rows, after every edit was refused");
}

#[test]
fn a_catalog_that_knows_the_shape_by_its_type_id_is_refused() {
    let (outcomes, _, data) = started(|worker, count| TypeId(Counting(worker, count)));
    let outcome = |name| &outcomes.iter().find(|(n, _)| *n == name).unwrap().1;
    assert!(outcome("reorder").is_ok(), "the seed admits a reorder");
    assert_eq!(
        outcome("unrelated"),
        &Err(refused(&data)),
        "and refuses an unrelated shape"
    );
}

/// Each file under `dir`, by its path there, and its bytes.
pub(super) fn files(dir: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
    let mut files = std::collections::BTreeMap::new();
    let mut dirs = vec![dir.to_owned()];
    while let Some(at) = dirs.pop() {
        for entry in std::fs::read_dir(&at).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                dirs.push(path);
            } else {
                let bytes = std::fs::read(&path).unwrap();
                files.insert(path.strip_prefix(dir).unwrap().to_owned(), bytes);
            }
        }
    }
    files
}

/// Whether a later start reads `rows` from `files`, a data directory as [`files`] took it:
/// a start of `app` over a copy shows those titles, so the rows are there and the catalog
/// still admits the declaration that wrote them. A copy, because a start may write.
fn rows_and_catalog_kept(
    app: &Path,
    files: &std::collections::BTreeMap<PathBuf, Vec<u8>>,
    rows: &[&str],
) -> Result<(), String> {
    let copy = tempfile::tempdir().unwrap();
    let data = copy.path().canonicalize().unwrap();
    for (name, bytes) in files {
        let path = data.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }
    let started = launched_at(app, &data, Counting)?;
    let titles: Vec<_> = started.window().into_iter().map(|(_, t)| t).collect();
    if titles == rows {
        Ok(())
    } else {
        Err(format!("a later start reads {titles:?}"))
    }
}

/// Rows written under `dev.exact.notes`, then a start under `dev.exact.notes2` with the
/// same source: refused naming both ids and the directory, saying whose rows they are, with
/// no advice to delete them. Then a start under the first id with another shape: the
/// shape's sentence. Neither refused start changes the rows or the catalog, and the rows
/// are shown under the first id again.
#[test]
fn a_changed_app_id_is_not_called_a_changed_shape() {
    let data = tempfile::tempdir().unwrap();
    let data = data.path().canonicalize().unwrap();
    let base = app_with(BASE);
    let manifest = base.path().join("app.json");
    let first_id = std::fs::read_to_string(&manifest).unwrap();
    assert_eq!(first_id.matches("\"dev.exact.notes\"").count(), 1);
    let mut first = launched_at(base.path(), &data, Counting).unwrap();
    first.add("kept");
    first.settle();
    drop(first);
    let second_id = first_id.replace("\"dev.exact.notes\"", "\"dev.exact.notes2\"");
    std::fs::write(&manifest, second_id).unwrap();
    let other_app = launched_at(base.path(), &data, Counting).map(drop);
    let after = files(&data);
    std::fs::write(&manifest, &first_id).unwrap();
    let shape = app_with(&edited(EDITS[2].1));
    let other_shape = launched_at(shape.path(), &data, Counting).map(drop);
    let last = files(&data);
    let at = data.display();
    let whose = format!(
        "the rows in `{at}` are the collection `notes` of the app with id `dev.exact.notes`, \
         and this app's id is `dev.exact.notes2`: to open them, state `dev.exact.notes` as \
         `app.id` in `{}`",
        manifest.display()
    );
    assert_eq!(other_app, Err(whose), "another app's id");
    assert!(
        !other_app.unwrap_err().contains("delete"),
        "no advice to delete"
    );
    assert_eq!(
        other_shape,
        Err(refused(&data)),
        "another shape, the same id"
    );
    let kept = |files| rows_and_catalog_kept(base.path(), files, &["kept"]);
    assert_eq!(kept(&after), Ok(()), "another app");
    assert_eq!(kept(&last), Ok(()), "another shape");
    // The seed: a directory that holds no rows starts, and is told from one that kept them.
    let empty = kept(&Default::default());
    assert_eq!(empty, Err("a later start reads []".into()), "no rows");
    let restored = launched_at(base.path(), &data, Counting).unwrap();
    let titles: Vec<_> = restored.window().into_iter().map(|(_, t)| t).collect();
    assert_eq!(titles, ["kept"], "the rows, under the first id");
}
