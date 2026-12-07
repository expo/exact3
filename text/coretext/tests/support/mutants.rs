//! The record's law against itself (LLP 1186 §5.7): a record that keeps the
//! law, changed in one of the ways a wrong writer would change it, is a
//! record the law must refuse. A mutant the law accepts is counted with the
//! reason it cannot tell it from a right record, or is unexplained.
use exact_layout::{Direction, TextStyle};
use exact_text::{grapheme, items::Flow, lines::Line};
use exact_text_typeset::law;
use std::collections::BTreeMap;

/// A fixed sequence of numbers.
#[derive(Default)]
pub struct Sequence(pub u64);
impl Sequence {
    pub fn next(&mut self, below: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((self.0 >> 33) as usize) % below
    }
}

/// The mutations, in the order they are reported.
pub const KINDS: [&str; 9] = [
    "two glyphs of one run with each other's source",
    "a line boundary moved by one byte",
    "a line boundary moved by one scalar",
    "a line boundary moved by one cluster",
    "a line boundary moved by one cluster, with its lines' sources",
    "a glyph dropped",
    "a glyph written twice",
    "a glyph moved to the neighbouring line",
    "a line's `forced` flipped",
];

/// Why the law accepts a mutant: what it would have to know to refuse it.
pub const REASONS: [&str; 3] = [
    // The law does not shape, so it cannot count a cluster's glyphs.
    "the cluster keeps another glyph",
    // A second glyph where the pen has not moved is a second mark.
    "the glyph has no advance",
    // The law says what a record's lines mean, not where a line may end:
    // the cells the boundary crossed have no glyph on either line.
    "the boundary crossed only cells that have no glyph",
];

/// What the law made of the mutants of the records it was given.
#[derive(Default)]
pub struct Mutants {
    pick: Sequence,
    /// By mutation: the mutants made.
    pub made: BTreeMap<&'static str, usize>,
    /// By mutation and reason: the mutants the law accepted.
    pub accepted: BTreeMap<(&'static str, &'static str), usize>,
    /// The mutants the law accepted for no reason above.
    pub unexplained: Vec<String>,
}

/// A paragraph whose records are mutated.
pub struct Paragraph<'a> {
    pub flow: &'a Flow,
    pub styles: &'a [TextStyle],
    pub direction: Direction,
}

impl Mutants {
    fn judge(
        &mut self,
        paragraph: &Paragraph<'_>,
        kind: usize,
        mutant: &[Line],
        reason: Option<usize>,
        name: &dyn Fn() -> String,
    ) {
        *self.made.entry(KINDS[kind]).or_default() += 1;
        let Paragraph {
            flow,
            styles,
            direction,
        } = paragraph;
        if law(mutant, flow, styles, *direction).is_err() {
            return;
        }
        match reason {
            Some(reason) => {
                *self
                    .accepted
                    .entry((KINDS[kind], REASONS[reason]))
                    .or_default() += 1
            }
            None => self
                .unexplained
                .push(format!("{}: {}", name(), KINDS[kind])),
        }
    }

    /// Applies each mutation once to `lines`, a record that keeps the law,
    /// where the sequence chooses.
    pub fn record(&mut self, paragraph: &Paragraph<'_>, lines: &[Line], name: &dyn Fn() -> String) {
        let flow = paragraph.flow;
        let glyphs = |line: &Line| line.glyphs.len();
        let inked: Vec<usize> = (0..lines.len())
            .filter(|l| glyphs(&lines[*l]) > 0)
            .collect();
        // Two neighbouring glyphs of one face whose sources differ.
        let pairs: Vec<(usize, usize)> = inked
            .iter()
            .flat_map(|&l| (1..glyphs(&lines[l])).map(move |g| (l, g)))
            .filter(|&(l, g)| {
                let (a, b) = (&lines[l].glyphs[g - 1], &lines[l].glyphs[g]);
                a.font == b.font && a.source != b.source
            })
            .collect();
        if !pairs.is_empty() {
            let (l, g) = pairs[self.pick.next(pairs.len())];
            let mut mutant = lines.to_vec();
            let (a, b) = mutant[l].glyphs.split_at_mut(g);
            std::mem::swap(&mut a[g - 1].source, &mut b[0].source);
            self.judge(paragraph, 0, &mutant, None, name);
        }
        // The end of one line, which begins the next: a byte, a scalar and a
        // cluster back and on, each place once. The paragraph's end moves
        // back only.
        let at = self.pick.next(lines.len());
        let end = lines[at].bytes.end;
        let last = at + 1 == lines.len();
        let scalars: Vec<usize> = flow.text.char_indices().map(|(i, _)| i).collect();
        let clusters = grapheme::boundaries(&flow.text);
        let around = |bounds: &[usize]| {
            let after = bounds.partition_point(|&b| b <= end);
            let before = bounds.partition_point(|&b| b < end);
            let back = before.checked_sub(1).map(|i| bounds[i]);
            [back, bounds.get(after).copied().or(Some(flow.text.len()))]
        };
        let mut seen = vec![end];
        let steps = [
            [end.checked_sub(1), Some(end + 1)],
            around(&scalars),
            around(&clusters),
        ];
        for (kind, targets) in steps.into_iter().enumerate() {
            for to in targets.into_iter().flatten() {
                if seen.contains(&to) || to > flow.text.len() || (last && to > end) {
                    continue;
                }
                seen.push(to);
                let mut mutant = lines.to_vec();
                mutant[at].bytes.end = to;
                if !last {
                    mutant[at + 1].bytes.start = to;
                }
                self.judge(paragraph, 1 + kind, &mutant, None, name);
            }
        }
        // The same boundary a cluster back and on, as a breaker that ended
        // the line there would write it: each line's source its cells'.
        for to in around(&clusters).into_iter().flatten() {
            if last || to <= lines[at].bytes.start || to >= lines[at + 1].bytes.end {
                continue;
            }
            let mut mutant = lines.to_vec();
            let next = flow.index(to);
            (mutant[at].bytes.end, mutant[at + 1].bytes.start) = (to, to);
            mutant[at].source.end = flow.source(next - 1).end;
            mutant[at + 1].source.start = flow.source(next).start;
            // The cells the boundary crossed, and whether any has a glyph.
            let crossed = to.min(end)..to.max(end);
            let drawn = lines[at..at + 2].iter().flat_map(|line| &line.glyphs);
            let drawn = drawn.filter(|g| crossed.contains(&(g.glyph.cluster as usize)));
            let reason = (drawn.count() == 0).then_some(2);
            self.judge(paragraph, 4, &mutant, reason, name);
        }
        if !inked.is_empty() {
            let l = inked[self.pick.next(inked.len())];
            let g = self.pick.next(glyphs(&lines[l]));
            let glyph = &lines[l].glyphs[g];
            let mut mutant = lines.to_vec();
            mutant[l].glyphs.remove(g);
            let kept = mutant[l]
                .glyphs
                .iter()
                .any(|other| other.source == glyph.source);
            self.judge(paragraph, 5, &mutant, kept.then_some(0), name);
            let mut mutant = lines.to_vec();
            mutant[l].glyphs.insert(g, glyph.clone());
            let still = glyph.glyph.advance.abs() <= 1. / 32.;
            self.judge(paragraph, 6, &mutant, still.then_some(1), name);
        }
        if lines.len() > 1 {
            // The last glyph of a line to the start of the next, or the
            // first of the next to the end of the line.
            let l = self.pick.next(lines.len() - 1);
            let down =
                glyphs(&lines[l]) > 0 && (self.pick.next(2) == 0 || glyphs(&lines[l + 1]) == 0);
            let mut mutant = lines.to_vec();
            if down {
                let glyph = mutant[l].glyphs.pop().unwrap();
                mutant[l + 1].glyphs.insert(0, glyph);
            } else if glyphs(&lines[l + 1]) > 0 {
                let glyph = mutant[l + 1].glyphs.remove(0);
                mutant[l].glyphs.push(glyph);
            }
            if down || glyphs(&lines[l + 1]) > 0 {
                self.judge(paragraph, 7, &mutant, None, name);
            }
        }
        let l = self.pick.next(lines.len());
        let mut mutant = lines.to_vec();
        mutant[l].forced ^= true;
        self.judge(paragraph, 8, &mutant, None, name);
    }

    /// The mutants made, and those accepted for each of `REASONS`.
    pub fn totals(&self) -> (usize, [usize; 3]) {
        let by = |reason| {
            let accepted = self.accepted.iter();
            let accepted = accepted.filter(|((_, why), _)| *why == reason);
            accepted.map(|(_, n)| n).sum()
        };
        (self.made.values().sum(), REASONS.map(by))
    }

    /// What a judge holds of `totals`: the mutants made, and those accepted
    /// because the boundary crossed only cells that have no glyph. Both
    /// follow where lines end and which cells draw, which the judge holds
    /// too. The drops and doubles accepted because the cluster keeps another
    /// glyph or the glyph has no advance are not held: they count Core
    /// Text's clusters and zero advances where the sequence lands, which a
    /// point release of the OS changes (207 and 97 of the measured records
    /// on macOS 27.2.1, 203 and 104 on 27.0.1, with the same lines). The law
    /// does not shape; the paint comparison on the pinned glyph corpus reads
    /// every glyph of the scripts it pins.
    pub fn held(&self) -> (usize, usize) {
        let (made, [_, _, glyphless]) = self.totals();
        (made, glyphless)
    }

    pub fn print(&self) {
        let (made, accepted) = self.totals();
        let accepted = accepted.iter().sum::<usize>() + self.unexplained.len();
        println!(
            "{made} mutants, {} refused by the record's law",
            made - accepted
        );
        for kind in KINDS {
            let made = self.made.get(kind).copied().unwrap_or(0);
            let accepted = self.accepted.iter().filter(|((of, _), _)| *of == kind);
            let accepted: Vec<_> = accepted
                .map(|((_, reason), n)| format!("{n} accepted: {reason}"))
                .collect();
            println!("  {kind}: {made}; {}", accepted.join("; "));
        }
    }
}
