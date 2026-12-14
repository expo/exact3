//! The laws of the delegated seam (LLP 1190 C4), each counted or compared and each
//! refusing a driver seeded to break it:
//!
//! - a flat turn costs the same solver steps, boxes and host questions at 10 and at
//!   10,000 rows, and after any number of earlier turns;
//! - a structural turn asks each row it moves two questions, settled by the row's own
//!   cached answers without entering it: an insertion at the head asks the host about
//!   the inserted row alone and a removal asks it nothing, at 10 rows as at 10,000;
//! - a refused turn rolls the driver back by replaying records in proportion to what
//!   the turn touched;
//! - after every turn of a generated sequence of keyed rows, inserted, moved, retexted
//!   and deleted at any place, layout through the seam is the layout of a fresh session
//!   built in the final state, bit for bit. The same law over a forest of every box the
//!   driver admits, with refused turns, is `tests/fresh.rs`; the kept job's own
//!   rollback law is `tests/rollback.rs`.
//!
//! The seeds are driver doubles: one that lays the whole job out again on every flush,
//! one whose rollback restores a snapshot, and one that withholds a frame.
#![forbid(unsafe_code)]
use exact_core::{
    codec::{FieldDesc, TypeDesc, WireKind},
    keyed::{KeyedEdit, KeyedReceipt, RowBinding, RowSchema, Scalar},
    layout_seam::{Constraints, LayoutDelta, LayoutDriver, LayoutFlush, LayoutKind, TextSource},
    style_ir::*,
    CoreFault, CoreSession, SlotId,
};
use exact_core_layout::driver_flex_without_inline;

#[derive(Clone, Copy, PartialEq)]
enum Seed {
    None,
    /// Every box is laid out again on every flush: the whole-job path.
    WholeJob,
    /// A rollback replays a record for every box the driver holds.
    Snapshot,
    /// The second frame of each later flush is withheld.
    StaleFrame,
}

struct Seeded {
    inner: Box<dyn LayoutDriver>,
    seed: Seed,
    held: Vec<(SlotId, ComputedStyle)>,
    flushes: u32,
}

impl LayoutDriver for Seeded {
    fn set_root_font(
        &mut self,
        body: exact_core::style_ir::BodyFont,
    ) -> Result<bool, exact_core::CoreFault> {
        self.inner.set_root_font(body)
    }
    fn set_text_source(&mut self, source: &TextSource) {
        self.inner.set_text_source(source);
    }

    fn retire(self: Box<Self>) -> exact_core::layout_seam::LayoutRetirement {
        self.inner.retire()
    }

    fn begin(&mut self) {
        self.inner.begin()
    }
    fn commit(&mut self) -> bool {
        self.inner.commit()
    }
    fn rollback(&mut self) -> Option<u64> {
        let snapshot = if self.seed == Seed::Snapshot {
            self.held.len() as u64
        } else {
            0
        };
        self.inner.rollback().map(|n| n + snapshot)
    }
    fn mount(
        &mut self,
        id: SlotId,
        parent: Option<SlotId>,
        kind: LayoutKind,
        style: &ComputedStyle,
        text: &str,
        root_space: Option<Constraints>,
    ) -> Result<bool, CoreFault> {
        self.held.push((id, style.clone()));
        self.inner.mount(id, parent, kind, style, text, root_space)
    }
    fn unmount(&mut self, id: SlotId) -> Result<bool, CoreFault> {
        self.held.retain(|(held, _)| *held != id);
        self.inner.unmount(id)
    }
    fn place_before(
        &mut self,
        id: SlotId,
        parent: SlotId,
        before: Option<SlotId>,
    ) -> Result<(), CoreFault> {
        self.inner.place_before(id, parent, before)
    }
    fn set_style(&mut self, id: SlotId, style: &ComputedStyle) -> Result<(), CoreFault> {
        if let Some(held) = self.held.iter_mut().find(|(held, _)| *held == id) {
            held.1 = style.clone();
        }
        self.inner.set_style(id, style)
    }
    fn set_text(&mut self, id: SlotId, text: &str) -> Result<bool, CoreFault> {
        self.inner.set_text(id, text)
    }
    fn set_kind(&mut self, id: SlotId, kind: LayoutKind) -> Result<(), CoreFault> {
        self.inner.set_kind(id, kind)
    }
    fn constrain_root(&mut self, id: SlotId, space: Constraints) -> Result<(), CoreFault> {
        self.inner.constrain_root(id, space)
    }
    fn flush<'a>(
        &'a mut self,
        text: &'a TextSource,
        emit: &'a mut dyn FnMut(LayoutDelta) -> Result<(), CoreFault>,
    ) -> LayoutFlush<'a> {
        Box::pin(async move {
            self.flushes += 1;
            if self.seed == Seed::WholeJob {
                // A declaration that moves nothing here, changed on every box: a flex
                // basis no item of these block rows reads.
                let basis = StyleValue::Length(64 * (1 + (self.flushes % 2) as i32));
                for (id, style) in &mut self.held {
                    style.flex_basis = basis;
                    self.inner.set_style(*id, style)?;
                }
            }
            let withhold = self.seed == Seed::StaleFrame && self.flushes > 1;
            let mut emitted = 0;
            self.inner
                .flush(text, &mut |delta| {
                    emitted += 1;
                    if withhold && emitted == 2 {
                        return Ok(());
                    }
                    emit(delta)
                })
                .await
        })
    }
}

fn session(seed: Seed) -> CoreSession {
    let mut s = CoreSession::new(1);
    s.set_layout_driver(Some(Box::new(Seeded {
        inner: driver_flex_without_inline(),
        seed,
        held: Vec::new(),
        flushes: 0,
    })));
    s
}

fn site(rules: &[(StylePropId, StyleValue)]) -> StyleSite {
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

fn column() -> StyleSite {
    site(&[
        (StylePropId::DISPLAY, StyleValue::Display(Display::Flex)),
        (
            StylePropId::FLEX_DIRECTION,
            StyleValue::FlexDirection(FlexDirection::Column),
        ),
    ])
}

/// A column of `n` rows, each a box holding one text, published and acknowledged.
#[cfg(debug_assertions)]
fn rows(n: usize, seed: Seed) -> (CoreSession, SlotId, Vec<(SlotId, SlotId)>) {
    let mut s = session(seed);
    let (root, rows) = s
        .turn(|t| {
            let space = Constraints::new(320 * 64, 640 * 64);
            let root = t.layout_node("", None, LayoutKind::Container, space, column())?;
            let mut rows = Vec::with_capacity(n);
            for i in 0..n {
                let none = Constraints::default();
                let row = t.layout_node(
                    "",
                    Some(root),
                    LayoutKind::Container,
                    none,
                    StyleSite::default(),
                )?;
                let text = t.layout_node(
                    &format!("Row {i}"),
                    Some(row),
                    LayoutKind::Text,
                    none,
                    StyleSite::default(),
                )?;
                rows.push((row, text));
            }
            Ok((root, rows))
        })
        .unwrap();
    let revision = s.take_revision().unwrap();
    s.acknowledge(revision.epoch).unwrap();
    (s, root, rows)
}

/// The counted layout work of one text edit that keeps its row's height: solver steps,
/// boxes revalidated, roots laid out whole, boundaries held, questions asked of
/// children, and host questions. Read for the first edit and for one after 64 others.
#[cfg(debug_assertions)]
fn flat(n: usize, seed: Seed) -> [[u64; 6]; 2] {
    let (mut s, _, rows) = rows(n, seed);
    let edit = |s: &mut CoreSession, i: usize, text: &str| {
        s.turn(|t| t.set_text(rows[i % n].1, text)).unwrap();
        let c = s.layout_counters();
        let revision = s.take_revision().unwrap();
        s.acknowledge(revision.epoch).unwrap();
        [
            c.solver_work,
            c.nodes_measured,
            c.containers_laid_out,
            c.boundary_short_circuits,
            c.solver_questions,
            c.host_measurements,
        ]
    };
    let first = edit(&mut s, n / 2, "Edited");
    for i in 0..64 {
        edit(&mut s, i * 7, &format!("Edit{i:02}"));
    }
    [first, edit(&mut s, n / 2 + 1, "Edited")]
}

/// The flat law: what one edit costs at 10 rows it costs at 10,000, first and later.
#[cfg(debug_assertions)]
fn flat_law(seed: Seed) -> Result<[u64; 6], String> {
    let (small, large) = (flat(10, seed), flat(10_000, seed));
    if small != large || small[0] != small[1] {
        return Err(format!("10 rows {small:?}, 10,000 rows {large:?}"));
    }
    Ok(small[0])
}

#[cfg(debug_assertions)]
#[test]
fn a_flat_turn_costs_the_same_at_ten_and_ten_thousand_rows() {
    let work = flat_law(Seed::None).unwrap();
    println!("LAW flat [steps, boxes, whole roots, boundaries held, child questions, host questions] {work:?}");
    // One box is laid out again and its boundary holds: no root is laid out whole.
    assert_eq!((work[1], work[2], work[3], work[5]), (1, 0, 1, 1));
    let whole = flat_law(Seed::WholeJob).unwrap_err();
    println!("SEED whole job: {whole}");
}

/// A keyed row: its key and its text.
const KEYED: TypeDesc = TypeDesc {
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

/// The counted layout work of one row inserted at the head of a column of `n` keyed
/// texts, every one of which it moves: solver steps, boxes revalidated, roots laid out
/// whole, boundaries held, questions asked of children, and host questions.
#[cfg(debug_assertions)]
fn inserted(n: usize, seed: Seed) -> [u64; 6] {
    let mut s = session(seed);
    let insert = |at: u32, key: u32| KeyedEdit::Insert {
        at,
        fields: vec![Scalar::U32(key), Scalar::Utf8(format!("Row {key}"))],
    };
    let root = s
        .turn(|t| {
            let space = Constraints::new(320 * 64, 640 * 64);
            let root = t.layout_node("", None, LayoutKind::Container, space, column())?;
            let schema = RowSchema {
                desc: KEYED,
                key_field: 0,
            };
            t.mount_collection(root, schema, RowBinding::text(1))?;
            Ok(root)
        })
        .unwrap();
    let apply = |s: &mut CoreSession, edits: Vec<KeyedEdit>| {
        let base = s.collection(root).unwrap().base();
        s.turn(|t| t.apply_keyed(KeyedReceipt { base, edits }))
            .unwrap();
        let c = s.layout_counters();
        let revision = s.take_revision().unwrap();
        s.acknowledge(revision.epoch).unwrap();
        [
            c.solver_work,
            c.nodes_measured,
            c.containers_laid_out,
            c.boundary_short_circuits,
            c.solver_questions,
            c.host_measurements,
        ]
    };
    apply(&mut s, (0..n as u32).map(|i| insert(i, i + 1)).collect());
    apply(&mut s, vec![insert(0, n as u32 + 1)])
}

/// The counted layout work of removing the head row of `n`, each a box holding one text:
/// the same six counts. Every remaining row moves and none changes.
#[cfg(debug_assertions)]
fn removed(n: usize, seed: Seed) -> [u64; 6] {
    let (mut s, _, rows) = rows(n, seed);
    let (row, text) = rows[0];
    s.turn(|t| {
        t.remove(text)?;
        t.remove(row)
    })
    .unwrap();
    let c = s.layout_counters();
    [
        c.solver_work,
        c.nodes_measured,
        c.containers_laid_out,
        c.boundary_short_circuits,
        c.solver_questions,
        c.host_measurements,
    ]
}

/// The structural law: a row a structural turn moves is asked two questions, which its
/// own cached answers settle in at most ten steps, and nothing inside it is asked or
/// measured. An insertion asks the host about the inserted row alone and a removal
/// asks it nothing, at 10 rows as at 10,000.
#[cfg(debug_assertions)]
fn structural_law(seed: Seed) -> Result<[[[u64; 6]; 2]; 2], String> {
    let inserted = [inserted(10, seed), inserted(10_000, seed)];
    let removed = [removed(10, seed), removed(10_000, seed)];
    let bounded = |moved: u64, work: [u64; 6]| {
        work[4] <= 2 * (moved + 1) + 2 && work[0] <= 10 * (moved + 1) + 64
    };
    let lawful = inserted[0][5] == 1
        && inserted[1][5] == 1
        && removed[0][5] + removed[1][5] == 0
        && bounded(10, inserted[0])
        && bounded(10_000, inserted[1])
        && bounded(9, removed[0])
        && bounded(9_999, removed[1]);
    if !lawful {
        return Err(format!("inserted {inserted:?}, removed {removed:?}"));
    }
    Ok([inserted, removed])
}

#[cfg(debug_assertions)]
#[test]
fn a_structural_turn_asks_each_row_it_moves_and_nothing_inside_it() {
    let [inserted, removed] = structural_law(Seed::None).unwrap();
    println!("LAW structural [steps, boxes, whole roots, boundaries held, child questions, host questions] at 10 and 10,000 rows: insert at head {inserted:?}, remove at head {removed:?}");
    let whole = structural_law(Seed::WholeJob).unwrap_err();
    println!("SEED whole job: {whole}");
}

/// A refused turn's replayed records: one that edits a text in place, and one that
/// grows a row so the rows after it move. The published layout is as it was.
#[cfg(debug_assertions)]
fn refused(n: usize, seed: Seed) -> [u64; 2] {
    let (mut s, root, rows) = rows(n, seed);
    let (row, text) = rows[n / 2];
    let read = |s: &CoreSession| {
        [root, row, text, rows[n - 1].0].map(|id| s.reader().get(id).unwrap().layout.unwrap())
    };
    let before = read(&s);
    let allowed = s.limits().committed_effects;
    s.limits().committed_effects = 0;
    let mut replayed = [0; 2];
    for (i, grow) in [false, true].into_iter().enumerate() {
        let verdict = s.turn(|t| {
            t.propose_effect(1)?;
            t.set_text(text, "Edited")?;
            if grow {
                let tall = site(&[(StylePropId::HEIGHT, StyleValue::Length(4096))]);
                t.set_layout_style(row, tall)?;
            }
            t.into_view(|q| q.layout(row).map(|_| ()))
        });
        assert!(
            verdict.is_err(),
            "the turn commits an effect over its limit"
        );
        replayed[i] = s.layout_counters().rollback_records_replayed;
        assert_eq!(
            read(&s),
            before,
            "a refused turn changes no published frame"
        );
    }
    s.limits().committed_effects = allowed;
    // The session lays out as before: the same edit, accepted, moves what it moved.
    s.turn(|t| t.set_text(text, "Edited")).unwrap();
    replayed
}

/// The rollback law: an in-place edit replays the same records at 10 and 10,000 rows,
/// and a growing row at most a fixed number for each row it moved.
#[cfg(debug_assertions)]
fn rollback_law(seed: Seed) -> Result<[[u64; 2]; 2], String> {
    let (small, large) = (refused(10, seed), refused(10_000, seed));
    let moved = |n: u64| n / 2;
    let bounded = |n: u64, records: u64| records <= 8 * moved(n) + 64;
    if small[0] != large[0] || !bounded(10, small[1]) || !bounded(10_000, large[1]) {
        return Err(format!("10 rows {small:?}, 10,000 rows {large:?}"));
    }
    Ok([small, large])
}

#[cfg(debug_assertions)]
#[test]
fn a_refused_turn_replays_records_in_proportion_to_what_it_touched() {
    let records = rollback_law(Seed::None).unwrap();
    println!("LAW rollback [in place, growing] at 10 and 10,000 rows {records:?}");
    assert!(records[0][0] > 0, "the driver replays what the turn wrote");
    let snapshot = rollback_law(Seed::Snapshot).unwrap_err();
    println!("SEED snapshot rollback: {snapshot}");
}

const TEXTS: [&str; 5] = [
    "a",
    "Row",
    "A longer title that wraps",
    "A title long enough to wrap over three lines of a narrow column",
    "",
];

/// One generated sequence of keyed turns from `seed_bits`: rows inserted, deleted, moved
/// and retexted at any place, and a resized root. After each turn the session's
/// published layout is compared with a fresh session's whose rows were inserted in the
/// final order.
fn keyed(seed_bits: u64, seed: Seed) -> Result<usize, String> {
    let mut bits = seed_bits | 1;
    let mut next = |bound: usize| {
        bits ^= bits << 13;
        bits ^= bits >> 7;
        bits ^= bits << 17;
        (bits % bound as u64) as usize
    };
    let root_space = |width: i32| Constraints::new(width * 64, 640 * 64);
    let open = |s: &mut CoreSession, width: i32| {
        s.turn(|t| {
            let root =
                t.layout_node("", None, LayoutKind::Container, root_space(width), column())?;
            let schema = RowSchema {
                desc: KEYED,
                key_field: 0,
            };
            t.mount_collection(root, schema, RowBinding::text(1))?;
            Ok(root)
        })
        .unwrap()
    };
    let fields = |key: u32, text: &str| vec![Scalar::U32(key), Scalar::Utf8(text.into())];
    let apply = |s: &mut CoreSession, root: SlotId, edits: Vec<KeyedEdit>| {
        let base = s.collection(root).unwrap().base();
        s.turn(|t| t.apply_keyed(KeyedReceipt { base, edits }))
            .unwrap();
    };
    let row = |s: &CoreSession, root: SlotId, at: usize| {
        let order = s.collection(root).unwrap().order();
        order.select_logical(at as u32).unwrap()
    };
    let outputs = |s: &CoreSession, root: SlotId, rows: usize| {
        let read = |id| {
            let layout = s.reader().get(id).and_then(|row| row.layout)?;
            Some((layout.rect, layout.baseline))
        };
        let mut out = vec![read(root)];
        out.extend((0..rows).map(|at| read(row(s, root, at))));
        out
    };
    let mut width = 120;
    let mut live = session(seed);
    let root = open(&mut live, width);
    let mut model: Vec<(u32, &str)> = Vec::new();
    let mut keys = 0;
    let mut compared = 0;
    for turn in 0..48 {
        let at = if model.is_empty() {
            0
        } else {
            next(model.len())
        };
        match next(if model.len() < 3 { 1 } else { 8 }) {
            0 | 1 => {
                keys += 1;
                let (to, text) = (next(model.len() + 1), TEXTS[next(TEXTS.len())]);
                apply(
                    &mut live,
                    root,
                    vec![KeyedEdit::Insert {
                        at: to as u32,
                        fields: fields(keys, text),
                    }],
                );
                model.insert(to, (keys, text));
            }
            2 => {
                let id = row(&live, root, at);
                apply(&mut live, root, vec![KeyedEdit::Delete(id)]);
                model.remove(at);
            }
            3 | 4 => {
                let (id, to) = (row(&live, root, at), next(model.len()));
                let dest_after_removal = to as u32;
                apply(
                    &mut live,
                    root,
                    vec![KeyedEdit::Move {
                        id,
                        dest_after_removal,
                    }],
                );
                let moved = model.remove(at);
                model.insert(to, moved);
            }
            5 | 6 => {
                let id = row(&live, root, at);
                model[at].1 = TEXTS[next(TEXTS.len())];
                let fields = fields(model[at].0, model[at].1);
                apply(&mut live, root, vec![KeyedEdit::Update { id, fields }]);
            }
            _ => {
                width = [90, 120, 200][next(3)];
                live.turn(|t| t.constrain_root(root, root_space(width)))
                    .unwrap();
            }
        }
        let mut fresh = session(Seed::None);
        let fresh_root = open(&mut fresh, width);
        let rows = model.iter().enumerate();
        let inserted = rows.map(|(at, &(key, text))| KeyedEdit::Insert {
            at: at as u32,
            fields: fields(key, text),
        });
        apply(&mut fresh, fresh_root, inserted.collect());
        let (a, b) = (
            outputs(&live, root, model.len()),
            outputs(&fresh, fresh_root, model.len()),
        );
        if let Some(i) = (0..a.len()).find(|&i| a[i] != b[i]) {
            return Err(format!(
                "keyed sequence {seed_bits:#x} turn {turn} box {i}: through the seam {:?}, fresh {:?}",
                a[i], b[i]
            ));
        }
        compared += a.len();
    }
    Ok(compared)
}

#[test]
fn keyed_rows_through_the_seam_are_a_fresh_layout_after_every_generated_turn() {
    let mut compared = 0;
    for sequence in 1..=64u64 {
        compared += keyed(sequence.wrapping_mul(0x9e37_79b9_7f4a_7c15), Seed::None).unwrap();
    }
    println!("LAW fresh, keyed: {compared} boxes compared over 64 sequences of 48 turns");
    let stale = (1..=64u64)
        .find_map(|sequence| keyed(sequence, Seed::StaleFrame).err())
        .expect("a withheld frame is found");
    println!("SEED withheld frame, keyed: {stale}");
}
