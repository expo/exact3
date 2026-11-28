use super::{column_census, engine, style_census, Case, Digest, Node, Outcome};
use exact_kernel::{
    AlignItems, Dimension, Display, FlexDirection, JustifyContent, Kernel, NodeType, Offer, Op,
    Overflow, PositionType, PropId, StyleId, StyleProps,
};

#[derive(Clone, Copy, PartialEq)]
pub enum Comparison {
    Geometry,
    Baseline,
}
struct ProofCounts {
    world: World,
    first: Vec<Op>,
    rounds: usize,
}
fn compare(
    _: &str,
    _: u64,
    rounds: usize,
    world: World,
    first: Vec<Op>,
    _: Comparison,
) -> ProofCounts {
    ProofCounts {
        world,
        first,
        rounds,
    }
}
include!(concat!(env!("OUT_DIR"), "/generators.rs"));

pub struct Reading {
    pub context: String,
    pub outcome: Outcome,
    /// The digest of the first differing turn's browser page.
    pub difference_page: Option<u64>,
    pub accepted: usize,
    pub matched: usize,
    pub units: usize,
    pub turns: usize,
    pub digest: Digest,
    pub columns: column_census::Uses,
    pub styles: style_census::Uses,
}

pub fn run(
    family: &str,
    seed: u64,
    rounds: usize,
    baseline: bool,
    observe_columns: bool,
) -> Reading {
    let mode = if baseline {
        Comparison::Baseline
    } else {
        Comparison::Geometry
    };
    let inputs = match family {
        "random" => run_random(seed, rounds, mode),
        "panes" => run_panes_counted(seed, rounds, mode),
        "multicol" => run_multicol_counted(seed, mode),
        _ => unreachable!(),
    };
    judge(inputs, observe_columns)
}

fn dimension(d: &Dimension) -> String {
    match d {
        Dimension::Points(x) => format!("{x}px"),
        Dimension::Percent(x) => format!("{x}%"),
        Dimension::Auto => "auto".into(),
        _ => panic!("new generated dimension {d:?}"),
    }
}
fn declarations(s: &StyleProps) -> String {
    let mut rows = Vec::new();
    for id in s.mask.iter() {
        use StyleId::*;
        let v = match id {
            Width => dimension(&s.width),
            Height => dimension(&s.height),
            MinHeight => dimension(&s.min_height),
            MaxWidth => dimension(&s.max_width),
            PaddingLeft => dimension(&s.padding_left),
            PaddingTop => dimension(&s.padding_top),
            MarginTop => dimension(&s.margin_top),
            MarginLeft => dimension(&s.margin_left),
            FlexBasis => dimension(&s.flex_basis),
            Left => dimension(&s.left),
            Right => dimension(&s.right),
            Top => dimension(&s.top),
            Bottom => dimension(&s.bottom),
            FlexGrow => s.flex_grow.to_string(),
            FlexShrink => s.flex_shrink.to_string(),
            Display => s.display.name().into(),
            FlexDirection => s.flex_direction.name().into(),
            JustifyContent => s.justify_content.name().into(),
            AlignItems => s.align_items.name().into(),
            PositionType => s.position_type.name().into(),
            OverflowY => s.overflow_y.name().into(),
            RowGap => s.row_gap.to_string(),
            ColumnGap => s.column_gap.to_string(),
            ColumnCount => s.column_count.to_string(),
            ColumnWidth => dimension(&s.rare.column_width),
            ColumnFill => s.column_fill.name().into(),
            BreakBefore => s.break_before.name().into(),
            BreakInside => s.break_inside.name().into(),
            BorderWidthTop => s.border_width_top.to_string(),
            BorderWidthRight => s.border_width_right.to_string(),
            BorderWidthBottom => s.border_width_bottom.to_string(),
            BorderWidthLeft => s.border_width_left.to_string(),
            BorderStyleTop => s.border_style_top.name().into(),
            BorderStyleRight => s.border_style_right.name().into(),
            BorderStyleBottom => s.border_style_bottom.name().into(),
            BorderStyleLeft => s.border_style_left.name().into(),
            Widows => s.widows.to_string(),
            Orphans => s.orphans.to_string(),
            FontSize => s.font_size.to_string(),
            LineClamp => s.line_clamp.to_string(),
            _ => panic!("unmapped generator row {id:?}"),
        };
        let name = if id == StyleId::PositionType {
            "position".into()
        } else {
            id.name().replace('_', "-")
        };
        rows.push(format!("{name}:{v}"));
    }
    rows.join(";")
}

fn kernel_case(k: &Kernel) -> Case {
    let mut case = Case {
        offer: super::definite(320., 480.),
        advance: exact_kernel::MonospaceMeasurer::default().advance_em,
        root_margins: true,
        kernel_publication: true,
        flex_root_in_viewport: true,
        // The source compares the incremental and reference publications
        // bit for bit; any difference is a difference here too.
        rule: super::ComparisonRule::Exact,
        ..Default::default()
    };
    let mut stack = vec![1];
    while let Some(id) = stack.pop() {
        let n = k.node(id).unwrap();
        stack.extend(n.children().into_iter().rev());
        case.nodes.push(Node {
            id,
            parent: n.parent,
            kind: n.node_type.name().into(),
            css: declarations(n.style),
            text: n.props.str(PropId::Text).unwrap_or("").into(),
        });
    }
    case
}

fn kernel_frames(k: &Kernel, nodes: &[Node]) -> super::Expected {
    let mut reference = k.rehydrate(Box::new(exact_kernel::MonospaceMeasurer::default()));
    reference
        .compute_layout(1, Offer::definite(320., 480.))
        .unwrap();
    nodes
        .iter()
        .map(|n| {
            let node = reference.node(n.id).unwrap();
            let f = node.frame;
            let (width, height) = node.content;
            let [top, right, bottom, left] = node.style.border_widths();
            // The browser scroll check floors the raw publication at the
            // padding box. A hidden record's zero frame keeps a zero floor.
            let width = width.max(f.width - left - right);
            let height = height.max(f.height - top - bottom);
            (
                n.id,
                [f.x, f.y, f.width, f.height, width, height].map(|e| Some(f64::from(e))),
            )
        })
        .collect()
}

fn judge(
    ProofCounts {
        mut world,
        first,
        rounds,
    }: ProofCounts,
    observe_columns: bool,
) -> Reading {
    let mut first_missing = None;
    let mut first_partial = None;
    let mut first_unit = None;
    let mut first_difference = None;
    let mut difference_page = None;
    let mut digest = Digest::new();
    let mut k = Kernel::with_monospace();
    k.apply(0, 0, &first).unwrap();
    let mut applied = 1;
    let mut accepted = 0;
    let mut matched = 0;
    let mut units = 0;
    let mut visited = 0;
    let mut context = String::new();
    let mut columns = column_census::Uses::default();
    let mut styles = style_census::Uses::default();
    let mut style_reader = style_census::Reader::default();
    for turn in 0..=rounds {
        visited += 1;
        if turn > 0 {
            world.mutate();
        }
        for batch in &world.log[applied..] {
            k.apply(0, applied as u64, batch).unwrap();
            applied += 1;
        }
        let case = kernel_case(&k);
        if observe_columns {
            columns.extend(column_census::Uses::read(&case));
            styles.extend(style_reader.read(&case, |_| false));
        }
        if turn == 0 {
            context = engine::context(&case).to_string();
        }
        let result = engine::with_expected(&case, 0., || kernel_frames(&k, &case.nodes));
        if !matches!(result, Outcome::Unsupported(_)) {
            accepted += 1;
        }
        if result == Outcome::Matched {
            matched += 1;
        }
        if matches!(result, Outcome::Unit(_)) {
            units += 1;
        }
        digest.outcome(&result);
        match result {
            Outcome::Differs(why) => {
                if first_difference.is_none() {
                    difference_page =
                        Some(super::departures::digest(&super::departures::page(&case)));
                }
                first_difference.get_or_insert_with(|| {
                    (
                        engine::context(&case).to_owned(),
                        Outcome::Differs(format!("turn {turn} {why}")),
                    )
                });
            }
            Outcome::Unsupported(why) => {
                first_missing.get_or_insert_with(|| {
                    (engine::context(&case).to_owned(), Outcome::Unsupported(why))
                });
            }
            Outcome::Partial(why) => {
                first_partial.get_or_insert_with(|| {
                    (
                        engine::context(&case).to_owned(),
                        Outcome::Partial(format!("turn {turn} {why}")),
                    )
                });
            }
            Outcome::Unit(why) => {
                first_unit.get_or_insert_with(|| {
                    (
                        engine::context(&case).to_owned(),
                        Outcome::Unit(format!("turn {turn} {why}")),
                    )
                });
            }
            Outcome::Matched => (),
            Outcome::Derived(why) => panic!("a generated world derives no field: {why}"),
            Outcome::Departs(why) => panic!("a turn is never classified a departure: {why}"),
        }
    }
    let (context, outcome) = first_difference
        .or(first_missing)
        .or(first_partial)
        .or(first_unit)
        .unwrap_or((context, Outcome::Matched));
    Reading {
        context,
        outcome,
        difference_page,
        accepted,
        matched,
        units,
        turns: visited,
        digest,
        columns,
        styles,
    }
}

#[cfg(test)]
fn sized_kernel(width: f32, height: Dimension, child: Option<(f32, f32)>) -> Kernel {
    let set_style = |id, width, height, border| {
        let mut patch = StyleProps::default();
        patch.width = Dimension::Points(width);
        patch.height = height;
        patch.flex_shrink = 0.;
        patch.display = Display::Flex;
        patch.border_width_left = border;
        patch.border_style_left = exact_kernel::BorderStyle::Solid;
        for id in [
            StyleId::Width,
            StyleId::Height,
            StyleId::FlexShrink,
            StyleId::Display,
            StyleId::BorderWidthLeft,
            StyleId::BorderStyleLeft,
        ] {
            patch.mask.set(id);
        }
        Op::SetStyle {
            id,
            patch: Box::new(patch),
        }
    };
    let create = |id| Op::CreateView {
        id,
        node_type: NodeType::View,
    };
    let mut ops = vec![
        create(1),
        set_style(1, width, height, 3.),
        Op::AttachRoot { id: 1 },
    ];
    if let Some((width, height)) = child {
        ops.extend([
            create(2),
            set_style(2, width, Dimension::Points(height), 0.),
            Op::SetChildren {
                id: 1,
                children: vec![2],
            },
        ]);
    }
    let mut k = Kernel::with_monospace();
    k.apply(0, 0, &ops).unwrap();
    k
}

#[cfg(test)]
fn evaluate(case: &Case) -> Outcome {
    engine::with_expected(case, 0., || case.expected.clone())
}

#[test]
fn generated_line_metrics_keep_the_measured_total_height() {
    let mut k = Kernel::with_monospace();
    let mut style = StyleProps::default();
    style.display = Display::Block;
    style.width = Dimension::Points(6.);
    style.font_size = 10.;
    for property in [StyleId::Display, StyleId::Width, StyleId::FontSize] {
        style.mask.set(property);
    }
    k.apply(
        0,
        0,
        &[
            Op::CreateView {
                id: 1,
                node_type: NodeType::Text,
            },
            Op::SetStyle {
                id: 1,
                patch: Box::new(style),
            },
            Op::SetProp {
                id: 1,
                prop: PropId::Text,
                value: "x".into(),
            },
            Op::AttachRoot { id: 1 },
        ],
    )
    .unwrap();
    let mut case = kernel_case(&k);
    case.expected = kernel_frames(&k, &case.nodes);
    assert_eq!(case.expected[0].1, [0., 0., 6., 12., 6., 12.].map(Some));
    assert_eq!(evaluate(&case), Outcome::Matched);
    case.kernel_publication = false;
    assert_eq!(
        evaluate(&case),
        Outcome::Differs("#1 height expected 12 got 12.015625".into())
    );
}

#[test]
fn generated_scroll_extent_uses_the_padding_edge_origin() {
    let k = sized_kernel(20., Dimension::Points(20.), Some((50., 30.)));
    let mut case = kernel_case(&k);
    case.expected = kernel_frames(&k, &case.nodes);
    assert_eq!(case.expected[0].1, [0., 0., 23., 20., 50., 30.].map(Some));
    assert_eq!(case.expected[1].1[4..], [Some(50.), Some(30.)]);
    assert_eq!(evaluate(&case), Outcome::Matched);
    case.expected[0].1[4] = Some(49.);
    assert_eq!(
        evaluate(&case),
        Outcome::Differs("#1 content-width expected 49 got 50".into())
    );
}

#[test]
fn generated_reference_keeps_its_raw_empty_extent_and_authored_percent() {
    let mut k = sized_kernel(20., Dimension::Points(20.), None);
    k.compute_layout(1, Offer::definite(320., 480.)).unwrap();
    assert_eq!(k.node(1).unwrap().content, (0., 0.));
    let case = kernel_case(&k);
    let expected = kernel_frames(&k, &case.nodes);
    assert_eq!(expected[0].1, [0., 0., 23., 20., 20., 20.].map(Some));
    assert_eq!(
        engine::with_expected(&case, 0., || expected),
        Outcome::Matched
    );

    let k = sized_kernel(20., Dimension::Percent(45.), None);
    let case = kernel_case(&k);
    let expected = kernel_frames(&k, &case.nodes);
    assert_eq!(expected[0].1[3], Some(216.));
    assert_eq!(
        engine::with_expected(&case, 0., || expected),
        Outcome::Matched
    );
}

#[test]
fn generated_root_keeps_the_kernel_margin_offset() {
    let nodes = vec![
        Node::view(
            1,
            None,
            "width:100px;height:40px;margin-top:10px;margin-left:auto;margin-right:auto".into(),
        ),
        Node::view(2, Some(1), "width:20px;height:20px".into()),
    ];
    let case = Case {
        nodes,
        root_margins: true,
        offer: super::definite(320., 480.),
        expected: vec![
            (
                1,
                [Some(110.), Some(10.), Some(100.), Some(40.), None, None],
            ),
            (2, [Some(110.), Some(10.), Some(20.), Some(20.), None, None]),
        ],
        ..Default::default()
    };
    assert_eq!(evaluate(&case), Outcome::Matched);
    let mut seeded = case;
    seeded.root_margins = false;
    assert_eq!(
        evaluate(&seeded),
        Outcome::Differs("#1 x expected 110 got 0".into())
    );
}

#[test]
fn generated_viewport_does_not_restyle_a_static_flex_root() {
    let mut k = sized_kernel(40., Dimension::Points(40.), Some((10., 10.)));
    let mut style = StyleProps::default();
    style.position_type = PositionType::Absolute;
    style.left = Dimension::Points(50.);
    style.top = Dimension::Points(7.);
    for id in [StyleId::PositionType, StyleId::Left, StyleId::Top] {
        style.mask.set(id);
    }
    k.apply(
        0,
        1,
        &[Op::SetStyle {
            id: 2,
            patch: Box::new(style),
        }],
    )
    .unwrap();
    let mut case = kernel_case(&k);
    case.expected = kernel_frames(&k, &case.nodes);
    let authored = case.expected[1].1;
    assert_eq!(authored[..4], [Some(53.), Some(7.), Some(10.), Some(10.)]);
    // Isolate placement from overflow, which the viewport also owns.
    for (_, fields) in &mut case.expected {
        fields[4..].fill(None);
    }
    assert_eq!(
        evaluate(&case),
        Outcome::Differs("#2 x expected 53 got 50".into())
    );
}

#[test]
fn generated_viewport_preserves_authored_relative_insets() {
    let mut k = sized_kernel(20., Dimension::Points(20.), None);
    let mut style = StyleProps::default();
    style.position_type = PositionType::Relative;
    style.left = Dimension::Points(13.);
    style.top = Dimension::Points(7.);
    for id in [StyleId::PositionType, StyleId::Left, StyleId::Top] {
        style.mask.set(id);
    }
    k.apply(
        0,
        1,
        &[Op::SetStyle {
            id: 1,
            patch: Box::new(style),
        }],
    )
    .unwrap();
    let mut case = kernel_case(&k);
    case.expected = kernel_frames(&k, &case.nodes);
    assert_eq!(
        evaluate(&case),
        Outcome::Differs("#1 x expected 0 got 13".into())
    );
}

#[test]
fn generated_scroll_extent_names_unsupported_projection_inputs() {
    for (css, feature) in [
        ("direction:rtl", "scroll extent writing mode"),
        ("writing-mode:vertical-rl", "scroll extent writing mode"),
        (
            "border-style-right:solid;border-width-right:3px",
            "scroll extent end border",
        ),
        (
            "border-style-bottom:solid;border-width-bottom:3px",
            "scroll extent end border",
        ),
    ] {
        let mut case = kernel_case(&sized_kernel(20., Dimension::Points(20.), None));
        case.nodes[0].css.push(';');
        case.nodes[0].css.push_str(css);
        assert_eq!(evaluate(&case), Outcome::unsupported(feature));
    }
}

#[test]
fn the_static_flex_position_aligns_the_final_auto_width() {
    let case = Case {
        nodes: vec![
            Node::view(
                1,
                None,
                "display:flex;position:relative;justify-content:flex-end;width:320px;height:80px"
                    .into(),
            ),
            Node::view(
                2,
                Some(1),
                "position:absolute;top:0;height:10px;max-width:125px".into(),
            ),
            Node::view(3, Some(2), "width:30px;height:10px".into()),
        ],
        expected: vec![
            (1, [Some(0.), Some(0.), Some(320.), Some(80.), None, None]),
            (2, [Some(290.), Some(0.), Some(30.), Some(10.), None, None]),
            (3, [Some(290.), Some(0.), Some(30.), Some(10.), None, None]),
        ],
        flex_root_in_viewport: true,
        ..Default::default()
    };
    assert_eq!(evaluate(&case), Outcome::Matched);
}

#[test]
fn generated_hidden_subtree_keeps_zero_geometry_at_its_parent_origin() {
    let mut k = sized_kernel(40., Dimension::Points(40.), Some((20., 20.)));
    let mut root = StyleProps::default();
    root.display = Display::Block;
    root.margin_top = Dimension::Points(9.);
    root.margin_left = Dimension::Points(7.);
    for id in [StyleId::Display, StyleId::MarginTop, StyleId::MarginLeft] {
        root.mask.set(id);
    }
    let mut hidden = StyleProps::default();
    hidden.display = Display::None;
    hidden.mask.set(StyleId::Display);
    k.apply(
        0,
        1,
        &[
            Op::CreateView {
                id: 3,
                node_type: NodeType::View,
            },
            Op::SetStyle {
                id: 1,
                patch: Box::new(root),
            },
            Op::SetStyle {
                id: 2,
                patch: Box::new(hidden),
            },
            Op::SetChildren {
                id: 2,
                children: vec![3],
            },
        ],
    )
    .unwrap();
    let mut case = kernel_case(&k);
    case.expected = kernel_frames(&k, &case.nodes);
    assert_eq!(evaluate(&case), Outcome::Matched);
    case.expected.remove(0);
    case.kernel_publication = false;
    assert_eq!(
        evaluate(&case),
        Outcome::Differs("#2 x expected 7 got absent".into())
    );
    case.kernel_publication = true;
    case.expected[1].1[4] = Some(1.);
    assert_eq!(
        evaluate(&case),
        Outcome::Differs("#3 content-width expected 1 got 0".into())
    );
}

#[test]
fn unchanged_first_difference_cannot_hide_a_later_turn_change() {
    let record = |later| {
        let first = Outcome::Differs("first geometry differs".into());
        let mut digest = Digest::new();
        digest.outcome(&first);
        digest.outcome(&later);
        super::ledger_record("world", &first, Some(&digest))
    };
    let matching = record(Outcome::Matched);
    let differing = record(Outcome::Differs("later geometry differs".into()));
    assert_ne!(matching, differing);
    assert_ne!(
        differing,
        record(Outcome::Unsupported("later input".into()))
    );
}

/// Prints one generated world's case at one turn, with the recording's frame
/// a node (x, y, width, height, content width, content height) and the
/// replay's outcome: where a reduction to a browser control starts. Set
/// `EXACT_PARITY_WORLD` to `<family> <hex seed> <turn> <baseline|geometry>`.
#[test]
#[ignore = "an instrument: set EXACT_PARITY_WORLD"]
fn print_world_turn() {
    let spec = std::env::var("EXACT_PARITY_WORLD").expect("set EXACT_PARITY_WORLD");
    let fields: Vec<&str> = spec.split_whitespace().collect();
    let [family, seed, turn, mode] = fields[..] else {
        panic!("expected <family> <hex seed> <turn> <baseline|geometry>")
    };
    let seed = u64::from_str_radix(seed, 16).unwrap();
    let turn: usize = turn.parse().unwrap();
    let mode = if mode == "baseline" {
        Comparison::Baseline
    } else {
        Comparison::Geometry
    };
    let ProofCounts {
        mut world, first, ..
    } = match family {
        "random" => run_random(seed, 40, mode),
        "panes" => run_panes_counted(seed, 40, mode),
        _ => run_multicol_counted(seed, mode),
    };
    let mut k = Kernel::with_monospace();
    k.apply(0, 0, &first).unwrap();
    let mut applied = 1;
    for t in 0..=turn {
        if t > 0 {
            world.mutate();
        }
        for batch in &world.log[applied..] {
            k.apply(0, applied as u64, batch).unwrap();
            applied += 1;
        }
    }
    let case = kernel_case(&k);
    let expected = kernel_frames(&k, &case.nodes);
    for (n, (_, frame)) in case.nodes.iter().zip(&expected) {
        println!(
            "{} parent={:?} {} css={} text={:?} recorded={:?}",
            n.id, n.parent, n.kind, n.css, n.text, frame
        );
    }
    println!(
        "{:?}",
        engine::with_expected(&case, 0., || kernel_frames(&k, &case.nodes))
    );
    let page = super::departures::page(&case);
    println!("page {:016x} {page}", super::departures::digest(&page));
}
