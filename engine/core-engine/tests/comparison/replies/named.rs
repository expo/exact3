//! The named differences (LLP 1190 C10): a row of `engine/core-plan/tests/awaited.tsv` that
//! a turn of the comparison may show on the plans recorded for it, with the witness each
//! such turn is held to. A witness computes what each engine must answer, the core by its
//! arithmetic or its rule and the current engine by its own, from what the two scenes hold
//! besides, and requires each engine's answer to be the one computed. Nothing else of the
//! turn is taken out of its comparison.
use super::super::classify::Observation;
use super::super::coordinate::UNIT;
use super::super::scene::Place;
use super::summed::{children, measured, number};
use std::collections::BTreeMap;

/// A column's running sum, in binary32 in the current engine and in layout units in the
/// core, as the pinned browser's is.
///
/// The current engine's flex solver adds each child's size to a binary32 offset
/// (`vendor/taffy/src/compute/flexbox.rs`, `calculate_flex_item`), its kernel adds that
/// offset to the column's own place in the window in binary32
/// (`kernel/src/layout/publication.rs`), and its scene publishes the difference of the two
/// places (`scene/src/walk.rs`).
///
/// The pinned browser places each child of a column at the integer sum, in sixty-fourths
/// of a point, of the sizes before it (LLP 1186 E1 and section 1.1). Its recorded frames
/// are whole numbers of that unit: in `layout/corpus/data/drawn-flex.jsonl.gz` each child
/// of the 220 start-aligned single-line columns stands at that sum, and in
/// `drawn-flex-edges.jsonl.gz` each child of 1,187 rows does, 456 of them with an offset
/// that binary32 cannot hold.
pub(crate) const DRIFT: &str = "layout.difference.summed-column-drift";

/// A tab boundary adds two widths, each within one layout unit across the engines.
pub(crate) const WIDTHS: &str = "layout.difference.summed-tab-widths";

/// The kind of a comparison's entry that holds a named difference. One of another kind,
/// `COLUMN`, stands with it: a coordinate of the same column, held by the same arithmetic,
/// that its texts sum to as any summed coordinate's do.
pub(crate) const NAMED: &str = "named";
pub(super) const COLUMN: &str = "named column";

/// A column whose rows are the rows of one list and whose every row stands, in each
/// engine, where that engine's own arithmetic puts it.
pub(super) struct Column {
    rows: BTreeMap<u32, Row>,
}

/// One row's place in such a column.
#[derive(Clone, Debug)]
pub(super) struct Row {
    pub place: Place,
    /// How many rows stand above it.
    pub above: usize,
    /// Its two coordinates, the core's and the current engine's.
    pub values: [f64; 2],
    /// Whether its coordinate is past what its texts sum to, as the summed class reads it.
    pub drifts: bool,
}

impl Row {
    /// The kind of the comparison's entry that holds it.
    pub fn kind(&self) -> &'static str {
        if self.drifts {
            NAMED
        } else {
            COLUMN
        }
    }

    pub fn detail(&self) -> String {
        let [core, current] = self.values;
        let (above, place) = (self.above, &self.place);
        let drift = if self.drifts {
            "drifts"
        } else {
            "stands in a column that drifts"
        };
        format!("{DRIFT}: the row at {place} {drift} under {above} rows (core {core:?}, current {current:?})")
    }
}

impl Column {
    /// Read a column of two scenes, its rows in order.
    ///
    /// The rows are the rows of one list: each is placed once, at the same place by both
    /// engines, and the places are one site's in different rows of one parent. Each holds
    /// measured texts and nothing else. The first stands alike in both scenes. Every other
    /// value is computed from the current engine's heights of the texts alone:
    ///
    /// - a text is, in the core, its height there brought to the nearest unit;
    /// - a row is as tall as its texts sum to, in the core in whole units, which are exact,
    ///   and in the current engine in binary32, one text at a time;
    /// - a row stands where the rows above it sum to, by the same two sums, one row at a
    ///   time. The current engine adds its sum to the column's own place in the window,
    ///   `origin`, and publishes how far the row stands from it, each in binary32.
    pub fn read(
        core: &Observation,
        interim: &Observation,
        rows: &[u32],
        origin: f32,
    ) -> Result<Self, String> {
        let place = |o: &Observation, row: &u32| match o.places.get(row).map(Vec::as_slice) {
            Some([place]) => Ok(place.clone()),
            stated => Err(format!("row node {row} is placed at {stated:?}")),
        };
        let value = |o: &Observation, row: u32, field: &str| {
            number(&o.scene, row, field).ok_or_else(|| format!("row node {row} has no {field}"))
        };
        let (mut read, mut keys) = (BTreeMap::new(), std::collections::BTreeSet::new());
        let (mut sum, mut running) = (0f64, 0f32);
        let mut list: Option<(u32, Vec<String>)> = None;
        for (above, &row) in rows.iter().enumerate() {
            let at = place(core, &row)?;
            if at != place(interim, &row)? {
                return Err(format!("row node {row} is at two places"));
            }
            let (key, outer) = (at.keys.split_last()).ok_or("a child that is no row")?;
            let own = (at.site, outer.to_vec());
            if *list.get_or_insert_with(|| own.clone()) != own || !keys.insert(key.clone()) {
                return Err(format!("{at} is no row of the column's list"));
            }
            let values = [value(core, row, "y")?, value(interim, row, "y")?];
            if above == 0 {
                if values[0].to_bits() != values[1].to_bits() {
                    return Err(format!("the first row stands at {values:?}"));
                }
                (sum, running) = (values[0], values[1] as f32);
            }
            let computed = [sum, f64::from((origin + running) - origin)];
            if values != computed {
                return Err(format!(
                    "row node {row} under {above} rows: core {:?} and current {:?}, computed {:?} and {:?}",
                    values[0], values[1], computed[0], computed[1]
                ));
            }
            let mut tall = (0f64, 0f32);
            for text in children(&core.scene, row) {
                if !measured(&core.scene, text) {
                    return Err(format!(
                        "row node {row} holds node {text}, which is no text"
                    ));
                }
                let (ours, theirs) = (
                    value(core, text, "height")?,
                    value(interim, text, "height")?,
                );
                let rounded = (theirs / UNIT).round() * UNIT;
                if ours != rounded {
                    return Err(format!(
                        "text node {text} is {ours:?} tall in the core, computed {rounded:?}"
                    ));
                }
                tall = (tall.0 + rounded, tall.1 + theirs as f32);
            }
            let heights = [value(core, row, "height")?, value(interim, row, "height")?];
            if heights != [tall.0, f64::from(tall.1)] {
                return Err(format!(
                    "row node {row} is {heights:?} tall, computed {tall:?}"
                ));
            }
            (sum, running) = (sum + tall.0, running + tall.1);
            read.insert(
                row,
                Row {
                    place: at,
                    above,
                    values,
                    drifts: false,
                },
            );
        }
        Ok(Self { rows: read })
    }

    /// A row of the column, whose coordinate is past what its texts sum to or is not.
    pub fn row(&self, node: u32, drifts: bool) -> Row {
        Row {
            drifts,
            ..self.rows[&node].clone()
        }
    }
}
