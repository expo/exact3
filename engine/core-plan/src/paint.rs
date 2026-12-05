//! Fixed declarations are shared by every mount of their plan node. An operation names
//! its reader directly, so a product links only the readers its declarations use.
use crate::prelude::*;
use crate::{Declaration, StyleLink};
use alloc::collections::BTreeMap;
use exact_core::table_work::TableWork;
use exact_plan::{BindingKind, Plan};

pub use crate::paint_field::{field, PaintField};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PaintValue {
    Current,
    Pair([u32; 2]),
    Fit(u32),
    Role(u8),
    Points(u32),
    Em(u32),
    Percent(u32),
}

#[path = "shadows.rs"]
mod shadows;
pub use shadows::{ShadowColour, ShadowLayer, ShadowList};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tint {
    Current,
    Pair([u32; 2]),
    Role(u8),
}

#[derive(Default)]
pub struct PaintInputs<'a> {
    pub shadows: &'a [ShadowLayer],
    pub background: [u32; 2],
    /// One plus the schema colour role of the background and each physical side.
    pub roles: [u8; 5],
    pub borders: [Option<[u32; 2]>; 4],
    /// Zero for an absent declaration, otherwise one plus the schema enum.
    pub object_fit: u32,
    pub tint: Option<Tint>,
    pub corners: [[f32; 2]; 4],
    pub placeholder: Option<[u32; 2]>,
}

#[derive(Clone, Copy)]
struct Basis<'a> {
    size: [f32; 2],
    row: &'a exact_core::scene_delta::TextNode,
}
type Apply = fn(&mut PaintInputs, [u32; 2], usize, Basis);

/// A product's typed literal and its selected reader.
#[derive(Clone, Copy, Debug)]
pub struct PaintOp {
    pub field: PaintField,
    pub value: PaintValue,
    apply: Apply,
}

impl PartialEq for PaintOp {
    fn eq(&self, other: &Self) -> bool {
        self.field == other.field && self.value == other.value
    }
}
impl Eq for PaintOp {}

fn background(out: &mut PaintInputs, pair: [u32; 2], _: usize, _: Basis) {
    out.background = pair;
}
fn border(out: &mut PaintInputs, pair: [u32; 2], side: usize, _: Basis) {
    out.borders[side] = Some(pair);
}
fn border_current(out: &mut PaintInputs, _: [u32; 2], side: usize, _: Basis) {
    out.borders[side] = None;
    out.roles[side + 1] = 0;
}
fn colour_role(out: &mut PaintInputs, data: [u32; 2], slot: usize, _: Basis) {
    out.roles[slot] = data[0] as u8;
}
fn object_fit(out: &mut PaintInputs, data: [u32; 2], _: usize, _: Basis) {
    out.object_fit = data[0];
}
fn tint_pair(out: &mut PaintInputs, pair: [u32; 2], _: usize, _: Basis) {
    out.tint = Some(Tint::Pair(pair));
}
fn corner_points(out: &mut PaintInputs, bits: [u32; 2], i: usize, _: Basis) {
    out.corners[i] = [f32::from_bits(bits[0]); 2];
}
fn corner_em(out: &mut PaintInputs, bits: [u32; 2], i: usize, basis: Basis) {
    let font = basis.row.layout.map_or(16., |l| l.text.size(l.font_size));
    out.corners[i] = [font * f32::from_bits(bits[0]); 2];
}
fn corner_percent(out: &mut PaintInputs, bits: [u32; 2], i: usize, basis: Basis) {
    out.corners[i] = basis.size.map(|v| {
        (f64::from(v) * f64::from(f32::from_bits(bits[0])) / 100.).min(f64::from(f32::MAX)) as f32
    });
}
impl PaintOp {
    pub fn background(pair: [u32; 2]) -> Self {
        Self {
            field: PaintField::Background,
            value: PaintValue::Pair(pair),
            apply: background,
        }
    }
    pub fn border(side: usize, pair: [u32; 2]) -> Self {
        Self {
            field: PaintField::Border(side),
            value: PaintValue::Pair(pair),
            apply: border,
        }
    }
    pub fn border_current(side: usize) -> Self {
        Self {
            field: PaintField::Border(side),
            value: PaintValue::Current,
            apply: border_current,
        }
    }
    pub fn role(field: PaintField, role: u8) -> Self {
        Self {
            field,
            value: PaintValue::Role(role),
            apply: colour_role,
        }
    }
    pub fn tint(tint: Tint) -> Self {
        let (value, apply): (PaintValue, Apply) = match tint {
            Tint::Current => (PaintValue::Current, |p, _, _, _| {
                p.tint = Some(Tint::Current)
            }),
            Tint::Pair(pair) => (PaintValue::Pair(pair), tint_pair),
            Tint::Role(role) => (PaintValue::Role(role), |p, v, _, _| {
                p.tint = Some(Tint::Role(v[0] as u8))
            }),
        };
        Self {
            field: PaintField::Tint,
            value,
            apply,
        }
    }
    pub fn fit(value: u32) -> Self {
        Self {
            field: PaintField::ObjectFit,
            value: PaintValue::Fit(value),
            apply: object_fit,
        }
    }
    pub fn points(corner: usize, n: u32) -> Self {
        Self {
            field: PaintField::Corner(corner),
            value: PaintValue::Points(n),
            apply: corner_points,
        }
    }
    pub fn em(corner: usize, n: u32) -> Self {
        Self {
            field: PaintField::Corner(corner),
            value: PaintValue::Em(n),
            apply: corner_em,
        }
    }
    pub fn percent(corner: usize, n: u32) -> Self {
        Self {
            field: PaintField::Corner(corner),
            value: PaintValue::Percent(n),
            apply: corner_percent,
        }
    }
}

enum Op {
    Scalar(Scalar),
    Shadows(ShadowList),
    Empty,
}
struct Scalar {
    apply: Apply,
    index: usize,
    value: [u32; 2],
}

enum Source {
    Fixed(Op),
    Choice(u16, Vec<Op>),
}

impl Op {
    fn from(declaration: Declaration) -> Option<Self> {
        match declaration {
            Declaration::Paint(op) => {
                let mut index = match op.field {
                    PaintField::Background | PaintField::ObjectFit | PaintField::Tint => 0,
                    PaintField::Border(i) | PaintField::Corner(i) if i < 4 => i,
                    _ => return None,
                };
                let value = match op.value {
                    PaintValue::Current => [0; 2],
                    PaintValue::Pair(pair) => pair,
                    PaintValue::Role(id) => {
                        index += usize::from(matches!(op.field, PaintField::Border(_)));
                        [id.into(), 0]
                    }
                    PaintValue::Fit(n)
                    | PaintValue::Em(n)
                    | PaintValue::Points(n)
                    | PaintValue::Percent(n) => [n, 0],
                };
                Some(Self::Scalar(Scalar {
                    apply: op.apply,
                    index,
                    value,
                }))
            }
            Declaration::Shadows(s) => Some(Self::Shadows(s)),
            Declaration::EmptyShadow => Some(Self::Empty),
            Declaration::PlaceholderColour(pair) => Some(Self::Scalar(Scalar {
                apply: |out, pair, _, _| out.placeholder = Some(pair),
                index: 0,
                value: pair,
            })),
            _ => None,
        }
    }
}

pub struct PaintRows {
    /// A clear bit proves that the declaration has no paint. Collisions use the map.
    declarations: u64,
    entries: BTreeMap<u32, Box<[Source]>>,
    choices: BTreeMap<(u32, u16), Choices>,
    read: for<'a> fn(
        &'a PaintRows,
        u32,
        &exact_core::scene_delta::TextNode,
        [f32; 2],
        &TableWork,
    ) -> Option<PaintInputs<'a>>,
}
impl PaintRows {
    /// Look up the compiled choice index for a computed paint binding on a repeated node.
    pub fn choice_index(
        &self,
        declaration: u32,
        field: u16,
        value: &exact_plan::Value,
    ) -> Option<u32> {
        let map = self.choices.get(&(declaration, field))?;
        match value {
            exact_plan::Value::Number(n) => map.numbers.get(&n.to_bits()).copied(),
            s => s.as_str().and_then(|s| map.strings.get(s).copied()),
        }
    }
}

pub struct PaintUnit {
    pub prepare: fn(&Plan, StyleLink) -> Option<PaintRows>,
    pub(crate) bind: Option<crate::computed::Bind>,
}
pub const FIXED: PaintUnit = fixed_with::<0>();
pub const BOUND: PaintUnit = bound_with::<0>();
/// [`FIXED`] for a plan that declares the rows with no unit `ROWS` names
/// ([`crate::unread_rows`]): the walk passes each by.
pub const fn fixed_with<const ROWS: u16>() -> PaintUnit {
    PaintUnit {
        prepare: prepare::<false, ROWS>,
        bind: None,
    }
}
/// [`BOUND`] for a plan that declares the rows with no unit `ROWS` names.
pub const fn bound_with<const ROWS: u16>() -> PaintUnit {
    PaintUnit {
        prepare: prepare::<true, ROWS>,
        bind: Some(bind),
    }
}

fn declaration_bit(id: u32) -> u64 {
    1 << (id % u64::BITS)
}

fn read<'a, const BOUND: bool>(
    rows: &'a PaintRows,
    declaration: u32,
    row: &exact_core::scene_delta::TextNode,
    size: [f32; 2],
    work: &TableWork,
) -> Option<PaintInputs<'a>> {
    if rows.declarations & declaration_bit(declaration) == 0 {
        return None;
    }
    work.count(|c| c.entries_compared += 1);
    let entries = rows.entries.get(&declaration)?;
    let mut out = PaintInputs::default();
    for source in entries {
        work.count(|c| c.entries_compared += 1);
        let op = match source {
            Source::Fixed(op) => op,
            Source::Choice(key, choices) if BOUND => {
                let Some(op) = row
                    .properties
                    .style_choice(*key)
                    .and_then(|i| choices.get(i as usize))
                else {
                    continue;
                };
                op
            }
            Source::Choice(..) => unreachable!("fixed paint contains only literals"),
        };
        match op {
            Op::Scalar(op) => (op.apply)(&mut out, op.value, op.index, Basis { size, row }),
            Op::Shadows(s) => (s.read)(s, &mut out),
            Op::Empty => {}
        }
    }
    Some(out)
}

#[derive(Default)]
struct Choices {
    numbers: BTreeMap<u64, u32>,
    strings: BTreeMap<String, u32>,
}
impl crate::BoundStyle for Choices {
    fn publish(
        &self,
        turn: &mut exact_core::Turn<'_>,
        site: exact_core::SlotId,
        field: exact_core::scene_delta::Field,
        value: &exact_plan::Value,
        _: &mut Vec<String>,
        _: u32,
    ) -> Result<(), exact_core::CoreFault> {
        let exact_core::scene_delta::Field::HostStyle(field) = field else {
            return Err(exact_core::CoreFault::InvalidPlan);
        };
        let index = match value {
            exact_plan::Value::Number(n) => self.numbers.get(&n.to_bits()),
            s => s.as_str().and_then(|s| self.strings.get(s)),
        }
        .ok_or(exact_core::CoreFault::InvalidPlan)?;
        turn.set_style_choice(site, field, *index)
    }
}
fn choices(p: &Plan, b: &exact_plan::BindingsRow, parse: StyleLink) -> Option<(Choices, Vec<Op>)> {
    let mut keys = Choices::default();
    let mut declarations = Vec::new();
    for (v, d) in crate::guarded_forms::<{ crate::GUARD_CALLS }>(p, b, parse)? {
        if !matches!(
            d,
            Declaration::Paint(_) | Declaration::Shadows(_) | Declaration::EmptyShadow
        ) {
            return None;
        }
        // Equivalent input spellings select the same published row.
        let i = declarations
            .iter()
            .position(|op| op == &d)
            .unwrap_or_else(|| {
                declarations.push(d);
                declarations.len() - 1
            });
        let i = u32::try_from(i).ok()?;
        match v {
            exact_plan::Value::Number(n) => {
                keys.numbers.insert(n.to_bits(), i);
            }
            s => {
                keys.strings.insert(s.as_str()?.to_owned(), i);
            }
        }
    }
    Some((
        keys,
        declarations
            .into_iter()
            .map(Op::from)
            .collect::<Option<_>>()?,
    ))
}
fn bind(
    p: &Plan,
    b: &exact_plan::BindingsRow,
    parse: StyleLink,
) -> Option<Box<dyn crate::BoundStyle>> {
    Some(Box::new(choices(p, b, parse)?.0))
}

/// Each declaration has one winning operand per physical field. Repeated mounts share
/// the constants. A bound row holds its selected alternative in the committed reader.
/// `ROWS` are the rows with no unit the plan may declare, the bits of
/// [`crate::UNREAD_ROWS`] its product selects.
fn prepare<const BOUND: bool, const ROWS: u16>(p: &Plan, parse: StyleLink) -> Option<PaintRows> {
    let mut rows = BTreeMap::new();
    let mut choice_maps = BTreeMap::new();
    for (i, node) in p.nodes.iter().enumerate() {
        let mut winners = BTreeMap::new();
        for id in node.bindings.iter() {
            let b = p.binding(id);
            // The table says which rows are read: one with no unit has no literal made
            // of it, and no parser is asked about it.
            if b.kind != BindingKind::Style || crate::support::unread_style::<ROWS>(b.id) {
                continue;
            }
            let source = if let Some(v) = crate::literal_value(p, &b) {
                parse(p, &b, &v).and_then(Op::from).map(Source::Fixed)
            } else if BOUND {
                choices(p, &b, parse).map(|(keys, ops)| {
                    choice_maps.insert((i as u32, b.id), keys);
                    Source::Choice(b.id, ops)
                })
            } else {
                None
            };
            if let Some(source) = source {
                winners.insert(b.id, source);
            }
        }
        winners.retain(|_, s| !matches!(s, Source::Fixed(Op::Empty)));
        if !winners.is_empty() {
            rows.insert(i as u32, winners.into_values().collect());
        }
    }
    (!rows.is_empty()).then(|| PaintRows {
        declarations: rows.keys().fold(0, |bits, &id| bits | declaration_bit(id)),
        entries: rows,
        choices: choice_maps,
        read: read::<BOUND>,
    })
}

/// The core and the fixed operands shared by its mounted rows. A snapshot holds its
/// own bound choices, so reading it can never observe a later edit's operand.
pub struct Reader<'a> {
    pub(crate) list_generations: Option<&'a alloc::collections::BTreeMap<exact_core::SlotId, u32>>,
    pub(crate) core: &'a exact_core::CoreSession,
    pub(crate) paint: Option<&'a PaintRows>,
}
impl core::ops::Deref for Reader<'_> {
    type Target = exact_core::CoreSession;
    fn deref(&self) -> &Self::Target {
        self.core
    }
}
impl<'a> Reader<'a> {
    pub fn list_generation(&self, id: exact_core::SlotId) -> Option<u32> {
        self.list_generations?.get(&id).copied()
    }
    pub fn paint(
        &self,
        declaration: u32,
        row: &exact_core::scene_delta::TextNode,
        size: [f32; 2],
    ) -> Option<PaintInputs<'a>> {
        let paint = self.paint?;
        (paint.read)(paint, declaration, row, size, self.core.table_work())
    }
}
