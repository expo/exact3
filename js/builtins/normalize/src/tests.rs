//! The tables against the extract read a second way, the quick check
//! against the full algorithm, the price against its statement, and the
//! Unicode conformance file.
use super::*;
use algorithm::{normalize, CHECKED_SCHEDULE};
use std::collections::BTreeMap;

const FORMS: [(&str, NormalizeForm); 4] = [
    ("NFC", form(true, false)),
    ("NFD", form(false, false)),
    ("NFKC", form(true, true)),
    ("NFKD", form(false, true)),
];

const fn form(compose: bool, compatibility: bool) -> NormalizeForm {
    NormalizeForm {
        compose,
        compatibility,
    }
}

/// Counts the work paid and the bytes held under a fuel schedule.
struct Count {
    work: usize,
    held: usize,
    schedule: u32,
}

impl Count {
    /// A schedule that checks a string first.
    fn checked() -> Self {
        Self::under(CHECKED_SCHEDULE)
    }

    /// The last schedule that runs the algorithm on every string.
    fn earlier() -> Self {
        Self::under(CHECKED_SCHEDULE - 1)
    }

    fn under(schedule: u32) -> Self {
        Count {
            work: 0,
            held: 0,
            schedule,
        }
    }
}

impl Meter for Count {
    fn pay(&mut self, units: usize) -> BuiltinResult<()> {
        self.work += units;
        Ok(())
    }

    fn reserve(&mut self, held: &mut usize, bytes: usize) -> BuiltinResult<()> {
        self.held += bytes - *held;
        *held = bytes;
        Ok(())
    }

    fn schedule(&self) -> u32 {
        self.schedule
    }
}

fn units(points: &[u32]) -> Vec<u16> {
    let mut out = Vec::new();
    for &point in points {
        match char::from_u32(point) {
            Some(c) => out.extend(c.encode_utf16(&mut [0; 2]).iter()),
            None => out.push(point as u16),
        }
    }
    out
}

/// The form by the entry a realm calls under a schedule that checks a
/// string first: the input itself when it passes the quick check.
fn entry(input: &[u16], form: NormalizeForm) -> Vec<u16> {
    normalize(input, form, &mut Count::checked())
        .unwrap()
        .unwrap_or_else(|| input.to_vec())
}

/// The form under an earlier schedule, by the algorithm alone.
fn unchecked(input: &[u16], form: NormalizeForm) -> Vec<u16> {
    normalize(input, form, &mut Count::earlier())
        .unwrap()
        .unwrap()
}

/// The extract read row by row into maps, and UAX #15 written over them
/// without the trie, the pool or the quick check.
struct Reference {
    classes: BTreeMap<u32, u8>,
    mappings: BTreeMap<u32, (bool, Vec<u32>)>,
    pairs: BTreeMap<(u32, u32), u32>,
}

impl Reference {
    fn read() -> Self {
        let mut reference = Reference {
            classes: BTreeMap::new(),
            mappings: BTreeMap::new(),
            pairs: BTreeMap::new(),
        };
        for line in include_str!("../data/normalization.txt").lines() {
            if line.starts_with('#') {
                continue;
            }
            let fields: Vec<_> = line.split(';').collect();
            let point = u32::from_str_radix(fields[0], 16).unwrap();
            reference.classes.insert(point, fields[1].parse().unwrap());
            let points: Vec<u32> = fields[3]
                .split_ascii_whitespace()
                .map(|p| u32::from_str_radix(p, 16).unwrap())
                .collect();
            if fields[2] == "C" && !points.is_empty() {
                reference.pairs.insert((points[0], points[1]), point);
            }
            if !points.is_empty() {
                reference.mappings.insert(point, (fields[2] == "K", points));
            }
        }
        reference
    }

    fn class(&self, point: u32) -> u8 {
        self.classes.get(&point).copied().unwrap_or(0)
    }

    fn expand(&self, point: u32, compat: bool, out: &mut Vec<u32>) {
        if (0xac00..0xac00 + 11172).contains(&point) {
            let i = point - 0xac00;
            out.extend([0x1100 + i / 588, 0x1161 + i % 588 / 28]);
            if i % 28 != 0 {
                out.push(0x11a7 + i % 28);
            }
            return;
        }
        match self.mappings.get(&point) {
            Some((compatibility, points)) if compat || !compatibility => {
                for &member in points {
                    self.expand(member, compat, out);
                }
            }
            _ => out.push(point),
        }
    }

    fn compose(&self, first: u32, second: u32) -> Option<u32> {
        if (0x1100..0x1113).contains(&first) && (0x1161..0x1176).contains(&second) {
            return Some(0xac00 + ((first - 0x1100) * 21 + second - 0x1161) * 28);
        }
        if (0xac00..0xac00 + 11172).contains(&first)
            && (first - 0xac00) % 28 == 0
            && (0x11a8..0x11c3).contains(&second)
        {
            return Some(first + second - 0x11a7);
        }
        self.pairs.get(&(first, second)).copied()
    }

    fn normalize(&self, input: &[u32], form: NormalizeForm) -> Vec<u32> {
        let mut points = Vec::new();
        for &point in input {
            self.expand(point, form.compatibility, &mut points);
        }
        for run in points.split_mut(|&p| self.class(p) == 0) {
            run.sort_by_key(|&p| self.class(p));
        }
        if !form.compose {
            return points;
        }
        let (mut out, mut starter, mut last) = (Vec::<u32>::new(), None, 0);
        for point in points {
            let class = self.class(point);
            if let Some(slot) = starter {
                if last == 0 || last < class {
                    if let Some(joined) = self.compose(out[slot], point) {
                        out[slot] = joined;
                        continue;
                    }
                }
            }
            if class == 0 {
                starter = Some(out.len());
            }
            out.push(point);
            last = class;
        }
        out
    }
}

/// The first input on which the tables and the reference differ.
fn difference(
    reference: &Reference,
    inputs: impl Iterator<Item = Vec<u32>>,
    answer: impl Fn(&[u16], NormalizeForm) -> Vec<u16>,
) -> Option<String> {
    for input in inputs {
        for (name, form) in FORMS {
            let want = units(&reference.normalize(&input, form));
            let got = answer(&units(&input), form);
            if got != want {
                return Some(format!("{name} of {input:x?}: {got:x?}, not {want:x?}"));
            }
        }
    }
    None
}

#[test]
fn seeded_decomposition_requires_expansion_and_preserves_exclusions() {
    assert_eq!(
        decomposition(0x1f85, false),
        [0x03b1, 0x0314, 0x0301, 0x0345]
    );
    assert!(decomposition(0xfb03, false).is_empty());
    assert_eq!(decomposition(0xfb03, true), [0x66, 0x66, 0x69]);
    assert_eq!(decomposition(0x1d15e, false), units(&[0x1d157, 0x1d165]));
    assert_eq!(composition(0x0308, 0x0301), None);
    assert_eq!(composition(0x0065, 0x0301), Some(0xe9));
    assert_eq!(word(0x0315) & 255, 232);
    assert_eq!(word(0x10ffff), 0);
    assert_eq!(word(0x2f7ff), 0);
    assert_eq!(decomposition(0x2f800, false), [0x4e3d]);
    assert_eq!(decomposition(0x2fa1d, true), units(&[0x2a600]));
    assert!(decomposition(0x2fa20, true).is_empty());
}

/// Every scalar value alone, every composition pair, and every pair of
/// marks in both orders after a base: the tables and the quick check give
/// what the reference gives in all four forms.
#[test]
fn seeded_the_tables_agree_with_the_extract_on_every_code_point_and_pair() {
    let reference = Reference::read();
    let singles = || (0..0x110000u32).map(|point| vec![point]);
    assert_eq!(difference(&reference, singles(), entry), None);
    assert_eq!(difference(&reference, singles(), unchecked), None);
    let pairs: Vec<_> = reference.pairs.keys().map(|&(a, b)| vec![a, b]).collect();
    assert_eq!(difference(&reference, pairs.into_iter(), entry), None);
    let marks: Vec<u32> = reference
        .classes
        .iter()
        .filter(|&(_, &class)| class != 0)
        .map(|(&point, _)| point)
        .step_by(7)
        .collect();
    let ordered = marks.iter().flat_map(|&a| {
        marks
            .iter()
            .step_by(5)
            .map(move |&b| vec![0x61, a, b, 0x1100, 0x1161, 0x11a8, b, a])
    });
    assert_eq!(difference(&reference, ordered, entry), None);

    // The seeds: an answer with a class, a mapping or a pair changed is
    // told apart, and so is a quick check that passes what it must not.
    let reordered = |input: &[u16], form: NormalizeForm| {
        let mut out = entry(input, form);
        if let Some(at) = out.iter().position(|&unit| unit == 0x0315) {
            out.swap(at, at.saturating_sub(1));
        }
        out
    };
    let marks = || [vec![0x61, 0x0315, 0x0300]].into_iter();
    assert!(difference(&reference, marks(), reordered).is_some());
    let uncomposed = |input: &[u16], form: NormalizeForm| {
        entry(input, form)
            .into_iter()
            .flat_map(|unit| {
                if unit == 0xe9 {
                    vec![0x65, 0x301]
                } else {
                    vec![unit]
                }
            })
            .collect()
    };
    assert!(difference(&reference, singles(), uncomposed).is_some());
    let passed = |input: &[u16], _: NormalizeForm| input.to_vec();
    assert!(difference(&reference, singles(), passed).is_some());
}

/// The quick check passes no string the full algorithm would change, and
/// in the decomposed forms it passes every string the algorithm leaves.
#[test]
fn seeded_the_quick_check_passes_only_what_is_in_the_form() {
    let mut unsure = 0;
    for point in (0..0x110000u32).filter(|p| !(0xd800..0xe000).contains(p)) {
        let input = units(&[point]);
        for (name, form) in FORMS {
            let passed = normalize(&input, form, &mut Count::checked())
                .unwrap()
                .is_none();
            let same = unchecked(&input, form) == input;
            assert!(!passed || same, "{name} passes {point:x}");
            if !form.compose {
                assert_eq!(passed, same, "{name} of {point:x}");
            }
            unsure += usize::from(same && !passed);
        }
    }
    // A code point that can end a composition is left to the algorithm.
    assert!((100..400).contains(&unsure), "{unsure}");
    // Out of order, composable, and a pair split by the batch boundary.
    for (text, form) in [
        (vec![0x61, 0x0315, 0x0300], FORMS[1].1),
        (vec![0x65, 0x0301], FORMS[0].1),
        (vec![0x1100, 0x1161], FORMS[0].1),
    ] {
        assert!(normalize(&units(&text), form, &mut Count::checked())
            .unwrap()
            .is_some());
    }
    let mut long = vec![0x61; 4095];
    long.extend(units(&[0x1d15e]));
    assert_eq!(entry(&long, FORMS[0].1)[4095..], units(&[0x1d157, 0x1d165]));
}

/// The price from the schedule that checks first: a string in the form
/// costs one work unit for each code unit and holds nothing; any other
/// costs the statement in `algorithm`.
#[test]
fn seeded_the_work_paid_is_the_stated_function_of_the_code_units() {
    for length in [0, 1, 4096, 4097, 10_000] {
        let mut text = vec![0xe9; length];
        if length > 1 {
            text.splice(1..3, units(&[0x1f600]));
        }
        for (_, form) in [FORMS[0], FORMS[2]] {
            let mut count = Count::checked();
            assert_eq!(normalize(&text, form, &mut count).unwrap(), None);
            assert_eq!((count.work, count.held), (text.len(), 0));
        }
    }
    let text: Vec<u16> = [0x65, 0x301].repeat(100);
    let mut count = Count::checked();
    let composed = normalize(&text, FORMS[0].1, &mut count).unwrap().unwrap();
    assert_eq!(composed, [0xe9; 100]);
    // The check up to the batch that holds the first mark, then 200 code
    // points looked up and each become one, ordered and composed, 100
    // written, and a buffer that grew through each power of two: the seed
    // that charges nothing for the algorithm is refused.
    let growth: usize = (0..8).map(|power| 1 << power).sum();
    let algorithm = |lookup: usize| 200 * 2 * lookup + 200 + 200 * 17 + 100 + growth;
    assert_eq!(count.work, 200 + algorithm(2));
    assert!(count.held >= 200 * 4);
}

/// Pays up to a budget of work units and refuses the payment that passes it.
struct Budget {
    paid: usize,
    budget: usize,
}

impl Meter for Budget {
    fn pay(&mut self, units: usize) -> BuiltinResult<()> {
        if units > self.budget - self.paid {
            return Err(exact_js_vm_api::Failure::Limit(
                exact_js_vm_api::LimitKind::Fuel,
            ));
        }
        self.paid += units;
        Ok(())
    }

    fn reserve(&mut self, _: &mut usize, _: usize) -> BuiltinResult<()> {
        unreachable!("the quick check holds nothing")
    }

    fn schedule(&self) -> u32 {
        CHECKED_SCHEDULE
    }
}

/// The quick check pays for every code unit before it reads it, the second
/// half of a pair that straddles a batch of 4,096 included. Two strings that
/// differ only in that half, one in its form and one not, tell what was
/// read: an answer that tells them apart has read it. The units read are
/// then compared with the units paid, and with the budget at the batch the
/// check stops at the limit for both instead of answering. The seed is the
/// check that reads the second half inside the batch it has paid, which
/// answers both strings for 4,096 units.
#[test]
fn seeded_the_quick_check_pays_for_the_second_half_of_a_pair_across_a_batch() {
    let nfc = FORMS[0].1;
    // U+1D100 is in every form and U+1D15E in none; their first halves agree.
    let (kept, changed) = (units(&[0x1d100]), units(&[0x1d15e]));
    assert_eq!(kept[0], changed[0]);
    for (batches, after) in [(1, 0), (1, 1), (1, 5000), (2, 0), (2, 3), (3, 4096)] {
        // The first half is the last unit of a batch and the second half the
        // first unit of the next.
        let boundary = batches * 4096;
        let text = |pair: &[u16]| {
            let mut text = vec![0x61; boundary - 1];
            text.extend(pair);
            text.extend(vec![0x61; after]);
            text
        };
        let run = |text: &[u16], budget: usize| {
            let mut meter = Budget { paid: 0, budget };
            let answer = algorithm::in_form(text, nfc, &mut meter);
            (answer, meter.paid)
        };
        let (in_form, other) = (text(&kept), text(&changed));
        // Passing reads every unit; refusing reads through the second half.
        let (answer, paid) = run(&in_form, usize::MAX);
        let read = in_form.len();
        assert_eq!(answer, Ok(true));
        assert_eq!(paid, read, "{batches} batches, {after} after");
        let (answer, paid) = run(&other, usize::MAX);
        let read = boundary + 1;
        assert_eq!(answer, Ok(false));
        assert!(paid >= read, "{paid} paid for {read} read");
        assert_eq!(paid, other.len().min(boundary + 4096));
        // With the batches before the second half paid and no more, neither
        // string is answered: the half is not read.
        for text in [&in_form, &other] {
            let (answer, paid) = run(text, boundary);
            assert!(answer.is_err(), "{answer:?} for {paid} paid");
            assert_eq!(paid, boundary);
        }
        // A first half that ends the string has nothing after it to pay for.
        let alone = &in_form[..boundary];
        assert_eq!(run(alone, boundary), (Ok(true), boundary));
    }
}

/// The price before that schedule: every string runs the algorithm with a
/// lookup at sixteen units, as when a lookup bisected a table, so a
/// program of an earlier schedule spends what it spent.
#[test]
fn seeded_an_earlier_schedule_pays_what_it_paid() {
    let growth: usize = (0..8).map(|power| 1 << power).sum();
    let text: Vec<u16> = [0x65, 0x301].repeat(100);
    let mut count = Count::earlier();
    let composed = normalize(&text, FORMS[0].1, &mut count).unwrap().unwrap();
    assert_eq!(composed, [0xe9; 100]);
    assert_eq!(count.work, 200 * 2 * 16 + 200 + 200 * 17 + 100 + growth);
    // A string in its form is decomposed and composed again.
    let mut count = Count::earlier();
    let same = normalize(&composed, FORMS[0].1, &mut count).unwrap();
    assert_eq!(same.as_deref(), Some(&composed[..]));
    // Its buffer grows two code points at a time, so never from one.
    assert_eq!(
        count.work,
        100 * 16 + 100 * 2 * 16 + 200 + 200 * 17 + 100 + growth - 1
    );
    assert!(count.held >= 200 * 4);
    // The seed: the later schedule on the same string pays the check alone.
    let mut count = Count::checked();
    assert_eq!(normalize(&composed, FORMS[0].1, &mut count).unwrap(), None);
    assert_eq!((count.work, count.held), (100, 0));
}

/// The lines of a conformance file as their five columns.
fn columns(text: &str) -> Vec<[Vec<u16>; 5]> {
    text.lines()
        .filter_map(|line| {
            let row = line.split('#').next().unwrap().trim();
            (!row.is_empty() && !row.starts_with('@')).then(|| {
                let mut fields = row.split(';');
                std::array::from_fn(|_| {
                    let points: Vec<u32> = fields
                        .next()
                        .unwrap()
                        .split_ascii_whitespace()
                        .map(|p| u32::from_str_radix(p, 16).unwrap())
                        .collect();
                    units(&points)
                })
            })
        })
        .collect()
}

/// The invariants the conformance file states for one line, by the entry
/// and by the algorithm without the quick check.
fn conforms(c: &[Vec<u16>; 5], answer: &dyn Fn(&[u16], NormalizeForm) -> Vec<u16>) -> bool {
    let [nfc, nfd, nfkc, nfkd] = FORMS.map(|(_, form)| form);
    (0..5).all(|i| {
        answer(&c[i], nfc) == c[if i < 3 { 1 } else { 3 }]
            && answer(&c[i], nfd) == c[if i < 3 { 2 } else { 4 }]
            && answer(&c[i], nfkc) == c[3]
            && answer(&c[i], nfkd) == c[4]
    })
}

#[test]
fn seeded_the_specific_cases_of_the_conformance_file_hold() {
    let lines = columns(include_str!("../data/NormalizationTest-part0.txt"));
    assert_eq!(lines.len(), 46);
    for line in &lines {
        assert!(
            conforms(line, &entry) && conforms(line, &unchecked),
            "{line:x?}"
        );
    }
    let identity = |input: &[u16], _: NormalizeForm| input.to_vec();
    assert!(!lines.iter().all(|line| conforms(line, &identity)));
}

/// Every line of the Unicode normalization conformance file in all four
/// forms, and every scalar value its first part does not list left alone.
#[test]
#[ignore = "hourly: requires the pinned Unicode files in EXACT_UCD_DIR"]
fn unicode_full_normalization_conformance() {
    use sha2::{Digest, Sha256};
    let directory = std::env::var_os("EXACT_UCD_DIR")
        .map(std::path::PathBuf::from)
        .filter(|path| path.is_absolute())
        .expect("set EXACT_UCD_DIR to the absolute path of the pinned Unicode 18.0.0 files");
    let path = directory.join("NormalizationTest.txt");
    let text = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    let digest: String = Sha256::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    assert_eq!(
        digest,
        pin::NORMALIZATION_TEST_SHA256,
        "{}: use NormalizationTest.txt of Unicode 18.0.0",
        path.display()
    );
    assert!(text.starts_with("# NormalizationTest-18.0.0.txt"));
    let lines = columns(&text);
    for line in &lines {
        assert!(
            conforms(line, &entry) && conforms(line, &unchecked),
            "{line:x?}"
        );
    }
    let part1 = text.split("@Part1").nth(1).unwrap();
    let part1 = part1.split("@Part2").next().unwrap();
    let listed: std::collections::BTreeSet<Vec<u16>> = columns(part1.split_once('\n').unwrap().1)
        .into_iter()
        .map(|[first, ..]| first)
        .collect();
    let mut alone = 0;
    for point in (0..0x110000u32).filter(|p| !(0xd800..0xe000).contains(p)) {
        let input = units(&[point]);
        if !listed.contains(&input) {
            alone += 1;
            for (name, form) in FORMS {
                assert_eq!(entry(&input, form), input, "{name} of {point:x}");
            }
        }
    }
    // The quick-check answers the build derives are the ones the pinned
    // derived properties state, with "maybe" and "no" as one answer.
    let path = directory.join("DerivedNormalizationProps.txt");
    let derived = std::fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    assert!(derived.starts_with("# DerivedNormalizationProps-18.0.0.txt"));
    let mut stated = BTreeMap::new();
    for line in derived.lines() {
        let fields: Vec<_> = line.split('#').next().unwrap().split(';').collect();
        let flag = match fields.get(1).map(|name| name.trim()) {
            Some("NFD_QC") => CANONICAL,
            Some("NFKD_QC") => COMPATIBILITY,
            Some("NFC_QC") => NFC_UNSURE,
            Some("NFKC_QC") => NFKC_UNSURE,
            _ => continue,
        };
        let mut bounds = fields[0]
            .trim()
            .split("..")
            .map(|p| u32::from_str_radix(p, 16).unwrap());
        let first = bounds.next().unwrap();
        for point in first..=bounds.next().unwrap_or(first) {
            *stated.entry(point).or_insert(0) |= flag;
        }
    }
    let flags = CANONICAL | COMPATIBILITY | NFC_UNSURE | NFKC_UNSURE;
    for point in 0..0x110000u32 {
        let want = stated.get(&point).copied().unwrap_or(0);
        assert_eq!(word(point) & flags, want, "quick check of {point:x}");
    }
    println!(
        "NormalizationTest: {} lines in four forms, {alone} code points left alone, {} quick-check answers",
        lines.len(),
        stated.len()
    );
    assert_eq!(
        (lines.len(), listed.len() + alone),
        (LINES, 0x110000 - 0x800)
    );
}

/// The data lines of `NormalizationTest-18.0.0.txt`.
const LINES: usize = 20_171;

/// The stated size of the tables.
#[test]
fn the_tables_hold_the_stated_bytes() {
    println!(
        "stage 1 {} x {}, stage 2 {}, words {}, rows {}, pool {}, pairs {}, shift {SHIFT}, low {LOW:#x}",
        STAGE1.len(),
        std::mem::size_of_val(&STAGE1[0]),
        STAGE2.len(),
        WORDS.len(),
        ROWS.len() / 2,
        POOL.len(),
        COMPOSITION.len()
    );
    // The two stages, the words, the rows, the pool and the pairs.
    assert_eq!(TABLE_BYTES, 8_162 + 26_880 + 140 + 23_928 + 14_138 + 7_688);
    assert_eq!(TABLE_BYTES, 80_936);
}
