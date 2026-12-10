use super::*;
use crate::development_tests::{compiled_from, origin, port, present, serve, typed, NOTES};
use exact_core_plan::StyleColumn;
use exact_scene::text::Measurement;

struct Styled;
impl StyledPlatform for Styled {
    fn measure(&self, _: &Measurement<'_>) -> Metrics {
        Metrics {
            width: 40.,
            height: 47.,
            baseline: 24.,
        }
    }
}

struct Plain;
impl Platform for Plain {
    fn measure(&self, _: &str, _: f32, _: f32) -> Metrics {
        Metrics {
            width: 40.,
            height: 35.,
            baseline: 24.,
        }
    }
}

/// Open, add a note, and give the height its row's text was laid out at.
fn added_height(open: impl FnOnce(&[u8]) -> Result<Collecting, String>) -> Result<f32, String> {
    let source = NOTES.replace(
        "            text n.title\n",
        "            column:\n              text n.title testId=\"title\"\n",
    );
    let (_dir, app) = compiled_from(&source);
    let mut engine = open(&app.envelope)?;
    let mut port = port(&app);
    engine.open("/").map_err(|e| e.detail)?;
    present(&mut engine);
    serve(&mut engine, &mut port);
    typed(&mut engine, "alpha");
    serve(&mut engine, &mut port);
    let find = Question::Find {
        test_id: "title".into(),
    };
    let Ok(Answered::Node(Some(node))) = engine.sync(find) else {
        return Err("the added row is not shown".into());
    };
    let tables = engine.engine.walk().unwrap().ok_or("no resolved scene")?;
    let item = tables.items.iter().find(|item| item.node.node == node);
    Ok(item
        .ok_or("the row's text is not in the scene")?
        .node
        .height)
}

#[test]
fn the_styled_selected_origin_engine_shows_a_row_laid_out_by_the_styled_measure() {
    let styled = added_height(|envelope| {
        Collecting::from_styled_selected(
            envelope,
            7,
            Box::new(Styled),
            DEFAULT_VIEWPORT,
            exact_core_link::dynamic(StyleColumn::Web),
            CollectionLinks::FLAT,
            origin(),
        )
    });
    assert_eq!(styled, Ok(47.));
    // Seed: the unstyled sibling lays the row out by its own measure.
    let plain = added_height(|envelope| {
        Collecting::new(envelope, 7, Box::new(Plain), DEFAULT_VIEWPORT, origin())
    });
    assert_eq!(plain, Ok(35.));
    // A selection with no list is refused by name, by the inner plan's check as well.
    let no_lists = Links {
        property_mask: exact_core_link::dynamic(StyleColumn::Web).property_mask
            & !exact_core_plan::LISTS,
        ..exact_core_link::dynamic(StyleColumn::Web)
    };
    let refused = added_height(|envelope| {
        Collecting::from_styled_selected(
            envelope,
            7,
            Box::new(Styled),
            DEFAULT_VIEWPORT,
            no_lists,
            CollectionLinks::FLAT,
            origin(),
        )
    });
    assert!(
        refused
            .as_ref()
            .is_err_and(|e| e.contains("node.List") || e.contains("missing")),
        "{refused:?}"
    );
}

/// The collection plan's check, not the inner plan's, refuses a link only a write
/// argument needs: a title written from the frame's geometry. The inner plan alone
/// accepts the selection, the seed.
#[test]
fn a_link_only_a_write_argument_needs_refuses_the_styled_selected_origin_engine() {
    let (column, write) = ("    column:\n      input", "notes.add(Note(title=draft))");
    assert_eq!(
        (NOTES.matches(column).count(), NOTES.matches(write).count()),
        (1, 1)
    );
    let framed = NOTES
        .replace(column, "    column id=\"box\":\n      input")
        .replace(
            write,
            "notes.add(Note(title=frame(\"box\").width.toString()))",
        );
    let (_dir, app) = compiled_from(&framed);
    let full = exact_core_link::dynamic(StyleColumn::Web);
    let without_calls = Links {
        opcodes: |name| name != "Call" && exact_core_eval::supports(name),
        ..full
    };
    let open = |links| {
        Collecting::from_styled_selected(
            &app.envelope,
            7,
            Box::new(Styled),
            DEFAULT_VIEWPORT,
            links,
            CollectionLinks::FLAT,
            origin(),
        )
    };
    assert_eq!(open(full).err(), None);
    let err = open(without_calls).err().expect("refuse missing call link");
    assert!(err.contains("opcode.Call"), "{err}");
    let opened = CollectionPlan::decode(&app.envelope, Admission::Open).unwrap();
    assert!(without_calls
        .admit(opened.plan())
        .unwrap()
        .require_supported()
        .is_ok());
}
