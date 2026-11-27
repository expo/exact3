use crate::css::space;
use regex::Regex;
use std::sync::LazyLock;

type Declarations = Vec<(String, String)>;
const SIDES: [&str; 4] = ["top", "right", "bottom", "left"];
const BORDER_STYLES: &str = "none hidden dotted dashed solid double groove ridge inset outset";

fn one_of(value: &str, choices: &str) -> bool {
    choices
        .split_ascii_whitespace()
        .any(|choice| value == choice)
}

fn number(value: &str) -> Option<f32> {
    static NUMBER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^[+-]?(?:[0-9]*\.[0-9]+|[0-9]+)(?:[eE][+-]?[0-9]+)?$").unwrap()
    });
    NUMBER
        .is_match(value)
        .then(|| value.parse::<f32>().ok())
        .flatten()
        .filter(|n| n.is_finite() && n.abs() <= 1_000_000.)
}

fn dimension(value: &str) -> Option<(f32, &str)> {
    for unit in ["rem", "px", "em", "ex", "ch", "%"] {
        if let Some(value) = value.strip_suffix(unit) {
            return Some((number(value)?, unit));
        }
    }
    (number(value)? == 0.).then_some((0., "px"))
}

fn dim(value: &str, negative: bool) -> bool {
    dimension(value).is_some_and(|(n, _)| negative || n >= 0.)
}

fn length(value: &str, auto: bool, negative: bool) -> bool {
    (auto && value == "auto") || dim(value, negative)
}

fn split(value: &str, delimiter: impl Fn(char) -> bool) -> Option<Vec<&str>> {
    let mut parts = Vec::new();
    let mut depth: usize = 0;
    let mut start = 0;
    for (i, c) in value.char_indices() {
        if depth == 0 && delimiter(c) {
            parts.push(value[start..i].trim_matches(space));
            start = i + c.len_utf8();
        }
        match c {
            '(' => depth += 1,
            ')' => depth = depth.checked_sub(1)?,
            _ => (),
        }
    }
    parts.push(value[start..].trim_matches(space));
    (depth == 0).then_some(parts)
}

fn words(value: &str) -> Vec<&str> {
    split(value, space)
        .unwrap_or_default()
        .into_iter()
        .filter(|word| !word.is_empty())
        .collect()
}

fn color(value: &str) -> bool {
    matches!(value, "transparent" | "currentcolor")
        || cssparser::color::parse_named_color(value).is_ok()
        || value.strip_prefix('#').is_some_and(|hex| {
            matches!(hex.len(), 3 | 4 | 6 | 8) && hex.bytes().all(|n| n.is_ascii_hexdigit())
        })
}

fn border_width(value: &str) -> Option<&str> {
    match value {
        "thin" => Some("1px"),
        "medium" => Some("3px"),
        "thick" => Some("5px"),
        _ => dimension(value)
            .filter(|(n, unit)| *unit == "px" && *n >= 0. && n.fract() == 0.)
            .map(|_| value),
    }
}

fn border(value: &str) -> Option<(&str, &str)> {
    let (mut width, mut style, mut paint) = (None, None, None);
    let words = words(value);
    if words.is_empty() {
        return None;
    }
    for word in words {
        if let Some(w) = border_width(word).filter(|_| width.is_none()) {
            width = Some(w);
        } else if one_of(word, BORDER_STYLES) && style.is_none() {
            style = Some(word);
        } else if color(word) && paint.is_none() {
            paint = Some(word);
        } else {
            return None;
        }
    }
    Some((width.unwrap_or("3px"), style.unwrap_or("none")))
}

fn sides<'a>(values: &[&'a str]) -> Option<[&'a str; 4]> {
    Some(match *values {
        [a] => [a; 4],
        [a, b] => [a, b, a, b],
        [a, b, c] => [a, b, c, b],
        [a, b, c, d] => [a, b, c, d],
        _ => return None,
    })
}

fn side_name(property: &str, side: &str) -> String {
    match property {
        "inset" => side.into(),
        "border-style" | "border-width" | "border-color" => {
            format!("border-{side}-{}", &property[7..])
        }
        _ => format!("{property}-{side}"),
    }
}

pub fn physical(name: &str, rtl: bool) -> Option<String> {
    let (start, end) = if rtl {
        ("right", "left")
    } else {
        ("left", "right")
    };
    for (logical, physical) in [
        ("block-start", "top"),
        ("block-end", "bottom"),
        ("inline-start", start),
        ("inline-end", end),
    ] {
        for property in ["margin", "padding", "inset"] {
            if name == format!("{property}-{logical}") {
                return Some(side_name(property, physical));
            }
        }
        for kind in ["width", "style", "color"] {
            if name == format!("border-{logical}-{kind}") {
                return Some(format!("border-{physical}-{kind}"));
            }
        }
    }
    let (prefix, physical) = match name {
        "inline-size" => ("", "width"),
        "min-inline-size" => ("min-", "width"),
        "max-inline-size" => ("max-", "width"),
        "block-size" => ("", "height"),
        "min-block-size" => ("min-", "height"),
        "max-block-size" => ("max-", "height"),
        _ => return None,
    };
    Some(format!("{prefix}{physical}"))
}

fn grid_line(value: &str) -> bool {
    let max = exact_layout_grid::MAX_GRID_TRACKS as u32;
    value == "auto"
        || value.strip_prefix("span ").map_or_else(
            || {
                value
                    .parse::<i32>()
                    .is_ok_and(|n| (1..=max).contains(&n.unsigned_abs()))
            },
            |span| span.parse::<u32>().is_ok_and(|n| (1..=max).contains(&n)),
        )
}

fn font_family(value: &str) -> bool {
    value.split(',').all(|item| {
        matches!(
            item.trim_matches(space),
            "ahem" | "'ahem'" | "\"ahem\"" | "serif" | "sans-serif" | "monospace"
        )
    })
}

pub fn ahem_family(value: &str) -> bool {
    value
        .split(',')
        .next()
        .unwrap()
        .trim_matches(space)
        .trim_matches(['\'', '"'])
        .eq_ignore_ascii_case("ahem")
}

fn font_parts(value: &str) -> Option<Declarations> {
    static FONT: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:(normal|bold|400|700)[ \t\r\n\x0c]+)?([^/ \t\r\n\x0c]+)(?:[ \t\r\n\x0c]*/[ \t\r\n\x0c]*([^ \t\r\n\x0c]+))?[ \t\r\n\x0c]+(.+)$").unwrap()
    });
    let font = FONT.captures(value)?;
    let part = |i, default| font.get(i).map_or(default, |m| m.as_str());
    Some(vec![
        ("font-size".into(), font[2].into()),
        ("line-height".into(), part(3, "normal").into()),
        ("font-family".into(), font[4].into()),
        ("font-weight".into(), part(1, "normal").into()),
    ])
}

pub fn expand(name: &str, value: &str) -> Result<Declarations, String> {
    let name = match name.strip_prefix("-webkit-") {
        Some(
            alias @ ("align-content" | "align-items" | "align-self" | "justify-content" | "flex"
            | "flex-basis" | "flex-direction" | "flex-flow" | "flex-grow" | "flex-shrink"
            | "flex-wrap" | "order" | "box-sizing"),
        ) => alias,
        _ => name,
    };
    let bad = || format!("value {name}");
    if value.is_empty() || value.contains("/*") || value.contains('\\') {
        return Err(bad());
    }
    let value = value.to_ascii_lowercase();
    let value = match (name, value.as_str()) {
        ("display", "-webkit-flex") => "flex",
        ("display", "-webkit-inline-flex") => "inline-flex",
        _ => value.as_str(),
    };
    let mut out = Vec::new();
    let mut put = |key: &str, value: &str| out.push((key.to_owned(), value.to_owned()));
    let seq = words(value);
    match name {
        "margin" | "padding" | "inset" | "border-width" | "border-style" | "border-color" => {
            for (side, value) in SIDES.into_iter().zip(sides(&seq).ok_or_else(bad)?) {
                put(&side_name(name, side), value);
            }
        }
        "margin-block" | "margin-inline" | "padding-block" | "padding-inline" | "inset-block"
        | "inset-inline" => {
            let (a, b) = pair(&seq).ok_or_else(bad)?;
            put(&format!("{name}-start"), a);
            put(&format!("{name}-end"), b);
        }
        "border" | "border-top" | "border-right" | "border-bottom" | "border-left" => {
            let (width, style) = border(value).ok_or_else(bad)?;
            let specific = [name.strip_prefix("border-").unwrap_or_default()];
            let all = if specific[0].is_empty() {
                &SIDES[..]
            } else {
                &specific[..]
            };
            for side in all {
                put(&format!("border-{side}-width"), width);
                put(&format!("border-{side}-style"), style);
            }
        }
        "font" => out = font_parts(value).ok_or_else(bad)?,
        "flex-flow" => {
            let mut direction = None;
            let mut wrap = None;
            for word in seq {
                if one_of(word, "row row-reverse column column-reverse") && direction.is_none() {
                    direction = Some(word);
                } else if one_of(word, "wrap nowrap wrap-reverse") && wrap.is_none() {
                    wrap = Some(word);
                } else {
                    return Err(bad());
                }
            }
            if direction.is_none() && wrap.is_none() {
                return Err(bad());
            }
            put("flex-direction", direction.unwrap_or("row"));
            put("flex-wrap", wrap.unwrap_or("nowrap"));
        }
        "flex" => {
            let (grow, shrink, basis) = match seq.as_slice() {
                ["none"] => ("0", "0", "auto"),
                ["auto"] => ("1", "1", "auto"),
                ["initial"] => ("0", "1", "auto"),
                [g] if number(g).is_some() => (*g, "1", "0%"),
                [b] => ("1", "1", *b),
                [g, s] if number(s).is_some() => (*g, *s, "0%"),
                [g, b] => (*g, "1", *b),
                [g, s, b] => (*g, *s, *b),
                _ => return Err(bad()),
            };
            put("flex-grow", grow);
            put("flex-shrink", shrink);
            put("flex-basis", basis);
        }
        "gap" | "grid-gap" | "overflow" => {
            let (a, b) = pair(&seq).ok_or_else(bad)?;
            let (first, second) = if name == "overflow" {
                ("overflow-x", "overflow-y")
            } else {
                ("row-gap", "column-gap")
            };
            put(first, a);
            put(second, b);
        }
        "grid-column" | "grid-row" | "grid-area" => {
            let parts = split(value, |c| c == '/').ok_or_else(bad)?;
            let locations: &[&str] = match name {
                "grid-column" => &["grid-column-start", "grid-column-end"],
                "grid-row" => &["grid-row-start", "grid-row-end"],
                _ => &[
                    "grid-row-start",
                    "grid-column-start",
                    "grid-row-end",
                    "grid-column-end",
                ],
            };
            if parts.len() > locations.len() || parts.iter().any(|part| !grid_line(part)) {
                return Err(bad());
            }
            for (i, name) in locations.iter().enumerate() {
                put(name, parts.get(i).unwrap_or(&"auto"));
            }
        }
        "grid-template" | "grid" => {
            let parts = split(value, |c| c == '/').ok_or_else(bad)?;
            let (rows, columns) = match parts.as_slice() {
                ["none"] => ("none", "none"),
                [rows, columns] => (*rows, *columns),
                _ => return Err(bad()),
            };
            put("grid-template-rows", rows);
            put("grid-template-columns", columns);
            if name == "grid" {
                put("grid-auto-flow", "row");
                put("grid-auto-columns", "auto");
                put("grid-auto-rows", "auto");
            }
        }
        "place-items" | "place-self" | "place-content" => {
            let suffix = &name[6..];
            let (align, justify) = if validate(&format!("align-{suffix}"), value).is_ok() {
                (
                    value,
                    if value == "baseline" && suffix == "content" {
                        "start"
                    } else {
                        value
                    },
                )
            } else {
                pair(&seq).ok_or_else(bad)?
            };
            put(&format!("align-{suffix}"), align);
            put(&format!("justify-{suffix}"), justify);
        }
        "grid-row-gap" => put("row-gap", value),
        "grid-column-gap" => put("column-gap", value),
        _ => put(name, value),
    }
    for (name, value) in &mut out {
        let physical_name = physical(name, false).unwrap_or_else(|| name.clone());
        validate(&physical_name, value).map_err(|e| {
            if name == &physical_name {
                e
            } else {
                format!("value {name}")
            }
        })?;
        if physical_name.starts_with("border-") && physical_name.ends_with("-width") {
            *value = border_width(value).unwrap().into();
        }
    }
    Ok(out)
}

fn pair<'a>(words: &[&'a str]) -> Option<(&'a str, &'a str)> {
    match *words {
        [a] => Some((a, a)),
        [a, b] => Some((a, b)),
        _ => None,
    }
}

const ALIGN: &str = "start end center flex-start flex-end";
fn alignment(value: &str, position: &str, keywords: &str) -> bool {
    let prefixed = value
        .strip_prefix("safe ")
        .or_else(|| value.strip_prefix("unsafe "));
    let positional = |value| one_of(value, ALIGN) || one_of(value, position);
    match prefixed {
        Some(value) => positional(value),
        None => positional(value) || one_of(value, "normal stretch") || one_of(value, keywords),
    }
}
const DISTRIBUTE: &str = "space-around space-evenly space-between";
fn validate(name: &str, value: &str) -> Result<(), String> {
    let words = words(value);
    let valid = match name {
        "display" => one_of(
            value,
            "none block inline inline-block flex inline-flex grid inline-grid contents",
        ),
        "position" => one_of(value, "static relative absolute fixed"),
        "writing-mode" => {
            if value != "horizontal-tb" {
                return Err("writing mode".into());
            }
            true
        }
        "box-sizing" => one_of(value, "border-box content-box"),
        "direction" => one_of(value, "ltr rtl"),
        "float" => one_of(value, "none left right inline-start inline-end"),
        "clear" => one_of(value, "none left right both inline-start inline-end"),
        "width" | "height" | "min-width" | "min-height" | "flex-basis" => {
            length(value, true, false)
        }
        "max-width" | "max-height" => value == "none" || length(value, false, false),
        "top" | "right" | "bottom" | "left" => length(value, true, true),
        "aspect-ratio" => {
            let value = value.strip_prefix("auto ").unwrap_or(value);
            value == "auto"
                || value.split_once('/').map_or_else(
                    || number(value).is_some_and(|n| n > 0.),
                    |(a, b)| {
                        [a, b]
                            .into_iter()
                            .all(|v| number(v.trim_matches(space)).is_some_and(|n| n > 0.))
                    },
                )
        }
        "flex-direction" => one_of(value, "row row-reverse column column-reverse"),
        "flex-wrap" => one_of(value, "nowrap wrap wrap-reverse"),
        "flex-grow" | "flex-shrink" => number(value).is_some_and(|n| n >= 0.),
        "order" => value.parse::<i32>().is_ok(),
        "justify-content" => alignment(value, "left right", DISTRIBUTE),
        "align-content" => alignment(
            value,
            "",
            "space-around space-evenly space-between baseline",
        ),
        "align-items" => alignment(value, "self-start self-end", "baseline"),
        "align-self" => alignment(value, "self-start self-end", "auto baseline"),
        "justify-items" => alignment(value, "self-start self-end left right", "baseline"),
        "justify-self" => alignment(value, "self-start self-end left right", "auto baseline"),
        "grid-template-rows" | "grid-template-columns" => tracks(value, true),
        "grid-row-start" | "grid-row-end" | "grid-column-start" | "grid-column-end" => {
            grid_line(value)
        }
        "grid-auto-flow" => matches!(
            words.as_slice(),
            ["row"]
                | ["column"]
                | ["dense"]
                | ["row", "dense"]
                | ["column", "dense"]
                | ["dense", "row"]
                | ["dense", "column"]
        ),
        "grid-auto-rows" | "grid-auto-columns" => words.iter().all(|track| single_track(track)),
        "row-gap" | "column-gap" => value == "normal" || length(value, false, false),
        "overflow-x" | "overflow-y" => one_of(value, "visible hidden clip"),
        "font-family" => font_family(value),
        "font-weight" => one_of(value, "normal bold 400 700"),
        "font-size" => dim(value, false),
        "line-height" => {
            value == "normal" || number(value).is_some_and(|n| n >= 0.) || dim(value, false)
        }
        "white-space" => one_of(value, "normal nowrap pre pre-wrap pre-line break-spaces"),
        "unicode-bidi" => one_of(
            value,
            "normal embed isolate bidi-override isolate-override plaintext",
        ),
        "overflow-wrap" => one_of(value, "normal anywhere break-word"),
        "text-align" => one_of(value, "start end left right center justify"),
        "background" | "background-color" | "color" => color(value),
        "outline" => border(value).is_some(),
        "outline-offset" => dim(value, true),
        _ if SIDES.iter().any(|side| name == format!("margin-{side}")) => length(value, true, true),
        _ if SIDES.iter().any(|side| name == format!("padding-{side}")) => {
            length(value, false, false)
        }
        _ if SIDES
            .iter()
            .any(|side| name == format!("border-{side}-width")) =>
        {
            border_width(value).is_some()
        }
        _ if SIDES
            .iter()
            .any(|side| name == format!("border-{side}-style")) =>
        {
            one_of(value, BORDER_STYLES)
        }
        _ if SIDES
            .iter()
            .any(|side| name == format!("border-{side}-color")) =>
        {
            color(value)
        }
        _ => return Err(format!("property {name}")),
    };
    if valid && !words.is_empty() {
        Ok(())
    } else {
        Err(format!("value {name}"))
    }
}

fn track_function<'a>(value: &'a str, name: &str) -> Option<(&'a str, &'a str)> {
    let body = value
        .strip_prefix(name)?
        .strip_prefix('(')?
        .strip_suffix(')')?;
    match split(body, |c| c == ',')?.as_slice() {
        [a, b] => Some((a, b)),
        _ => None,
    }
}

fn track_breadth(value: &str, flex: bool) -> bool {
    one_of(value, "auto min-content max-content")
        || dim(value, false)
        || (flex
            && value
                .strip_suffix("fr")
                .and_then(number)
                .is_some_and(|n| n >= 0.))
}

fn single_track(value: &str) -> bool {
    if let Some((min, max)) = track_function(value, "minmax") {
        track_breadth(min, false) && track_breadth(max, true)
    } else {
        track_breadth(value, true)
    }
}

fn fixed_track(value: &str) -> bool {
    if let Some((min, max)) = track_function(value, "minmax") {
        dim(min, false) || dim(max, false)
    } else {
        dim(value, false)
    }
}

fn tracks(value: &str, explicit: bool) -> bool {
    if value == "none" {
        return explicit;
    }
    let tracks = words(value);
    let mut auto_repeats = 0;
    let valid = !tracks.is_empty()
        && tracks.iter().all(|track| {
            if let Some((count, list)) = track_function(track, "repeat") {
                if !explicit {
                    return false;
                }
                let count = count.trim_matches(space);
                let list = words(list);
                if list.is_empty() || !list.iter().all(|track| single_track(track)) {
                    return false;
                }
                if matches!(count, "auto-fill" | "auto-fit") {
                    auto_repeats += 1;
                    return list.iter().all(|track| fixed_track(track));
                }
                count
                    .parse::<usize>()
                    .is_ok_and(|n| n > 0 && n <= exact_layout_grid::MAX_GRID_TRACKS)
            } else {
                single_track(track)
            }
        });
    valid
        && match auto_repeats {
            0 => true,
            1 => tracks.iter().all(|track| {
                track_function(track, "repeat").map_or_else(
                    || fixed_track(track),
                    |(_, list)| words(list).iter().all(|track| fixed_track(track)),
                )
            }),
            _ => false,
        }
}

#[derive(Clone, Copy)]
pub struct Units {
    pub em: f32,
    pub rem: f32,
}

impl Units {
    pub fn px(self, n: f32, unit: &str) -> Result<f32, String> {
        let scale = match unit {
            "px" => 1.,
            "em" => self.em,
            "rem" => self.rem,
            "ch" | "ex" => return Err("font".into()),
            _ => return Err(format!("unit {unit}")),
        };
        let pixels = n * scale;
        bounded(pixels)
    }

    pub fn translate(self, value: &str) -> Result<String, String> {
        if let Some((n, unit)) = dimension(value) {
            return if unit == "%" {
                Ok(format!("{n}%"))
            } else {
                Ok(format!("{}px", self.px(n, unit)?))
            };
        }
        Ok(value.into())
    }

    pub fn tracks(self, value: &str) -> Result<String, String> {
        let mut out = Vec::new();
        for track in words(value) {
            out.push(if let Some((min, max)) = track_function(track, "minmax") {
                format!("minmax({}, {})", self.translate(min)?, self.translate(max)?)
            } else if let Some((count, list)) = track_function(track, "repeat") {
                format!("repeat({count}, {})", self.tracks(list)?)
            } else {
                self.translate(track)?
            });
        }
        Ok(out.join(" "))
    }
}

fn bounded(pixels: f32) -> Result<f32, String> {
    if pixels.is_finite() && pixels.abs() <= 1_000_000. {
        Ok(pixels)
    } else {
        Err("length out of range".into())
    }
}

pub fn font_size(value: &str, units: Units) -> Result<f32, String> {
    let (n, unit) = dimension(value).unwrap();
    if unit == "%" {
        bounded(units.em * (n / 100.))
    } else {
        units.px(n, unit)
    }
}

#[derive(Clone, Copy, Default)]
pub enum LineHeight {
    #[default]
    Normal,
    Factor(f32),
    Px(f32),
}
impl LineHeight {
    pub fn compute(value: &str, units: Units) -> Result<Self, String> {
        if value == "normal" {
            return Ok(Self::Normal);
        }
        if let Some(n) = number(value) {
            return Ok(Self::Factor(n));
        }
        font_size(value, units).map(Self::Px)
    }
    pub fn css(self, size: f32) -> Result<String, String> {
        let px = match self {
            Self::Normal => return Ok("normal".into()),
            Self::Factor(n) => n * size,
            Self::Px(n) => n,
        };
        Ok(format!("{}px", bounded(px)?))
    }
}
