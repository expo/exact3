//! Recorded differences the pinned browser attributes to the recording. A
//! generated world's first differing turn is drawn as a page: each node a
//! `div`, a `Pressable` the web host's reset `button` (`all: unset; display:
//! block; box-sizing: content-box`), an `Image` an `img` with no source (a
//! 0 × 0 replaced box without a natural size, as the recording's), and text
//! in the pinned Ahem at the node's font size with `-0.4em` letter spacing
//! and a `1.2em` line, the recording measurer's 0.6 em advance and line. The
//! page is well-formed XML; the browser parses it as such, so a button inside
//! a button stays where the turn puts it. The attribution test
//! (`attribution.rs`) writes `departures.tsv` from the pinned browser. A
//! row of `departures.tsv` names such a page by digest, the first difference
//! it was captured for and the browser's value of that field; the ledger
//! counts the case as `departs` only while its first difference and page are
//! those, and the browser's value is the solver's.
use super::{Case, Digest, Outcome};
use std::collections::BTreeMap;
use std::fmt::Write;

/// Project just the line-clamp CSS row matching the web host. Display and overflow
/// decide whether it can be emitted and retain their own declaration positions.
pub(super) fn web_limit(css: &str, value: &str) -> String {
    use exact_kernel_style::{Display, Overflow, StyleId, StyleProps, StyleValue};
    let mut row = StyleProps::default();
    for (name, val) in css.split(';').filter_map(|decl| decl.split_once(':')) {
        let ids: &[StyleId] = match name {
            "display" => &[StyleId::Display],
            "overflow" => &[StyleId::OverflowX, StyleId::OverflowY],
            "overflow-x" => &[StyleId::OverflowX],
            "overflow-y" => &[StyleId::OverflowY],
            _ => continue,
        };
        for &id in ids {
            row.set_dynamic(id, &StyleValue::Text(val.into())).unwrap();
        }
    }
    row.set_dynamic(
        StyleId::LineClamp,
        &StyleValue::Number(value.parse().unwrap()),
    )
    .unwrap();
    if row.line_clamp == 0
        || row.display != Display::Block
        || matches!(row.overflow_x, Overflow::Scroll | Overflow::Auto)
        || matches!(row.overflow_y, Overflow::Scroll | Overflow::Auto)
    {
        String::new()
    } else {
        format!(
            "display:-webkit-box;-webkit-box-orient:vertical;-webkit-line-clamp:{};overflow:hidden;",
            row.line_clamp
        )
    }
}

/// The authored root is the page body's only child. The browser viewport
/// supplies the offer. Margins place an in-flow root, its insets are
/// ignored, and a static root contains its absolute descendants.
pub fn page(case: &Case) -> String {
    page_with(case, true)
}

/// The page, with or without the static root made relative (a seed of the
/// document checks draws it without).
pub fn page_with(case: &Case, relative_root: bool) -> String {
    let advance = if case.inherit_button_font {
        f64::from(case.advance)
    } else {
        0.6
    };
    page_with_advance(case, relative_root, advance)
}

pub(super) fn page_with_advance(case: &Case, relative_root: bool, advance: f64) -> String {
    let mut children: BTreeMap<Option<u32>, Vec<usize>> = BTreeMap::new();
    for (at, node) in case.nodes.iter().enumerate() {
        children.entry(node.parent).or_default().push(at);
    }
    let [width, height] = case.offer.map(|axis| match axis {
        exact_layout::Available::Definite(value) => value.to_f64(),
        _ => panic!("a generated document needs a definite offer"),
    });
    let document = format!(
        r#" xmlns="http://www.w3.org/1999/xhtml" data-width="{width}" data-height="{height}""#
    );
    // The seed gives a static root a positioned outer container.
    let mut out = if relative_root {
        String::new()
    } else {
        format!(
            r#"<div{document} style="position:relative;width:{width}px;height:{height}px;display:flow-root">"#
        )
    };
    let root = children.get(&None).and_then(|roots| roots.first()).copied();
    // An explicit stack: a page is drawn for any depth.
    let mut stack: Vec<(Option<usize>, f64)> = root.map(|at| (Some(at), 16.)).into_iter().collect();
    let mut closing: Vec<&str> = Vec::new();
    while let Some((entry, inherited)) = stack.pop() {
        let Some(at) = entry else {
            out.push_str(closing.pop().unwrap());
            continue;
        };
        let node = &case.nodes[at];
        let mut size = inherited;
        let mut style = String::new();
        for declaration in node.css.split(';').filter(|d| !d.is_empty()) {
            let (name, value) = declaration.split_once(':').unwrap();
            if name == "font-size" {
                size = value.trim_end_matches("px").parse().unwrap();
                continue;
            }
            let name = match name.strip_prefix("border-width-") {
                Some(side) => format!("border-{side}-width"),
                None => match name.strip_prefix("border-style-") {
                    Some(side) => format!("border-{side}-style"),
                    None => name.to_owned(),
                },
            };
            let pixels = name == "row-gap" || name == "column-gap" || name.ends_with("-width");
            let unit = if pixels && value.parse::<f64>().is_ok() {
                "px"
            } else {
                ""
            };
            write!(style, "{name}:{value}{unit};").unwrap();
        }
        let base = match node.kind.as_str() {
            "Pressable" => "all:unset;display:block;box-sizing:content-box;",
            "ScrollView" => "overflow:auto;",
            // The turn's image is a box like any other node, not an
            // inline replaced element on a line.
            "Image" => "display:block;",
            _ => "",
        };
        let font = format!(
            "font-size:{size}px;letter-spacing:{:.4}px;line-height:{:.4}px;",
            (advance - 1.) * size,
            1.2 * size
        );
        let mut style = format!("{base}scrollbar-width:none;{font}{style}");
        let position = node
            .css
            .split(';')
            .find_map(|d| d.strip_prefix("position:"))
            .unwrap_or("static");
        if relative_root && node.parent.is_none() && position != "absolute" {
            // The recording's engine places an in-flow root by its margins
            // alone: its insets move nothing (Taffy's root location).
            style.push_str("position:relative;top:auto;right:auto;bottom:auto;left:auto;");
            // The root is its own formatting context: no child's margin
            // collapses through it (the web's root element is one too).
            if declared_display(&style) == "block" {
                style.push_str("display:flow-root;");
            }
        }
        let attrs = if relative_root && node.parent.is_none() {
            document.as_str()
        } else {
            ""
        };
        let id = node.id;
        if node.kind == "Image" {
            write!(out, r#"<img{attrs} alt="" id="n{id}" style="{style}"/>"#).unwrap();
            continue;
        }
        let tag = if node.kind == "Pressable" {
            "button"
        } else {
            "div"
        };
        let text = node
            .text
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        write!(out, r#"<{tag}{attrs} id="n{id}" style="{style}">{text}"#).unwrap();
        closing.push(if tag == "button" {
            "</button>"
        } else {
            "</div>"
        });
        stack.push((None, size));
        for &child in children.get(&Some(id)).into_iter().flatten().rev() {
            stack.push((Some(child), size));
        }
    }
    if !relative_root {
        out.push_str("</div>");
    }
    out
}

/// A box's declared display, `block` when it declares none.
fn declared_display(css: &str) -> &str {
    css.split(';')
        .filter_map(|d| d.strip_prefix("display:"))
        .next_back()
        .unwrap_or("block")
}

pub fn digest(page: &str) -> u64 {
    let mut digest = Digest::new();
    digest.add(page.as_bytes());
    digest.0
}

/// How the browser reads a field: a box edge exactly, in layout units, and
/// a scroll size in whole pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reading {
    Exact,
    WholePixel(Option<f64>),
    BorderMinimum(u32),
    MinimumOffset,
}

impl Reading {
    pub fn name(self) -> String {
        match self {
            Self::Exact => "exact".into(),
            Self::BorderMinimum(getter) => format!("border-minimum@{getter}"),
            Self::MinimumOffset => "minimum-scroll-offset".into(),
            Self::WholePixel(None) => "whole-pixel@unknown".into(),
            Self::WholePixel(Some(f)) => format!("whole-pixel@{f}"),
        }
    }

    pub(super) fn parse(name: &str) -> Option<Self> {
        match name {
            "exact" => Some(Self::Exact),
            _ if name.starts_with("border-minimum@") => name
                .strip_prefix("border-minimum@")?
                .parse()
                .ok()
                .map(Self::BorderMinimum),
            "minimum-scroll-offset" => Some(Self::MinimumOffset),
            "whole-pixel@unknown" => Some(Self::WholePixel(None)),
            _ => {
                let f = name.strip_prefix("whole-pixel@")?.parse::<f64>().ok()?;
                (0.0..1.0).contains(&f).then_some(Self::WholePixel(Some(f)))
            }
        }
    }
}

/// The side a value comes from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Side {
    Solver,
    Recording,
}

/// The one rule for whether a value agrees with the browser's reading,
/// used by the attribution's comparison, its classes and the ledger's
/// departures alike. An exact reading agrees in binary32 or, for a
/// recording off the 1/64 px grid, at its nearest grid value (the
/// recording's own arithmetic, `Recording units` in the awaited record). A
/// DOM scroll-size getter rounds the extent itself, a half going up.
pub fn reads(browser: f64, value: f64, reading: Reading, side: Side) -> bool {
    match reading {
        Reading::Exact => {
            browser as f32 == value as f32
                || (side == Side::Recording
                    && super::ComparisonRule::recording_unit(browser, value))
        }
        Reading::BorderMinimum(getter) => {
            getter_reads(i64::from(getter), value, side)
                && (value >= browser
                    || (side == Side::Recording
                        && super::ComparisonRule::recording_unit(browser, value)))
        }
        Reading::MinimumOffset => value.trunc() == browser,
        Reading::WholePixel(_) => {
            value >= 0. && browser.fract() == 0. && getter_reads(browser as i64, value, side)
        }
    }
}

/// `reads` for a scroll size. An exact reading of one is the browser's
/// extent at a scroll end, which is a scroll size: a value reads it when
/// the one comparison gives both the field verdict and the scroll verdict.
/// A recorded value is read with the end's own getter, the browser's reading
/// of the recording's document.
pub fn reads_extent(browser: f64, value: f64, reading: Reading, side: Side) -> bool {
    use super::scroll_size::{getter, judge, units, Field, Recorded, Scroll, Site};
    if reading != Reading::Exact {
        return reads(browser, value, reading, side);
    }
    let Some(end) = units(browser) else {
        return false;
    };
    let (recorded, extent, read) = match side {
        Side::Solver => (Recorded::Extent(browser), units(value), None),
        Side::Recording => (Recorded::Extent(value), Some(end), Some(getter(end))),
    };
    extent.is_some_and(|extent| {
        let verdicts = judge(Site::ExactEnd, recorded, extent, read);
        verdicts.scroll == Scroll::Agrees && verdicts.field != Field::None
    })
}

/// Whether a browser's getter reading `read` reads `value`, through the one
/// scroll-size comparison. A solver value is an engine extent. A recording
/// stands for the layout units around it: the reading excludes it only when
/// none of them reads as `read`.
fn getter_reads(read: i64, value: f64, side: Side) -> bool {
    use super::scroll_size::{judge, units, Recorded, Scroll, Site, UNIT};
    let (recorded, extent, browser) = match side {
        Side::Solver => (Recorded::Getter(read), units(value), None),
        Side::Recording => (Recorded::Extent(value), Some(read * UNIT), Some(read)),
    };
    extent.is_some_and(|extent| {
        judge(Site::DepartureGetter, recorded, extent, browser).scroll == Scroll::Agrees
    })
}

struct Row {
    difference: String,
    page: u64,
    browser: f64,
    reading: Reading,
}

/// The stored departures, by ledger case name.
pub struct Departures(BTreeMap<String, Row>);

pub fn path() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("departures.tsv")
}

impl Departures {
    pub fn load() -> Self {
        let text = std::fs::read_to_string(path()).unwrap();
        super::attribution::check_script(&text)
            .and_then(|_| Self::parse(&text))
            .unwrap_or_else(|e| panic!("{e}"))
    }

    /// Stored rows; a malformed or repeated case is refused.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut rows = BTreeMap::new();
        for line in text.lines().filter(|line| !line.starts_with('#')) {
            let fields: Vec<&str> = line.split('\t').collect();
            let [id, difference, browser, reading, page] = fields[..] else {
                return Err(format!("malformed departure row {line}"));
            };
            let malformed = || format!("malformed departure row {line}");
            let row = Row {
                difference: difference.to_owned(),
                page: u64::from_str_radix(page, 16).map_err(|_| malformed())?,
                browser: browser.parse().map_err(|_| malformed())?,
                reading: Reading::parse(reading).ok_or_else(malformed)?,
            };
            if rows.insert(id.to_owned(), row).is_some() {
                return Err(format!("departures.tsv holds {id} twice"));
            }
        }
        Ok(Self(rows))
    }

    /// One stored row, as the attribution writes it.
    pub fn single(id: &str, difference: &str, page: u64, browser: f64, reading: Reading) -> Self {
        let row = Row {
            difference: difference.to_owned(),
            page,
            browser,
            reading,
        };
        Self(BTreeMap::from([(id.to_owned(), row)]))
    }

    /// A stored row names this difference on this page.
    #[allow(dead_code)]
    pub fn holds(&self, id: &str, outcome: &Outcome, page: Option<u64>) -> bool {
        let Outcome::Differs(difference) = outcome else {
            return false;
        };
        self.0
            .get(id)
            .is_some_and(|row| row.difference == *difference && Some(row.page) == page)
    }

    /// The stored rows, by case.
    pub fn rows(&self) -> impl Iterator<Item = (&str, u64, String)> {
        self.0.iter().map(|(id, row)| {
            (
                id.as_str(),
                row.page,
                format!("{} {}", row.browser, row.reading.name()),
            )
        })
    }

    #[allow(dead_code)]
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// A difference the stored row names, on the page it was captured from,
    /// that the browser reads as the solver's value and not the recording's,
    /// is the recording's departure.
    pub fn classify(&self, id: &str, outcome: Outcome, page: Option<u64>) -> Outcome {
        let Outcome::Differs(difference) = &outcome else {
            return outcome;
        };
        let Some(row) = self.0.get(id) else {
            return outcome;
        };
        let values = difference.rsplit_once(" got ").and_then(|(head, got)| {
            let expected = head.rsplit_once(" expected ")?.1.parse::<f64>().ok()?;
            Some((expected, got.parse::<f64>().ok()?))
        });
        let reads = match super::attribution::extent_field(difference) {
            Some(_) => reads_extent,
            None => reads,
        };
        let departs = values.is_some_and(|(recorded, solver)| {
            reads(row.browser, solver, row.reading, Side::Solver)
                && !reads(row.browser, recorded, row.reading, Side::Recording)
        });
        if row.difference != *difference || page != Some(row.page) || !departs {
            return outcome;
        }
        let observation = match row.reading {
            Reading::BorderMinimum(getter) => format!("at least {}, getter {getter}", row.browser),
            _ => row.browser.to_string(),
        };
        Outcome::Departs(format!(
            "{difference}; browser {observation}; control departures.tsv/{id}"
        ))
    }
}

/// The departure rule reads a getter through the one comparison. A browser
/// reading of 251 used to exclude a recorded 250.4921875 px, which rounds to
/// 250 by itself, so a solver extent of 250.5 px departed from it; the
/// recording lies between 250.484375 and 250.5 px, which read 250 and 251,
/// so the reading cannot exclude it. A reading of 16,777,216 never reads a
/// solver extent of 16,777,217 px.
#[test]
fn a_getter_reading_excludes_only_what_none_of_its_units_reads() {
    let reading = Reading::WholePixel(None);
    let (recorded, solver) = (250.492_187_5, 250.5);
    assert_ne!((recorded + 0.5_f64).floor(), 251.);
    assert!(reads(251., solver, reading, Side::Solver));
    assert!(reads(251., recorded, reading, Side::Recording));
    assert!(reads(250., recorded, reading, Side::Recording));
    assert!(!reads(252., recorded, reading, Side::Recording));
    assert!(!reads(16_777_216., 16_777_217., reading, Side::Solver));
    assert!(reads(16_777_217., 16_777_217., reading, Side::Solver));
}

/// An exact scroll end is a scroll size: a value reads it when the field
/// rule holds and the one comparison's getters agree. Seeds the field rule
/// accepted alone: solver extents of 262,144.484375 and 16,777,217 px
/// against ends of 262,144.5 and 16,777,216 px (one binary32 value each,
/// two getters), and a recorded 262,144.484375 px against an end of
/// 262,144.5 px. A recording between two layout units that read apart
/// reads either: the browser's getter of the recording's own document,
/// which is the end's, tells which it holds. A rectangle keeps the field
/// rule.
#[test]
fn an_exact_scroll_end_reads_by_both_verdicts() {
    let departs = |difference: &str, browser: f64| {
        let row = format!("w\tturn 0 {difference}\t{browser}\texact\t1");
        let outcome = Outcome::Differs(format!("turn 0 {difference}"));
        let rows = Departures::parse(&row).unwrap();
        matches!(rows.classify("w", outcome, Some(1)), Outcome::Departs(_))
    };
    let width = "#1 content-width expected";
    assert!(!departs(
        &format!("{width} 262145.5 got 262144.484375"),
        262_144.5
    ));
    assert!(!departs(
        "#1 content-height expected 16777220 got 16777217",
        16_777_216.
    ));
    assert!(departs(
        &format!("{width} 262144.484375 got 262144.5"),
        262_144.5
    ));
    for end in [250.484_375, 250.5] {
        assert!(!departs(&format!("{width} 250.4921875 got {end}"), end));
    }
    assert!(departs(
        "#1 width expected 262145.5 got 262144.484375",
        262_144.5
    ));
}

#[test]
fn a_positive_child_border_can_exclude_one_of_two_rounded_scroll_sizes() {
    let capture = "world\tturn 0 #1 content-width expected 96 got 96.015625\t96.015625\tborder-minimum@96\t0000000000000001";
    let rows = Departures::parse(capture).expect("a constrained getter");
    let disputed = Outcome::Differs("turn 0 #1 content-width expected 96 got 96.015625".into());
    assert!(matches!(
        rows.classify("world", disputed.clone(), Some(1)),
        Outcome::Departs(_)
    ));
    for changed in [
        capture.replace("96.015625\tborder", "95.875\tborder"),
        capture.replace("minimum@96", "minimum@97"),
    ] {
        assert_eq!(
            Departures::parse(&changed)
                .unwrap()
                .classify("world", disputed.clone(), Some(1)),
            disputed
        );
    }
}

/// Seeds: a stored departure turns a difference into `departs` only on its
/// own page, with the solver at the browser's value and the recording away
/// from it. Each mutation leaves the case `differs`.
#[test]
fn a_departure_needs_its_page_and_the_browser_beside_the_solver() {
    let difference = "turn 3 #2 width expected 7.97 got 7.953125";
    let row = |browser: f64| Row {
        difference: difference.into(),
        page: 0xabc,
        browser,
        reading: Reading::Exact,
    };
    let departures = |browser| Departures(BTreeMap::from([("world/a".to_owned(), row(browser))]));
    let differs = || Outcome::Differs(difference.into());
    let classify = |browser, page| departures(browser).classify("world/a", differs(), page);
    assert!(matches!(
        classify(7.953125, Some(0xabc)),
        Outcome::Departs(_)
    ));
    // Another page, a browser value away from the solver's, and a browser
    // value at the recording's.
    assert_eq!(classify(7.953125, Some(0xabd)), differs());
    assert_eq!(classify(8.5, Some(0xabc)), differs());
    assert_eq!(classify(7.97, Some(0xabc)), differs());
    // Another case or another difference.
    assert_eq!(
        departures(7.953125).classify("world/b", differs(), Some(0xabc)),
        differs()
    );
    let other = Outcome::Differs("turn 4 #2 width expected 7.97 got 7.953125".into());
    assert_eq!(
        departures(7.953125).classify("world/a", other.clone(), Some(0xabc)),
        other
    );
}

/// The page draws every node once, at any depth, with the host's button
/// reset and the measurer's font.
#[test]
fn the_page_draws_each_node_with_the_recording_font() {
    use super::Node;
    let mut case = Case::default();
    case.nodes.push(Node::view(
        1,
        None,
        "display:flex;border-width-left:2".into(),
    ));
    let mut parent = 1;
    for id in 2..2_000 {
        case.nodes
            .push(Node::view(id, Some(parent), "font-size:12".into()));
        parent = id;
    }
    case.nodes.push(Node {
        kind: "Pressable".into(),
        ..Node::view(2_000, Some(parent), String::new())
    });
    let page = page(&case);
    assert!(page.starts_with(
        r#"<div xmlns="http://www.w3.org/1999/xhtml" data-width="800" data-height="600" id="n1""#
    ));
    assert_eq!(page.matches(" id=\"n").count(), 2_000);
    assert!(page.contains("border-left-width:2px;"));
    assert!(page.contains(
        r#"<button id="n2000" style="all:unset;display:block;box-sizing:content-box;scrollbar-width:none;font-size:12px;letter-spacing:-4.8000px;line-height:14.4000px;">"#
    ));
    assert!(page.ends_with(&format!("</button>{}", "</div>".repeat(1_999))));
}
