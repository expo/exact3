use super::{engine, Case, Digest, Node, Outcome};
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
    pub accepted: usize,
    pub matched: usize,
    pub turns: usize,
    pub digest: Digest,
}

pub fn run(family: &str, seed: u64, rounds: usize, baseline: bool) -> Reading {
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
    judge(inputs)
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
            BorderWidthLeft => s.border_width_left.to_string(),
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

fn judge(
    ProofCounts {
        mut world,
        first,
        rounds,
    }: ProofCounts,
) -> Reading {
    let mut first_missing = None;
    let mut first_partial = None;
    let mut first_difference = None;
    let mut digest = Digest::new();
    let mut k = Kernel::with_monospace();
    k.apply(0, 0, &first).unwrap();
    let mut applied = 1;
    let mut accepted = 0;
    let mut matched = 0;
    let mut visited = 0;
    let mut context = String::new();
    for turn in 0..=rounds {
        visited += 1;
        if turn > 0 {
            world.mutate();
        }
        for batch in &world.log[applied..] {
            k.apply(0, applied as u64, batch).unwrap();
            applied += 1;
        }
        let mut case = Case {
            offer: super::definite(320., 480.),
            advance: 0.6,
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
        if turn == 0 {
            context = engine::context(&case).to_string();
        }
        let result = engine::with_expected(&case, 0., || {
            let mut reference = k.rehydrate(Box::new(exact_kernel::MonospaceMeasurer::default()));
            reference
                .compute_layout(1, Offer::definite(320., 480.))
                .unwrap();
            case.nodes
                .iter()
                .map(|n| {
                    let node = reference.node(n.id).unwrap();
                    let f = node.frame;
                    let (width, height) = node.content;
                    (
                        n.id,
                        [f.x, f.y, f.width, f.height, width, height].map(|e| Some(f64::from(e))),
                    )
                })
                .collect()
        });
        if !matches!(result, Outcome::Unsupported(_)) {
            accepted += 1;
        }
        if result == Outcome::Matched {
            matched += 1;
        }
        digest.outcome(&result);
        match result {
            Outcome::Differs(why) => {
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
            Outcome::Matched => (),
        }
    }
    let (context, outcome) = first_difference
        .or(first_missing)
        .or(first_partial)
        .unwrap_or((context, Outcome::Matched));
    Reading {
        context,
        outcome,
        accepted,
        matched,
        turns: visited,
        digest,
    }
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
