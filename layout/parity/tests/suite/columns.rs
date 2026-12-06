use super::scroll_size::{self, Recorded, Site};
use super::{
    agreements::{Field, Fields, Judge},
    ComparisonRule, Outcome,
};
use exact_layout::{Fragment, FragmentArena, LayoutTree, LayoutUnit};
use std::collections::BTreeMap;

pub struct Capture {
    pub(super) raw_scroll: bool,
    boxes: Vec<(u32, Vec<[f64; 4]>)>,
    scroll: Vec<(u32, Vec<[f64; 2]>)>,
    lines: Vec<(u32, Vec<[f64; 2]>)>,
}

fn rows<const N: usize>(field: &str, separator: char, between: char) -> Vec<(u32, Vec<[f64; N]>)> {
    if field == "-" {
        return Vec::new();
    }
    field
        .split_whitespace()
        .map(|item| {
            let (id, entries) = item.split_once(separator).unwrap();
            let values = entries
                .split(between)
                .map(|entry| {
                    entry
                        .split(',')
                        .map(|v| v.parse().unwrap())
                        .collect::<Vec<_>>()
                        .try_into()
                        .expect("recorded geometry dimensions")
                })
                .collect();
            (id.parse().unwrap(), values)
        })
        .collect()
}

impl Capture {
    pub(super) fn from_rectangles(boxes: Vec<(u32, Vec<[f64; 4]>)>) -> Self {
        Self {
            boxes,
            raw_scroll: false,
            scroll: Vec::new(),
            lines: Vec::new(),
        }
    }

    pub(super) fn divides_text(&self, case: &super::Case) -> bool {
        self.boxes.iter().any(|(id, rects)| {
            rects.len() > 1 && case.nodes.iter().any(|n| n.id == *id && !n.text.is_empty())
        })
    }

    pub fn parse(fields: &[&str]) -> Self {
        Self {
            raw_scroll: false,
            boxes: rows(fields[0], '=', '/'),
            scroll: rows(fields[1], '=', '/'),
            lines: rows(fields[2], ':', ';'),
        }
    }

    pub fn compare(&self, actual: &Observations, rule: ComparisonRule) -> Outcome {
        self.compare_fields(actual, rule, &mut Fields::default())
    }

    pub fn compare_fields(
        &self,
        actual: &Observations,
        rule: ComparisonRule,
        fields: &mut Fields,
    ) -> Outcome {
        let mut judge = Judge::new(fields);
        let lookup = |id: &u32| actual.nodes.get(id);
        for (id, expected) in &self.boxes {
            let got = lookup(id)
                .into_iter()
                .flat_map(|pieces| pieces.values())
                .map(|p| p.rect);
            compare(
                *id,
                expected,
                got,
                [Field::X, Field::Y, Field::Width, Field::Height],
                rule,
                &mut judge,
            );
        }
        for (id, expected) in &self.scroll {
            let extents = lookup(id).and_then(|pieces| {
                pieces.values().next()?;
                Some(scroll_size::fragments(pieces.values().map(|p| p.scroll)))
            });
            let fields = [Field::ContentWidth, Field::ContentHeight];
            if self.raw_scroll {
                let extents = extents.map(|counts| counts.map(|c| c as f64 / 64.));
                compare(*id, expected, extents.into_iter(), fields, rule, &mut judge);
            } else {
                getters(*id, expected, extents, &mut judge);
            }
        }
        for (id, expected) in &self.lines {
            let lines = lookup(id)
                .into_iter()
                .flat_map(|pieces| pieces.values())
                .flat_map(|piece| piece.lines.iter().copied());
            compare(
                *id,
                expected,
                lines,
                [Field::LineX, Field::LineY],
                rule,
                &mut judge,
            );
        }
        assert!(!self.boxes.is_empty() || !self.scroll.is_empty() || !self.lines.is_empty());
        judge.finish()
    }
}

fn compare<const N: usize>(
    id: u32,
    expected: &[[f64; N]],
    mut actual: impl Iterator<Item = [f64; N]>,
    names: [Field; N],
    rule: ComparisonRule,
    judge: &mut Judge<'_>,
) {
    for (index, want) in expected.iter().enumerate() {
        let Some(got) = actual.next() else {
            judge
                .difference
                .get_or_insert_with(|| format!("#{id} {} record {index} is absent", names[0]));
            return;
        };
        for (field, (want, got)) in names.into_iter().zip(want.iter().zip(got)) {
            judge.compare(rule, id, index, field, *want, Some(got));
        }
    }
    if actual.next().is_some() {
        judge
            .difference
            .get_or_insert_with(|| format!("#{id} unexpected {} record", names[0]));
    } else {
        let count = match names[0] {
            Field::X => Field::RectangleCount,
            Field::ContentWidth => Field::ScrollCount,
            Field::LineX => Field::LineCount,
            _ => unreachable!(),
        };
        judge.fields.keep(id, 0, count);
    }
}

/// Captured scroll sizes are getter readings: each goes through the one
/// scroll-size comparison as an integer. `actual` counts layout units; a
/// sum of fragments beyond a layout unit's range is a difference that
/// says so.
pub(super) fn getters(
    id: u32,
    expected: &[[f64; 2]],
    mut actual: Option<[i64; 2]>,
    judge: &mut Judge<'_>,
) {
    let names = [Field::ContentWidth, Field::ContentHeight];
    for (index, want) in expected.iter().enumerate() {
        let Some(got) = actual.take() else {
            judge
                .difference
                .get_or_insert_with(|| format!("#{id} {} record {index} is absent", names[0]));
            return;
        };
        for (field, (&want, extent)) in names.into_iter().zip(want.iter().zip(got)) {
            assert_eq!(
                want.fract(),
                0.,
                "#{id} {field}: a getter reads whole pixels"
            );
            if let Some(beyond) = scroll_size::beyond_range(extent) {
                judge
                    .difference
                    .get_or_insert_with(|| format!("#{id} {field} expected {want} got {beyond}"));
                continue;
            }
            let verdicts = scroll_size::judge(
                Site::ColumnGetter,
                Recorded::Getter(want as i64),
                extent,
                None,
            );
            let difference = || {
                let got = scroll_size::getter(extent);
                format!("#{id} {field} expected {want} got {got}")
            };
            assert!(judge.scroll((id, index, field), verdicts, difference));
        }
    }
    if actual.is_some() {
        judge
            .difference
            .get_or_insert_with(|| format!("#{id} unexpected {} record", names[0]));
    } else {
        judge.fields.keep(id, 0, Field::ScrollCount);
    }
}

/// A one-frame recording can lose a disputed turn when the page and
/// solver both divide a box. Check every client rectangle at that turn.
pub(super) fn confirmed_division(
    browser: &mut super::attribution::Browser,
    drawn: super::attribution::Drawn,
) -> bool {
    let mut boxes = browser.fragments(&drawn.page);
    let Some(index) = boxes.iter().position(|(_, rects)| rects.len() > 1) else {
        return false;
    };
    let mut case = super::corpus::RecordedCase {
        case: drawn.case,
        ..Default::default()
    };
    case.columns = Some(Capture::from_rectangles(boxes.clone()));
    if super::engine::evaluate(&case, 0.) != Outcome::Matched {
        return false;
    }
    boxes[index].1.pop();
    case.columns = Some(Capture::from_rectangles(boxes));
    matches!(super::engine::evaluate(&case, 0.), Outcome::Differs(_))
}

struct Piece {
    rect: [f64; 4],
    scroll: [f64; 2],
    lines: Vec<[f64; 2]>,
}

#[derive(Default)]
pub struct Observations {
    nodes: BTreeMap<u32, BTreeMap<u32, Piece>>,
}

impl Observations {
    pub fn add(
        &mut self,
        id: u32,
        arena: &FragmentArena,
        tree: &dyn LayoutTree,
        fragment: &Fragment,
        edges: [f64; 6],
        raw: bool,
    ) {
        let [x, y, width, height, _, _] = edges;
        let scroll = fragment
            .scroll
            .as_deref()
            .map_or_else(
                || {
                    if raw {
                        [fragment.overflow.width, fragment.overflow.height]
                    } else {
                        visible_scroll(arena, tree, fragment)
                    }
                },
                |scroll| [scroll.overflow.width, scroll.overflow.height],
            )
            .map(LayoutUnit::to_f64);
        let lines = fragment
            .lines
            .map_or_else(Vec::new, |lines| line_starts(&arena.lines(lines), [x, y]));
        let piece = Piece {
            rect: [x, y, width, height],
            scroll,
            lines,
        };
        assert!(self
            .nodes
            .entry(id)
            .or_default()
            .insert(fragment.index, piece)
            .is_none());
    }
}

/// The CSSOM getter starts at the padding edge. Border-box overflow includes
/// the border itself, so content reaching into an end border is measured
/// separately when the border hides that endpoint.
pub(super) fn visible_scroll(
    arena: &FragmentArena,
    tree: &dyn LayoutTree,
    f: &Fragment,
) -> [LayoutUnit; 2] {
    let reverse = tree.style(f.node).writing.reversed_physical_axes();
    let origin = [f.overflow.x, f.overflow.y];
    let span = [f.overflow.width, f.overflow.height];
    let size = [f.size.width, f.size.height];
    let borders = [
        (f.border.left, f.border.right),
        (f.border.top, f.border.bottom),
    ];
    std::array::from_fn(|axis| {
        let (lo, hi) = borders[axis];
        let floor = (size[axis] - lo - hi).max(LayoutUnit::ZERO);
        let endpoint = if reverse[axis] {
            size[axis] - hi - origin[axis]
        } else {
            origin[axis] + span[axis] - lo
        };
        if (reverse[axis] && origin[axis] < LayoutUnit::ZERO)
            || (!reverse[axis] && origin[axis] + span[axis] > size[axis])
        {
            return endpoint.max(floor);
        }
        if (if reverse[axis] { lo } else { hi }) == LayoutUnit::ZERO {
            return floor;
        }
        let ink = f.lines.map_or(floor, |id| {
            let records = arena.lines(id);
            let lines = if axis == 0 {
                exact_layout_block::lines::line_inline_extents(&records)
            } else {
                exact_layout_block::lines::line_boxes(&records)
            };
            lines.into_iter().fold(floor, |extent, (start, span)| {
                extent.max(if reverse[axis] {
                    size[axis] - hi - start
                } else {
                    start + span - lo
                })
            })
        });
        f.children.iter().fold(ink, |extent, p| {
            let child = arena.get(p.fragment);
            let r = child.overflow_for_parent(tree.style(child.node));
            let start = [p.offset.x + r.x, p.offset.y + r.y][axis];
            let end = start + [r.width, r.height][axis];
            extent.max(if reverse[axis] {
                size[axis] - hi - start
            } else {
                end - lo
            })
        })
    })
}

fn line_starts(lines: &[exact_layout::LineRecord], [x, y]: [f64; 2]) -> Vec<[f64; 2]> {
    lines
        .iter()
        .map(|l| [x + l.origin.x.to_f64(), y + l.origin.y.to_f64()])
        .collect()
}

#[test]
fn recorded_column_comparison_refuses_an_extra_piece() {
    let capture = Capture::parse(&["2=0,0,10,30", "-", "-"]);
    let mut actual = Observations::default();
    let piece = |x| Piece {
        rect: [x, 0., 10., 30.],
        scroll: [10., 30.],
        lines: vec![],
    };
    actual.nodes.insert(2, BTreeMap::from([(0, piece(0.))]));
    assert_eq!(
        capture.compare(&actual, ComparisonRule::Exact),
        Outcome::Matched
    );
    actual.nodes.get_mut(&2).unwrap().insert(1, piece(10.));
    assert_eq!(
        capture.compare(&actual, ComparisonRule::Exact),
        Outcome::Differs("#2 unexpected x record".into())
    );
}

/// A captured scroll size is a getter integer. The column judge used to
/// narrow it to binary32, where 16,777,216 and 16,777,217 are one value and
/// the field was kept; it now compares the integers and refuses. A getter
/// reading has no finer extent, so no off-grid midpoint can be recorded here.
#[test]
fn the_column_judge_compares_getter_integers() {
    let mut earlier = Fields::default();
    let mut judge = Judge::new(&mut earlier);
    let field = Field::ContentWidth;
    judge.compare(
        ComparisonRule::Exact,
        2,
        0,
        field,
        16_777_216.,
        Some(16_777_217.),
    );
    assert_eq!(judge.finish(), Outcome::Matched);
    assert!(earlier.contains(2, 0, "content-width"));
    let capture = Capture::parse(&["-", "2=16777216,30", "-"]);
    let mut actual = Observations::default();
    let piece = |width| Piece {
        rect: [0., 0., 10., 30.],
        scroll: [width, 30.],
        lines: vec![],
    };
    actual
        .nodes
        .insert(2, BTreeMap::from([(0, piece(16_777_216.))]));
    assert_eq!(
        capture.compare(&actual, ComparisonRule::Exact),
        Outcome::Matched
    );
    actual
        .nodes
        .insert(2, BTreeMap::from([(0, piece(16_777_217.))]));
    let mut fields = Fields::default();
    assert_eq!(
        capture.compare_fields(&actual, ComparisonRule::Exact, &mut fields),
        Outcome::Differs("#2 content-width expected 16777216 got 16777217".into())
    );
    assert!(!fields.contains(2, 0, "content-width"));
}

/// A fragmented box's height is the sum of its fragments' layout units, held
/// in a wide integer. Two fragments of 16,777,216 px sum past a layout
/// unit's range: a stated difference, where the sum in pixels used to
/// panic before either verdict.
#[test]
fn a_fragment_sum_past_the_layout_unit_range_is_a_verdict() {
    let observed = |height| {
        let piece = || Piece {
            rect: [0., 0., 10., 30.],
            scroll: [10., height],
            lines: vec![],
        };
        let mut actual = Observations::default();
        actual
            .nodes
            .insert(2, BTreeMap::from([(0, piece()), (1, piece())]));
        actual
    };
    let within = Capture::parse(&["-", "2=10,33554431", "-"]);
    assert_eq!(
        within.compare(&observed(16_777_215.5), ComparisonRule::Exact),
        Outcome::Matched
    );
    let beyond = Capture::parse(&["-", "2=10,33554432", "-"]);
    let outcome =
        std::panic::catch_unwind(|| beyond.compare(&observed(16_777_216.), ComparisonRule::Exact));
    assert_eq!(
        outcome.ok(),
        Some(Outcome::Differs(
            "#2 content-height expected 33554432 got 2147483648 layout units, beyond a layout unit's range".into()
        ))
    );
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_column_scroll_extents() {
    use super::{attribution::Browser, corpus, departures, engine};
    let mut browser = Browser::with_args(&["--fixture-viewport"]).unwrap();
    // The last row or spanner can extend below the definite scrollport.
    for tail in [None, Some(0), Some(1), Some(10), Some(30)] {
        let last = tail.map_or_else(String::new, |height| {
            format!(" & 4>1>height:{height}px;break-inside:avoid>")
        });
        let row = format!("spanner\twidth:100px;height:32px;column-count:2;column-gap:0px;overflow:auto;padding-bottom:8px\t2>1>height:20px> & 3>1>height:40px;column-span:all>{last}\t-\t1=0,0\t-");
        let mut case = corpus::fixture("browser_columns.tsv", &row, corpus::Variant::Original);
        let observed = browser.measure(&[departures::page(&case)]).unwrap();
        if tail == Some(1) {
            assert_eq!(observed[0][&4].rects, 1);
        }
        let scroll = observed[0][&1].scroll;
        case.columns.as_mut().unwrap().scroll[0].1[0] = scroll;
        assert_eq!(
            engine::evaluate(&case, 0.),
            Outcome::Matched,
            "tail {tail:?}, browser {scroll:?}"
        );
    }
    let mut rows = 0;
    let mut failures = Vec::new();
    for entry in corpus::inventory() {
        let corpus::Input::Fixture(line, variant) = entry.input else {
            continue;
        };
        if !matches!(
            entry.id.as_str(),
            "browser_columns_aligned.tsv/padding and borders"
                | "browser_columns.tsv/balanced with a border"
                | "browser_columns.tsv/balanced with padding and border"
                | "browser_columns.tsv/D10.1 percent height under an auto height"
        ) {
            continue;
        }
        let mut case = corpus::fixture(&entry.file, &line, variant);
        let page = browser.measure(&[departures::page(&case)]).unwrap();
        for (id, expected) in &case.columns.as_ref().unwrap().scroll {
            assert_eq!(page[0][id].scroll, expected[0], "{}", entry.id);
        }
        // This family measures only getters. The ledger also compares every
        // recorded line start and border rectangle.
        let capture = case.columns.as_mut().unwrap();
        capture.lines.clear();
        capture.boxes.clear();
        let outcome = engine::evaluate(&case, 0.);
        if outcome != Outcome::Matched {
            failures.push((entry.id, outcome));
        } else {
            case.columns.as_mut().unwrap().raw_scroll = true;
            assert!(matches!(engine::evaluate(&case, 0.), Outcome::Differs(_)));
        }
        rows += 1;
    }
    assert_eq!(rows, 4);
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
#[ignore = "requires the pinned browser and font"]
fn browser_sequential_scroll_row() {
    use super::{attribution, departures, engine, generated, Node};
    let mut browser = attribution::Browser::start().unwrap();
    let mut failures = Vec::new();
    let mut changed = 0;
    for tracks in [2, 3] {
        for first in [18, 43] {
            for margin in [13, 51] {
                let mut case = generated::document_case();
                case.nodes = vec![
                    Node::view(1, None, "width:240px".into()),
                    Node::view(
                        2,
                        Some(1),
                        format!(
                            "width:120px;column-count:{tracks};column-fill:auto;overflow-y:scroll"
                        ),
                    ),
                    Node::view(3, Some(2), format!("height:{first}px")),
                    Node::view(
                        4,
                        Some(2),
                        format!("height:9px;margin-top:{margin}px;break-before:column"),
                    ),
                ];
                let measured = browser.measure(&[departures::page(&case)]).unwrap();
                let solved = engine::solved(&case).unwrap();
                let mut values = attribution::solver_values(&solved);
                let compare = |values: &std::collections::HashMap<u32, attribution::Values>| {
                    attribution::compare(
                        &[1, 2, 3, 4],
                        &measured[0],
                        values,
                        &solved.scrollers,
                        attribution::Side::Solver,
                        "solver",
                    )
                    .disagreements
                };
                failures.extend(compare(&values));
                case.nodes[3].css = format!("height:9px;margin-top:{margin}px");
                let unbroken = engine::solved(&case).unwrap();
                values.get_mut(&2).unwrap().extents[1] = Some(unbroken.nodes[&2].0[5]);
                changed += usize::from(!compare(&values).is_empty());
            }
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
    assert_eq!(changed, 8);
}

#[test]
fn columns_refuse_unrepresentable_offers_before_publishing() {
    use exact_layout::*;
    use std::num::NonZeroU16;
    let block = BoxStyle {
        display: Display::Block,
        size: [LengthValue::Px(120.), LengthValue::Px(40.)],
        ..Default::default()
    };
    let mut column = block.clone();
    column.column_style_mut().count = NonZeroU16::new(2);
    column.column_style_mut().fill = ColumnFill::Auto;
    let mut scroll = block.clone();
    scroll.display = Display::Flex;
    scroll.align_items = AlignItems::Baseline;
    scroll.overflow = [Overflow::Hidden; 2];
    let mut forced = block.clone();
    forced.column_style_mut().breaks[0] = ColumnBreak::Force;
    let mut oversized = forced.clone();
    oversized.size[1] = LengthValue::Px(60.);
    exact_layout_block::configure_button_content(&mut oversized).unwrap();
    let mut decorated = block.clone();
    decorated.padding[0] = LengthValue::Px(5.);
    let mut percent = block.clone();
    percent.size[1] = LengthValue::Percent(0.5);
    let mut button = percent.clone();
    button.display = Display::Flex;
    exact_layout_block::configure_button_content(&mut button).unwrap();
    let mut item = column.clone();
    item.size[1] = LengthValue::Auto;
    item.overflow = [Overflow::Hidden; 2];
    let mut flex = block.clone();
    flex.display = Display::Flex;
    flex.flex_direction = FlexDirection::Column;
    let mut clamped = block.clone();
    clamped.size[0] = LengthValue::Percent(0.5);
    let chains = [
        (
            "forced breaks inside nested baseline-aligned scrolling rows",
            vec![
                (0, column.clone()),
                (0, scroll.clone()),
                (1, scroll),
                (2, forced),
            ],
        ),
        (
            "forced oversized control inside a decorated column fragment",
            vec![(0, column.clone()), (0, decorated), (1, oversized)],
        ),
        (
            "intrinsic column flex item with percentage and clamped contents",
            vec![(0, flex), (0, item), (1, percent), (1, clamped)],
        ),
        (
            "percentage-sized nested button in fragmented flow",
            vec![(0, column), (0, button.clone()), (1, button)],
        ),
    ];
    let mut failures = Vec::new();
    for (reason, styles) in chains {
        let mut tree = SimpleTree::default();
        let mut keys = Vec::new();
        for (parent, style) in styles {
            keys.push(tree.insert(keys.get(parent).copied(), style));
        }
        if reason.starts_with("intrinsic") {
            tree.set_paragraph_limit(keys[3], std::num::NonZeroU32::new(1));
        }
        let mut registry = SolverRegistry::new(exact_layout_block::block_factory);
        exact_layout_flex::register_flex(&mut registry);
        exact_layout_columns::register_columns(&mut registry);
        let releases = LayoutReleases::default();
        let mut job = releases.job(1, 1, tree, registry);
        let space = ConstraintSpace::root(
            [Available::Definite(LayoutUnit::from_raw(160 * 64)); 2],
            EnvRevision(0),
        );
        job.start(keys[0], space, Solver::Block).unwrap();
        loop {
            match job.step(&mut Budget::new(4096)) {
                Poll::Yielded => continue,
                Poll::Refused(LayoutRefusal::UnsupportedFragmentation(key)) if key == reason => {
                    break
                }
                Poll::Done(_) => {
                    failures.push(format!("{reason}: published"));
                    break;
                }
                result => {
                    failures.push(format!("{reason}: {result:?}"));
                    break;
                }
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn column_breaks_that_need_an_independent_line_offer() {
    let mut failures = Vec::new();
    for (columns, paragraph, text, reason) in [
        (
            "column-count:2",
            "margin-top:27%",
            "10:42",
            "column break before the first paragraph line",
        ),
        (
            "column-count:3",
            "width:25.5px;height:127px;display:flex",
            "San Jose",
            "anonymous flex paragraph across a column break",
        ),
    ] {
        let mut case = super::generated::document_case();
        case.nodes = vec![
            super::Node::view(1, None, columns.into()),
            super::Node {
                kind: "Text".into(),
                text: text.into(),
                ..super::Node::view(2, Some(1), paragraph.into())
            },
        ];
        match super::engine::solved(&case) {
            Err(super::Outcome::Unsupported(key)) if key == reason => (),
            Err(other) => failures.push(format!("{reason}: {other:?}")),
            Ok(s) => failures.push(format!("{reason}: published {:?}", s.pieces)),
        }
        case.nodes[0].css = "column-count:1".into();
        assert!(super::engine::solved(&case).is_ok(), "one unbroken column");
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn column_cuts_refuse_unrepresentable_continuations() {
    let inventory = super::corpus::inventory();
    let mut failures = Vec::new();
    for (family, seed, turn, mode, expected) in [
        ("panes", 0x120, 0, "baseline", None),
        (
            "panes",
            0x120,
            0,
            "geometry",
            Some("balanced parallel row divided after its leading margin"),
        ),
        (
            "panes",
            0x58,
            0,
            "baseline",
            Some("baseline of a padded paragraph starting in a later scrolling column"),
        ),
        (
            "panes",
            0x58,
            1,
            "baseline",
            Some("baseline of a padded paragraph starting in a later scrolling column"),
        ),
        (
            "panes",
            0x178,
            14,
            "baseline",
            Some("baseline of a padded paragraph starting in a later scrolling column"),
        ),
        (
            "panes",
            0x178,
            15,
            "baseline",
            Some("baseline of a padded paragraph starting in a later scrolling column"),
        ),
        (
            "panes",
            0x178,
            16,
            "baseline",
            Some("baseline of a padded paragraph starting in a later scrolling column"),
        ),
        (
            "panes",
            0x64,
            0,
            "baseline",
            Some("independent forced continuation of a nested sequential column"),
        ),
        (
            "panes",
            0x64,
            0,
            "geometry",
            Some("independent forced continuation of a nested sequential column"),
        ),
        ("multicol", 0x102, 5, "baseline", None),
        (
            "panes",
            0x9e,
            1,
            "baseline",
            Some("percentage block size across a column break"),
        ),
        (
            "multicol",
            0x187,
            0,
            "baseline",
            Some("forced break inside side-by-side column items"),
        ),
        (
            "multicol",
            0x187,
            0,
            "geometry",
            Some("forced break inside side-by-side column items"),
        ),
        (
            "multicol",
            0x108,
            5,
            "baseline",
            Some("positioned inline overflow in a later scrolling column"),
        ),
        (
            "multicol",
            0x108,
            5,
            "geometry",
            Some("positioned inline overflow in a later scrolling column"),
        ),
        (
            "multicol",
            0x1b5,
            11,
            "baseline",
            Some("forced percentage paragraph in an automatic column flex item"),
        ),
        (
            "multicol",
            0x1b5,
            11,
            "geometry",
            Some("forced percentage paragraph in an automatic column flex item"),
        ),
        (
            "multicol",
            0x8,
            16,
            "baseline",
            Some("leading margin beyond an unbroken column"),
        ),
        (
            "random",
            0x2d,
            0,
            "baseline",
            Some("forced scrolling flex or grid item across a column boundary"),
        ),
        (
            "multicol",
            0x1b8,
            6,
            "baseline",
            Some("forced break inside a fragmented flex item container"),
        ),
        (
            "multicol",
            0xfd,
            1,
            "baseline",
            Some("unfilled sequential track inside a populated column"),
        ),
        (
            "panes",
            0x17d,
            18,
            "baseline",
            Some("percentage block size across a column break"),
        ),
        (
            "multicol",
            0xe3,
            1,
            "baseline",
            Some("flex or grid box after a discarded column margin"),
        ),
        (
            "multicol",
            0x14e,
            13,
            "baseline",
            Some("forced break between overlapping column flex items"),
        ),
        (
            "multicol",
            0x5c,
            9,
            "baseline",
            Some("leading margin and populated monolithic box across a column end"),
        ),
        (
            "multicol",
            0x54,
            7,
            "baseline",
            Some("line break within a paragraph of independent block size"),
        ),
        ("multicol", 0x47, 23, "baseline", None),
        (
            "panes",
            0x107,
            17,
            "baseline",
            Some("column break before the first paragraph line"),
        ),
        (
            "panes",
            0x1de,
            23,
            "baseline",
            Some("interior line break in a paragraph that fits the column"),
        ),
        (
            "multicol",
            0xe3,
            8,
            "baseline",
            Some("flex or grid box after a discarded column margin"),
        ),
        (
            "panes",
            0x56,
            1,
            "baseline",
            Some("uncut block containing an indivisible box across the column end"),
        ),
        (
            "panes",
            0x120,
            14,
            "geometry",
            Some("automatic cut through overlapping column flex items"),
        ),
        (
            "random",
            0x18d,
            5,
            "baseline",
            Some("forced break within an intrinsically sized sequential column item"),
        ),
        (
            "multicol",
            0x189,
            15,
            "baseline",
            Some("leading margin and populated monolithic box across a column end"),
        ),
        (
            "panes",
            0x6d,
            7,
            "baseline",
            Some("zero-height inline overflow in a divided block"),
        ),
        (
            "random",
            0xfd,
            4,
            "baseline",
            Some("percentage-height control sizing its own column flex item"),
        ),
        (
            "random",
            0x170,
            8,
            "baseline",
            Some("relative compound control supplying a flex item baseline"),
        ),
    ] {
        let id = format!("layout_equality/size_cache.rs/{family}/{seed:08x}/{mode}");
        let (family, seed, rounds, baseline) = super::attribution::world(&id, &inventory).unwrap();
        super::generated::walk_to(family, seed, rounds, baseline, turn, |product| {
            let source;
            let case = if family == "panes" && seed == 0x178 {
                assert!(
                    matches!(super::engine::solved(product), Err(Outcome::Unsupported(reason))
                    if reason == "flex or grid box after a discarded column margin")
                );
                let kernel = super::generated::kernel_at((family, seed, rounds, baseline), turn);
                source = super::generated::kernel_case(&kernel);
                &source
            } else {
                product
            };
            match (expected, super::engine::solved(case)) {
                (Some(reason), Err(Outcome::Unsupported(key))) if reason == key => (),
                (None, Ok(solved)) if family == "multicol" && seed == 0x47 => {
                    assert_eq!(
                        solved.pieces[&11],
                        [
                            [0., 23.296875, 101.328125, 456.703125],
                            [109.328125, 0., 101.328125, 8.890625],
                        ]
                    );
                }
                (None, Ok(_)) => (),
                (reason, Ok(_)) => {
                    failures.push(format!("{id} turn {turn}: expected {reason:?}, published"))
                }
                (reason, Err(other)) => failures.push(format!(
                    "{id} turn {turn}: expected {reason:?}, got {other:?}"
                )),
            }
        });
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn a_natural_sequential_row_keeps_the_empty_track_after_a_margin() {
    let mut case = super::generated::document_case();
    case.nodes = vec![
        super::Node::view(
            1,
            None,
            "width:320px;column-count:3;column-fill:auto".into(),
        ),
        super::Node {
            id: 2,
            parent: Some(1),
            kind: "ScrollView".into(),
            css: "height:0px;margin-top:90%".into(),
            text: String::new(),
        },
        super::Node::view(3, Some(1), "width:9.5px;column-count:3".into()),
    ];
    let solved = super::engine::solved(&case).unwrap();
    assert_eq!(solved.nodes[&1].0[3], 86.390625);
    assert_eq!(solved.nodes[&3].0[1], 86.390625);
}

#[test]
fn resolved_sequential_columns_keep_the_empty_tail_of_a_flex_paragraph() {
    let mut refused = Vec::new();
    for (family, seed, turn) in [("multicol", 0x1b7, 22), ("panes", 0x146, 23)] {
        super::generated::walk_to(
            family,
            seed,
            40,
            true,
            turn,
            |case| match super::engine::solved(case) {
                Ok(answer) => assert!(!answer.pieces.is_empty()),
                Err(why) => refused.push(format!("{family}/{seed:x} turn {turn}: {why:?}")),
            },
        );
    }
    assert!(refused.is_empty(), "{}", refused.join("\n"));
}

#[test]
fn a_single_column_flex_paragraph_splits_on_a_line_at_the_track_edge() {
    super::generated::walk_to("multicol", 0x1bd, 40, false, 7, |case| {
        let answer = super::engine::solved(case).expect("collinear paragraph and track cut");
        let lines = &answer.pieces[&8];
        assert_eq!(lines.len(), 2);
        assert_eq!((lines[0][3], lines[1][3]), (48., 24.));
    });
    super::generated::walk_to("multicol", 0x1bd, 40, false, 9, |case| {
        assert!(
            matches!(super::engine::solved(case), Err(Outcome::Unsupported(reason))
            if reason == "anonymous flex paragraph across a column break")
        );
    });
}

#[test]
fn a_balanced_row_holds_the_margin_of_a_populated_zero_height_scroller() {
    use super::{engine, generated, Node};
    for baseline in [true, false] {
        for turn in 0..=3 {
            generated::walk_to("multicol", 0x15b, 40, baseline, turn, |case| {
                let solved = engine::solved(case).unwrap();
                assert_eq!(solved.nodes[&1].0[3], 98.1875);
                assert_eq!(solved.nodes[&4].0[1], 98.1875);
            });
        }
    }
    for count in [2, 3, 4] {
        for margin in [0, 12, 36] {
            let mut case = generated::document_case();
            case.nodes = vec![
                Node::view(1, None, format!("column-count:{count}")),
                Node::view(
                    2,
                    Some(1),
                    format!("height:0;overflow-y:hidden;margin-top:{margin}px"),
                ),
                Node::view(3, Some(2), "height:5px".into()),
            ];
            let solved = engine::solved(&case).unwrap();
            assert_eq!(
                solved.nodes[&1].0[3],
                f64::from(margin),
                "{count}, {margin}"
            );
        }
    }
}

#[test]
fn a_parallel_flow_requires_an_offer_at_an_interior_forced_edge() {
    use super::{engine, generated, Node, Outcome};
    for count in [2, 3, 4] {
        for (declaration, interior) in [
            ("break-before:column", true),
            ("break-after:column", true),
            ("break-before:auto", false),
            ("position:absolute;top:0;left:0;break-before:column", false),
            ("display:none;break-before:column", false),
        ] {
            let mut case = generated::document_case();
            case.nodes = vec![
                Node::view(1, None, format!("height:140px;column-count:{count}")),
                Node::view(2, Some(1), "display:flex;height:90px".into()),
                Node::view(3, Some(2), "width:20px".into()),
                Node::view(4, Some(3), "height:10px".into()),
                Node::view(5, Some(3), format!("height:10px;{declaration}")),
                Node::view(7, Some(3), "height:10px".into()),
                Node::view(6, Some(2), "width:20px;height:90px".into()),
            ];
            let result = engine::solved(&case);
            if interior {
                assert_eq!(
                    result.err(),
                    Some(Outcome::unsupported(
                        "forced break inside side-by-side column items"
                    )),
                    "{count} {declaration}"
                );
            } else {
                assert!(result.is_ok(), "{count} {declaration}: {:?}", result.err());
            }
        }
    }
}

#[test]
fn percentage_height_with_an_indefinite_basis_keeps_the_automatic_stack() {
    use super::{engine, generated, Node};
    for count in [2, 3] {
        for height in [60, 600] {
            let mut case = generated::document_case();
            case.nodes = vec![
                Node::view(1, None, format!("column-count:{count}")),
                Node::view(2, Some(1), "height:auto".into()),
                Node::view(3, Some(2), format!("height:{height}px")),
            ];
            let automatic = engine::solved(&case).unwrap();
            for percentage in [50, 85] {
                case.nodes[1].css = format!("height:{percentage}%");
                let actual = engine::solved(&case).unwrap();
                assert_eq!(actual.pieces, automatic.pieces);
                assert_eq!(actual.nodes, automatic.nodes);
            }
        }
    }
}
