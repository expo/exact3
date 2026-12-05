//! Count a single edit of a mounted column. Each case starts with the original
//! order, sizes and texts, after the previous revision has been acknowledged.
#![cfg(debug_assertions)]
use exact_core::{
    codec::{FieldDesc, TypeDesc, WireKind},
    keyed::{KeyedEdit, KeyedReceipt, RowBinding, RowSchema, Scalar},
    layout_seam::{Constraints, LayoutKind, Rect},
    style_ir::*,
    CoreSession, SlotId,
};
use exact_core_cost::drive::phase;
use exact_core_cost::harness::Sample;

const ROW: TypeDesc = TypeDesc {
    tag: 31,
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
            max_len: 2048,
        },
    ],
};

fn style(rules: &[(StylePropId, StyleValue)]) -> StyleSite {
    let rules: Vec<_> = rules
        .iter()
        .map(|&(property, value)| StyleRule {
            selector: Selector::default(),
            specificity: 1,
            order: 0,
            property,
            operand: StyleOperand::Value(value),
        })
        .collect();
    StyleSite::new(StyleIr::compile(&rules).unwrap())
}
fn fields(key: usize, text: &str) -> Vec<Scalar> {
    vec![Scalar::U32(key as u32), Scalar::Utf8(text.into())]
}
fn insert(at: usize, key: usize, text: &str) -> KeyedEdit {
    KeyedEdit::Insert {
        at: at as u32,
        fields: fields(key, text),
    }
}
fn text(at: usize, unequal: bool) -> &'static str {
    if unequal && at % 2 == 1 {
        "a row whose title wraps across lines"
    } else {
        "row"
    }
}
struct Column {
    session: CoreSession,
    column: SlotId,
}
impl Column {
    fn new(n: usize, unequal: bool, gap: bool, scroll: bool) -> Self {
        let mut s = CoreSession::new(1);
        s.set_layout_driver(Some(exact_core_layout::driver_flex_without_inline()));
        let (column, root) = s
            .turn(|t| {
                let root = t.layout_node(
                    "",
                    None,
                    if scroll {
                        LayoutKind::Scroll
                    } else {
                        LayoutKind::Container
                    },
                    Constraints::new(96 * 64, 128 * 64),
                    if scroll {
                        style(&[(StylePropId::HEIGHT, StyleValue::Length(128 * 64))])
                    } else {
                        StyleSite::default()
                    },
                )?;
                let column = t.layout_node(
                    "",
                    Some(root),
                    LayoutKind::Container,
                    Constraints::default(),
                    style(&[
                        (StylePropId::DISPLAY, StyleValue::Display(Display::Flex)),
                        (
                            StylePropId::FLEX_DIRECTION,
                            StyleValue::FlexDirection(FlexDirection::Column),
                        ),
                        (
                            StylePropId::ROW_GAP,
                            StyleValue::Length(if gap { 3 * 64 } else { 0 }),
                        ),
                    ]),
                )?;
                t.mount_collection(
                    column,
                    RowSchema {
                        desc: ROW,
                        key_field: 0,
                    },
                    RowBinding::text(1),
                )?;
                Ok((column, root))
            })
            .unwrap();
        let mut c = Self { session: s, column };
        c.apply((0..n).map(|i| insert(i, i, text(i, unequal))).collect());
        if scroll {
            let port = c
                .session
                .layout_output(root)
                .unwrap()
                .scroll_port(c.session.layout_extended(root));
            assert!(
                port.maximum > 0.,
                "expected a scrollable column at {n} rows: {}",
                port.maximum
            );
        }
        c
    }
    fn id(&self, at: usize) -> SlotId {
        self.session
            .collection(self.column)
            .unwrap()
            .order()
            .select_logical(at as u32)
            .unwrap()
    }
    fn apply(&mut self, edits: Vec<KeyedEdit>) {
        let base = self.session.collection(self.column).unwrap().base();
        self.session
            .turn(|t| t.apply_keyed(KeyedReceipt { base, edits }))
            .unwrap();
        if let Some(r) = self.session.take_revision() {
            self.session.acknowledge(r.epoch).unwrap();
        }
    }
    fn rect(&self, id: SlotId) -> Option<Rect> {
        self.session.layout_output(id).map(|o| o.rect)
    }
}

#[test]
fn counted_column_edits() {
    println!("n unequal gap scroll edit place questions work moved pages instructions");
    for n in [10, 100, 1_000, 10_000] {
        for unequal in [false, true] {
            for gap in [false, true] {
                for scroll in [false, true] {
                    let mut c = Column::new(n, unequal, gap, scroll);
                    assert_eq!(
                        c.rect(c.id(0)).unwrap().height != c.rect(c.id(1)).unwrap().height,
                        unequal
                    );
                    for (place, index) in [("head", 0), ("middle", n / 2), ("tail", n - 1)] {
                        for edit in ["insert", "remove", "move", "height", "text"] {
                            let at = if edit == "insert" && place == "tail" {
                                n
                            } else {
                                index
                            };
                            let to = if at == n - 1 { at - 1 } else { at + 1 };
                            let id = c.id(index);
                            let old = text(index, unequal);
                            let change = match edit {
                                "insert" => insert(at, n, "new"),
                                "remove" => KeyedEdit::Delete(id),
                                "move" => KeyedEdit::Move {
                                    id,
                                    dest_after_removal: to as u32,
                                },
                                "height" => KeyedEdit::Update {
                                    id,
                                    fields: fields(at, &old.repeat(6)),
                                },
                                "text" => KeyedEdit::Update {
                                    id,
                                    fields: fields(at, &old.to_uppercase()),
                                },
                                _ => unreachable!(),
                            };
                            let before: Vec<_> = (0..n)
                                .map(|i| {
                                    let id = c.id(i);
                                    (id, c.rect(id).unwrap())
                                })
                                .collect();
                            let pages = c.session.counters().pages_prepared;
                            let mut sample = Sample::default();
                            phase(&mut sample, "edit", || c.apply(vec![change]));
                            let pages = c.session.counters().pages_prepared - pages;
                            let counts = c.session.layout_counters();
                            let moved = before
                                .iter()
                                .filter(|(id, r)| c.rect(*id).is_some_and(|new| new != *r))
                                .count();
                            assert_eq!(
                                moved == 0,
                                matches!(edit, "text")
                                    || (matches!(edit, "insert" | "remove") && place == "tail")
                            );
                            println!(
                                "{n} {} {} {} {edit} {place} {} {} {moved} {pages} {}",
                                unequal as u8,
                                gap as u8,
                                scroll as u8,
                                counts.solver_questions,
                                counts.solver_work,
                                sample.phases[0].1.instructions
                            );
                            assert!(
                                bounded(counts.solver_questions, counts.solver_work, moved),
                                "{edit} {place} of {n}: {} questions, {} work for {moved} changed rectangles",
                                counts.solver_questions, counts.solver_work
                            );
                            if matches!(edit, "text" | "remove" | "move") {
                                assert_eq!(counts.measured_leaf_questions, 0);
                            }
                            if edit == "insert" {
                                assert_eq!(counts.measured_leaf_questions, 1);
                            }
                            if edit == "text" {
                                assert_eq!(counts.solver_questions, 0);
                            }
                            let undo = match edit {
                                "insert" => KeyedEdit::Delete(c.id(at)),
                                "remove" => insert(at, at, old),
                                "move" => KeyedEdit::Move {
                                    id,
                                    dest_after_removal: at as u32,
                                },
                                _ => KeyedEdit::Update {
                                    id,
                                    fields: fields(at, old),
                                },
                            };
                            c.apply(vec![undo]);
                        }
                    }
                }
            }
        }
    }
}

fn bounded(questions: u64, work: u64, changed: usize) -> bool {
    questions <= 6 + 2 * changed as u64 && work <= 64 + 2 * changed as u64
}

#[test]
fn resuming_a_column_one_list_length_early_is_refused() {
    let n = 100;
    let mut c = Column::new(n, false, false, false);
    c.apply(vec![insert(n, n, "new")]);
    let counts = c.session.layout_counters();
    assert!(
        bounded(counts.solver_questions, counts.solver_work, 0),
        "tail insert {counts:?}"
    );
    assert!(!bounded(
        counts.solver_questions,
        counts.solver_work + n as u64,
        0
    ));
}

#[test]
fn a_column_asks_each_natural_leaf_once_on_mount() {
    let c = Column::new(100, true, true, true);
    let counts = c.session.layout_counters();
    assert!(counts.solver_questions <= 106, "{counts:?}");
}

/// A leaf with identical published geometry leaves the same receipt work for
/// a subsequent append as an untouched leaf. Compare warmed, reused slots.
#[cfg(target_os = "macos")]
#[test]
fn an_equal_leaf_receipt_keeps_the_next_tail_edit_local() {
    let n = 1_000;
    let mut c = Column::new(n, false, false, false);
    let append = |c: &mut Column| {
        let mut sample = Sample::default();
        phase(&mut sample, "append", || c.apply(vec![insert(n, n, "new")]));
        let id = c.id(n);
        c.apply(vec![KeyedEdit::Delete(id)]);
        sample.phases[0].1.instructions
    };
    append(&mut c);
    let untouched = append(&mut c);
    let id = c.id(n / 2);
    c.apply(vec![KeyedEdit::Update {
        id,
        fields: fields(n / 2, "ROW"),
    }]);
    let after = append(&mut c);
    assert!(after <= 2 * untouched, "tail receipt after a size-preserving text edit: {after} instructions, untouched {untouched}");
}
