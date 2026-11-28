use crate::{
    captures::{
        atomic_write, data_path, document_digest, frames_digest, load_both, Capture, Expected,
    },
    document::Node,
    engine::{read_for, Reading},
    generate::{generate, stratum, Family},
    geometry::{compare_all, Difference, Frames},
    property::{Css, Kind, Property},
    ranges::{Corpus, Set, CORPORA, PER_FAMILY},
};
use exact_layout::{Direction, Display, FlexDirection, FlexWrap};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
    fs,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Matched,
    /// Everything compared agrees, but this many inline boxes the browser
    /// measured in pieces have no fragment in the engine's interface.
    Unpublished(usize),
    /// The first difference, where the stored capture has frames, and the
    /// unpublished inline boxes met before it.
    Differs(Option<Difference>, usize),
    Refused(String),
    Trapped(String),
}

/// The engine's inline boxes with no fragment: those it reads with pieces
/// and none of them.
fn unpublished(frames: &Frames) -> usize {
    frames
        .iter()
        .flatten()
        .filter(|f| f.pieces.as_ref().is_some_and(Vec::is_empty))
        .count()
}

impl Outcome {
    /// `document` is the document's digest, which keys a held-out digest.
    pub fn from_reading(
        corpus: Corpus,
        document: &str,
        expected: &Expected,
        reading: Reading,
    ) -> Self {
        match (reading, expected) {
            (Reading::Frames(actual), Expected::Frames(expected)) => {
                let comparison = compare_all(expected, &actual);
                match comparison.difference {
                    Some(d) => Self::Differs(Some(d), comparison.unpublished),
                    None if comparison.unpublished > 0 => Self::Unpublished(comparison.unpublished),
                    None => Self::Matched,
                }
            }
            (Reading::Frames(actual), Expected::Digest(digest)) => {
                let unpublished = unpublished(&actual);
                if frames_digest(corpus, document, &actual) != *digest {
                    Self::Differs(None, unpublished)
                } else if unpublished > 0 {
                    Self::Unpublished(unpublished)
                } else {
                    Self::Matched
                }
            }
            (Reading::Fragments { node, count }, expected) => Self::Differs(
                match expected {
                    Expected::Frames(frames) => Some(Difference {
                        node,
                        edge: "fragments",
                        expected: Some(i32::from(frames[node].is_some())),
                        actual: Some(count as i32),
                    }),
                    Expected::Digest(_) => None,
                },
                0,
            ),
            (Reading::Refused(reason), _) => Self::Refused(reason),
            (Reading::Trapped(reason), _) => Self::Trapped(reason),
        }
    }

    fn index(&self) -> usize {
        match self {
            Self::Matched => 0,
            Self::Differs(..) => 1,
            Self::Refused(_) => 2,
            Self::Trapped(_) => 3,
            Self::Unpublished(_) => 4,
        }
    }

    fn row(&self) -> String {
        let tail = |n: usize| {
            if n == 0 {
                String::new()
            } else {
                format!("\tunpublished {n}")
            }
        };
        match self {
            Self::Matched => "matched".into(),
            Self::Unpublished(n) => format!("unpublished\t{n}"),
            Self::Differs(Some(d), n) => format!("differs\t{d}{}", tail(*n)),
            Self::Differs(None, n) => format!("differs{}", tail(*n)),
            Self::Refused(reason) => format!("refused\t{reason}"),
            Self::Trapped(reason) => format!("trapped\t{reason}"),
        }
    }
}

/// The strata that move the matched share, each a predicate over the
/// generated document alone, so both sets are divided alike.
pub const STRATA: [&str; 7] = [
    "one visible box",
    "an authored zero width or height",
    "an empty leaf box",
    "text at line-height: normal",
    "a percentage that is not a binary fraction",
    "right-to-left",
    "a reversed flex axis",
];

/// The boxes that generate a principal box, each with whether a line height
/// is declared on it or an ancestor.
fn generating<'a>(node: &'a Node, line_height: bool, boxes: &mut Vec<(&'a Node, bool)>) {
    let display = node.display();
    if display == Display::None {
        return;
    }
    let line_height = line_height || node.get(Kind::LineHeight).is_some();
    if display != Display::Contents {
        boxes.push((node, line_height));
    }
    for child in &node.children {
        generating(child, line_height, boxes);
    }
}

pub fn strata(document: &Node) -> [bool; 7] {
    let mut boxes = Vec::new();
    generating(document, false, &mut boxes);
    let any = |test: &dyn Fn(&Node, bool) -> bool| boxes.iter().any(|&(n, l)| test(n, l));
    [
        boxes.len() == 1,
        any(&|n, _| {
            n.properties.iter().any(|p| match p {
                Property::Width(size) | Property::Height(size) => size.is_zero(),
                _ => false,
            })
        }),
        any(&|n, _| n.children.is_empty() && n.text.is_empty()),
        any(&|n, line_height| !n.text.is_empty() && !line_height),
        any(&|n, _| n.properties.iter().any(Property::inexact_percent)),
        any(&|n, _| n.get(Kind::Direction) == Some(&Property::Direction(Direction::Rtl))),
        any(&|n, _| {
            matches!(n.display(), Display::Flex)
                && n.properties.iter().any(|p| {
                    matches!(
                        p,
                        Property::FlexDirection(
                            FlexDirection::RowReverse | FlexDirection::ColumnReverse
                        ) | Property::FlexWrap(FlexWrap::WrapReverse)
                    )
                })
        }),
    ]
}

#[derive(Default)]
struct Summary {
    counts: BTreeMap<Family, [usize; 6]>,
    scenarios: BTreeMap<&'static str, [usize; 6]>,
    refusals: BTreeMap<String, usize>,
    strata: [[usize; 6]; 7],
    /// Differing documents that also hold an unpublished inline box.
    differing_unpublished: usize,
    documents: Vec<String>,
    shapes: Vec<String>,
    topologies: Vec<String>,
}

/// The column a held-out row takes when its digest is that of a development
/// capture's frames: its answer is in the tree, so it is not scored.
const RECOVERABLE: usize = 5;
const COLUMNS: [&str; 6] = [
    "matched",
    "differs",
    "refused",
    "trapped",
    "unpublished",
    "recoverable",
];

fn table(
    output: &mut String,
    title: &str,
    columns: usize,
    rows: impl Iterator<Item = (String, [usize; 6])>,
) {
    writeln!(output, "# {title}\t{}", COLUMNS[..columns].join("\t")).unwrap();
    for (name, counts) in rows {
        let counts: Vec<_> = counts[..columns].iter().map(ToString::to_string).collect();
        writeln!(output, "{name}\t{}", counts.join("\t")).unwrap();
    }
}

/// A document's layout shape: each box's element, display and whether it
/// has text, with its ordered children; with `kinds` false, its topology,
/// the ordered children alone.
pub fn shape(node: &Node, kinds: bool) -> String {
    let mut output = String::new();
    if kinds {
        write!(
            output,
            "{}{}{}",
            node.element.tag(),
            node.display().css(),
            if node.text.is_empty() { "" } else { "+t" }
        )
        .unwrap();
    }
    output.push('(');
    for child in &node.children {
        output.push_str(&shape(child, kinds));
    }
    output.push(')');
    output
}

fn distinct(values: &[String]) -> usize {
    values
        .iter()
        .collect::<std::collections::BTreeSet<_>>()
        .len()
}

impl Summary {
    fn add(&mut self, seed: u64, family: Family, outcome: &Outcome, document: &Node) {
        self.count(seed, family, outcome.index(), document);
        if let (Some(_), Outcome::Refused(reason)) = (stratum(seed), outcome) {
            *self.refusals.entry(reason.clone()).or_default() += 1;
        }
        if matches!(outcome, Outcome::Differs(_, n) if *n > 0) {
            self.differing_unpublished += 1;
        }
    }

    fn count(&mut self, seed: u64, family: Family, column: usize, document: &Node) {
        self.counts.entry(family).or_default()[column] += 1;
        if let Some(label) = stratum(seed) {
            self.scenarios.entry(label).or_default()[column] += 1;
        }
        for (stratum, member) in self.strata.iter_mut().zip(strata(document)) {
            if member {
                stratum[column] += 1;
            }
        }
    }

    fn assert_admission(&self, corpus: Corpus, set: Set) -> Result<(), String> {
        let failures: Vec<_> = corpus.families().iter().filter_map(|family| {
            let [matched, differs, refused, trapped, unpublished, recoverable] = self.counts.get(family).copied().unwrap_or_default();
            let accepted = matched + differs + unpublished;
            // Direct block flow is admitted in both column sizing strata.
            let required = family.minimum_admitted();
            let total = PER_FAMILY as usize;
            (accepted < required || accepted + refused + trapped + recoverable != total).then(|| {
                format!("{} {family}: accepted {accepted}, refused {refused}, trapped {trapped}, recoverable {recoverable}; expected {total} documents and at least {required} accepted", set.name())
            })
        }).collect();
        if failures.is_empty() {
            Ok(())
        } else {
            Err(failures.join("\n"))
        }
    }

    fn render(&self, corpus: Corpus, set: Set) -> String {
        let columns = match (corpus.current(), set) {
            (false, _) => 4,
            (true, Set::Development) => 5,
            (true, Set::HeldOut) => 6,
        };
        let mut output = String::new();
        let mut total = [0; 6];
        for counts in self.counts.values() {
            for (all, n) in total.iter_mut().zip(counts) {
                *all += n;
            }
        }
        let families = self
            .counts
            .iter()
            .map(|(family, counts)| (family.to_string(), *counts));
        table(
            &mut output,
            "family",
            columns,
            families.chain([("all".into(), total)]),
        );
        if corpus.current() {
            writeln!(
                output,
                "# differing documents that also hold an unpublished inline box\t{}",
                self.differing_unpublished
            )
            .unwrap();
            writeln!(
                output,
                "# variety\tdocuments\tlayout shapes\ttopologies\n{}\t{}\t{}\t{}",
                corpus,
                distinct(&self.documents),
                distinct(&self.shapes),
                distinct(&self.topologies)
            )
            .unwrap();
        }
        table(
            &mut output,
            "stratum",
            columns,
            STRATA.iter().map(|s| s.to_string()).zip(self.strata),
        );
        if let Some(family) = corpus.family {
            table(
                &mut output,
                "scenario",
                columns,
                family.strata().iter().map(|label| {
                    (
                        (*label).into(),
                        self.scenarios.get(label).copied().unwrap_or_default(),
                    )
                }),
            );
            if !self.refusals.is_empty() {
                output.push_str("# refusal reason\tcount\n");
                for (reason, count) in &self.refusals {
                    writeln!(output, "{reason}\t{count}").unwrap();
                }
            }
        }
        output
    }
}

fn path(set: Set) -> &'static str {
    match set {
        Set::Development => "development.tsv",
        Set::HeldOut => "held-out-counts.tsv",
    }
}

/// The held-out rows whose digest is that of some development capture's
/// frames under the held-out document's key: their answer is in the tree.
pub fn recoverable(corpus: Corpus, stored: &[Vec<Capture>; 2]) -> Vec<u64> {
    if !corpus.current() {
        return Vec::new();
    }
    let mut by_count: BTreeMap<usize, Vec<&Frames>> = BTreeMap::new();
    for (_, expected) in &stored[0] {
        if let Expected::Frames(frames) = expected {
            by_count.entry(frames.len()).or_default().push(frames);
        }
    }
    stored[1]
        .iter()
        .filter_map(|(seed, expected)| {
            let Expected::Digest(digest) = expected else {
                return None;
            };
            let document = generate(*seed);
            let key = document_digest(corpus, &document);
            by_count
                .get(&document.count())?
                .iter()
                .any(|frames| frames_digest(corpus, &key, frames) == *digest)
                .then_some(*seed)
        })
        .collect()
}

/// The outcome of one stored capture. A development document is also scored
/// as the held-out set scores it, by the digest of its stored frames: the two
/// verdicts must agree, so the halves compare by one function.
pub(crate) fn scored(
    corpus: Corpus,
    document: &str,
    expected: &Expected,
    reading: Reading,
) -> Result<Outcome, String> {
    scored_by(corpus, document, expected, reading, frames_digest)
}

fn scored_by(
    corpus: Corpus,
    document: &str,
    expected: &Expected,
    reading: Reading,
    digest: fn(Corpus, &str, &Frames) -> String,
) -> Result<Outcome, String> {
    // The held-out verdict on this document: its digest equal to the stored
    // frames' digest and no unpublished box, as `Outcome::from_reading`
    // scores a held-out row.
    let held_out = match (expected, &reading) {
        (Expected::Frames(frames), Reading::Frames(actual)) => Some(
            digest(corpus, document, frames) == digest(corpus, document, actual)
                && unpublished(actual) == 0,
        ),
        _ => None,
    };
    let outcome = Outcome::from_reading(corpus, document, expected, reading);
    match held_out {
        Some(held_out) if held_out != (outcome == Outcome::Matched) => Err(format!(
            "the held-out comparison reads {} where the development comparison reads {}",
            if held_out { "matched" } else { "differs" },
            outcome.row()
        )),
        _ => Ok(outcome),
    }
}

const OUTCOMES: &str = "# seed\tfamily\toutcome\tfirst difference or diagnostic\n";
const MATCHED_SEEDS: &str = "# matched seeds (first and last of each run)\n";

fn matched_seeds(corpus: Corpus, set: Set, ledger: &str) -> Result<BTreeSet<u64>, String> {
    let read_seed = |s: &str| {
        s.parse::<u64>()
            .ok()
            .filter(|seed| corpus.seeds(set).contains(seed))
            .ok_or_else(|| format!("{corpus} {}: invalid floor seed {s:?}", set.name()))
    };
    match set {
        Set::Development => ledger
            .split_once(OUTCOMES)
            .ok_or_else(|| format!("{corpus}: missing development rows"))?
            .1
            .lines()
            .filter_map(|row| {
                let mut fields = row.split('\t');
                let seed = fields.next()?;
                (fields.nth(1) == Some("matched")).then(|| read_seed(seed))
            })
            .collect(),
        Set::HeldOut => {
            let mut seeds = BTreeSet::new();
            let (_, rows) = ledger
                .split_once(MATCHED_SEEDS)
                .ok_or_else(|| format!("{corpus}: missing held-out seed floor"))?;
            for row in rows.lines() {
                let (first, last) = row
                    .split_once('\t')
                    .ok_or_else(|| format!("{corpus}: invalid held-out seed run {row:?}"))?;
                let (first, last) = (read_seed(first)?, read_seed(last)?);
                if last < first || seeds.last().is_some_and(|&previous| previous >= first) {
                    return Err(format!("{corpus}: disordered held-out seed run {row:?}"));
                }
                seeds.extend(first..=last);
            }
            Ok(seeds)
        }
    }
}

fn write_seed_runs(output: &mut String, seeds: &BTreeSet<u64>) {
    output.push_str(MATCHED_SEEDS);
    let mut next = seeds.iter().copied().peekable();
    while let Some(first) = next.next() {
        let mut last = first;
        while let Some(seed) = next.next_if_eq(&(last + 1)) {
            last = seed;
        }
        writeln!(output, "{first}\t{last}").unwrap();
    }
}

fn check_floor(
    set: Set,
    recorded: &BTreeSet<u64>,
    current: &BTreeSet<u64>,
    refresh: bool,
) -> Result<(), String> {
    let groups = [
        ("previous matches lost", Some(recorded.difference(current))),
        (
            "new matches require refresh",
            (!refresh).then(|| current.difference(recorded)),
        ),
    ];
    let mut failures = Vec::new();
    for (label, seeds) in groups {
        let seeds: Vec<_> = seeds.into_iter().flatten().map(u64::to_string).collect();
        if !seeds.is_empty() {
            failures.push(format!("{} {label}: {}", set.name(), seeds.join(", ")));
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}

struct Replay {
    ledger: String,
    matched: BTreeSet<u64>,
}

/// Both ledgers as they read now. An instrument failure is an error.
fn run(corpus: Corpus) -> Result<[Replay; 2], String> {
    let stored = load_both(corpus)?;
    let recoverable = recoverable(corpus, &stored);
    let mut ledgers = Vec::new();
    for (set, captures) in [Set::Development, Set::HeldOut].into_iter().zip(stored) {
        let mut summary = Summary::default();
        let mut rows = OUTCOMES.to_owned();
        let mut matched = BTreeSet::new();
        for (seed, expected) in captures {
            let document = generate(seed);
            let family = Family::for_seed(seed);
            let digest = document_digest(corpus, &document);
            summary.shapes.push(shape(&document, true));
            summary.topologies.push(shape(&document, false));
            summary.documents.push(digest.clone());
            if set == Set::HeldOut && recoverable.contains(&seed) {
                summary.count(seed, family, RECOVERABLE, &document);
                continue;
            }
            let reading =
                read_for(corpus, &document).map_err(|error| format!("seed {seed}: {error}"))?;
            let outcome = scored(corpus, &digest, &expected, reading)
                .map_err(|error| format!("seed {seed}: {error}"))?;
            if set == Set::Development {
                writeln!(rows, "{seed}\t{family}\t{}", outcome.row()).unwrap();
            }
            if outcome == Outcome::Matched {
                matched.insert(seed);
            }
            if let Some(reason) = family.refusal() {
                if (family.minimum_admitted() == 0 || matches!(outcome, Outcome::Refused(_)))
                    && !matches!(&outcome, Outcome::Refused(found) if found == reason)
                {
                    return Err(format!(
                        "seed {seed}: expected refusal {reason}, got {}",
                        outcome.row()
                    ));
                }
            }
            summary.add(seed, family, &outcome, &document);
        }
        let mut output = summary.render(corpus, set);
        println!("{}\n{output}", set.name());
        summary.assert_admission(corpus, set)?;
        if set == Set::Development {
            output.push_str(&rows);
        } else {
            write_seed_runs(&mut output, &matched);
        }
        ledgers.push(Replay {
            ledger: output,
            matched,
        });
    }
    Ok([ledgers.remove(0), ledgers.remove(0)])
}

fn ledger_difference(before: &str, after: &str) -> Option<String> {
    if before == after {
        return None;
    }
    let mut lines = Vec::new();
    let mut before = before.lines();
    let mut after = after.lines();
    loop {
        match (before.next(), after.next()) {
            (None, None) => break,
            (old, new) if old != new => {
                lines.push(format!("  {} -> {}", old.unwrap_or(""), new.unwrap_or("")))
            }
            _ => (),
        }
    }
    if lines.is_empty() {
        lines.push("  final newline changed".into());
    }
    Some(lines.join("\n"))
}

pub fn verify() -> Result<(), String> {
    let failures: Vec<_> = CORPORA
        .iter()
        .filter_map(|&corpus| verify_corpus(corpus).err())
        .collect();
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}

fn verify_corpus(corpus: Corpus) -> Result<(), String> {
    let live = run(corpus)?;
    let mut failures = Vec::new();
    for (set, live) in [Set::Development, Set::HeldOut].into_iter().zip(live) {
        let stored = fs::read_to_string(data_path(&corpus.file(path(set))))
            .map_err(|error| format!("read ledger: {error}"))?;
        if let Err(error) = matched_seeds(corpus, set, &stored)
            .and_then(|before| check_floor(set, &before, &live.matched, false))
        {
            failures.push(error);
        }
        if let Some(difference) = ledger_difference(&stored, &live.ledger) {
            failures.push(format!("{} ledger changed\n{difference}", set.name()));
        } else if set == Set::Development {
            let clusters = fs::read_to_string(data_path(&corpus.file("development-clusters.tsv")))
                .map_err(|error| format!("read clusters: {error}"))?;
            if let Err(error) = crate::reduce::verify_clusters(corpus, &clusters, &stored)
                .and_then(|()| crate::representatives::verify(corpus, &clusters).map(drop))
            {
                failures.push(error);
            }
        }
    }
    if failures.is_empty() {
        Ok(())
    } else {
        Err(failures.join("\n"))
    }
}

/// Replaces the ledgers after an intended change. The data directory is
/// locked from reading each stored ledger on disk, through the floor check
/// of both sets, to the last write, so a second refresh validates the files
/// the first wrote.
pub fn refresh(corpora: &[Corpus]) -> Result<(), String> {
    let mut runs = Vec::new();
    for &corpus in corpora {
        runs.push((corpus, run(corpus)?));
    }
    let directory = data_path("");
    let lock = fs::File::open(&directory)
        .map_err(|error| format!("open {}: {error}", directory.display()))?;
    lock.lock()
        .map_err(|error| format!("lock {}: {error}", directory.display()))?;
    let mut updates = Vec::new();
    for (corpus, lives) in runs {
        for (set, live) in Set::BOTH.into_iter().zip(lives) {
            let path = data_path(&corpus.file(path(set)));
            // A refresh replaces a stored ledger and is held to its floor; it
            // never starts from an empty one. A new family's ledger is
            // created by writing an empty file first.
            let before = match fs::read_to_string(&path) {
                Ok(stored) => matched_seeds(corpus, set, &stored)?,
                Err(error) => {
                    return Err(format!(
                        "read {}: {error}; a refresh needs the floor it replaces",
                        path.display()
                    ))
                }
            };
            check_floor(set, &before, &live.matched, true)?;
            updates.push((path, live.ledger));
        }
    }
    for (path, contents) in updates {
        atomic_write(&path, &contents)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corpus_matches_ledger() {
        verify().unwrap();
    }

    #[test]
    fn seeded_match_swap_is_refused_by_seed_in_both_sets() {
        let corpus = crate::ranges::LEGACY;
        let captures = load_both(corpus).unwrap();
        for (set, cases) in Set::BOTH.into_iter().zip(captures) {
            let mut first_family = cases
                .into_iter()
                .filter(|(seed, _)| Family::for_seed(*seed) == Family::Block);
            let (lost, first) = first_family.next().unwrap();
            let (gained, second) = first_family.next().unwrap();
            let score = |seed, expected, shifted| {
                let document = generate(seed);
                let digest = document_digest(corpus, &document);
                let Reading::Frames(mut frames) = read_for(corpus, &document).unwrap() else {
                    panic!("seed {seed} produced no geometry");
                };
                if shifted {
                    frames.iter_mut().flatten().next().unwrap().rect[0] += 1;
                }
                scored(corpus, &digest, expected, Reading::Frames(frames)).unwrap()
            };
            let matched = |first_shifted, second_shifted| {
                [
                    (lost, &first, first_shifted),
                    (gained, &second, second_shifted),
                ]
                .into_iter()
                .filter_map(|(seed, expected, shifted)| {
                    let outcome = score(seed, expected, shifted);
                    if shifted {
                        assert!(
                            matches!(outcome, Outcome::Differs(..)),
                            "{seed}: {outcome:?}"
                        );
                    } else {
                        assert_eq!(outcome, Outcome::Matched, "{seed}");
                    }
                    (outcome == Outcome::Matched).then_some(seed)
                })
                .collect()
            };
            let before = matched(false, true);
            let after = matched(true, false);
            let error = check_floor(set, &before, &after, false).unwrap_err();
            assert_eq!(
                error,
                format!(
                    "{} previous matches lost: {lost}\n{} new matches require refresh: {gained}",
                    set.name(),
                    set.name()
                )
            );
            let error = check_floor(set, &before, &after, true).unwrap_err();
            assert!(error.ends_with(&format!(": {lost}")), "{error}");
            println!("{error}");
        }
    }

    #[test]
    fn seeded_ledger_refuses_a_changed_detail_even_with_equal_totals() {
        let original = "all\t1\t1\t0\t0\n2\tblock\tdiffers\t1 x 0 64\n";
        let moved = "all\t1\t1\t0\t0\n2\tblock\tdiffers\t1 x 0 65\n";
        assert!(ledger_difference(original, moved)
            .unwrap()
            .contains("1 x 0 64 -> 2\tblock\tdiffers\t1 x 0 65"));
        assert!(ledger_difference(original, original).is_none());
        assert!(ledger_difference(original, original.trim_end())
            .unwrap()
            .contains("newline"));
    }

    #[test]
    fn seeded_outcomes_keep_refusals_distinct_and_held_out_differences_bare() {
        use crate::{engine::read, ranges::LEGACY};
        let frames = Expected::Frames(vec![None, None]);
        let mut wide_grid = Node::default().with(Property::Display(Display::Grid));
        wide_grid
            .children
            .push(Node::default().with(Property::GridColumnEnd(crate::property::Line::span(5000))));
        let refused = Outcome::from_reading(LEGACY, "", &frames, read(&wide_grid).unwrap());
        assert!(
            refused.row().starts_with("refused\tGridTrackLimit"),
            "{refused:?}"
        );
        let leaf = Node::default();
        let Ok(Reading::Frames(actual)) = read(&leaf) else {
            panic!("an empty box lays out")
        };
        let mut wrong = actual.clone();
        wrong[0].as_mut().unwrap().rect[2] += 1;
        let held_out = |frames| Expected::Digest(frames_digest(LEGACY, "", frames));
        let reading = || read(&leaf).unwrap();
        assert_eq!(
            Outcome::from_reading(LEGACY, "", &held_out(&actual), reading()),
            Outcome::Matched
        );
        assert_eq!(
            Outcome::from_reading(LEGACY, "", &held_out(&wrong), reading()).row(),
            "differs"
        );
    }

    #[test]
    fn seeded_held_out_digest_is_keyed_by_its_document_and_compares_what_development_compares() {
        use crate::geometry::Frame;
        let corpus = crate::ranges::selected("inline").unwrap();
        let span = Frame {
            text: Some(vec![[0, 0, 128, 1024], [0, 1024, 64, 1024]]),
            pieces: Some(vec![[0, 0, 192, 1024], [0, 1024, 128, 1024]]),
            ..Frame::new([0, 0, 192, 1024], [0, 0], None)
        };
        let browser = vec![
            Some(Frame::new(
                [0, 0, 640, 2048],
                [10, 32],
                Some([0, 0, 640, 2048]),
            )),
            Some(span.clone()),
        ];
        let stored = Expected::Frames(browser.clone());
        let verdicts = |engine: &Frames| {
            let reading = || Reading::Frames(engine.clone());
            let digest = Expected::Digest(frames_digest(corpus, "a", &browser));
            (
                scored(corpus, "a", &stored, reading()).unwrap(),
                Outcome::from_reading(corpus, "a", &digest, reading()),
            )
        };
        assert_eq!(verdicts(&browser), (Outcome::Matched, Outcome::Matched));
        // The inline box's own rectangle is not compared by either half.
        let mut own = browser.clone();
        own[1].as_mut().unwrap().rect = [5, 5, 5, 5];
        assert_eq!(verdicts(&own), (Outcome::Matched, Outcome::Matched));
        // Each compared field of an inline box differs in both halves: no
        // pieces, a moved piece, two pieces in the other order, a port.
        let mut none = browser.clone();
        none[1].as_mut().unwrap().pieces = Some(vec![]);
        let mut moved = browser.clone();
        moved[1].as_mut().unwrap().pieces.as_mut().unwrap()[1][3] += 64;
        let mut swapped = browser.clone();
        swapped[1]
            .as_mut()
            .unwrap()
            .pieces
            .as_mut()
            .unwrap()
            .swap(0, 1);
        let mut port = browser.clone();
        port[1].as_mut().unwrap().port = Some([0, 0, 1, 1]);
        let mut root_port = browser.clone();
        root_port[0].as_mut().unwrap().port.as_mut().unwrap()[2] -= 1;
        for (name, engine) in [
            ("none", none),
            ("moved", moved),
            ("swapped", swapped),
            ("port", port),
            ("root port", root_port),
        ] {
            let (development, held_out) = verdicts(&engine);
            assert_ne!(development, Outcome::Matched, "{name}");
            assert!(held_out.row().starts_with("differs"), "{name}");
        }
        // The same frames under another document's key do not match.
        let digest = Expected::Digest(frames_digest(corpus, "a", &browser));
        assert_eq!(
            Outcome::from_reading(corpus, "b", &digest, Reading::Frames(browser.clone())),
            Outcome::Differs(None, 0)
        );
    }

    /// The seed for the equal-verdict check: a held-out digest that leaves
    /// an inline box's pieces out (the former mask) scores a document whose
    /// pieces differ as matched, and `scored_by` refuses it.
    #[test]
    fn seeded_masked_digest_is_refused_by_the_equal_verdict_check() {
        use crate::geometry::Frame;
        fn masked(corpus: Corpus, document: &str, frames: &Frames) -> String {
            let mut frames = frames.clone();
            for frame in frames.iter_mut().flatten() {
                frame.pieces = frame.pieces.as_ref().map(|_| vec![[0; 4]]);
            }
            frames_digest(corpus, document, &frames)
        }
        let corpus = crate::ranges::selected("inline").unwrap();
        let browser = vec![Some(Frame {
            pieces: Some(vec![[0, 0, 64, 64]]),
            ..Frame::new([0, 0, 64, 64], [0, 0], None)
        })];
        let mut engine = browser.clone();
        engine[0].as_mut().unwrap().pieces.as_mut().unwrap()[0][2] += 1;
        let stored = Expected::Frames(browser);
        let reading = || Reading::Frames(engine.clone());
        assert!(scored_by(corpus, "a", &stored, reading(), frames_digest).is_ok());
        let refusal = scored_by(corpus, "a", &stored, reading(), masked).unwrap_err();
        assert!(refusal.contains("reads matched where"), "{refusal}");
    }

    #[test]
    fn strata_are_read_from_the_document() {
        use crate::property::Size;
        let mut document = Node::default().with(Property::Direction(Direction::Rtl));
        document.children.push(Node {
            text: "X".into(),
            ..Node::default().with(Property::Width(Size::Percent(37)))
        });
        document
            .children
            .push(Node::default().with(Property::Display(Display::None)));
        assert_eq!(
            strata(&document),
            [false, false, false, true, true, true, false]
        );
        let mut single = Node::default().with(Property::Height(Size::Px(0)));
        single
            .children
            .push(Node::default().with(Property::Display(Display::Contents)));
        assert_eq!(
            strata(&single),
            [true, true, false, false, false, false, false]
        );
    }
}

/// Seeds that delete each added family's rule: no clamp, no fit to content,
/// no block-level inline alignment, and a comparison replaced by either of
/// its arguments. In both halves, each turns documents the family matches
/// into differences; a family that still matched without its rule would not
/// show the rule.
#[cfg(test)]
mod rule_seeds {
    use super::*;
    use crate::engine::{read_seeded_for, Seeds};

    /// Matched documents and how many of them differ under the seed.
    fn turned(family: &str, seed: impl Fn() -> Seeds) -> [(usize, usize); 2] {
        let corpus = crate::ranges::selected(family).unwrap();
        let both = load_both(corpus).unwrap();
        both.map(|captures| {
            let (mut matched, mut differing) = (0, 0);
            for (number, expected) in captures {
                let document = generate(number);
                let digest = document_digest(corpus, &document);
                let reading = read_for(corpus, &document).unwrap();
                if scored(corpus, &digest, &expected, reading).unwrap() != Outcome::Matched {
                    continue;
                }
                matched += 1;
                let reading = read_seeded_for(corpus, &document, seed()).unwrap();
                let outcome = scored(corpus, &digest, &expected, reading).unwrap();
                differing += usize::from(matches!(outcome, Outcome::Differs(..)));
            }
            (matched, differing)
        })
    }

    fn check(family: &str, seed: impl Fn() -> Seeds, floor: f64) {
        for (half, (matched, differing)) in
            ["development", "held-out"].iter().zip(turned(family, seed))
        {
            println!("{family} {half}: {differing} of {matched} matched documents differ");
            assert!(
                matched > 0 && differing as f64 >= floor * matched as f64,
                "{family} {half}: {differing} of {matched}"
            );
        }
    }

    #[test]
    fn the_clamp_family_needs_its_clamp() {
        check(
            "line-clamp",
            || Seeds {
                no_clamp: true,
                ..Seeds::default()
            },
            0.5,
        );
    }

    #[test]
    fn the_button_family_needs_its_fit() {
        check(
            "button-content",
            || Seeds {
                no_fit: true,
                ..Seeds::default()
            },
            0.25,
        );
    }

    #[test]
    fn the_grid_style_family_needs_its_alignment() {
        check(
            "grid-style",
            || Seeds {
                no_alignment: true,
                ..Seeds::default()
            },
            0.1,
        );
    }

    #[test]
    fn the_length_math_family_needs_its_comparison() {
        for argument in [0, 1] {
            check(
                "length-math",
                || Seeds {
                    math_argument: Some(argument),
                    ..Seeds::default()
                },
                0.1,
            );
        }
    }
}
