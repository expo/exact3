use crate::document::{viewport, Node, VIEWPORT};
use crate::geometry::{Frame, Frames};
use crate::scroll_hosts::{measured_gutters, Measurements};

use exact_layout::*;
use std::{
    panic::{catch_unwind, AssertUnwindSafe},
    rc::Rc,
};

/// What the engine made of a document. Only the solver's own execution can
/// trap; a failure of tree construction, shaping delivery, projection or the
/// harness's slice budget is the instrument's, and `read` returns it as an
/// error.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reading {
    Frames(Frames),
    /// The engine emitted this many fragments for one authored box.
    Fragments {
        node: usize,
        count: usize,
    },
    Refused(String),
    Trapped(String),
}

/// Slices of 4,096 steps the harness allows one layout.
const SLICES: usize = 4096;

/// Seeded failures the tests drive through the real reading path.
#[derive(Clone, Default)]
pub(crate) struct Seeds {
    /// Read as the added families are read: every scroll container's port,
    /// text lines, inline pieces and the host's scrollbar decisions.
    pub current: bool,
    /// Glyphs of a requested id, in document coordinates, for source-range comparisons.
    #[cfg(test)]
    pub glyphs: Option<(u32, Rc<std::cell::RefCell<Vec<LineGlyph>>>)>,
    /// Per-source line rectangles, including anonymous text after an element.
    #[cfg(test)]
    pub source_lines: Option<Rc<std::cell::RefCell<Vec<Option<Vec<[i32; 4]>>>>>>,
    /// Font metrics in place of the pinned face's.
    pub metrics: Option<fn(f32) -> FontMetrics>,
    /// A block solver that panics on its first step.
    pub panicking_solver: bool,
    pub slices: Option<usize>,
    /// Moves every emitted authored fragment before projection.
    pub shift: [i32; 2],
    /// Emits a copy of the root's fragment for this authored box.
    pub extra_fragment: Option<usize>,
    /// Moves one box's text on one line: box, line and inline offset.
    pub line_shift: Option<(usize, usize, i32)>,
    /// A host that shows only the bars `overflow: scroll` asks for.
    pub never_activates: bool,
    /// Sixty-fourths added to every published scrollable overflow before
    /// the host decides its bars.
    pub overflow_bias: i32,
    /// Swaps the published `Fragment.index` of an inline box's first two
    /// pieces, leaving their rectangles where they are.
    pub swap_piece_indices: bool,
    /// Stores a length comparison's argument at this index in place of the
    /// comparison: a seed that deletes the comparison rule.
    pub math_argument: Option<usize>,
    /// Lays every clamped box out unclamped: a seed that deletes the clamp.
    pub no_clamp: bool,
    /// Lays every button out at its offer: a seed that deletes the fit.
    pub no_fit: bool,
    /// Resets block-level inline alignment to `normal`: a seed that deletes
    /// the alignment rules.
    pub no_alignment: bool,
    /// Every percentage length reaches the engine as `calc()` of itself.
    pub percent_calc: bool,
    /// Counts the host's work: layouts, measurement posts and lookups.
    #[cfg(all(test, debug_assertions))]
    pub host_work: Option<Rc<std::cell::Cell<[usize; 3]>>>,
    /// Lays each round out twice, the second time as the reading.
    #[cfg(all(test, debug_assertions))]
    pub repeat_round: bool,
    /// Builds every block frame without this rule: a seed that deletes it.
    #[cfg(all(test, debug_assertions))]
    pub omitted: Option<exact_layout_block::BlockRule>,
}

#[cfg(test)]
pub fn read(document: &Node) -> Result<Reading, String> {
    read_with_gutters(document, measured_gutters())
}

/// The reading a corpus compares: the added families' harness or the
/// original one.
pub fn read_for(corpus: crate::ranges::Corpus, document: &Node) -> Result<Reading, String> {
    let seeds = Seeds {
        current: corpus.current(),
        ..Seeds::default()
    };
    read_in_host(document, &seeds, measured_gutters())
}

/// Reads a document under seeds, as `read_for` reads it from the corpus.
#[cfg(test)]
pub(crate) fn read_seeded_for(
    corpus: crate::ranges::Corpus,
    document: &Node,
    seeds: Seeds,
) -> Result<Reading, String> {
    let seeds = Seeds {
        current: corpus.current(),
        ..seeds
    };
    read_in_host(document, &seeds, measured_gutters())
}

#[cfg(test)]
pub fn read_with_gutters(document: &Node, pixels: [u16; 2]) -> Result<Reading, String> {
    read_in_host(document, &Seeds::default(), pixels)
}

#[cfg(test)]
pub(crate) fn read_seeded(document: &Node, seeds: &Seeds) -> Result<Reading, String> {
    read_in_host(document, seeds, measured_gutters())
}

/// Lays the document out as the host does. Under the current harness the
/// host shows a bar on an `auto` axis when the published scrollable overflow
/// exceeds the scrollport, posts its gutter and lays out again, until no bar
/// changes; bars are only added, so the rounds end.
fn read_in_host(document: &Node, seeds: &Seeds, pixels: [u16; 2]) -> Result<Reading, String> {
    // A draw observes the solver even outside the recorded corpus's admission.
    #[cfg(test)]
    let admitted = seeds.source_lines.is_some();
    #[cfg(not(test))]
    let admitted = false;
    if let Some(reason) = (!admitted)
        .then(|| crate::generate::probe_refusal(document))
        .flatten()
    {
        return Ok(Reading::Refused(reason.into()));
    }
    let policies = crate::scroll_hosts::policies(document);
    let mut bars = crate::scroll_hosts::initial(&policies, seeds.current);
    let measure = seeds.current && policies.iter().any(|p| p.contains(&Overflow::Auto));
    let mut frozen = vec![false; bars.len()];
    for _ in 0..=2 * bars.len() + 1 {
        let measurements = measure.then(Measurements::default);
        #[cfg(all(test, debug_assertions))]
        if seeds.repeat_round {
            let repeated = measure.then(Measurements::default);
            lay_out(document, seeds, pixels, &bars, repeated.as_ref())?.ok();
            count_host_work(seeds, repeated.as_ref());
        }
        let laid_out = lay_out(document, seeds, pixels, &bars, measurements.as_ref())?;
        let (mut emitted, info) = match laid_out {
            Ok(laid_out) => laid_out,
            Err(reading) => return Ok(reading),
        };
        if seeds.current && !seeds.never_activates {
            let bias = LayoutUnit::from_raw(seeds.overflow_bias);
            let published = emitted.iter().filter_map(|e| {
                let mut scroll = e.scroll?;
                let measured = measurements
                    .as_ref()
                    .is_some_and(|m| m.agrees(e.index, e.size, scroll));
                scroll.overflow.width = scroll.overflow.width + bias;
                scroll.overflow.height = scroll.overflow.height + bias;
                Some((e.index, scroll, measured))
            });
            let next = crate::scroll_hosts::activate(&policies, &bars, &mut frozen, published);
            #[cfg(all(test, debug_assertions))]
            count_host_work(seeds, measurements.as_ref());
            if next != bars {
                bars = next;
                continue;
            }
        }
        for fragment in &mut emitted {
            fragment.origin[0] += seeds.shift[0];
            fragment.origin[1] += seeds.shift[1];
        }
        if let Some(index) = seeds.extra_fragment {
            let copy = Emitted {
                index,
                ..emitted
                    .first()
                    .ok_or("no authored fragment to copy")?
                    .clone()
            };
            emitted.push(copy);
        }
        let mut text = if seeds.current {
            info.text
        } else {
            vec![None; info.inline.len()]
        };
        if seeds.swap_piece_indices {
            swap_first_piece_indices(&mut emitted, &info.inline)?;
        }
        if let Some((node, line, dx)) = seeds.line_shift {
            text[node].as_mut().ok_or("no text to shift")?[line][0] += dx;
        }
        #[cfg(test)]
        if let Some(output) = &seeds.source_lines {
            output.replace(text.clone());
        }
        let inline = if seeds.current {
            info.inline
        } else {
            vec![false; text.len()]
        };
        let mut glyphless = Vec::with_capacity(inline.len());
        fn walk(node: &Node, out: &mut Vec<bool>) {
            out.push(!node.text.is_empty() && node.text.chars().all(|c| c == '\u{ad}'));
            for child in &node.children {
                walk(child, out);
            }
        }
        walk(document, &mut glyphless);
        return project(&emitted, &inline, text, &glyphless, info.columns);
    }
    Err("the host's scrollbar decisions did not settle".into())
}

fn percent_as_calc(style: &mut BoxStyle, table: &mut CalcTable) {
    let mut each = |value: &mut LengthValue| {
        let expression = match *value {
            LengthValue::AuthoredPercent(percent) => CalcExpression {
                percent,
                ..CalcExpression::default()
            },
            LengthValue::Percent(fraction) => CalcExpression {
                fraction: f64::from(fraction),
                ..CalcExpression::default()
            },
            _ => return,
        };
        *value = LengthValue::Calc(table.insert(expression));
    };
    let lengths = style
        .size
        .iter_mut()
        .chain(&mut style.min_size)
        .chain(&mut style.max_size)
        .chain(&mut style.margin)
        .chain(&mut style.padding)
        .chain(&mut style.inset)
        .chain(&mut style.gap)
        .chain(style.columns.as_deref_mut().map(|c| &mut c.gap))
        .chain(std::iter::once(&mut style.flex_basis));
    lengths.for_each(&mut each);
}

/// The most lines a balanced paragraph may have before it is laid out
/// greedily, as the block solver's balance link is configured.
const BALANCED_LINES: usize = 6;

/// Whether a box declares `text-wrap: balance`, read from the document's
/// typed declarations: the balance policy is linked only then.
fn balances(node: &Node) -> bool {
    matches!(
        node.get(crate::property::Kind::TextWrap),
        Some(crate::property::Property::TextWrap(TextWrap::Balance))
    ) || node.children.iter().any(balances)
}

/// Adds one layout and its measurement work to the seeds' host counter.
#[cfg(all(test, debug_assertions))]
fn count_host_work(seeds: &Seeds, measurements: Option<&Measurements>) {
    if let Some(work) = &seeds.host_work {
        let [posts, reads] = measurements.map_or([0; 2], Measurements::work);
        let [layouts, p, r] = work.get();
        work.set([layouts + 1, p + posts, r + reads]);
    }
}

/// What the document says about each authored box beyond its fragments.
struct Info {
    /// A non-atomic inline box, compared by its pieces.
    inline: Vec<bool>,
    /// The box's own text a rectangle a line, where it has text.
    text: Vec<Option<Vec<[i32; 4]>>>,
    columns: bool,
}

fn lay_out(
    document: &Node,
    seeds: &Seeds,
    pixels: [u16; 2],
    bars: &[[bool; 2]],
    measurements: Option<&Measurements>,
) -> Result<Result<(Vec<Emitted>, Info), Reading>, String> {
    let (mut tree, root, inline, keys, features) =
        build(document, pixels, bars, seeds.math_argument)?;
    if seeds.percent_calc {
        for &key in &keys {
            let mut style = tree.style(key).clone();
            percent_as_calc(&mut style, &mut tree.calc);
            tree.set_style(key, style);
        }
    }
    let metrics = seeds.metrics.unwrap_or(face_metrics);
    let panicking = seeds.panicking_solver;
    let mut registry = SolverRegistry::new(exact_layout_block::block_factory);
    exact_layout_flex::register_flex(&mut registry);
    exact_layout_grid::register_grid(&mut registry);
    let columns = keys
        .iter()
        .any(|&node| tree.style(node).establishes_columns());
    if columns {
        exact_layout_columns::register_columns(&mut registry);
    }
    registry.register_measured_leaves();
    let (flex, grid) = (registry.flex, registry.grid);
    let measurements = measurements.cloned();
    let balance = balances(document).then_some(exact_text::lines::BalancePolicy {
        select: exact_text_balance::search,
        max_lines: BALANCED_LINES,
    });
    let Features {
        mut clamps,
        mut buttons,
        mut aligned,
        ..
    } = features;
    if seeds.no_clamp {
        clamps.clear();
    }
    if seeds.no_fit {
        buttons.values_mut().for_each(|fits| *fits = false);
    }
    if seeds.no_alignment {
        for &key in &keys {
            let Some(parent) = tree.parent(key) else {
                continue;
            };
            if !matches!(
                tree.style(parent).display,
                Display::Block | Display::InlineBlock
            ) {
                continue;
            }
            let mut style = tree.style(key).clone();
            style.grid_item.justify_self = GridAlignment::Standard(AlignSelf::Auto);
            tree.set_style(key, style);
            let mut style = tree.style(parent).clone();
            style.grid_container.justify_items = GridAlignment::Standard(AlignSelf::Normal);
            tree.set_style(parent, style);
        }
        aligned = false;
    }
    let clamps = Rc::new(clamps);
    #[cfg(all(test, debug_assertions))]
    let omitted = seeds.omitted;
    let clamp_sizes = exact_layout_block::ClampSizes::default();
    let registry = registry.with_configured_factory(move |question| {
        let measured = measurements
            .as_ref()
            .filter(|_| matches!(question.kind, QuestionKind::Measure(_)));
        // The alignment rules are linked only for a tree that asks for them.
        let block = move |kind: &QuestionKind| -> Box<dyn SolverFrame> {
            let frame = exact_layout_block::BlockFrame::new(kind);
            #[cfg(all(test, debug_assertions))]
            let frame = match omitted {
                Some(rule) => frame.omitting(rule),
                None => frame,
            };
            let frame = if aligned {
                frame.with_block_alignment()
            } else {
                frame
            };
            Box::new(
                frame
                    .with_font_services(Box::new(Ahem { metrics }))
                    .with_inline_policies(None, balance),
            )
        };
        let clamp_sizes = clamp_sizes.clone();
        let clamps = clamps.clone();
        let node = question.node;
        // The clamp frame is built only for a tree that has a clamp.
        let block = move |kind: &QuestionKind| -> Box<dyn SolverFrame> {
            if clamps.is_empty() {
                block(kind)
            } else {
                Box::new(exact_layout_block::ClampFrame::new(
                    kind,
                    clamps.get(&node).copied(),
                    clamp_sizes.clone(),
                    block,
                ))
            }
        };
        let frame: Result<Box<dyn SolverFrame>, LayoutRefusal> =
            match (question.solver, buttons.get(&node)) {
                (Solver::Columns, Some(true)) => {
                    exact_layout_columns::fitted_button(node, &question.kind)
                }
                (Solver::Block, _) if panicking => Ok(Box::new(Panicking)),
                (Solver::Block, Some(&fits)) => Ok(Box::new(exact_layout_block::ButtonFrame::new(
                    &question.kind,
                    fits,
                    move |kind| Ok(block(kind)),
                ))),
                (Solver::Block, None) => Ok(block(&question.kind)),
                (Solver::Flex | Solver::Grid, Some(&fits)) => {
                    let factory = if question.solver == Solver::Flex {
                        flex
                    } else {
                        grid
                    };
                    let frame: Box<dyn SolverFrame> = Box::new(
                        exact_layout_block::ButtonFrame::new(&question.kind, fits, move |kind| {
                            factory(node, kind)
                        }),
                    );
                    Ok(frame)
                }
                (Solver::Flex, None) if measured.is_some() => flex(question.node, &question.kind),
                (Solver::Grid, None) if measured.is_some() => grid(question.node, &question.kind),
                _ => return None,
            };
        Some(frame.map(|frame| {
            if let Some(measured) = measured {
                measured.observe(frame)
            } else {
                frame
            }
        }))
    });
    let releases = LayoutReleases::default();
    let mut job = releases.job(1, 1, tree, registry);
    let result = (|| {
        let accepted = match solve(&mut job, root, seeds.slices.unwrap_or(SLICES))? {
            Solved::Done(fragment) => fragment,
            Solved::Refused(reason) => return Ok(Err(Reading::Refused(format!("{reason:?}")))),
            Solved::Trapped(reason) => return Ok(Err(Reading::Trapped(reason))),
        };
        let paragraphs = crate::lines::paragraphs(job.tree(), &keys);
        let mut text = crate::lines::owners(document);
        let emitted = collect(&job, accepted, seeds, &paragraphs, &mut text, document)?;
        Ok(Ok((
            emitted,
            Info {
                inline,
                text,
                columns,
            },
        )))
    })();
    drop(job);
    while !releases.step(&mut Budget::new(4096)) {}
    result
}

#[cfg(all(test, debug_assertions))]
#[test]
fn scrollbar_measurement_observes_each_scroller_once_per_round() {
    use crate::property::{Property as P, Size, Template, Track};
    use std::time::Instant;

    // Through the host loop the product reads with: each round lays the
    // document out once, posts one reading per measured item and looks
    // each published scroller up once.
    for n in [8, 64] {
        for display in [Display::Block, Display::Flex, Display::Grid] {
            let scroller = Node {
                children: vec![Node::default()
                    .with(P::Width(Size::Px(83)))
                    .with(P::Height(Size::Px(90)))],
                ..Node::default()
            }
            .with(P::Height(Size::Px(94)))
            .with(P::Overflow(Overflow::Auto));
            let document = Node {
                children: vec![scroller; n],
                ..Node::default()
            }
            .with(P::Display(display))
            .with(P::GridColumns(Template::Tracks(vec![Track::fixed(24)])))
            .with(P::Width(Size::Px(24)));
            let expected = read_seeded(
                &document,
                &Seeds {
                    current: true,
                    ..Seeds::default()
                },
            )
            .unwrap();
            for repeat in [false, true] {
                let work = Rc::new(std::cell::Cell::new([0; 3]));
                let seeds = Seeds {
                    current: true,
                    host_work: Some(work.clone()),
                    repeat_round: repeat,
                    ..Seeds::default()
                };
                let start = Instant::now();
                assert_eq!(read_seeded(&document, &seeds).unwrap(), expected);
                let [layouts, posts, reads] = work.get();
                // Only a grid item's measurement is observed here: these flex
                // items are measured by the block solver and post nothing.
                let rounds = if display == Display::Grid { 2 } else { 3 };
                println!(
                    "{display:?} {n} scrollers, seed {repeat}: {layouts} layouts, {posts} posts, {reads} lookups, {:?}",
                    start.elapsed()
                );
                let measured = if display == Display::Grid { n } else { 0 };
                let within = layouts == rounds && posts == measured * rounds && reads == n * rounds;
                assert_eq!(
                    within, !repeat,
                    "{display:?} {n}: {layouts} {posts} {reads}"
                );
            }
        }
    }
}

fn insert(
    node: &Node,
    tree: &mut SimpleTree,
    parent: NodeKey,
    pixels: [u16; 2],
    bars: &[[bool; 2]],
    inline: &mut Vec<bool>,
    keys: &mut Vec<NodeKey>,
    features: &mut Features,
    hidden: bool,
    parent_grid_lines: Option<&[exact_layout_grid::GridLineNames; 2]>,
) -> Result<(), String> {
    let index = inline.len();
    let (mut style, text_style) = node.computed(
        tree.style(parent).writing,
        tree.text_style(parent),
        tree.style(parent).display,
    );
    if node.element == crate::document::Element::Button {
        exact_layout_block::configure_button_content(&mut style).map_err(str::to_owned)?;
    }
    use crate::property::{Kind, Property};
    if let Some(Property::MathWidth(crate::property::LengthMath(percentage, pixels))) =
        node.get(Kind::MathWidth)
    {
        let sum = CalcExpression {
            px: f64::from(*pixels),
            percent: percentage.to_string().parse().map_err(str::to_owned)?,
            ..Default::default()
        };
        let minimum = CalcExpression {
            px: 2.,
            ..Default::default()
        };
        let arguments: Vec<CalcValue> = vec![minimum.into(), sum.into()];
        let comparison = match features.math_argument {
            Some(at) => arguments[at].clone(),
            None => CalcValue::compare(CalcFunction::Max, arguments).map_err(str::to_owned)?,
        };
        style.size[0] = LengthValue::Calc(tree.calc.insert_value(comparison));
    }
    let mut grid_lines =
        if let Some(Property::NamedColumns(template)) = node.get(Kind::NamedColumns) {
            let (sizes, lines) = exact_layout_grid::GridLineNames::split_template(template)
                .map_err(str::to_owned)?;
            style.grid.columns = sizes
                .split_ascii_whitespace()
                .map(|size| {
                    size.strip_suffix("px")
                        .and_then(|n| n.parse::<f32>().ok())
                        .map(|px| GridTrackSize::Length(LengthValue::Px(px)))
                        .ok_or_else(|| {
                            "expected a pixel track in the generated named template".to_owned()
                        })
                })
                .collect::<Result<_, _>>()?;
            Some([Default::default(), lines])
        } else {
            None
        };
    if let Some(Property::NamedAreas(areas)) = node.get(Kind::NamedAreas) {
        let rows: Vec<&str> = areas
            .split('\'')
            .map(str::trim)
            .filter(|row| !row.is_empty())
            .collect();
        let [row_names, column_names] =
            exact_layout_grid::GridLineNames::from_areas(&rows).map_err(str::to_owned)?;
        // The area matrix sizes the explicit grid even where no item names
        // an area; tracks past the template take `grid-auto-rows` and
        // `grid-auto-columns` in turn.
        let [row_count, column_count] = exact_layout_grid::GridLineNames::area_tracks(&rows);
        let auto = style.grid_container.auto_tracks.clone();
        for (tracks, count, pattern) in [
            (&mut style.grid.rows, row_count, &auto[1]),
            (&mut style.grid.columns, column_count, &auto[0]),
        ] {
            let template = tracks.len();
            while tracks.len() < count {
                let next = pattern
                    .get((tracks.len() - template) % pattern.len().max(1))
                    .cloned()
                    .unwrap_or(GridTrackSize::Auto);
                tracks.push(next);
            }
        }
        let lines = grid_lines.get_or_insert_with(Default::default);
        lines[0].merge(&row_names);
        lines[1].merge(&column_names);
    }
    let names = || parent_grid_lines.ok_or("missing named grid template");
    if let Some(Property::NamedColumn(name)) = node.get(Kind::NamedColumn) {
        style.grid_item.placement[0][0] = names()?[1].resolve_edge(name, false)?;
    }
    if let Some(Property::NamedColumnEnd(name)) = node.get(Kind::NamedColumnEnd) {
        style.grid_item.placement[0][1] = names()?[1].resolve_edge(name, true)?;
    }
    if let Some(Property::NamedArea(name)) = node.get(Kind::NamedArea) {
        for axis in 0..2 {
            let lines = &names()?[1 - axis];
            style.grid_item.placement[axis] = [
                lines.resolve_edge(name, false)?,
                lines.resolve_edge(name, true)?,
            ];
        }
    }
    style.scrollbar_gutter =
        crate::scroll_hosts::gutters(bars[index], style.writing.direction, pixels);
    let hidden = hidden || style.display == Display::None;
    inline.push(!hidden && style.display == Display::Inline && !node.element.is_replaced());
    let key = tree.insert(Some(parent), style);
    if key.index as usize != inline.len() {
        return Err(format!(
            "authored box {} has tree key {}",
            inline.len() - 1,
            key.index
        ));
    }
    tree.set_text_style(key, text_style);
    keys.push(key);
    features.read(node, tree, key, parent);
    if let Some(metrics) = node.element.leaf_metrics() {
        tree.set_measured_leaf(key, tree.epoch(key), Some(Rc::new(metrics)))
            .map_err(|_| {
                format!(
                    "the tree superseded the image measurement for box {}",
                    key.index - 1
                )
            })?;
    }
    if !node.text.is_empty() {
        tree.set_text(key, node.text.clone());
    }
    for child in &node.children {
        insert(
            child,
            tree,
            key,
            pixels,
            bars,
            inline,
            keys,
            features,
            hidden,
            grid_lines.as_ref(),
        )?;
    }
    Ok(())
}

/// What the document's boxes ask of the solvers, read as they are inserted:
/// the frames for a clamp, a button or block alignment are built only for a
/// tree that has one.
#[derive(Default)]
struct Features {
    /// The boxes with a legacy line clamp; the block frame resolves its height.
    /// `probe_refusal` has refused every other spelling.
    clamps: std::collections::HashMap<NodeKey, std::num::NonZeroU8>,
    /// Each button, and whether its automatic inline size fits its content.
    buttons: std::collections::HashMap<NodeKey, bool>,
    /// Whether a box asks a block container for an inline position.
    aligned: bool,
    /// `Seeds::math_argument`.
    math_argument: Option<usize>,
}

impl Features {
    fn read(&mut self, node: &Node, tree: &SimpleTree, key: NodeKey, parent: NodeKey) {
        use crate::property::{Kind, Property};
        let style = tree.style(key);
        let parent_style = tree.style(parent);
        if let Some(Property::LegacyClamp(lines)) = node.get(Kind::LegacyClamp) {
            self.clamps.insert(key, *lines);
        }
        if node.element == crate::document::Element::Button {
            let fits = exact_layout_block::button_fits(style, Some(parent_style.display));
            self.buttons.insert(key, fits);
        }
        self.aligned |= exact_layout_block::requests_alignment(style, parent_style);
    }
}

/// The tree: the 800 × 600 shell at key 0, then the authored boxes in preorder.
fn build(
    document: &Node,
    pixels: [u16; 2],
    bars: &[[bool; 2]],
    math_argument: Option<usize>,
) -> Result<(SimpleTree, NodeKey, Vec<bool>, Vec<NodeKey>, Features), String> {
    let mut tree = SimpleTree::default();
    let (style, text) =
        viewport().computed(Default::default(), &TextStyle::default(), Display::Block);
    let root = tree.insert(None, style);
    tree.set_text_style(root, text);
    let mut inline = Vec::new();
    let mut keys = Vec::new();
    let mut features = Features {
        math_argument,
        ..Features::default()
    };
    insert(
        document,
        &mut tree,
        root,
        pixels,
        bars,
        &mut inline,
        &mut keys,
        &mut features,
        false,
        None,
    )?;
    Ok((tree, root, inline, keys, features))
}

enum Solved {
    Done(FragmentId),
    Refused(LayoutRefusal),
    Trapped(String),
}

fn panic_text(reason: Box<dyn std::any::Any + Send>) -> String {
    reason
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| reason.downcast_ref::<&str>().copied())
        .unwrap_or("non-string panic")
        .replace(['\r', '\n', '\t'], " ")
}

fn solve(job: &mut LayoutJob, root: NodeKey, slices: usize) -> Result<Solved, String> {
    let available =
        VIEWPORT.map(|px| Available::Definite(LayoutUnit::from_raw(i32::from(px) * 64)));
    let space = ConstraintSpace::root(available, EnvRevision(1));
    match catch_unwind(AssertUnwindSafe(|| job.start(root, space, Solver::Block))) {
        Err(reason) => return Ok(Solved::Trapped(panic_text(reason))),
        Ok(Err(reason)) => return Ok(Solved::Refused(reason)),
        Ok(Ok(_)) => (),
    }
    for _ in 0..slices {
        let poll = match catch_unwind(AssertUnwindSafe(|| job.step(&mut Budget::new(4096)))) {
            Err(reason) => return Ok(Solved::Trapped(panic_text(reason))),
            Ok(poll) => poll,
        };
        match poll {
            Poll::Done(accepted) => return Ok(Solved::Done(accepted.root)),
            Poll::Refused(reason) => return Ok(Solved::Refused(reason)),
            Poll::Yielded => (),
            Poll::NeedsShaping(batch) => {
                for (ticket, input) in batch.requests {
                    let run = shape(&input.request())?;
                    job.deliver_shaping(ticket, Ok(run))
                        .map_err(|e| format!("the job refused its own shaping reply: {e:?}"))?;
                }
            }
        }
    }
    Err(format!(
        "the harness's budget of {slices} slices ended before the layout did"
    ))
}

/// One fragment the engine emitted for an authored box, in page coordinates.
#[derive(Clone, Debug)]
struct Emitted {
    index: usize,
    /// The published `Fragment.index`: an inline box's piece ordinal.
    piece: u32,
    origin: [i32; 2],
    size: [i32; 2],
    /// Top, right, bottom, left.
    border: [i32; 4],
    /// Top, right, bottom, left.
    padding: [i32; 4],
    /// The fragment's overflow: its border box united with its content.
    overflow: [i32; 4],
    /// The union of the children's contributions and the line boxes, before
    /// any border box: left, top, right, bottom.
    content: Option<[i32; 4]>,
    leftward: bool,
    upward: bool,
    scroll: Option<ScrollGeometry>,
}

/// The directions toward which the box's scrolling area extends past its
/// padding box. The pinned browser follows `direction` alone for a box that
/// is not a scroll container and always extends down; a flex scroll
/// container's reversed main or cross axis turns its axis around (the
/// browser's reversed-axis controls measure each case).
pub(crate) fn overflow_directions(style: &BoxStyle) -> (bool, bool) {
    let rtl = style.writing.direction == Direction::Rtl;
    let scroll_container = style
        .overflow
        .iter()
        .any(|o| !matches!(o, Overflow::Visible | Overflow::Clip));
    let flex = matches!(style.display, Display::Flex | Display::InlineFlex);
    if !(scroll_container && flex) {
        return (rtl, false);
    }
    let row = matches!(
        style.flex_direction,
        FlexDirection::Row | FlexDirection::RowReverse
    );
    let main = matches!(
        style.flex_direction,
        FlexDirection::RowReverse | FlexDirection::ColumnReverse
    );
    let cross = style.flex_wrap == FlexWrap::WrapReverse;
    (
        rtl ^ (row && main) ^ (!row && cross),
        (!row && main) ^ (row && cross),
    )
}

fn rect_of(r: LayoutRect) -> [i32; 4] {
    [r.x.raw(), r.y.raw(), r.width.raw(), r.height.raw()]
}

fn collect(
    job: &LayoutJob,
    root: FragmentId,
    seeds: &Seeds,
    paragraphs: &[Vec<crate::lines::Paragraph>],
    text: &mut [Option<Vec<[i32; 4]>>],
    document: &Node,
) -> Result<Vec<Emitted>, String> {
    let tree = job.tree();
    let mut emitted = Vec::new();
    let mut stack = vec![(root, [0, 0])];
    while let Some((id, [x, y])) = stack.pop() {
        let f = job.arena().get(id);
        let mut content: Option<[i32; 4]> = None;
        // Children are visited in order, so a box's pieces in successive
        // columns read their lines in column order.
        let visit = stack.len();
        for child in f.children.iter() {
            let c = job.arena().get(child.fragment);
            stack.insert(
                visit,
                (
                    child.fragment,
                    [x + child.offset.x.raw(), y + child.offset.y.raw()],
                ),
            );
            let overflow = c.overflow_for_parent(tree.style(c.node));
            if has_scrollable_area(overflow) {
                let [cx, cy, cw, ch] = rect_of(overflow);
                let r = [
                    child.offset.x.raw() + cx,
                    child.offset.y.raw() + cy,
                    child.offset.x.raw() + cx + cw,
                    child.offset.y.raw() + cy + ch,
                ];
                content = Some(content.map_or(r, |u| {
                    [
                        u[0].min(r[0]),
                        u[1].min(r[1]),
                        u[2].max(r[2]),
                        u[3].max(r[3]),
                    ]
                }));
            }
        }
        if let Some(lines) = f.lines {
            let records = job.arena().lines(lines);
            #[cfg(test)]
            if let Some((id, output)) = &seeds.glyphs {
                for glyph in records
                    .iter()
                    .flat_map(|line| &line.glyphs)
                    .filter(|g| g.glyph.id == *id)
                {
                    let mut glyph = glyph.clone();
                    glyph.position.x = glyph.position.x + LayoutUnit::from_raw(x);
                    glyph.position.y = glyph.position.y + LayoutUnit::from_raw(y);
                    output.borrow_mut().push(glyph);
                }
            }
            if seeds.current {
                if let Some(owner) = (f.node.index as usize).checked_sub(1) {
                    crate::lines::attribute(&records, &paragraphs[owner], [x, y], text, &|size| {
                        let m = face_metrics(size);
                        [m.ascent, m.descent].map(|n| (n * 64.) as i32)
                    })
                    .map_err(|e| {
                        format!(
                            "box {owner}: {e} in {}",
                            crate::document::Node::html(document)
                        )
                    })?;
                }
            }
            if let Some(r) = line_extent(&records) {
                content = Some(content.map_or(r, |u| {
                    [
                        u[0].min(r[0]),
                        u[1].min(r[1]),
                        u[2].max(r[2]),
                        u[3].max(r[3]),
                    ]
                }));
            }
        }
        let Some(index) = (f.node.index as usize).checked_sub(1) else {
            continue;
        };
        let (leftward, upward) = overflow_directions(tree.style(f.node));
        let b = f.border;
        emitted.push(Emitted {
            index,
            piece: f.index,
            origin: [x, y],
            size: [f.size.width.raw(), f.size.height.raw()],
            border: [b.top.raw(), b.right.raw(), b.bottom.raw(), b.left.raw()],
            padding: {
                let p = f.padding;
                [p.top.raw(), p.right.raw(), p.bottom.raw(), p.left.raw()]
            },
            overflow: rect_of(f.overflow),
            content,
            leftward,
            upward,
            scroll: if seeds.current && tree.style(f.node).is_scroll_container() {
                f.scroll.as_deref().copied()
            } else {
                None
            },
        });
    }
    Ok(emitted)
}

/// The browser's whole-pixel scroll extent for an extent in sixty-fourths:
/// the pinned browser rounds half up, whatever the box's position (its
/// controls just below, at and just above a half pixel).
pub fn browser_pixels(units: i32) -> i32 {
    (units + 32).div_euclid(64)
}

/// The scrolling area's extent on one axis, in sixty-fourths: from the padding
/// edge at the start of the overflow direction to the farthest content edge.
/// The fragment's overflow is united with its border box, so an end that lies
/// within the end border is read from the children and line boxes.
fn axis_extent(
    reversed: bool,
    size: i32,
    [start_border, end_border]: [i32; 2],
    [overflow_start, overflow_end]: [i32; 2],
    content: Option<(i32, i32)>,
) -> i32 {
    if reversed {
        let start = if overflow_start < 0 {
            overflow_start
        } else {
            content.map_or(start_border, |(low, _)| low.clamp(0, start_border))
        };
        size - end_border - start
    } else {
        let end = if overflow_end > size {
            overflow_end
        } else {
            content.map_or(size - end_border, |(_, high)| {
                high.clamp(size - end_border, size)
            })
        };
        end - start_border
    }
}

/// The union of a fragment's line boxes: each line's scrollable inline
/// extent (its justified ranges and inline box edges included), and its block
/// offset and height from the published record.
pub(crate) fn line_extent(lines: &[LineRecord]) -> Option<[i32; 4]> {
    let mut union: Option<[i32; 4]> = None;
    for line in lines {
        let [left, right] = line.inline_extent.map(|edge| edge.raw());
        let y = line.origin.y.raw();
        let r = [left, y, right, y + line.height.raw()];
        union = Some(union.map_or(r, |u| {
            [
                u[0].min(r[0]),
                u[1].min(r[1]),
                u[2].max(r[2]),
                u[3].max(r[3]),
            ]
        }));
    }
    union
}

fn scroll_extent(e: &Emitted) -> [i32; 2] {
    let [top, right, bottom, left] = e.border;
    let [ox, oy, ow, oh] = e.overflow;
    let x = axis_extent(
        e.leftward,
        e.size[0],
        [left, right],
        [ox, ox + ow],
        e.content.map(|c| (c[0], c[2])),
    );
    let y = axis_extent(
        e.upward,
        e.size[1],
        [top, bottom],
        [oy, oy + oh],
        e.content.map(|c| (c[1], c[3])),
    );
    [x, y].map(browser_pixels)
}

/// Presence comes from the fragments the engine emitted: a box with none is
/// absent, whatever its style says. A non-atomic inline box is the exception:
/// its pieces are its fragments, none or several, placed in the order of
/// their published `Fragment.index` (which must run 0, 1, … without a gap or
/// a repeat), and its own text is compared line by line.
fn project(
    emitted: &[Emitted],
    inline: &[bool],
    mut text: Vec<Option<Vec<[i32; 4]>>>,
    glyphless: &[bool],
    columns: bool,
) -> Result<Reading, String> {
    let count = inline.len();
    let mut frames: Frames = vec![None; count];
    let mut fragments = vec![0; count];
    let mut pieces: Vec<Vec<Option<[i32; 4]>>> = vec![Vec::new(); count];
    let mut block_extents = columns.then(|| vec![[0, 0]; count]);
    // Each piece's content edge: where the browser draws a box's own text
    // that has no glyph (an untaken soft hyphen), a zero-width rectangle.
    let mut content: Vec<Vec<[i32; 4]>> = vec![Vec::new(); count];
    for e in emitted {
        let slot = frames
            .get_mut(e.index)
            .ok_or_else(|| format!("a fragment names box {} of {count}", e.index))?;
        fragments[e.index] += 1;
        let rect = [e.origin[0], e.origin[1], e.size[0], e.size[1]];
        if inline[e.index] {
            content[e.index].push([
                e.origin[0] + e.border[3] + e.padding[3],
                e.origin[1] + e.border[0] + e.padding[0],
                0,
                e.size[1] - e.border[0] - e.padding[0] - e.border[2] - e.padding[2],
            ]);
        }
        if inline[e.index] || columns {
            let list = &mut pieces[e.index];
            let at = e.piece as usize;
            if list.len() <= at {
                list.resize(at + 1, None);
            }
            if list[at].replace(rect).is_some() {
                return Err(format!("box {}: two pieces publish index {at}", e.index));
            }
        }
        *slot = Some(Frame::new(
            rect,
            e.scroll.map_or_else(
                || scroll_extent(e),
                |scroll| {
                    [scroll.overflow.width.raw(), scroll.overflow.height.raw()].map(browser_pixels)
                },
            ),
            e.scroll.map(|scroll| rect_of(scroll.port)),
        ));
        if let Some(extents) = &mut block_extents {
            let extent = &mut extents[e.index];
            // A fragmented box's scrolling area is its padding box: each
            // piece adds its block size less the borders it keeps.
            let [_, right, _, left] = e.border;
            let [ox, _, ow, _] = e.overflow;
            let width = axis_extent(
                e.leftward,
                e.size[0],
                [left, right],
                [ox, ox + ow],
                e.content.map(|c| (c[0], c[2])),
            );
            extent[0] = extent[0].max(width);
            extent[1] += e.size[1] - e.border[0] - e.border[2];
        }
    }
    if let Some(node) = (0..count).find(|&n| !columns && fragments[n] > 1 && !inline[n]) {
        return Ok(Reading::Fragments {
            node,
            count: fragments[node],
        });
    }
    for (node, frame) in frames.iter_mut().enumerate() {
        if inline[node] || (columns && fragments[node] > 1) {
            let list = std::mem::take(&mut pieces[node])
                .into_iter()
                .enumerate()
                .map(|(at, rect)| {
                    rect.ok_or_else(|| format!("box {node}: no piece publishes index {at}"))
                })
                .collect::<Result<Vec<_>, _>>()?;
            if inline[node] {
                let rect = list.first().copied().unwrap_or_default();
                frame.replace(Frame {
                    pieces: Some(list),
                    ..Frame::new(rect, [0, 0], None)
                });
            } else {
                let f = frame.as_mut().unwrap();
                // The browser joins nonempty border rectangles. With only
                // empty pieces, it reports the last piece in column order.
                let mut visible = list.iter().filter(|r| r[2] > 0 && r[3] > 0);
                let &[mut left, mut top, w, h] =
                    visible.next().unwrap_or_else(|| list.last().unwrap());
                let (mut right, mut bottom) = (left + w, top + h);
                for &[x, y, w, h] in visible {
                    left = left.min(x);
                    top = top.min(y);
                    right = right.max(x + w);
                    bottom = bottom.max(y + h);
                }
                f.rect = [left, top, right - left, bottom - top];
                f.scroll = block_extents.as_ref().unwrap()[node].map(browser_pixels);
                f.fragments = Some(list);
            }
        }
        if let Some(frame) = frame {
            frame.text = text[node].take();
            if inline[node] && frame.text.as_ref().is_some_and(Vec::is_empty) && glyphless[node] {
                frame.text = Some(std::mem::take(&mut content[node]));
            }
        }
    }
    Ok(Reading::Frames(frames))
}

/// The seed for the projection by index: the first inline box with two
/// pieces has the indices of pieces 0 and 1 exchanged, coordinates kept.
fn swap_first_piece_indices(emitted: &mut [Emitted], inline: &[bool]) -> Result<(), String> {
    let node = (0..inline.len())
        .find(|&n| inline[n] && emitted.iter().filter(|e| e.index == n).count() >= 2)
        .ok_or("no inline box with two pieces to swap")?;
    for e in emitted
        .iter_mut()
        .filter(|e| e.index == node && e.piece < 2)
    {
        e.piece = 1 - e.piece;
    }
    Ok(())
}

struct Panicking;

impl SolverFrame for Panicking {
    fn step(&mut self, _: &mut StepContext<'_>, _: &mut Budget) -> FrameStep {
        panic!("seeded solver panic")
    }
}

fn shape(request: &ShapeRequest<'_>) -> Result<ShapedRun, String> {
    let target = request
        .paragraph
        .get(request.target.clone())
        .ok_or("invalid shaping target")?;
    if target == "\u{fffc}" {
        // The inline formatting context supplies the atomic box's advance.
        return Ok(ShapedRun {
            glyphs: Box::default(),
            font: request.font,
            unsafe_to_break: None,
            unsafe_to_concat: None,
        });
    }
    // The hyphen a taken soft hyphen draws is one em in the pinned face,
    // like every glyph the corpus draws (the soft-hyphen controls of the
    // space-before-a-positioned-box family measure it).
    // Ahem also supplies a one-em horizontal ellipsis.
    // The paragraph-edge face supplies square Han and Hebrew glyphs.
    if !target
        .chars()
        .all(|c| c.is_ascii() || matches!(c, '…' | '\u{2010}' | '中' | '文' | 'א' | 'ב'))
    {
        return Err(format!("no captured single-em advance for {target:?}"));
    }
    Ok(DeterministicShaper {
        em: request.font.size(),
    }
    .shape(request))
}

struct Ahem {
    metrics: fn(f32) -> FontMetrics,
}

/// The pinned Ahem face: ascent 800 and descent 200 of 1,000 units, no line
/// gap. The browser's font backend rounds each to a whole pixel at the used
/// size (its baseline control measures this at every size the generator
/// uses), so both are handed over as those whole pixels, which `f32` holds
/// exactly and which sum to the em.
pub(crate) fn face_metrics(em: f32) -> FontMetrics {
    let ascent = (0.8 * f64::from(em)).round() as f32;
    let descent = (0.2 * f64::from(em)).round() as f32;
    FontMetrics {
        ascent,
        descent,
        line_gap: 0.,
        x_height: 0.8 * em,
        alphabetic_baseline: 0.,
        ideographic_baseline: -descent,
        hanging_baseline: ascent,
    }
}

impl Shaper for Ahem {
    fn shape(&mut self, request: &ShapeRequest<'_>) -> ShapedRun {
        DeterministicShaper {
            em: request.font.size(),
        }
        .shape(request)
    }

    fn metrics(&mut self, font: FontId) -> FontMetrics {
        (self.metrics)(font.size())
    }

    fn fallback(
        &mut self,
        text: &str,
        style: &FontStyle,
        lang: Lang,
    ) -> Vec<(std::ops::Range<usize>, FontId)> {
        DeterministicShaper::default().fallback(text, style, lang)
    }

    fn word_boundaries(&mut self, _: &str, _: Lang) -> Option<Segmentation> {
        None
    }

    fn capabilities(&self) -> ShaperCapabilities {
        DeterministicShaper::default().capabilities()
    }
}

#[cfg(test)]
#[path = "engine_tests.rs"]
mod tests;
