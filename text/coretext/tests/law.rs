//! The record's law reads both writers (LLP 1186 §5.7): the engine's lines
//! and Core Text's, of the same paragraphs, keep it, and the adapter's
//! record with its hyphen or its tab's interval dropped does not.
#![cfg(target_vendor = "apple")]
use exact_layout::*;
use exact_text::{
    items::Items,
    lines::{Line, Settings},
    whitespace,
};
use exact_text_coretext::{CoreTextShaper, CoreTextTypesetter};
use exact_text_typeset::*;

fn with(white_space: WhiteSpace) -> TextStyle {
    TextStyle {
        white_space,
        ..Default::default()
    }
}

/// `before` and, when there is one, `after` in a text item of its own.
fn items(before: &str, after: &str) -> Items {
    let mut items = Items::plain(before);
    if !after.is_empty() {
        items.push_text(after, before.len(), 1);
    }
    items
}

struct Writers {
    platform: CoreTextTypesetter,
    engine: EngineTypesetter<CoreTextShaper>,
}

impl Writers {
    /// Each writer's lines of `items` at `width`, and the law's reading of
    /// each; the adapter's first.
    fn read(
        &mut self,
        items: &Items,
        style: &TextStyle,
        width: f64,
        direction: Direction,
    ) -> [(Vec<Line>, Result<(), String>); 2] {
        let styles = [style.clone(), style.clone()];
        let settings = Settings {
            width: LayoutUnit::from_f64(width, Rounding::Trunc).unwrap(),
            direction,
            ..Default::default()
        };
        let flow = whitespace::phase_one(items, &styles);
        let writers: [&mut dyn Typesetter; 2] = [&mut self.platform, &mut self.engine];
        writers.map(|writer| {
            let all = lines(writer, items, &styles, &settings, None).unwrap();
            let kept = law(&all, &flow, &styles, direction);
            (all, kept)
        })
    }
}

const CASES: [(&str, &str, WhiteSpace); 10] = [
    ("ab\u{ad} WWW", "", WhiteSpace::Normal),
    ("ab\u{ad} WWW", "", WhiteSpace::PreWrap),
    ("ab\u{ad} cd", "", WhiteSpace::Normal),
    ("ab\u{ad}", " cd", WhiteSpace::Normal),
    ("ab\u{ad}", " cd", WhiteSpace::PreWrap),
    ("a\tb", "", WhiteSpace::Pre),
    ("a\tb c\td", "", WhiteSpace::PreWrap),
    ("a\r\nb", "", WhiteSpace::PreWrap),
    ("a\u{200e}b\u{200f}c\u{61c}d", "", WhiteSpace::Normal),
    ("a\tb\r\n\u{200e}x\u{200f}\u{61c}", "", WhiteSpace::Pre),
];

/// Every record either writer makes of a soft hyphen before a space and
/// before a span, a tab, a CRLF and the directional marks keeps the law, in
/// both directions and at every width from a glyph to the whole paragraph.
#[test]
fn every_record_of_either_writer_keeps_the_records_law() {
    let mut writers = Writers {
        platform: CoreTextTypesetter::default(),
        engine: EngineTypesetter::new(CoreTextShaper::default()),
    };
    let (mut records, mut hyphens) = (0, [0; 2]);
    for (before, after, mode) in CASES {
        let items = items(before, after);
        for direction in [Direction::Ltr, Direction::Rtl] {
            for width in (8..=120).step_by(2) {
                let read = writers.read(&items, &with(mode), width as f64, direction);
                for (writer, (lines, kept)) in read.iter().enumerate() {
                    let at = format!("{before:?} {after:?} {mode:?} {direction:?} at {width}");
                    assert_eq!(kept, &Ok(()), "writer {writer}: {at}");
                    let shown = lines[0].glyphs.iter().any(|g| g.source == (2..4));
                    hyphens[writer] += usize::from(before.starts_with("ab\u{ad}") && shown);
                    records += 1;
                }
            }
        }
    }
    println!("{records} records keep the law; hyphens shown {hyphens:?}");
    assert!(hyphens[0] > 0 && hyphens[1] > 0);
}

/// What the adapter publishes for the glyphless cells, as the engine does:
/// a tab spans its advance to its stop, from the end of the glyph before it
/// to the pen of the glyph after it; a CRLF is one empty range over both
/// bytes; each directional mark is an empty range on the baseline.
#[test]
fn the_adapter_publishes_a_glyphless_interval_for_each_tab_break_and_mark() {
    let mut writers = Writers {
        platform: CoreTextTypesetter::default(),
        engine: EngineTypesetter::new(CoreTextShaper::default()),
    };
    let text = "a\tb\r\n\u{200e}x\u{200f}\u{61c}";
    let [(ours, _), (theirs, _)] = writers.read(
        &items(text, ""),
        &with(WhiteSpace::Pre),
        400.,
        Direction::Ltr,
    );
    let ranges = |lines: &[Line]| {
        let mut out = vec![];
        for line in lines {
            for item in &line.text_ranges {
                let r = &item.range;
                assert_eq!(r.position.y, line.baseline);
                let x = r.position.x.to_f64();
                out.push((
                    item.byte,
                    r.character,
                    r.source.clone(),
                    x,
                    r.width.to_f64(),
                ));
            }
        }
        out
    };
    let (mut ours, mut theirs) = (ranges(&ours), ranges(&theirs));
    // A line lists its ranges in visual order; the law reads them by byte.
    ours.sort_by_key(|r| r.0);
    theirs.sort_by_key(|r| r.0);
    println!("adapter {ours:?}\nengine {theirs:?}");
    let shape = |r: &[(usize, char, std::ops::Range<usize>, f64, f64)]| {
        r.iter()
            .map(|r| (r.0, r.1, r.2.clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(shape(&ours), shape(&theirs));
    assert_eq!(ours[1].2, 3..5);
    assert!(ours[1..].iter().all(|r| r.4 == 0.));
    for (a, b) in ours.iter().zip(&theirs) {
        assert!(
            (a.3 - b.3).abs() <= 1. / 32. && (a.4 - b.4).abs() <= 1. / 32.,
            "{a:?} {b:?}"
        );
    }
    // The tab runs from the end of `a` to its first stop, eight spaces on.
    let (a, space) = (advance(&mut writers, "a"), advance(&mut writers, " "));
    let tab = &ours[0];
    assert!((tab.3 - a).abs() <= 1. / 32. && (tab.3 + tab.4 - 8. * space).abs() <= 1. / 32.);
}

/// The width of `text` alone on one line, as the adapter sets it.
fn advance(writers: &mut Writers, text: &str) -> f64 {
    let style = with(WhiteSpace::Pre);
    let [(lines, _), _] = writers.read(&items(text, ""), &style, 400., Direction::Ltr);
    lines[0]
        .glyphs
        .iter()
        .map(|g| f64::from(g.glyph.advance))
        .sum()
}

/// Seeds: the adapter's record with the hyphen it shows dropped, and with a
/// tab's interval dropped, are records the law refuses.
#[test]
fn seeded_an_adapter_record_without_its_hyphen_or_its_tabs_interval_is_refused() {
    let mut writers = Writers {
        platform: CoreTextTypesetter::default(),
        engine: EngineTypesetter::new(CoreTextShaper::default()),
    };
    for (text, mode) in [
        ("ab\u{ad} WWW", WhiteSpace::Normal),
        ("ab\u{ad} WWW", WhiteSpace::PreWrap),
    ] {
        let style = with(mode);
        let flow = whitespace::phase_one(&items(text, ""), std::slice::from_ref(&style));
        let [(lines, kept), _] = writers.read(&items(text, ""), &style, 50., Direction::Ltr);
        assert_eq!(kept, Ok(()));
        let mut seeded = lines.clone();
        seeded[0].glyphs.retain(|g| g.source != (2..4));
        let refusal = law(&seeded, &flow, &[style.clone()], Direction::Ltr).unwrap_err();
        assert!(
            refusal.contains("no discretionary glyph at byte 2"),
            "{refusal}"
        );
    }
    let style = with(WhiteSpace::Pre);
    let text = "a\tb";
    let flow = whitespace::phase_one(&items(text, ""), std::slice::from_ref(&style));
    let [(lines, kept), _] = writers.read(&items(text, ""), &style, 400., Direction::Ltr);
    assert_eq!(kept, Ok(()));
    let mut seeded = lines.clone();
    seeded[0].text_ranges.clear();
    let refusal = law(&seeded, &flow, &[style.clone()], Direction::Ltr).unwrap_err();
    assert!(
        refusal.contains("lacks the text range at byte 1"),
        "{refusal}"
    );
    // A tab's interval that does not reach its stop.
    let mut seeded = lines.clone();
    let range = &mut seeded[0].text_ranges[0].range;
    range.width = range.width.sub(LayoutUnit::from_raw(64));
    let refusal = law(&seeded, &flow, &[style], Direction::Ltr).unwrap_err();
    assert!(
        refusal.contains("tab interval outside its visual pen"),
        "{refusal}"
    );
}

/// `"ab\u{ad} WWW"` at 50 px with a 10 px indent: each writer offers its
/// first line the 40 px after the indent, and its second the whole 50.
#[test]
fn the_offer_is_after_the_indent() {
    let mut writers = Writers {
        platform: CoreTextTypesetter::default(),
        engine: EngineTypesetter::new(CoreTextShaper::default()),
    };
    let styles = [TextStyle::default()];
    let settings = Settings {
        width: LayoutUnit::from_f64(50., Rounding::Trunc).unwrap(),
        indent: LayoutUnit::from_f64(10., Rounding::Trunc).unwrap(),
        ..Default::default()
    };
    let items = items("ab\u{ad} WWW", "");
    let flow = whitespace::phase_one(&items, &styles);
    let writers: [&mut dyn Typesetter; 2] = [&mut writers.platform, &mut writers.engine];
    for writer in writers {
        let all = lines(writer, &items, &styles, &settings, None).unwrap();
        assert_eq!(law(&all, &flow, &styles, Direction::Ltr), Ok(()));
        let offers: Vec<_> = all
            .iter()
            .map(|l| (l.origin.to_f64(), l.available.to_f64()))
            .collect();
        println!("{offers:?}");
        assert_eq!(offers[0], (10., 40.));
        assert!(offers[1..].iter().all(|o| *o == (0., 50.)));
    }
}

/// The hyphen stands at the end of the letter it follows, in that letter's
/// run: after a left-to-right word and before a right-to-left one, in a
/// paragraph of either direction, where the engine sets it.
#[test]
fn the_hyphen_ends_its_letters_run_as_the_engines_does() {
    let mut writers = Writers {
        platform: CoreTextTypesetter::default(),
        engine: EngineTypesetter::new(CoreTextShaper::default()),
    };
    let mut compared = 0;
    let hebrew = "\u{5d0}\u{5d1}\u{ad} \u{5d2}\u{5d2}\u{5d2}";
    for (text, width) in [("ab\u{ad} WWW", 50.), (hebrew, 32.)] {
        for mode in [WhiteSpace::Normal, WhiteSpace::PreWrap] {
            for direction in [Direction::Ltr, Direction::Rtl] {
                let [(ours, _), (theirs, _)] =
                    writers.read(&items(text, ""), &with(mode), width, direction);
                let soft = text.find('\u{ad}').unwrap();
                let hyphen = |lines: &[Line]| {
                    let mut g = lines[0].glyphs.iter();
                    let g = g.position(|g| g.source == (soft..soft + 2));
                    g.map(|g| (g, lines[0].glyphs[g].inline.to_f64()))
                };
                let at = format!("{text:?} {mode:?} {direction:?}");
                assert!(hyphen(&ours).is_some(), "{at}");
                assert_eq!(ours[0].bytes, theirs[0].bytes, "{at}");
                let (ours, theirs) = (hyphen(&ours).unwrap(), hyphen(&theirs).unwrap());
                assert_eq!(ours.0, theirs.0, "{at}");
                assert!(
                    (ours.1 - theirs.1).abs() <= 1. / 64.,
                    "{at}: {ours:?} {theirs:?}"
                );
                compared += 1;
            }
        }
    }
    assert_eq!(compared, 8);
}

/// `before`, then `inside` in an inline box with `padding` px of start
/// padding, then `after`.
fn padded(before: &str, inside: &str, after: &str, padding: i32) -> Items {
    use exact_text::items::ItemKind;
    let node = NodeKey::default();
    let mut items = Items::plain(before);
    let at = before.len();
    let start = ItemKind::InlineBoxStart {
        node,
        direction: Direction::Ltr,
        continuation: false,
        padding_start: LayoutUnit::from_raw(padding * 64),
        border_start: LayoutUnit::ZERO,
        margin_start: LayoutUnit::ZERO,
        vertical_align: VerticalAlign::Baseline,
        paint_only: padding == 0,
    };
    items.push(start, at..at, 0);
    items.push_text(inside, at, 0);
    let end = at + inside.len();
    let close = ItemKind::InlineBoxEnd {
        node,
        padding_end: LayoutUnit::ZERO,
        border_end: LayoutUnit::ZERO,
        margin_end: LayoutUnit::ZERO,
    };
    items.push(close, end..end, 0);
    items.push_text(after, end, 0);
    items
}

/// The interval law's seeds read over both writers: a newline's position,
/// adjacent tabs that overlap or share a stop, a tab on a right-to-left
/// line, a mark, and tabs beside a padded inline. Each writer's record
/// keeps the law and its mutation is refused; Core Text, which takes no
/// inline box, refuses the padded cases by name.
#[test]
fn seeded_each_interval_mutation_is_refused_in_either_writers_record() {
    let mut writers = Writers {
        platform: CoreTextTypesetter::default(),
        engine: EngineTypesetter::new(CoreTextShaper::default()),
    };
    let style = with(WhiteSpace::Pre);
    let styles = std::slice::from_ref(&style);
    let (mut refused, mut named) = (0, 0);
    for (items, direction, mutation) in [
        (Items::plain("ab\ncd"), Direction::Ltr, "newline"),
        (Items::plain("a\t\tb"), Direction::Ltr, "overlap"),
        (Items::plain("a\t\tb"), Direction::Ltr, "shared stop"),
        (Items::plain("a\tb"), Direction::Rtl, "tab"),
        (padded("a", "\tb", "", 5), Direction::Ltr, "decoration"),
        (padded("a", "b", "\tc", 5), Direction::Rtl, "decorated run"),
        (Items::plain("ab\u{200e}c"), Direction::Ltr, "mark"),
    ] {
        let settings = Settings {
            width: LayoutUnit::from_f64(400., Rounding::Trunc).unwrap(),
            direction,
            ..Default::default()
        };
        let flow = whitespace::phase_one(&items, styles);
        let both: [&mut dyn Typesetter; 2] = [&mut writers.platform, &mut writers.engine];
        for (writer, typesetter) in both.into_iter().enumerate() {
            let all = match lines(typesetter, &items, styles, &settings, None) {
                Err(refusal) if writer == 0 && mutation.starts_with("decorat") => {
                    assert_eq!(refusal, Refusal("inline box"), "{mutation}");
                    named += 1;
                    continue;
                }
                all => all.unwrap(),
            };
            let at = format!("writer {writer}: {mutation}");
            assert_eq!(law(&all, &flow, styles, direction), Ok(()), "{at}");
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
                law(&bad, &flow, styles, direction).is_err(),
                "{at} accepted"
            );
            refused += 1;
        }
    }
    assert_eq!((refused, named), (12, 2));
}
