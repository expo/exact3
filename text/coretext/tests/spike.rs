//! The step-5 spike on the pinned glyph corpus (LLP 1186 §5.4, §9 step 5):
//! the Core Text shaper behind the boundary gives each pinned fixture the
//! glyphs its face's tables give, and every line the engine commits through
//! it is that line's reference shaping, at 20 widths.
#![cfg(target_vendor = "apple")]
use exact_layout::*;
use exact_text::{
    items::Items,
    lines::{Line, Prepared, Settings},
    shaping::{hidden, joining_run},
};
use exact_text_coretext::{
    ffi::{sys::*, CfString},
    CoreTextShaper,
};
use std::ops::Range;

const CORPUS: &str = include_str!("corpus/glyphs.tsv");

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFDataGetLength(data: CFTypeRef) -> CFIndex;
    fn CFDataGetBytePtr(data: CFTypeRef) -> *const u8;
}

/// An owned `CFData`: a face's table.
struct Data(CFTypeRef);
impl Data {
    /// # Safety
    /// `data` is null or one owned reference to a data object.
    unsafe fn own(data: CFTypeRef) -> Option<Self> {
        (!data.is_null()).then(|| Self(data))
    }
    fn bytes(&self) -> &[u8] {
        // SAFETY: the handle is a live data object, whose bytes stay where
        // they are and as many as its length while it lives.
        unsafe {
            std::slice::from_raw_parts(CFDataGetBytePtr(self.0), CFDataGetLength(self.0) as usize)
        }
    }
}
impl Drop for Data {
    fn drop(&mut self) {
        // SAFETY: the handle holds one reference, and gives it back once.
        unsafe { CFRelease(self.0) }
    }
}
#[link(name = "CoreText", kind = "framework")]
extern "C" {
    fn CTFontCopyNameForGlyph(font: CFTypeRef, glyph: CGGlyph) -> CFTypeRef;
    fn CTFontCopyTable(font: CFTypeRef, table: u32, options: u32) -> CFTypeRef;
    fn CTFontGetGlyphsForCharacters(
        font: CFTypeRef,
        characters: *const u16,
        glyphs: *mut CGGlyph,
        count: CFIndex,
    ) -> bool;
}

/// The rows of one kind, as their tab-separated fields after the kind.
fn rows(kind: &str) -> Vec<Vec<&'static str>> {
    CORPUS
        .lines()
        .filter(|line| !line.starts_with('#') && !line.is_empty())
        .map(|line| line.split('\t').collect::<Vec<_>>())
        .filter(|fields| fields[0] == kind)
        .map(|fields| fields[1..].to_vec())
        .collect()
}

fn face(shaper: &mut CoreTextShaper, name: &str) -> FontId {
    if name == "system" {
        return FontId(0);
    }
    shaper
        .fonts
        .named(name)
        .unwrap_or_else(|| panic!("the host has no face {name}; the corpus pins it"))
}

/// A digest of the tables that decide a face's glyphs and advances.
fn digest(shaper: &mut CoreTextShaper, font: FontId) -> u64 {
    let font = shaper.fonts.font(font);
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    let mut feed = |bytes: &[u8]| {
        for &byte in bytes {
            hash = (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
        }
    };
    for tag in [
        b"cmap", b"GSUB", b"GPOS", b"GDEF", b"morx", b"kerx", b"kern", b"hmtx", b"post",
    ] {
        let tag_number = u32::from_be_bytes(*tag);
        // SAFETY: the font lives through the call, and the table is an
        // owned data object or null.
        let table = unsafe { Data::own(CTFontCopyTable(font.as_ptr(), tag_number, 0)) };
        if let Some(table) = table {
            let bytes = table.bytes();
            feed(tag);
            feed(&(bytes.len() as u64).to_le_bytes());
            feed(bytes);
        }
    }
    hash
}

fn shape(shaper: &mut dyn Shaper, text: &str, font: FontId, level: u8) -> ShapedRun {
    let request = |font| ShapeRequest {
        shared: None,
        paragraph: text,
        target: 0..text.len(),
        context: 0..text.len(),
        font,
        features: FeatureSetId(0),
        level: BidiLevel(level),
        script: Script(0),
        lang: Lang(0),
    };
    let reply = shaper.shape(&request(font));
    if reply.font == font {
        reply
    } else {
        shaper.shape(&request(reply.font))
    }
}

fn glyph_name(shaper: &mut CoreTextShaper, font: FontId, glyph: u32) -> String {
    let font = shaper.fonts.font(font);
    // SAFETY: the font lives through the call, and the name is an owned
    // string or null.
    unsafe { CfString::own(CTFontCopyNameForGlyph(font.as_ptr(), glyph as u16)) }
        .map(|name| name.text())
        .unwrap_or_default()
}

/// The glyph the face's character map gives a scalar of the Basic
/// Multilingual Plane.
fn mapped(shaper: &mut CoreTextShaper, font: FontId, ch: char) -> u32 {
    let (unit, mut glyph) = (ch as u16, 0u16);
    let font = shaper.fonts.font(font);
    // SAFETY: the font lives through the call, which reads one character
    // and writes one glyph, the count passed.
    assert!(unsafe { CTFontGetGlyphsForCharacters(font.as_ptr(), &unit, &mut glyph, 1) });
    glyph.into()
}

/// A fixture's glyphs as the corpus writes them: ids, then names.
fn observe(shaper: &mut CoreTextShaper, fixture: &[&str]) -> (String, String) {
    let [_, name, level, operation, text] = fixture[..5] else {
        panic!("a fixture has an id, a face, a level, an operation and a text")
    };
    let font = face(shaper, name);
    let level = level.parse().unwrap();
    let mut glyphs: Vec<(u32, FontId)> = vec![];
    let mut take = |shaper: &mut CoreTextShaper, part: &str| {
        let run = shape(shaper, part, font, level);
        glyphs.extend(run.glyphs.iter().map(|g| (g.id, run.font)));
    };
    match operation.split_once(':') {
        // The two lines a cut at this byte makes, each shaped alone.
        Some(("cut", at)) => {
            let at: usize = at.parse().unwrap();
            take(shaper, &text[..at]);
            take(shaper, &text[at..]);
        }
        _ => take(shaper, text),
    }
    let ids: Vec<_> = glyphs.iter().map(|g| g.0.to_string()).collect();
    let names: Vec<_> = glyphs
        .iter()
        .map(|&(id, font)| glyph_name(shaper, font, id))
        .collect();
    (ids.join(" "), names.join(" "))
}

/// How a face row differs from the host's face, with the row that would pin it.
fn face_differs(shaper: &mut CoreTextShaper, row: &[&str]) -> Option<String> {
    let font = face(shaper, row[0]);
    let found = format!("{:016x}", digest(shaper, font));
    (found != row[1]).then(|| {
        format!(
            "the host's {0} is not the pinned face; fix: check every fixture against this \
             host, then pin it as `face\t{0}\t{found}`",
            row[0]
        )
    })
}

/// How a fixture row differs from what the shaper gives, with the row that
/// would pin it.
fn fixture_differs(shaper: &mut CoreTextShaper, row: &[&str]) -> Option<String> {
    let (ids, names) = observe(shaper, row);
    (ids != row[5] || names != row[6]).then(|| {
        format!(
            "fixture {} is not its pin; this host gives `{ids}\t{names}`",
            row[0]
        )
    })
}

#[test]
fn each_face_is_the_pinned_face() {
    let mut shaper = CoreTextShaper::default();
    let rows = rows("face");
    assert_eq!(rows.len(), 8);
    for row in rows {
        assert_eq!(face_differs(&mut shaper, &row), None);
    }
}

#[test]
fn each_fixture_is_its_pinned_glyphs_and_its_faces_tables_give_them() {
    let mut shaper = CoreTextShaper::default();
    let rows = rows("fixture");
    assert_eq!(rows.len(), 14);
    for row in rows {
        assert_eq!(fixture_differs(&mut shaper, &row), None);
    }
    // The cut ligature: whole, the ligature its face names `fi`; cut, the
    // two glyphs the character map gives.
    let helvetica = face(&mut shaper, "HelveticaNeue");
    let whole = shape(&mut shaper, "fi", helvetica, 0);
    assert_eq!(whole.glyphs.len(), 1);
    assert_eq!(glyph_name(&mut shaper, helvetica, whole.glyphs[0].id), "fi");
    for ch in ['f', 'i'] {
        let alone = shape(&mut shaper, ch.encode_utf8(&mut [0; 4]), helvetica, 0);
        assert_eq!(alone.glyphs[0].id, mapped(&mut shaper, helvetica, ch));
        assert_ne!(alone.glyphs[0].id, whole.glyphs[0].id);
    }
    // The equal-advance substitution: a letter's joining form changes with
    // its neighbour and its advance does not, so only glyph ids tell a line
    // cut from its paragraph from the line shaped.
    let geeza = face(&mut shaper, "GeezaPro");
    let joined = shape(&mut shaper, "بيت", geeza, 1);
    let cut = shape(&mut shaper, "يت", geeza, 1);
    let (medial, initial) = (&joined.glyphs[1], &cut.glyphs[1]);
    assert_eq!((medial.cluster, initial.cluster), (2, 0));
    assert_ne!(medial.id, initial.id);
    assert_eq!(medial.advance.to_bits(), initial.advance.to_bits());
}

/// What step 5 asks of the platform's shaper, as the boundary states it.
#[test]
fn core_text_shapes_a_range_in_context_and_only_the_whole_run_keeps_joining() {
    let mut shaper = CoreTextShaper::default();
    assert_eq!(
        shaper.capabilities(),
        ShaperCapabilities {
            range_in_context: true,
            unsafe_to_break: true,
            unsafe_to_concat: true,
        }
    );
    let ids = |run: &ShapedRun, range: Range<u32>| -> Vec<u32> {
        let inside = run.glyphs.iter().filter(|g| range.contains(&g.cluster));
        inside.map(|g| g.id).collect()
    };
    // A range of a joined word, with the word as context, has the word's
    // glyphs; with itself as context it has the glyphs of a word of its own.
    let geeza = face(&mut shaper, "GeezaPro");
    let text = "بيتبيت";
    let whole = shape(&mut shaper, text, geeza, 1);
    let request = |context: Range<usize>| ShapeRequest {
        shared: None,
        paragraph: text,
        target: 2..6,
        context,
        font: geeza,
        features: FeatureSetId(0),
        level: BidiLevel(1),
        script: Script(0),
        lang: Lang(0),
    };
    let in_context = shaper.shape(&request(0..text.len()));
    let alone = shaper.shape(&request(2..6));
    assert_eq!(ids(&in_context, 0..12), ids(&whole, 2..6));
    assert_ne!(ids(&alone, 0..12), ids(&whole, 2..6));
    // An emergency break inside a joining run. A virtual joiner at the cut
    // reproduces the whole run's glyphs in a face whose forms depend only on
    // joining, and not in Nastaliq, whose forms depend on the letters after;
    // the whole run shaped once reproduces them in both by construction.
    for (name, word, joiner_reproduces) in [
        ("GeezaPro", "بيت", true),
        ("NotoNastaliqUrdu", "بیت", false),
    ] {
        let font = face(&mut shaper, name);
        let whole = shape(&mut shaper, word, font, 1);
        let first = shape(&mut shaper, &format!("{}\u{200d}", &word[..2]), font, 1);
        assert_eq!(
            ids(&first, 0..2) == ids(&whole, 0..2),
            joiner_reproduces,
            "{name}"
        );
    }
}

struct Paragraph {
    id: &'static str,
    items: Items,
    styles: [TextStyle; 1],
    direction: Direction,
}

fn paragraphs(shaper: &mut CoreTextShaper) -> Vec<Paragraph> {
    rows("paragraph")
        .into_iter()
        .map(|row| {
            let style = TextStyle {
                font: FontStyle {
                    font: face(shaper, row[1]),
                    ..Default::default()
                },
                // A width narrower than a word cuts inside it.
                overflow_wrap: OverflowWrap::Anywhere,
                ..Default::default()
            };
            Paragraph {
                id: row[0],
                items: Items::plain(row[3]),
                styles: [style],
                direction: if row[2] == "rtl" {
                    Direction::Rtl
                } else {
                    Direction::Ltr
                },
            }
        })
        .collect()
}

/// The reference shaping of the part `sub` of a run on a line (LLP 1186
/// §5.4): the part shaped alone, or, where the cut is inside a joining word,
/// the run shaped once and its glyphs taken by cluster. Hidden characters
/// have no glyph and a taken soft hyphen shows a hyphen.
fn reference(
    shaper: &mut CoreTextShaper,
    p: &Prepared,
    run: &exact_text::itemize::Run,
    sub: Range<usize>,
    hyphen: bool,
) -> (Vec<Glyph>, FontId) {
    let text = &p.flow.text;
    let joined = |at: usize| {
        joining_run(run)
            && at > run.bytes.start
            && at < run.bytes.end
            && !text[..at].ends_with(|c: char| c.is_whitespace() || c == '\u{ad}')
            && !text[at..].starts_with(char::is_whitespace)
    };
    let from = if joined(sub.start) {
        run.bytes.start
    } else {
        sub.start
    };
    let to = if joined(sub.end) {
        run.bytes.end
    } else {
        sub.end
    };
    let (mut own, mut map) = (String::new(), vec![]);
    for (i, ch) in text[from..to].char_indices() {
        let at = from + i;
        let shown = if hyphen && ch == '\u{ad}' && at + ch.len_utf8() == sub.end {
            '‐'
        } else if hidden(ch) {
            continue;
        } else {
            ch
        };
        map.extend(std::iter::repeat_n(at, shown.len_utf8()));
        own.push(shown);
    }
    let reply = shape(shaper, &own, run.font, run.level.0);
    let inside = reply.glyphs.iter().filter_map(|glyph| {
        let at = map[glyph.cluster as usize];
        sub.contains(&at).then(|| Glyph {
            cluster: at as u32,
            ..glyph.clone()
        })
    });
    (inside.collect(), reply.font)
}

/// A shaper under the check, and the Core Text shaper whose catalogue its
/// font ids name, which shapes the references.
trait Subject: Shaper {
    fn core(&mut self) -> &mut CoreTextShaper;
}
impl Subject for CoreTextShaper {
    fn core(&mut self) -> &mut CoreTextShaper {
        self
    }
}
impl Subject for CallsEveryBoundarySafe {
    fn core(&mut self) -> &mut CoreTextShaper {
        &mut self.0
    }
}

/// The lines of `paragraph` at `width` through `shaper`, and each run part
/// whose glyphs are not its reference shaping.
fn unequal_lines<S: Subject>(
    shaper: &mut S,
    paragraph: &Paragraph,
    width: f64,
) -> (Vec<Line>, Vec<String>) {
    let settings = Settings {
        width: LayoutUnit::from_f64(width, Rounding::Trunc).unwrap(),
        direction: paragraph.direction,
        ..Default::default()
    };
    let p = Prepared::new(&paragraph.items, &paragraph.styles, settings, shaper).unwrap();
    let lines = p.layout(shaper, None);
    let mut unequal = vec![];
    for line in &lines {
        let text = &p.flow.text[line.bytes.clone()];
        let ink = line.bytes.start + text.trim_end_matches([' ', '\u{2028}']).len();
        let hyphen = text.ends_with('\u{ad}') && line.bytes.end < p.flow.text.len();
        for cached in &p.runs {
            let run = &cached.run;
            let sub = run.bytes.start.max(line.bytes.start)..run.bytes.end.min(ink);
            if sub.is_empty() {
                continue;
            }
            let (expected, font) = reference(shaper.core(), &p, run, sub.clone(), hyphen);
            let found: Vec<_> = line
                .glyphs
                .iter()
                .filter(|g| sub.contains(&(g.glyph.cluster as usize)))
                .collect();
            let equal = found.len() == expected.len()
                && found.iter().zip(&expected).all(|(found, expected)| {
                    let (a, b) = (&found.glyph, expected);
                    found.font == font
                        && a.id == b.id
                        && a.cluster == b.cluster
                        && a.advance.to_bits() == b.advance.to_bits()
                        && a.x_offset.to_bits() == b.x_offset.to_bits()
                        && a.y_offset.to_bits() == b.y_offset.to_bits()
                });
            if !equal {
                unequal.push(format!(
                    "{} at {width}: bytes {sub:?} {:?}\n  line      {:?}\n  reference {:?}",
                    paragraph.id,
                    &p.flow.text[sub.clone()],
                    found
                        .iter()
                        .map(|g| (g.glyph.id, g.glyph.cluster, g.glyph.advance))
                        .collect::<Vec<_>>(),
                    expected
                        .iter()
                        .map(|g| (g.id, g.cluster, g.advance))
                        .collect::<Vec<_>>(),
                ));
            }
        }
    }
    (lines, unequal)
}

/// Twenty widths from two ems to the paragraph on one line.
fn widths(shaper: &mut CoreTextShaper, paragraph: &Paragraph) -> Vec<f64> {
    let p = Prepared::new(
        &paragraph.items,
        &paragraph.styles,
        Settings::default(),
        shaper,
    )
    .unwrap();
    let widest = p.max_content_width(shaper).to_f64();
    (0..20)
        .map(|i| 32. + (widest - 32.) * f64::from(i) / 19.)
        .collect()
}

#[test]
fn every_committed_line_is_its_reference_shaping_at_twenty_widths() {
    let mut shaper = CoreTextShaper::default();
    let (mut lines, mut cut_words) = (0, 0);
    let paragraphs = paragraphs(&mut shaper);
    assert!(paragraphs.len() >= 9);
    for paragraph in &paragraphs {
        for width in widths(&mut shaper, paragraph) {
            let (laid, unequal) = unequal_lines(&mut shaper, paragraph, width);
            assert!(unequal.is_empty(), "{}", unequal.join("\n"));
            let text = paragraph.items.text();
            cut_words += laid
                .iter()
                .filter(|l| {
                    l.bytes.end < text.len() && !text[..l.bytes.end].ends_with(char::is_whitespace)
                })
                .count();
            lines += laid.len();
        }
    }
    // The widths reach lines that end inside a word, where a ligature, a
    // kerned pair or a joined letter is cut.
    assert!(
        lines >= 800 && cut_words >= 150,
        "{lines} lines, {cut_words}"
    );
}

/// Seed: a shaper that calls every cluster boundary safe to break and to
/// concatenate, as Core Text cannot say. The engine then takes a line from
/// the paragraph's glyphs, and the check finds the lines that differ.
struct CallsEveryBoundarySafe(CoreTextShaper);
impl Shaper for CallsEveryBoundarySafe {
    fn shape(&mut self, request: &ShapeRequest<'_>) -> ShapedRun {
        let mut run = self.0.shape(request);
        let safe = vec![false; request.target.len() + 1];
        run.unsafe_to_break = Some(safe.clone());
        run.unsafe_to_concat = Some(safe);
        run
    }
    fn metrics(&mut self, font: FontId) -> FontMetrics {
        self.0.metrics(font)
    }
    fn fallback(
        &mut self,
        text: &str,
        style: &FontStyle,
        lang: Lang,
    ) -> Vec<(Range<usize>, FontId)> {
        self.0.fallback(text, style, lang)
    }
    fn word_boundaries(&mut self, text: &str, lang: Lang) -> Option<Segmentation> {
        self.0.word_boundaries(text, lang)
    }
    fn capabilities(&self) -> ShaperCapabilities {
        ShaperCapabilities {
            range_in_context: true,
            unsafe_to_break: true,
            unsafe_to_concat: true,
        }
    }
}

#[test]
fn seeded_a_line_taken_from_the_paragraphs_glyphs_is_refused() {
    let mut seeded = CallsEveryBoundarySafe(CoreTextShaper::default());
    let mut refused = vec![];
    for paragraph in &paragraphs(&mut seeded.0) {
        for width in widths(&mut seeded.0, paragraph) {
            let (_, unequal) = unequal_lines(&mut seeded, paragraph, width);
            if !unequal.is_empty() {
                refused.push(paragraph.id);
            }
        }
    }
    // A kerned pair cut apart, and a digit's colon cut from its digit.
    assert!(refused.contains(&"latin-kerning"), "{refused:?}");
    assert!(refused.contains(&"latin-alternates"), "{refused:?}");
}

#[test]
fn seeded_a_changed_pin_is_refused() {
    let mut shaper = CoreTextShaper::default();
    // One glyph of the cut ligature pinned as the ligature's.
    let mut fixture = rows("fixture").remove(1);
    assert_eq!(fixture[0], "fi-cut");
    assert_eq!(fixture_differs(&mut shaper, &fixture), None);
    fixture[5] = "196 80";
    let refusal = fixture_differs(&mut shaper, &fixture).expect("a refusal");
    assert!(
        refusal.contains("fi-cut") && refusal.contains("77 80"),
        "{refusal}"
    );
    // A face pinned by another face's tables.
    let rows = rows("face");
    let mut face = rows[1].clone();
    face[1] = rows[2][1];
    let refusal = face_differs(&mut shaper, &face).expect("a refusal");
    assert!(refusal.contains(rows[1][1]), "{refusal}");
}

/// Prints the corpus rows this host gives, for a maintainer pinning a new
/// host: `cargo test -p exact-text-coretext --test spike observed -- --ignored --nocapture`.
#[test]
#[ignore = "prints the rows a host gives; it asserts nothing"]
fn observed() {
    let mut shaper = CoreTextShaper::default();
    for row in rows("face") {
        let font = face(&mut shaper, row[0]);
        println!("face\t{}\t{:016x}", row[0], digest(&mut shaper, font));
    }
    for fixture in rows("fixture") {
        let (ids, names) = observe(&mut shaper, &fixture);
        println!("fixture\t{}\t{ids}\t{names}", fixture[..5].join("\t"));
    }
}
