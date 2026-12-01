//! Exact and recording-unit agreements in source fields. Each turn keeps one mask per box and
//! record index. Repeated turns share the preceding observation.
use super::scroll_size::{self, Scroll, Verdicts};
use super::{ComparisonRule, Outcome};
use std::collections::BTreeMap;
use std::fmt::Write;

// Discriminants are the bit indices stored in the ledger.
macro_rules! fields {
    ($($field:ident => $name:literal),+ $(,)?) => {
        #[derive(Clone, Copy, PartialEq, Eq)]
        pub enum Field { $($field),+ }
        const ALL: &[Field] = &[$(Field::$field),+];
        const NAMES: &[&str] = &[$($name),+];
    };
}

fields! {
    X => "x",
    Y => "y",
    Width => "width",
    Height => "height",
    ContentWidth => "content-width",
    ContentHeight => "content-height",
    ScrollportX => "scrollport x",
    ScrollportY => "scrollport y",
    ScrollportWidth => "scrollport width",
    ScrollportHeight => "scrollport height",
    OverflowX => "overflow x",
    OverflowY => "overflow y",
    ItemX => "item x",
    ItemY => "item y",
    ItemWidth => "item width",
    ItemHeight => "item height",
    Frame => "frame",
    FirstLineY => "line y",
    LineX => "line-x",
    LineY => "line-y",
    LineCount => "line count",
    ScrollCount => "scroll count",
    RectangleCount => "rectangle count",
    HostWidth => "host width",
    HostHeight => "host height",
    StickyScroller => "sticky scroller",
    HitStack => "hit stack",
    BrowserX => "browser x",
    BrowserY => "browser y",
    BrowserWidth => "browser width",
    BrowserHeight => "browser height",
    BrowserFrameCount => "browser frame count",
    ScrollWidth => "scroll width",
    ScrollHeight => "scroll height",
    BrowserScrollPresence => "browser scroll presence",
    DerivedX => "derived x",
    DerivedY => "derived y",
    DerivedWidth => "derived width",
    DerivedHeight => "derived height",
    DerivedFrame => "derived frame",
}

// The low half records binary32 equality. The same index in the high half
// records the nearest layout unit to an off-grid recording.
const UNIT_SHIFT: u32 = u64::BITS;
const _: () = assert!(NAMES.len() <= UNIT_SHIFT as usize);

#[test]
fn the_ledger_field_order_is_append_only() {
    // Append a prefix digest when adding fields so earlier indices stay pinned.
    let prefixes = [(40, 0xae990654fd34a04b)];
    for (count, digest) in prefixes {
        assert_eq!(
            super::departures::digest(&NAMES[..count].join("\n")),
            digest
        );
    }
    assert_eq!(prefixes.last().unwrap().0, NAMES.len());
}

impl Field {
    pub(super) fn named(name: &str) -> Option<Self> {
        ALL.iter().copied().find(|f| f.name() == name)
    }

    pub fn name(self) -> &'static str {
        NAMES[self as usize]
    }

    fn mask(self) -> u128 {
        1 << self as usize
    }
}

impl std::fmt::Display for Field {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str(self.name())
    }
}

use Field::*;
pub const EDGES: [Field; 6] = [X, Y, Width, Height, ContentWidth, ContentHeight];
pub const PORT: [Field; 6] = [
    ScrollportX,
    ScrollportY,
    ScrollportWidth,
    ScrollportHeight,
    OverflowX,
    OverflowY,
];
pub const ITEM: [Field; 4] = [ItemX, ItemY, ItemWidth, ItemHeight];
pub const BROWSER_RECT: [Field; 4] = [BrowserX, BrowserY, BrowserWidth, BrowserHeight];
pub const DERIVED_RECT: [Field; 4] = [DerivedX, DerivedY, DerivedWidth, DerivedHeight];

#[derive(Default, PartialEq, Eq)]
pub struct Fields(BTreeMap<(u32, usize), u128>);

impl Fields {
    pub fn keep(&mut self, id: u32, index: usize, field: Field) {
        *self.0.entry((id, index)).or_default() |= field.mask();
    }

    fn keep_unit(&mut self, id: u32, index: usize, field: Field) {
        *self.0.entry((id, index)).or_default() |= field.mask() << UNIT_SHIFT;
    }

    pub(super) fn protected(&self, id: u32, index: usize, field: Field) -> bool {
        self.0
            .get(&(id, index))
            .is_some_and(|mask| mask & (field.mask() | (field.mask() << UNIT_SHIFT)) != 0)
    }

    pub fn contains(&self, id: u32, index: usize, field: &str) -> bool {
        NAMES
            .iter()
            .position(|&name| name == field)
            .is_some_and(|bit| {
                self.0
                    .get(&(id, index))
                    .is_some_and(|mask| mask & (1 << bit) != 0)
            })
    }

    pub(super) fn lost_to(&self, current: &Fields) -> Vec<(u32, usize, &'static str)> {
        let mut lost = Vec::new();
        for (&(node, record), &mask) in &self.0 {
            let got = current.0.get(&(node, record)).copied().unwrap_or_default();
            let missing = mask & !(got | (got << UNIT_SHIFT));
            for (bit, &name) in NAMES.iter().enumerate() {
                if missing & ((1u128 << bit) | (1u128 << (bit + UNIT_SHIFT as usize))) != 0 {
                    lost.push((node, record, name));
                }
            }
        }
        lost
    }

    /// A supplementary rectangle has its own identity when its source or
    /// a derived wrapper disagrees on the same coordinate.
    pub fn keep_rectangles(
        &mut self,
        other: Self,
        for_node: Option<u32>,
        frame: Field,
        edges: [Field; 4],
    ) {
        for ((id, index), mask) in other.0 {
            if for_node.is_some_and(|node| node != id) {
                continue;
            }
            for (recorded, observed) in
                std::iter::once((Frame, frame)).chain(EDGES.into_iter().zip(edges))
            {
                if mask & recorded.mask() != 0 {
                    self.keep(id, index, observed);
                }
                if mask & (recorded.mask() << UNIT_SHIFT) != 0 {
                    self.keep_unit(id, index, observed);
                }
            }
        }
    }
}

/// The ledger repeats a field mask until the next recorded turn. A sparse
/// measurement check only needs to decode the masks of its measured boxes.
pub(super) struct RecordedRuns<'a> {
    last: Option<usize>,
    runs: Vec<(usize, &'a str)>,
}

fn recorded_runs(text: &str) -> (Option<usize>, impl Iterator<Item = (usize, &str)>) {
    let (body, last) = text.rsplit_once('@').map_or((text, None), |(runs, end)| {
        (runs, Some(end.parse().unwrap()))
    });
    let runs = body.split('|').filter(|r| !r.is_empty()).map(|r| {
        let (turn, fields) = r.split_once(',').unwrap_or((r, ""));
        (turn.parse().unwrap(), fields)
    });
    (last, runs)
}

impl<'a> RecordedRuns<'a> {
    pub(super) fn read(text: &'a str) -> Self {
        let (last, runs) = recorded_runs(text);
        Self {
            last,
            runs: runs.collect(),
        }
    }

    pub(super) fn protects(&self, turn: usize, id: u32, record: usize, field: Field) -> bool {
        let Some(at) = self
            .runs
            .partition_point(|(start, _)| *start <= turn)
            .checked_sub(1)
        else {
            return false;
        };
        if self.last.is_some_and(|last| turn > last) {
            return false;
        }
        let key = if record == 0 {
            id.to_string()
        } else {
            format!("{id}.{record}")
        };
        self.runs[at]
            .1
            .split(',')
            .filter_map(|s| s.split_once('='))
            .find(|(k, _)| *k == key)
            .is_some_and(|(_, mask)| {
                let mask = u128::from_str_radix(mask, 16).unwrap();
                mask & (field.mask() | (field.mask() << UNIT_SHIFT)) != 0
            })
    }
}

#[derive(Default)]
pub struct Turns {
    changes: Vec<(usize, Fields)>,
    last: Option<usize>,
}

impl Turns {
    pub fn push(&mut self, turn: usize, fields: Fields) {
        self.last = Some(turn);
        if self.changes.last().is_none_or(|(_, last)| *last != fields) {
            self.changes.push((turn, fields));
        }
    }

    pub fn encode(&self) -> String {
        let mut text = String::new();
        for (turn, fields) in &self.changes {
            if !text.is_empty() {
                text.push('|');
            }
            write!(text, "{turn}").unwrap();
            for (&(id, index), mask) in &fields.0 {
                write!(text, ",{id}").unwrap();
                if index > 0 {
                    write!(text, ".{index}").unwrap();
                }
                write!(text, "={mask:x}").unwrap();
            }
        }
        if let Some(last) = self.last {
            write!(text, "@{last}").unwrap();
        }
        text
    }

    pub(super) fn decode(text: &str) -> Self {
        let (last, runs) = recorded_runs(text);
        Self {
            last,
            changes: runs
                .map(|(turn, nodes)| {
                    let fields = nodes
                        .split(',')
                        .filter(|s| !s.is_empty())
                        .map(|entry| {
                            let (key, mask) = entry.split_once('=').unwrap();
                            let (id, index) = key.split_once('.').unwrap_or((key, "0"));
                            (
                                (id.parse().unwrap(), index.parse().unwrap()),
                                u128::from_str_radix(mask, 16).unwrap(),
                            )
                        })
                        .collect();
                    (turn, Fields(fields))
                })
                .collect(),
        }
    }

    pub(super) fn at(&self, turn: usize) -> Option<&Fields> {
        if self.last.is_some_and(|last| turn > last) {
            return None;
        }
        self.changes
            .partition_point(|(start, _)| *start <= turn)
            .checked_sub(1)
            .map(|i| &self.changes[i].1)
    }

    pub fn losses(id: &str, old: &str, new: &str) -> Vec<String> {
        if old == new {
            return Vec::new();
        }
        let (old, new) = (Self::decode(old), Self::decode(new));
        let mut failures = Vec::new();
        // Compare both sides at every transition. A new transition inside
        // a previously repeated run can lose a field for just that turn.
        let mut turns: Vec<_> = old
            .changes
            .iter()
            .chain(&new.changes)
            .map(|(t, _)| *t)
            .collect();
        if let (Some(previous), Some(current)) = (old.last, new.last) {
            if current < previous {
                turns.push(current + 1);
            }
        }
        turns.sort_unstable();
        turns.dedup();
        for turn in turns {
            let Some(previous) = old.at(turn) else {
                continue;
            };
            let current = new.at(turn);
            for (&(node, index), old_mask) in &previous.0 {
                let kept = current
                    .and_then(|fields| fields.0.get(&(node, index)))
                    .copied()
                    .unwrap_or_default();
                // Exact agreement also satisfies a former recording-unit floor.
                let lost = old_mask & !(kept | (kept << UNIT_SHIFT));
                if lost == 0 {
                    continue;
                }
                let record = if index == 0 {
                    String::new()
                } else {
                    format!(" record {index}")
                };
                for (bit, field) in NAMES.iter().enumerate() {
                    if lost & (1 << bit) != 0 {
                        failures.push(format!("{id} turn {turn} #{node}{record} {field}"));
                    }
                    if lost & ((1u128 << bit) << UNIT_SHIFT) != 0 {
                        failures.push(format!(
                            "{id} turn {turn} #{node}{record} {field} (recording unit)"
                        ));
                    }
                }
            }
        }
        failures
    }
}

/// Keep reading after the first difference so a later exact agreement has
/// the same protection as the first field read.
pub struct Judge<'a> {
    pub fields: &'a mut Fields,
    pub difference: Option<String>,
    pub unit: Option<String>,
}

impl<'a> Judge<'a> {
    pub fn new(fields: &'a mut Fields) -> Self {
        Self {
            fields,
            difference: None,
            unit: None,
        }
    }

    pub fn captured(&mut self, id: u32, index: usize, field: Field, want: f64, got: Option<f64>) {
        let expected = scroll_size::count(want);
        if got.map(scroll_size::count) == Some(expected) {
            self.fields.keep(id, index, field);
        } else {
            self.difference.get_or_insert_with(|| {
                let value = got.map_or_else(|| "absent".into(), |v| v.to_string());
                format!("#{id} {field} expected {want} got {value}")
            });
        }
    }

    pub fn compare(
        &mut self,
        rule: ComparisonRule,
        id: u32,
        index: usize,
        field: Field,
        want: f64,
        got: Option<f64>,
    ) {
        match got {
            Some(value) if value as f32 == want as f32 => self.fields.keep(id, index, field),
            Some(value) if ComparisonRule::recording_unit(value, want) => {
                self.fields.keep_unit(id, index, field);
                if self.difference.is_none() {
                    self.unit.get_or_insert_with(|| {
                        format!("#{id} {field} expected {want} got {value}")
                    });
                }
            }
            _ => {
                self.difference.get_or_insert_with(|| match got {
                    Some(value) if rule.accepts(value, want) => format!(
                        "#{id} {field} expected {want} got {value}, within the source's tolerance"
                    ),
                    Some(value) => format!("#{id} {field} expected {want} got {value}"),
                    None => format!("#{id} {field} expected {want} got absent"),
                });
            }
        }
    }

    /// A scroll size, by its two verdicts: the scroll verdict alone decides
    /// agreement and the field verdict alone keeps the field. Returns false
    /// when the scroll verdict waits on a browser reading.
    pub fn scroll(
        &mut self,
        (id, index, field): (u32, usize, Field),
        verdicts: Verdicts,
        difference: impl FnOnce() -> String,
    ) -> bool {
        match verdicts.field {
            scroll_size::Field::Exact => self.fields.keep(id, index, field),
            scroll_size::Field::Unit => self.fields.keep_unit(id, index, field),
            scroll_size::Field::None => (),
        }
        match verdicts.scroll {
            Scroll::Agrees => {
                if verdicts.field == scroll_size::Field::Unit && self.difference.is_none() {
                    self.unit.get_or_insert_with(difference);
                }
            }
            Scroll::Unread => return false,
            _ => {
                self.difference.get_or_insert_with(difference);
            }
        }
        true
    }

    pub fn finish(self) -> Outcome {
        self.difference
            .map(Outcome::Differs)
            .or_else(|| self.unit.map(Outcome::Unit))
            .unwrap_or(Outcome::Matched)
    }
}

pub fn ledger_losses(disk: &str, contents: &str) -> Vec<String> {
    let mut lost = Vec::new();
    let proposed: std::collections::BTreeMap<_, _> = contents
        .lines()
        .filter_map(|row| Some((row.split_once('\t')?.0, row)))
        .collect();
    for row in disk.lines().filter(|row| row.contains("\tfields=")) {
        let (id, _) = row.split_once('\t').unwrap();
        match proposed.get(id) {
            Some(new) => lost.extend(row_losses(row, new)),
            None => lost.push(format!("previous field row lost: {id}")),
        }
    }
    lost
}

pub fn row_losses(old: &str, new: &str) -> Vec<String> {
    let Some((_, recorded)) = old.rsplit_once("\tfields=") else {
        return Vec::new();
    };
    let id = old.split_once('\t').unwrap().0;
    let Some((_, current)) = new.rsplit_once("\tfields=") else {
        return vec![format!("previous field row lost: {id}")];
    };
    assert_eq!(new.split_once('\t').unwrap().0, id);
    let mut lost = Turns::losses(id, recorded, current);
    lost.extend(super::superseded::continuity(old, new, recorded));
    lost
}

#[test]
fn a_field_lost_on_an_intermediate_turn_refuses_refresh() {
    let dir = std::env::temp_dir().join(format!("layout-field-floor-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("ledger.tsv");
    let recorded = "world\tdiffers\t#2 x\tfields=0,2=6\n";
    let changed = "world\tdiffers\t#2 x\tfields=0,2=6|7,2=2|8,2=6\n";
    std::fs::write(&path, recorded).unwrap();
    let lost =
        super::floor::refresh_checked(&path, |_| vec![], &[], changed, ledger_losses).unwrap_err();
    assert_eq!(lost, ["world turn 7 #2 width"]);
    assert_eq!(super::floor::live(&path), recorded);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_missing_first_or_last_turn_loses_its_fields_by_name() {
    let encoded = "3,2=4|6,2.1=40000000000000000@8";
    let sparse = RecordedRuns::read(encoded);
    let all = Turns::decode(encoded);
    for turn in 0..10 {
        for record in [0, 1] {
            for field in [Field::Width, Field::Height] {
                assert_eq!(
                    sparse.protects(turn, 2, record, field),
                    all.at(turn)
                        .is_some_and(|fields| fields.protected(2, record, field))
                );
            }
        }
    }
    assert_eq!(
        Turns::losses("world", "3,2=4@9", "4,2=4@8"),
        ["world turn 3 #2 width", "world turn 9 #2 width"]
    );
}
