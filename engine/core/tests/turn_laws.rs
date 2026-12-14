//! The core's turn laws (LLP 1190 C5): one case for each defect a reading of the core found,
//! and generated turns and splice lists that hold the rule each defect broke on every turn.
extern crate alloc;
use exact_core as engine;
#[path = "turn_laws/generator.rs"]
mod generator;

use exact_core::{
    demand::{DemandValue::Int, RootKind::MountedBinding},
    keyed::{KeyedEdit, KeyedReceipt, RowBinding},
    layout_seam::LayoutKind,
    splices::{coalesce_splices, ChildOrder, PendingSplices, SceneBase, SpliceEdit, TurnSplices},
    style_ir::{StyleOperand, StylePropId, StyleValue},
    CoreFault, CoreSession, CoreVerdict, RefusalCause, SlotId,
};
use generator::{host, node, row, session, SCHEMA, SPACE};

fn laid(id: u64) -> CoreSession {
    let mut s = CoreSession::new(id);
    s.set_layout_factory(Some(exact_core_layout::driver_all_without_inline));
    s
}

fn refused(fault: CoreFault) -> CoreVerdict {
    CoreVerdict::Refused(RefusalCause::Fault(fault))
}

/// A removed text ends the binding that wrote it, so a later change of its source commits
/// (`1190/binding-lifetime`).
#[test]
fn a_removed_text_takes_its_binding_with_it() {
    let mut s = CoreSession::new(3);
    let x = s.source(Int(1)).unwrap();
    let text = s.turn(|t| t.create_text("1")).unwrap();
    let binding = s.text_binding(x, text).unwrap();
    s.turn(|t| t.retain(binding, MountedBinding)).unwrap();
    s.turn(|t| t.remove(text)).unwrap();
    assert_eq!(s.root_count(binding, MountedBinding), 0);
    assert_eq!(s.turn(|t| t.write_cell(x, Int(2))), Ok(()));
}

/// A turn that reads and writes nothing leaves the scene base, so an edit held against that
/// base is accepted (`1190/quiet-head`).
#[test]
fn a_turn_that_changes_nothing_keeps_the_scene_base() {
    let (mut s, region, _) = session(laid(4));
    let base = s.scene_base();
    s.turn(|t| t.read(region).map(|_| ()).ok_or(CoreFault::StaleSlot))
        .unwrap();
    assert_eq!(s.scene_base(), base);
    let edit = KeyedReceipt {
        base: s.collection(region).unwrap().base(),
        edits: vec![KeyedEdit::Insert {
            at: 0,
            fields: row(1),
        }],
    };
    assert_eq!(s.turn(|t| t.apply_keyed_against(base, edit)), Ok(()));
}

/// A splice list whose output head is its input head is refused, so an unanchored insertion
/// is never taken twice (`1190/splice-replay`).
#[test]
fn a_splice_list_that_keeps_its_head_is_refused() {
    let base = SceneBase {
        acknowledged: 1,
        frozen: None,
        head: 2,
    };
    let parent = SlotId {
        slot: 9,
        generation: 1,
    };
    let pending = PendingSplices::new(base, parent, ChildOrder::default());
    let edits = [SpliceEdit::Replace {
        index: 0,
        remove: 0,
        insert: vec![SlotId {
            slot: 10,
            generation: 1,
        }],
    }];
    let turn = |head| TurnSplices {
        base,
        parent,
        anchors: &[],
        edits: &edits,
        head,
    };
    let at_its_head = coalesce_splices(&pending, turn(2)).map(|p| p.order().len());
    assert_eq!(
        at_its_head.err(),
        Some(CoreFault::StaleBase),
        "taken at its own head"
    );
    let once = coalesce_splices(&pending, turn(3)).unwrap();
    assert_eq!(once.order().len(), 1);
    let again = TurnSplices {
        base: SceneBase { head: 3, ..base },
        ..turn(3)
    };
    assert_eq!(
        coalesce_splices(&once, again).err(),
        Some(CoreFault::StaleBase),
        "taken again on the base it returns"
    );
}

/// A keyed region mounts only on a container (`1190/mount-container`).
#[test]
fn a_keyed_region_mounts_only_on_a_container() {
    let mut s = laid(5);
    let text = node(LayoutKind::Text, None, &mut s);
    let mount =
        |s: &mut CoreSession, at| s.turn(|t| t.mount_collection(at, SCHEMA, RowBinding::text(1)));
    assert_eq!(mount(&mut s, text), Err(refused(CoreFault::TypeMismatch)));
    let bare = s.turn(|t| t.create_text("bare")).unwrap();
    assert_eq!(mount(&mut s, bare), Err(refused(CoreFault::TypeMismatch)));
    let container = node(LayoutKind::Container, None, &mut s);
    assert_eq!(mount(&mut s, container), Ok(()));
}

/// A border width that rounds to the layout units it had is still a change a host paints,
/// so it advances the head and the revision's bytes carry the width (`1190/quiet-head`).
#[test]
fn a_paint_that_keeps_its_layout_units_moves_the_head() {
    let mut s = laid(6);
    let boxed = node(LayoutKind::Container, None, &mut s);
    let set = |s: &mut CoreSession, id, property, value| {
        let value = Some(StyleOperand::Value(value));
        s.turn(|t| t.set_style_value(id, property, value))
    };
    let one = StyleValue::Factor(1f32.to_bits());
    let solid = StyleValue::Keyword(2);
    set(&mut s, boxed, StylePropId::BORDER_STYLE_LEFT, solid).unwrap();
    set(&mut s, boxed, StylePropId::BORDER_WIDTH_LEFT, one).unwrap();
    let colour = StyleValue::Color(0x336699ff);
    set(&mut s, boxed, StylePropId::COLOR, colour).unwrap();
    let epoch = s.take_revision().unwrap().epoch;
    s.acknowledge(epoch).unwrap();
    let (base, mut host) = (s.scene_base(), host::read(&s));
    let rect = host.nodes[&boxed.slot].frame.unwrap().rect;
    let wider = StyleValue::Factor(1.001f32.to_bits());
    set(&mut s, boxed, StylePropId::BORDER_WIDTH_LEFT, wider).unwrap();
    assert!(s.scene_base().head > base.head && s.has_revision());
    let bytes = s.take_revision().unwrap().delta.encode().unwrap();
    host.apply(&bytes).unwrap();
    assert_eq!(host::difference(&host, &host::read(&s)), None);
    let frame = host.nodes[&boxed.slot].frame.unwrap();
    let width = frame.paint.unwrap().map(|sides| sides[3].0);
    assert_eq!((frame.rect, width), (rect, Some(1.001f32.to_bits())));
}

/// Every field of every record a revision's bytes write is seen altered: each bit of each
/// field, flipped alone, leaves bytes the judge refuses or a host that differs from a fresh
/// read. The fields are those the judge's reader names as it consumes every byte, in a
/// revision where each layout field is nonzero somewhere, in records without a layout, and
/// in every revision generated turns apply (`1190/quiet-head`).
#[test]
fn every_field_a_revision_writes_is_seen_altered() {
    use exact_core::{
        layout_seam::SessionInputs,
        scene_delta::StringProperty,
        style_ir::{Direction, Display},
    };
    let mut altered = host::Altered::default();
    // The third font column gives a named style a leading, so a font start writes one.
    let mut s = SessionInputs::with_column(13, 2).unwrap().session();
    s.set_layout_factory(Some(exact_core_layout::driver_all_without_inline));
    // A slot used, removed and acknowledged is reused at the next generation, so the
    // scroller's children name a parent generation that is not zero.
    let used = node(LayoutKind::Container, None, &mut s);
    s.turn(|t| t.remove(used)).unwrap();
    while let Some(r) = s.take_revision() {
        s.acknowledge(r.epoch).unwrap();
    }
    let held = host::read(&s);
    let px = |v: i32| StyleValue::Length(v * 64);
    s.turn(|t| {
        let scroller = generator::styled(&[
            (StylePropId::WIDTH, px(100)),
            (StylePropId::HEIGHT, px(60)),
            (StylePropId::BOX_SIZING, StyleValue::Keyword(1)),
            (StylePropId::OVERFLOW_Y, StyleValue::Keyword(2)),
            (StylePropId::PADDING, px(4)),
        ]);
        let scroller = t.layout_node("s", None, LayoutKind::Scroll, SPACE, scroller)?;
        let boxed = generator::styled(&[
            (StylePropId::BORDER_STYLE_LEFT, StyleValue::Keyword(2)),
            (
                StylePropId::BORDER_WIDTH_LEFT,
                StyleValue::Factor(1.001f32.to_bits()),
            ),
            (StylePropId::COLOR, StyleValue::Color(0x336699ff)),
            (StylePropId::DISPLAY, StyleValue::Display(Display::Flex)),
            (StylePropId::POSITION, StyleValue::Keyword(1)),
            (StylePropId::PADDING, px(3)),
        ]);
        let boxed = t.layout_node("b", Some(scroller), LayoutKind::Container, SPACE, boxed)?;
        let text = generator::styled(&[
            (StylePropId::FONT_SIZE, StyleValue::NamedFont(1)),
            (StylePropId::COLOR, StyleValue::Color(0x112233ff)),
            (
                StylePropId::DIRECTION,
                StyleValue::Direction(Direction::Rtl),
            ),
            (StylePropId::TEXT_ALIGN, StyleValue::Keyword(2)),
            (StylePropId::WEIGHT, StyleValue::Keyword(700)),
        ]);
        let text = t.layout_node("shown text", Some(boxed), LayoutKind::Text, SPACE, text)?;
        t.set_role(text, Some(3))?;
        t.set_heading_level(text, 2)?;
        t.set_string_property(text, StringProperty::Label, "label")
    })
    .unwrap();
    let bytes = s.take_revision().unwrap().delta.encode().unwrap();
    let read = host::read(&s);
    assert!(read
        .nodes
        .values()
        .any(|n| n.frame.is_some_and(|f| f.parent.is_some_and(|p| p.1 != 0))));
    let mut host = held.clone();
    host.apply(&bytes).unwrap();
    assert_eq!(host::difference(&host, &read), None, "the bytes as written");
    host::alter(&held, &bytes, &read, &mut altered);
    // Records without a layout: created, updated and removed. A node has a parent only
    // through its layout, so no record is created under a parent without one (tag 6).
    let step = |s: &mut CoreSession, host: &mut host::Scene, altered: &mut host::Altered| {
        let r = s.take_revision().unwrap();
        let (bytes, read, held) = (r.delta.encode().unwrap(), host::read(s), host.clone());
        host.apply(&bytes).unwrap();
        assert_eq!(host::difference(host, &read), None);
        host::alter(&held, &bytes, &read, altered);
        s.acknowledge(r.epoch).unwrap();
    };
    // A child whose parent is removed alone is promoted to the root (tag 10).
    let mut s = laid(19);
    let mut host = host::read(&s);
    let group = node(LayoutKind::Container, None, &mut s);
    node(LayoutKind::Text, Some(group), &mut s);
    step(&mut s, &mut host, &mut altered);
    s.turn(|t| t.remove(group)).unwrap();
    step(&mut s, &mut host, &mut altered);
    let mut s = CoreSession::new(18);
    let mut host = host::read(&s);
    let ids = s
        .turn(|t| {
            let labelled = t.create_text("b")?;
            t.set_role(labelled, Some(2))?;
            t.set_string_property(labelled, StringProperty::TestId, "id")?;
            Ok([t.create_text("a")?, labelled])
        })
        .unwrap();
    step(&mut s, &mut host, &mut altered);
    s.turn(|t| ids.iter().try_for_each(|&id| t.set_text(id, "d")))
        .unwrap();
    step(&mut s, &mut host, &mut altered);
    s.turn(|t| ids.iter().rev().try_for_each(|&id| t.remove(id)))
        .unwrap();
    step(&mut s, &mut host, &mut altered);
    let prepare = |s: &mut CoreSession| {
        s.set_layout_factory(Some(exact_core_layout::driver_all_without_inline))
    };
    for seed in 0..4 {
        let stats = generator::altered(seed, 120, &prepare).unwrap();
        for (field, (n, seen)) in stats.altered.unwrap().0 {
            let count = altered.0.entry(field).or_default();
            *count = (count.0 + n, count.1 + seen);
        }
    }
    let kinds: std::collections::BTreeSet<u8> = altered.0.keys().map(|k| k.0).collect();
    let flips: usize = altered.0.values().map(|c| c.0).sum();
    let unseen: Vec<_> = altered.0.iter().filter(|(_, c)| c.0 != c.1).collect();
    let fields = altered.0.iter().filter(|(_, c)| c.0 > 0).count();
    println!("ALTERED {fields} fields of record tags {kinds:?}, {flips} alterations");
    for ((tag, field), (n, seen)) in &altered.0 {
        println!("ALTERED tag {tag} {field}: {seen} of {n}");
    }
    let written = [1, 2, 3, 4, 5, 7, 8, 9, 10];
    assert_eq!(kinds, written.into(), "a record kind no revision wrote");
    assert!(
        unseen.is_empty(),
        "alterations the judge does not see: {unseen:?}"
    );
}

/// A font size in layout units past what a float holds exactly is kept as the word the bytes
/// carry, so bytes that alter its low bits leave another host (`1190/quiet-head`).
#[test]
fn the_judge_keeps_the_font_word_it_is_given() {
    let mut s = laid(20);
    let held = host::read(&s);
    node(LayoutKind::Container, None, &mut s);
    let bytes = s.take_revision().unwrap().delta.encode().unwrap();
    let spans = held.clone().apply(&bytes).unwrap();
    let font = spans.iter().find(|s| s.field == "font").unwrap();
    let given = |word: u32| {
        let mut altered = bytes.clone();
        altered[font.at..font.at + 4].copy_from_slice(&word.to_le_bytes());
        let mut host = held.clone();
        host.apply(&altered).unwrap();
        host
    };
    let (low, high) = (given(16_777_216), given(16_777_217));
    assert!(
        host::difference(&low, &high).is_some(),
        "two font words are one size"
    );
}

/// A side in a colour its author never wrote is a role, which a product host's publication
/// refuses: the judge refuses the revision that carries it and keeps the scene it held, and
/// a read that holds such a side is no scene a host can equal (`1190/quiet-head`).
#[test]
fn a_revision_publication_refuses_is_refused_by_the_judge() {
    let mut s = laid(15);
    let mut host = host::read(&s);
    let held = host.clone();
    let solid = generator::styled(&[
        (StylePropId::BORDER_STYLE_LEFT, StyleValue::Keyword(2)),
        (
            StylePropId::BORDER_WIDTH_LEFT,
            StyleValue::Factor(1f32.to_bits()),
        ),
    ]);
    s.turn(|t| t.layout_node("r", None, LayoutKind::Container, SPACE, solid))
        .unwrap();
    let bytes = s.take_revision().unwrap().delta.encode().unwrap();
    assert!(host.apply(&bytes).is_err(), "the role side is published");
    assert_eq!(host, held, "a refused revision changes the host");
    let read = host::read(&s);
    assert!(
        host::difference(&read, &read).is_some(),
        "a refused paint on both sides is taken for equality"
    );
}

/// A splice names its parent and each child by slot and generation; bytes that name another
/// generation for either are refused (`1190/quiet-head`).
#[test]
fn a_splice_naming_another_generation_is_refused() {
    let mut s = laid(16);
    // Two slots used, removed and acknowledged are reused at the next generation.
    let used = [0; 2].map(|_| node(LayoutKind::Container, None, &mut s));
    s.turn(|t| used.iter().try_for_each(|&id| t.remove(id)))
        .unwrap();
    while let Some(r) = s.take_revision() {
        s.acknowledge(r.epoch).unwrap();
    }
    let held = host::read(&s);
    let parent = node(LayoutKind::Container, None, &mut s);
    let child = node(LayoutKind::Container, Some(parent), &mut s);
    assert_eq!((parent.generation, child.generation), (1, 1));
    let bytes = s.take_revision().unwrap().delta.encode().unwrap();
    let mut host = held.clone();
    host.apply(&bytes).unwrap();
    let read = host::read(&s);
    assert_eq!(host::difference(&host, &read), None);
    // The last record is the parent's splice: its parent, index, removals, one child.
    let splice = bytes.len() - 29;
    assert_eq!(bytes[splice], 9);
    let word = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
    assert_eq!(
        (word(splice + 1), word(splice + 21)),
        (parent.slot, child.slot)
    );
    for (what, at) in [("parent", splice + 5), ("child", splice + 25)] {
        let mut altered = bytes.clone();
        altered[at..at + 4].copy_from_slice(&0u32.to_le_bytes());
        let mut host = held.clone();
        let seen = match host.apply(&altered) {
            Ok(_) => host::difference(&host, &read),
            Err(what) => Some(what),
        };
        assert!(
            seen.is_some(),
            "the {what}'s generation altered is not seen"
        );
    }
}

/// With typography on, a text box 5 high whose first line moves from 12 to 8 points inside
/// its held baseline advances the head, and the host decodes the new first line from the
/// bytes (`1190/quiet-head`).
#[cfg(exact_typography)]
#[test]
fn a_first_line_that_moves_inside_a_held_baseline_reaches_the_host() {
    use exact_core::layout_seam::{Grid, GridMeasure, MeasureFont, Measurement};
    struct Lines;
    impl GridMeasure for Lines {
        fn measure(
            &self,
            text: &str,
            font: MeasureFont<'_>,
            width: i32,
        ) -> Result<Measurement, CoreFault> {
            let font = font.size.units;
            let baseline = match text.starts_with('b') {
                true => font / 2,
                false => font - font / 4,
            };
            Ok(Measurement {
                width: (font / 2).min(width),
                height: font,
                baseline,
            })
        }
    }
    let mut s = CoreSession::with_text_measurer(1, Box::new(Grid(Lines)));
    s.set_layout_factory(Some(exact_core_layout::driver_all_without_inline));
    let short = generator::styled(&[(StylePropId::HEIGHT, StyleValue::Length(5 * 64))]);
    let text = s
        .turn(|t| {
            let root = t.layout_node("", None, LayoutKind::Container, SPACE, Default::default())?;
            t.layout_node("a", Some(root), LayoutKind::Text, SPACE, short)
        })
        .unwrap();
    let epoch = s.take_revision().unwrap().epoch;
    s.acknowledge(epoch).unwrap();
    let (base, mut host) = (s.scene_base(), host::read(&s));
    let held = host.nodes[&text.slot].frame.unwrap();
    assert_eq!(held.first_line, 12f32.to_bits());
    s.turn(|t| t.set_text(text, "b")).unwrap();
    assert!(s.scene_base().head > base.head);
    host.apply(&s.take_revision().unwrap().delta.encode().unwrap())
        .unwrap();
    assert_eq!(host::difference(&host, &host::read(&s)), None);
    let frame = host.nodes[&text.slot].frame.unwrap();
    assert_eq!(
        (frame.baseline, frame.first_line),
        (held.baseline, 8f32.to_bits())
    );
}

/// A scroll port that moves while its box and its children keep their frames is a change
/// a host clips by, so it advances the head and the bytes carry it (`1190/quiet-head`).
#[test]
fn a_clip_that_moves_inside_a_kept_frame_moves_the_head() {
    let mut s = laid(10);
    let px = |v: i32| StyleValue::Length(v * 64);
    let style = generator::styled(&[
        (StylePropId::WIDTH, px(100)),
        (StylePropId::HEIGHT, px(60)),
        (StylePropId::BOX_SIZING, StyleValue::Keyword(1)),
        (StylePropId::PADDING, px(4)),
    ]);
    let scroller = s
        .turn(|t| {
            let id = t.layout_node("s", None, LayoutKind::Scroll, SPACE, style)?;
            let child =
                generator::styled(&[(StylePropId::WIDTH, px(40)), (StylePropId::HEIGHT, px(20))]);
            t.layout_node("c", Some(id), LayoutKind::Container, SPACE, child)?;
            Ok(id)
        })
        .unwrap();
    let epoch = s.take_revision().unwrap().epoch;
    s.acknowledge(epoch).unwrap();
    let (base, mut host) = (s.scene_base(), host::read(&s));
    s.turn(|t| {
        t.set_style_value(
            scroller,
            StylePropId::PADDING,
            Some(StyleOperand::Value(px(2))),
        )?;
        t.set_style_value(
            scroller,
            StylePropId::BORDER,
            Some(StyleOperand::Value(px(2))),
        )
    })
    .unwrap();
    let read = host::read(&s);
    assert_eq!(
        read.nodes[&scroller.slot].frame.unwrap().rect,
        host.nodes[&scroller.slot].frame.unwrap().rect
    );
    assert_ne!(read, host, "the port moved");
    assert!(s.scene_base().head > base.head);
    host.apply(&s.take_revision().unwrap().delta.encode().unwrap())
        .unwrap();
    assert_eq!(host::difference(&host, &read), None);
}

/// Two records can present the same frame and clip: a fixed box whose overflow is hidden
/// clips where its own frame does, and a solid side in the shade an inset side paints with
/// paints as that side does where its shades agree. A turn between them may move the head
/// or keep it; either way the host equals a fresh read in every field after what a take
/// returns (`1190/quiet-head`).
#[test]
fn an_equal_presentation_through_another_record_reaches_the_host_either_way() {
    let mut s = laid(14);
    let px = |v: i32| StyleValue::Length(v * 64);
    let fixed = generator::styled(&[(StylePropId::WIDTH, px(40)), (StylePropId::HEIGHT, px(20))]);
    let clipped = node(LayoutKind::Container, None, &mut s);
    let shaded = node(LayoutKind::Container, None, &mut s);
    s.turn(|t| t.set_layout_style(clipped, fixed)).unwrap();
    let set = |s: &mut CoreSession, id, property, value| {
        let value = Some(StyleOperand::Value(value));
        s.turn(|t| t.set_style_value(id, property, value))
    };
    let shade = StyleValue::Color(generator::inset_shade());
    set(&mut s, shaded, StylePropId::COLOR, shade).unwrap();
    let solid = StyleValue::Keyword(2);
    set(&mut s, shaded, StylePropId::BORDER_STYLE_LEFT, solid).unwrap();
    let one = StyleValue::Factor(1f32.to_bits());
    set(&mut s, shaded, StylePropId::BORDER_WIDTH_LEFT, one).unwrap();
    let hidden = StyleValue::Keyword(1);
    let inset = StyleValue::Keyword(3);
    let turns: [(SlotId, StylePropId, StyleValue); 2] = [
        (clipped, StylePropId::OVERFLOW_Y, hidden),
        (shaded, StylePropId::BORDER_STYLE_LEFT, inset),
    ];
    for (id, property, value) in turns {
        while let Some(r) = s.take_revision() {
            s.acknowledge(r.epoch).unwrap();
        }
        let mut host = host::read(&s);
        set(&mut s, id, property, value).unwrap();
        let shown = |scene: &host::Scene| {
            let f = scene.nodes[&id.slot].frame.unwrap();
            (f.rect, f.paint, f.clip)
        };
        assert_eq!(shown(&host), shown(&host::read(&s)), "{property:?}");
        if let Some(r) = s.take_revision() {
            host.apply(&r.delta.encode().unwrap()).unwrap();
            s.acknowledge(r.epoch).unwrap();
        }
        assert_eq!(
            host::difference(&host, &host::read(&s)),
            None,
            "{property:?}"
        );
    }
}

/// A receipt held with a scene base across a turn that edited its collection is refused,
/// whether or not that turn moved the head: a held update that renames a row is never
/// applied over a field no host is shown that a later turn wrote (`1190/quiet-head`).
#[test]
fn a_receipt_held_across_an_edit_of_its_collection_is_refused() {
    use exact_core::{
        codec::{FieldDesc, TypeDesc, WireKind},
        keyed::{RowSchema, Scalar},
    };
    /// A key, a name the row's text shows and a field no host is shown.
    const SCHEMA: RowSchema = RowSchema {
        desc: TypeDesc {
            tag: 42,
            version: 1,
            fields: &[
                FieldDesc {
                    id: 1,
                    wire_kind: WireKind::U32,
                    offset: 0,
                    max_len: 4,
                },
                FieldDesc {
                    id: 2,
                    wire_kind: WireKind::Utf8,
                    offset: 4,
                    max_len: 64,
                },
                FieldDesc {
                    id: 3,
                    wire_kind: WireKind::U32,
                    offset: 68,
                    max_len: 4,
                },
            ],
        },
        key_field: 0,
    };
    let named = |name: &str, unbound| {
        vec![
            Scalar::U32(7),
            Scalar::Utf8(name.into()),
            Scalar::U32(unbound),
        ]
    };
    let mut s = laid(12);
    let region = node(LayoutKind::Container, None, &mut s);
    s.turn(|t| t.mount_collection(region, SCHEMA, RowBinding::text(1)))
        .unwrap();
    let insert = KeyedReceipt {
        base: s.collection(region).unwrap().base(),
        edits: vec![KeyedEdit::Insert {
            at: 0,
            fields: named("old", 0),
        }],
    };
    s.turn(|t| t.apply_keyed(insert)).unwrap();
    let row = s.collection(region).unwrap().iter().next().unwrap();
    let (scene, held) = (s.scene_base(), s.collection(region).unwrap().base());
    let update = |fields| KeyedReceipt {
        base: held,
        edits: vec![KeyedEdit::Update { id: row, fields }],
    };
    let unbound = KeyedReceipt {
        base: held,
        edits: vec![KeyedEdit::Update {
            id: row,
            fields: named("old", 1),
        }],
    };
    s.turn(|t| t.apply_keyed(unbound)).unwrap();
    let kept = s.scene_base() == scene;
    let renamed = s.turn(|t| t.apply_keyed_against(scene, update(named("new", 0))));
    assert_eq!(
        renamed,
        Err(refused(CoreFault::StaleBase)),
        "head kept: {kept}"
    );
    let fields = s
        .collection(region)
        .unwrap()
        .row(row)
        .unwrap()
        .fields()
        .to_vec();
    assert_eq!(
        fields,
        named("old", 1),
        "the unbound field is never written back"
    );
    // A cancelled insertion edits the collection too.
    let held = s.collection(region).unwrap().base();
    let scene = s.scene_base();
    s.turn(|t| {
        t.apply_keyed(KeyedReceipt {
            base: held,
            edits: vec![KeyedEdit::Insert {
                at: 0,
                fields: vec![Scalar::U32(8), Scalar::Utf8("x".into()), Scalar::U32(0)],
            }],
        })?;
        let c = t.collection(region).unwrap();
        let (base, id) = (c.base(), c.iter().next().unwrap());
        t.apply_keyed(KeyedReceipt {
            base,
            edits: vec![KeyedEdit::Delete(id)],
        })
    })
    .unwrap();
    assert_eq!(
        s.scene_base(),
        scene,
        "the cancelled insertion keeps the head"
    );
    let again = KeyedReceipt {
        base: held,
        edits: vec![KeyedEdit::Update {
            id: row,
            fields: named("new", 1),
        }],
    };
    assert_eq!(
        s.turn(|t| t.apply_keyed_against(scene, again)),
        Err(refused(CoreFault::StaleBase))
    );
}

/// A child made and removed in one turn leaves every order as it was, so a base held
/// across it stays good (`1190/quiet-head`).
#[test]
fn a_child_made_and_removed_keeps_a_held_base() {
    let (mut s, region, side) = session(laid(7));
    let epoch = s.take_revision().unwrap().epoch;
    s.acknowledge(epoch).unwrap();
    let base = s.scene_base();
    s.turn(|t| {
        let child = t.layout_node("c", Some(side), LayoutKind::Text, SPACE, Default::default())?;
        t.remove(child)
    })
    .unwrap();
    assert_eq!((s.scene_base(), s.has_revision()), (base, false));
    let edit = KeyedReceipt {
        base: s.collection(region).unwrap().base(),
        edits: vec![KeyedEdit::Insert {
            at: 0,
            fields: row(1),
        }],
    };
    assert_eq!(s.turn(|t| t.apply_keyed_against(base, edit)), Ok(()));
}

/// A binding whose node's removal the turn has staged takes no holder, and the turn is
/// refused whatever follows (`1190/binding-lifetime`).
#[test]
fn a_binding_takes_no_holder_once_its_removal_is_staged() {
    let mut s = CoreSession::new(8);
    let x = s.source(Int(1)).unwrap();
    let text = s.turn(|t| t.create_text("1")).unwrap();
    let binding = s.text_binding(x, text).unwrap();
    s.turn(|t| t.retain(binding, MountedBinding)).unwrap();
    let got = s.turn(|t| {
        t.remove(text)?;
        t.retain(binding, MountedBinding)?;
        t.release(binding, MountedBinding)
    });
    assert_eq!(got, Err(refused(CoreFault::StaleSlot)));
    assert_eq!(s.root_count(binding, MountedBinding), 1);
    assert!(s.reader().get(text).is_some());
}

/// The index of bindings holds live nodes only: repeated create, bind and remove leaves it
/// empty, and a refused removal restores the entry it took (`1190/binding-lifetime`).
#[test]
fn the_index_of_bindings_holds_live_nodes_only() {
    let mut s = CoreSession::new(9);
    let x = s.source(Int(1)).unwrap();
    for _ in 0..8 {
        let text = s.turn(|t| t.create_text("1")).unwrap();
        let binding = s.text_binding(x, text).unwrap();
        s.turn(|t| t.retain(binding, MountedBinding)).unwrap();
        let refused_turn = s.turn(|t| {
            t.remove(text)?;
            Err::<(), _>(CoreFault::DivByZero)
        });
        assert_eq!(refused_turn, Err(refused(CoreFault::DivByZero)));
        assert_eq!(s.text_binding_nodes(), 1);
        s.turn(|t| t.remove(text)).unwrap();
        assert_eq!(s.text_binding_nodes(), 0);
        assert_eq!(s.text_binding(x, text), Err(CoreFault::StaleSlot));
    }
}

fn env(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

/// Generated core turns from each seed keep every turn law, and together draw every
/// family of turn the laws name.
fn generated(seeds: impl Iterator<Item = u64>, steps: usize) {
    let mut met = vec![];
    for seed in seeds {
        match generator::run(
            seed,
            steps,
            &|s| s.set_layout_factory(Some(exact_core_layout::driver_all_without_inline)),
            None,
        ) {
            Ok(stats) => met.push(stats),
            Err(f) => panic!("seed {seed} step {} {}: {}", f.step, f.law, f.detail),
        }
    }
    println!("LAWS {met:?}");
    let sum = |f: fn(&generator::Stats) -> usize| met.iter().map(f).sum::<usize>();
    let families: [(&str, fn(&generator::Stats) -> usize); 22] = [
        ("quiet", |s| s.quiet),
        ("held", |s| s.held),
        ("bound_removed", |s| s.bound_removed),
        ("mounts_refused", |s| s.mounts_refused),
        ("refused", |s| s.refused),
        ("paint_only", |s| s.paint_only),
        ("cancels", |s| s.cancels),
        ("restored", |s| s.restored),
        ("released", |s| s.released),
        ("shared", |s| s.shared),
        ("staged_retains", |s| s.staged_retains),
        ("bound_rows", |s| s.bound_rows),
        ("bound_descendants", |s| s.bound_descendants),
        ("refused_definitions", |s| s.refused_definitions),
        ("reinserted", |s| s.reinserted),
        ("clip_only", |s| s.clip_only),
        ("same_paint", |s| s.same_paint),
        ("held_across", |s| s.held_across),
        ("second_bindings", |s| s.second_bindings),
        ("idle_takes", |s| s.idle_takes),
        ("taken", |s| s.taken),
        ("labelled", |s| s.labelled),
    ];
    for (family, count) in families {
        assert!(sum(count) > 0, "the run draws no {family}");
    }
}

/// A seeded sample: two sequences of 80 steps that together draw every family. The wide
/// run is [`generated_core_turns_keep_the_turn_laws_wide`].
#[test]
fn generated_core_turns_keep_the_turn_laws() {
    generated([1, 3].into_iter(), 80);
    // Two turns that each move the head and together cancel leave the host as a fresh read
    // shows it, so a take may return nothing.
    use generator::Step::{Delete, Insert, Take};
    let prepare = |s: &mut CoreSession| {
        s.set_layout_factory(Some(exact_core_layout::driver_all_without_inline))
    };
    let cancelled = generator::script(&[Insert(0), Delete(0), Take], &prepare);
    assert!(cancelled.is_ok(), "{:?}", cancelled.err());
    // A side whose colour is unwritten is refused with its revision; the host is given the
    // next read publication accepts whole, and applies the revisions after it.
    use generator::Step::{Ack, Style, Text};
    let steps = [
        Style(9),
        Take,
        Ack,
        Style(8),
        Take,
        Ack,
        Text(None, 0),
        Take,
        Ack,
    ];
    let refused = generator::script(&steps, &prepare).map(|s| (s.refused_revisions, s.taken));
    assert_eq!(refused.map_err(|f| f.detail), Ok((1, 3)));
}

/// The wide run: 64 sequences of 400 steps. `EXACT_LAW_SEQUENCES` and `EXACT_LAW_STEPS`
/// widen it.
#[test]
fn generated_core_turns_keep_the_turn_laws_wide() {
    let (sequences, steps) = (env("EXACT_LAW_SEQUENCES", 64), env("EXACT_LAW_STEPS", 400));
    generated(0..sequences, steps as usize);
}

/// Generated splice lists keep `1190/splice-replay` and leave the order a plain list does.
#[test]
fn generated_splice_lists_never_replay() {
    let mut accepted = 0;
    for seed in 0..256 {
        match generator::splices(seed, 24, &|_| {}) {
            Ok(n) => accepted += n,
            Err(f) => panic!("seed {seed} step {} {}: {}", f.step, f.law, f.detail),
        }
    }
    assert!(accepted > 100, "{accepted} lists accepted");
}

#[test]
fn scrollbar_width_survives_an_unchanged_frame_on_the_wire() {
    let mut s = laid(81);
    let id = node(LayoutKind::Scroll, None, &mut s);
    let mut held = host::Scene::default();
    let first = s.take_revision().unwrap();
    held.apply(&first.delta.encode().unwrap()).unwrap();
    s.acknowledge(first.epoch).unwrap();
    let rect = held.nodes[&id.slot].frame.unwrap().rect;
    for width in [1, 2, 0] {
        s.turn(|turn| {
            turn.set_style_value(
                id,
                StylePropId::SCROLLBAR_WIDTH,
                Some(StyleOperand::Value(StyleValue::Keyword(width))),
            )
        })
        .unwrap();
        let revision = s.take_revision().unwrap();
        let mut bytes = revision.delta.encode().unwrap();
        let mut original = held.clone();
        let spans = held.apply(&bytes).unwrap();
        let frame = held.nodes[&id.slot].frame.unwrap();
        assert_eq!(frame.rect, rect);
        assert_eq!(frame.scrollbar_width, width as u8);
        let fresh = host::read(&s);
        assert_eq!(host::difference(&held, &fresh), None);
        if width != 0 {
            let at = spans
                .iter()
                .find(|span| span.field == "extended")
                .unwrap()
                .at;
            let extension = bytes[at];
            for invalid in [0x30, 0x40, 0x80] {
                bytes[at] = extension | invalid;
                assert!(original.clone().apply(&bytes).is_err());
            }
            bytes[at] = extension ^ 0x30;
            original.apply(&bytes).unwrap();
            assert!(host::difference(&original, &fresh).is_some());
        }
        s.acknowledge(revision.epoch).unwrap();
    }
}

#[test]
fn the_host_detects_changed_typography_and_pointer_event_bytes() {
    let mut session = laid(7);
    let text = node(LayoutKind::Text, None, &mut session);
    let first = session.take_revision().unwrap();
    let mut held = host::Scene::default();
    held.apply(&first.delta.encode().unwrap()).unwrap();
    session.acknowledge(first.epoch).unwrap();
    session
        .turn(|turn| {
            for (property, value) in [
                (
                    StylePropId::LETTER_SPACING,
                    StyleValue::Points(1.25f32.to_bits()),
                ),
                (StylePropId::LINE_CLAMP, StyleValue::Integer(3)),
                (StylePropId::POINTER_EVENTS, StyleValue::Keyword(0)),
            ] {
                turn.set_style_value(text, property, Some(StyleOperand::Value(value)))?;
            }
            Ok(())
        })
        .unwrap();
    let bytes = session.take_revision().unwrap().delta.encode().unwrap();
    let fresh = host::read(&session);
    let mut applied = held.clone();
    let spans = applied.apply(&bytes).unwrap();
    assert_eq!(host::difference(&applied, &fresh), None);
    let frame = applied.nodes[&text.slot].frame.unwrap();
    assert_eq!(
        (
            frame.typography.spacing,
            frame.typography.clamp,
            frame.interactive
        ),
        (1.25f32.to_bits(), 3, Some(false))
    );
    let field = |name| {
        let spans: Vec<_> = spans.iter().filter(|span| span.field == name).collect();
        assert_eq!(spans.len(), 1, "{name}");
        spans[0].at
    };
    let typography = field("spacing and clamp");
    let pointer = field("pointer events");
    let mut swapped = bytes.clone();
    for offset in 0..4 {
        swapped.swap(typography + offset, typography + 4 + offset);
    }
    let mut inverted = bytes;
    inverted[pointer] ^= 1;
    for (name, seed) in [("typography", swapped), ("pointer events", inverted)] {
        let mut next = held.clone();
        next.apply(&seed).unwrap();
        let difference = host::difference(&next, &fresh).expect(name);
        assert!(difference.starts_with(&format!("node {}:", text.slot)));
        eprintln!("{name} seed changed node {}", text.slot);
    }
}

#[cfg(exact_typography)]
#[test]
fn the_wire_keeps_authored_decoration_when_the_native_row_inherits() {
    let mut session = laid(8);
    let root = node(LayoutKind::Container, None, &mut session);
    let text = node(LayoutKind::Text, Some(root), &mut session);
    let lines = |lines| Some(StyleOperand::Value(StyleValue::Keyword(lines)));
    session
        .turn(|turn| {
            turn.set_style_value(root, StylePropId::TEXT_DECORATION, lines(1))?;
            turn.set_style_value(text, StylePropId::TEXT_DECORATION, lines(2))
        })
        .unwrap();
    let first = session.take_revision().unwrap();
    let mut held = host::Scene::default();
    held.apply(&first.delta.encode().unwrap()).unwrap();
    session.acknowledge(first.epoch).unwrap();
    assert_eq!(
        held.nodes[&text.slot].frame.unwrap().typography.decoration,
        2
    );
    assert_eq!(session.reader_extended(text).unwrap().decoration, 3);

    let result = session.turn(|turn| {
        turn.set_style_value(root, StylePropId::TEXT_DECORATION, lines(0))?;
        Err::<(), _>(CoreFault::DivByZero)
    });
    assert_eq!(result, Err(refused(CoreFault::DivByZero)));
    assert_eq!(session.reader_extended(text).unwrap().decoration, 3);
    assert_eq!(host::read(&session), held);
    assert!(session.take_revision().is_none());

    session
        .turn(|turn| turn.set_style_value(root, StylePropId::TEXT_DECORATION, lines(0)))
        .unwrap();
    let delta = session.take_revision().unwrap().delta.encode().unwrap();
    held.apply(&delta).unwrap();
    assert_eq!(host::read(&session), held);
    assert_eq!(
        held.nodes[&text.slot].frame.unwrap().typography.decoration,
        2
    );
    assert_eq!(session.reader_extended(text).unwrap().decoration, 2);
}
