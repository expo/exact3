//! `lookup` is `inspect`'s inverse on the engine: at every state the notes slice reaches, and
//! at every state of a walk over the web fixture's unrouted list page, each node of the scene
//! is among the nodes that the place `inspect` gives it answers. A place answers through the
//! development table's smallest declarations there and `Interim::mounted`, as the row does.
use exact_engine_api::*;
use exact_engine_interim::{Capability, Interim};
use std::path::{Path, PathBuf};

/// The interim engine, checked at each state it settles in.
struct Inverse {
    engine: Interim,
    table: contract::DevelopmentTable,
    app: PathBuf,
    /// Seed: a lookup that answers only the first node each site made.
    first_only: bool,
    states: usize,
    nodes: usize,
    wrong: Vec<String>,
}

impl Inverse {
    fn new(app: &Path, first_only: bool) -> Self {
        let source = app.join("app.contract");
        let engine = Interim::new(&source, 1).expect("the app compiles");
        let (plan, map) = contract::compile_path_mapped(&source).unwrap();
        let bytes = map.development_table(&plan.encode(), app).unwrap();
        let table = contract::SourceMap::read_development_table(&bytes, &plan.encode()).unwrap();
        let app = app.into();
        let (states, nodes, wrong) = (0, 0, vec![]);
        Self {
            engine,
            table,
            app,
            first_only,
            states,
            nodes,
            wrong,
        }
    }

    /// The row's answer for the place at a node's declaration.
    fn lookup(&self, file: &str, line: u32, col: u32) -> Vec<Mounted> {
        let sites: Vec<u64> = self
            .table
            .nodes_at(file, line, col)
            .iter()
            .map(|s| s.0)
            .collect();
        let mut nodes = self.engine.mounted(&sites);
        if self.first_only {
            let mut seen = vec![];
            nodes.retain(|n| !seen.contains(&n.site) && (seen.push(n.site), true).1);
        }
        nodes
    }

    /// Every node of the scene, inspected, then looked up at its declaration's first place.
    fn check(&mut self) {
        let Ok(Some(scene)) = self.engine.walk() else {
            return;
        };
        self.states += 1;
        for item in &scene.items {
            let node = item.node.node;
            let Ok(Answered::Site(site)) = self.engine.sync(Question::Site { node }) else {
                self.wrong
                    .push(format!("node {node} has no site to inspect"));
                continue;
            };
            let Ok(Answered::Texts(files)) = self.engine.sync(Question::Sources) else {
                return self.wrong.push("the engine names no sources".into());
            };
            let file = &files[site.source.file as usize];
            let text = std::fs::read_to_string(self.app.join(file)).unwrap();
            let before = &text[..site.source.start as usize];
            let line = before.matches('\n').count() as u32 + 1;
            let col = (before.len() - before.rfind('\n').map_or(0, |i| i + 1)) as u32 + 1;
            self.nodes += 1;
            if !self
                .lookup(file, line, col)
                .iter()
                .any(|m| m.node == Some(node))
            {
                let url = self.engine.url();
                self.wrong
                    .push(format!("at {url}, {file}:{line}:{col} misses node {node}"));
            }
        }
    }
}

impl Engine for Inverse {
    type Capability = Capability;
    fn info(capability: &Capability) -> CapabilityInfo {
        Interim::info(capability)
    }
    fn post(&mut self, event: Event) -> Verdict {
        self.engine.post(event)
    }
    fn run(&mut self) -> Verdict {
        let verdict = self.engine.run();
        if verdict == Verdict::Idle {
            self.check();
        }
        verdict
    }
    fn sync(&mut self, question: Question) -> Result<Answered, Verdict> {
        self.engine.sync(question)
    }
    fn deliver(&mut self, capability: &Capability, reply: Reply) -> Verdict {
        let verdict = self.engine.deliver(capability, reply);
        self.check();
        verdict
    }
    fn take_work(&mut self) -> Vec<Work<Capability>> {
        self.engine.take_work()
    }
    fn take_cancelled(&mut self) -> Vec<Ticket> {
        self.engine.take_cancelled()
    }
    fn resize(&mut self, viewport: Viewport) -> Verdict {
        self.engine.resize(viewport)
    }
    fn refuse(&mut self, shown: Acknowledgement) -> Verdict {
        self.engine.refuse(shown)
    }
    fn acknowledge(&mut self, shown: Acknowledgement) -> Verdict {
        self.engine.acknowledge(shown)
    }
    fn take_revision(&mut self) -> Result<Option<Revision>, String> {
        self.engine.take_revision()
    }
    fn open(&mut self, url: &str) -> Result<String, Refusal> {
        let opened = self.engine.open(url);
        self.check();
        opened
    }
    fn url(&self) -> String {
        self.engine.url()
    }
    fn turns(&self, from: u64) -> Vec<Turn> {
        self.engine.turns(from)
    }
}

fn notes(first_only: bool) -> Inverse {
    let app =
        std::env::temp_dir().join(format!("exact-lookup-{}-{first_only}", std::process::id()));
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/notes");
    std::fs::create_dir_all(app.join("data")).unwrap();
    for name in ["app.contract", "app.forma", "slice.toml"] {
        std::fs::copy(source.join(name), app.join(name)).unwrap();
    }
    for file in std::fs::read_dir(source.join("data")).unwrap() {
        let file = file.unwrap();
        std::fs::copy(file.path(), app.join("data").join(file.file_name())).unwrap();
    }
    let mut inverse = Inverse::new(&app, first_only);
    let report = exact_engine_slice::run(&mut inverse, &app).expect("slice.toml reads");
    std::fs::remove_dir_all(&app).unwrap();
    assert!(report.failures().is_empty(), "{:#?}", report.failures());
    inverse
}

/// The feed entry: open it, answer its list with three rows, show the second list, answer it
/// with one, and refresh the first to two rows.
fn feed(first_only: bool) -> Inverse {
    let app = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../apps/web-fixture/feed");
    let mut e = Inverse::new(&app, first_only);
    let rows = |ids: &[&str]| {
        let rows: Vec<String> = ids
            .iter()
            .map(|i| format!(r#"{{"id":"{i}","title":"{i}"}}"#))
            .collect();
        let body = format!("[{}]", rows.join(",")).into_bytes();
        Reply::Response {
            status: 200,
            headers: vec![],
            body,
        }
    };
    let answer = |e: &mut Inverse, ids: &[&str]| {
        for w in e.take_work() {
            assert_eq!(e.deliver(&w.capability, rows(ids)), Verdict::Accepted);
        }
    };
    let press = |e: &mut Inverse, id: &str| {
        let Ok(Answered::Node(Some(node))) = e.sync(Question::Find { test_id: id.into() }) else {
            panic!("no {id} to press");
        };
        e.post(Event::Press { node });
        while e.run() != Verdict::Idle {}
    };
    e.open("/").unwrap();
    answer(&mut e, &["a", "b", "c"]);
    press(&mut e, "toggle");
    answer(&mut e, &["x"]);
    press(&mut e, "refresh");
    answer(&mut e, &["a", "d"]);
    e
}

#[test]
fn every_node_is_among_what_its_declaration_looks_up() {
    let (notes, feed) = (notes(false), feed(false));
    println!(
        "notes: {} states, {} nodes; feed: {} states, {} nodes",
        notes.states, notes.nodes, feed.states, feed.nodes
    );
    assert_eq!((notes.wrong, feed.wrong), (vec![], vec![]));
    // Floors at what the walks reach today: a walk that inspects fewer has stopped checking.
    let counts = (notes.states, notes.nodes, feed.states, feed.nodes);
    assert!(
        counts.0 >= 60 && counts.1 >= 511 && counts.2 >= 6 && counts.3 >= 98,
        "{counts:?}"
    );
}

/// Seed: a lookup that answers only the first list item's node misses every later row.
#[test]
fn seeded_a_lookup_returning_only_the_first_list_items_node_is_refused() {
    let (notes, feed) = (notes(true), feed(true));
    assert!(
        notes.wrong.iter().any(|w| w.contains("at /,")),
        "{:?}",
        notes.wrong
    );
    assert!(!feed.wrong.is_empty());
}

#[test]
fn inspection_joins_each_compiled_node_to_its_own_use() {
    let dir = tempfile::tempdir().unwrap();
    let entry = dir.path().join("app.contract");
    let source = r#"use Badge from "./badge.contract"
component App
  view
    column
      Badge(label="a")
      Badge(label="b")
      Badge(label="c")
"#;
    let declaration =
        "component Badge\n  props\n    label: string\n  view\n    text label testId=label\n";
    std::fs::write(&entry, source).unwrap();
    std::fs::write(dir.path().join("badge.contract"), declaration).unwrap();
    let (plan, _) = contract::compile_path_mapped(&entry).unwrap();
    assert_eq!(plan.component_defs.len(), 1);
    let mut engine = Interim::new(&entry, 1).unwrap();
    engine.open("/").unwrap();
    let mut first = None;
    for (use_id, id) in ["a", "b", "c"].into_iter().enumerate() {
        let Answered::Node(Some(node)) =
            engine.sync(Question::Find { test_id: id.into() }).unwrap()
        else {
            panic!("the driver did not find {id}");
        };
        let Answered::Site(site) = engine.sync(Question::Site { node }).unwrap() else {
            panic!("inspection did not find {id}");
        };
        let Answered::Texts(files) = engine.sync(Question::Sources).unwrap() else {
            panic!("inspection did not name the sources");
        };
        assert_eq!(files[site.source.file as usize], "badge.contract");
        assert_eq!(
            &declaration[site.source.start as usize..site.source.end as usize],
            "text label testId=label"
        );
        let use_site = site.instance.expect("compiled instance location");
        let matches = |site: &ComponentUseSource| {
            site.use_id as usize == use_id
                && files[site.source.file as usize] == "app.contract"
                && source.get(site.source.start as usize..site.source.end as usize)
                    == Some(format!("Badge(label=\"{id}\")").as_str())
        };
        assert!(matches(&use_site), "{id}: {use_site:?}");
        if let Some(first) = &first {
            assert!(!matches(first), "first-use inspection seed escaped");
        } else {
            first = Some(use_site);
        }
    }
}
