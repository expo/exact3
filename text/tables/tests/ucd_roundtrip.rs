use exact_text_tables::*;
use std::{
    collections::BTreeMap,
    fmt::Debug,
    fs,
    ops::RangeInclusive,
    path::{Path, PathBuf},
};

const CODE_POINTS: usize = 0x110000;

type Row<'a> = (RangeInclusive<usize>, &'a str);

fn row(line: &str) -> Option<Row<'_>> {
    let (range, fields) = line.split('#').next()?.split_once(';')?;
    let range = range.trim();
    let (start, end) = range.split_once("..").unwrap_or((range, range));
    let hex = |s| usize::from_str_radix(s, 16).unwrap();
    Some((hex(start)..=hex(end), fields.trim()))
}

fn rows(data: &str) -> impl Iterator<Item = Row<'_>> {
    data.lines().filter_map(row)
}

fn property<'a>(
    data: &'a str,
    default: &'a str,
    select: impl Fn(&'a str) -> Option<&'a str>,
) -> Vec<&'a str> {
    let mut values = vec![default; CODE_POINTS];
    // Defaults are ordered from broad to narrow. Explicit data has precedence.
    let defaults = data
        .lines()
        .filter_map(|line| row(line.strip_prefix("# @missing:")?));
    for (range, fields) in defaults.chain(rows(data)) {
        if let Some(value) = select(fields) {
            values[range].fill(value);
        }
    }
    values
}

struct Names<'a> {
    aliases: BTreeMap<&'a str, String>,
    seen: [Option<&'a str>; 256],
}

impl<'a> Names<'a> {
    fn new(data: &'a str, property: &str, long: bool) -> Self {
        let mut aliases = BTreeMap::new();
        for line in data.lines() {
            let fields: Vec<_> = line
                .split('#')
                .next()
                .unwrap()
                .split(';')
                .map(str::trim)
                .collect();
            if fields[0] != property {
                continue;
            }
            let name = fields[if long { 2 } else { 1 }].replace('_', "");
            for &alias in &fields[1..] {
                aliases.insert(alias, name.clone());
            }
        }
        Self {
            aliases,
            seen: [None; 256],
        }
    }

    fn matches(&mut self, name: &'a str, id: u8, value: impl Debug) -> bool {
        let seen = &mut self.seen[id as usize];
        if *seen == Some(name) {
            return true;
        }
        if format!("{value:?}") != self.aliases[name] {
            return false;
        }
        *seen = Some(name);
        true
    }
}

fn read(path: &Path, name: &str) -> String {
    let filename = path.join(format!("{name}.txt"));
    let data = fs::read_to_string(&filename).unwrap_or_else(|err| {
        panic!(
            "{}: {err}; set EXACT_UCD_DIR to the pinned Unicode 18.0.0 files",
            filename.display()
        );
    });
    assert!(
        data.lines().take(12).any(|line| line.contains("18.0.0")),
        "wrong Unicode version in {}",
        filename.display()
    );
    data
}

fn glyph(field: &str) -> char {
    char::from_u32(u32::from_str_radix(field.trim(), 16).unwrap()).unwrap()
}

#[derive(Clone, Copy, Debug)]
struct Properties {
    lb: LineBreakClass,
    width: EastAsianWidth,
    bidi: BidiClass,
    grapheme: GraphemeBreakClass,
    incb: IndicConjunctBreak,
    script: Script,
    extensions: &'static [Script],
    pictographic: bool,
    cn: bool,
    pi_or_pf: bool,
    mn_or_mc: bool,
    bracket: Option<(char, BidiBracketType)>,
    mirror: Option<char>,
}

impl Properties {
    fn look_up(ch: char) -> Self {
        Self {
            lb: line_break_class(ch),
            width: east_asian_width(ch),
            bidi: bidi_class(ch),
            grapheme: grapheme_break_class(ch),
            incb: indic_conjunct_break(ch),
            script: script(ch),
            extensions: script_extensions(ch),
            pictographic: is_extended_pictographic(ch),
            cn: is_unassigned_cn(ch),
            pi_or_pf: is_pi_or_pf(ch),
            mn_or_mc: is_mn_or_mc(ch),
            bracket: bidi_bracket(ch),
            mirror: bidi_mirroring_glyph(ch),
        }
    }
}

fn fits_budget(bytes: usize) -> bool {
    (1..=60_000).contains(&bytes)
}

#[test]
fn table_budget() {
    let bytes = total_table_bytes();
    assert!(fits_budget(bytes), "{bytes} table bytes");
    assert!(!fits_budget(60_001));
    println!("{bytes} table bytes");
}

#[test]
#[ignore = "hourly: requires the pinned Unicode files in EXACT_UCD_DIR"]
fn unicode_full_table_roundtrip() {
    let path = std::env::var_os("EXACT_UCD_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .expect(
            "set EXACT_UCD_DIR to the absolute path of the pinned Unicode 18.0.0 data directory",
        );

    let aliases = read(&path, "PropertyValueAliases");
    let mut lb_names = Names::new(&aliases, "lb", false);
    let mut width_names = Names::new(&aliases, "ea", false);
    let mut bidi_names = Names::new(&aliases, "bc", false);
    let mut grapheme_names = Names::new(&aliases, "GCB", true);
    let mut incb_names = Names::new(&aliases, "InCB", true);
    let mut script_names = Names::new(&aliases, "sc", true);

    let lb_data = read(&path, "LineBreak");
    let width_data = read(&path, "EastAsianWidth");
    let bidi_data = read(&path, "DerivedBidiClass");
    let grapheme_data = read(&path, "GraphemeBreakProperty");
    let core_data = read(&path, "DerivedCoreProperties");
    let emoji_data = read(&path, "emoji-data");
    let category_data = read(&path, "DerivedGeneralCategory");
    let script_data = read(&path, "Scripts");
    let lb = property(&lb_data, "XX", Some);
    let width = property(&width_data, "N", Some);
    let bidi = property(&bidi_data, "L", Some);
    let grapheme = property(&grapheme_data, "Other", Some);
    let incb = property(&core_data, "None", |fields| {
        let (name, value) = fields.split_once(';')?;
        (name.trim() == "InCB").then(|| value.trim())
    });
    let pictographic = property(&emoji_data, "", |fields| {
        (fields == "Extended_Pictographic").then_some(fields)
    });
    let category = property(&category_data, "Cn", Some);
    let scripts = property(&script_data, "Unknown", Some);

    let bracket_data = read(&path, "BidiBrackets");
    let brackets: BTreeMap<_, _> = rows(&bracket_data)
        .map(|(range, fields)| {
            assert_eq!(range.start(), range.end());
            let (pair, kind) = fields.split_once(';').unwrap();
            let kind = match kind.trim() {
                "o" => BidiBracketType::Open,
                "c" => BidiBracketType::Close,
                _ => panic!("invalid bracket type {kind}"),
            };
            (*range.start(), (glyph(pair), kind))
        })
        .collect();
    let mirror_data = read(&path, "BidiMirroring");
    let mirrors: BTreeMap<_, _> = rows(&mirror_data)
        .map(|(range, fields)| {
            assert_eq!(range.start(), range.end());
            (*range.start(), glyph(fields))
        })
        .collect();
    let extensions_data = read(&path, "ScriptExtensions");
    let extension_rows: Vec<_> = rows(&extensions_data)
        .map(|(range, fields)| (range, fields.split_whitespace().collect::<Vec<_>>()))
        .collect();
    let mut extensions: Vec<&[&str]> = vec![&[]; CODE_POINTS];
    for (range, names) in &extension_rows {
        extensions[range.clone()].fill(names);
    }

    let mut mismatch = |ch: char, actual: Properties| {
        let cp = ch as usize;
        let expected_extensions = match extensions[cp] {
            [] => &scripts[cp..=cp],
            names => names,
        };
        let scripts_match = script_names.matches(scripts[cp], actual.script as u8, actual.script);
        let extensions_match = actual.extensions.len() == expected_extensions.len()
            && expected_extensions
                .iter()
                .zip(actual.extensions)
                .all(|(&name, &value)| script_names.matches(name, value as u8, value));
        [
            (
                "Line_Break",
                lb_names.matches(lb[cp], actual.lb as u8, actual.lb),
            ),
            (
                "East_Asian_Width",
                width_names.matches(width[cp], actual.width as u8, actual.width),
            ),
            (
                "Bidi_Class",
                bidi_names.matches(bidi[cp], actual.bidi as u8, actual.bidi),
            ),
            (
                "Grapheme_Cluster_Break",
                grapheme_names.matches(grapheme[cp], actual.grapheme as u8, actual.grapheme),
            ),
            (
                "Indic_Conjunct_Break",
                incb_names.matches(incb[cp], actual.incb as u8, actual.incb),
            ),
            ("Script", scripts_match),
            ("Script_Extensions", extensions_match),
            (
                "Extended_Pictographic",
                actual.pictographic != pictographic[cp].is_empty(),
            ),
            ("General_Category=Cn", actual.cn == (category[cp] == "Cn")),
            (
                "General_Category=Pi/Pf",
                actual.pi_or_pf == matches!(category[cp], "Pi" | "Pf"),
            ),
            (
                "General_Category=Mn/Mc",
                actual.mn_or_mc == matches!(category[cp], "Mn" | "Mc"),
            ),
            (
                "Bidi_Paired_Bracket",
                actual.bracket == brackets.get(&cp).copied(),
            ),
            (
                "Bidi_Mirroring_Glyph",
                actual.mirror == mirrors.get(&cp).copied(),
            ),
        ]
        .into_iter()
        .find_map(|(name, agrees)| (!agrees).then_some(name))
    };

    let mut checked = 0;
    for cp in 0..CODE_POINTS {
        if let Some(ch) = char::from_u32(cp as u32) {
            let actual = Properties::look_up(ch);
            assert_eq!(mismatch(ch, actual), None, "U+{cp:04X}: {actual:?}");
            checked += 1;
        }
    }
    assert_eq!(checked, 1_112_064);

    // Each seed corrupts one property and passes through the full check's comparison.
    let ascii = Properties::look_up('A');
    macro_rules! reject {
        ($property:literal, $field:ident = $wrong:expr) => {
            let seeded = Properties {
                $field: $wrong,
                ..ascii
            };
            assert_eq!(mismatch('A', seeded), Some($property));
        };
    }
    reject!("Line_Break", lb = LineBreakClass::XX);
    reject!("East_Asian_Width", width = EastAsianWidth::N);
    reject!("Bidi_Class", bidi = BidiClass::R);
    reject!(
        "Grapheme_Cluster_Break",
        grapheme = GraphemeBreakClass::Extend
    );
    reject!("Indic_Conjunct_Break", incb = IndicConjunctBreak::Linker);
    reject!("Script", script = Script::Unknown);
    reject!("Script_Extensions", extensions = &[]);
    reject!("Extended_Pictographic", pictographic = true);
    reject!("General_Category=Cn", cn = true);
    reject!("General_Category=Pi/Pf", pi_or_pf = true);
    reject!("General_Category=Mn/Mc", mn_or_mc = true);
    reject!(
        "Bidi_Paired_Bracket",
        bracket = Some((')', BidiBracketType::Open))
    );
    reject!("Bidi_Mirroring_Glyph", mirror = Some('B'));
    println!("Checked all {checked} Unicode scalar values and rejected 13 seeded mismatches");
}
