use super::{style::*, Case, ComparisonRule, Outcome};
use exact_layout::*;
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

pub fn evaluate(case: &super::corpus::RecordedCase, shift: f64) -> Outcome {
    judge(
        case,
        &case.native,
        || case.expected.clone(),
        |r| r,
        |expected, frames| compare(case, expected, &frames, shift),
    )
}

pub fn with_expected(
    case: &Case,
    shift: f64,
    expected: impl FnOnce() -> super::Expected,
) -> Outcome {
    judge(
        case,
        &Default::default(),
        expected,
        |registry| registry,
        |expected, frames| compare(case, expected, &frames, shift),
    )
}

fn judge(
    case: &Case,
    inputs: &std::collections::BTreeMap<u32, super::corpus::native::Native>,
    expected: impl FnOnce() -> super::Expected,
    configure: impl FnOnce(SolverRegistry) -> SolverRegistry,
    compare_frames: impl FnOnce(&super::Expected, Frames) -> Outcome,
) -> Outcome {
    if !case.extra.is_empty() {
        return Outcome::Unsupported(case.extra.clone());
    }
    let mut tree = SimpleTree::default();
    let mut host = super::corpus::native::Host::default();
    let mut keys = HashMap::new();
    let mut anonymous = HashMap::new();
    let mut computed = HashMap::new();
    let mut fonts = HashMap::new();
    let mut faces = Vec::new();
    let mut root = None;
    let mut root_solver = Solver::Block;
    for node in &case.nodes {
        let family = missing_kind(&node.kind);
        if family == Some("scroll-container") {
            return Outcome::unsupported("scroll-container");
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
        let leaf = if family.is_some() {
            let default = Default::default();
            match host.leaf(
                node,
                inputs.get(&node.id).unwrap_or(&default),
                &mut computed_style.style,
                t.font.size,
            ) {
                Ok(leaf) => leaf,
                Err(reason) => return Outcome::unsupported(reason),
            }
        } else {
            None
        };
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
        if root.is_none() {
            root = Some(key);
            root_solver = solver(s);
        }
        tree.set_text_style(key, text_style.clone());
        if let Some(leaf) = leaf {
            tree.set_measured_leaf(key, tree.epoch(key), Some(Rc::from(leaf)))
                .unwrap();
        }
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
        registry.register_measured_leaves();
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
                Solver::Flex => Box::new(exact_layout_flex::FlexFrame::with_replaced_items(
                    &question.kind,
                    |tree, node| tree.style(node).leaf_sizing.is_replaced(),
                )),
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
    let mut asserted = 0;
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
            asserted += 1;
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
                asserted += 1;
                if let Some(difference) = assertion(*id, edge, rect[i], got) {
                    return difference;
                }
            }
        }
        if let Some(want) = expected.line_y {
            let got = item
                .and_then(|(item, owner)| item.first_line_y.map(|y| y - owner.content_origin[1]));
            asserted += 1;
            if let Some(difference) = assertion(*id, "line y", want, got) {
                return difference;
            }
        }
    }
    if asserted == 0 {
        // Agreement needs at least one recorded edge, not only a laid-out tree.
        return Outcome::unsupported("source asserts a relation, not geometry");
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
                &Default::default(),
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
        let case = super::super::corpus::RecordedCase {
            case,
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
                &Default::default(),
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
        let case = super::super::corpus::RecordedCase {
            case,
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

#[test]
fn measured_checkbox_uses_the_reported_content_size() {
    let mut case = super::corpus::rust_case(
        r#"["checkbox",[[1,null,"Control","","",{"props":["type=Str(\"checkbox\")"],"intrinsic":[22,24]}]],[[1,[0,0,22,24]]],""]"#,
    );
    assert_eq!(evaluate(&case, 0.), Outcome::Matched);
    case.native.get_mut(&1).unwrap().intrinsic = Some([23., 24.]);
    assert_eq!(
        evaluate(&case, 0.),
        Outcome::Differs("#1 width expected 22 got 23".into())
    );
}

/// Lays out "a" at 10 px and "b" at 24 px of one face; the host replies with
/// the face `reply` names for each request. Returns the width, whether the
/// result is provisional, and the instance each text was requested in.
fn two_sizes(reply: fn(FontId) -> FontId) -> (LayoutUnit, bool, HashMap<String, FontId>) {
    let mut tree = SimpleTree::default();
    let root = tree.insert(
        None,
        BoxStyle {
            display: Display::Block,
            ..Default::default()
        },
    );
    for (text, size) in [("a", 10.), ("b", 24.)] {
        let node = tree.insert(Some(root), BoxStyle::default());
        let mut style = TextStyle::default();
        style.font.font = FontId(9);
        style.font.size = size;
        tree.set_text_style(node, style);
        tree.set_text(node, text.into());
    }
    let registry = SolverRegistry::new(exact_layout_block::block_factory);
    let mut job = LayoutJob::new(1, 1, tree, registry);
    job.start(root, ConstraintSpace::default(), Solver::Block)
        .unwrap();
    let mut instances = HashMap::new();
    let placed = loop {
        match job.step(&mut Budget::new(256)) {
            Poll::NeedsShaping(batch) => {
                for (ticket, input) in batch.requests {
                    let req = input.request();
                    let text = &req.paragraph[req.target.clone()];
                    instances.insert(text.to_owned(), req.font);
                    let mut run = DeterministicShaper {
                        em: req.font.size(),
                    }
                    .shape(&req);
                    run.font = reply(req.font);
                    job.deliver_shaping(ticket, Ok(run)).unwrap();
                }
            }
            Poll::Done(a) => break a.root,
            Poll::Refused(e) => panic!("{e:?}"),
            Poll::Yielded => (),
        }
    };
    let root = job.arena().get(placed);
    (root.size.width, root.provisional.is_some(), instances)
}

#[test]
fn two_sizes_of_one_face_reach_the_shaping_host_separately() {
    let (width, provisional, instances) = two_sizes(|requested| requested);
    assert_eq!((width, provisional), (unit(34.), false));
    assert_eq!(instances["a"].0, instances["b"].0);
    assert_eq!([instances["a"].size(), instances["b"].size()], [10., 24.]);
    assert_ne!(
        instances["a"], instances["b"],
        "one face at 10px and 24px must issue distinct instances"
    );
    // A substituted face keeps the requested size; a reply that reverts to the
    // catalogue's initial size is refused before it is cached.
    let substituted = two_sizes(|requested| FontId(7).at_size(requested.size()));
    assert_eq!((substituted.0, substituted.1), (unit(34.), false));
    assert!(
        two_sizes(|_| FontId(7)).1,
        "a 16 px reply to a 24 px request"
    );
}

#[test]
fn positioned_control_fills_between_insets_and_respects_its_maximum() {
    let cases = include_str!("../../cases/browser_controls.cases");
    for label in [
        "289/checkbox absolute between insets auto",
        "289/checkbox grid max-width",
        "431/progress `width:auto` grid aspect-ratio",
    ] {
        let line = cases
            .lines()
            .find(|line| line.starts_with(&format!("[\"{label}\",")))
            .unwrap();
        assert!(
            matches!(
                evaluate(&super::corpus::rust_case(line), 0.),
                Outcome::Partial(_)
            ),
            "{label}"
        );
    }
}

#[test]
fn natural_object_and_ratio_only_object_answer_the_same_offer_differently() {
    let cases = include_str!("../../cases/browser_replaced.cases");
    for name in ["428/canvas ratio 16/9", "428/iframe ratio 16/9"] {
        let line = cases
            .lines()
            .find(|line| line.starts_with(&format!("[\"{name}\",")))
            .unwrap();
        assert!(
            matches!(
                evaluate(&super::corpus::rust_case(line), 0.),
                Outcome::Partial(_)
            ),
            "{name}"
        );
    }
}

#[test]
fn cyclic_replaced_minimum_keeps_the_length_in_a_percentage_expression() {
    let cases = include_str!("../../cases/browser_replaced_minimum.cases");
    for name in [
        "10/iframe width:100%;min-width:calc(250px + 10%)",
        "10/canvas max-width:100%;min-width:10%",
    ] {
        let line = cases
            .lines()
            .find(|line| line.starts_with(&format!("[\"{name}\",")))
            .unwrap();
        let result = evaluate(&super::corpus::rust_case(line), 0.);
        assert!(matches!(result, Outcome::Partial(_)), "{name}: {result:?}");
    }
}

#[test]
fn a_border_box_ratio_includes_the_block_padding_floor() {
    let line = include_str!("../../cases/browser_replaced_constraints.cases")
        .lines()
        .find(|l| l.starts_with("[\"652/iframe narrow "))
        .unwrap();
    let result = evaluate(&super::corpus::rust_case(line), 0.);
    assert!(matches!(result, Outcome::Partial(_)), "{result:?}");
}

#[test]
fn a_controls_automatic_ratio_dependent_height_fits_its_content() {
    for name in [
        "289/checkbox block aspect-ratio",
        "289/switch flex row aspect-ratio",
    ] {
        let line = include_str!("../../cases/browser_controls.cases")
            .lines()
            .find(|l| l.starts_with(&format!("[\"{name}\",")))
            .unwrap();
        let result = evaluate(&super::corpus::rust_case(line), 0.);
        assert!(matches!(result, Outcome::Partial(_)), "{name}: {result:?}");
    }
}

#[test]
fn a_native_fields_baseline_follows_the_height_it_is_given() {
    // A 40 px field draws its 19 px line centred: its baseline is 15.2 + 10.5.
    // A field without native appearance keeps its line at the top.
    let line = |look: &str| {
        format!(
            r#"["baseline",[[1,null,"View","width:400px;display:flex;align-items:baseline",""],[2,1,"TextInput","height:40px{look}","",{{"props":[]}}],[3,1,"TextInput","appearance:none","",{{"props":[]}}]],[[2,[0,0,null,40]],[3,[200,10.5,200,19]]],""]"#
        )
    };
    assert_eq!(
        evaluate(&super::corpus::rust_case(&line("")), 0.),
        Outcome::Partial("7/12 frame edges compared; unrecorded #1 (all edges), #2 width".into())
    );
    assert_eq!(
        evaluate(&super::corpus::rust_case(&line(";appearance:none")), 0.),
        Outcome::Differs("#3 y expected 10.5 got 0".into())
    );
}

/// A block with a 100 px left float, then a 60 by 20 measured leaf: the leaf's
/// placement after a float, which once panicked in the block parent.
fn leaf_after_a_float() -> (exact_layout::LayoutPoint, LayoutSize) {
    let block = |size: [LengthValue; 2], float| BoxStyle {
        display: Display::Block,
        size,
        float,
        ..Default::default()
    };
    let mut tree = SimpleTree::default();
    let root = tree.insert(
        None,
        block([LengthValue::Px(400.), LengthValue::Auto], FloatSide::None),
    );
    tree.insert(
        Some(root),
        block(
            [LengthValue::Px(100.), LengthValue::Px(50.)],
            FloatSide::Left,
        ),
    );
    let leaf = tree.insert(Some(root), block([LengthValue::Auto; 2], FloatSide::None));
    let metrics = LeafMetrics::fixed([unit(60.), unit(20.)]);
    tree.set_measured_leaf(leaf, tree.epoch(leaf), Some(Rc::new(metrics)))
        .unwrap();
    let mut registry = SolverRegistry::new(exact_layout_block::block_factory);
    registry.register_measured_leaves();
    let mut job = LayoutJob::new(1, 1, tree, registry);
    job.start(root, ConstraintSpace::default(), Solver::Block)
        .unwrap();
    let placed = loop {
        match job.step(&mut Budget::new(256)) {
            Poll::Done(a) => break a.root,
            Poll::Refused(e) => panic!("{e:?}"),
            Poll::Yielded => (),
            Poll::NeedsShaping(_) => panic!("no text"),
        }
    };
    let children = job.arena().get(placed).children.clone();
    let child = children.get(1).unwrap();
    let fragment = job.arena().get(child.fragment);
    assert_eq!(fragment.node, leaf);
    (child.offset, fragment.size)
}

#[test]
fn a_measured_block_after_a_float_is_laid_out() {
    let (offset, size) = leaf_after_a_float();
    assert_eq!(
        [offset.y, size.width, size.height],
        [0., 60., 20.].map(unit)
    );
}

#[test]
#[ignore = "awaited in layout/api/awaited.toml: block.leaf_beside_a_float"]
fn a_measured_block_after_a_float_sits_beside_it() {
    let (offset, _) = leaf_after_a_float();
    assert_eq!(offset.x, unit(100.));
}

/// A paragraph holding text and a measured leaf of the default (inline)
/// display, 60 by 40: the number of times its source is read, and the
/// paragraph's height.
fn inline_leaf_in_a_paragraph() -> (u32, LayoutUnit) {
    struct Counted(Rc<std::cell::Cell<u32>>);
    impl MeasureLeaf for Counted {
        fn measure(&self, known: [Option<LayoutUnit>; 2]) -> Result<LeafMetrics, LeafFailure> {
            self.0.set(self.0.get() + 1);
            LeafMetrics::fixed([unit(60.), unit(40.)]).measure(known)
        }
    }
    let mut tree = SimpleTree::default();
    let root = tree.insert(
        None,
        BoxStyle {
            display: Display::Block,
            ..Default::default()
        },
    );
    let text = tree.insert(Some(root), BoxStyle::default());
    tree.set_text(text, "ab".into());
    let leaf = tree.insert(Some(root), BoxStyle::default());
    let reads = Rc::new(std::cell::Cell::new(0));
    tree.set_measured_leaf(
        leaf,
        tree.epoch(leaf),
        Some(Rc::new(Counted(reads.clone()))),
    )
    .unwrap();
    let mut registry = SolverRegistry::new(exact_layout_block::block_factory);
    registry.register_measured_leaves();
    let mut job = LayoutJob::new(1, 1, tree, registry);
    job.start(root, ConstraintSpace::default(), Solver::Block)
        .unwrap();
    let placed = loop {
        match job.step(&mut Budget::new(256)) {
            Poll::Done(a) => break a.root,
            Poll::Refused(e) => panic!("{e:?}"),
            Poll::Yielded => (),
            Poll::NeedsShaping(batch) => {
                for (ticket, input) in batch.requests {
                    let run = DeterministicShaper::default().shape(&input.request());
                    job.deliver_shaping(ticket, Ok(run)).unwrap();
                }
            }
        }
    };
    (reads.get(), job.arena().get(placed).size.height)
}

#[test]
#[ignore = "awaited in layout/api/awaited.toml: block.inline_leaf"]
fn an_inline_measured_leaf_takes_its_place_on_the_line() {
    let (reads, height) = inline_leaf_in_a_paragraph();
    assert!(reads > 0, "the leaf's source was never read");
    assert!(height >= unit(40.), "{height:?}");
}

/// A ratio-less 300 by 150 replaced leaf in a 400 px grid, laid out through the
/// public block, flex and grid registration: the leaf's width.
fn replaced_leaf_in_a_grid() -> LayoutUnit {
    let mut tree = SimpleTree::default();
    let root = tree.insert(
        None,
        BoxStyle {
            display: Display::Grid,
            size: [LengthValue::Px(400.), LengthValue::Auto],
            ..Default::default()
        },
    );
    let leaf = tree.insert(
        Some(root),
        BoxStyle {
            display: Display::Block,
            leaf_sizing: LeafSizing::Replaced {
                ratio_from_host: false,
            },
            ..Default::default()
        },
    );
    let mut metrics = LeafMetrics::fixed([unit(300.), unit(150.)]);
    metrics.has_natural_size = false;
    tree.set_measured_leaf(leaf, tree.epoch(leaf), Some(Rc::new(metrics)))
        .unwrap();
    let mut registry = SolverRegistry::new(exact_layout_block::block_factory);
    registry.register_measured_leaves();
    exact_layout_flex::register_flex(&mut registry);
    exact_layout_grid::register_grid(&mut registry);
    let mut job = LayoutJob::new(1, 1, tree, registry);
    job.start(root, ConstraintSpace::default(), Solver::Grid)
        .unwrap();
    let placed = loop {
        match job.step(&mut Budget::new(256)) {
            Poll::Done(a) => break a.root,
            Poll::Refused(e) => panic!("{e:?}"),
            Poll::Yielded | Poll::NeedsShaping(_) => (),
        }
    };
    let children = job.arena().get(placed).children.clone();
    job.arena()
        .get(children.get(0).unwrap().fragment)
        .size
        .width
}

#[test]
#[ignore = "awaited in layout/api/awaited.toml: grid.replaced_leaf_classification"]
fn the_public_registration_does_not_stretch_a_replaced_leaf() {
    assert_eq!(replaced_leaf_in_a_grid(), unit(300.));
}
