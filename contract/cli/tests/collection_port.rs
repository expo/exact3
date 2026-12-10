//! Only the ported entries (`compile_path_ported`, and `compile_path_collection_mapped` over
//! it) admit the origin collection port: every other compile entry the web build and the
//! Apple tool call refuses an app that declares a collection with `lower-collection-port`.
//! The seed admits the port on `compile_path_mapped`.

use contract::{CompileError, CompiledCollection};
use exact_plan::collection::{Admission, CollectionPlan};
use std::path::{Path, PathBuf};

const NOTES: &str = r#"type Note = {
  id: string,
  title: string,
}
collection notes: Note key id origin:
  order (id)
component Notes:
  state draft = ""
  action typeTitle(v: string):
    draft = v
  action add:
    write notes.add(Note(title=draft))
  view:
    column:
      input value=draft input=typeTitle aria-label="New title" testId="draft"
      button "Add note" press=add testId="add"
      list virtualized=true height=384 estimated-item-height=48 testId="notes":
        for n in notes:
          row height=48 testId=`row-${n.id}`:
            text n.title
"#;

/// An app directory holding `source`, removed when dropped.
struct App(PathBuf);

impl App {
    fn new(name: &str, source: &str) -> Self {
        let id = std::process::id();
        let dir = std::env::temp_dir().join(format!("contract-collection-port-{name}-{id}"));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("app.contract"), source).unwrap();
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

type Entry = fn(&Path) -> Result<(), CompileError>;

/// Every compile entry the web build or the Apple tool calls.
fn entries() -> Vec<(&'static str, Entry)> {
    vec![
        ("compile_path", |p| contract::compile_path(p).map(drop)),
        ("compile_path_mapped", |p| {
            contract::compile_path_mapped(p).map(drop)
        }),
        ("compile_path_mapped_with_omissions", |p| {
            contract::compile_path_mapped_with_omissions(p, true)
                .map(drop)
                .map_err(|errors| errors.into_iter().next().unwrap())
        }),
        ("compile_path_source_mapped", |p| {
            let source = std::fs::read_to_string(p).unwrap();
            contract::compile_path_source_mapped(p, &source).map(drop)
        }),
        ("compile_path_all", |p| {
            contract::compile_path_all(p, true)
                .map(drop)
                .map_err(|all| all.into_iter().next().unwrap())
        }),
    ]
}

/// Each entry that does not refuse the collection app by `lower-collection-port`.
fn admitting(app: &Path, entries: &[(&'static str, Entry)]) -> Vec<String> {
    (entries.iter())
        .filter_map(|(name, entry)| match entry(app) {
            Err(e) if e.id == "lower-collection-port" => None,
            other => Some(format!("{name}: {:?}", other.map_err(|e| e.id))),
        })
        .collect()
}

#[test]
fn every_web_and_apple_entry_refuses_the_collection_port() {
    let app = App::new("refused", NOTES);
    assert_eq!(admitting(&app.path(), &entries()), Vec::<String>::new());
}

#[test]
fn the_port_admitted_on_compile_path_mapped_is_refused() {
    let app = App::new("seed", NOTES);
    let mut seeded = entries();
    seeded[1].1 = |p| contract::compile_path_collection_mapped(p).map(drop);
    let found = admitting(&app.path(), &seeded);
    assert_eq!(found, ["compile_path_mapped: Ok(())"]);
}

#[test]
fn the_development_entry_admits_the_port_with_its_source_map() {
    let app = App::new("admitted", NOTES);
    let CompiledCollection {
        envelope,
        plan,
        map,
        directory,
    } = contract::compile_path_collection_mapped(&app.path()).unwrap();
    let opened = CollectionPlan::decode(&envelope, Admission::Open).unwrap();
    assert_eq!(opened, plan);
    assert_eq!(plan.declaration().name, "notes");
    assert_eq!(directory, app.0.canonicalize().unwrap());
    let bytes = plan.plan().encode();
    let table = map.development_table(&bytes, &directory).unwrap();
    contract::SourceMap::read_development_table(&table, &bytes).unwrap();
}

#[test]
fn manifest_finalization_keeps_collection_paging() {
    use exact_plan::collection::{Paging, SERVED_PAGED_DIGEST};

    let fixture = include_str!("../../../session/tests/fixtures/served-products/app.contract");
    let url = "  url \"https://products.example/items\"\n";
    assert_eq!(fixture.matches(url).count(), 1);
    let source = fixture.replacen(url, &format!("{url}  next link\n  max-pages 25\n"), 1);
    let app = App::new("paged", &source);
    let path = app.path();
    let original = contract::compile_path_collection_mapped(&path).unwrap();
    assert!(original.plan.plan().app_id.is_empty());
    std::fs::write(
        app.0.join("app.json"),
        include_str!("../../../session/tests/fixtures/served-products/app.json"),
    )
    .unwrap();
    let expected = Paging::new(25, None);
    for compiled in [
        contract::compile_path_collection_mapped(&path).unwrap(),
        match contract::compile_path_ported(&path).unwrap() {
            contract::PortCompiled::Collection(app) => app,
            _ => panic!("the served fixture compiles as a collection"),
        },
    ] {
        assert_eq!(
            &compiled.envelope[4..12],
            &SERVED_PAGED_DIGEST.to_le_bytes()
        );
        let (opened, paging) =
            CollectionPlan::decode_paged(&compiled.envelope, Admission::Open).unwrap();
        assert_eq!(opened.plan().app_id, "dev.exact.products");
        assert_eq!(opened, compiled.plan);
        assert_eq!(paging, expected);
    }
}

#[test]
fn the_development_entry_refuses_an_app_with_no_collection() {
    let plain = NOTES
        .replace("collection notes: Note key id origin:\n  order (id)\n", "")
        .replace(
            "    write notes.add(Note(title=draft))\n",
            "    draft = \"\"\n",
        )
        .replace(
            "        for n in notes:\n",
            "        for n in [Note(id=\"a\", title=\"a\")] key=n.id:\n",
        );
    let app = App::new("plain", &plain);
    contract::compile_path_mapped(&app.path()).expect("an ordinary app compiles");
    let refused = contract::compile_path_collection_mapped(&app.path()).err();
    assert_eq!(refused.map(|e| e.id), Some("lower-no-collection".into()));
}
