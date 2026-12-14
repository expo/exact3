//! A capsule's input contract is the declared inputs' shapes in their declared order, and
//! each variant by its tag, in declared order, and by its fingerprint: a hash of its enum's
//! and its own declared names, which a delivery build keeps where it holds no names. A name
//! is compared only where both sides hold one. So a capsule recorded natively opens in a
//! delivery and one recorded there opens natively, and an input renamed, or two of one shape
//! exchanged, is refused in every direction.
use super::*;
use crate::events::Inputs;
use crate::replay::{input_shapes, OpenOptions};
use exact_game_core::data::{self, Data, Named, Printed, Shape, Writer};
use exact_game_core::{Identity, InputEvent, InputKind, Sim};

use crate::replay::legacy_content::Legacy;

/// The kept capsule, recorded natively with every name, before inputs carried fingerprints.
fn kept() -> Capsule {
    let text = include_str!("fixtures/legacy-input.capsule.hex");
    let digits: Vec<u8> = text.bytes().filter(u8::is_ascii_hexdigit).collect();
    let byte = |pair: &[u8]| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap();
    Capsule::decode(&digits.chunks(2).map(byte).collect::<Vec<_>>()).unwrap()
}

/// The kept capsule's world hash at its end.
const KEPT: u64 = 0x14cc_939f_fda6_8c5c;

fn read(metadata: &[u8]) -> Inputs {
    Inputs::read(metadata, |e| panic!("{e:?}")).unwrap()
}

/// This build's input shape.
fn shape() -> Shape {
    Sim::describe::<Legacy>().input_shapes
}

/// This build's input metadata, as a native build writes it.
fn native() -> Vec<u8> {
    crate::events::metadata(&shape())
}

/// Input metadata as a delivery writes it: the same, every name empty.
fn delivery(metadata: &[u8]) -> Vec<u8> {
    let mut inputs = read(metadata);
    for v in inputs.enums.iter_mut().flat_map(|(_, v)| v) {
        v.name.clear();
    }
    inputs.bytes()
}

/// Input metadata as a build before fingerprints wrote it, every name empty: its shape, then
/// each enum's variants' tags and names.
fn old_unnamed(metadata: &[u8]) -> Vec<u8> {
    let inputs = read(metadata);
    let mut w = Writer::new();
    inputs.shape.encode(&mut w);
    for (id, variants) in &inputs.enums {
        w.u64(*id);
        w.len(variants.len());
        for v in variants {
            w.u32(v.tag);
            w.str("");
        }
    }
    w.into_bytes()
}

/// A change another build of the same identity makes to its input kind's declaration.
#[derive(Clone, Copy, Debug)]
enum Change {
    /// `Released` is declared before `Pressed`, so each takes the other's tag.
    Exchanged,
    /// `Released` is renamed `Lifted`, keeping its tag.
    Renamed,
}

/// This build's metadata as a build with that change writes it.
fn changed(metadata: &[u8], change: Change) -> Vec<u8> {
    let mut inputs = read(metadata);
    let kind = data::fnv1a(InputKind::NAME.as_bytes());
    let (_, variants) = inputs.enums.iter_mut().find(|(id, _)| *id == kind).unwrap();
    assert_eq!((variants[0].tag, variants[1].tag), (0, 1));
    match change {
        Change::Exchanged => {
            let (first, second) = variants.split_at_mut(1);
            std::mem::swap(&mut first[0].print, &mut second[0].print);
            std::mem::swap(&mut first[0].name, &mut second[0].name);
        }
        Change::Renamed => {
            variants[1].print = data::variant_fingerprint(InputKind::NAME, "Lifted");
            variants[1].name = "Lifted".into();
        }
    }
    inputs.bytes()
}

/// The capsule with this input metadata, read again from its bytes.
fn with_shapes(mut capsule: Capsule, shapes: Vec<u8>) -> Capsule {
    capsule.header.input_shapes = shapes;
    capsule.original = None;
    Capsule::decode(&capsule.encode()).unwrap()
}

/// The capsule opened (`mode` 3 is the seed that compares names where one side has none, 4
/// the seed that compares no fingerprint) and played to its end: the world's hash.
fn played(capsule: &Capsule, mode: u8) -> Result<u64, Error> {
    let options = OpenOptions {
        shape_fault: mode,
        ..Default::default()
    };
    let mut replay = Replay::open_options::<Legacy>(capsule, Identity::default(), options)?;
    replay.step_to(capsule.end_tick())?;
    Ok(replay.sim().hash())
}

/// The id of the record of the current input shapes whose name ends so.
fn record_id(shape: &Shape, suffix: &str) -> Option<u64> {
    match shape {
        Shape::Record(r) if r.name.ends_with(suffix) => Some(r.id),
        Shape::Record(r) => r.fields.iter().find_map(|f| record_id(&f.shape, suffix)),
        Shape::Enum(e) => e
            .variants
            .iter()
            .flat_map(|v| &v.fields)
            .find_map(|f| record_id(&f.shape, suffix)),
        Shape::Seq(s, _) | Shape::Array(s, _) | Shape::Option(s) => record_id(s, suffix),
        _ => None,
    }
}

/// These input shapes with `Ray`'s two fields swapped, and every name kept or dropped.
fn reordered(names: bool) -> Vec<u8> {
    fn swap(shape: &mut Shape) {
        match shape {
            Shape::Record(r) => {
                if r.name.ends_with("Ray") {
                    r.fields.swap(0, 1);
                }
                r.fields.iter_mut().for_each(|f| swap(&mut f.shape));
            }
            Shape::Enum(e) => e
                .variants
                .iter_mut()
                .flat_map(|v| &mut v.fields)
                .for_each(|f| swap(&mut f.shape)),
            Shape::Seq(s, _) | Shape::Array(s, _) | Shape::Option(s) => swap(s),
            _ => {}
        }
    }
    let mut shape = Sim::describe::<Legacy>().input_shapes;
    swap(&mut shape);
    let bytes = crate::events::metadata(&shape);
    if names {
        bytes
    } else {
        delivery(&bytes)
    }
}

/// Stated before the run: every variant of every enum an input event holds has a
/// fingerprint, the hash of its enum's and its own declared names, and no two are equal.
#[test]
fn each_input_variant_carries_the_fingerprint_of_its_declared_names() {
    fn walk(shape: &Shape, out: &mut Vec<(u64, u64)>, seen: &mut std::collections::BTreeSet<u64>) {
        match shape {
            Shape::Enum(e) if seen.insert(e.id) => {
                for v in &e.variants {
                    let print = crate::events::print(e.id, v.tag);
                    out.push((print, data::variant_fingerprint(e.name, v.name)));
                    v.fields.iter().for_each(|f| walk(&f.shape, out, seen));
                }
            }
            Shape::Record(r) => r.fields.iter().for_each(|f| walk(&f.shape, out, seen)),
            Shape::Seq(s, _) | Shape::Array(s, _) | Shape::Option(s) => walk(s, out, seen),
            _ => {}
        }
    }
    let mut prints = Vec::new();
    walk(&InputEvent::shape(), &mut prints, &mut Default::default());
    let expected = InputKind::PRINTS.len() + exact_game_core::PointerPhase::PRINTS.len();
    #[cfg(exact_game_two_contacts)]
    let expected = expected + exact_game_core::ContactSlot::PRINTS.len();
    assert_eq!(prints.len(), expected, "{prints:x?}");
    assert!(
        prints.iter().all(|(print, named)| print == named),
        "{prints:x?}"
    );
    let mut distinct: Vec<_> = prints.iter().map(|(print, _)| *print).collect();
    distinct.sort_unstable();
    distinct.dedup();
    assert_eq!(distinct.len(), prints.len());
    assert_ne!(
        data::variant_fingerprint("InputKind", "Pressed"),
        data::variant_fingerprint("InputKind", "Released")
    );
}

/// Stated before the run: the kept capsule, re-recorded by this build (its metadata this
/// build's), plays to its pinned hash with its names and without them, as a delivery records
/// it; and this build's metadata reads back to its bytes.
#[test]
fn a_capsule_without_names_opens_and_plays_as_one_with_them() {
    let named = with_shapes(kept(), native());
    let unnamed = with_shapes(kept(), delivery(&native()));
    assert_ne!(named.header.input_shapes, unnamed.header.input_shapes);
    assert_eq!(played(&named, 0), Ok(KEPT));
    assert_eq!(played(&unnamed, 0), Ok(KEPT));
    assert_eq!(read(&native()).bytes(), native());
}

/// Stated before the run: an input renamed, or two of one shape exchanged, between a native
/// build and a delivery, in both directions, and between two deliveries, is refused naming
/// the recorded input by its fingerprint and tag (E0509), and by its name where either side
/// holds it (E0508); a delivery's capsule of the other build is refused by the open itself.
#[test]
fn an_input_renamed_or_exchanged_is_refused_by_its_fingerprint() {
    let a = native();
    let kind = data::fnv1a(InputKind::NAME.as_bytes());
    let mut refused = vec![];
    for change in [Change::Exchanged, Change::Renamed] {
        let b = changed(&a, change);
        // The recorded metadata, this build's, and whether either side holds the recorded
        // input's name.
        let cases = [
            ("delivery to native", delivery(&b), a.clone(), true),
            ("native to delivery", a.clone(), delivery(&b), true),
            ("delivery to native", delivery(&a), b.clone(), true),
            ("native to delivery", b.clone(), delivery(&a), true),
            ("delivery to delivery", delivery(&a), delivery(&b), false),
            ("native to native", a.clone(), b.clone(), true),
        ];
        for (direction, recorded, build, named) in cases {
            let first = read(&recorded)
                .enums
                .into_iter()
                .find(|(id, _)| *id == kind);
            let (_, variants) = first.unwrap();
            // The first input that differs: `Pressed`'s tag where two were exchanged, and
            // `Released`'s where it was renamed.
            let input = &variants[matches!(change, Change::Renamed) as usize];
            let error = input_shapes(&recorded, &shape(), &build, 0).unwrap_err();
            let text = error.to_string();
            let print = format!("{:#018x}", input.print);
            // A renamed input's old name is held only by a capsule that holds names; an
            // exchanged one's is held by either side that holds names.
            let named = named && !(matches!(change, Change::Renamed) && input.name.is_empty());
            let code = if named { "E0508" } else { "E0509" };
            let tag = format!("at tag {}", input.tag);
            if error.code() != code || !text.contains(&print) || !text.contains(&tag) {
                refused.push(format!("{change:?} {direction}: {text} ({})", error.code()));
            }
        }
        // A delivery's capsule of the changed build, opened and played by this one.
        let error = played(&with_shapes(kept(), delivery(&b)), 0).unwrap_err();
        if !matches!(error.code(), "E0508" | "E0509") {
            refused.push(format!("{change:?} opened: {error}"));
        }
    }
    assert!(refused.is_empty(), "{refused:#?}");
}

/// Stated before the run: a capsule written before inputs carried fingerprints opens where
/// both sides hold every name, and plays to its pin; one without names, or opened by a build
/// without them (a delivery), is refused with E0510, which names the re-record.
#[test]
fn a_capsule_written_before_fingerprints_opens_only_where_both_sides_hold_names() {
    let old = kept();
    assert_eq!(played(&old, 0), Ok(KEPT));
    let unnamed = with_shapes(kept(), old_unnamed(&native()));
    assert_eq!(played(&unnamed, 0).map_err(|e| e.code()), Err("E0510"));
    let opened = input_shapes(&old.header.input_shapes, &shape(), &delivery(&native()), 0);
    let error = opened.unwrap_err();
    assert_eq!(error.code(), "E0510");
    assert!(error.to_string().contains("record it again"), "{error}");
}

/// Stated before the run: a contract whose order differs is refused with and without names,
/// naming the input by its id and by the name this build holds; one with an input this
/// build lacks, held without its name, is refused naming it by its id alone.
#[test]
fn a_contract_that_differs_is_refused_by_the_inputs_id() {
    let ray = record_id(&Sim::describe::<Legacy>().input_shapes, "Ray").unwrap();
    for names in [true, false] {
        let error = played(&with_shapes(kept(), reordered(names)), 0).unwrap_err();
        let text = error.to_string();
        assert_eq!(error.code(), "E0985", "{text}");
        assert!(
            text.contains("`Ray`") && text.contains(&format!("{ray:#018x}")),
            "{text}"
        );
    }
    // A variant tag no build declares, added to the input kind with no name.
    let mut shape = Sim::describe::<Legacy>().input_shapes;
    let Shape::Record(event) = &mut shape else {
        unreachable!("an event is a record")
    };
    let Shape::Enum(kind) = &mut event.fields[2].shape else {
        unreachable!("a kind is an enum")
    };
    let id = kind.id;
    kind.variants.push(data::Variant {
        tag: 99,
        name: "",
        fields: vec![],
        retired: data::Retired::default(),
        planned: data::Planned::default(),
    });
    let shapes = delivery(&crate::events::metadata(&shape));
    let error = played(&with_shapes(kept(), shapes), 0).unwrap_err();
    let variant = format!("{:#018x}", data::variant_id(id, 99));
    assert_eq!(error.code(), "E0506", "{error}");
    assert!(error.to_string().contains(&variant), "{error}");
}

/// The seed: names compared where one side has none, which refuses a delivery's capsule.
#[cfg(debug_assertions)]
#[test]
fn seeded_names_compared_where_one_side_has_none_are_refused() {
    let unnamed = with_shapes(kept(), delivery(&native()));
    assert!(played(&unnamed, 3).is_err());
}

/// The seed: fingerprints not compared, which opens a delivery's capsule of a build that
/// exchanged two inputs and plays it, its presses read as releases.
#[cfg(debug_assertions)]
#[test]
fn seeded_fingerprints_not_compared_are_refused() {
    let exchanged = with_shapes(kept(), delivery(&changed(&native(), Change::Exchanged)));
    assert_eq!(played(&exchanged, 4), Ok(KEPT));
    let renamed = changed(&native(), Change::Renamed);
    assert_eq!(
        input_shapes(&delivery(&native()), &shape(), &renamed, 4),
        Ok(())
    );
}
