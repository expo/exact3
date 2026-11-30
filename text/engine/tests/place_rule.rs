//! The place rule (LLP 1186): an out-of-flow box's place is no content of
//! its line.
use exact_layout::*;
use exact_text::{
    items::{ItemKind, Items, PlaceRule},
    lines::{Line, Prepared, Settings},
};

fn px(n: f64) -> LayoutUnit {
    LayoutUnit::from_f64(n, Rounding::NearestAway).unwrap()
}

/// A paragraph drawn from a pattern, in lines of `width` one-unit advances:
/// `P` is an out-of-flow box's place, `W` one whose own `white-space` is
/// not the paragraph's, `A` an atomic inline with a fragment, `~` a soft
/// hyphen; anything else is text.
fn drawn(pattern: &str, mode: WhiteSpace, direction: Direction, width: f64) -> Vec<Line> {
    seeded(pattern, mode, direction, width, None)
}

/// The same paragraph with a part of the rule left out (a seed), which only
/// a development build can do.
fn seeded(
    pattern: &str,
    mode: WhiteSpace,
    direction: Direction,
    width: f64,
    omitted: Option<PlaceRule>,
) -> Vec<Line> {
    let mut items = Items::default();
    let mut source = 0;
    let mut text = String::new();
    let mut node = 0;
    for ch in pattern.chars().chain(['\0']) {
        if !matches!(ch, 'P' | 'W' | 'A' | '\0') {
            text.push(if ch == '~' { '\u{ad}' } else { ch });
            continue;
        }
        if !text.is_empty() {
            items.push_text(&text, source, 0);
            source += text.len();
            text.clear();
        }
        if ch == '\0' {
            break;
        }
        items.push(
            ItemKind::AtomicInline {
                node: NodeKey {
                    index: node,
                    generation: 0,
                },
                width: LayoutUnit::ZERO,
                height: LayoutUnit::ZERO,
                baseline: LayoutUnit::ZERO,
                vertical_align: VerticalAlign::Baseline,
                out_of_flow: ch != 'A',
            },
            source..source,
            usize::from(ch == 'W'),
        );
        node += 1;
    }
    let other = match mode {
        WhiteSpace::Normal | WhiteSpace::Nowrap | WhiteSpace::PreLine => WhiteSpace::PreWrap,
        _ => WhiteSpace::Normal,
    };
    let styles = [mode, other].map(|white_space| TextStyle {
        white_space,
        ..Default::default()
    });
    let settings = Settings {
        width: px(width),
        direction,
        #[cfg(debug_assertions)]
        omitted,
        ..Default::default()
    };
    #[cfg(not(debug_assertions))]
    let _ = omitted;
    let mut shaper = DeterministicShaper { em: 1. };
    Prepared::new(&items, &styles, settings, &mut shaper)
        .unwrap()
        .layout(&mut shaper, None)
}

/// What a seed must change: the lines with the part of the rule left out,
/// in a development build; a release build cannot leave one out.
fn without(
    rule: PlaceRule,
    pattern: &str,
    mode: WhiteSpace,
    direction: Direction,
    width: f64,
) -> Option<Vec<Line>> {
    cfg!(debug_assertions).then(|| seeded(pattern, mode, direction, width, Some(rule)))
}

#[test]
fn a_space_after_a_space_collapses_across_a_place() {
    let (mode, ltr) = (WhiteSpace::Normal, Direction::Ltr);
    let lines = drawn("a P b", mode, ltr, 100.);
    assert_eq!((lines.len(), lines[0].used), (1, px(3.)));
    // Seed: collapsing that stops at the place keeps both spaces.
    if let Some(lines) = without(PlaceRule::Collapsing, "a P b", mode, ltr, 100.) {
        assert_eq!(lines[0].used, px(4.));
    }
}

#[test]
fn a_leading_space_is_removed_past_a_place() {
    let (mode, ltr) = (WhiteSpace::Normal, Direction::Ltr);
    let lines = drawn("P XXX", mode, ltr, 100.);
    assert_eq!(
        (lines[0].used, lines[0].atomics[0].inline),
        (px(3.), px(0.))
    );
    // Seed: a trim that stops at the place keeps the space as content.
    if let Some(lines) = without(PlaceRule::LeadingTrim, "P XXX", mode, ltr, 100.) {
        assert_eq!(lines[0].used, px(4.));
    }
}

#[test]
fn a_trailing_space_is_removed_whatever_the_place_says() {
    let (mode, ltr) = (WhiteSpace::Normal, Direction::Ltr);
    // The place's own `white-space` preserves; its paragraph's collapses.
    let lines = drawn("XXX W", mode, ltr, 100.);
    assert_eq!((lines[0].used, lines[0].hanging), (px(3.), None));
    assert_eq!(lines[0].atomics[0].inline, px(3.));
    // Seed: a trim that reads the place's style hangs the space.
    if let Some(lines) = without(PlaceRule::TrailingTrim, "XXX W", mode, ltr, 100.) {
        assert_eq!(lines[0].hanging, Some([px(3.), px(4.)]));
    }
}

#[test]
fn white_space_kept_before_a_last_place_is_reset() {
    let (mode, rtl) = (WhiteSpace::PreWrap, Direction::Rtl);
    // A space, the place and a space stand between two words of the other
    // direction, and end the first of two lines.
    let lines = drawn("XXX P XXX", mode, rtl, 4.25);
    assert_eq!(lines.len(), 2);
    // Both spaces hang at the paragraph's level, left of the word, the
    // place between them.
    assert_eq!(lines[0].hanging, Some([px(-0.75), px(1.25)]));
    assert_eq!(lines[0].atomics[0].inline, px(0.25));
    // Seed: a reset that the place ends leaves the first space and the
    // place beside the word, on its right.
    if let Some(lines) = without(PlaceRule::Reset, "XXX P XXX", mode, rtl, 4.25) {
        assert_eq!(lines[0].atomics[0].inline, px(4.25));
    }
}

#[test]
fn a_wrap_falls_on_either_side_of_a_place() {
    let (mode, ltr) = (WhiteSpace::Normal, Direction::Ltr);
    // The line fits with the space before the place: the place stays.
    let fits = drawn("XXX XX PXXX", mode, ltr, 7.25);
    assert_eq!((fits[0].bytes.clone(), fits[0].atomics.len()), (0..10, 1));
    // It does not: the place starts the next line.
    let lines = drawn("XXX XX PXXX", mode, ltr, 6.25);
    assert_eq!((lines[0].bytes.clone(), lines[0].atomics.len()), (0..7, 0));
    assert_eq!(lines[1].atomics[0].inline, px(0.));
    // An atomic inline with a fragment is content, and wraps as content.
    let atomic = drawn("XXX XX AXXX", mode, ltr, 6.25);
    assert_eq!(atomic[0].bytes, 0..7);
    // Seed: a wrap only after the place takes the word before it along.
    if let Some(lines) = without(PlaceRule::Wrap, "XXX XX PXXX", mode, ltr, 6.25) {
        assert_eq!(lines[0].bytes, 0..4);
    }
}

#[test]
fn a_soft_hyphen_taken_before_a_place_draws_its_hyphen() {
    let (mode, ltr) = (WhiteSpace::Normal, Direction::Ltr);
    let lines = drawn("XXX XX~PXXX", mode, ltr, 7.25);
    assert_eq!((lines.len(), lines[0].used), (2, px(7.)));
    // The same line with no place in it.
    assert_eq!(drawn("XXX XX~XXX", mode, ltr, 7.25)[0].used, px(7.));
    // Seed: a hyphen read only at the line's last cell is hidden.
    if let Some(lines) = without(PlaceRule::SoftHyphen, "XXX XX~PXXX", mode, ltr, 7.25) {
        assert_eq!(lines[0].used, px(6.));
    }
}

#[test]
fn places_that_end_a_paragraph_stay_when_the_line_fits_without_the_space() {
    let ltr = Direction::Ltr;
    // The collapsible space is removed as if the place were not there.
    let lines = drawn("XXX P", WhiteSpace::Normal, ltr, 3.75);
    assert_eq!((lines.len(), lines[0].atomics[0].inline), (1, px(3.)));
    // A hanging space that does not fit: the place leaves the line.
    let lines = drawn("XXX P", WhiteSpace::PreWrap, ltr, 3.75);
    assert_eq!((lines.len(), lines[0].atomics.len()), (2, 0));
    // A word that overflows: the place leaves the line.
    let lines = drawn("XXXXX P", WhiteSpace::Normal, ltr, 3.75);
    assert_eq!((lines.len(), lines[0].atomics.len()), (2, 0));
}

#[test]
fn a_place_after_a_hanging_space_starts_a_line_that_fit() {
    let (mode, ltr) = (WhiteSpace::PreWrap, Direction::Ltr);
    // The line fits before the space: the place and the space after it
    // start the next line.
    let lines = drawn("XXX XX P XXX", mode, ltr, 6.25);
    assert_eq!((lines[0].bytes.clone(), lines[0].atomics.len()), (0..7, 0));
    // The word overflows: the white space stays whole, the place in it.
    let lines = drawn("XXXXXXX P XXX", mode, ltr, 6.25);
    assert_eq!((lines[0].bytes.clone(), lines[0].atomics.len()), (0..12, 1));
}
