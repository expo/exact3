//! The one comparison of a scroll size. It gives two separate verdicts
//! (`layout/parity/AWAITED.md`, Scroll sizes). An extent is a count of
//! layout units of 1/64 px, and the browser's getter of a count is
//! `getter`. The scroll verdict compares the engine's getter with the
//! recorded getter as integers, or, for a recording that is its own whole
//! extent, the engine's count with the recorded one. The field verdict is
//! main's protected-field agreement in the recording's own unit, and only
//! that verdict keeps a field. Neither verdict stands in for the other.
use std::cmp::Ordering;

/// Layout units in a pixel.
pub const UNIT: i64 = 64;

/// What the pinned browser's `scrollWidth` and `scrollHeight` report for an
/// extent of `count` layout units: the nearest whole pixel, a half going up,
/// wherever the box is (`scroll-getter-controls.tsv`).
pub fn getter(count: i64) -> i64 {
    (count + UNIT / 2).div_euclid(UNIT)
}

/// The layout units in `px`, when `px` lies on the layout grid within a
/// layout unit's range.
pub fn units(px: f64) -> Option<i64> {
    // Scaling by a power of two is exact.
    let scaled = px * UNIT as f64;
    (scaled.fract() == 0. && (f64::from(i32::MIN)..=f64::from(i32::MAX)).contains(&scaled))
        .then_some(scaled as i64)
}

/// The layout units of an engine extent, which lies on the layout grid
/// however large it is. Binary64 holds any count a fragment sum reaches
/// exactly; `beyond_range` states one a layout unit cannot hold.
pub fn count(px: f64) -> i64 {
    let scaled = px * UNIT as f64;
    assert!(
        scaled.fract() == 0. && scaled.abs() < 2f64.powi(53),
        "an engine extent is on the grid"
    );
    scaled as i64
}

/// A fragmented box's extents in layout units: as wide as its widest
/// fragment and as tall as its fragments together, each addition checked in
/// a 64-bit integer.
pub fn fragments(extents: impl IntoIterator<Item = [f64; 2]>) -> [i64; 2] {
    extents.into_iter().fold([0, 0], |[width, height], extent| {
        let [w, h] = extent.map(count);
        let height = height
            .checked_add(h)
            .expect("a sum of fragments within 64 bits");
        [width.max(w), height]
    })
}

/// The difference an extent of `count` layout units states, before any
/// comparison, when it lies beyond a layout unit's range, which `judge`
/// does not take.
pub fn beyond_range(count: i64) -> Option<String> {
    i32::try_from(count)
        .is_err()
        .then(|| format!("{count} layout units, beyond a layout unit's range"))
}

/// A recorded scroll size.
#[derive(Clone, Copy, Debug)]
pub enum Recorded {
    /// A whole pixel that a browser's getter reported, with no finer extent.
    Getter(i64),
    /// An extent the recording carries, in pixels as it holds them.
    Extent(f64),
    /// A whole pixel that is the recording's extent itself: a fixture drawn
    /// in whole pixels, which records nothing finer.
    Whole(i64),
}

/// The scroll verdict: the engine's getter against the recorded getter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scroll {
    Agrees,
    /// The engine's getter is below (`Less`) or above (`Greater`) the
    /// recorded getter; against a whole recording, the engine's count of
    /// layout units against the recorded integer's.
    Differs(Ordering),
    /// The recording lies between two layout units that read differently,
    /// the engine reads as one of them, and no browser reading of either is
    /// given.
    Unread,
}

/// The protected-field verdict, in the recording's own unit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    /// Equal in the recording's unit: the whole pixel of a getter reading,
    /// binary32 for an extent.
    Exact,
    /// The layout unit nearest an extent off the layout grid.
    Unit,
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Verdicts {
    pub scroll: Scroll,
    pub field: Field,
}

/// Each place outside this module that classes or compares a scroll
/// extent. `judge` requires its caller's, so a new place needs a new
/// variant, and the suite's table holds each variant to the one file and
/// function that passes it
/// (`every_place_that_compares_a_scroll_extent_is_named`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Site {
    EngineExtent,
    ColumnGetter,
    FixtureGetter,
    FixtureSource,
    DepartureGetter,
    ExactEnd,
    ExtentEdge,
    OffsetEnd,
    WordEnd,
    PriorExtent,
    SupersededField,
    RedrawnGetter,
    ParagraphExtent,
    ClientPort,
    AnonymousEnd,
}

/// Both verdicts for an engine extent of `extent` layout units against
/// `recorded`. `browser` is the pinned browser's getter for the recording's
/// own document, consulted only when the recording does not fix its getter.
/// `site` names the caller; it changes no verdict.
pub fn judge(site: Site, recorded: Recorded, extent: i64, browser: Option<i64>) -> Verdicts {
    let _ = site;
    verdicts(recorded, extent, browser)
}

fn verdicts(recorded: Recorded, extent: i64, browser: Option<i64>) -> Verdicts {
    let engine = getter(extent);
    let decide = |recorded: i64| match engine.cmp(&recorded) {
        Ordering::Equal => Scroll::Agrees,
        order => Scroll::Differs(order),
    };
    let field = |px: f64| {
        let value = extent as f64 / UNIT as f64;
        if value as f32 == px as f32 {
            Field::Exact
        } else if super::ComparisonRule::recording_unit(value, px) {
            Field::Unit
        } else {
            Field::None
        }
    };
    match recorded {
        Recorded::Whole(pixel) => Verdicts {
            scroll: match extent.cmp(&(pixel * UNIT)) {
                Ordering::Equal => Scroll::Agrees,
                order => Scroll::Differs(order),
            },
            field: field(pixel as f64),
        },
        Recorded::Getter(pixel) => Verdicts {
            scroll: decide(pixel),
            field: if engine == pixel {
                Field::Exact
            } else {
                Field::None
            },
        },
        Recorded::Extent(px) => {
            assert!(!px.is_nan(), "a recorded extent is a number");
            // Beyond 2^40 units every getter lies outside a layout unit's.
            let scaled = (px * UNIT as f64).clamp(-(2f64.powi(40)), 2f64.powi(40));
            let below = scaled.floor() as i64;
            let scroll = if scaled.fract() == 0. {
                decide(getter(below))
            } else {
                // Whatever the browser makes of an extent between two layout
                // units, it holds one of them. Where both read alike, or the
                // engine reads neither, the lower decides.
                let (low, high) = (getter(below), getter(below + 1));
                if low == high || (engine != low && engine != high) {
                    decide(low)
                } else {
                    match browser {
                        Some(read) if read == low || read == high => decide(read),
                        _ => Scroll::Unread,
                    }
                }
            };
            Verdicts {
                scroll,
                field: field(px),
            }
        }
    }
}

#[cfg(test)]
#[path = "scroll_size_checks.rs"]
mod checks;
