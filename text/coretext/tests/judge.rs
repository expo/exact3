//! The judge of the adapter's lines (LLP 1186 §5.7): TextKit 2, the
//! platform's own text stack, laying out the same attributed string at the
//! same width. Line ends, line count and line heights are compared on the
//! measured paragraphs and on generated ones at every width. Each record
//! drawn is then changed as a wrong writer would change it, and the record's
//! law must refuse the change (`support/mutants.rs`).
#![cfg(target_vendor = "apple")]
use exact_layout::*;
use exact_text::{
    items::Items,
    lines::{Line, Settings},
    whitespace,
};
use exact_text_coretext::{ffi::Utf16, CoreTextTypesetter};
use exact_text_typeset::{law, lines, Typesetter};
use std::collections::{BTreeMap, BTreeSet};

#[path = "support/mutants.rs"]
mod mutants;
#[path = "support/textkit.rs"]
mod textkit;
use mutants::Sequence;

const CAPTURES: &str = include_str!("../../../textflow/tests/corpus/breaks.txt");
const WRITTEN: &str = include_str!("corpus/paragraphs.tsv");
const PINNED: &str = include_str!("corpus/differences.tsv");

#[derive(Clone, Debug)]
struct Case {
    id: String,
    script: &'static str,
    lang: &'static str,
    direction: Direction,
    white_space: WhiteSpace,
    /// A PostScript name; empty for the system font.
    face: &'static str,
    text: String,
}

/// The browser-capture paragraphs, in the system font and in the face their
/// capture names first.
fn captured() -> Vec<Case> {
    let mut out = vec![];
    let (mut section, mut lang, mut script, mut face) = ("", "", "", "");
    let mut direction = Direction::Ltr;
    let mut index = 0;
    for line in CAPTURES.lines() {
        if line.is_empty() || line.starts_with('#') || line.starts_with('=') {
            continue;
        }
        if let Some(header) = line.strip_prefix("@ ") {
            let mut fields = header.split(' ');
            section = fields.next().unwrap();
            let code = fields.next().unwrap();
            direction = if fields.next() == Some("rtl") {
                Direction::Rtl
            } else {
                Direction::Ltr
            };
            (script, lang, face) = match code {
                "en" => ("Latin", "en", "Georgia"),
                "ja" => ("Japanese", "ja", "HiraMinProN-W3"),
                "ko" => ("Hangul", "ko", "AppleSDGothicNeo-Regular"),
                "zh" => ("Chinese", "zh-Hans", "STSongti-SC-Regular"),
                "th" => ("Thai", "th", "Thonburi"),
                "my" => ("Myanmar", "my", "MyanmarMN"),
                "km" => ("Khmer", "km", "KhmerSangamMN"),
                "ar" => ("Arabic", "ar", "GeezaPro"),
                "hi" => ("Devanagari", "hi", "KohinoorDevanagari-Regular"),
                "he" => ("Hebrew", "he", "TimesNewRomanPSMT"),
                "ur" => ("Urdu", "ur", "NotoNastaliqUrdu"),
                _ => ("mixed", "", "HelveticaNeue"),
            };
            index = 0;
            continue;
        }
        index += 1;
        for face in ["", face] {
            out.push(Case {
                id: format!("{section}#{index}"),
                script,
                lang,
                direction,
                white_space: WhiteSpace::Normal,
                face,
                text: line.to_string(),
            });
        }
    }
    out
}

fn written() -> Vec<Case> {
    WRITTEN
        .lines()
        .filter(|line| !line.starts_with('#') && !line.is_empty())
        .map(|line| {
            let fields: Vec<&'static str> = line.split('\t').collect();
            Case {
                id: fields[0].to_string(),
                script: fields[1],
                lang: fields[2],
                direction: if fields[3] == "rtl" {
                    Direction::Rtl
                } else {
                    Direction::Ltr
                },
                white_space: match fields[4] {
                    "pre-line" => WhiteSpace::PreLine,
                    "pre-wrap" => WhiteSpace::PreWrap,
                    _ => WhiteSpace::Normal,
                },
                face: fields[5],
                text: fields[6].replace("\\n", "\n"),
            }
        })
        .collect()
}

/// A paragraph as both readers take it.
struct Subject {
    items: Items,
    styles: [TextStyle; 1],
    direction: Direction,
    /// The flow the lines are broken from, which the record's law reads.
    flow: exact_text::items::Flow,
    /// The flow's UTF-16 offsets, which TextKit's ranges are in.
    utf16: Utf16,
    laid: textkit::Laid,
}

fn subject(typesetter: &mut CoreTextTypesetter, case: &Case, size: f32) -> Option<Subject> {
    let font = if case.face.is_empty() {
        FontId(0)
    } else {
        typesetter.fonts().named(case.face)?
    };
    let lang = if case.lang.is_empty() {
        Lang(0)
    } else {
        typesetter.fonts().lang(case.lang)
    };
    let styles = [TextStyle {
        font: FontStyle {
            font,
            size,
            ..Default::default()
        },
        lang,
        white_space: case.white_space,
        ..Default::default()
    }];
    let items = Items::plain(&case.text);
    let settings = Settings {
        direction: case.direction,
        ..Default::default()
    };
    let string = typesetter
        .attributed_string(&items, &styles, &settings)
        .unwrap();
    let flow = whitespace::phase_one(&items, &styles);
    Some(Subject {
        utf16: Utf16::new(&flow.text),
        flow,
        laid: textkit::Laid::new(&string),
        items,
        styles,
        direction: case.direction,
    })
}

fn adapter(typesetter: &mut dyn Typesetter, subject: &Subject, width: f64) -> Vec<Line> {
    let settings = Settings {
        width: LayoutUnit::from_f64(width, Rounding::Trunc).unwrap(),
        direction: subject.direction,
        ..Default::default()
    };
    lines(typesetter, &subject.items, &subject.styles, &settings, None).unwrap()
}

/// Where the adapter's lines and the platform's differ: `None` when every
/// line ends where the platform's does and is as tall.
#[derive(Clone, Debug, PartialEq)]
struct Difference {
    ends: bool,
    count: bool,
    height: bool,
    /// The UTF-16 offset where the first differing line starts, and where
    /// each reader ends it.
    first: Option<(usize, usize, usize)>,
    /// Where each line ends, in UTF-16 units: the adapter's, then the
    /// platform's.
    sequences: [Vec<usize>; 2],
}

fn compare(subject: &Subject, ours: &[Line], width: f64) -> Option<Difference> {
    let (theirs, _) = subject.laid.lines(width);
    let ours_ends: Vec<_> = ours
        .iter()
        .map(|line| subject.utf16.unit(line.bytes.end) as usize)
        .collect();
    let their_ends: Vec<_> = theirs.iter().map(|line| line.range.end).collect();
    let first = ours_ends
        .iter()
        .zip(&their_ends)
        .position(|(a, b)| a != b)
        .map(|i| {
            let start = if i == 0 { 0 } else { ours_ends[i - 1] };
            (start, ours_ends[i], their_ends[i])
        });
    // The platform's own rounding: a line's height is a face's rounded
    // ascent and descent and its leading as a 32-bit float; the record holds
    // it in 1/64 px, rounded up.
    let height = ours
        .iter()
        .zip(&theirs)
        .any(|(a, b)| (a.height.to_f64() - b.height).abs() > 1. / 64. + 1e-4);
    let difference = Difference {
        ends: ours_ends != their_ends,
        count: ours.len() != theirs.len(),
        height,
        first,
        sequences: [ours_ends, their_ends],
    };
    (difference.ends || difference.count || difference.height).then_some(difference)
}

/// The classes of text in which the platform's text stack ends a line where
/// Core Text's public typesetter does not, each with its cause (LLP 1186
/// §5.7). A difference outside every class is unexplained, and fails.
const CLASSES: [&str; 4] = [
    // TextKit 2 ends lines of Myanmar and Khmer at orthographic syllables;
    // the typesetter ends them at its dictionary's words.
    "Myanmar and Khmer segmentation",
    // TextKit 2 hyphenates a word that carries a soft hyphen at its
    // hyphenation dictionary's points as well; the typesetter breaks it
    // only at the soft hyphen.
    "a word that carries a soft hyphen",
    // TextKit 2 squeezes CJK punctuation to fit one more character on a
    // line: a closing mark that ends the line overhangs, and marks that meet
    // inside it close up. The typesetter makes the line at its natural
    // width, where it does not fit.
    "CJK punctuation at a line's edge",
    // TextKit 2 keeps punctuation with the word it belongs to across a
    // space (a spaced colon, a mark after an opening quote, a run of
    // marks); the typesetter breaks at every such space.
    "a space beside punctuation",
];

fn class(units: &[u16], difference: &Difference) -> Option<&'static str> {
    let (_, ours, theirs) = difference.first?;
    let (low, high) = (ours.min(theirs), ours.max(theirs));
    let chars = |range: std::ops::Range<usize>| -> Vec<char> {
        let range = range.start.min(units.len())..range.end.min(units.len());
        char::decode_utf16(units[range].iter().copied())
            .map(|c| c.unwrap_or('\u{fffd}'))
            .collect()
    };
    let near = chars(low.saturating_sub(3)..high + 3);
    let (start, _, _) = difference.first?;
    let edges: Vec<char> = near
        .iter()
        .copied()
        .chain(chars(start..start + 1))
        .collect();
    let syllabic =
        |c: &char| matches!(*c as u32, 0x1000..=0x109f | 0xaa60..=0xaa7f | 0x1780..=0x17ff);
    let cjk = |c: &char| matches!(*c as u32, 0x2e80..=0x9fff | 0xac00..=0xd7af | 0xf900..=0xfaff | 0xff00..=0xffef);
    let mark = |c: &char| {
        c.is_ascii_punctuation()
            || matches!(*c as u32, 0xa1..=0xbf | 0x2010..=0x2027 | 0x2030..=0x205e)
            || matches!(*c as u32, 0x3000..=0x303f | 0xff00..=0xff65)
    };
    // The word the two ends lie in or beside: back to white space before
    // the earlier end, on to white space after the later.
    let word_start = units[..low.min(units.len())]
        .iter()
        .rposition(|&unit| unit == 0x20)
        .map_or(0, |i| i + 1);
    let word_end = units[high.min(units.len())..]
        .iter()
        .position(|&unit| unit == 0x20)
        .map_or(units.len(), |i| high + i);
    if near.iter().any(syllabic) {
        Some(CLASSES[0])
    } else if chars(word_start..word_end).contains(&'\u{ad}') {
        Some(CLASSES[1])
    } else if near.iter().any(cjk) && edges.iter().any(mark) {
        Some(CLASSES[2])
    } else if near.iter().any(mark) && near.contains(&' ') {
        Some(CLASSES[3])
    } else {
        None
    }
}

/// Agreement of one script: cases, and those whose line ends, line count
/// and heights agree.
#[derive(Default, Clone, Copy, Debug, PartialEq)]
struct Tally {
    cases: usize,
    ends: usize,
    count: usize,
    height: usize,
}

#[derive(Default)]
struct Report {
    scripts: BTreeMap<&'static str, Tally>,
    /// Differences by class and script.
    classes: BTreeMap<(&'static str, &'static str), usize>,
    unexplained: Vec<String>,
    /// The records drawn, and those the record's law refuses.
    records: usize,
    unlawful: Vec<String>,
    /// The paragraphs judged, by id and face, and what is known of each
    /// that differs.
    judged: BTreeSet<(String, String)>,
    known: Pins,
    /// The law against itself, on every record drawn that keeps it.
    mutants: mutants::Mutants,
}

/// What is known of one paragraph whose line ends differ from the
/// platform's: for each class, in the order of `CLASSES`, at how many widths
/// they differ, and a digest of both readers' whole sequences of line ends
/// at each of those widths. A line that ends elsewhere at any of them, the
/// first or a later one, is another digest.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Known {
    classes: [usize; 4],
    digest: u64,
}
type Pins = BTreeMap<(String, String), Known>;

impl Known {
    fn add(&mut self, class: usize, width: f64, sequences: &[Vec<usize>; 2]) {
        if self.classes == [0; 4] {
            self.digest = 0xcbf2_9ce4_8422_2325;
        }
        self.classes[class] += 1;
        let mut feed = |value: u64| {
            for byte in value.to_le_bytes() {
                self.digest = (self.digest ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
            }
        };
        feed(width.to_bits());
        feed(class as u64);
        for sequence in sequences {
            feed(sequence.len() as u64);
            sequence.iter().for_each(|end| feed(*end as u64));
        }
    }
    /// The row that pins this paragraph in `corpus/differences.tsv`.
    fn row(&self, corpus: &str, (id, face): &(String, String)) -> String {
        let [a, b, c, d] = self.classes;
        format!(
            "{corpus}\t{id}\t{face}\t{a}\t{b}\t{c}\t{d}\t{:016x}",
            self.digest
        )
    }
}

/// The pinned differences of one corpus.
fn pins(corpus: &str) -> Pins {
    let rows = PINNED.lines().filter(|line| !line.starts_with('#'));
    let rows = rows.map(|line| line.split('\t').collect::<Vec<_>>());
    rows.filter(|fields| fields[0] == corpus)
        .map(|fields| {
            let count = |field: &str| field.parse().expect("a count");
            let known = Known {
                classes: [3, 4, 5, 6].map(|i| count(fields[i])),
                digest: u64::from_str_radix(fields[7], 16).expect("a digest"),
            };
            ((fields[1].to_string(), fields[2].to_string()), known)
        })
        .collect()
}

impl Report {
    fn judge(
        &mut self,
        typesetter: &mut CoreTextTypesetter,
        case: &Case,
        subject: &Subject,
        width: f64,
    ) {
        let ours = adapter(typesetter, subject, width);
        let paragraph = mutants::Paragraph {
            flow: &subject.flow,
            styles: &subject.styles,
            direction: subject.direction,
        };
        let name = || format!("{} in {:?} at {width}", case.id, case.face);
        if law(&ours, &subject.flow, &subject.styles, subject.direction).is_ok() {
            self.mutants.record(&paragraph, &ours, &name);
        }
        self.judge_lines(case, subject, width, &ours)
    }

    /// Judges the lines a breaker gave `subject` at `width`.
    fn judge_lines(&mut self, case: &Case, subject: &Subject, width: f64, ours: &[Line]) {
        let paragraph = (case.id.clone(), case.face.to_string());
        self.judged.insert(paragraph.clone());
        self.records += 1;
        if let Err(refusal) = law(ours, &subject.flow, &subject.styles, subject.direction) {
            self.unlawful.push(format!(
                "{} in {:?} at {width}: {refusal}",
                case.id, case.face
            ));
        }
        // A line end inside a character is no offset of the platform's
        // string: it is found before it is converted to one, where it would
        // read as the character's end.
        let inside = |line: &&Line| !subject.flow.text.is_char_boundary(line.bytes.end);
        if let Some(line) = ours.iter().find(inside) {
            self.unexplained.push(format!(
                "{} in {:?} at {width}: a line ends inside the character at byte {}",
                case.id, case.face, line.bytes.end
            ));
            return;
        }
        let difference = compare(subject, ours, width);
        let tally = self.scripts.entry(case.script).or_default();
        tally.cases += 1;
        tally.ends += usize::from(!difference.as_ref().is_some_and(|d| d.ends));
        tally.count += usize::from(!difference.as_ref().is_some_and(|d| d.count));
        tally.height += usize::from(!difference.as_ref().is_some_and(|d| d.height));
        let Some(difference) = difference else { return };
        match class(&subject.utf16.units, &difference) {
            Some(class) if !difference.height => {
                *self.classes.entry((class, case.script)).or_default() += 1;
                let index = CLASSES.iter().position(|name| *name == class).unwrap();
                let known = self.known.entry(paragraph).or_default();
                known.add(index, width, &difference.sequences);
            }
            _ => {
                let (start, ours, theirs) = difference.first.unwrap_or_default();
                let text = |end: usize| {
                    let units = &subject.utf16.units;
                    String::from_utf16_lossy(&units[start.min(end)..end.min(units.len())])
                };
                let Difference {
                    ends,
                    count,
                    height,
                    ..
                } = difference;
                self.unexplained.push(format!(
                    "{} in {:?} at {width}: ends {ends}, count {count}, height {height}\n  \
                     ours   {:?}\n  theirs {:?}",
                    case.id,
                    case.face,
                    text(ours),
                    text(theirs)
                ));
            }
        }
    }

    fn print(&self, title: &str) {
        println!("{title}\nscript        cases   ends  count height");
        for (script, t) in &self.scripts {
            println!(
                "{script:12} {:6} {:6} {:6} {:6}",
                t.cases, t.ends, t.count, t.height
            );
        }
        for class in CLASSES {
            let scripts: Vec<_> = self
                .classes
                .iter()
                .filter(|((name, _), _)| *name == class)
                .map(|((_, script), n)| format!("{script} {n}"))
                .collect();
            println!("{class}: {}", scripts.join(", "));
        }
        let lawful = self.records - self.unlawful.len();
        println!(
            "the record's law holds for {lawful} of {} records",
            self.records
        );
    }

    fn ends(&self) -> Vec<(&'static str, usize, usize)> {
        self.scripts
            .iter()
            .map(|(script, t)| (*script, t.ends, t.cases))
            .collect()
    }

    /// The differences of each class, in the order of `CLASSES`.
    fn totals(&self) -> [usize; 4] {
        let mut totals = [0; 4];
        for known in self.known.values() {
            for (total, class) in totals.iter_mut().zip(known.classes) {
                *total += class;
            }
        }
        totals
    }

    /// The verdict every test of the judge ends in. Every line is as tall as
    /// the platform's and every record keeps the record's law. No line ends
    /// elsewhere than the platform's outside the named classes, and a
    /// paragraph that does differ in one is its pin: the same number of
    /// differences in each class, and the same whole sequences of line ends.
    /// With `whole`, every pinned paragraph of the corpus was judged.
    fn verdict(&self, corpus: &str, whole: bool) -> Result<(), String> {
        let pins = pins(corpus);
        let mut refusals = vec![];
        if !self.unexplained.is_empty() {
            let (n, list) = (self.unexplained.len(), self.unexplained.join("\n"));
            refusals.push(format!("{n} unexplained\n{list}"));
        }
        for (script, tally) in &self.scripts {
            if tally.height != tally.cases {
                refusals.push(format!("{script}: a line is not as tall as the platform's"));
            }
        }
        if !self.unlawful.is_empty() {
            let (n, list) = (
                self.unlawful.len(),
                &self.unlawful[..self.unlawful.len().min(12)],
            );
            let list = list.join("\n");
            refusals.push(format!(
                "{n} of {} records break the record's law\n{list}",
                self.records
            ));
        }
        for paragraph in &self.judged {
            let (found, pinned) = (self.known.get(paragraph), pins.get(paragraph));
            if found != pinned {
                let row = |known: Option<&Known>| {
                    known.map_or("no row".into(), |known| known.row(corpus, paragraph))
                };
                refusals.push(format!(
                    "{paragraph:?} is not its pin; this host gives `{}` and the pin is `{}`",
                    row(found),
                    row(pinned)
                ));
            }
        }
        for paragraph in pins.keys().filter(|p| whole && !self.judged.contains(*p)) {
            refusals.push(format!("{paragraph:?} is pinned and was not judged"));
        }
        if refusals.is_empty() {
            Ok(())
        } else {
            Err(refusals.join("\n"))
        }
    }
}

const GRID: [f64; 4] = [120., 200., 320., 480.];

#[test]
fn the_adapters_lines_are_textkits_on_the_measured_paragraphs() {
    let mut typesetter = CoreTextTypesetter::default();
    let mut report = Report::default();
    let cases: Vec<_> = captured().into_iter().chain(written()).collect();
    assert_eq!(cases.len(), 271 * 2 + 119);
    for case in &cases {
        let Some(subject) = subject(&mut typesetter, case, 17.) else {
            panic!("the host has no face {}", case.face);
        };
        let mut widths = GRID.to_vec();
        // Just under and just over where the first line of each grid width
        // ends: the widths at which a fit is decided.
        for width in GRID {
            if let Some(first) = adapter(&mut typesetter, &subject, width).first() {
                let used = first.used.to_f64();
                widths.extend([used - 1. / 64., used + 1. / 64.]);
            }
        }
        for width in widths.into_iter().filter(|w| *w >= 1.) {
            report.judge(&mut typesetter, case, &subject, width);
        }
    }
    report.print("390 measured paragraphs, in the system font and a named face");
    assert_eq!(report.verdict("measured", true), Ok(()));
    report.mutants.print();
    assert_eq!(report.mutants.unexplained, [""; 0]);
    assert_eq!(report.mutants.totals(), (70825, [207, 97, 2077]));
    assert_eq!(report.totals(), [220, 11, 10, 16]);
    let (agree, cases) = report.ends().iter().fold((0, 0), |sum, (_, ends, cases)| {
        (sum.0 + ends, sum.1 + cases)
    });
    assert_eq!((agree, cases), (7675, 7932));
}

/// Paragraphs made of each kind's words: scripts, mixed directions, emoji,
/// long words, tabs and soft hyphens.
fn generated() -> Vec<Case> {
    const LATIN: &[&str] = &[
        "office",
        "affluent",
        "Wave",
        "To",
        "typography",
        "a",
        "in",
        "the",
        "quick",
        "résumé",
        "naïve",
        "file",
    ];
    const ARABIC: &[&str] = &["مرحبا", "بالعالم", "هذا", "نص", "قصير", "في", "الكتاب"];
    const HEBREW: &[&str] = &["שלום", "עולם", "זה", "טקסט", "קצר", "מאוד"];
    /// A kind's script, words, what joins them, language, direction and
    /// white-space rule.
    type Kind = (
        &'static str,
        &'static [&'static str],
        &'static str,
        &'static str,
        Direction,
        WhiteSpace,
    );
    let kinds: [Kind; 15] = [
        (
            "Latin",
            LATIN,
            " ",
            "en",
            Direction::Ltr,
            WhiteSpace::Normal,
        ),
        (
            "Greek and Cyrillic",
            &[
                "λόγος",
                "καλημέρα",
                "και",
                "φως",
                "привет",
                "мир",
                "строка",
                "переноса",
            ],
            " ",
            "",
            Direction::Ltr,
            WhiteSpace::Normal,
        ),
        (
            "Arabic",
            ARABIC,
            " ",
            "ar",
            Direction::Rtl,
            WhiteSpace::Normal,
        ),
        (
            "Hebrew",
            HEBREW,
            " ",
            "he",
            Direction::Rtl,
            WhiteSpace::Normal,
        ),
        (
            "Devanagari",
            &["हिंदी", "में", "यह", "वाक्य", "क्षितिज", "पर", "है"],
            " ",
            "hi",
            Direction::Ltr,
            WhiteSpace::Normal,
        ),
        (
            "Thai",
            &["ภาษาไทย", "ไม่มี", "ช่องว่าง", "ระหว่าง", "คำ", "ประโยค"],
            "",
            "th",
            Direction::Ltr,
            WhiteSpace::Normal,
        ),
        (
            "Chinese",
            &["这是", "一个", "测试", "换行", "句子", "文字", "排版"],
            "",
            "zh-Hans",
            Direction::Ltr,
            WhiteSpace::Normal,
        ),
        (
            "Japanese",
            &["これは", "テスト", "です", "日本語", "改行", "文章"],
            "",
            "ja",
            Direction::Ltr,
            WhiteSpace::Normal,
        ),
        (
            "Hangul",
            &["한글", "텍스트", "줄바꿈", "확인", "합니다", "문장"],
            " ",
            "ko",
            Direction::Ltr,
            WhiteSpace::Normal,
        ),
        (
            "emoji",
            &[
                "👍",
                "👨\u{200d}👩\u{200d}👧\u{200d}👦",
                "🇯🇵",
                "🎉",
                "👋🏽",
                "❤\u{fe0f}",
                "ok",
                "🚀",
            ],
            " ",
            "en",
            Direction::Ltr,
            WhiteSpace::Normal,
        ),
        (
            "long words",
            &[
                "Supercalifragilisticexpialidocious",
                "pneumonoultramicroscopic",
                "AAAAAAAAAAAAAAAAAAAAAAAA",
                "identifier_with_many_segments",
                "an",
                "it",
            ],
            " ",
            "en",
            Direction::Ltr,
            WhiteSpace::Normal,
        ),
        (
            "tabs",
            LATIN,
            "\t",
            "en",
            Direction::Ltr,
            WhiteSpace::PreWrap,
        ),
        (
            "soft hyphens",
            &[
                "extra\u{ad}ordinary",
                "hyphen\u{ad}ation",
                "in\u{ad}ter\u{ad}na\u{ad}tion\u{ad}al",
                "un\u{ad}be\u{ad}liev\u{ad}able",
                "and",
                "of",
            ],
            " ",
            "en",
            Direction::Ltr,
            WhiteSpace::Normal,
        ),
        (
            "mixed directions",
            &[],
            " ",
            "",
            Direction::Ltr,
            WhiteSpace::Normal,
        ),
        (
            "mixed directions",
            &[],
            " ",
            "",
            Direction::Rtl,
            WhiteSpace::Normal,
        ),
    ];
    let mut sequence = Sequence(0x1186);
    let mut out = vec![];
    for (kind, (script, words, between, lang, direction, white_space)) in
        kinds.into_iter().enumerate()
    {
        for seed in 0..8 {
            let count = 3 + sequence.next(6);
            let text: Vec<&str> = (0..count)
                .map(|i| {
                    let pool = match (words.is_empty(), i % 3) {
                        (false, _) => words,
                        (true, 0) => LATIN,
                        (true, 1) => ARABIC,
                        (true, _) => HEBREW,
                    };
                    pool[sequence.next(pool.len())]
                })
                .collect();
            out.push(Case {
                id: format!("generated {kind}.{seed}"),
                script,
                lang,
                direction,
                white_space,
                face: "",
                text: text.join(between),
            });
        }
    }
    out
}

/// Every whole pixel from one glyph to the whole paragraph.
fn every_width(typesetter: &mut CoreTextTypesetter, subject: &Subject) -> Vec<f64> {
    let whole = adapter(typesetter, subject, 100_000.);
    let widest = whole.iter().map(|l| l.used.to_f64()).fold(0., f64::max);
    let glyph = whole[0].glyphs.iter().map(|g| g.glyph.advance);
    let narrowest = glyph.filter(|a| *a >= 1.).fold(f32::MAX, f32::min);
    let mut widths = vec![f64::from(narrowest).ceil()];
    while widths[widths.len() - 1] < widest.ceil() + 1. {
        widths.push(widths[widths.len() - 1] + 1.);
    }
    widths
}

#[test]
fn the_adapters_lines_are_textkits_on_generated_paragraphs_at_every_width() {
    let mut typesetter = CoreTextTypesetter::default();
    let mut report = Report::default();
    let cases = generated();
    assert_eq!(cases.len(), 120);
    for case in &cases {
        let subject = subject(&mut typesetter, case, 17.).unwrap();
        for width in every_width(&mut typesetter, &subject) {
            report.judge(&mut typesetter, case, &subject, width);
        }
    }
    report.print("120 generated paragraphs at every whole pixel of width");
    assert_eq!(report.verdict("generated", true), Ok(()));
    report.mutants.print();
    assert_eq!(report.mutants.unexplained, [""; 0]);
    assert_eq!(report.mutants.totals(), (292004, [1308, 168, 14450]));
    assert_eq!(report.totals(), [0, 1070, 0, 0]);
    for (script, ends, cases) in report.ends() {
        assert!(ends == cases || script == "soft hyphens", "{script}");
    }
    assert_eq!(report.ends().iter().map(|e| e.2).sum::<usize>(), 34325);
}

/// A generated paragraph judged at every width as the test above judges
/// it, with `seed` applied to its lines at `at`: the report the verdict reads.
fn swept(
    typesetter: &mut CoreTextTypesetter,
    case: &Case,
    subject: &Subject,
    at: f64,
    seed: &dyn Fn(&mut Vec<Line>),
) -> Report {
    let mut report = Report::default();
    for width in every_width(typesetter, subject) {
        let mut lines = adapter(typesetter, subject, width);
        if width == at {
            seed(&mut lines);
        }
        report.judge_lines(case, subject, width, &lines);
    }
    report
}

/// Moves the break that ends line `line` to `byte`.
fn moved(lines: &mut [Line], line: usize, byte: usize) {
    lines[line].bytes.end = byte;
    lines[line + 1].bytes.start = byte;
}

/// Seed: a break moved by one cluster, later and earlier, in a paragraph of
/// each generated kind whose lines are the platform's. The verdict refuses
/// each.
#[test]
fn seeded_a_break_moved_by_one_cluster_is_refused() {
    let mut typesetter = CoreTextTypesetter::default();
    let mut refused = 0;
    for case in generated().iter().step_by(8) {
        let subject = subject(&mut typesetter, case, 17.).unwrap();
        let whole = adapter(&mut typesetter, &subject, 100_000.);
        let width = (whole[0].used.to_f64() * 0.6).floor();
        let lines = adapter(&mut typesetter, &subject, width);
        if compare(&subject, &lines, width).is_some() || lines.len() < 2 {
            continue;
        }
        let unseeded = swept(&mut typesetter, case, &subject, width, &|_| ());
        assert_eq!(unseeded.verdict("generated", false), Ok(()), "{}", case.id);
        let clusters = exact_text::grapheme::boundaries(&subject.flow.text);
        let at = clusters.binary_search(&lines[0].bytes.end).unwrap();
        for to in [clusters[at + 1], clusters[at - 1]] {
            let seed = |lines: &mut Vec<Line>| moved(lines, 0, to);
            let report = swept(&mut typesetter, case, &subject, width, &seed);
            let refusal = report.verdict("generated", false).unwrap_err();
            let ends = refusal.contains("unexplained") || refusal.contains("is not its pin");
            assert!(ends, "{}: {refusal}", case.id);
            refused += 1;
        }
    }
    println!("{refused} breaks moved in agreeing paragraphs, each refused");
    assert!(refused >= 20, "{refused}");
}

/// Seed: in a paragraph whose difference from the platform is known, a
/// break after the first that differs, moved by one cluster. Its class, its
/// first difference, its line count and its heights are what they were, and
/// the verdict refuses it by its pin.
#[test]
fn seeded_a_break_moved_after_a_known_difference_is_refused() {
    let mut typesetter = CoreTextTypesetter::default();
    let mut refused = 0;
    for case in generated()
        .iter()
        .filter(|case| case.script == "soft hyphens")
    {
        let subject = subject(&mut typesetter, case, 17.).unwrap();
        let clusters = exact_text::grapheme::boundaries(&subject.flow.text);
        // The first width at which a line after the first that differs ends
        // before the paragraph does.
        let found = every_width(&mut typesetter, &subject)
            .into_iter()
            .find_map(|width| {
                let lines = adapter(&mut typesetter, &subject, width);
                let known = compare(&subject, &lines, width)?;
                let [ours, theirs] = &known.sequences;
                let first = ours.iter().zip(theirs).position(|(a, b)| a != b)?;
                let later = (first + 1..lines.len().saturating_sub(1)).find(|line| {
                    let at = clusters.binary_search(&lines[*line].bytes.end).unwrap();
                    clusters[at + 1] < lines[line + 1].bytes.end
                })?;
                Some((width, lines, known, later))
            });
        let Some((width, lines, known, later)) = found else {
            continue;
        };
        let at = clusters.binary_search(&lines[later].bytes.end).unwrap();
        let mut seeded = lines.clone();
        moved(&mut seeded, later, clusters[at + 1]);
        // What the first difference alone decides is unchanged.
        let after = compare(&subject, &seeded, width).unwrap();
        let units = &subject.utf16.units;
        assert_eq!(class(units, &after), Some(CLASSES[1]));
        assert_eq!(class(units, &after), class(units, &known));
        let same = (after.first, after.count, after.height) == (known.first, known.count, false);
        assert!(same && after.sequences != known.sequences);
        let unseeded = swept(&mut typesetter, case, &subject, width, &|_| ());
        assert_eq!(unseeded.verdict("generated", false), Ok(()), "{}", case.id);
        assert_eq!(unseeded.known.len(), 1);
        let seed = |lines: &mut Vec<Line>| moved(lines, later, clusters[at + 1]);
        let report = swept(&mut typesetter, case, &subject, width, &seed);
        assert_eq!(report.totals(), unseeded.totals());
        let refusal = report.verdict("generated", false).unwrap_err();
        assert!(refusal.contains("is not its pin") && !refusal.contains("unexplained"));
        refused += 1;
    }
    println!("{refused} breaks moved after a known difference, each refused");
    assert!(refused >= 4, "{refused}");
}

/// Seed: a line that ends one word early between plain words is in no
/// class, so the judge would name it unexplained.
#[test]
fn seeded_a_difference_in_plain_words_has_no_class() {
    let text = "The quick brown fox jumps over the lazy dog";
    let units: Vec<u16> = text.encode_utf16().collect();
    let difference = Difference {
        ends: true,
        count: false,
        height: false,
        first: Some((0, 10, 16)),
        sequences: [vec![10, 43], vec![16, 43]],
    };
    assert_eq!(class(&units, &difference), None);
    let marked: Vec<u16> = "word . word , word".encode_utf16().collect();
    assert_eq!(class(&marked, &difference), Some(CLASSES[3]));
}

/// Seed: a break moved one byte back, into the character it follows, with
/// the glyphs and sources as they were. In UTF-16 the moved end is the end
/// it was, so the comparison with the platform's lines cannot see it: the
/// law refuses the record, and the judge refuses the line end before it
/// converts it.
#[test]
fn seeded_a_break_moved_into_a_character_is_refused() {
    let mut typesetter = CoreTextTypesetter::default();
    let found = generated().into_iter().find_map(|case| {
        let subject = subject(&mut typesetter, &case, 17.).unwrap();
        let whole = adapter(&mut typesetter, &subject, 100_000.);
        let width = (whole[0].used.to_f64() * 0.6).floor();
        let lines = adapter(&mut typesetter, &subject, width);
        let end = lines[0].bytes.end;
        let inside = lines.len() > 1 && !subject.flow.text.is_char_boundary(end - 1);
        (inside && compare(&subject, &lines, width).is_none()).then_some((case, width, end))
    });
    let (case, width, end) = found.expect("a line that ends after a character of several bytes");
    let subject = subject(&mut typesetter, &case, 17.).unwrap();
    assert_eq!(subject.utf16.unit(end - 1), subject.utf16.unit(end));
    let seed = |lines: &mut Vec<Line>| moved(lines, 0, end - 1);
    let report = swept(&mut typesetter, &case, &subject, width, &seed);
    let refusal = report.verdict("generated", false).unwrap_err();
    assert_eq!((report.unlawful.len(), report.unexplained.len()), (1, 1));
    let law = format!("line 0 ends at byte {}, inside a character", end - 1);
    let judge = format!("a line ends inside the character at byte {}", end - 1);
    assert!(
        refusal.contains(&law) && refusal.contains(&judge),
        "{refusal}"
    );
}
