//! Where a line's content, its trailing white space and its last places
//! end, found a cell a paint step.
use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;

/// The walks back from a line's end that find where its content, its
/// trailing white space and its last places end.
#[derive(Clone, Copy)]
pub(super) enum Ends {
    /// Over the places that end the line's content, having passed one.
    Content { stepped: bool },
    /// Over the white space the line keeps and the places among it.
    Places,
    /// Over empty inlines and places after a soft hyphen at the line end.
    Hyphen { last: usize },
}

impl PaintJob {
    /// One cell of the walks that find where the line's content, its
    /// trailing white space and its last places end; false once they have
    /// ended, having read none. An out-of-flow box's place is no content of
    /// its line: white space that would trail without it trails before it
    /// (CSS Text 3 §4.1.3). The place stays on the line only where that
    /// space fits, so the measure counts the space and the painted line
    /// does not. A paragraph without empty or positioned inlines needs no backward walk.
    pub(super) fn find_ends(&mut self, p: PreparedRef<'_>) -> bool {
        let cells = &p.flow.cells;
        let placed = p.flow.has_place;
        loop {
            #[cfg(test)]
            let whole = self.whole_walk;
            #[cfg(not(test))]
            let whole: Option<usize> = None;
            match self.ends {
                None => return false,
                // The line's content ends before the last run of trailing
                // white space and places, however they alternate.
                Some(Ends::Content { stepped }) => {
                    let read = placed && self.fit_end > self.first;
                    let place = read && cells[self.fit_end - 1].is_place();
                    #[cfg(test)]
                    {
                        self.end_reads[0] += usize::from(read);
                    }
                    if place {
                        self.fit_end -= 1;
                        self.ends = Some(Ends::Content { stepped: true });
                    } else if stepped {
                        // Past a place, white space before it trails too.
                        let trimmed = p.trim_end_at(self.fit_end).max(self.first);
                        self.space |= trimmed < self.fit_end;
                        self.fit_end = trimmed;
                        self.ends = Some(Ends::Content { stepped: false });
                    } else {
                        // White space the line keeps is still its trailing
                        // white space when the line is reordered (UAX #9
                        // L1), and a place among it does not end it.
                        self.places = self.fit_end;
                        self.ends = Some(Ends::Places);
                    }
                    if read && whole != Some(0) {
                        return true;
                    }
                }
                Some(Ends::Places) => {
                    let read = placed && self.places > self.first;
                    let trails = read && {
                        let c = cells[self.places - 1];
                        c.is_place() || matches!(c.ch(), ' ' | '\t')
                    };
                    #[cfg(test)]
                    {
                        self.end_reads[1] += usize::from(read);
                    }
                    if trails {
                        self.places -= 1;
                    } else {
                        self.ends = Some(Ends::Hyphen { last: self.end });
                    }
                    if read && whole != Some(1) {
                        return true;
                    }
                }
                // A soft hyphen taken at the line's end shows its hyphen
                // past trailing paint positions, which have no text.
                Some(Ends::Hyphen { last }) => {
                    let ends_paragraph = self.b.byte() >= p.flow.text.len();
                    let read = !ends_paragraph
                        && p.flow.has_paint_positions
                        && p.settings.applies(PlaceRule::SoftHyphen)
                        && last > self.start;
                    #[cfg(test)]
                    {
                        self.end_reads[2] += usize::from(read);
                    }
                    if read && cells[last - 1].is_outside_line_breaking() {
                        self.ends = Some(Ends::Hyphen { last: last - 1 });
                    } else {
                        if !ends_paragraph && last > self.start && cells[last - 1].ch() == '\u{ad}'
                        {
                            self.hyphen_end = Some(p.flow.byte(last));
                        }
                        self.found_ends(p);
                    }
                    if read && whole != Some(2) {
                        return true;
                    }
                }
            }
        }
    }

    /// The line's ends are found: the places that end it keep their
    /// positions in its content where no white space stands before them
    /// and no hyphen is drawn there, so an inline box around one has a
    /// piece there.
    fn found_ends(&mut self, p: PreparedRef<'_>) {
        self.ends = None;
        if !self.space && self.hyphen_end.is_none() {
            self.fit_end = p.trim_end_at(self.end).max(self.first);
        }
        let leading_and_trailing = p.styles[0].white_space == WhiteSpace::BreakSpaces
            && self.fit_end > self.first
            && p.flow.cells[self.first].ch() == ' '
            && p.flow.cells[self.fit_end - 1].ch() == ' ';
        self.skipped_space = if p.base_at(self.start) == 1 && !leading_and_trailing {
            self.first
        } else {
            self.fit_end.saturating_sub(1)
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Cost law (LLP 1177.010 W10): finding the white space that trails
    /// before the places that end a line reads each cell of the line at
    /// most once, however many runs of space and place alternate there.
    #[test]
    fn the_walk_over_places_that_end_a_line_reads_each_cell_once() {
        for groups in [32usize, 256] {
            let mut items = Items::default();
            items.push_text("X", 0, 0);
            for group in 0..groups {
                let at = 1 + 2 * group;
                items.push_text(" ", at, 0);
                items.push(
                    ItemKind::AtomicInline {
                        node: NodeKey {
                            index: group as u32,
                            generation: 0,
                        },
                        width: LayoutUnit::ZERO,
                        height: LayoutUnit::ZERO,
                        baseline: LayoutUnit::ZERO,
                        vertical_align: VerticalAlign::Baseline,
                        out_of_flow: true,
                    },
                    at + 1..at + 2,
                    0,
                );
            }
            let mut shaper = DeterministicShaper { em: 1. };
            // Preserved, so that no space collapses across a place.
            let style = TextStyle {
                white_space: WhiteSpace::PreWrap,
                ..Default::default()
            };
            let p = Prepared::new(&items, &[style], Settings::default(), &mut shaper).unwrap();
            let cells = 1 + 2 * groups;
            assert_eq!(p.flow.cells.len(), cells);
            let paint = || {
                let mut job = PaintJob::new(
                    p.as_ref(),
                    0,
                    *p.breaks.last().unwrap(),
                    LayoutUnit::ZERO,
                    0.,
                    1e6,
                );
                while job.find_ends(p.as_ref()) {}
                job
            };
            let job = paint();
            // Every space trails: the painted line is the first cell, and
            // its trailing white space and places begin right after it.
            assert_eq!((job.fit_end, job.places), (1, 1));
            for seed in [false, true] {
                // Seed: the walk made a second time.
                let reads = job.end_reads[0] + if seed { paint().end_reads[0] } else { 0 };
                assert_eq!(reads <= cells, !seed);
                println!("{cells} cells, seed {seed}: {reads} of {cells} reads");
            }
        }
    }

    /// Cost law (LLP 1177.010 W10, LLP 1186 §3.2): the walks that find where
    /// a line's content, its trailing white space and its last places end
    /// read no cell when the job is built and one a step after, so no call
    /// between two yields reads more cells than the paint bound, on the
    /// worst line of each walk: places after one character; white space
    /// the line keeps with a place after each; places after a taken soft
    /// hyphen. Each walk reads a cell of its line at most once and the cell
    /// that ends it twice at most, and a paragraph without paint positions reads
    /// none. Seeded: each walk run to its end in one step, and a paragraph
    /// with no place walked as one that has one.
    #[test]
    fn no_call_between_two_yields_reads_more_of_a_lines_end_than_the_paint_bound() {
        let place = |index| ItemKind::AtomicInline {
            node: NodeKey {
                index,
                generation: 0,
            },
            width: LayoutUnit::ZERO,
            height: LayoutUnit::ZERO,
            baseline: LayoutUnit::ZERO,
            vertical_align: VerticalAlign::Baseline,
            out_of_flow: true,
        };
        // The line of a walk: its paragraph and the break that ends it.
        let worst = |walk: usize, n: usize, places: bool, empties: bool| {
            let mut items = Items::default();
            let mut at = 0;
            let text = |items: &mut Items, at: &mut usize, s: &str| {
                items.push_text(s, *at, 0);
                *at += s.len();
            };
            text(&mut items, &mut at, if walk == 2 { "X\u{ad}" } else { "X" });
            for index in 0..n {
                if walk == 1 {
                    text(&mut items, &mut at, " ");
                }
                if empties {
                    items.push(ItemKind::EmptyInline { decorated: false }, at..at, 0);
                } else if places {
                    items.push(place(index as u32), at..at + 1, 0);
                    at += 1;
                } else {
                    text(&mut items, &mut at, " ");
                }
            }
            if walk == 2 {
                text(&mut items, &mut at, "Y");
            }
            let style = TextStyle {
                white_space: if walk == 1 {
                    WhiteSpace::BreakSpaces
                } else {
                    WhiteSpace::Normal
                },
                ..Default::default()
            };
            let mut shaper = DeterministicShaper { em: 1. };
            let p = Prepared::new(&items, &[style], Settings::default(), &mut shaper).unwrap();
            let end = p.flow.cells.len() - usize::from(walk == 2);
            let b = *p
                .breaks
                .iter()
                .find(|b| p.flow.index(b.byte()) == end)
                .expect("a break after the places");
            (p, b)
        };
        // The cells each walk read, the most any call read, and the steps.
        let run = |p: &Prepared, b: BreakPoint, whole: Option<usize>| {
            let mut job = PaintJob::new(p.as_ref(), 0, b, LayoutUnit::ZERO, 0., 1e6);
            assert_eq!(job.end_reads, [0; 3], "a cell read before the first charge");
            job.whole_walk = whole;
            let mut shaper = DeterministicShaper { em: 1. };
            let mut widest = 0;
            loop {
                let (reads, steps) = (job.end_reads.iter().sum::<usize>(), job.steps);
                let done = job
                    .poll(p.as_ref(), &mut shaper, &mut Budget::new(1))
                    .is_ready();
                widest = widest.max(job.end_reads.iter().sum::<usize>() - reads);
                assert!(job.steps - steps <= STEPS_PER_CHARGE);
                if done {
                    return (job.end_reads, widest, job.steps);
                }
            }
        };
        for n in [512usize, 4096] {
            for walk in 0..3 {
                let (mut p, b) = worst(walk, n, true, false);
                let cells = p.flow.index(b.byte());
                let (reads, widest, steps) = run(&p, b, None);
                assert!(
                    reads[walk] >= n,
                    "walk {walk} reads {reads:?} of {n} places"
                );
                assert!(
                    reads.iter().all(|&r| r <= cells + 2),
                    "{reads:?} of {cells}"
                );
                assert!(
                    widest <= STEPS_PER_CHARGE,
                    "walk {walk}: {widest} in a call"
                );
                // Seed: the walk run to its end in one step.
                let (seeded, whole, _) = run(&p, b, Some(walk));
                assert_eq!(seeded, reads);
                assert!(whole > STEPS_PER_CHARGE, "walk {walk}: {whole} unrefused");
                // Every cell read is a step: the same line read by no walk
                // takes that many fewer.
                let core = alloc::rc::Rc::make_mut(&mut p.core);
                core.flow.has_place = false;
                core.flow.has_paint_positions = false;
                let (none, _, unwalked) = run(&p, b, None);
                assert_eq!(none, [0; 3]);
                if walk == 0 {
                    assert_eq!(steps, unwalked + reads.iter().sum::<usize>());
                }
                println!(
                    "walk {walk}, {n} places: {reads:?} cells read, at most {widest} a call, \
                     {steps} steps; seeded {whole} in one call"
                );
                let (mut p, b) = worst(walk, n, false, false);
                assert_eq!(run(&p, b, None).0, [0; 3]);
                // Seed: a paragraph with no place walked as one that has one.
                let core = alloc::rc::Rc::make_mut(&mut p.core);
                core.flow.has_place = true;
                core.flow.has_paint_positions = true;
                assert!(run(&p, b, None).0.iter().sum::<usize>() > 0);
            }
            let (p, b) = worst(2, n, false, true);
            assert!(!p.flow.has_place && p.flow.has_paint_positions);
            let ([_, _, reads], widest, _) = run(&p, b, None);
            assert_eq!(reads, n + 1);
            assert!(widest <= STEPS_PER_CHARGE);
        }
    }
}
