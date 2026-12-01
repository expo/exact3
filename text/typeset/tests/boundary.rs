//! The boundary's own law (LLP 1186 §5.7), on the engine as the breaker and
//! on breakers seeded to break it.
use exact_layout::*;
use exact_text::{
    items::{Flow, Items},
    lines::{Exclusions, Line, Settings},
    whitespace,
};
use exact_text_typeset::*;

fn settings(width: f64) -> Settings {
    Settings {
        width: LayoutUnit::from_f64(width, Rounding::Trunc).unwrap(),
        ..Default::default()
    }
}

fn lawful(lines: &[Line], items: &Items, styles: &[TextStyle]) -> Result<(), String> {
    let flow = whitespace::phase_one(items, styles);
    law(lines, &flow, styles, Direction::Ltr)
}

/// The engine's lines of `text` in one style, and the flow they are broken
/// from.
fn broken(text: &str, style: &TextStyle, width: f64, direction: Direction) -> (Vec<Line>, Flow) {
    let (items, styles) = (Items::plain(text), [style.clone()]);
    let settings = Settings {
        direction,
        ..settings(width)
    };
    let mut engine = EngineTypesetter::new(DeterministicShaper::default());
    let all = lines(&mut engine, &items, &styles, &settings, None).unwrap();
    (all, whitespace::phase_one(&items, &styles))
}

const TEXT: &str = "one two  three\nfour five six seven";

#[test]
fn the_engines_lines_keep_the_law_and_a_caller_may_stop() {
    let styles = [TextStyle {
        white_space: WhiteSpace::PreLine,
        ..Default::default()
    }];
    let items = Items::plain(TEXT);
    let mut engine = EngineTypesetter::new(DeterministicShaper::default());
    for width in [16., 48., 96., 400.] {
        let all = lines(&mut engine, &items, &styles, &settings(width), None).unwrap();
        assert_eq!(lawful(&all, &items, &styles), Ok(()));
        // A reader with a line limit reads the same first lines and no more,
        // and a paragraph it keeps lays out again under another offer as a
        // new paragraph would.
        let mut paragraph = engine.paragraph(&items, &styles, &settings(width)).unwrap();
        let first = paragraph.next_line(None).unwrap();
        assert_eq!(first.as_ref(), all.first());
        paragraph.rewind(&settings(width + 32.));
        let again = rest(paragraph.as_mut(), None).unwrap();
        let fresh = lines(&mut engine, &items, &styles, &settings(width + 32.), None).unwrap();
        assert_eq!(again, fresh);
    }
    let none = lines(
        &mut engine,
        &Items::plain(""),
        &styles,
        &settings(48.),
        None,
    )
    .unwrap();
    assert_eq!(lawful(&none, &Items::plain(""), &styles), Ok(()));
}

#[test]
fn the_paragraph_keeps_its_computed_indent_on_rewind_and_names_a_refused_style() {
    let items = Items::plain("one two");
    let mut style = TextStyle::default();
    style.properties_mut().indent.amount = LengthValue::Percent(0.25);
    let mut engine = EngineTypesetter::new(DeterministicShaper::default());
    let mut paragraph = engine
        .paragraph(&items, std::slice::from_ref(&style), &settings(80.))
        .unwrap();
    for width in [80., 160.] {
        paragraph.rewind(&settings(width));
        let line = paragraph.next_line(None).unwrap().unwrap();
        assert_eq!(line.origin.to_f64(), width / 4.);
    }
    style.properties_mut().transform.case = TextCase::Uppercase;
    assert_eq!(
        lines(&mut engine, &items, &[style], &settings(80.), None),
        Err(Refusal("text-transform"))
    );
}

/// A breaker that changes each line the engine breaks.
struct Seeded(fn(usize, &mut Line), EngineTypesetter<DeterministicShaper>);
struct SeededLines(fn(usize, &mut Line), Box<dyn ParagraphLines>, usize);
impl Typesetter for Seeded {
    fn paragraph(
        &mut self,
        items: &Items,
        styles: &[TextStyle],
        settings: &Settings,
    ) -> Result<Box<dyn ParagraphLines>, Refusal> {
        let lines = self.1.paragraph(items, styles, settings)?;
        Ok(Box::new(SeededLines(self.0, lines, 0)))
    }
}
impl ParagraphLines for SeededLines {
    fn next_line(&mut self, exclusions: Option<&Exclusions<'_>>) -> Result<Option<Line>, Refusal> {
        let mut line = self.1.next_line(exclusions)?;
        if let Some(line) = &mut line {
            (self.0)(self.2, line);
            self.2 += 1;
        }
        Ok(line)
    }
    fn rewind(&mut self, settings: &Settings) {
        self.1.rewind(settings);
        self.2 = 0;
    }
}

fn seeded(seed: fn(usize, &mut Line)) -> Result<(), String> {
    let styles = [TextStyle::default()];
    let items = Items::plain(TEXT);
    let mut breaker = Seeded(seed, EngineTypesetter::new(DeterministicShaper::default()));
    let all = lines(&mut breaker, &items, &styles, &settings(96.), None).unwrap();
    assert!(all.len() > 2);
    lawful(&all, &items, &styles)
}

#[test]
fn seeded_malformed_lines_are_refused() {
    assert_eq!(seeded(|_, _| ()), Ok(()));
    // A line that ends one cluster early leaves the cluster in no line.
    let gap = seeded(|i, line| line.bytes.end -= usize::from(i == 0)).unwrap_err();
    assert!(gap.starts_with("line 0 has source"), "{gap}");
    // A line that begins before the line above ends holds a cluster twice.
    let overlap = seeded(|i, line| line.bytes.start -= usize::from(i == 1)).unwrap_err();
    assert!(overlap.starts_with("line 1 holds bytes"), "{overlap}");
    // The last line stops short of the paragraph, glyph and all.
    let short = seeded(|_, line| {
        if line.bytes.end == 33 {
            (line.bytes.end, line.source.end) = (32, line.source.end - 1);
            line.glyphs.pop();
        }
    })
    .unwrap_err();
    assert!(short.contains("the lines end at byte 32 of 33"), "{short}");
    // A glyph that maps to source outside its line.
    let source = seeded(|i, line| {
        if i == 1 {
            line.glyphs[0].source = 0..1
        }
    })
    .unwrap_err();
    assert!(source.contains("maps a glyph to source"), "{source}");
    // A glyph of a byte its line does not hold.
    let cluster = seeded(|i, line| {
        if i == 0 {
            line.glyphs[0].glyph.cluster = line.bytes.end as u32
        }
    })
    .unwrap_err();
    assert!(cluster.contains("holds a glyph of byte"), "{cluster}");
    // A line called forced that no hard break ends.
    let forced = seeded(|i, line| line.forced ^= i == 0).unwrap_err();
    assert!(forced.starts_with("line 0 is forced: true"), "{forced}");
    // A glyph left out, a glyph written twice, a glyph whose source runs
    // into the next glyph's, and two glyphs in each other's places.
    let dropped = seeded(|i, line| {
        if i == 0 {
            line.glyphs.remove(1);
        }
    })
    .unwrap_err();
    assert!(
        dropped.starts_with("line 0 has no glyph for 'n' at 1"),
        "{dropped}"
    );
    let twice = seeded(|i, line| {
        if i == 0 {
            line.glyphs.insert(1, line.glyphs[0].clone());
        }
    })
    .unwrap_err();
    assert!(
        twice.starts_with("line 0 sets a glyph of byte 0 at 0"),
        "{twice}"
    );
    let run_on = seeded(|i, line| line.glyphs[0].source.end += usize::from(i == 0)).unwrap_err();
    assert!(
        run_on.starts_with("line 0 has clusters out of visual order"),
        "{run_on}"
    );
    let swapped = seeded(|i, line| {
        if i == 0 {
            let (a, b) = (line.glyphs[0].source.clone(), line.glyphs[1].source.clone());
            (line.glyphs[0].source, line.glyphs[1].source) = (b, a);
        }
    })
    .unwrap_err();
    assert!(
        swapped.starts_with("line 0 maps the glyph of byte 0 to source 1..2"),
        "{swapped}"
    );
}

/// A tab and a hard break are items of their own: the engine's record gives
/// neither to a glyph, and a record that does is refused.
#[test]
fn seeded_a_tab_in_a_letters_source_is_refused() {
    let styles = [TextStyle {
        white_space: WhiteSpace::Pre,
        ..Default::default()
    }];
    let items = Items::plain("a\tb\n  c");
    let mut engine = EngineTypesetter::new(DeterministicShaper::default());
    let mut all = lines(&mut engine, &items, &styles, &settings(400.), None).unwrap();
    assert_eq!(lawful(&all, &items, &styles), Ok(()));
    assert!(all[0].forced && all[1].glyphs[0].source == (4..5));
    for offset in [true, false] {
        let mut shifted = all.clone();
        let tab = &mut shifted[0].text_ranges[0].range;
        if offset {
            tab.position.x = tab.position.x + LayoutUnit::from_raw(64);
        } else {
            tab.width = tab.width - LayoutUnit::from_raw(64);
        }
        let refusal = lawful(&shifted, &items, &styles).unwrap_err();
        assert!(refusal.contains("tab interval"), "{refusal}");
    }
    assert_eq!(all[0].glyphs[0].source, 0..1);
    all[0].glyphs[0].source = 0..2;
    let tab = lawful(&all, &items, &styles).unwrap_err();
    assert!(
        tab.contains("has a glyph whose source holds '\\t'"),
        "{tab}"
    );
    all[0].glyphs[0].source = 0..1;
    all[0].glyphs[1].source = 2..4;
    let hard = lawful(&all, &items, &styles).unwrap_err();
    assert!(
        hard.contains("has a glyph whose source holds '\\n'"),
        "{hard}"
    );
}

/// Seed: two glyphs of a right-to-left run with each other's source, each
/// keeping its cluster, so that a hit on one letter selects another. The
/// ranges are the line's own and overlap nothing; each glyph is refused by
/// its own cell. On a right-to-left line and on a mixed one.
#[test]
fn seeded_two_glyphs_with_each_others_source_are_refused() {
    for (text, direction, first) in [("אבג", Direction::Rtl, 0), ("ab אבג cd", Direction::Ltr, 3)]
    {
        let styles = [TextStyle::default()];
        let (mut all, flow) = broken(text, &styles[0], 400., direction);
        assert_eq!(law(&all, &flow, &styles, direction), Ok(()));
        let glyphs = &mut all[0].glyphs;
        assert!(glyphs[first].glyph.cluster > glyphs[first + 1].glyph.cluster);
        let (a, b) = (
            glyphs[first].source.clone(),
            glyphs[first + 1].source.clone(),
        );
        (glyphs[first].source, glyphs[first + 1].source) = (b, a);
        let swapped = law(&all, &flow, &styles, direction).unwrap_err();
        assert!(
            swapped.contains("not begin where its cluster's cell does"),
            "{swapped}"
        );
    }
}

/// Seed: `"éa"`, `word-break: break-all`, 1 px: the boundary between the two
/// lines moved from byte 2 into the accented letter, with the glyphs and
/// sources as they were. A reader that slices the text there fails.
#[test]
fn seeded_a_line_that_ends_inside_a_character_is_refused() {
    let styles = [TextStyle {
        word_break: WordBreak::BreakAll,
        ..Default::default()
    }];
    let (mut all, flow) = broken("éa", &styles[0], 1., Direction::Ltr);
    assert_eq!(law(&all, &flow, &styles, Direction::Ltr), Ok(()));
    assert_eq!((all[0].bytes.clone(), all[1].bytes.clone()), (0..2, 2..3));
    (all[0].bytes.end, all[1].bytes.start) = (1, 1);
    let inside = law(&all, &flow, &styles, Direction::Ltr).unwrap_err();
    assert!(inside.contains("inside a character"), "{inside}");
    // So is a glyph of a byte inside the paragraph's last character, which
    // names no cell.
    let (mut all, flow) = broken("aé", &styles[0], 400., Direction::Ltr);
    all[0].glyphs[1].glyph.cluster += 1;
    let inside = law(&all, &flow, &styles, Direction::Ltr).unwrap_err();
    assert!(inside.contains("maps the glyph of byte 2"), "{inside}");
}

/// `" a"`, 400 px. Under `white-space: normal` the space that begins the
/// line is removed: the engine's record holds `a` alone, with source `1..2`,
/// and keeps the law. Under `pre-wrap` the space is indentation and has its
/// glyph. Each record is refused under the other's style.
#[test]
fn a_space_that_begins_a_line_is_removed_or_kept_by_its_style() {
    let items = Items::plain(" a");
    let normal = [TextStyle::default()];
    let kept = [TextStyle {
        white_space: WhiteSpace::PreWrap,
        ..Default::default()
    }];
    let sources = |lines: &[Line]| -> Vec<_> {
        let glyphs = lines[0].glyphs.iter();
        glyphs.map(|g| g.source.clone()).collect()
    };
    let (removed, _) = broken(" a", &normal[0], 400., Direction::Ltr);
    assert_eq!(sources(&removed), [1..2]);
    assert_eq!(lawful(&removed, &items, &normal), Ok(()));
    let (indented, _) = broken(" a", &kept[0], 400., Direction::Ltr);
    assert_eq!(sources(&indented), [0..1, 1..2]);
    assert_eq!(lawful(&indented, &items, &kept), Ok(()));
    let drawn = lawful(&indented, &items, &normal).unwrap_err();
    assert!(
        drawn.contains("has a glyph whose source holds ' ' at 0"),
        "{drawn}"
    );
    let missing = lawful(&removed, &items, &kept).unwrap_err();
    assert!(missing.contains("has no glyph for ' ' at 0"), "{missing}");
}

#[test]
fn the_discretionary_glyph_follows_the_broken_text_item() {
    for mode in [
        WhiteSpace::Normal,
        WhiteSpace::PreWrap,
        WhiteSpace::BreakSpaces,
    ] {
        let style = TextStyle {
            white_space: mode,
            ..Default::default()
        };
        let styles = [style.clone(), style];
        for width in [32., 48., 96.] {
            for (before, after) in [
                ("ab\u{ad} cd", ""),
                ("ab\u{ad}", " cd"),
                ("ab\u{ad} ", "cd"),
            ] {
                let mut items = Items::plain(before);
                items.push_text(after, before.len(), 1);
                let mut writer = EngineTypesetter::new(DeterministicShaper { em: 16. });
                let all = lines(&mut writer, &items, &styles, &settings(width), None).unwrap();
                let expected = width < 80.
                    && mode != WhiteSpace::BreakSpaces
                    && (after.is_empty()
                        || mode == WhiteSpace::PreWrap && after.starts_with(' ') && width < 48.);
                let glyph = all[0].glyphs.iter().find(|g| g.source.start == 2);
                assert_eq!(
                    glyph.map(|g| (g.glyph.id, g.source.clone())),
                    expected.then_some((0x2010, 2..4)),
                    "{before:?} {after:?} {mode:?} at {width}"
                );
                assert_eq!(lawful(&all, &items, &styles), Ok(()));
                if expected {
                    let mut missing = all.clone();
                    missing[0].glyphs.retain(|g| g.source.start != 2);
                    assert!(lawful(&missing, &items, &styles).is_err());
                    let mut overlap = all.clone();
                    overlap[0]
                        .glyphs
                        .iter_mut()
                        .find(|g| g.source.start == 1)
                        .unwrap()
                        .source
                        .end = 4;
                    assert!(lawful(&overlap, &items, &styles).is_err());
                } else {
                    let mut visible = all.clone();
                    let mut extra = visible[0].glyphs[0].clone();
                    extra.glyph.cluster = 2;
                    extra.source = 2..4;
                    visible[0].glyphs.push(extra);
                    assert!(lawful(&visible, &items, &styles)
                        .unwrap_err()
                        .contains("outside a discretionary break"));
                }
            }
        }
    }
}

#[test]
fn glyphless_source_ranges_are_complete_and_do_not_paint() {
    let style = TextStyle {
        white_space: WhiteSpace::Pre,
        ..Default::default()
    };
    let text = "a\tb\r\n\u{200e}x\u{200f}\u{61c}";
    let (all, flow) = broken(text, &style, 400., Direction::Ltr);
    let check = |lines: &[Line]| law(lines, &flow, std::slice::from_ref(&style), Direction::Ltr);
    assert_eq!(check(&all), Ok(()));
    let mut ranges: Vec<_> = all
        .iter()
        .flat_map(|l| {
            l.text_ranges
                .iter()
                .map(|item| &item.range)
                .map(|r| (r.character, r.source.clone(), r.width.raw()))
        })
        .collect();
    ranges.sort_by_key(|r| r.1.start);
    assert_eq!(
        ranges.iter().map(|(c, _, _)| *c).collect::<String>(),
        "\t\n\u{200e}\u{200f}\u{61c}"
    );
    assert_eq!(ranges[1].1, 3..5);
    assert_eq!(ranges[0].2, 112 * 64);
    assert!(ranges[1..].iter().all(|r| r.2 == 0));
    for n in 0..6 {
        let mut bad = all.clone();
        let ranges = &mut bad[0].text_ranges;
        let at = ranges[0].byte;
        match n {
            0 => ranges.clear(),
            1 => {
                let twice = ranges[0].clone();
                ranges.push(twice);
            }
            2 => ranges[0].byte = at + 1,
            3 => ranges[0].range.source.end += 1,
            4 => bad[1].text_ranges[0].range.width = LayoutUnit::from_raw(1),
            _ => {
                let item = bad[1].text_ranges[0].clone();
                let (at, range) = (item.byte, item.range);
                let mut painted = bad[1].glyphs[0].clone();
                painted.glyph.cluster = at as u32;
                painted.source = range.source;
                bad[1].glyphs.insert(0, painted);
            }
        }
        assert!(check(&bad).is_err(), "range mutation {n} passed");
    }
}

fn inline_text(before: &str, inside: &str, after: &str, padding: i32) -> Items {
    use exact_text::items::ItemKind;
    let node = NodeKey::default();
    let mut items = Items::plain(before);
    let at = before.len();
    items.push(
        ItemKind::InlineBoxStart {
            node,
            direction: Direction::Ltr,
            continuation: false,
            padding_start: LayoutUnit::from_raw(padding * 64),
            border_start: LayoutUnit::ZERO,
            margin_start: LayoutUnit::ZERO,
            vertical_align: VerticalAlign::Baseline,
            paint_only: padding == 0,
        },
        at..at,
        0,
    );
    items.push_text(inside, at, 0);
    let end = at + inside.len();
    items.push(
        ItemKind::InlineBoxEnd {
            node,
            padding_end: LayoutUnit::ZERO,
            border_end: LayoutUnit::ZERO,
            margin_end: LayoutUnit::ZERO,
        },
        end..end,
        0,
    );
    items.push_text(after, end, 0);
    items
}

#[test]
fn the_law_reads_the_discretionary_decision_at_empty_and_padded_edges() {
    let style = TextStyle {
        white_space: WhiteSpace::PreWrap,
        ..Default::default()
    };
    for (items, width) in [
        (inline_text("ab\u{ad}", "", "cd", 0), 32.),
        (inline_text("ab\u{ad}", " cd", "", 5), 50.),
    ] {
        let styles = std::slice::from_ref(&style);
        let mut writer = EngineTypesetter::new(DeterministicShaper { em: 16. });
        let mut all = lines(&mut writer, &items, styles, &settings(width), None).unwrap();
        assert_eq!(lawful(&all, &items, styles), Ok(()));
        assert_eq!(all[0].discretionary, Some(2));
        for byte in [None, Some(1), Some(3), Some(usize::MAX)] {
            let mut bad = all.clone();
            bad[0].discretionary = byte;
            assert!(lawful(&bad, &items, styles).is_err());
        }
        all[0].glyphs.retain(|g| g.source.start != 2);
        assert!(lawful(&all, &items, styles).is_err());
    }
}

#[test]
fn a_breaker_can_leave_the_discretionary_in_the_preceding_cluster() {
    let style = TextStyle::default();
    let (mut all, flow) = broken("ab\u{ad} WWW", &style, 50., Direction::Ltr);
    let check = |lines: &[Line]| law(lines, &flow, std::slice::from_ref(&style), Direction::Ltr);
    let line = &mut all[0];
    assert_eq!(line.discretionary, Some(2));
    let glyph = line.glyphs.pop().unwrap();
    assert_eq!(glyph.source, 2..4);
    let width =
        LayoutUnit::from_f64(f64::from(glyph.glyph.advance), Rounding::NearestAway).unwrap();
    line.glyphs.last_mut().unwrap().source.end = 4;
    line.used = line.used - width;
    line.scrollable_width = line.scrollable_width - width;
    assert!(check(&all).unwrap_err().contains("no discretionary glyph"));
    all[0].discretionary = None;
    assert_eq!(check(&all), Ok(()));
}

#[test]
fn the_interval_law_checks_the_visual_pen() {
    let style = TextStyle {
        white_space: WhiteSpace::Pre,
        ..Default::default()
    };
    let styles = std::slice::from_ref(&style);
    for (items, dir, mutation) in [
        (Items::plain("ab\ncd"), Direction::Ltr, "newline"),
        (Items::plain("a\t\tb"), Direction::Ltr, "overlap"),
        (Items::plain("a\t\tb"), Direction::Ltr, "shared stop"),
        (Items::plain("a\tb"), Direction::Rtl, "tab"),
        (inline_text("a", "\tb", "", 5), Direction::Ltr, "decoration"),
        (
            inline_text("a", "b", "\tc", 5),
            Direction::Rtl,
            "decorated run",
        ),
        (Items::plain("ab\u{200e}c"), Direction::Ltr, "mark"),
    ] {
        let mut writer = EngineTypesetter::new(DeterministicShaper { em: 16. });
        let settings = Settings {
            direction: dir,
            ..settings(400.)
        };
        let all = lines(&mut writer, &items, styles, &settings, None).unwrap();
        let flow = whitespace::phase_one(&items, styles);
        assert_eq!(law(&all, &flow, styles, dir), Ok(()), "{mutation}");
        let mut bad = all.clone();
        let ranges = &mut bad[0].text_ranges;
        let px = LayoutUnit::from_raw(64);
        match mutation {
            "overlap" => {
                ranges[1].range.position.x = ranges[0].range.position.x;
                ranges[1].range.width = ranges[0].range.width;
            }
            "shared stop" => {
                ranges[0].range.width = ranges[0].range.width - px;
                ranges[1].range.width = ranges[1].range.width + px;
                ranges[1].range.position.x = ranges[1].range.position.x - px;
            }
            "tab" => ranges[0].range.width = LayoutUnit::ZERO,
            _ => ranges[0].range.position.x = ranges[0].range.position.x + px,
        }
        assert!(
            law(&bad, &flow, styles, dir).is_err(),
            "{mutation} accepted"
        );
    }
}
