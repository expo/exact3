//! The engine's computed style, written as the computed values the browser's
//! style map reports. One row per engine field the corpus can observe; the
//! browser checks compare every row, so a declaration that reaches the wrong
//! field, or a field the browser sets and the engine leaves, shows as a row.
use crate::property::Css;
use exact_layout::*;

type Read = fn(&BoxStyle, &TextStyle) -> String;

fn length(value: LengthValue) -> String {
    match value {
        LengthValue::Auto => "auto".into(),
        LengthValue::Keyword(k) => k.name().into(),
        LengthValue::Px(px) => format!("{px}px"),
        LengthValue::Percent(p) => format!("{}%", f64::from(p) * 100.),
        LengthValue::AuthoredPercent(p) => format!("{}%", decimal(p)),
        LengthValue::Calc(id) => format!("calc({})", id.0),
    }
}

/// The shortest decimal that is this authored percentage exactly; a value
/// no decimal of at most 17 places states refuses.
fn decimal(value: AuthoredPercentage) -> String {
    if value.is_zero() {
        return "0".into();
    }
    let percent = value.fraction() * 100.;
    (0..=17)
        .map(|places| format!("{percent:.places$}"))
        .find(|text| text.parse::<AuthoredPercentage>() == Ok(value))
        .unwrap_or_else(|| panic!("no decimal states the percentage {value:?}"))
}

fn maximum(value: LengthValue) -> String {
    match value {
        LengthValue::Auto => "none".into(),
        value => length(value),
    }
}

fn track(size: &GridTrackSize) -> String {
    match size {
        GridTrackSize::Auto => "auto".into(),
        GridTrackSize::MinContent => "min-content".into(),
        GridTrackSize::MaxContent => "max-content".into(),
        GridTrackSize::Length(value) => length(*value),
        GridTrackSize::Fr(fr) => format!("{fr}fr"),
        GridTrackSize::MinMax(pair) => format!("minmax({}, {})", track(&pair.0), track(&pair.1)),
        GridTrackSize::FitContent(value) => format!("fit-content({})", length(*value)),
        GridTrackSize::MinLength(pair) => {
            format!("min-length({}, {})", length(pair[0]), length(pair[1]))
        }
    }
}

fn template(style: &BoxStyle, axis: usize) -> String {
    let explicit = if axis == 0 {
        &style.grid.columns
    } else {
        &style.grid.rows
    };
    let mut parts: Vec<_> = explicit.iter().map(track).collect();
    if let Some(repeat) = &style.grid_container.auto_repeat[axis] {
        let tracks: Vec<_> = repeat.tracks.iter().map(track).collect();
        let count = if repeat.fit { "auto-fit" } else { "auto-fill" };
        parts.insert(
            repeat.at.min(parts.len()),
            format!("repeat({count}, {})", tracks.join(" ")),
        );
    }
    if parts.is_empty() {
        "none".into()
    } else {
        parts.join(" ")
    }
}

fn auto_tracks(style: &BoxStyle, axis: usize) -> String {
    let tracks = &style.grid_container.auto_tracks[axis];
    if tracks.is_empty() {
        "auto".into()
    } else {
        tracks.iter().map(track).collect::<Vec<_>>().join(" ")
    }
}

fn line(line: GridLine) -> String {
    match line {
        GridLine::Auto => "auto".into(),
        GridLine::Line(n) => n.to_string(),
        GridLine::Span(n) => format!("span {n}"),
    }
}

fn alignment(value: GridAlignment) -> String {
    let named = |safe: bool, name: &str| {
        if safe {
            format!("safe {name}")
        } else {
            name.to_owned()
        }
    };
    match value {
        GridAlignment::Standard(a) => a.css(),
        GridAlignment::Safe(a) => named(true, &a.css()),
        GridAlignment::SelfStart { safe } => named(safe, "self-start"),
        GridAlignment::SelfEnd { safe } => named(safe, "self-end"),
        GridAlignment::Left { safe } => named(safe, "left"),
        GridAlignment::Right { safe } => named(safe, "right"),
    }
}

fn items(value: AlignItems) -> String {
    value.css()
}

fn border(width: LayoutUnit) -> String {
    format!("{}px", f64::from(width.raw()) / 64.)
}

/// Each row: the browser property it is compared with, and how the engine's
/// field reads. `border-*-width` is the used width: zero where the style is `none`.
pub const ROWS: &[(&str, Read)] = &[
    ("display", |b, _| b.display.css()),
    ("position", |b, _| b.position.css()),
    ("direction", |b, _| b.writing.direction.css()),
    ("writing-mode", |b, _| {
        match b.writing.mode {
            WritingMode::HorizontalTb => "horizontal-tb",
            WritingMode::VerticalRl => "vertical-rl",
            WritingMode::VerticalLr => "vertical-lr",
            WritingMode::SidewaysRl => "sideways-rl",
            WritingMode::SidewaysLr => "sideways-lr",
        }
        .into()
    }),
    ("unicode-bidi", |_, t| {
        match t.unicode_bidi {
            UnicodeBidi::Normal => "normal",
            UnicodeBidi::Embed => "embed",
            UnicodeBidi::Isolate => "isolate",
            UnicodeBidi::BidiOverride => "bidi-override",
            UnicodeBidi::IsolateOverride => "isolate-override",
            UnicodeBidi::Plaintext => "plaintext",
        }
        .into()
    }),
    ("box-sizing", |b, _| b.box_sizing.css()),
    // Decoded here, not through the writers' table, so a side the writers
    // spell wrongly reaches the browser and this reading differently.
    ("float", |b, _| {
        match b.float {
            FloatSide::None => "none",
            FloatSide::Left => "left",
            FloatSide::Right => "right",
            FloatSide::InlineStart => "inline-start",
            FloatSide::InlineEnd => "inline-end",
        }
        .into()
    }),
    ("clear", |b, _| {
        match b.clear {
            ClearSide::None => "none",
            ClearSide::Left => "left",
            ClearSide::Right => "right",
            ClearSide::Both => "both",
            ClearSide::InlineStart => "inline-start",
            ClearSide::InlineEnd => "inline-end",
        }
        .into()
    }),
    ("width", |b, _| length(b.size[0])),
    ("height", |b, _| length(b.size[1])),
    ("min-width", |b, _| length(b.min_size[0])),
    ("min-height", |b, _| length(b.min_size[1])),
    ("max-width", |b, _| maximum(b.max_size[0])),
    ("max-height", |b, _| maximum(b.max_size[1])),
    ("margin-top", |b, _| length(b.margin[0])),
    ("margin-right", |b, _| length(b.margin[1])),
    ("margin-bottom", |b, _| length(b.margin[2])),
    ("margin-left", |b, _| length(b.margin[3])),
    ("padding-top", |b, _| length(b.padding[0])),
    ("padding-right", |b, _| length(b.padding[1])),
    ("padding-bottom", |b, _| length(b.padding[2])),
    ("padding-left", |b, _| length(b.padding[3])),
    ("border-top-width", |b, _| border(b.border.top)),
    ("border-right-width", |b, _| border(b.border.right)),
    ("border-bottom-width", |b, _| border(b.border.bottom)),
    ("border-left-width", |b, _| border(b.border.left)),
    ("top", |b, _| length(b.inset[0])),
    ("right", |b, _| length(b.inset[1])),
    ("bottom", |b, _| length(b.inset[2])),
    ("left", |b, _| length(b.inset[3])),
    ("overflow-x", |b, _| b.overflow[0].css()),
    ("overflow-y", |b, _| b.overflow[1].css()),
    ("flex-direction", |b, _| b.flex_direction.css()),
    ("flex-wrap", |b, _| b.flex_wrap.css()),
    ("flex-grow", |b, _| b.flex_grow.to_string()),
    ("flex-shrink", |b, _| b.flex_shrink.to_string()),
    ("flex-basis", |b, _| length(b.flex_basis)),
    ("order", |b, _| b.order.to_string()),
    ("justify-content", |b, _| b.justify_content.css()),
    ("align-items", |b, _| items(b.align_items)),
    // The grid solver reads its own copy of the container's and item's alignment.
    ("align-items", |b, _| {
        alignment(b.grid_container.align_items)
    }),
    ("align-self", |b, _| b.align_self.css()),
    ("align-self", |b, _| alignment(b.grid_item.align_self)),
    ("align-content", |b, _| b.align_content.css()),
    ("justify-items", |b, _| {
        alignment(b.grid_container.justify_items)
    }),
    ("justify-self", |b, _| alignment(b.grid_item.justify_self)),
    ("column-gap", |b, _| length(b.gap[0])),
    ("row-gap", |b, _| length(b.gap[1])),
    ("aspect-ratio", |b, _| {
        // The ratio's terms are private; its debug form names both.
        b.aspect_ratio.map_or("auto".into(), |r| {
            let terms: Vec<_> = format!("{r:?}")
                .split(|c: char| !(c.is_ascii_digit() || c == '.'))
                .filter_map(|n| n.parse::<f32>().ok())
                .collect();
            format!("{} / {}", terms[0], terms[1])
        })
    }),
    ("grid-template-columns", |b, _| template(b, 0)),
    ("grid-template-rows", |b, _| template(b, 1)),
    ("grid-auto-columns", |b, _| auto_tracks(b, 0)),
    ("grid-auto-rows", |b, _| auto_tracks(b, 1)),
    ("grid-auto-flow", |b, _| {
        let flow = b.grid_container.auto_flow;
        let axis = flow.axis.css();
        match flow.packing {
            GridPacking::Sparse => axis,
            GridPacking::Dense => format!("{axis} dense"),
        }
    }),
    ("grid-column-start", |b, _| {
        line(b.grid_item.placement[0][0])
    }),
    ("grid-column-end", |b, _| line(b.grid_item.placement[0][1])),
    ("grid-row-start", |b, _| line(b.grid_item.placement[1][0])),
    ("grid-row-end", |b, _| line(b.grid_item.placement[1][1])),
    ("font-size", |_, t| format!("{}px", t.font.size)),
    ("font-weight", |_, t| t.font.weight.to_string()),
    ("line-height", |_, t| {
        t.used_line_height().map_or("normal".into(), |h| {
            format!("{}px", f64::from(h.raw()) / 64.)
        })
    }),
    ("white-space", |_, t| t.white_space.css()),
    ("text-align", |_, t| t.text_align.css()),
    ("overflow-wrap", |_, t| t.overflow_wrap.css()),
    ("word-break", |_, t| t.word_break.css()),
    ("text-wrap-style", |_, t| {
        if t.text_wrap == TextWrap::Balance {
            "balance"
        } else {
            "auto"
        }
        .into()
    }),
    ("letter-spacing", |_, t| border(t.letter_spacing)),
    ("word-spacing", |_, t| border(t.word_spacing)),
    ("line-break", |_, t| {
        format!("{:?}", t.line_break).to_lowercase()
    }),
    ("word-break", |_, t| {
        match t.word_break {
            WordBreak::Normal => "normal",
            WordBreak::BreakAll => "break-all",
            WordBreak::KeepAll => "keep-all",
            WordBreak::BreakWord => "break-word",
        }
        .into()
    }),
    ("overflow-wrap", |_, t| {
        match t.overflow_wrap {
            OverflowWrap::Normal => "normal",
            OverflowWrap::BreakWord => "break-word",
            OverflowWrap::Anywhere => "anywhere",
        }
        .into()
    }),
    ("vertical-align", |_, t| match t.vertical_align {
        VerticalAlign::Baseline => "baseline".into(),
        VerticalAlign::Sub => "sub".into(),
        VerticalAlign::Super => "super".into(),
        VerticalAlign::Top => "top".into(),
        VerticalAlign::TextTop => "text-top".into(),
        VerticalAlign::Middle => "middle".into(),
        VerticalAlign::Bottom => "bottom".into(),
        VerticalAlign::TextBottom => "text-bottom".into(),
        VerticalAlign::Length(value) => length(value),
    }),
];

/// The browser properties to read, in row order. Border widths are read with
/// their styles so the used width can be formed.
pub fn names() -> Vec<&'static str> {
    let mut names: Vec<_> = ROWS.iter().map(|(name, _)| *name).collect();
    names.extend([
        "border-top-style",
        "border-right-style",
        "border-bottom-style",
        "border-left-style",
    ]);
    names
}

pub fn engine(style: &BoxStyle, text: &TextStyle) -> Vec<String> {
    ROWS.iter().map(|(_, read)| read(style, text)).collect()
}

/// The browser's values in row order, with border widths made used widths and
/// counted repetitions expanded (the engine stores the expanded list).
pub fn browser(values: &[Option<String>]) -> Vec<String> {
    let value = |name: &str| -> String {
        let i = names().iter().position(|n| *n == name).unwrap();
        values[i].clone().unwrap_or_else(|| "-".into())
    };
    ROWS.iter()
        .enumerate()
        .map(|(i, (name, _))| {
            let raw = values[i].clone().unwrap_or_else(|| "-".into());
            if let Some(side) = name
                .strip_prefix("border-")
                .and_then(|n| n.strip_suffix("-width"))
            {
                if value(&format!("border-{side}-style")) == "none" {
                    return "0px".into();
                }
            }
            if name.starts_with("grid-template") {
                return expand_repeats(&raw);
            }
            // The engine has no `normal` gap or letter spacing; zero is the
            // used value in flex and grid and for spacing.
            if matches!(*name, "column-gap" | "row-gap" | "letter-spacing") && raw == "normal" {
                return "0px".into();
            }
            // The shortest serialisation omits the row axis.
            if *name == "grid-auto-flow" && raw == "dense" {
                return "row dense".into();
            }
            raw
        })
        .collect()
}

fn expand_repeats(value: &str) -> String {
    let mut output = String::new();
    let mut rest = value;
    while let Some(start) = rest.find("repeat(") {
        output.push_str(&rest[..start]);
        let body = &rest[start + 7..];
        let mut depth = 1;
        let end = body
            .char_indices()
            .find(|&(_, c)| {
                depth += match c {
                    '(' => 1,
                    ')' => -1,
                    _ => 0,
                };
                depth == 0
            })
            .map(|(i, _)| i)
            .expect("balanced repeat()");
        let (count, tracks) = body[..end].split_once(", ").expect("repeat(count, tracks)");
        match count.parse::<usize>() {
            Ok(n) => output.push_str(&vec![tracks; n].join(" ")),
            Err(_) => output.push_str(&rest[start..start + 7 + end + 1]),
        }
        rest = &body[end + 1..];
    }
    output.push_str(rest);
    output
}

/// Values agree when their words agree, numbers to the six significant digits
/// the browser serialises.
pub fn agree(engine: &str, browser: &str) -> bool {
    let split = |s: &str| -> Vec<String> {
        s.replace(['(', ')', ','], " ")
            .split_whitespace()
            .map(str::to_owned)
            .collect()
    };
    let number = |word: &str| -> Option<(f64, String)> {
        let end = word
            .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-' || c == 'e'))
            .unwrap_or(word.len());
        Some((word[..end].parse().ok()?, word[end..].to_owned()))
    };
    let (a, b) = (split(engine), split(browser));
    a.len() == b.len()
        && a.iter().zip(&b).all(|(x, y)| match (number(x), number(y)) {
            (Some((p, u)), Some((q, v))) => u == v && (p - q).abs() <= 5e-6 * p.abs().max(1.),
            _ => x == y,
        })
}

/// Every way the box style `write` makes for `width: p%` fails to hold the
/// authored decimal in the engine's field or to read out exactly as the
/// browser's value, for each `(p, browser value)`.
#[cfg(test)]
pub(crate) fn percentage_failures(
    write: fn(u16) -> BoxStyle,
    browser: &[(u16, String)],
) -> Vec<String> {
    let row = ROWS.iter().position(|(name, _)| *name == "width").unwrap();
    let mut failures = Vec::new();
    for (p, value) in browser {
        let style = write(*p);
        let decimal = LengthValue::AuthoredPercent(crate::property::authored(i32::from(*p)));
        if style.size[0] != decimal {
            failures.push(format!("{p}%: engine field {:?}", style.size[0]));
        }
        let read = engine(&style, &TextStyle::default())[row].clone();
        if &read != value {
            failures.push(format!("{p}%: engine reads {read}, browser {value}"));
        }
    }
    failures
}

/// The corpus's writer for `width: p%`.
#[cfg(test)]
pub(crate) fn written_percentage(p: u16) -> BoxStyle {
    let mut style = BoxStyle::default();
    crate::property::Property::Width(crate::property::Size::Percent(p))
        .apply(&mut style, &mut TextStyle::default());
    style
}

/// A writer that hands the nearest binary fraction instead.
#[cfg(test)]
pub(crate) fn binary_fraction_percentage(p: u16) -> BoxStyle {
    let mut style = BoxStyle::default();
    style.size[0] = LengthValue::Percent(f32::from(p) / 100.);
    style
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_and_twenty_nine_percent_reach_the_engine_as_their_decimals() {
        let expected = [(1, "1%".to_owned()), (29, "29%".to_owned())];
        assert_eq!(
            percentage_failures(written_percentage, &expected),
            Vec::<String>::new()
        );
    }

    #[test]
    fn seeded_binary_fraction_percentage_is_refused() {
        let expected = [(1, "1%".to_owned()), (29, "29%".to_owned())];
        assert_eq!(
            percentage_failures(binary_fraction_percentage, &expected),
            [
                "1%: engine field Percent(0.01)",
                "1%: engine reads 0.9999999776482582%, browser 1%",
                "29%: engine field Percent(0.29)",
                "29%: engine reads 28.999999165534973%, browser 29%",
            ]
        );
    }

    #[test]
    fn seeded_value_agreement_refuses_a_changed_word_or_digit() {
        assert!(agree("2.015625px", "2.01562px"));
        assert!(agree(
            "10px 19px 19px",
            &expand_repeats("10px repeat(2, 19px)")
        ));
        assert!(agree(
            "12px repeat(auto-fit, 25px)",
            &expand_repeats("12px repeat(auto-fit, 25px)")
        ));
        assert!(!agree("2.03125px", "2.01562px"));
        assert!(!agree("auto", "none"));
        assert!(!agree("10px 19px", "10px 19px 19px"));
        assert!(!agree("25%", "25px"));
    }
}
