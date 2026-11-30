#![forbid(unsafe_code)]
//! Builds the normalization tables from the pinned extract: a two-level
//! trie from a code point to its row, the rows, the UTF-16 pool of full
//! decompositions, and the composition pairs. `src/lib.rs` states the layout.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::path::PathBuf;

struct Mapping {
    compatibility: bool,
    composition: bool,
    points: Vec<u32>,
}

/// The extract as maps, which also normalize one code point so the build
/// can derive the quick-check answers.
struct Data {
    classes: BTreeMap<u32, u8>,
    mappings: BTreeMap<u32, Mapping>,
    pairs: BTreeMap<(u32, u32), u32>,
}

/// The two stages of a trie at one block size, and their bytes.
struct Trie {
    bytes: usize,
    shift: u32,
    low: u32,
    first: Vec<u16>,
    second: Vec<u16>,
}

const HANGUL: u32 = 0xac00;
const SYLLABLES: u32 = 19 * 21 * 28;
/// Vowel and trailing jamo, which compose by arithmetic.
const JAMO: [std::ops::Range<u32>; 2] = [0x1161..0x1176, 0x11a8..0x11c3];

const CANONICAL: u16 = 1 << 8;
const COMPATIBILITY: u16 = 1 << 9;
const NFC_UNSURE: u16 = 1 << 10;
const NFKC_UNSURE: u16 = 1 << 11;
const TRAILING: u16 = 1 << 12;
const ROW: u16 = 1 << 15;
/// Set in a row whose compatibility decomposition follows its canonical one
/// in the pool; in any other row both start at the row's offset.
const FOLLOWS: u16 = 1 << 8;

fn number(point: &str) -> u32 {
    u32::from_str_radix(point, 16).unwrap()
}

impl Data {
    fn class(&self, point: u32) -> u8 {
        self.classes.get(&point).copied().unwrap_or(0)
    }

    fn expand(&self, point: u32, compat: bool, output: &mut Vec<u32>, depth: u8) {
        assert!(depth < 16, "cyclic decomposition");
        match self.mappings.get(&point) {
            Some(mapping) if compat || !mapping.compatibility => {
                for &member in &mapping.points {
                    self.expand(member, compat, output, depth + 1);
                }
            }
            _ => output.push(point),
        }
    }

    /// The composed normal form of one code point outside Hangul.
    fn composed(&self, point: u32, compat: bool) -> Vec<u32> {
        let mut points = Vec::new();
        self.expand(point, compat, &mut points, 0);
        for run in points.split_mut(|&p| self.class(p) == 0) {
            run.sort_by_key(|&p| self.class(p));
        }
        let (mut output, mut starter, mut last) = (Vec::<u32>::new(), None, 0);
        for point in points {
            let class = self.class(point);
            if let Some(slot) = starter {
                if last == 0 || last < class {
                    if let Some(&joined) = self.pairs.get(&(output[slot], point)) {
                        output[slot] = joined;
                        continue;
                    }
                }
            }
            if class == 0 {
                starter = Some(output.len());
            }
            output.push(point);
            last = class;
        }
        output
    }
}

fn units(points: &[u32]) -> Vec<u16> {
    let text: String = points.iter().map(|&p| char::from_u32(p).unwrap()).collect();
    text.encode_utf16().collect()
}

fn pooled(units: Vec<u16>, pool: &mut Vec<u16>, known: &mut BTreeMap<Vec<u16>, u16>) -> u16 {
    if let Some(&at) = known.get(&units) {
        return at;
    }
    let at = u16::try_from(pool.len()).unwrap();
    pool.extend_from_slice(&units);
    known.insert(units, at);
    at
}

include!("data/pin.rs");

fn main() {
    let source = "data/normalization.txt";
    println!("cargo:rerun-if-changed={source}");
    println!("cargo:rerun-if-changed=data/pin.rs");
    let text = std::fs::read_to_string(source).unwrap();
    if let Err(refusal) = verify_normalization(text.as_bytes()) {
        panic!("{refusal}");
    }
    let mut data = Data {
        classes: BTreeMap::new(),
        mappings: BTreeMap::new(),
        pairs: BTreeMap::new(),
    };
    for line in text.lines() {
        if line.starts_with('#') {
            continue;
        }
        let fields = line.split(';').collect::<Vec<_>>();
        assert_eq!(fields.len(), 4);
        let point = number(fields[0]);
        let class: u8 = fields[1].parse().unwrap();
        if class != 0 {
            data.classes.insert(point, class);
        }
        let mode = fields[2];
        assert!(matches!(mode, "C" | "K" | "X"));
        let points: Vec<_> = fields[3].split_ascii_whitespace().map(number).collect();
        if !points.is_empty() {
            let mapping = Mapping {
                compatibility: mode == "K",
                composition: mode == "C",
                points,
            };
            assert!(data.mappings.insert(point, mapping).is_none());
        }
    }
    for (&point, mapping) in &data.mappings {
        if mapping.composition {
            let &[first, second] = mapping.points.as_slice() else {
                panic!("a composable mapping must have two scalars");
            };
            assert!(data.pairs.insert((first, second), point).is_none());
        }
    }
    let trailing: BTreeSet<u32> = data.pairs.keys().map(|&(_, second)| second).collect();

    // One property word for each distinct class and set of answers; word 0
    // is the code point with nothing to say.
    let mut words = vec![0u16];
    let mut word = |value: u16| {
        let at = words
            .iter()
            .position(|&w| w == value)
            .unwrap_or(words.len());
        if at == words.len() {
            words.push(value);
        }
        assert!(at < 128);
        at as u16
    };
    let (mut rows, mut pool, mut known) = (Vec::new(), Vec::new(), BTreeMap::new());
    let mut leaves = BTreeMap::new();
    let interesting: BTreeSet<u32> = data
        .classes
        .keys()
        .chain(data.mappings.keys())
        .chain(&trailing)
        .copied()
        .chain(HANGUL..HANGUL + SYLLABLES)
        .chain(JAMO.into_iter().flatten())
        .collect();
    for &point in &interesting {
        let mut value = u16::from(data.class(point));
        let syllable = (HANGUL..HANGUL + SYLLABLES).contains(&point);
        if trailing.contains(&point) {
            value |= TRAILING;
        }
        if trailing.contains(&point) || JAMO.iter().any(|range| range.contains(&point)) {
            value |= NFC_UNSURE | NFKC_UNSURE;
        }
        if syllable {
            value |= CANONICAL | COMPATIBILITY;
        }
        // A code point is left to the algorithm when composing changes it,
        // and when its decomposition begins with a code point that can end
        // a composition with what comes before.
        for (compat, unsure) in [(false, NFC_UNSURE), (true, NFKC_UNSURE)] {
            let mut expanded = Vec::new();
            data.expand(point, compat, &mut expanded, 0);
            if data.composed(point, compat) != [point] || trailing.contains(&expanded[0]) {
                value |= unsure;
            }
        }
        let Some(mapping) = data.mappings.get(&point) else {
            leaves.insert(point, word(value));
            continue;
        };
        let mut canonical = Vec::new();
        if !mapping.compatibility {
            data.expand(point, false, &mut canonical, 0);
            value |= CANONICAL;
        }
        let mut compatibility = Vec::new();
        data.expand(point, true, &mut compatibility, 0);
        value |= COMPATIBILITY;
        assert!(compatibility.len() <= 18);
        let (canonical, compatibility) = (units(&canonical), units(&compatibility));
        assert!(canonical.len() < 8 && compatibility.len() < 32);
        let mut lengths =
            canonical.len() as u16 | (compatibility.len() as u16) << 3 | word(value) << 9;
        let at = if canonical.is_empty() || canonical == compatibility {
            pooled(compatibility, &mut pool, &mut known)
        } else {
            lengths |= FOLLOWS;
            pooled([canonical, compatibility].concat(), &mut pool, &mut known)
        };
        assert!(rows.len() / 2 < usize::from(ROW));
        leaves.insert(point, ROW | (rows.len() / 2) as u16);
        rows.extend([at, lengths]);
    }

    // The trie indexes the code points below `low` and the `high` range,
    // which is the CJK compatibility supplement and follows a gap of a plane
    // with nothing in it: `fold` is what a code point of the range gives up
    // to index the trie. The block size is the one that makes the two
    // stages smallest.
    let high = 0x2f800..0x2fa20u32;
    let below = *interesting.range(..high.start).next_back().unwrap();
    assert!(interesting.range(high.end..).next().is_none());
    let mut best: Option<Trie> = None;
    for shift in 3..=5u32 {
        let size = 1u32 << shift;
        let low = (below / size + 1) * size;
        let limit = low + (high.end - high.start);
        let (mut first, mut second, mut blocks) = (Vec::new(), Vec::new(), BTreeMap::new());
        for start in (0..limit).step_by(size as usize) {
            let block: Vec<u16> = (start..start + size)
                .map(|index| {
                    if index < low {
                        index
                    } else {
                        index - low + high.start
                    }
                })
                .map(|point| leaves.get(&point).copied().unwrap_or(0))
                .collect();
            let next = (second.len() >> shift) as u16;
            let at = *blocks.entry(block.clone()).or_insert_with(|| {
                second.extend(block);
                next
            });
            first.push(at);
        }
        let narrow = first.iter().all(|&at| at < 256);
        let bytes = first.len() * if narrow { 1 } else { 2 } + second.len() * 2;
        if best.as_ref().is_none_or(|best| bytes < best.bytes) {
            best = Some(Trie {
                bytes,
                shift,
                low,
                first,
                second,
            });
        }
    }
    let Trie {
        shift,
        low,
        first,
        second,
        ..
    } = best.unwrap();
    let narrow = first.iter().all(|&at| at < 256);
    let pairs: Vec<u64> = data
        .pairs
        .iter()
        .map(|(&(first, second), &joined)| {
            u64::from(first) << 42 | u64::from(second) << 21 | u64::from(joined)
        })
        .collect();
    assert!(pairs.is_sorted());

    let directory = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let mut output = String::new();
    writeln!(output, "const SHIFT: u32 = {shift};").unwrap();
    writeln!(output, "const LOW: u32 = {low};").unwrap();
    writeln!(output, "const HIGH: std::ops::Range<u32> = {high:?};").unwrap();
    let kind = if narrow { "u8" } else { "u16" };
    writeln!(output, "const STAGE1: &[{kind}] = &{first:?};").unwrap();
    writeln!(output, "const STAGE2: &[u16] = &{second:?};").unwrap();
    writeln!(output, "const WORDS: &[u16] = &{words:?};").unwrap();
    writeln!(output, "const ROWS: &[u16] = &{rows:?};").unwrap();
    writeln!(output, "const POOL: &[u16] = &{pool:?};").unwrap();
    writeln!(output, "const COMPOSITION: &[u64] = &{pairs:?};").unwrap();
    std::fs::write(directory.join("normalization.rs"), output).unwrap();
}
