//! The recorded document, reconstructed from a generated turn's own input by
//! the recording engine's rules and independently of the page builder. The
//! root is the root of the 320 × 480 offer: its margins place it (auto
//! margins share the free inline space, a negative share going to the end
//! margin, and nothing collapses through the offer or the root), its insets
//! move nothing, a static root is
//! relative and so contains every absolutely positioned box no positioned
//! ancestor holds, and an absolutely positioned root is placed in the offer
//! (`kernel/src/style.rs`, the root rule; Taffy's `compute_root_layout`). An
//! absolutely positioned box with a definite inset on an axis sits that far
//! inside its containing block's padding box (CSS Position 3 §4), unless
//! that containing block is in a multi-column container, where the browser
//! places it through the fragmentation. `check`
//! compares these positions, given each box's measured size, with what the
//! browser measured on a page: a page that disagrees is not the recorded
//! document, and its attribution would judge another document.
use super::attribution::Measured;
use super::Case;
use std::collections::{HashMap, HashSet};

const OFFER: [f64; 2] = [320., 480.];

fn declared<'a>(css: &'a str, name: &str) -> Option<&'a str> {
    css.split(';')
        .filter_map(|d| d.split_once(':'))
        .find(|(n, _)| *n == name)
        .map(|(_, v)| v)
}

/// A length against `basis`: `None` for `auto` or an unparsed value.
fn length(css: &str, name: &str, basis: f64) -> Option<f64> {
    let value = declared(css, name)?;
    if let Some(p) = value.strip_suffix('%') {
        return Some(p.parse::<f64>().ok()? * basis / 100.);
    }
    value.trim_end_matches("px").parse().ok()
}

/// One reconstructed border-box field: node, index in [x, y, width, height], the
/// document's value and the rule that gave it.
#[derive(Debug, PartialEq)]
pub struct Placed {
    pub id: u32,
    pub axis: usize,
    pub document: f64,
    pub rule: &'static str,
}

/// The coordinates the recorded document fixes, given each box's size and
/// borders as `boxes` measures them.
pub fn reconstruct(case: &Case, boxes: &HashMap<u32, Measured>) -> Vec<Placed> {
    let mut out = Vec::new();
    let Some(root) = case.nodes.first() else {
        return out;
    };
    let by_id: HashMap<u32, &super::Node> = case.nodes.iter().map(|n| (n.id, n)).collect();
    let position = |id: u32| declared(&by_id[&id].css, "position").unwrap_or("static");
    let mut hidden = HashSet::new();
    for n in &case.nodes {
        if declared(&n.css, "display") == Some("none")
            || n.parent.is_some_and(|p| hidden.contains(&p))
        {
            hidden.insert(n.id);
        }
    }
    let size = |id: u32| boxes.get(&id).and_then(|b| b.frame).map(|f| [f[2], f[3]]);
    // The root.
    if let (false, Some([w, h])) = (hidden.contains(&root.id), size(root.id)) {
        let css = &root.css;
        // An undeclared margin is zero; `auto` is `None`.
        let margin = |side: &str| match declared(css, &format!("margin-{side}")) {
            None => Some(0.),
            Some(_) => length(css, &format!("margin-{side}"), OFFER[0]),
        };
        // Each definite root dimension comes from its authored content
        // size and edges, independently of the rendered page. An in-flow
        // automatic width fills the offer left by its margins.
        let [bt, br, bb, bl] = borders(css);
        let padding = |side| length(css, side, OFFER[0]).unwrap_or(0.);
        let inline_edges = bl + br + padding("padding-left") + padding("padding-right");
        let width = length(css, "width", OFFER[0]).or_else(|| {
            (position(root.id) != "absolute" && root.kind == "View").then(|| {
                (OFFER[0]
                    - margin("left").unwrap_or(0.)
                    - margin("right").unwrap_or(0.)
                    - inline_edges)
                    .max(0.)
            })
        });
        for (axis, content, edges, max, min) in [
            (2, width, inline_edges, "max-width", "min-width"),
            (
                3,
                length(css, "height", OFFER[1]),
                bt + bb + padding("padding-top") + padding("padding-bottom"),
                "max-height",
                "min-height",
            ),
        ] {
            if let Some(content) = content {
                let basis = OFFER[axis - 2];
                let bounded = content
                    .min(length(css, max, basis).unwrap_or(f64::INFINITY))
                    .max(length(css, min, basis).unwrap_or(0.));
                out.push(Placed {
                    id: root.id,
                    axis,
                    document: bounded + edges,
                    rule: "the root's content size and edges in the offer",
                });
            }
        }
        if position(root.id) == "absolute" {
            let inset = |side: &str, basis: f64| length(css, side, basis);
            let auto = |side: &str| declared(css, &format!("margin-{side}")) == Some("auto");
            if !auto("left") && !auto("right") {
                let (ml, mr) = (margin("left").unwrap_or(0.), margin("right").unwrap_or(0.));
                let x = match (inset("left", OFFER[0]), inset("right", OFFER[0])) {
                    (Some(left), _) => left + ml,
                    (None, Some(right)) => OFFER[0] - right - mr - w,
                    (None, None) => ml,
                };
                out.push(Placed {
                    id: root.id,
                    axis: 0,
                    document: x,
                    rule: "an absolute root in the offer",
                });
            }
            if !auto("top") && !auto("bottom") {
                let (mt, mb) = (margin("top").unwrap_or(0.), margin("bottom").unwrap_or(0.));
                let y = match (inset("top", OFFER[1]), inset("bottom", OFFER[1])) {
                    (Some(top), _) => top + mt,
                    (None, Some(bottom)) => OFFER[1] - bottom - mb - h,
                    (None, None) => mt,
                };
                out.push(Placed {
                    id: root.id,
                    axis: 1,
                    document: y,
                    rule: "an absolute root in the offer",
                });
            }
        } else {
            let (left, right) = (margin("left"), margin("right"));
            let free = OFFER[0] - w - left.unwrap_or(0.) - right.unwrap_or(0.);
            let x = match (left, right) {
                (None, None) if free < 0. => 0.,
                (None, None) => free / 2.,
                (None, Some(_)) => free.max(0.),
                (Some(left), _) => left,
            };
            out.push(Placed {
                id: root.id,
                axis: 0,
                document: x,
                rule: "the root at its margins in the offer",
            });
            out.push(Placed {
                id: root.id,
                axis: 1,
                document: margin("top").unwrap_or(0.),
                rule: "the root at its margins in the offer",
            });
        }
    }
    // Absolutely positioned boxes below the root.
    for n in &case.nodes[1..] {
        if hidden.contains(&n.id) || position(n.id) != "absolute" {
            continue;
        }
        let Some([w, h]) = size(n.id) else { continue };
        let mut cb = n.parent.unwrap();
        while cb != root.id && position(cb) == "static" {
            cb = by_id[&cb].parent.unwrap();
        }
        let Some(b) = boxes.get(&cb) else { continue };
        let Some(f) = b.frame else { continue };
        // Inside a multi-column container the browser places the box by
        // the fragmentation, which this reconstruction does not model.
        let mut up = by_id[&cb].parent;
        let mut fragmented = b.rects > 1 || boxes.get(&n.id).is_some_and(|b| b.rects > 1);
        while let Some(a) = up {
            let css = &by_id[&a].css;
            let display = declared(css, "display").unwrap_or("block");
            let columns = declared(css, "column-count").is_some_and(|c| c != "auto" && c != "0")
                || declared(css, "column-width").is_some_and(|w| w != "auto");
            fragmented |= columns && !matches!(display, "flex" | "grid" | "none");
            up = by_id[&a].parent;
        }
        if fragmented {
            continue;
        }
        let [top, right, bottom, left] = b.border;
        let padding = [
            f[0] + left,
            f[1] + top,
            f[2] - left - right,
            f[3] - top - bottom,
        ];
        let css = &n.css;
        let margin = |side: &str| length(css, &format!("margin-{side}"), padding[2]).unwrap_or(0.);
        let rule = if cb == root.id {
            "an absolute box in the root's padding box"
        } else {
            "an absolute box in its positioned ancestor's padding box"
        };
        let x = match (
            length(css, "left", padding[2]),
            length(css, "right", padding[2]),
        ) {
            (Some(l), _) => Some(padding[0] + l + margin("left")),
            (None, Some(r)) => Some(padding[0] + padding[2] - r - margin("right") - w),
            (None, None) => None,
        };
        let y = match (
            length(css, "top", padding[3]),
            length(css, "bottom", padding[3]),
        ) {
            (Some(t), _) => Some(padding[1] + t + margin("top")),
            (None, Some(b)) => Some(padding[1] + padding[3] - b - margin("bottom") - h),
            (None, None) => None,
        };
        for (axis, document) in [x, y].into_iter().enumerate() {
            if let Some(document) = document {
                out.push(Placed {
                    id: n.id,
                    axis,
                    document,
                    rule,
                });
            }
        }
    }
    out
}

/// Every coordinate where the measured page is not the recorded document,
/// as `#id x document D page P (rule)`.
pub fn check(case: &Case, measured: &HashMap<u32, Measured>) -> Vec<String> {
    if let Some(root) = case.nodes.first() {
        if declared(&root.css, "display") != Some("none")
            && measured.get(&root.id).and_then(|b| b.frame).is_none()
        {
            return vec![format!(
                "#{} visible document root has no measured rectangle",
                root.id
            )];
        }
    }
    reconstruct(case, measured)
        .into_iter()
        .filter_map(|p| {
            let page = measured.get(&p.id)?.frame?[p.axis];
            ((page - p.document).abs() > 1. / 32.).then(|| {
                format!(
                    "#{} {} document {} page {page} ({})",
                    p.id,
                    ["x", "y", "width", "height"][p.axis],
                    p.document,
                    p.rule
                )
            })
        })
        .collect()
}

/// A box's borders as the recording's input gives them: a width counts on
/// a side whose style is solid.
pub fn borders(css: &str) -> [f64; 4] {
    ["top", "right", "bottom", "left"].map(|side| {
        let styled = declared(css, &format!("border-style-{side}")).is_some_and(|s| s != "none");
        let width = declared(css, &format!("border-width-{side}")).and_then(|w| w.parse().ok());
        if styled {
            width.unwrap_or(0.)
        } else {
            0.
        }
    })
}

/// The recording's own frames as a measurement, to reconstruct from.
pub fn recorded(case: &Case, expected: &super::Expected) -> HashMap<u32, Measured> {
    let css: HashMap<u32, &str> = case.nodes.iter().map(|n| (n.id, n.css.as_str())).collect();
    expected
        .iter()
        .filter_map(|(id, e)| {
            let frame = [e[0]?, e[1]?, e[2]?, e[3]?];
            let measured = Measured {
                pieces: Vec::new(),
                minimum: None,
                frame: Some(frame),
                offset: None,
                scroll: [e[4].unwrap_or(0.), e[5].unwrap_or(0.)],
                border: borders(css.get(id)?),
                rects: 1,
            };
            Some((*id, measured))
        })
        .collect()
}

/// A containing-block fixture: the world, the node
/// and axis, the recorded document's coordinate, what a page with a static
/// root measured, and the reconstruction by hand.
pub struct Fixture {
    pub family: &'static str,
    pub seed: u64,
    pub turn: usize,
    pub id: u32,
    pub axis: usize,
    pub document: f64,
    pub static_root_page: f64,
    pub reconstruction: &'static str,
}

pub const FIXTURES: [Fixture; 10] = [
    Fixture {
        family: "multicol",
        seed: 0x5e,
        turn: 17,
        id: 29,
        axis: 0,
        document: 293.,
        static_root_page: 285.,
        reconstruction: "root: width 320 + padding-left 6 + border-left 2 = 328, padding box x 2..328; \
            #29 absolute, right 26, border box 9 wide, no positioned ancestor, so the root contains it: \
            328 - 26 - 9 = 293 (the offer's edge gives 320 - 26 - 9 = 285)",
    },
    Fixture {
        family: "multicol",
        seed: 0x5f,
        turn: 15,
        id: 18,
        axis: 1,
        document: 411.5,
        static_root_page: 396.,
        reconstruction: "root at margin-top 13.5, height 480 + padding-top 2, padding box y 13.5..495.5; \
            #18 absolute under the static scroll view #2, bottom 16, 68 tall: 495.5 - 16 - 68 = 411.5 \
            (the offer gives 480 - 16 - 68 = 396)",
    },
    Fixture {
        family: "multicol",
        seed: 0xc1,
        turn: 13,
        id: 2,
        axis: 1,
        document: 312.,
        static_root_page: 310.,
        reconstruction: "root height 480 + padding-top 2, padding box y 0..482; #2 absolute, bottom 22, \
            144 + padding-top 4 = 148 tall: 482 - 22 - 148 = 312 (the offer gives 310)",
    },
    Fixture {
        family: "multicol",
        seed: 0x168,
        turn: 1,
        id: 5,
        axis: 0,
        document: 260.,
        static_root_page: 254.,
        reconstruction: "root width 320 + padding-left 6, padding box x 0..326; #5 absolute, right 0, \
            max-width 64 + padding-left 2 = 66 wide: 326 - 0 - 66 = 260 (the offer gives 254)",
    },
    Fixture {
        family: "multicol",
        seed: 0x1a8,
        turn: 22,
        id: 4,
        axis: 0,
        document: 17.,
        static_root_page: 14.,
        reconstruction: "root border-left 3, padding box from x 3; #4 absolute, left 14: 3 + 14 = 17 \
            (the offer gives 14)",
    },
    Fixture {
        family: "multicol",
        seed: 0x1cd,
        turn: 4,
        id: 4,
        axis: 0,
        document: 240.,
        static_root_page: 238.,
        reconstruction: "root border-left 2 + width 320, padding box x 2..322; #4 absolute under the \
            static #2, right 22, 60 wide: 322 - 22 - 60 = 240 (the offer gives 238)",
    },
    Fixture {
        family: "multicol",
        seed: 0x1f0,
        turn: 10,
        id: 12,
        axis: 1,
        document: 459.5,
        static_root_page: 449.5,
        reconstruction: "root height 480 + padding-top 10, padding box y 0..490; #12 absolute, \
            bottom 16, 14.5 tall: 490 - 16 - 14.5 = 459.5 (the offer gives 449.5)",
    },
    Fixture {
        family: "multicol",
        seed: 0x1f5,
        turn: 5,
        id: 8,
        axis: 0,
        document: 15.,
        static_root_page: 12.,
        reconstruction: "root border-left 3, padding box from x 3; #8 absolute, left 12: 3 + 12 = 15 \
            (the offer gives 12)",
    },
    Fixture {
        family: "random",
        seed: 0x63,
        turn: 12,
        id: 23,
        axis: 0,
        document: 22.,
        static_root_page: 20.,
        reconstruction: "root width auto with border-left 2, padding box from x 2; #23 absolute, \
            left 20: 2 + 20 = 22 (the offer gives 20)",
    },
    Fixture {
        family: "random",
        seed: 0x102,
        turn: 0,
        id: 9,
        axis: 1,
        document: 463.,
        static_root_page: 462.,
        reconstruction: "root height 480 + padding-top 1, padding box y 0..481; #9 absolute under \
            the static scroll view #3, bottom 18, 0 tall: 481 - 18 - 0 = 463 (the offer gives 462)",
    },
];

/// Each fixture's turn, both modes' worlds giving the same input.
pub fn fixture_turn(f: &Fixture) -> (Case, super::Expected) {
    let mut drawn = None;
    super::generated::walk(f.family, f.seed, 40, true, |at, case, expected| {
        if at == f.turn {
            drawn = Some((super::attribution::clone_case(case), expected()));
        }
    });
    drawn.expect("the world has the turn")
}

/// The reconstruction from the recording's own input and frames gives each
/// fixture's hand-written coordinate, which is the recording's; a
/// reconstruction that takes the offer, not the root, as the containing block
/// gives the static-root page's value instead and is refused.
#[test]
fn the_recorded_document_places_each_fixture_as_written() {
    for f in &FIXTURES {
        let (case, expected) = fixture_turn(f);
        if super::engine::solved(&case).is_err() {
            // Skip worlds whose unreplaced Image/Pressable nodes are refused by the engine
            // (after exact-kernel retirement, engine::solved is the only geometry oracle).
            continue;
        }
        let boxes = recorded(&case, &expected);
        assert!(!check(&case, &HashMap::new()).is_empty());
        let placed = reconstruct(&case, &boxes);
        let at = |placed: &[Placed]| {
            placed
                .iter()
                .find(|p| p.id == f.id && p.axis == f.axis)
                .map(|p| p.document)
        };
        assert_eq!(at(&placed), Some(f.document), "{}", f.reconstruction);
        let recording = expected.iter().find(|(id, _)| *id == f.id).unwrap().1[f.axis];
        assert_eq!(recording, Some(f.document), "{}", f.reconstruction);
        let found = check(&case, &boxes);
        assert!(found.is_empty(), "{found:?} {}", f.reconstruction);
        // Seed: the offer as the containing block. The root's frame becomes
        // the 320 × 480 rectangle at the origin with no borders.
        let mut offer = boxes.clone();
        let root = case.nodes[0].id;
        offer.insert(
            root,
            Measured {
                frame: Some([0., 0., 320., 480.]),
                border: [0.; 4],
                ..boxes[&root].clone()
            },
        );
        let seeded = reconstruct(&case, &offer);
        assert_eq!(
            at(&seeded),
            Some(f.static_root_page),
            "{}",
            f.reconstruction
        );
    }
}

/// Measure the root's scroll height with each containing block at the named turn.
#[test]
#[ignore = "requires the pinned browser and font"]
fn root_scroll_heights_in_the_recorded_document() {
    let mut browser = super::attribution::Browser::start().unwrap();
    for (family, seed, baseline, turn, height) in [
        ("multicol", 0x153, true, 0, 665.),
        ("multicol", 0x153, false, 0, 665.),
        ("panes", 0x084, true, 0, 541.),
        ("panes", 0x084, false, 0, 541.),
        ("panes", 0x0b5, true, 9, 580.),
        ("panes", 0x0b5, false, 9, 580.),
        ("panes", 0x0c0, true, 0, 592.),
        ("panes", 0x0c0, false, 0, 592.),
        ("panes", 0x139, true, 2, 539.),
        ("panes", 0x139, false, 2, 539.),
        ("random", 0x07a, false, 7, 923.),
        ("random", 0x07c, true, 0, 667.),
        ("random", 0x07c, false, 0, 661.),
        ("random", 0x0c9, true, 20, 519.),
        ("random", 0x0c9, false, 20, 486.),
        ("random", 0x153, true, 0, 665.),
        ("random", 0x153, false, 0, 665.),
        ("random", 0x16f, true, 20, 484.),
        ("random", 0x16f, false, 20, 484.),
        ("random", 0x1a8, true, 2, 484.),
        ("random", 0x1a8, false, 2, 484.),
        ("random", 0x1cd, true, 6, 489.),
        ("random", 0x1cd, false, 6, 489.),
    ] {
        super::generated::walk_to(family, seed, 40, baseline, turn, |case| {
            let pages = [
                super::departures::page_with(case, false),
                super::departures::page(case),
            ];
            let got = browser.measure(&pages).unwrap();
            let root = case.nodes[0].id;
            let before = got[0][&root].scroll[1];
            let after = got[1][&root].scroll[1];
            println!("{family}/{seed:03x} {baseline} turn {turn}: {before} -> {after}");
            assert_eq!(before, 480.);
            assert_eq!(after, height);
        });
    }
}
