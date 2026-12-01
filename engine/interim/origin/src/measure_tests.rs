//! The origin engine measures text as an ordinary development app does: a note too long
//! for a narrow column wraps, and its text has the height the same text has in an ordinary
//! app of the same layout. The seed is a measure that ignores the offered width.

use super::development_tests::{compiled_from, origin, port, present, serve, typed};
use super::*;
use exact_engine_interim::DEFAULT_VIEWPORT;

const LONG: &str = "a note long enough to wrap over several lines in a narrow column";

/// The Notes source with each title in a column 120 wide.
fn narrow(source: &str) -> String {
    let (from, to) = (
        "            text n.title\n",
        "            column width=120\n              text n.title testId=\"title\"\n",
    );
    assert_eq!(source.matches(from).count(), 1);
    source.replacen(from, to, 1)
}

/// The same app with no collection: one note, listed from a literal.
fn ordinary(source: &str) -> String {
    let mut source = source.to_owned();
    let literal = format!("        for n in [Note(id=\"a\", title=\"{LONG}\")] key=n.id\n");
    for (from, to) in [
        ("collection notes: Note key id origin\n  order (id)\n", ""),
        (
            "    write notes.add(Note(title=draft))\n",
            "    draft = \"\"\n",
        ),
        ("        for n in notes\n", literal.as_str()),
    ] {
        assert_eq!(source.matches(from).count(), 1, "{from:?}");
        source = source.replacen(from, to, 1);
    }
    source
}

/// The height of the node with `test_id` in `engine`'s resolved scene: a macro, since the
/// origin engine's inner engine and an ordinary one are different types.
macro_rules! height {
    ($engine:expr, $test_id:expr) => {{
        let find = Question::Find {
            test_id: $test_id.into(),
        };
        let Ok(Answered::Node(Some(node))) = $engine.sync(find) else {
            panic!("find {}", $test_id);
        };
        let tables = $engine.walk().unwrap().expect("a resolved scene");
        let item = tables.items.iter().find(|item| item.node.node == node);
        item.expect("the node is in the scene").node.height
    }};
}

/// The note's text height on the origin engine `open` builds, after the note is added.
fn added(open: fn(&contract::CompiledCollection) -> Collecting) -> f32 {
    let (_dir, app) = compiled_from(&narrow(super::development_tests::NOTES));
    let mut engine = open(&app);
    let mut port = port(&app);
    engine.open("/").unwrap();
    present(&mut engine);
    serve(&mut engine, &mut port);
    typed(&mut engine, LONG);
    serve(&mut engine, &mut port);
    height!(engine.engine, "title")
}

/// The note's text height in an ordinary app of the same layout.
fn listed() -> f32 {
    let dir = tempfile::tempdir().unwrap();
    let source = ordinary(&narrow(super::development_tests::NOTES));
    std::fs::write(dir.path().join("app.contract"), source).unwrap();
    let app = exact_engine_interim::Compiled::new(&dir.path().join("app.contract")).unwrap();
    let mut engine = exact_engine_interim::Interim::compiled(&app, 7).unwrap();
    engine.open("/").unwrap();
    while let Some(revision) = engine.take_revision().unwrap() {
        let h = revision.header;
        let shown = Acknowledgement::new(h.session, h.revision, h.generation);
        assert_eq!(engine.acknowledge(shown), Verdict::Accepted);
    }
    height!(engine, "title")
}

/// The seed: a monospace measure that never wraps.
struct Unwrapped;

impl Platform for Unwrapped {
    fn measure(&self, text: &str, size: f32, _: f32) -> Metrics {
        let height = size * 1.2;
        Metrics {
            width: text.chars().count() as f32 * size * 0.6,
            height,
            baseline: height * 0.8,
        }
    }
}

#[test]
fn a_long_note_in_a_narrow_column_has_the_ordinary_apps_height() {
    let ordinary = listed();
    let origin = added(|app| Collecting::compiled(app, 7, origin()).unwrap());
    assert!(ordinary > 40., "the ordinary app wraps it: {ordinary}");
    assert_eq!(origin, ordinary);
}

#[test]
fn a_measure_that_ignores_the_width_is_refused() {
    let unwrapped = added(|app| {
        let links = exact_engine_interim::Links::ALL;
        let host = Box::new(Unwrapped);
        Collecting::new(&app.envelope, 7, host, DEFAULT_VIEWPORT, links, origin()).unwrap()
    });
    assert_ne!(unwrapped, listed());
}
