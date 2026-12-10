//! Generated core turns read against the turn laws (LLP 1190 C5.1), through the core's public
//! turn interface. A sequence is its seed. Each step is a turn, a binding made between
//! turns, or a publication step. The judge is a model host ([`host`]): it starts from a
//! full read and applies every revision it takes through the revision's encoded bytes.
//!
//! - `1190/binding-lifetime`: each binding has exactly the holders the model counts, none
//!   once its node is gone; each live text shows what the model says; a binding is refused
//!   a holder once its node's removal is staged; a refused definition leaves no cell; the
//!   index of bindings holds an entry for each live bound node and no other.
//! - `1190/quiet-head`: the head stays only where a fresh full read is as it was. A turn
//!   that leaves every node's settled record and every order as it was keeps the scene base
//!   and the pending delta; one that changes the read advances the head; one that reaches
//!   an equal read through a different record may do either. A receipt held with a scene
//!   base is accepted while that base is the session's and no turn has edited its
//!   collection since, and refused otherwise. A take returns a revision where the head is
//!   past what the host holds and the host differs from a fresh read, on the base the host
//!   acknowledged, and none where nothing is ready; after it and after an acknowledgement
//!   the host equals a fresh read in every field a revision's bytes carry.
//! - `1190/mount-container`: a keyed region mounts on a container and on nothing else.
//! - `1190/splice-replay` ([`splices`]): a coalesced splice list advances its head, so no
//!   list is taken twice; an accepted list leaves the order a plain list reaches, and its
//!   records rebuild that order from the base.
//!
//! Beside them, a turn the model holds valid is accepted, one it holds invalid is refused
//! with the exact cause it names, and a refused turn changes nothing the laws read.
#[path = "host.rs"]
pub mod host;

use super::engine::{
    codec::{FieldDesc, TypeDesc, WireKind},
    demand::{CellId, DemandValue::Int, RootKind},
    keyed::{KeyedEdit, KeyedReceipt, ReceiptBase, RowBinding, RowSchema, Scalar},
    layout_seam::{Constraints, LayoutKind},
    scene_delta::StringProperty,
    splices::{coalesce_splices, ChildOrder, PendingSplices, SceneBase, SpliceEdit, TurnSplices},
    style_ir::{Selector, StyleIr, StyleOperand, StylePropId, StyleRule, StyleSite, StyleValue},
    CoreFault, CoreSession, CoreVerdict, RefusalCause, SlotId, Turn,
};
use alloc::{
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};

/// splitmix64.
pub struct Rng(pub u64);
impl Rng {
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
}

pub const SCHEMA: RowSchema = RowSchema {
    desc: TypeDesc {
        tag: 41,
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
        ],
    },
    key_field: 0,
};
pub const SPACE: Constraints = Constraints::new(64000, 64000);

pub fn row(key: u32) -> Vec<Scalar> {
    vec![Scalar::U32(key), Scalar::Utf8(format!("row {key}"))]
}

pub fn node(kind: LayoutKind, parent: Option<SlotId>, s: &mut CoreSession) -> SlotId {
    s.turn(|t| t.layout_node("t", parent, kind, SPACE, StyleSite::default()))
        .unwrap()
}

/// A keyed region and a container for texts and mounts, both at the root, in a session the
/// caller has given its layout driver.
pub fn session(mut s: CoreSession) -> (CoreSession, SlotId, SlotId) {
    let region = node(LayoutKind::Container, None, &mut s);
    s.turn(|t| t.mount_collection(region, SCHEMA, RowBinding::text(1)))
        .unwrap();
    let side = node(LayoutKind::Container, None, &mut s);
    (s, region, side)
}

/// A style of the given declarations.
pub fn styled(declarations: &[(StylePropId, StyleValue)]) -> StyleSite {
    let rules: Vec<StyleRule> = (declarations.iter())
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

/// What a law found, at which step.
#[derive(Debug)]
pub struct Failure {
    pub law: &'static str,
    pub step: usize,
    pub detail: String,
}

/// The left border widths and styles a style step writes to the side container; 1 and
/// 1.001 points are the same number of layout units and different paint.
const WIDTHS: [f32; 4] = [0., 1., 1.001, 2.];
const STYLES: [u16; 4] = [0, 2, 3, 5];
/// The scroller's padding and layout border in layout units: each pair sums to the same
/// inset, so its child keeps its frame while the scroll port moves.
const CLIPS: [(i32, i32); 4] = [(256, 0), (128, 128), (0, 256), (192, 64)];

/// The colour an inset left side paints whatever its own colour: a solid side in this
/// colour paints the same widths and colours.
pub fn inset_shade() -> u32 {
    use exact_kernel_style::{BorderStyle, ColorValue, StyleProps};
    let mut props = StyleProps::default();
    props.border_style_left = BorderStyle::Inset;
    match props.border_colors(ColorValue::Role(1))[3] {
        ColorValue::Fixed(c) => c.0,
        ColorValue::LightDark(l, _) => l.0,
        other => panic!("an inset side paints {other:?}"),
    }
}

#[derive(Clone, Copy, Debug)]
pub enum Step {
    /// A turn that places a text in the side container or the pick-th group; with a
    /// source, a binding of the text to it is made after the turn and retained in the next.
    Text(Option<usize>, usize),
    /// A turn that places a container in the side container.
    Group,
    /// A turn that retains the pick-th binding once more.
    Bind(usize),
    /// A turn that releases the pick-th binding once.
    Release(usize),
    /// Remove the pick-th live text.
    Remove(usize),
    /// Remove the pick-th group alone, or with its texts in the same turn.
    RemoveGroup(usize, bool),
    /// One turn that removes the pick-th bound text, retains its binding and, with the
    /// flag, releases it again.
    RemoveRetain(usize, bool),
    /// One turn that places a text under the side container or a group and removes it.
    Cancel(usize),
    /// Write a source.
    Write(usize, i64),
    /// A turn that only reads.
    Read,
    /// Write the side container's left border: a width of `WIDTHS`, past them a style, and
    /// past those its colour, the inset shade or none.
    Style(usize),
    /// One turn that sets the scroller's padding and layout border to the pick-th of `CLIPS`.
    Clip(usize),
    /// Set the pick-th text's role.
    Role(usize, Option<u32>),
    /// Set or clear the pick-th text's label or, for an odd pick, its image source.
    Label(usize, Option<u32>),
    /// Hold the scene base and the region's receipt base, read together.
    Hold,
    /// Insert a row at `at` with the held receipt base against the held scene base.
    Against(u32),
    /// Hold, cancel a keyed insertion at `at` and insert against the hold.
    Across(u32),
    Insert(u32),
    /// Delete the pick-th row.
    Delete(usize),
    /// One turn that inserts a row and deletes it.
    KeyedCancel(u32),
    /// One turn that deletes the pick-th row and inserts a row with its key where it was.
    Reinsert(usize),
    /// Move the pick-th row to a position; with the flag, move it back in the same turn.
    Move(usize, u32, bool),
    /// Bind the pick-th row to a source and retain the binding.
    BindRow(usize, usize),
    /// Bind the pick-th bound text to a source a second time and retain that binding.
    Second(usize, usize),
    /// A turn that makes a node of `LayoutKind::ALL[k]` (or, past them, a bare text slot)
    /// and mounts a keyed region on it.
    Mount(usize),
    Take,
    Ack,
    /// A turn that writes a source, removes the pick-th text and faults.
    Fault(usize),
    /// Define a binding on the pick-th text with the index's reservation refused (where the
    /// run can arm that refusal), or on a removed node.
    Define(usize, bool),
}

/// How much of each kind a run met, so that a run that reaches nothing is visible.
#[derive(Debug, Default)]
pub struct Stats {
    pub turns: usize,
    pub refused: usize,
    pub quiet: usize,
    pub held: usize,
    pub bound_removed: usize,
    pub mounts_refused: usize,
    pub paint_only: usize,
    pub clip_only: usize,
    pub same_paint: usize,
    pub cancels: usize,
    pub restored: usize,
    pub released: usize,
    pub shared: usize,
    pub staged_retains: usize,
    pub bound_rows: usize,
    pub bound_descendants: usize,
    pub refused_definitions: usize,
    pub reinserted: usize,
    pub held_across: usize,
    pub second_bindings: usize,
    pub idle_takes: usize,
    pub taken: usize,
    pub labelled: usize,
    /// Revisions the host refused, as a product host's publication refuses them.
    pub refused_revisions: usize,
    /// Where the run alters the bytes of each revision the host applies, each field's
    /// alterations and those the judge saw ([`host::alter`]).
    pub altered: Option<host::Altered>,
}

struct Live {
    node: SlotId,
    /// A row's key.
    key: u32,
    /// The group a text sits in, `None` in the side container or once its group is gone.
    group: Option<SlotId>,
    bindings: Vec<usize>,
    shown: String,
}

/// Everything a refused turn leaves as it was: a fresh read, each node's settled record, the
/// scene base, whether a revision is pending, the rows, each binding's holders and the
/// index of bindings.
#[derive(Debug, PartialEq)]
struct Image {
    read: host::Scene,
    records: host::Records,
    base: SceneBase,
    pending: bool,
    rows: Option<Vec<SlotId>>,
    roots: Vec<u32>,
    indexed: usize,
}

struct Bound {
    cell: CellId,
    source: usize,
    holders: u32,
}

/// A hold: a scene base and a receipt base read together, and whether a turn that edited
/// the region's collection has been accepted since.
#[derive(Clone, Copy)]
struct Held {
    scene: SceneBase,
    receipt: ReceiptBase,
    edited: bool,
}

pub struct Turns {
    s: CoreSession,
    region: SlotId,
    side: SlotId,
    scroller: SlotId,
    sources: Vec<(CellId, i64)>,
    groups: Vec<SlotId>,
    texts: Vec<Live>,
    /// The region's rows in order.
    rows: Vec<Live>,
    bindings: Vec<Bound>,
    /// The side container's declared left border width, style and colour.
    paint: (f32, u16, Option<u32>),
    next_cell: usize,
    key: u32,
    held: Option<Held>,
    /// The model host, the epoch it holds and the epoch it acknowledged.
    host: host::Scene,
    epoch: u64,
    acked: u64,
    flight: Option<u64>,
    /// The host refused a revision and holds what it held before; it is given the next
    /// read publication accepts whole, as a product host is published whole after a refusal.
    whole: bool,
    /// Refuses the next reservation of the index of bindings, where the build can.
    arm: Option<fn(&mut CoreSession)>,
    pub stats: Stats,
}

fn fault<T>(got: &Result<T, CoreVerdict>) -> Option<CoreFault> {
    match got {
        Ok(_) => None,
        Err(CoreVerdict::Refused(RefusalCause::Fault(f))) => Some(*f),
        Err(_) => Some(CoreFault::InvalidPhase),
    }
}

fn listed(order: &ChildOrder) -> Vec<SlotId> {
    (0..order.len()).map(|i| order.get(i).unwrap()).collect()
}

/// Two reads that differ only where `same` says the nodes agree.
fn only(
    a: &host::Scene,
    b: &host::Scene,
    same: impl Fn(&host::Frame, &host::Frame) -> bool,
) -> bool {
    a != b
        && a.root == b.root
        && a.children == b.children
        && a.nodes.len() == b.nodes.len()
        && a.nodes.iter().zip(&b.nodes).all(|((k, x), (l, y))| {
            k == l
                && match (x.frame, y.frame) {
                    (Some(f), Some(g)) => {
                        same(&f, &g)
                            && host::Given {
                                frame: None,
                                ..x.clone()
                            } == host::Given {
                                frame: None,
                                ..y.clone()
                            }
                    }
                    _ => x == y,
                }
        })
}

impl Turns {
    /// `prepare` gives the session its layout driver and any seeded defect.
    pub fn new(prepare: &dyn Fn(&mut CoreSession), arm: Option<fn(&mut CoreSession)>) -> Self {
        let mut s = CoreSession::new(17);
        prepare(&mut s);
        let (mut s, region, side) = session(s);
        let scroller = s
            .turn(|t| {
                let style = styled(&[
                    (StylePropId::WIDTH, StyleValue::Length(6400)),
                    (StylePropId::HEIGHT, StyleValue::Length(3840)),
                    (StylePropId::BOX_SIZING, StyleValue::Keyword(1)),
                    (StylePropId::OVERFLOW_Y, StyleValue::Keyword(2)),
                    (StylePropId::PADDING, StyleValue::Length(CLIPS[0].0)),
                ]);
                let scroller = t.layout_node("s", None, LayoutKind::Scroll, SPACE, style)?;
                let child = styled(&[
                    (StylePropId::WIDTH, StyleValue::Length(2560)),
                    (StylePropId::HEIGHT, StyleValue::Length(1280)),
                ]);
                t.layout_node("c", Some(scroller), LayoutKind::Container, SPACE, child)?;
                Ok(scroller)
            })
            .unwrap();
        // The side container starts solid, one point wide, in the colour an inset side is
        // shaded with, so a change of style alone paints the same.
        let paint = (1., 2, Some(inset_shade()));
        s.turn(|t| {
            let set = |t: &mut Turn<'_>, property, value| {
                t.set_style_value(side, property, Some(StyleOperand::Value(value)))
            };
            set(t, StylePropId::COLOR, StyleValue::Color(inset_shade()))?;
            set(
                t,
                StylePropId::BORDER_STYLE_LEFT,
                StyleValue::Keyword(paint.1),
            )?;
            set(
                t,
                StylePropId::BORDER_WIDTH_LEFT,
                StyleValue::Factor(1f32.to_bits()),
            )
        })
        .unwrap();
        let sources: Vec<_> = (0..2).map(|_| (s.source(Int(0)).unwrap(), 0)).collect();
        let next_cell = sources[1].0 .0 + 1;
        let epoch = match s.take_revision() {
            Some(r) => {
                s.acknowledge(r.epoch).unwrap();
                r.epoch
            }
            None => s.scene_base().acknowledged,
        };
        Self {
            host: host::read(&s),
            epoch,
            acked: epoch,
            s,
            region,
            side,
            scroller,
            sources,
            groups: vec![],
            texts: vec![],
            rows: vec![],
            bindings: vec![],
            paint,
            next_cell,
            key: 0,
            held: None,
            flight: None,
            whole: false,
            arm,
            stats: Stats::default(),
        }
    }

    pub fn propose(&self, rng: &mut Rng) -> Step {
        let (n, m, v) = (rng.below(64), rng.below(64), rng.below(3) as i64);
        let flag = rng.below(2) == 0;
        match rng.below(116) {
            0..=8 => Step::Text(Some(n), m),
            9..=11 => Step::Text(None, m),
            12..=14 => Step::Group,
            15..=17 => Step::Bind(n),
            18..=20 => Step::Release(n),
            21..=22 => Step::RemoveRetain(n, flag),
            23..=30 => Step::Remove(n),
            31..=33 => Step::RemoveGroup(n, flag),
            34..=36 => Step::Cancel(n),
            37..=44 => Step::Write(n, v),
            45..=46 => Step::Reinsert(n),
            47..=49 => Step::Read,
            50..=56 => Step::Style(n % 10),
            57..=59 => Step::Role(n, (v != 0).then_some(v as u32)),
            60..=62 => Step::Hold,
            63 => Step::Across(n as u32),
            64..=68 => Step::Against(n as u32),
            69..=74 => Step::Insert(n as u32),
            75..=77 => Step::Delete(n),
            78..=80 => Step::KeyedCancel(n as u32),
            81..=85 => Step::Move(n, m as u32, flag),
            86..=88 => Step::BindRow(n, m),
            89..=91 => Step::Mount(n % 9),
            92..=95 => Step::Take,
            96..=99 => Step::Ack,
            100..=101 => Step::Fault(n),
            102..=104 => Step::Clip(n % CLIPS.len()),
            105..=106 => Step::Label(n, (v != 0).then_some(v as u32)),
            107..=109 => Step::Second(n, m),
            _ => Step::Define(n, flag),
        }
    }

    fn live(&self) -> impl Iterator<Item = &Live> {
        self.texts.iter().chain(&self.rows)
    }

    fn image(&self) -> Image {
        let rows = self.s.collection(self.region);
        Image {
            read: host::read(&self.s),
            records: host::records(&self.s),
            base: self.s.scene_base(),
            pending: self.s.has_revision(),
            rows: rows.map(|c| c.iter().collect()),
            roots: (self.bindings.iter())
                .map(|b| self.s.root_count(b.cell, RootKind::MountedBinding))
                .collect(),
            indexed: self.s.text_binding_nodes(),
        }
    }

    fn fail<T>(&self, law: &'static str, step: usize, detail: String) -> Result<T, Failure> {
        Err(Failure { law, step, detail })
    }

    /// The verdict, refusal and head laws of one turn; `law` names a wrong verdict.
    fn judge<T>(
        &mut self,
        at: usize,
        law: &'static str,
        want: Option<CoreFault>,
        before: &Image,
        got: &Result<T, CoreVerdict>,
    ) -> Result<(), Failure> {
        self.stats.turns += 1;
        let law = match want {
            Some(CoreFault::TypeMismatch) => "1190/mount-container",
            Some(CoreFault::StaleSlot) => "1190/binding-lifetime",
            _ => law,
        };
        if fault(got) != want {
            return self.fail(law, at, format!("want {want:?}, got {:?}", fault(got)));
        }
        if got.is_err() {
            self.stats.refused += 1;
            let after = self.image();
            if after != *before {
                return self.fail("refusal", at, format!("{before:?} became {after:?}"));
            }
            return Ok(());
        }
        let (read, base) = (host::read(&self.s), self.s.scene_base());
        if read == before.read {
            self.stats.quiet += 1;
            // An equal read reached through a different record may move the head; one that
            // leaves every record as it was may not.
            let kept = host::records(&self.s) == before.records;
            if kept && (base, self.s.has_revision()) != (before.base, before.pending) {
                let what =
                    format!("a turn that leaves every record and order as it was moves {base:?}");
                return self.fail("1190/quiet-head", at, what);
            }
            return Ok(());
        }
        if base.head <= before.base.head {
            let what = host::difference(&before.read, &read).unwrap_or_default();
            let what = format!("a turn that changes what a host is shown keeps {base:?}: {what}");
            return self.fail("1190/quiet-head", at, what);
        }
        let rect = |f: &host::Frame, g: &host::Frame| f.rect == g.rect;
        self.stats.paint_only += usize::from(only(&before.read, &read, |f, g| {
            rect(f, g) && f.clip == g.clip
        }));
        self.stats.clip_only += usize::from(only(&before.read, &read, |f, g| {
            rect(f, g) && f.paint == g.paint
        }));
        Ok(())
    }

    /// Each binding has the holders the model counts, each live text shows what the model
    /// says, the index holds the live bound nodes and the rows are in the model's order.
    fn laws(&self, at: usize) -> Result<(), Failure> {
        let reader = self.s.reader();
        for (i, b) in self.bindings.iter().enumerate() {
            let held = self.s.root_count(b.cell, RootKind::MountedBinding);
            if held != b.holders {
                let what = format!("binding {i} has {held} holders, not {}", b.holders);
                return self.fail("1190/binding-lifetime", at, what);
            }
        }
        for t in self.live() {
            let shown = reader.get(t.node).map(|n| n.text);
            if shown.as_ref().is_none_or(|text| *text != t.shown.as_str()) {
                let what = format!("{:?} shows {shown:?}, not {}", t.node, t.shown);
                let law = match t.bindings.is_empty() {
                    false => "1190/binding-lifetime",
                    true => "verdict",
                };
                return self.fail(law, at, what);
            }
        }
        let indexed = self.s.text_binding_nodes();
        let bound = self.live().filter(|t| !t.bindings.is_empty()).count();
        if indexed != bound {
            let what = format!("the index holds {indexed} nodes, {bound} live nodes are bound");
            return self.fail("1190/binding-lifetime", at, what);
        }
        let rows = self.s.collection(self.region).unwrap();
        let order: Vec<_> = rows.iter().collect();
        if order != self.rows.iter().map(|r| r.node).collect::<Vec<_>>() {
            return self.fail("order", at, format!("rows {order:?}"));
        }
        Ok(())
    }

    /// The host equals a fresh read where it holds the head.
    fn hosted(&self, at: usize) -> Result<(), Failure> {
        if self.whole || self.s.scene_base().head != self.epoch {
            return Ok(());
        }
        match host::difference(&self.host, &host::read(&self.s)) {
            None => Ok(()),
            Some(what) => self.fail("1190/quiet-head", at, format!("at the head: {what}")),
        }
    }

    fn receipt(&self, edits: Vec<KeyedEdit>) -> KeyedReceipt {
        KeyedReceipt {
            base: self.s.collection(self.region).unwrap().base(),
            edits,
        }
    }

    fn define(&mut self, at: usize, source: usize, node: SlotId) -> Result<usize, Failure> {
        let b = self.s.text_binding(self.sources[source].0, node).unwrap();
        self.defined(at, b)?;
        self.bindings.push(Bound {
            cell: b,
            source,
            holders: 0,
        });
        Ok(self.bindings.len() - 1)
    }

    /// A new cell takes the next id: no refused definition left one behind.
    fn defined(&mut self, at: usize, cell: CellId) -> Result<(), Failure> {
        if cell.0 != self.next_cell {
            let what = format!("a new cell is {cell:?}, not {}", self.next_cell);
            return self.fail("1190/binding-lifetime", at, what);
        }
        self.next_cell += 1;
        Ok(())
    }

    /// A turn that retains a new binding of a node, which shows its source's value after.
    fn mount(&mut self, at: usize, b: usize) -> Result<String, Failure> {
        let before = self.image();
        let cell = self.bindings[b].cell;
        let got = self.s.turn(|t| t.retain(cell, RootKind::MountedBinding));
        self.judge(at, "verdict", None, &before, &got)?;
        self.bindings[b].holders = 1;
        Ok(self.sources[self.bindings[b].source].1.to_string())
    }

    /// The node's bindings end with it.
    fn ended(&mut self, t: &Live) {
        for &b in &t.bindings {
            self.bindings[b].holders = 0;
            self.stats.bound_removed += 1;
        }
    }

    fn parent(&self, pick: usize) -> (SlotId, Option<SlotId>) {
        match pick % (self.groups.len() + 1) {
            0 => (self.side, None),
            i => (self.groups[i - 1], Some(self.groups[i - 1])),
        }
    }

    /// With none in flight and the head past what the host holds, a take returns a
    /// revision on the base the host acknowledged wherever the host differs from a fresh
    /// read, and may return none where the turns since have cancelled; otherwise it returns
    /// none. The host applies its bytes, and refuses them exactly where a product host's
    /// publication refuses what a fresh read holds.
    fn take(&mut self, at: usize) -> Result<(), Failure> {
        let head = self.s.scene_base().head;
        let ready = self.flight.is_none() && head > self.epoch;
        let read = host::read(&self.s);
        let want = ready && !self.whole && host::difference(&self.host, &read).is_some();
        self.stats.idle_takes += usize::from(self.flight.is_none() && !want);
        let revision = self.s.take_revision();
        let r = match (want, revision) {
            (false, None) => return Ok(()),
            (_, Some(r)) if ready && (r.base, r.epoch) == (self.acked, head) => r,
            (_, r) => {
                let r = r.map(|r| (r.base, r.epoch));
                let what = format!("a take at head {head} holding {}: {r:?}", self.epoch);
                return self.fail("1190/quiet-head", at, what);
            }
        };
        let bytes = r.delta.encode().unwrap();
        let refuses = host::refused(&read).is_some();
        let mut applied = None;
        if self.whole {
            if !refuses {
                (self.host, self.whole) = (read.clone(), false);
            }
        } else {
            let held = self.host.clone();
            match (self.host.apply(&bytes), refuses) {
                (Ok(_), false) => applied = Some(held),
                (Err(_), true) if self.host == held => {
                    self.whole = true;
                    self.stats.refused_revisions += 1;
                }
                (got, _) => {
                    let what = format!("applying {bytes:?}: {got:?}, a read refused: {refuses}");
                    return self.fail("1190/quiet-head", at, what);
                }
            }
        }
        self.stats.taken += 1;
        (self.flight, self.epoch) = (Some(r.epoch), r.epoch);
        self.hosted(at)?;
        if let (Some(held), Some(altered)) = (applied, &mut self.stats.altered) {
            host::alter(&held, &bytes, &read, altered);
        }
        Ok(())
    }

    /// An acknowledgement of the revision in flight is accepted, and of any other refused.
    fn ack(&mut self, at: usize) -> Result<(), Failure> {
        let epoch = self.flight.take();
        let got = self.s.acknowledge(epoch.unwrap_or(self.acked));
        match (epoch, got) {
            (Some(epoch), Ok(())) => self.acked = epoch,
            (None, Err(CoreFault::StaleBase)) => return Ok(()),
            (_, got) => {
                let what = format!("acknowledging {epoch:?} holding {}: {got:?}", self.acked);
                return self.fail("verdict", at, what);
            }
        }
        self.hosted(at)
    }

    pub fn step(&mut self, step: Step, at: usize) -> Result<(), Failure> {
        // Steps that are not turns read nothing before them.
        let between = matches!(
            step,
            Step::Take
                | Step::Ack
                | Step::Hold
                | Step::Across(_)
                | Step::Define(..)
                | Step::BindRow(..)
                | Step::Second(..)
        );
        let before = (!between).then(|| self.image());
        let before = before.as_ref();
        let mut law = "verdict";
        let (want, got): (_, Result<(), CoreVerdict>) = match step {
            Step::Text(source, pick) => {
                let (parent, group) = self.parent(pick);
                let id = self.s.turn(|t| {
                    t.layout_node(
                        "t",
                        Some(parent),
                        LayoutKind::Text,
                        SPACE,
                        Default::default(),
                    )
                });
                self.judge(at, law, None, before.unwrap(), &id)?;
                let mut text = Live {
                    node: id.unwrap(),
                    key: 0,
                    group,
                    bindings: vec![],
                    shown: "t".to_string(),
                };
                if let Some(n) = source {
                    let b = self.define(at, n % self.sources.len(), text.node)?;
                    text.bindings.push(b);
                    text.shown = self.mount(at, b)?;
                }
                self.texts.push(text);
                return self.laws(at);
            }
            Step::Group => {
                let side = self.side;
                let id = self.s.turn(|t| {
                    t.layout_node(
                        "g",
                        Some(side),
                        LayoutKind::Container,
                        SPACE,
                        Default::default(),
                    )
                });
                self.judge(at, law, None, before.unwrap(), &id)?;
                self.groups.push(id.unwrap());
                return self.laws(at);
            }
            Step::Bind(_) | Step::Release(_) if self.bindings.is_empty() => return Ok(()),
            Step::Bind(n) => {
                // A binding whose node is gone is refused; a held one is already shown.
                let b = n % self.bindings.len();
                let cell = self.bindings[b].cell;
                let got = self.s.turn(|t| t.retain(cell, RootKind::MountedBinding));
                let value = self.sources[self.bindings[b].source].1.to_string();
                let held = &mut self.bindings[b].holders;
                let mut live = self.texts.iter_mut().chain(&mut self.rows);
                match live.find(|t| t.bindings.contains(&b)) {
                    None => (Some(CoreFault::StaleSlot), got),
                    Some(t) => {
                        if got.is_ok() {
                            self.stats.shared += usize::from(*held != 0);
                            if *held == 0 {
                                t.shown = value;
                            }
                            *held += 1;
                        }
                        (None, got)
                    }
                }
            }
            Step::Release(n) => {
                let b = n % self.bindings.len();
                let cell = self.bindings[b].cell;
                let got = self.s.turn(|t| t.release(cell, RootKind::MountedBinding));
                let held = &mut self.bindings[b].holders;
                if *held == 0 {
                    (Some(CoreFault::InvalidPlan), got)
                } else {
                    if got.is_ok() {
                        *held -= 1;
                        self.stats.released += 1;
                    }
                    (None, got)
                }
            }
            Step::Remove(_)
            | Step::Fault(_)
            | Step::Role(..)
            | Step::Label(..)
            | Step::Define(..)
                if self.texts.is_empty() =>
            {
                return Ok(())
            }
            Step::Remove(n) => {
                let t = self.texts.remove(n % self.texts.len());
                let got = self.s.turn(|turn| turn.remove(t.node));
                self.ended(&t);
                (None, got)
            }
            Step::RemoveRetain(n, release) => {
                let bound: Vec<usize> = (0..self.texts.len())
                    .filter(|&i| !self.texts[i].bindings.is_empty())
                    .collect();
                if bound.is_empty() {
                    return Ok(());
                }
                let t = &self.texts[bound[n % bound.len()]];
                let (node, cell) = (t.node, self.bindings[t.bindings[0]].cell);
                let got = self.s.turn(|t| {
                    t.remove(node)?;
                    t.retain(cell, RootKind::MountedBinding)?;
                    if release {
                        t.release(cell, RootKind::MountedBinding)?;
                    }
                    Ok(())
                });
                self.stats.staged_retains += 1;
                (Some(CoreFault::StaleSlot), got)
            }
            Step::RemoveGroup(_, _) if self.groups.is_empty() => return Ok(()),
            Step::RemoveGroup(n, subtree) => {
                let group = self.groups.remove(n % self.groups.len());
                let inside: Vec<usize> = (0..self.texts.len())
                    .filter(|&i| self.texts[i].group == Some(group))
                    .collect();
                let nodes: Vec<SlotId> = inside.iter().map(|&i| self.texts[i].node).collect();
                let first = n % 2 == 0;
                let got = self.s.turn(|t| {
                    if first {
                        t.remove(group)?;
                    }
                    for &node in nodes.iter().filter(|_| subtree) {
                        t.remove(node)?;
                    }
                    if !first {
                        t.remove(group)?;
                    }
                    Ok(())
                });
                for &i in inside.iter().rev() {
                    if subtree {
                        let t = self.texts.remove(i);
                        self.stats.bound_descendants += usize::from(!t.bindings.is_empty());
                        self.ended(&t);
                    } else {
                        self.texts[i].group = None;
                    }
                }
                (None, got)
            }
            Step::Cancel(pick) => {
                let (parent, _) = self.parent(pick);
                let got = self.s.turn(|t| {
                    let id =
                        t.layout_node("c", Some(parent), LayoutKind::Text, SPACE, <_>::default())?;
                    t.remove(id)
                });
                self.stats.cancels += 1;
                (None, got)
            }
            Step::Write(n, v) => {
                let i = n % self.sources.len();
                let cell = self.sources[i].0;
                let got = self.s.turn(|t| t.write_cell(cell, Int(v)));
                if got.is_ok() && self.sources[i].1 != v {
                    for t in self.texts.iter_mut().chain(&mut self.rows) {
                        let written = |&b: &usize| {
                            let b = &self.bindings[b];
                            b.source == i && b.holders != 0
                        };
                        if t.bindings.iter().any(written) {
                            t.shown = v.to_string();
                        }
                    }
                    self.sources[i].1 = v;
                }
                (None, got)
            }
            Step::Read => {
                let region = self.region;
                let got = self.s.turn(|t| {
                    let _ = (t.read(region), t.collection(region).map(|c| c.base()));
                    Ok(())
                });
                (None, got)
            }
            Step::Style(k) => {
                let (side, mut next) = (self.side, self.paint);
                let (property, value) = if k < WIDTHS.len() {
                    next.0 = WIDTHS[k];
                    let bits = StyleValue::Factor(WIDTHS[k].to_bits());
                    (StylePropId::BORDER_WIDTH_LEFT, Some(bits))
                } else if k < WIDTHS.len() + STYLES.len() {
                    next.1 = STYLES[k - WIDTHS.len()];
                    (
                        StylePropId::BORDER_STYLE_LEFT,
                        Some(StyleValue::Keyword(next.1)),
                    )
                } else {
                    next.2 = (k % 2 == 0).then(inset_shade);
                    (StylePropId::COLOR, next.2.map(StyleValue::Color))
                };
                let operand = value.map(StyleOperand::Value);
                let got = self.s.turn(|t| t.set_style_value(side, property, operand));
                if got.is_ok() {
                    let read = host::read(&self.s);
                    self.stats.same_paint +=
                        usize::from(next != self.paint && before.is_some_and(|b| b.read == read));
                    self.paint = next;
                }
                (None, got)
            }
            Step::Clip(k) => {
                let scroller = self.scroller;
                let (padding, border) = CLIPS[k];
                let got = self.s.turn(|t| {
                    let set = |v| Some(StyleOperand::Value(StyleValue::Length(v)));
                    t.set_style_value(scroller, StylePropId::PADDING, set(padding))?;
                    t.set_style_value(scroller, StylePropId::BORDER, set(border))
                });
                (None, got)
            }
            Step::Role(n, role) => {
                let node = self.texts[n % self.texts.len()].node;
                (None, self.s.turn(|turn| turn.set_role(node, role)))
            }
            Step::Label(n, label) => {
                let node = self.texts[n % self.texts.len()].node;
                self.stats.labelled += 1;
                let property = [StringProperty::Label, StringProperty::ImageSource][n % 2];
                let got = self.s.turn(|t| match label {
                    Some(v) => t.set_string_property(node, property, &format!("l{v}")),
                    None => t.clear_string_property(node, property),
                });
                (None, got)
            }
            Step::Hold => {
                self.stats.held += 1;
                self.held = Some(Held {
                    scene: self.s.scene_base(),
                    receipt: self.s.collection(self.region).unwrap().base(),
                    edited: false,
                });
                return Ok(());
            }
            Step::Across(n) => {
                self.step(Step::Hold, at)?;
                self.step(Step::KeyedCancel(n), at)?;
                return self.step(Step::Against(n), at);
            }
            Step::Against(_) if self.held.is_none() => return Ok(()),
            Step::Against(n) => {
                let held = self.held.unwrap();
                // A receipt held across an edit of its collection is refused even where the
                // head was kept, so no held update writes over what that edit wrote.
                let valid = !held.edited && self.s.scene_base() == held.scene;
                let got = self.insert(n, Some(held.receipt), |t, receipt| {
                    t.apply_keyed_against(held.scene, receipt)
                });
                self.stats.held_across += usize::from(held.edited);
                law = "1190/quiet-head";
                ((!valid).then_some(CoreFault::StaleBase), got)
            }
            Step::Insert(n) => (None, self.insert(n, None, |t, r| t.apply_keyed(r))),
            Step::Delete(_) | Step::Move(..) | Step::BindRow(..) | Step::Reinsert(_)
                if self.rows.is_empty() =>
            {
                return Ok(())
            }
            Step::Delete(n) => {
                let r = self.rows.remove(n % self.rows.len());
                let receipt = self.receipt(vec![KeyedEdit::Delete(r.node)]);
                let got = self.s.turn(|t| t.apply_keyed(receipt));
                self.ended(&r);
                (None, got)
            }
            Step::Reinsert(n) => {
                let i = n % self.rows.len();
                let (node, key) = (self.rows[i].node, self.rows[i].key);
                let receipt = self.receipt(vec![
                    KeyedEdit::Delete(node),
                    KeyedEdit::Insert {
                        at: i as u32,
                        fields: row(key),
                    },
                ]);
                let got = self.s.turn(|t| t.apply_keyed(receipt));
                if got.is_ok() {
                    let old = self.rows.remove(i);
                    self.ended(&old);
                    let c = self.s.collection(self.region).unwrap();
                    let node = c.iter().nth(i).unwrap();
                    self.rows.insert(
                        i,
                        Live {
                            node,
                            key,
                            group: None,
                            bindings: vec![],
                            shown: format!("row {key}"),
                        },
                    );
                    self.stats.reinserted += 1;
                }
                (None, got)
            }
            Step::KeyedCancel(n) => {
                let (region, at) = (self.region, n % (self.rows.len() as u32 + 1));
                self.key += 1;
                let insert = self.receipt(vec![KeyedEdit::Insert {
                    at,
                    fields: row(self.key),
                }]);
                let got = self.s.turn(|t| {
                    t.apply_keyed(insert)?;
                    let c = t.collection(region).unwrap();
                    let (base, id) = (c.base(), c.iter().nth(at as usize).unwrap());
                    t.apply_keyed(KeyedReceipt {
                        base,
                        edits: vec![KeyedEdit::Delete(id)],
                    })
                });
                self.stats.cancels += 1;
                (None, got)
            }
            Step::Move(n, to, back) => {
                let (region, from) = (self.region, n % self.rows.len());
                let to = to % self.rows.len() as u32;
                let id = self.rows[from].node;
                let receipt = self.receipt(vec![KeyedEdit::Move {
                    id,
                    dest_after_removal: to,
                }]);
                let got = self.s.turn(|t| {
                    t.apply_keyed(receipt)?;
                    if back {
                        let base = t.collection(region).unwrap().base();
                        let edits = vec![KeyedEdit::Move {
                            id,
                            dest_after_removal: from as u32,
                        }];
                        t.apply_keyed(KeyedReceipt { base, edits })?;
                    }
                    Ok(())
                });
                self.stats.restored += usize::from(back && to as usize != from);
                if got.is_ok() && !back {
                    let r = self.rows.remove(from);
                    self.rows.insert(to as usize, r);
                }
                (None, got)
            }
            Step::BindRow(n, source) => {
                let i = n % self.rows.len();
                if !self.rows[i].bindings.is_empty() {
                    return Ok(());
                }
                let b = self.define(at, source % self.sources.len(), self.rows[i].node)?;
                self.rows[i].bindings.push(b);
                self.rows[i].shown = self.mount(at, b)?;
                self.stats.bound_rows += 1;
                return self.laws(at);
            }
            Step::Second(n, source) => {
                let once: Vec<usize> = (0..self.texts.len())
                    .filter(|&i| self.texts[i].bindings.len() == 1)
                    .collect();
                if once.is_empty() {
                    return Ok(());
                }
                let i = once[n % once.len()];
                let b = self.define(at, source % self.sources.len(), self.texts[i].node)?;
                self.texts[i].bindings.push(b);
                self.texts[i].shown = self.mount(at, b)?;
                self.stats.second_bindings += 1;
                return self.laws(at);
            }
            Step::Mount(k) => {
                let (kind, side) = (LayoutKind::ALL.get(k).copied(), self.side);
                let got = self.s.turn(|t| {
                    let id = match kind {
                        Some(kind) => {
                            t.layout_node("m", Some(side), kind, SPACE, Default::default())?
                        }
                        None => t.create_text("m")?,
                    };
                    t.mount_collection(id, SCHEMA, RowBinding::text(1))
                });
                let container = kind.is_some_and(|k| !k.is_leaf());
                self.stats.mounts_refused += usize::from(!container);
                ((!container).then_some(CoreFault::TypeMismatch), got)
            }
            Step::Take | Step::Ack => {
                match step {
                    Step::Take => self.take(at)?,
                    _ => self.ack(at)?,
                }
                return self.laws(at);
            }
            Step::Fault(n) => {
                let (cell, old) = self.sources[n % self.sources.len()];
                let node = self.texts[n % self.texts.len()].node;
                let got = self.s.turn(|t| {
                    t.write_cell(cell, Int(old + 1))?;
                    t.remove(node)?;
                    Err(CoreFault::DivByZero)
                });
                (Some(CoreFault::DivByZero), got)
            }
            Step::Define(n, removed) => return self.refused_definition(at, n, removed),
        };
        let keyed = matches!(
            step,
            Step::Against(_)
                | Step::Insert(_)
                | Step::Delete(_)
                | Step::Reinsert(_)
                | Step::KeyedCancel(_)
                | Step::Move(..)
        );
        if let (true, Ok(()), Some(held)) = (keyed, &got, &mut self.held) {
            held.edited = true;
        }
        self.judge(at, law, want, before.unwrap(), &got)?;
        self.laws(at)
    }

    /// Insert a row at a position, by `apply`, on the given receipt base or the current
    /// one, and on success hold it in the model.
    fn insert(
        &mut self,
        n: u32,
        base: Option<ReceiptBase>,
        apply: impl FnOnce(&mut Turn<'_>, KeyedReceipt) -> Result<(), CoreFault>,
    ) -> Result<(), CoreVerdict> {
        let at = n % (self.rows.len() as u32 + 1);
        self.key += 1;
        let mut receipt = self.receipt(vec![KeyedEdit::Insert {
            at,
            fields: row(self.key),
        }]);
        receipt.base = base.unwrap_or(receipt.base);
        let got = self.s.turn(|t| apply(t, receipt));
        if got.is_ok() {
            let c = self.s.collection(self.region).unwrap();
            self.rows.insert(
                at as usize,
                Live {
                    node: c.iter().nth(at as usize).unwrap(),
                    key: self.key,
                    group: None,
                    bindings: vec![],
                    shown: format!("row {}", self.key),
                },
            );
        }
        got
    }

    /// A definition the core must refuse leaves nothing: on a removed node, or with the
    /// index's reservation refused.
    fn refused_definition(&mut self, at: usize, n: usize, removed: bool) -> Result<(), Failure> {
        let node = if removed {
            let t = self.texts.remove(n % self.texts.len());
            let node = t.node;
            let before = self.image();
            let got = self.s.turn(|turn| turn.remove(node));
            self.ended(&t);
            self.judge(at, "verdict", None, &before, &got)?;
            node
        } else {
            let Some(arm) = self.arm else { return Ok(()) };
            arm(&mut self.s);
            self.texts[n % self.texts.len()].node
        };
        let want = if removed {
            CoreFault::StaleSlot
        } else {
            CoreFault::AllocationRefused
        };
        let got = self.s.text_binding(self.sources[0].0, node);
        if got.err() != Some(want) {
            let what = format!("defining a binding: want {want:?}, got {got:?}");
            return self.fail("1190/binding-lifetime", at, what);
        }
        self.stats.refused_definitions += 1;
        let probe = self.s.source(Int(0)).unwrap();
        self.defined(at, probe)?;
        self.laws(at)
    }
}

/// One generated sequence of core turns; `arm` refuses the next reservation of the index
/// of bindings, where the build can.
pub fn run(
    seed: u64,
    len: usize,
    prepare: &dyn Fn(&mut CoreSession),
    arm: Option<fn(&mut CoreSession)>,
) -> Result<Stats, Failure> {
    sequence(seed, len, prepare, arm, None)
}

/// One generated sequence whose every applied revision is altered field by field.
#[allow(dead_code)]
pub fn altered(
    seed: u64,
    len: usize,
    prepare: &dyn Fn(&mut CoreSession),
) -> Result<Stats, Failure> {
    sequence(seed, len, prepare, None, Some(host::Altered::default()))
}

fn sequence(
    seed: u64,
    len: usize,
    prepare: &dyn Fn(&mut CoreSession),
    arm: Option<fn(&mut CoreSession)>,
    altered: Option<host::Altered>,
) -> Result<Stats, Failure> {
    let mut rng = Rng(seed);
    let mut turns = Turns::new(prepare, arm);
    turns.stats.altered = altered;
    for at in 0..len {
        let step = turns.propose(&mut rng);
        turns.step(step, at).map_err(|mut f| {
            f.detail = format!("{step:?}: {}", f.detail);
            f
        })?;
    }
    Ok(turns.stats)
}

/// The judge over a fixed list of steps.
pub fn script(steps: &[Step], prepare: &dyn Fn(&mut CoreSession)) -> Result<Stats, Failure> {
    let mut turns = Turns::new(prepare, None);
    for (at, &step) in steps.iter().enumerate() {
        turns.step(step, at).map_err(|mut f| {
            f.detail = format!("{step:?}: {}", f.detail);
            f
        })?;
    }
    Ok(turns.stats)
}

fn id(slot: u32) -> SlotId {
    SlotId {
        slot,
        generation: 1,
    }
}

/// The order a list of splice edits leaves, or `None` where the coalescer must refuse it.
fn plain(order: &[SlotId], anchors: &[(u32, SlotId)], edits: &[SpliceEdit]) -> Option<Vec<SlotId>> {
    let mut order = order.to_vec();
    for &(index, handle) in anchors {
        (order.get(index as usize) == Some(&handle)).then_some(())?;
    }
    for edit in edits {
        match edit {
            SpliceEdit::Require { index, handle } => {
                (order.get(*index as usize) == Some(handle)).then_some(())?;
            }
            SpliceEdit::Replace {
                index,
                remove,
                insert,
            } => {
                let (i, end) = (*index as usize, (*index + *remove) as usize);
                (end <= order.len()).then_some(())?;
                order.splice(i..end, insert.iter().copied());
            }
            SpliceEdit::Move {
                index,
                count,
                dest_after_removal: dest,
            } => {
                let (i, end) = (*index as usize, (*index + *count) as usize);
                (end <= order.len() && *dest as usize <= order.len() - (*count as usize))
                    .then_some(())?;
                let cut: Vec<_> = order.drain(i..end).collect();
                order.splice(*dest as usize..*dest as usize, cut);
            }
        }
    }
    Some(order)
}

/// Generated splice lists on one parent, each against a plain list from the same base, at
/// output heads before, at and past the input head and with anchors that hold and do not
/// (`1190/splice-replay`). Every refusal is `StaleBase`.
pub fn splices(
    seed: u64,
    len: usize,
    prepare: &dyn Fn(&mut PendingSplices),
) -> Result<usize, Failure> {
    let mut rng = Rng(seed);
    let parent = id(1);
    let mut fresh = 100;
    let mut base = SceneBase {
        acknowledged: 1,
        frozen: None,
        head: 1,
    };
    let initial: Vec<SlotId> = (0..rng.below(6) as u32).map(|i| id(10 + i)).collect();
    let seeded = PendingSplices::new(base, parent, ChildOrder::default());
    let edits = [SpliceEdit::Replace {
        index: 0,
        remove: 0,
        insert: initial.clone(),
    }];
    let turn = TurnSplices {
        base,
        parent,
        anchors: &[],
        edits: &edits,
        head: 2,
    };
    let order = coalesce_splices(&seeded, turn).unwrap().order().clone();
    let mut pending = PendingSplices::new(base, parent, order);
    prepare(&mut pending);
    let mut model = initial.clone();
    let mut accepted = 0;
    for at in 0..len {
        let n = model.len() as u32 + 1;
        let edits: Vec<SpliceEdit> = (0..1 + rng.below(3))
            .map(|_| match rng.below(3) {
                0 => {
                    let index = rng.below(n as usize) as u32;
                    let handle = (model.get(index as usize).copied()).unwrap_or(id(1000));
                    SpliceEdit::Require { index, handle }
                }
                1 => SpliceEdit::Replace {
                    index: rng.below(n as usize) as u32,
                    remove: rng.below(3) as u32,
                    insert: (0..rng.below(3))
                        .map(|_| {
                            fresh += 1;
                            id(fresh)
                        })
                        .collect(),
                },
                _ => SpliceEdit::Move {
                    index: rng.below(n as usize) as u32,
                    count: rng.below(3) as u32,
                    dest_after_removal: rng.below(n as usize) as u32,
                },
            })
            .collect();
        // An anchor names a handle at an index of the order the list starts from; one in
        // four names the wrong one.
        let anchors: Vec<(u32, SlotId)> = (0..rng.below(3))
            .map(|_| {
                let index = rng.below(n as usize) as u32;
                let right = model.get(index as usize).copied();
                let handle = match rng.below(4) {
                    0 => id(2000),
                    _ => right.unwrap_or(id(2000)),
                };
                (index, handle)
            })
            .collect();
        let head = (base.head + rng.below(4) as u64).saturating_sub(1);
        let turn = |base: SceneBase, head, anchors| TurnSplices {
            base,
            parent,
            anchors,
            edits: &edits,
            head,
        };
        let want = plain(&model, &anchors, &edits).filter(|_| head > base.head);
        let fail = |law, detail| {
            Err(Failure {
                law,
                step: at,
                detail,
            })
        };
        let what = || {
            format!(
                "{anchors:?} {edits:?} at head {head} on base head {}",
                base.head
            )
        };
        match (want, coalesce_splices(&pending, turn(base, head, &anchors))) {
            (None, Err(CoreFault::StaleBase)) => {}
            (None, Err(e)) => return fail("verdict", format!("{} is refused {e:?}", what())),
            (Some(_), Err(e)) => return fail("verdict", format!("{} refused: {e:?}", what())),
            (None, Ok(_)) if head <= base.head => {
                return fail("1190/splice-replay", format!("{} is taken", what()))
            }
            (None, Ok(_)) => return fail("verdict", format!("{} is taken", what())),
            (Some(want), Ok(next)) => {
                if listed(next.order()) != want {
                    return fail("order", format!("{edits:?}: {:?}", listed(next.order())));
                }
                let mut rebuilt = initial.clone();
                for r in next.records() {
                    let i = r.index as usize;
                    rebuilt.splice(i..i + r.remove_count as usize, r.inserted_slice);
                }
                if rebuilt != want {
                    return fail(
                        "order",
                        format!("records rebuild {rebuilt:?}, not {want:?}"),
                    );
                }
                // The same list, unanchored, on the base it returns at that base's head.
                let returned = SceneBase { head, ..base };
                let again = coalesce_splices(&next, turn(returned, head, &[])).map(|_| ());
                if again != Err(CoreFault::StaleBase) {
                    let what = format!("{} taken again on its output: {again:?}", what());
                    return fail("1190/splice-replay", what);
                }
                (pending, model, base.head) = (next, want, head);
                accepted += 1;
            }
        }
    }
    Ok(accepted)
}
