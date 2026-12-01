//! The scroll getters' rounding, drawn. Each row of
//! `scroll-getter-controls.tsv` is 129 boxes whose scroll extent on one axis
//! runs from 59 px to 61 px a sixty-fourth at a time, read through
//! `scrollWidth` or `scrollHeight` in the pinned browser: a scroll container
//! without a gutter, one with classic scrollbars, and a box with visible
//! overflow; the extent a child's that overflows a 20 px port, or the port's
//! own; laid out forward or reversed (a right-to-left box, a reversed flex
//! column); the box at eight fractions of a pixel. A box that is not a scroll
//! container has no scrollable overflow above its start edge, so that one
//! combination draws no extent and has no row.
use super::super::{attribution::Browser, scroll_size};
use std::fmt::Write;

const STORED: &str = include_str!("../../scroll-getter-controls.tsv");
const HEADER: &str =
    "# box\textent\taxis\tdirection\tbox offset\tgetter less 59 at each sixty-fourth from 59 px to 61 px";
const KINDS: [(&str, &str); 3] = [
    ("no gutter", "overflow:auto;scrollbar-width:none;"),
    ("gutter", "overflow:scroll;"),
    ("visible", "overflow:visible;"),
];
const OFFSETS: [f64; 8] = [0., 0.015625, 0.25, 0.484375, 0.5, 0.515625, 0.75, 0.984375];
/// The classic scrollbar's width, which the browser run measures.
const GUTTER: f64 = 15.;

fn extent(step: usize) -> f64 {
    59. + step as f64 / 64.
}

struct Row {
    kind: usize,
    child: bool,
    axis: usize,
    reversed: bool,
    offset: f64,
}

fn rows() -> Vec<Row> {
    let mut rows = Vec::new();
    for kind in 0..KINDS.len() {
        for child in [true, false] {
            for axis in 0..2 {
                for reversed in [false, true] {
                    if KINDS[kind].0 == "visible" && child && axis == 1 && reversed {
                        continue;
                    }
                    rows.extend(OFFSETS.map(|offset| Row {
                        kind,
                        child,
                        axis,
                        reversed,
                        offset,
                    }));
                }
            }
        }
    }
    rows
}

impl Row {
    fn gutter(&self) -> f64 {
        if KINDS[self.kind].0 == "gutter" {
            GUTTER
        } else {
            0.
        }
    }

    fn label(&self) -> String {
        format!(
            "{}\t{}\t{}\t{}\t{}",
            KINDS[self.kind].0,
            if self.child { "child" } else { "port" },
            ["x", "y"][self.axis],
            if self.reversed { "reversed" } else { "forward" },
            self.offset
        )
    }

    fn page(&self) -> String {
        let mut page = String::from(
            r#"<div xmlns="http://www.w3.org/1999/xhtml" data-width="320" data-height="480" style="position:relative">"#,
        );
        let direction = match (self.axis, self.reversed) {
            (0, false) => "direction:ltr;",
            (0, true) => "direction:rtl;",
            (_, false) => "",
            (_, true) => "display:flex;flex-direction:column-reverse;",
        };
        let port = 20. + self.gutter();
        for step in 0..=128 {
            let id = step + 1;
            let mut at = [3.; 2];
            at[self.axis] += self.offset;
            let mut size = [port; 2];
            let mut inner = [1.; 2];
            if self.child {
                inner[self.axis] = extent(step);
            } else {
                size[self.axis] = extent(step) + self.gutter();
            }
            write!(
                page,
                r#"<div id="n{id}" style="position:absolute;left:{}px;top:{}px;width:{}px;height:{}px;{}{direction}">"#,
                at[0], at[1], size[0], size[1], KINDS[self.kind].1
            )
            .unwrap();
            if self.child {
                write!(
                    page,
                    r#"<div id="n{}" style="flex:none;width:{}px;height:{}px"></div>"#,
                    id + 1000,
                    inner[0],
                    inner[1]
                )
                .unwrap();
            }
            page.push_str("</div>");
        }
        page + "</div>"
    }
}

/// Draws every row in the pinned browser, checks each drawn extent by its
/// client rectangle, and compares the getters with the stored rows
/// (`EXACT_CONTROLS_RECORD` writes them).
pub(super) fn sweep(browser: &mut Browser) {
    let probe = r#"<div xmlns="http://www.w3.org/1999/xhtml" data-width="320" data-height="480"><div id="n1" style="width:100px;height:100px;overflow:scroll"></div></div>"#;
    let measured = browser.measure(&[probe.to_owned()]).unwrap();
    assert_eq!(measured[0][&1].scroll, [100. - GUTTER; 2]);
    let rows = rows();
    let mut out = format!("{HEADER}\n");
    for chunk in rows.chunks(8) {
        let pages: Vec<_> = chunk.iter().map(Row::page).collect();
        for (row, boxes) in chunk.iter().zip(browser.measure(&pages).unwrap()) {
            let mut getters = String::new();
            for step in 0..=128 {
                let id = step as u32 + 1;
                let drawn = if row.child {
                    boxes[&(id + 1000)].frame.unwrap()[2 + row.axis]
                } else {
                    boxes[&id].frame.unwrap()[2 + row.axis] - row.gutter()
                };
                assert_eq!(drawn, extent(step), "{} step {step}", row.label());
                write!(getters, "{}", boxes[&id].scroll[row.axis] - 59.).unwrap();
            }
            writeln!(out, "{}\t{getters}", row.label()).unwrap();
        }
    }
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("scroll-getter-controls.tsv");
    if std::env::var_os("EXACT_CONTROLS_RECORD").is_some() {
        std::fs::write(path, out).unwrap();
    } else {
        assert_eq!(out, STORED);
    }
}

/// Every stored reading is the comparison's getter at its extent, on every
/// row the sweep draws. Seeds: a half going down, a half going to the even
/// pixel, the extent cut to a whole pixel, the extent raised to one, and the
/// extent's far edge snapped at the box's position are each refused.
#[test]
fn stored_scroll_getters_round_a_half_up() {
    let rows = rows();
    let stored: Vec<_> = STORED.lines().collect();
    assert_eq!(stored[0], HEADER);
    assert_eq!((stored.len() - 1, rows.len()), (184, 184));
    let half_down = |e: f64, _: f64| (e - 0.5).ceil();
    let half_even = |e: f64, _: f64| e.round_ties_even();
    let cut = |e: f64, _: f64| e.floor();
    let raised = |e: f64, _: f64| e.ceil();
    let snapped = |e: f64, f: f64| (f + e).round() - f.round();
    let seeds: [&dyn Fn(f64, f64) -> f64; 5] = [&half_down, &half_even, &cut, &raised, &snapped];
    let mut refused = [0; 5];
    for (row, line) in rows.iter().zip(&stored[1..]) {
        let (label, getters) = line.rsplit_once('\t').unwrap();
        assert_eq!(label, row.label());
        assert_eq!(getters.len(), 129, "{label}");
        for (step, digit) in getters.bytes().enumerate() {
            let read = 59. + f64::from(digit - b'0');
            let units = scroll_size::units(extent(step)).unwrap();
            assert_eq!(
                scroll_size::getter(units) as f64,
                read,
                "{label} step {step}"
            );
            for (seed, count) in seeds.iter().zip(&mut refused) {
                *count += usize::from(seed(extent(step), row.offset) != read);
            }
        }
    }
    println!(
        "scroll getter seeds refused at {refused:?} of {} readings",
        184 * 129
    );
    assert!(refused.iter().all(|&count| count > 0), "{refused:?}");
}
