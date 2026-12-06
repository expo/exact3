//! Whether inline content follows a positioned box (LLP 1186 §2.1): the
//! look-ahead a block frame makes for a positioned child that no inline
//! content of its run stands before, kept for the run of positioned
//! children the walk is in. Only a frame registered with it links it.
use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use core::any::Any;

/// A look-ahead: where its scan stands in flattened flow order and, once it
/// has ended, what it found there. The answer stands for every positioned
/// child the scan passed, so a run of positioned children is scanned once,
/// whatever their parents.
pub(crate) struct LookAhead {
    /// The `display: contents` elements the scan is inside below the walk's
    /// own, each with the index of its next child.
    entered: Vec<(NodeKey, usize)>,
    /// How many of the walk's `display: contents` elements the scan is
    /// still inside, and the index it reads next there.
    level: usize,
    at: usize,
    /// A positioned box ends the scan: a block-level box in flow stands
    /// before the child it began at.
    next_only: bool,
    /// The parent of the child the scan began at.
    parent: NodeKey,
    /// Where the positioned boxes the scan read past stand, each a parent
    /// and an index among its children, in flow order, and how many of
    /// them the walk has met: it meets them in that order, and the scan
    /// answers for them alone.
    passed: Vec<(NodeKey, usize)>,
    met: usize,
    /// Whether inline content stands where the scan ended.
    found: Option<bool>,
    text_scan: TextScan,
}

/// The look-ahead a frame keeps, in the place it keeps what its inline
/// phase holds between runs.
fn kept(held: &mut Option<Box<dyn Any>>) -> &mut Option<Box<dyn Any>> {
    let held = held.get_or_insert_with(|| Box::new(inline::Held::default()));
    &mut held.downcast_mut::<inline::Held>().unwrap().lookahead
}

impl MeasuredBlockFrame {
    /// Whether inline content follows the positioned child at the walk's
    /// position before a block-level box, a float or the end, or nothing
    /// while the scan has siblings to read: it reads one a frame step, each
    /// charged by the job, and each once a run of positioned children.
    /// Inline content is an in-flow inline-level box or a `display:
    /// contents` element's text, and no positioned box of either level;
    /// such an element's children are read as its parent's whatever its own
    /// `position` (CSS Display 3 §2.5), those of one that follows and, past
    /// its last child, what follows the one the walk is in. Positioned
    /// boxes between the child and the content are read past only while no
    /// block-level box in flow stands before them in the container: after
    /// one, the pinned browser keeps in the content's run only the
    /// positioned box next to it.
    pub(crate) fn inline_follows(&mut self, ctx: &StepContext<'_>) -> Option<bool> {
        let (parent, i) = *self.walk().last().unwrap_or(&(ctx.node, self.index));
        let contents = self.applies(BlockRule::InlineFollowsContents);
        let inside = self.applies(BlockRule::InlineInsideContents);
        let boxless = self.applies(BlockRule::ContentsMakesNoPlace);
        let mut keeps = kept(&mut self.held).take();
        let scan = keeps
            .as_mut()
            .and_then(|scan| scan.downcast_mut::<LookAhead>());
        // A scan that has ended answers for the boxes it passed, met in
        // their order; one that has not is the asking child's own.
        let answers = scan.is_some_and(|scan| {
            scan.found.is_none()
                || ((contents || scan.parent == parent) && {
                    let mut passed = false;
                    while let Some(&place) = scan.passed.get(scan.met) {
                        scan.met += 1;
                        passed = place == (parent, i);
                        if passed {
                            break;
                        }
                    }
                    passed
                })
        });
        #[cfg(all(test, debug_assertions))]
        let answers = answers
            && keeps
                .as_ref()
                .and_then(|scan| scan.downcast_ref::<LookAhead>())
                .is_some_and(|scan| {
                    scan.found.is_none() || self.place_excess != Some(place_seed::Excess::Rescan)
                });
        if !answers {
            keeps = Some(Box::new(LookAhead {
                entered: Vec::new(),
                level: self.walk().len(),
                at: i + 1,
                next_only: self.after_block && self.applies(BlockRule::LastPlaceOpensItsRun),
                parent,
                passed: Vec::new(),
                met: 0,
                found: None,
                text_scan: TextScan::default(),
            }));
        }
        let scan = keeps
            .as_mut()
            .and_then(|scan| scan.downcast_mut::<LookAhead>())?;
        while scan.found.is_none() {
            let outer = match scan.level {
                0 => ctx.node,
                level => self.walk()[level - 1].0,
            };
            let (node, at) = scan.entered.last().copied().unwrap_or((outer, scan.at));
            let Some(&c) = ctx.tree.children(node).get(at) else {
                if scan.entered.pop().is_some() {
                    continue;
                }
                if scan.level == 0 || !contents {
                    scan.found = Some(false);
                    break;
                }
                // Past the last child of the element the walk is in: what
                // follows that element.
                scan.level -= 1;
                scan.at = match scan.level {
                    0 => self.index,
                    level => self.walk()[level - 1].1,
                };
                continue;
            };
            #[cfg(debug_assertions)]
            {
                self.place_reads += 1;
            }
            let s = ctx.tree.style(c);
            let none = s.display == Display::None;
            let wrapper = s.display == Display::Contents;
            let place = !none && positioned(s) && !(wrapper && boxless);
            let enters = if !none && !place && wrapper && inside {
                let Some(renders) = scan.text_scan.step(ctx.tree, c) else {
                    break;
                };
                !renders
            } else {
                false
            };
            if place && scan.next_only {
                scan.found = Some(false);
            } else if !(none || place || enters) {
                scan.found = Some(is_inline(s) || wrapper);
            } else {
                if place {
                    scan.passed.push((node, at));
                }
                match scan.entered.last_mut() {
                    Some((_, next)) => *next += 1,
                    None => scan.at += 1,
                }
                if enters {
                    scan.entered.push((c, 0));
                }
                #[cfg(all(test, debug_assertions))]
                if self.place_excess == Some(place_seed::Excess::Whole) {
                    continue;
                }
                // One sibling a frame step.
                break;
            }
        }
        let follows = scan.found;
        *kept(&mut self.held) = keeps;
        follows
    }
}
