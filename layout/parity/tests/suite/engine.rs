use super::{style::*, Case, ComparisonRule, Outcome};
use exact_layout::*;
use exact_layout_grid::{GridFrame, GridOptions};
use std::{
    collections::{HashMap, HashSet},
    panic::{catch_unwind, AssertUnwindSafe},
    rc::Rc,
};

pub fn missing_kind(kind: &str) -> Option<&'static str> {
    match kind {
        "View" | "Text" => None,
        "Canvas" | "Svg" | "WebView" | "Video" | "Image" => Some("replaced-leaf"),
        "TextInput" | "Pressable" | "Control" => Some("control"),
        "ScrollView" => Some("scroll-container"),
        kind => panic!("unmapped node kind {kind}"),
    }
}

pub fn context(case: &Case) -> &'static str {
    if case.extra == "paint-order" {
        return "other";
    }
    if case
        .nodes
        .iter()
        .any(|n| missing_kind(&n.kind) == Some("control"))
    {
        return "controls";
    }
    if case
        .nodes
        .iter()
        .any(|n| missing_kind(&n.kind) == Some("replaced-leaf"))
    {
        return "replaced";
    }
    let has = |key| {
        case.nodes
            .iter()
            .any(|n| n.css.split(';').any(|d| d.starts_with(key)))
    };
    if has("position:sticky") {
        "sticky"
    } else if has("column-count:") || has("column-width:") {
        "columns"
    } else if has("position:absolute") || has("position:fixed") {
        "positioned"
    } else if has("display:grid") || has("display:inline-grid") {
        "grid"
    } else if has("display:flex") || has("display:inline-flex") {
        "flex"
    } else if case.nodes.iter().any(|n| !n.text.is_empty()) {
        "inline"
    } else {
        "block"
    }
}

// A face keeps its font size apart from its line strut height.
#[derive(Clone, Copy)]
struct Face {
    size: f32,
    height: f32,
    advance: f32,
}

struct Metrics(Rc<Vec<Face>>);

impl Shaper for Metrics {
    fn metrics(&mut self, font: FontId) -> FontMetrics {
        let face = self.0[font.0 as usize];
        let mut metrics = DeterministicShaper { em: face.height }.metrics(font);
        metrics.x_height = face.size * 0.5;
        metrics
    }
    fn shape(&mut self, _: &ShapeRequest<'_>) -> ShapedRun {
        unreachable!("shape requests are batched")
    }
    fn fallback(
        &mut self,
        text: &str,
        style: &FontStyle,
        _: Lang,
    ) -> Vec<(std::ops::Range<usize>, FontId)> {
        vec![(0..text.len(), style.font)]
    }
    fn word_boundaries(&mut self, _: &str, _: Lang) -> Option<Segmentation> {
        None
    }
    fn capabilities(&self) -> ShaperCapabilities {
        DeterministicShaper::default().capabilities()
    }
}

fn solver(s: &BoxStyle) -> Solver {
    match s.display {
        Display::Flex | Display::InlineFlex => Solver::Flex,
        Display::Grid | Display::InlineGrid => Solver::Grid,
        _ => Solver::Block,
    }
}

#[derive(Clone, Copy)]
struct Geometry {
    edges: [f64; 6],
    content_origin: [f64; 2],
    first_line_y: Option<f64>,
}

struct Frames {
    nodes: HashMap<u32, Geometry>,
    anonymous: HashMap<u32, Geometry>,
}

const GEOMETRY_FIELDS: [&str; 6] = [
    "x",
    "y",
    "width",
    "height",
    "content-width",
    "content-height",
];
const ITEM_EDGES: [&str; 4] = ["item x", "item y", "item width", "item height"];

fn geometry(arena: &FragmentArena, f: &Fragment, x: f64, y: f64, read_line: bool) -> Geometry {
    let first_line_y = f.lines.filter(|_| read_line).map(|id| {
        let bytes = arena.lines(id);
        // Two pairs of u64 range endpoints and the inline coordinate precede block.
        let raw = i32::from_le_bytes(bytes[36..40].try_into().unwrap());
        y + LayoutUnit::from_raw(raw).to_f64()
    });
    Geometry {
        edges: [
            x,
            y,
            f.size.width.to_f64(),
            f.size.height.to_f64(),
            f.overflow.x.to_f64() + f.overflow.width.to_f64(),
            f.overflow.y.to_f64() + f.overflow.height.to_f64(),
        ],
        content_origin: [
            x + f.padding.left.to_f64() + f.border.left.to_f64(),
            y + f.padding.top.to_f64() + f.border.top.to_f64(),
        ],
        first_line_y,
    }
}

pub fn evaluate(case: &Case, shift: f64) -> Outcome {
    with_expected(case, shift, || case.expected.clone())
}

pub fn with_expected(
    case: &Case,
    shift: f64,
    expected: impl FnOnce() -> super::Expected,
) -> Outcome {
    judge(
        case,
        expected,
        |registry| registry,
        |expected, frames| compare(case, expected, &frames, shift),
    )
}

fn judge(
    case: &Case,
    expected: impl FnOnce() -> super::Expected,
    configure: impl FnOnce(SolverRegistry) -> SolverRegistry,
    compare_frames: impl FnOnce(&super::Expected, Frames) -> Outcome,
) -> Outcome {
    if !case.extra.is_empty() {
        return Outcome::Unsupported(case.extra.clone());
    }
    let mut tree = SimpleTree::default();
    let mut keys = HashMap::new();
    let mut anonymous = HashMap::new();
    let mut computed = HashMap::new();
    let mut fonts = HashMap::new();
    let mut faces = Vec::new();
    let mut grid_options = HashMap::<NodeKey, GridOptions>::new();
    let mut root = None;
    let mut root_solver = Solver::Block;
    for node in &case.nodes {
        if let Some(reason) = missing_kind(&node.kind) {
            return Outcome::unsupported(reason);
        }
        let parent = node.parent.map(|p| keys[&p]);
        let mut computed_style = match compute(
            &node.css,
            node.parent.map(|p| &computed[&p]),
            &mut tree.calc,
        ) {
            Ok(s) => s,
            Err(reason) => return Outcome::unsupported(reason),
        };
        let t = &mut computed_style.text;
        let height = t
            .line_height
            .map_or(t.font.size * 1.2, |v| v.to_f64() as f32);
        t.font.font = *fonts
            .entry((t.font.size.to_bits(), height.to_bits()))
            .or_insert_with(|| {
                let id = FontId(
                    faces
                        .len()
                        .try_into()
                        .expect("case has too many distinct faces"),
                );
                faces.push(Face {
                    size: t.font.size,
                    height,
                    advance: t.font.size * case.advance,
                });
                id
            });
        let text_style = t.clone();
        let s = &computed_style.style;
        let parent =
            if parent.is_none() && matches!(s.position, Position::Absolute | Position::Fixed) {
                // A positioned document root is laid out in the viewport's containing block.
                let mut viewport = BoxStyle {
                    display: Display::Block,
                    position: Position::Relative,
                    ..Default::default()
                };
                viewport.size = case.offer.map(|a| match a {
                    Available::Definite(v) => LengthValue::Px(v.to_f64() as f32),
                    _ => LengthValue::Auto,
                });
                let cb = tree.insert(None, viewport);
                root = Some(cb);
                Some(cb)
            } else {
                parent
            };
        let key = tree.insert(parent, s.clone());
        if let Some((parent_id, parent_key)) = node.parent.zip(parent) {
            if solver(&computed[&parent_id].style) == Solver::Grid {
                let item = match grid_item(&computed_style, &computed[&parent_id]) {
                    Ok(item) => item,
                    Err(reason) => return Outcome::unsupported(reason),
                };
                if item != Default::default() {
                    grid_options
                        .entry(parent_key)
                        .or_default()
                        .items
                        .insert(key, item);
                }
            }
        }
        if root.is_none() {
            root = Some(key);
            root_solver = solver(s);
        }
        tree.set_text_style(key, text_style.clone());
        if !node.text.is_empty() {
            let owner = if matches!(solver(s), Solver::Grid | Solver::Flex) {
                let anon = tree.insert(
                    Some(key),
                    BoxStyle {
                        display: Display::Block,
                        writing: s.writing,
                        ..Default::default()
                    },
                );
                tree.set_text_style(anon, text_style.clone());
                anonymous.insert(node.id, anon);
                if solver(s) == Solver::Grid {
                    let item = match grid_item(
                        &compute("", Some(&computed_style), &mut tree.calc).unwrap(),
                        &computed_style,
                    ) {
                        Ok(item) => item,
                        Err(reason) => return Outcome::unsupported(reason),
                    };
                    if item != Default::default() {
                        grid_options
                            .entry(key)
                            .or_default()
                            .items
                            .insert(anon, item);
                    }
                }
                anon
            } else {
                key
            };
            tree.set_text(owner, node.text.clone());
        }
        assert!(keys.insert(node.id, key).is_none());
        computed.insert(node.id, computed_style);
    }
    let root = root.expect("case has no root");
    let expected = expected();
    let result = catch_unwind(AssertUnwindSafe(|| {
        let mut registry = SolverRegistry::new(exact_layout_block::block_factory);
        exact_layout_flex::register_flex(&mut registry);
        exact_layout_grid::register_grid(&mut registry);
        let faces = Rc::new(faces);
        let metrics = faces.clone();
        let registry = registry.with_configured_factory(move |question| {
            let frame: Box<dyn SolverFrame> = match question.solver {
                Solver::Block => Box::new(
                    exact_layout_block::BlockFrame::new(&question.kind)
                        .with_font_services(Box::new(Metrics(metrics.clone()))),
                ),
                Solver::Grid => {
                    let options = grid_options.get(&question.node)?;
                    Box::new(GridFrame::new(&question.kind, options.clone()))
                }
                _ => return None,
            };
            Some(Ok(frame))
        });
        let mut job = LayoutJob::new(1, 1, tree, configure(registry));
        let mut space = ConstraintSpace::root(case.offer, EnvRevision(1));
        space.writing = job.tree().style(root).writing;
        job.start(root, space, root_solver)?;
        let fragment = loop {
            match job.step(&mut Budget::new(4096)) {
                Poll::Done(accepted) => break accepted.root,
                Poll::NeedsShaping(batch) => {
                    for (ticket, input) in batch.requests {
                        let mut shaper = DeterministicShaper {
                            em: faces[input.font.0 as usize].advance,
                        };
                        job.deliver_shaping(ticket, Ok(shaper.shape(&input.request())))
                            .unwrap();
                    }
                }
                Poll::Yielded => (),
                Poll::Refused(reason) => return Err(reason),
            }
        };
        let line_nodes: HashSet<_> = case
            .anonymous
            .iter()
            .filter_map(|(id, check)| check.line_y.and_then(|_| anonymous.get(id).copied()))
            .collect();
        let mut placed = HashMap::new();
        let mut stack = vec![(fragment, 0., 0.)];
        while let Some((id, x, y)) = stack.pop() {
            let f = job.arena().get(id);
            placed.insert(
                f.node,
                geometry(job.arena(), &f, x, y, line_nodes.contains(&f.node)),
            );
            stack.extend(
                f.children
                    .iter()
                    .map(|c| (c.fragment, x + c.offset.x.to_f64(), y + c.offset.y.to_f64())),
            );
        }
        let collect = |keys: HashMap<_, _>| {
            keys.into_iter()
                .filter_map(|(id, key)| placed.get(&key).map(|r| (id, *r)))
                .collect()
        };
        Ok::<_, LayoutRefusal>(Frames {
            nodes: collect(keys),
            anonymous: collect(anonymous),
        })
    }));
    match result {
        Ok(Ok(frames)) => compare_frames(&expected, frames),
        Ok(Err(reason)) => Outcome::Differs(format!("solver refused: {reason:?}")),
        Err(message) => {
            let m = message
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| message.downcast_ref::<&str>().copied())
                .unwrap_or("non-string panic");
            Outcome::Differs(format!("panic {}", m.replace(['\r', '\t', '\n'], " ")))
        }
    }
}

impl ComparisonRule {
    fn accepts(self, got: f64, want: f64) -> bool {
        if !got.is_finite() || !want.is_finite() {
            return false;
        }
        // The browser assertions operate in f32.
        let (got, want) = (got as f32, want as f32);
        match self {
            Self::Centipixel => (got - want).abs() <= 0.01,
            Self::UnderTwoCentipixels => (got - want).abs() < 0.02,
            Self::FiveCentipixels => (got - want).abs() <= 0.05,
            Self::LayoutUnit => (got - want).abs() <= 1. / 64.,
            Self::FlooredUnits => (got * 64.).floor() == (want * 64.).floor(),
            Self::Exact => got == want,
        }
    }
}

fn compare(case: &Case, expected: &super::Expected, frames: &Frames, shift: f64) -> Outcome {
    let assertion = |id, edge, want, got| match got {
        Some(got) if case.rule.accepts(got, want) => None,
        Some(got) => Some(Outcome::Differs(format!(
            "#{id} {edge} expected {want} got {got}"
        ))),
        None => Some(Outcome::Differs(format!(
            "#{id} {edge} expected {want} got absent"
        ))),
    };
    for (id, expected) in expected {
        for (i, edge) in GEOMETRY_FIELDS.into_iter().enumerate() {
            let Some(want) = expected[i] else { continue };
            let mut origin = 0.;
            if let Some((_, parent)) = case
                .relative_pair
                .filter(|&(child, _)| child == *id && i < 2)
            {
                let Some(rect) = frames.nodes.get(&parent) else {
                    return Outcome::Differs(format!(
                        "#{id} {edge} expected {want} got absent origin #{parent}"
                    ));
                };
                origin = rect.edges[i];
            }
            let got = frames
                .nodes
                .get(id)
                .map(|r| r.edges[i] - origin + if i == 0 { shift } else { 0. });
            if let Some(difference) = assertion(*id, edge, want, got) {
                return difference;
            }
        }
    }
    for (id, expected) in &case.anonymous {
        let item = frames.anonymous.get(id).zip(frames.nodes.get(id));
        if let Some(rect) = expected.item {
            for (i, edge) in ITEM_EDGES.into_iter().enumerate() {
                let got = item.map(|(item, owner)| {
                    item.edges[i] - owner.content_origin.get(i).copied().unwrap_or_default()
                });
                if let Some(difference) = assertion(*id, edge, rect[i], got) {
                    return difference;
                }
            }
        }
        if let Some(want) = expected.line_y {
            let got = item
                .and_then(|(item, owner)| item.first_line_y.map(|y| y - owner.content_origin[1]));
            if let Some(difference) = assertion(*id, "line y", want, got) {
                return difference;
            }
        }
    }
    let recorded: HashMap<_, _> = expected.iter().map(|(id, edges)| (*id, edges)).collect();
    let mut missing = Vec::new();
    let mut missing_count = 0;
    for node in &case.nodes {
        let id = node.id;
        if let Some(edges) = recorded.get(&id) {
            for (edge, value) in GEOMETRY_FIELDS[..4].iter().zip(edges.iter()) {
                if value.is_none() {
                    missing.push(format!("#{id} {edge}"));
                    missing_count += 1;
                }
            }
        } else {
            missing.push(format!("#{id} (all edges)"));
            missing_count += 4;
        }
        if frames.anonymous.contains_key(&id)
            && case
                .anonymous
                .get(&id)
                .and_then(|entry| entry.item)
                .is_none()
        {
            missing.push(format!("#{id} anonymous item (all edges)"));
            missing_count += 4;
        }
    }
    if missing.is_empty() {
        Outcome::Matched
    } else {
        let possible = 4 * (case.nodes.len() + frames.anonymous.len());
        Outcome::Partial(format!(
            "{}/{possible} frame edges compared; unrecorded {}",
            possible - missing_count,
            missing.join(", ")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cross_axis_seed_exposes_missing_capture() {
        let line = include_str!("../../cases/browser_flex.cases")
            .lines()
            .find(|line| line.starts_with("[\"793/flex flex-start\","))
            .unwrap();
        let mut case = super::super::corpus::rust_case(line);
        let move_item = |case: &Case| {
            judge(
                case,
                || case.expected.clone(),
                |registry| registry,
                |expected, mut frames| {
                    frames.nodes.get_mut(&2).unwrap().edges[0] += 1.;
                    compare(case, expected, &frames, 0.)
                },
            )
        };
        let detail = "4/12 frame edges compared; unrecorded #1 (all edges), #2 x, #2 y, #3 x, #3 y";
        assert_eq!(evaluate(&case, 0.), Outcome::Partial(detail.into()));
        assert_eq!(move_item(&case), Outcome::Partial(detail.into()));
        println!("793/flex flex-start: moving #2 x by 1 px is invisible: {detail}");
        case.expected[0].1[0] = Some(0.);
        assert!(matches!(evaluate(&case, 0.), Outcome::Partial(_)));
        assert!(
            matches!(move_item(&case), Outcome::Differs(detail) if detail == "#2 x expected 0 got 1")
        );
    }

    #[test]
    fn line_origin_reads_the_published_block_coordinate() {
        let mut tree = SimpleTree::default();
        let root = tree.insert(
            None,
            BoxStyle {
                padding: [
                    LengthValue::Px(7.),
                    LengthValue::Auto,
                    LengthValue::Auto,
                    LengthValue::Auto,
                ],
                ..Default::default()
            },
        );
        tree.set_text(root, "x".into());
        let registry = SolverRegistry::new(exact_layout_block::block_factory);
        let mut job = LayoutJob::new(1, 1, tree, registry);
        job.start(root, ConstraintSpace::default(), Solver::Block)
            .unwrap();
        let mut shaper = DeterministicShaper::default();
        let root = loop {
            match job.step(&mut Budget::new(256)) {
                Poll::Done(accepted) => break accepted.root,
                Poll::NeedsShaping(batch) => {
                    for (ticket, input) in batch.requests {
                        job.deliver_shaping(ticket, Ok(shaper.shape(&input.request())))
                            .unwrap();
                    }
                }
                Poll::Yielded => (),
                Poll::Refused(reason) => panic!("padded block refused: {reason:?}"),
            }
        };
        let arena = job.arena();
        assert_eq!(
            geometry(arena, &arena.get(root), 0., 3., true).first_line_y,
            Some(10.)
        );
    }

    #[test]
    fn reference_and_candidate_metrics_use_font_size_for_x_height() {
        use exact_kernel::text::Paragraph;
        use exact_kernel::{
            AxisOffer, LineHeight, MonospaceMeasurer, StyleProps, TextBoxEdge, TextBoxTrim,
            TextMeasureRequest, TextMeasurer, TextRun,
        };

        for (font_size, expected) in [(16., 8.), (20., 10.)] {
            let mut style = StyleProps::default();
            style.font_size = font_size;
            style.line_height = LineHeight::Length(18.);
            let paragraph = Paragraph::from_style(&style);
            let runs = [TextRun::new("x", paragraph.strut)];
            let mut request = TextMeasureRequest {
                runs: &runs,
                paragraph,
                width: AxisOffer::MaxContent,
                height: AxisOffer::MaxContent,
                exclusions: &[],
                atoms: Default::default(),
            };
            let mut reference = MonospaceMeasurer::default();
            let untrimmed = reference.measure(&request);
            request.paragraph.text_box_trim = TextBoxTrim::TrimBoth;
            request.paragraph.text_box_edge = TextBoxEdge::ExAlphabetic;
            let trimmed = reference.measure(&request);
            assert_eq!(trimmed.first_baseline, Some(expected));
            let faces = vec![Face {
                size: font_size,
                height: 18.,
                advance: font_size * 0.6,
            }];
            let metrics = Metrics(Rc::new(faces)).metrics(FontId(0));
            assert_eq!(Some(metrics.x_height), trimmed.first_baseline);
            assert_eq!(Some(metrics.ascent), untrimmed.first_baseline);
            assert!((metrics.ascent + metrics.descent - untrimmed.height).abs() < 0.001);
        }
    }
    #[test]
    fn refusal_is_a_difference_on_an_admitted_grid() {
        let case = Case {
            nodes: vec![super::super::Node::view(
                1,
                None,
                "display:grid;width:20px;height:20px;grid-template-columns:20px".into(),
            )],
            expected: vec![(1, [Some(0.), Some(0.), Some(20.), Some(20.), None, None])],
            ..Default::default()
        };
        assert_eq!(evaluate(&case, 0.), Outcome::Matched);
        for refusal in [
            LayoutRefusal::UnlinkedSolver("grid"),
            LayoutRefusal::GridTrackLimit {
                maximum: exact_layout_grid::MAX_GRID_TRACKS,
            },
        ] {
            let outcome = judge(
                &case,
                || case.expected.clone(),
                |mut registry| {
                    registry.grid = match refusal {
                        LayoutRefusal::UnlinkedSolver(_) => {
                            |_, _| Err(LayoutRefusal::UnlinkedSolver("grid"))
                        }
                        _ => |_, _| {
                            Err(LayoutRefusal::GridTrackLimit {
                                maximum: exact_layout_grid::MAX_GRID_TRACKS,
                            })
                        },
                    };
                    registry
                },
                |expected, frames| compare(&case, expected, &frames, 0.),
            );
            assert_eq!(
                outcome,
                Outcome::Differs(format!("solver refused: {refusal:?}"))
            );
        }
        let mut too_many = case;
        too_many.nodes[0].css = "display:grid;grid-template-columns:repeat(4097,1px)".into();
        assert_eq!(
            evaluate(&too_many, 0.),
            Outcome::unsupported("grid-track-limit")
        );
    }

    #[test]
    fn tolerance_and_floor_compare_at_their_source_boundaries() {
        use ComparisonRule::*;
        for (rule, at, beyond) in [
            (Centipixel, 0.01, 0.010_001),
            (FiveCentipixels, 0.05, 0.050_001),
            (UnderTwoCentipixels, 0.019_999, 0.02),
            (LayoutUnit, 1. / 64., 2. / 64.),
            (FlooredUnits, 0.015, 1. / 64.),
            (Exact, 0., 0.000_001),
        ] {
            assert!(rule.accepts(at, 0.));
            assert!(!rule.accepts(beyond, 0.));
        }
        assert!(!FlooredUnits.accepts(-0.001, 0.));
    }

    #[test]
    fn comparison_refuses_changes_to_either_content_extent() {
        let case = Case {
            nodes: vec![
                super::super::Node::view(1, None, "width:20px;height:20px".into()),
                super::super::Node::view(2, Some(1), "width:30px;height:40px".into()),
            ],
            expected: vec![(1, [0., 0., 20., 20., 30., 40.].map(Some))],
            ..Default::default()
        };
        assert_eq!(
            evaluate(&case, 0.),
            Outcome::Partial("4/8 frame edges compared; unrecorded #2 (all edges)".into())
        );
        for (i, edge) in [(4, "content-width"), (5, "content-height")] {
            let outcome = with_expected(&case, 0., || {
                let mut expected = case.expected.clone();
                *expected[0].1[i].as_mut().unwrap() += 1.;
                expected
            });
            assert!(matches!(outcome, Outcome::Differs(detail) if detail.contains(edge)));
        }
    }
}
