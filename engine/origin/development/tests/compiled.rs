//! The development entries that need the compiler: an engine opened from the app compiled
//! with its source map names its nodes by plan site, and one opened from the envelope alone
//! names none; a style trace reads the app compiled again and refuses a source changed
//! since launch.

use exact_engine_api::{Answered, Engine, Metrics, Platform, Question};
use exact_engine_origin::{Collecting, Origin};
use exact_engine_origin_development::Development;
use exact_origin_state::Draws;
use std::path::Path;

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
    column opacity=0.5 testId="column":
      input value=draft input=typeTitle aria-label="New title" testId="draft"
      button "Add note" press=add testId="add"
      list virtualized=true height=384 estimated-item-height=48 testId="notes":
        for n in notes:
          row height=48 testId=`row-${n.id}`:
            text n.title
"#;

fn origin() -> Origin {
    Origin {
        app_id: "dev.exact.notes".into(),
        epoch: 1,
        draws: Draws::Live(Box::new(|| [1; 16])),
    }
}

fn compiled(dir: &Path) -> contract::CompiledCollection {
    std::fs::write(dir.join("app.contract"), NOTES).unwrap();
    contract::compile_path_collection_mapped(&dir.join("app.contract")).unwrap()
}

/// A measure for an engine opened from the envelope alone.
struct Fixed;

impl Platform for Fixed {
    fn measure(&self, _: &str, size: f32, _: f32) -> Metrics {
        Metrics {
            width: 40.,
            height: size,
            baseline: size,
        }
    }
}

#[test]
fn a_compiled_engine_carries_its_source_map() {
    let dir = tempfile::tempdir().unwrap();
    let app = compiled(dir.path());
    let mut engine = Collecting::compiled(&app, 7, origin()).unwrap();
    engine.open("/").unwrap();
    let scene = engine.engine().scene();
    let draft = scene.iter().find(|m| m.test_id.as_deref() == Some("draft"));
    assert!(
        draft.is_some(),
        "the mapped scene names its nodes: {scene:?}"
    );
    let platform = Box::new(Fixed);
    let viewport = exact_engine_api::DEFAULT_VIEWPORT;
    let mut bare = Collecting::new(&app.envelope, 7, platform, viewport, origin()).unwrap();
    bare.open("/").unwrap();
    assert!(bare.engine().scene().is_empty(), "no map, no mapped scene");
}

#[test]
fn a_style_trace_reads_the_app_compiled_again_and_refuses_a_changed_source() {
    let dir = tempfile::tempdir().unwrap();
    let app = compiled(dir.path());
    let mut engine = Collecting::compiled(&app, 7, origin()).unwrap();
    engine.open("/").unwrap();
    let find = Question::Find {
        test_id: "column".into(),
    };
    let Ok(Answered::Node(Some(column))) = engine.sync(find) else {
        panic!("the column is found");
    };
    let trace = engine.style_trace(column, "opacity").unwrap();
    assert!(!trace.is_empty(), "the column's opacity is traced");
    assert_eq!(NOTES.matches("opacity=0.5").count(), 1);
    let changed = NOTES.replace("opacity=0.5", "opacity=0.25");
    std::fs::write(dir.path().join("app.contract"), changed).unwrap();
    let refused = engine.style_trace(column, "opacity").unwrap_err();
    assert!(refused.contains("changed since launch"), "{refused}");
}

/// A served collection's running plan is what a recompile gives, so a trace of its list
/// succeeds.
#[test]
fn a_style_trace_of_a_served_collection_succeeds() {
    const PRODUCTS: &str = r#"type Product = {
  id: number,
  title: string,
}
source products() -> Product[]:
  url "https://products.example/items"
collection items: Product key id from products():
  order (id)
component Products:
  view:
    column:
      list virtualized=true height=384 estimated-item-height=48 testId="items":
        for item in items:
          row height=48 testId=`row-${item.id}`:
            text item.title
"#;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("app.contract"), PRODUCTS).unwrap();
    let app = contract::compile_path_collection_mapped(&dir.path().join("app.contract")).unwrap();
    let origin = Origin {
        app_id: "dev.exact.products".into(),
        ..origin()
    };
    let mut engine = Collecting::compiled(&app, 7, origin).unwrap();
    engine.open("/").unwrap();
    let find = Question::Find {
        test_id: "items".into(),
    };
    let Ok(Answered::Node(Some(list))) = engine.sync(find) else {
        panic!("the list is found");
    };
    let trace = engine.style_trace(list, "height");
    assert!(trace.is_ok(), "{:?}", trace.err());
}

/// One session number: an inner engine built with another number than the one `opened` was
/// given is refused by name, and the same engine built with that number opens.
#[test]
fn an_inner_engine_on_another_session_is_refused() {
    use exact_core_engine::{CoreEngine, HostInputs};
    use exact_engine_api::DEFAULT_VIEWPORT;
    use exact_engine_origin::PlainPlatform;
    use exact_plan::{collection::CollectionPlan, Plan};
    let dir = tempfile::tempdir().unwrap();
    let app = compiled(dir.path());
    let open = |built: u64| {
        let inner = |plan: Plan, _: &CollectionPlan| {
            let host = HostInputs {
                viewport: DEFAULT_VIEWPORT,
                platform: Box::new(PlainPlatform(Box::new(Fixed))),
                column: exact_core_plan::StyleColumn::Web,
            };
            CoreEngine::new(plan, built, host)
        };
        Collecting::opened(&app.envelope, 7, DEFAULT_VIEWPORT, origin(), inner).map(drop)
    };
    let refused = open(8);
    assert_eq!(
        refused,
        Err("the inner engine runs session 8, not 7".into())
    );
    assert_eq!(open(7), Ok(()));
    println!("refused: {refused:?}");
}

/// A served collection paged by a body cursor, as `tests/fixtures/paged_served.contract` of
/// the origin engine declares it.
const PAGED: &str = r#"type Product = {
  id: number,
  title: string,
}
source products() -> Product[]:
  url "https://products.example/items"
  pointer "/items"
  next from "/next" query "cursor"
  max-pages 4
collection items: Product key id from products():
  order (id)
component Products:
  view:
    column:
      list virtualized=true height=384 estimated-item-height=48 testId="items":
        for item in items:
          row height=48 testId=`row-${item.id}`:
            text item.title
"#;

/// A paged app opens through `Development::compiled` and `Collecting::opened` alike with its
/// page loop: the envelope's paging reaches the selection, and page 1's request is its
/// source's URL.
#[test]
fn a_paged_app_opens_with_its_page_loop_on_each_development_path() {
    let source = PAGED;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("app.contract"), source).unwrap();
    let app = contract::compile_path_collection_mapped(&dir.path().join("app.contract")).unwrap();
    let compiled = Collecting::compiled(&app, 7, origin()).unwrap();
    let inner = |plan, _: &exact_plan::collection::CollectionPlan| {
        let directory = app.directory.clone();
        let compiled = exact_core_engine::Compiled::mapped(plan, &app.map, directory)?;
        exact_core_engine::CoreEngine::compiled(&compiled, 7)
    };
    let viewport = exact_engine_api::DEFAULT_VIEWPORT;
    let opened = Collecting::opened(&app.envelope, 7, viewport, origin(), inner).unwrap();
    for mut engine in [compiled, opened] {
        let counts = engine.page_counts().expect("the page loop");
        assert_eq!((counts.requests, counts.commits), (1, 0));
        engine.open("/").unwrap();
        let work = engine.take_work();
        assert_eq!(work.len(), 1, "page 1's request");
        assert_eq!(work[0].url, "https://products.example/items");
    }
}
