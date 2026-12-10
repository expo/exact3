//! The walker's break opportunities against Chrome's, Safari's and Firefox's,
//! over excerpts of Pretext's corpora (MIT, © Pretext contributors).
//! `tests/corpus/record.mjs` recorded where each engine starts each line in a
//! box of width 0, where every opportunity is taken; the walker at width 0
//! takes each of its own. Against each engine it is given the Thai, Lao, Khmer
//! and Myanmar word boundaries that engine's `Intl.Segmenter` found, as the web
//! host would be, so each column is the web host's in that browser.
//! @ref LLP 1043 §4 C — agreement with the browser is the parity obligation.
use exact_kernel::textflow::{Cursor, Options, Prepared};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

const BREAKS: &str = include_str!("../../../../text/engine/tests/breaks.txt");
const ENGINES: [&str; 3] = ["chrome", "webkit", "firefox"];

// Exact missing/extra opportunities, keyed by corpus, engine, paragraph (zero
// based) and UTF-8 byte offset. Counts alone would accept a moved breakpoint.
const DIFFERENCES: &str = include_str!("../textflow_corpus/break-differences.txt");

struct Corpus<'a> {
    id: &'a str,
    paragraphs: Vec<Paragraph<'a>>,
}

struct Paragraph<'a> {
    text: &'a str,
    /// Offsets per key: an engine's starts, or `<engine>-words`.
    data: BTreeMap<&'a str, Vec<usize>>,
}

fn corpora() -> Vec<Corpus<'static>> {
    let mut result: Vec<Corpus> = Vec::new();
    for line in BREAKS
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        if let Some(header) = line.strip_prefix("@ ") {
            let id = header.split(' ').next().unwrap();
            result.push(Corpus {
                id,
                paragraphs: Vec::new(),
            });
        } else if let Some(entry) = line.strip_prefix("= ") {
            let mut fields = entry.split(' ');
            let key = fields.next().unwrap();
            let data = &mut result
                .last_mut()
                .unwrap()
                .paragraphs
                .last_mut()
                .unwrap()
                .data;
            let offsets = if entry.ends_with(" =") {
                // The same as Chrome's line of this kind.
                let chrome = key.replacen(key.split('-').next().unwrap(), "chrome", 1);
                data[chrome.as_str()].clone()
            } else {
                fields.map(|s| s.parse().unwrap()).collect()
            };
            data.insert(key, offsets);
        } else {
            let corpus = result.last_mut().unwrap();
            corpus.paragraphs.push(Paragraph {
                text: line,
                data: BTreeMap::new(),
            });
        }
    }
    result
}

/// The walker's line starts at width 0, as the recorder reads a browser's: the
/// first painted byte of every line with ink, after the first such line.
fn walker_starts(text: &str, words: &[usize]) -> BTreeSet<usize> {
    let mut measure = |r: std::ops::Range<usize>| r.len() as f32;
    let prepared = Prepared::with_words(text, Options::default(), words, &mut measure);
    let mut starts = Vec::new();
    let mut cursor = Cursor::default();
    while let Some(line) = prepared.next_line(cursor, 0.0) {
        let paint = prepared.paint_range(text, line.start.byte..line.end.byte);
        if !paint.is_empty() {
            starts.push(paint.start);
        }
        cursor = line.end;
    }
    starts.into_iter().skip(1).collect()
}

fn context(text: &str, at: usize) -> String {
    let before: String = text[..at]
        .chars()
        .rev()
        .take(12)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let after: String = text[at..].chars().take(12).collect();
    format!("{before}|{after}").replace('\n', "⏎")
}

fn record_differences(
    out: &mut String,
    paragraph: usize,
    theirs: &BTreeSet<usize>,
    ours: &BTreeSet<usize>,
) {
    let missing: Vec<_> = theirs.difference(ours).copied().collect();
    let extra: Vec<_> = ours.difference(theirs).copied().collect();
    if !missing.is_empty() || !extra.is_empty() {
        writeln!(
            out,
            "  paragraph {paragraph}: missing {missing:?}; extra {extra:?}"
        )
        .unwrap();
    }
}

#[test]
fn equal_counts_do_not_accept_moved_breakpoints() {
    let theirs = BTreeSet::from([0, 10]);
    let original = BTreeSet::from([0, 20]);
    let moved = BTreeSet::from([0, 21]);
    let mut expected = String::new();
    record_differences(&mut expected, 0, &theirs, &original);
    for (paragraph, ours) in [(0, &moved), (1, &original)] {
        assert_eq!(
            theirs.difference(&original).count(),
            theirs.difference(ours).count()
        );
        assert_eq!(
            original.difference(&theirs).count(),
            ours.difference(&theirs).count()
        );
        let mut actual = String::new();
        record_differences(&mut actual, paragraph, &theirs, ours);
        assert_ne!(actual, expected, "paragraph and byte offsets must match");
    }
}

#[test]
fn walker_breaks_where_browsers_break() {
    let mut report = String::new();
    let mut differences = String::new();
    for corpus in corpora() {
        let mut row = [(0, 0); 3];
        for (engine, score) in ENGINES.iter().zip(&mut row) {
            writeln!(differences, "{} {engine}", corpus.id).unwrap();
            let mut examples = Vec::new();
            let mut total = 0;
            for (paragraph, p) in corpus.paragraphs.iter().enumerate() {
                let words = &p.data[format!("{engine}-words").as_str()];
                let theirs: BTreeSet<usize> = p.data[engine].iter().copied().collect();
                let ours = walker_starts(p.text, words);
                record_differences(&mut differences, paragraph, &theirs, &ours);
                total += theirs.len();
                for &at in theirs.difference(&ours) {
                    score.0 += 1;
                    examples.push(format!("  missing {}", context(p.text, at)));
                }
                for &at in ours.difference(&theirs) {
                    score.1 += 1;
                    examples.push(format!("  extra   {}", context(p.text, at)));
                }
            }
            let (missing, extra) = *score;
            writeln!(
                report,
                "{} {engine}: {missing} missing, {extra} extra of {total}",
                corpus.id
            )
            .unwrap();
            for example in examples.iter().take(6) {
                writeln!(report, "{example}").unwrap();
            }
        }
    }
    println!("{report}");
    assert_eq!(
        differences,
        DIFFERENCES,
        "the walker's agreement with the browsers moved; inspect paragraph/byte differences\n{report}"
    );
}
