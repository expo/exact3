//! A limit is evidence only when removing it restores lines in that paragraph.
use super::{attribution, corpus, engine, generated, Case};
use std::collections::BTreeMap;

#[path = "replaced_paragraph.rs"]
pub(crate) mod replaced_paragraph;

#[derive(Debug, Default)]
pub struct Effect {
    /// Paragraph, kept lines, and lines with just this limit removed.
    witness: Option<(u32, usize, usize)>,
    own_box: bool,
    delta: Option<f64>,
    pub cause: Option<&'static str>,
}

pub fn effect(case: &Case, difference: Option<&str>) -> Effect {
    if !case.recording_clamp {
        return Effect::default();
    }
    let actual = engine::solved(case).expect("the compared turn was accepted");
    Controls::default().observed(case, &actual, difference)
}

/// One unclamped publication per paragraph in this document.
#[derive(Default)]
pub struct Controls(BTreeMap<u32, Result<engine::Solved, super::Outcome>>);

impl Controls {
    pub fn observed(
        &mut self,
        case: &Case,
        actual: &engine::Solved,
        difference: Option<&str>,
    ) -> Effect {
        let field = difference.map(|d| {
            let (node, rest) = d.split_once(' ').unwrap();
            let id = node.strip_prefix('#').unwrap().parse::<u32>().unwrap();
            (id, rest.split_once(" expected ").unwrap().0)
        });
        let mut effect = Effect::default();
        for (&paragraph, &lines) in &actual.lines {
            let full = self.0.entry(paragraph).or_insert_with(|| {
                let mut control = attribution::clone_case(case);
                control.disabled_paragraph_limit = Some(paragraph);
                engine::solved(&control)
            });
            let Ok(full) = full else {
                continue;
            };
            let unbounded = full.lines.get(&paragraph).copied().unwrap_or_default();
            if lines >= unbounded {
                continue;
            }
            effect.witness = Some((paragraph, lines, unbounded));
            if let Some((id, field)) = field {
                let Some((kept, restored)) = actual.field(id, field).zip(full.field(id, field))
                else {
                    continue;
                };
                if kept == restored {
                    continue;
                }
                effect.delta = Some(restored - kept);
                effect.own_box = id == paragraph;
                effect.cause = Some(match field {
                    "height" | "content-height" if id == paragraph => "paragraph height",
                    "width" | "content-width" | "scrollport width" => "width",
                    _ => "other geometry",
                });
            } else {
                effect.cause = Some("agrees");
            }
            if effect.cause.is_some() {
                break;
            }
        }
        effect
    }
}

/// Compare the same field before and after removing the limit in the
/// recording engine. Its padding-box floor is the one used by the ledger.
fn recorded_delta(
    world: (&str, u64, usize, bool),
    turn: usize,
    paragraph: u32,
    difference: &str,
) -> f64 {
    use exact_kernel::{Kernel, Offer, Op, StyleId, StyleProps};
    let (id, rest) = difference
        .strip_prefix('#')
        .unwrap()
        .split_once(' ')
        .unwrap();
    let id = id.parse().unwrap();
    let field = rest.split_once(" expected ").unwrap().0;
    let read = |world: &Kernel| {
        let mut k = world.rehydrate(Box::new(exact_kernel::MonospaceMeasurer::default()));
        k.compute_layout(1, Offer::definite(320., 480.)).unwrap();
        let node = k.node(id).unwrap();
        let [top, right, bottom, left] = node.style.border_widths();
        let frame = node.frame;
        let port = [frame.width - left - right, frame.height - top - bottom];
        f64::from(match field {
            "x" => frame.x,
            "y" => frame.y,
            "width" => frame.width,
            "height" => frame.height,
            "content-width" => node.content.0.max(port[0]),
            "content-height" => node.content.1.max(port[1]),
            "scrollport width" => port[0],
            "scrollport height" => port[1],
            "scrollport x" => left,
            "scrollport y" => top,
            "overflow x" | "overflow y" => 0.,
            "fragments" => 1.,
            _ => panic!("unknown field {field}"),
        })
    };
    let mut kernel = generated::kernel_at(world, turn);
    let kept = read(&kernel);
    let expected: f64 = rest
        .split_once(" expected ")
        .unwrap()
        .1
        .split_whitespace()
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(
        kept, expected,
        "the clamped recording must reproduce the ledger field"
    );
    let mut patch = Box::<StyleProps>::default();
    patch.mask.set(StyleId::LineClamp);
    kernel
        .apply(
            0,
            (turn + 1) as u64,
            &[Op::SetStyle {
                id: paragraph,
                patch,
            }],
        )
        .unwrap();
    read(&kernel) - kept
}

/// The earlier difference must still name a source field with the same
/// value. A field that was equal or within its recording unit proves no repair.
pub(super) fn prior_source_edge<'a>(
    difference: &'a str,
    expected: &super::Expected,
) -> Option<(u32, &'a str, f64, f64)> {
    let edge = difference
        .split_once(" #")
        .map_or(difference, |(_, edge)| edge);
    let (id, rest) = edge.trim_start_matches('#').split_once(' ')?;
    let id: u32 = id.parse().ok()?;
    let (field, values) = rest.split_once(" expected ")?;
    let axis = super::agreements::EDGES
        .iter()
        .position(|f| f.name() == field)?;
    let (wanted, previous) = values.split_once(" got ")?;
    let (wanted, previous): (f64, f64) = (wanted.parse().ok()?, previous.parse().ok()?);
    let current = expected.iter().find(|(node, _)| *node == id)?.1[axis]?;
    // A content extent's field verdict is the scroll-size comparison's.
    let differed = if axis >= 4 {
        let extent = super::scroll_size::units(previous)?;
        let recorded = super::scroll_size::Recorded::Extent(wanted);
        super::scroll_size::judge(
            super::scroll_size::Site::PriorExtent,
            recorded,
            extent,
            None,
        )
        .field
            == super::scroll_size::Field::None
    } else {
        previous as f32 != wanted as f32 && !super::ComparisonRule::recording_unit(previous, wanted)
    };
    (current == wanted && differed).then_some((id, field, wanted, previous))
}

fn repaired_partial(case: &corpus::RecordedCase, difference: &str) -> bool {
    let Some((id, field, _, _)) = prior_source_edge(difference, &case.expected) else {
        return false;
    };
    let mut fields = super::agreements::Fields::default();
    matches!(
        engine::fixture_fields(case, 0., None, &mut fields),
        super::Outcome::Partial(_)
    ) && fields.contains(id, 0, field)
}

fn repaired_hidden_origin(
    browser: &mut attribution::Browser,
    drawn: &attribution::Drawn,
    solved: &engine::Solved,
    difference: &str,
) -> bool {
    let Some((id, field @ ("x" | "y"), wanted, previous)) =
        prior_source_edge(difference, &drawn.expected)
    else {
        return false;
    };
    let Some(current) = solved.field(id, field) else {
        return false;
    };
    if current as f32 != wanted as f32 && !super::ComparisonRule::recording_unit(current, wanted) {
        return false;
    }
    let Some(parent) = drawn
        .case
        .nodes
        .iter()
        .find(|n| n.id == id)
        .and_then(|n| n.parent)
    else {
        return false;
    };
    let pages = browser.measure(std::slice::from_ref(&drawn.page)).unwrap();
    let page = &pages[0];
    let axis = usize::from(field == "y");
    page.get(&id).is_some_and(|b| b.rects == 0)
        && page
            .get(&parent)
            .and_then(|b| b.frame)
            .is_some_and(|r| r[axis] == previous)
        && super::document::check(&drawn.case, page).is_empty()
        && attribution::attribute_one(drawn, page)
            .browser_solver
            .is_empty()
}

#[test]
fn a_partial_can_clear_only_a_recorded_and_repaired_field() {
    let source = corpus::inventory().into_iter().find(|entry| entry.id ==
        "browser_flex.rs/173/display:grid;grid-template-rows:200px;align-items:end;width:100px;height:100px").unwrap();
    let corpus::Input::Rust(row) = source.input else {
        unreachable!()
    };
    let case = corpus::rust_case(&row);
    assert!(repaired_partial(
        &case,
        "#1 content-width expected 100 got 200"
    ));
    assert!(!repaired_partial(
        &case,
        "#1 content-width expected 200 got 100"
    ));
    assert!(!repaired_partial(&case, "#1 width expected 100 got 200"));
    assert!(!repaired_partial(
        &case,
        "#1 content-width expected 100 got 100"
    ));
}

pub(super) fn same_page_getter(expected: f64, observed: f64) -> bool {
    use super::scroll_size::{judge, units, Recorded, Scroll, Site};
    expected.fract() == 0.
        && observed.fract() == 0.
        && units(observed).is_some_and(|extent| {
            judge(
                Site::RedrawnGetter,
                Recorded::Getter(expected as i64),
                extent,
                None,
            )
            .scroll
                == Scroll::Agrees
        })
}

fn prior_field(
    field: &str,
    boxes: &std::collections::HashMap<u32, attribution::Measured>,
    expected: f64,
) -> bool {
    attribution::browser_value(field, boxes).is_ok_and(|(observed, precision)| {
        if matches!(precision, attribution::Reading::WholePixel(_)) {
            same_page_getter(expected, observed)
        } else {
            observed == expected
        }
    })
}

/// A held product input has an independently drawn refusal. Its historical
/// verdict still binds the earlier page on which that field was measured.
fn held_product_refusal(
    browser: &mut attribution::Browser,
    id: &str,
    world: (&str, u64, usize, bool),
    detail: &str,
    earlier: &str,
) -> bool {
    let Some((turn, reason)) = detail
        .strip_prefix("turn ")
        .and_then(|d| d.split_once(" product input: "))
    else {
        return false;
    };
    let turn = turn.parse().unwrap();
    if super::replaced_inputs::named(id).at(turn) != super::replaced_inputs::Encoding::Kernel {
        return false;
    }
    let product = attribution::draw(id, world, turn, None);
    if !matches!(engine::solved(&product.case), Err(super::Outcome::Unsupported(r)) if r == reason)
    {
        return false;
    }
    let key = format!(
        "{id}\t{turn}\t{:016x}\t",
        super::departures::digest(&product.page)
    );
    let pending = super::floor::live(&super::ledger_path().with_file_name("replaced-pending.tsv"));
    if !pending.lines().any(|r| {
        r.starts_with(&key) && r.split('\t').nth(6) == Some(format!("{reason:?}").as_str())
    }) {
        return false;
    }
    let prior = attribution::difference_turn(earlier).unwrap();
    let kernel = generated::kernel_at(world, prior);
    let case = generated::kernel_case(&kernel);
    let measured = browser.measure(&[super::departures::page(&case)]).unwrap();
    if let Some((field, value)) = earlier.split_once("; browser ") {
        let (value, _) = value.split_once("; control ").unwrap();
        prior_field(field, &measured[0], value.parse().unwrap())
    } else {
        matches!(
            attribution::at_field(earlier, &measured[0]),
            attribution::AtField::Read { .. }
        )
    }
}

#[test]
#[ignore = "replays the recording-only cases against their unclamped controls"]
fn every_recording_comparison_has_a_line_removed_at_its_difference() {
    let output = std::process::Command::new("git")
        .args(["show", "22d0e6dd2:layout/parity/ledger.tsv"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let base = String::from_utf8(output.stdout).unwrap();
    let by_id: BTreeMap<_, _> = base
        .lines()
        .skip(1)
        .map(|r| r.split_once('\t').unwrap())
        .collect();
    let entries = corpus::inventory();
    let mut counts = BTreeMap::new();
    let mut changes = BTreeMap::new();
    let mut failures = 0;
    let mut browser = None;
    for line in std::fs::read_to_string(super::ledger_path())
        .unwrap()
        .lines()
        .skip(1)
    {
        let mut fields = line.split('\t');
        let id = fields.next().unwrap();
        let class = fields.next().unwrap();
        let detail = fields.next().unwrap_or_default();
        let old = by_id[id].split("\tturns=").next().unwrap();
        if matches!(old.split('\t').next(), Some("differs" | "departs"))
            && !matches!(class, "differs" | "departs" | "matched" | "recording")
        {
            let difference = old.split_once('\t').unwrap().1;
            let entry = entries.iter().find(|e| e.id == id).unwrap();
            let prior_difference = old.starts_with("differs\t");
            let verified = match &entry.input {
                corpus::Input::Rust(row) if class == "partial" && prior_difference => {
                    repaired_partial(&corpus::rust_case(row), difference)
                }
                corpus::Input::Fixture(row, variant)
                    if class == "unsupported" && entry.file == "browser_columns.tsv" =>
                {
                    let c = corpus::fixture(&entry.file, row, *variant);
                    c.columns
                        .as_ref()
                        .is_some_and(|capture| capture.divides_text(&c))
                        && matches!(engine::solved(&c), Err(super::Outcome::Unsupported(reason))
                            if reason == "anonymous flex paragraph across a column break")
                }
                corpus::Input::Generated(f, seed, rounds, baseline)
                    if class == "unsupported" && detail.contains(" product input: ") =>
                {
                    let browser =
                        browser.get_or_insert_with(|| attribution::Browser::start().unwrap());
                    held_product_refusal(
                        browser,
                        id,
                        (f, *seed, *rounds, *baseline),
                        detail,
                        difference,
                    )
                }
                corpus::Input::Generated(f, seed, rounds, baseline) if class == "unsupported" => {
                    let turn = attribution::difference_turn(difference).unwrap();
                    let drawn = attribution::draw(id, (f, *seed, *rounds, *baseline), turn, None);
                    let browser =
                        browser.get_or_insert_with(|| attribution::Browser::start().unwrap());
                    match engine::solved(&drawn.case) {
                        Err(super::Outcome::Unsupported(reason))
                            if matches!(
                                reason.as_str(),
                                "leading margin beyond an unbroken column"
                                    | "flex or grid box after a discarded column margin"
                            ) =>
                        {
                            let page = browser.measure(&[drawn.page]).unwrap();
                            if let Some((field, prior)) = difference.split_once("; browser ") {
                                let (prior, _) = prior.split_once("; control ").unwrap();
                                prior_field(field, &page[0], prior.parse().unwrap())
                            } else {
                                matches!(
                                    attribution::at_field(difference, &page[0]),
                                    attribution::AtField::Read { .. }
                                )
                            }
                        }
                        Ok(solved) => {
                            prior_difference
                                && repaired_hidden_origin(browser, &drawn, &solved, difference)
                                || super::columns::confirmed_division(browser, drawn)
                        }
                        _ => false,
                    }
                }
                _ => false,
            };
            if !verified {
                failures += 1;
                println!("{id} lost its browser verdict: {old} to {class}");
            }
        }
        if class != "recording" {
            continue;
        }
        let (family, seed, rounds, baseline) = attribution::world(id, &entries).unwrap();
        let mut observed = Effect::default();
        if let Some(diff) = detail.strip_prefix("differs turn ") {
            let (turn, difference) = diff.split_once(' ').unwrap();
            generated::walk_to(
                family,
                seed,
                rounds,
                baseline,
                turn.parse().unwrap(),
                |case| {
                    observed = effect(case, Some(difference));
                    if let Some((paragraph, _, _)) = observed.witness {
                        let delta = recorded_delta(
                            (family, seed, rounds, baseline),
                            turn.parse().unwrap(),
                            paragraph,
                            difference,
                        );
                        if let Some(solver) = observed.delta {
                            let agreement = if delta == solver {
                                "equal change"
                            } else if delta == 0. {
                                "solver only"
                            } else {
                                "unequal changes"
                            };
                            *changes
                                .entry((observed.cause.unwrap(), agreement))
                                .or_insert(0) += 1;
                            println!(
                                "{id} {} recording change {delta} solver change {solver}",
                                observed.cause.unwrap()
                            );
                        }
                    }
                },
            );
        } else {
            assert!(detail.starts_with("matched"));
            generated::walk(family, seed, rounds, baseline, |_, case, _| {
                if observed.cause.is_none() && engine::solved(case).is_ok() {
                    observed = effect(case, None);
                }
            });
        }
        println!("{id}\t{old}\t{detail}\t{observed:?}");
        *counts
            .entry((observed.witness.is_some(), observed.own_box, observed.cause))
            .or_insert(0) += 1;
        failures += usize::from(observed.cause.is_none());
    }
    println!("recording controls {counts:?}; field changes {changes:?}");
    assert_eq!(failures, 0, "recording comparisons without a causal clamp");
}

#[test]
fn intrinsic_paragraph_width_comes_from_the_kept_lines() {
    use super::Node;
    use exact_kernel::{
        AxisOffer, FromStyleRows as _, MonospaceMeasurer, StyleProps, TextMeasureRequest,
        TextMeasurer, TextRun, TextStyle, WhiteSpace,
    };
    let recorded = |limit| {
        let mut style = StyleProps::default();
        style.font_size = 10.;
        style.white_space = WhiteSpace::Pre;
        style.line_clamp = limit;
        let runs = [TextRun::new("xx\nxxxxxxxx", TextStyle::from_style(&style))];
        let request = TextMeasureRequest {
            runs: &runs,
            paragraph: exact_kernel::text::Paragraph::from_style(&style),
            width: AxisOffer::MaxContent,
            height: AxisOffer::MaxContent,
            exclusions: &[],
            atoms: Default::default(),
        };
        f64::from(MonospaceMeasurer::default().measure(&request).width)
    };
    let expected = (recorded(1), recorded(0));
    assert_eq!(expected, (12., 48.));
    let mut failures = Vec::new();
    for (name, parent, child) in [
        ("shrink-to-fit", "display:inline-block", ""),
        ("float", "float:left", ""),
        ("positioned", "position:absolute", ""),
        ("flex row", "display:flex;position:absolute", "flex-grow:1"),
    ] {
        let mut case = generated::document_case();
        case.nodes = vec![
            Node::view(
                1,
                None,
                "display:block;position:relative;width:200px".into(),
            ),
            Node::view(2, Some(1), parent.into()),
            Node {
                id: 3,
                parent: Some(2),
                kind: "Text".into(),
                css: format!("display:block;font-size:10px;white-space:pre;{child};line-clamp:1"),
                text: "xx\nxxxxxxxx".into(),
            },
        ];
        // The recording measures two advances on the kept line, eight without the limit.
        let width = |case: &Case| engine::solved(case).unwrap().nodes[&2].0[2];
        let kept = width(&case);
        case.disabled_paragraph_limit = Some(3);
        let full = width(&case);
        if (kept, full) != expected {
            failures.push((name, kept, full));
        }
    }
    assert!(failures.is_empty(), "{failures:?}");
}

#[test]
fn only_removed_lines_and_affected_boxes_supply_recording_evidence() {
    use super::Node;
    let mut case = generated::document_case();
    case.recording_clamp = true;
    case.nodes = vec![
        Node::view(1, None, "width:160px;position:relative".into()),
        Node {
            kind: "Text".into(),
            text: "first\nsecond".into(),
            ..Node::view(2, Some(1), String::new())
        },
        Node::view(3, Some(1), "height:10px".into()),
        Node::view(
            4,
            Some(1),
            "position:absolute;left:0px;top:0px;width:20px;height:20px".into(),
        ),
    ];
    for (display, limit, active) in [("block", 1, true), ("block", 2, false), ("none", 1, false)] {
        case.nodes[1].css = format!("display:{display};white-space:pre;line-clamp:{limit}");
        let own = effect(&case, Some("#2 height expected 0 got 1"));
        let sibling = effect(&case, Some("#3 y expected 0 got 1"));
        let unrelated = effect(&case, Some("#4 width expected 0 got 1"));
        assert_eq!(own.cause, active.then_some("paragraph height"));
        assert_eq!(own.own_box, active);
        assert_eq!(sibling.cause, active.then_some("other geometry"));
        assert_eq!(unrelated.cause, None);
        assert_eq!(effect(&case, Some("#3 x expected 4 got 0")).cause, None);
        assert_eq!(effect(&case, Some("#2 width expected 4 got 0")).cause, None);
        assert_eq!(unrelated.witness, active.then_some((2, 1, 2)));
    }
}

fn within_layout_bound(turns: usize, layouts: usize, most_per_turn: usize) -> bool {
    layouts <= turns && most_per_turn <= 1
}

#[test]
fn replay_lays_out_each_generated_turn_at_most_once() {
    let stored = super::clamp_verdicts::load();
    for size in [1, 8] {
        let start = std::time::Instant::now();
        let (mut turns, mut layouts, mut peak) = (0, 0, 0);
        for seed in 1..=size {
            let id = format!("layout_equality/size_cache.rs/panes/{seed:08x}/geometry");
            let world = generated::Replay::default().run(
                ("panes", seed, 40, false),
                false,
                stored.get(&id),
                None,
            );
            turns += world.turns;
            layouts += world.layouts;
            peak = peak.max(world.most_layouts_per_turn);
        }
        println!(
            "{size} cases, {turns} turns, {layouts} layouts, peak {peak}, {:?}",
            start.elapsed()
        );
        assert!(
            layouts > 0 && within_layout_bound(turns, layouts, peak),
            "{layouts} layouts, {turns} turns, peak {peak}"
        );
    }

    let mut case = generated::document_case();
    case.nodes
        .push(super::Node::view(1, None, "width:10px".into()));
    for _ in 0..2 {
        engine::solved(&case).unwrap();
    }
    assert!(!within_layout_bound(
        1,
        case.layout_starts.get(),
        case.layout_starts.get()
    ));
}
