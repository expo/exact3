//! The engine's reading of a control. It follows the corpus's reading path
//! (`engine.rs`): the same viewport shell, registry, Ahem metrics, slice
//! budget, projection and scroll extents. It differs where a control needs
//! more than a generated document: inline spans and text runs that are not
//! measured boxes, the zero-width bidirectional marks (no glyph advance in
//! either engine), and a control laid out as the job's own root.
use super::{Control, Part, C};
use crate::document::{viewport, Node, VIEWPORT};
use crate::engine::{browser_pixels, face_metrics, line_extent, overflow_directions};
use crate::geometry::{Frame, Frames};
use exact_layout::*;
use std::panic::{catch_unwind, AssertUnwindSafe};

const SLICES: usize = 4096;

/// The engine's frames, or why it produced none.
pub fn read(control: &Control) -> Result<Frames, String> {
    read_with(control, exact_layout_flex::flex_factory)
}

/// The engine's frames with flex containers solved by `flex`: the product's
/// factory, which takes the stack path where it admits a line, or the
/// general path alone.
pub fn read_with(control: &Control, flex: SolverFactory) -> Result<Frames, String> {
    layout(control, flex).map(|(frames, _)| frames)
}

/// The product factory's frames and, in a build with debug assertions, how
/// many lines of the control's root took the stack path and the general
/// path (`Budget::flex_paths`). The product build has no counter.
pub fn read_paths(control: &Control) -> (Result<Frames, String>, Option<[u32; 2]>) {
    let mut paths = cfg!(debug_assertions).then_some([0; 2]);
    let frames = counted(control, exact_layout_flex::flex_factory, &mut paths);
    (frames.map(|(frames, _)| frames), paths)
}

type Intervals = Vec<Option<[i32; 4]>>;

pub(super) fn layout(
    control: &Control,
    flex: SolverFactory,
) -> Result<(Frames, Intervals), String> {
    counted(control, flex, &mut None)
}

fn counted(
    control: &Control,
    flex: SolverFactory,
    paths: &mut Option<[u32; 2]>,
) -> Result<(Frames, Intervals), String> {
    let mut tree = SimpleTree::default();
    let (style, text) =
        viewport().computed(Default::default(), &TextStyle::default(), Display::Block);
    let shell = tree.insert(None, style);
    tree.set_text_style(shell, text);
    // Tree key index to measured box.
    let mut measured = vec![None];
    insert(&control.root, &mut tree, shell, &mut measured, &mut 0);
    let count = control.root.count();
    let root = if control.job_root {
        NodeKey {
            index: 1,
            generation: 0,
        }
    } else {
        shell
    };
    let solver = match tree.style(root).display {
        Display::Flex | Display::InlineFlex => Solver::Flex,
        Display::Grid | Display::InlineGrid => Solver::Grid,
        _ => Solver::Block,
    };
    let mut registry = SolverRegistry::new(exact_layout_block::block_factory);
    registry.flex = flex;
    exact_layout_grid::register_grid(&mut registry);
    let registry = registry.with_configured_factory(move |question| {
        (question.solver == Solver::Block).then(|| {
            let frame = exact_layout_block::BlockFrame::new(&question.kind)
                .with_font_services(Box::new(Ahem));
            Ok(Box::new(frame) as Box<dyn SolverFrame>)
        })
    });
    let releases = LayoutReleases::default();
    let mut job = releases.job(1, 1, tree, registry);
    let accepted = solve(&mut job, root, solver, paths)?;
    project(&job, accepted, &measured, count)
}

fn insert(
    c: &C,
    tree: &mut SimpleTree,
    parent: NodeKey,
    measured: &mut Vec<Option<usize>>,
    index: &mut usize,
) {
    let node = Node {
        properties: c.properties.clone(),
        ..Node::default()
    };
    let (mut style, mut text) = node.computed(
        tree.style(parent).writing,
        tree.text_style(parent),
        tree.style(parent).display,
    );
    if c.span {
        style.display = Display::Inline;
        // A span's `unicode-bidi` is the initial value.
        text.unicode_bidi = UnicodeBidi::Normal;
        for property in &c.properties {
            property.apply(&mut style, &mut text);
        }
    }
    for extra in &c.extra {
        extra.apply(&mut style, &mut text);
    }
    let key = tree.insert(Some(parent), style);
    tree.set_text_style(key, text.clone());
    measured.push((!c.span).then(|| {
        *index += 1;
        *index - 1
    }));
    for (i, part) in c.parts.iter().enumerate() {
        match part {
            Part::Text(run) if i == 0 => tree.set_text(key, run.clone()),
            // A later run is an anonymous inline: a span with no declarations.
            Part::Text(run) => {
                let mut style = BoxStyle {
                    display: Display::Inline,
                    ..BoxStyle::default()
                };
                style.writing.direction = tree.style(key).writing.direction;
                let anonymous = tree.insert(Some(key), style);
                let mut inherited = text.clone();
                inherited.unicode_bidi = UnicodeBidi::Normal;
                tree.set_text_style(anonymous, inherited);
                tree.set_text(anonymous, run.clone());
                measured.push(None);
            }
            Part::Box(child) => insert(child, tree, key, measured, index),
        }
    }
}

fn solve(
    job: &mut LayoutJob,
    root: NodeKey,
    solver: Solver,
    paths: &mut Option<[u32; 2]>,
) -> Result<FragmentId, String> {
    let available =
        VIEWPORT.map(|px| Available::Definite(LayoutUnit::from_raw(i32::from(px) * 64)));
    let space = ConstraintSpace::root(available, EnvRevision(1));
    // The product build has no counter.
    #[cfg(not(debug_assertions))]
    let _ = paths;
    let trap = |reason: Box<dyn std::any::Any + Send>| {
        let text = reason
            .downcast_ref::<String>()
            .cloned()
            .or_else(|| reason.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_default();
        format!("trapped: {}", text.replace(['\r', '\n', '\t'], " "))
    };
    match catch_unwind(AssertUnwindSafe(|| job.start(root, space, solver))) {
        Err(reason) => return Err(trap(reason)),
        Ok(Err(reason)) => return Err(format!("refused: {reason:?}")),
        Ok(Ok(_)) => (),
    }
    for _ in 0..SLICES {
        let mut budget = Budget::new(4096);
        // The control's root is the first box under the viewport shell.
        #[cfg(debug_assertions)]
        if let Some([stack, general]) = *paths {
            budget.flex_paths = Some(FlexPathCounts {
                node: NodeKey {
                    index: 1,
                    generation: 0,
                },
                stack,
                general,
            });
        }
        let poll = catch_unwind(AssertUnwindSafe(|| job.step(&mut budget))).map_err(trap)?;
        #[cfg(debug_assertions)]
        if let Some(counts) = budget.flex_paths {
            *paths = Some([counts.stack, counts.general]);
        }
        match poll {
            Poll::Done(accepted) => return Ok(accepted.root),
            Poll::Refused(reason) => return Err(format!("refused: {reason:?}")),
            Poll::Yielded => (),
            Poll::NeedsShaping(batch) => {
                for (ticket, input) in batch.requests {
                    let run = Ahem.shape(&input.request());
                    job.deliver_shaping(ticket, Ok(run))
                        .map_err(|e| format!("the job refused its own shaping reply: {e:?}"))?;
                }
            }
        }
    }
    Err("the slice budget ended before the layout did".into())
}

fn union(u: Option<[i32; 4]>, r: [i32; 4]) -> Option<[i32; 4]> {
    Some(u.map_or(r, |u| {
        [
            u[0].min(r[0]),
            u[1].min(r[1]),
            u[2].max(r[2]),
            u[3].max(r[3]),
        ]
    }))
}

fn project(
    job: &LayoutJob,
    root: FragmentId,
    measured: &[Option<usize>],
    count: usize,
) -> Result<(Frames, Intervals), String> {
    let mut intervals = vec![None; count];
    let tree = job.tree();
    let mut frames: Frames = vec![None; count];
    let mut seen = vec![0; count];
    let mut stack = vec![(root, [0, 0])];
    while let Some((id, [x, y])) = stack.pop() {
        let f = job.arena().get(id);
        let mut content = None;
        for child in f.children.iter() {
            let c = job.arena().get(child.fragment);
            let r = c.overflow_for_parent(tree.style(c.node));
            let (ox, oy) = (child.offset.x.raw(), child.offset.y.raw());
            content = union(
                content,
                [
                    ox + r.x.raw(),
                    oy + r.y.raw(),
                    ox + r.x.raw() + r.width.raw(),
                    oy + r.y.raw() + r.height.raw(),
                ],
            );
            stack.push((child.fragment, [x + ox, y + oy]));
        }
        if let Some(lines) = f.lines {
            if let Some(r) = line_extent(&job.arena().lines(lines)) {
                content = union(content, r);
            }
        }
        // An anonymous text box is no authored box.
        let Some(&Some(index)) = measured
            .get(f.node.index as usize)
            .filter(|_| !f.node.is_anonymous_text())
        else {
            continue;
        };
        seen[index] += 1;
        let (leftward, upward) = overflow_directions(tree.style(f.node));
        let b = f.border;
        let o = f.overflow;
        let size = [f.size.width.raw(), f.size.height.raw()];
        let sx = axis_extent(
            leftward,
            size[0],
            [b.left.raw(), b.right.raw()],
            [o.x.raw(), o.x.raw() + o.width.raw()],
            content.map(|c| (c[0], c[2])),
        );
        let sy = axis_extent(
            upward,
            size[1],
            [b.top.raw(), b.bottom.raw()],
            [o.y.raw(), o.y.raw() + o.height.raw()],
            content.map(|c| (c[1], c[3])),
        );
        // A scroll container's scrolling area is its published scrollable
        // overflow, as the corpus reads it (`engine::project`).
        if let Some(s) = f.scroll.as_deref() {
            let low = [s.overflow.x, s.overflow.y];
            // The browser scrolls in integer offsets from its integer
            // scroll origin. It snaps the extent separately, so the
            // positive endpoint of a reversed axis can be one pixel.
            let [x, y] = low.map(|u| u.raw() / 64);
            let dx = browser_pixels(s.overflow.width.raw()) - browser_pixels(s.port.width.raw());
            let dy = browser_pixels(s.overflow.height.raw()) - browser_pixels(s.port.height.raw());
            intervals[index] = Some([x, y, x + dx, y + dy]);
        }
        let extents = f.scroll.as_deref().map_or([sx, sy], |scroll| {
            [scroll.overflow.width.raw(), scroll.overflow.height.raw()]
        });
        frames[index] = Some(Frame::new(
            [x, y, size[0], size[1]],
            extents.map(browser_pixels),
            None,
        ));
    }
    if let Some(node) = seen.iter().position(|&n| n > 1) {
        return Err(format!("box {node} has {} fragments", seen[node]));
    }
    Ok((frames, intervals))
}

/// As `engine::axis_extent`.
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

struct Ahem;

impl Shaper for Ahem {
    fn shape(&mut self, request: &ShapeRequest<'_>) -> ShapedRun {
        let mut run = DeterministicShaper {
            em: request.font.size(),
        }
        .shape(request);
        let text = request.paragraph;
        let mut glyphs: Vec<_> = run.glyphs.iter().cloned().collect();
        for g in &mut glyphs {
            let ch = text[g.cluster as usize..].chars().next();
            if matches!(ch, Some('\u{200e}' | '\u{200f}')) {
                g.advance = 0.;
            }
        }
        run.glyphs = glyphs.into();
        run
    }

    fn metrics(&mut self, font: FontId) -> FontMetrics {
        face_metrics(font.size())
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
