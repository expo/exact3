use exact_layout::*;
use exact_layout_grid::{GridItemStyle, GridPlacement, MAX_GRID_TRACKS};

pub type Missing = &'static str;

pub fn unit(value: f32) -> LayoutUnit {
    LayoutUnit::from_f32(value, Rounding::Trunc).unwrap()
}

macro_rules! keyword {
    ($value:expr, $ty:ident, $($key:literal => $variant:ident),+ ) => {
        match $value {
            $($key => $ty::$variant,)+
            _ => return Err("alignment-keyword"),
        }
    };
}

fn number(v: &str) -> f32 {
    v.trim_end_matches("px").parse().unwrap()
}

fn length(v: &str, table: &mut CalcTable) -> Result<LengthValue, Missing> {
    if let Some(body) = v.strip_prefix("calc(").and_then(|v| v.strip_suffix(')')) {
        let mut expression = CalcExpression {
            px: 0.,
            fraction: 0.,
        };
        let mut sign = 1.;
        for word in body.split_whitespace() {
            match word {
                "+" => sign = 1.,
                "-" => sign = -1.,
                _ => {
                    if let Some(p) = word.strip_suffix('%') {
                        expression.fraction += sign * p.parse::<f64>().map_err(|_| "calc")? / 100.;
                    } else {
                        expression.px += sign
                            * word
                                .trim_end_matches("px")
                                .parse::<f64>()
                                .map_err(|_| "calc")?;
                    }
                }
            }
        }
        return Ok(LengthValue::Calc(table.insert(expression)));
    }
    Ok(if v == "auto" {
        LengthValue::Auto
    } else if let Some(p) = v.strip_suffix('%') {
        LengthValue::Percent(number(p) / 100.)
    } else if let Ok(n) = v.trim_end_matches("px").parse() {
        LengthValue::Px(n)
    } else if v.contains('(') {
        return Err("calc");
    } else {
        return Err("keyword-size");
    })
}

fn tracks(v: &str, table: &mut CalcTable) -> Result<Vec<GridTrackSize>, Missing> {
    if v == "none" {
        return Ok(vec![]);
    }
    let mut depth = 0;
    let words = v.split(|c: char| {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => (),
        }
        depth == 0 && c.is_whitespace()
    });
    let mut tracks_out = Vec::new();
    for word in words.filter(|w| !w.is_empty()) {
        if let Some(body) = word
            .strip_prefix("repeat(")
            .and_then(|s| s.strip_suffix(')'))
        {
            let (count, list) = body.split_once(',').expect("repeat count and list");
            let count = count.parse::<usize>().map_err(|_| "grid-auto-repeat")?;
            let repeated = tracks(list.trim(), table)?;
            if repeated.len().saturating_mul(count) > MAX_GRID_TRACKS - tracks_out.len() {
                return Err("grid-track-limit");
            }
            for _ in 0..count {
                tracks_out.extend_from_slice(&repeated);
            }
        } else {
            if tracks_out.len() == MAX_GRID_TRACKS {
                return Err("grid-track-limit");
            }
            tracks_out.push(track(word, table)?);
        }
    }
    Ok(tracks_out)
}
fn track(w: &str, table: &mut CalcTable) -> Result<GridTrackSize, Missing> {
    Ok(match w {
        "auto" => GridTrackSize::Auto,
        "min-content" => GridTrackSize::MinContent,
        "max-content" => GridTrackSize::MaxContent,
        _ if w.starts_with("minmax(") => {
            let (lo, hi) = w[7..w.len() - 1].split_once(',').ok_or("grid-track")?;
            GridTrackSize::MinMax(Box::new((
                track(lo.trim(), table)?,
                track(hi.trim(), table)?,
            )))
        }
        _ if w.ends_with("fr") => GridTrackSize::Fr(number(w.trim_end_matches("fr"))),
        _ => GridTrackSize::Length(length(w, table)?),
    })
}

fn side(v: &str) -> Option<usize> {
    ["top", "right", "bottom", "left"]
        .iter()
        .position(|&s| s == v)
}

fn grid(display: Display) -> bool {
    matches!(display, Display::Grid | Display::InlineGrid)
}

enum GridLine {
    Auto,
    Line(i64),
    Span(i64),
}

fn grid_placement(value: &str, explicit: usize) -> Result<GridPlacement, Missing> {
    use GridLine::*;
    let line = |value: &str| -> Result<GridLine, Missing> {
        let value = value.trim();
        if value == "auto" {
            return Ok(Auto);
        }
        if let Some(span) = value.strip_prefix("span ") {
            let span = span
                .parse()
                .ok()
                .filter(|&n| n > 0)
                .ok_or("grid-placement-from-style")?;
            return Ok(Span(span));
        }
        let line: i64 = value
            .parse()
            .ok()
            .filter(|&n| n != 0)
            .ok_or("grid-placement-from-style")?;
        Ok(Line(if line < 0 {
            explicit as i64 + 1 + line
        } else {
            line - 1
        }))
    };
    let (start, end) = value.split_once('/').unwrap_or((value, "auto"));
    let (start, span) = match (line(start)?, line(end)?) {
        (Auto, Auto) => (None, 1),
        (Span(span), Auto) | (Auto, Span(span)) => (None, span),
        (Line(start), Auto) => (Some(start), 1),
        (Auto, Line(end)) => (Some(end.checked_sub(1).ok_or("grid-track-limit")?), 1),
        (Line(start), Line(end)) => (
            Some(start.min(end)),
            start
                .abs_diff(end)
                .max(1)
                .try_into()
                .map_err(|_| "grid-track-limit")?,
        ),
        (Line(start), Span(span)) => (Some(start), span),
        (Span(span), Line(end)) => (Some(end.checked_sub(span).ok_or("grid-track-limit")?), span),
        (Span(_), Span(_)) => return Err("grid-placement-from-style"),
    };
    let limit = MAX_GRID_TRACKS as i64;
    if span > limit
        || start.is_some_and(|start| {
            start < -limit
                || start >= limit
                || (start + span).max(explicit as i64) - start.min(0) > limit
        })
    {
        return Err("grid-track-limit");
    }
    Ok(GridPlacement {
        start: start.map(|n| n as i32),
        span: span as u32,
    })
}

fn grid_alignment(value: &str, parent: Direction, item: Direction) -> Result<AlignSelf, Missing> {
    let start = || {
        if parent == item {
            AlignSelf::Start
        } else {
            AlignSelf::End
        }
    };
    let end = || {
        if parent == item {
            AlignSelf::End
        } else {
            AlignSelf::Start
        }
    };
    Ok(match value.strip_prefix("unsafe ").unwrap_or(value) {
        "auto" => AlignSelf::Auto,
        "normal" => AlignSelf::Normal,
        "stretch" => AlignSelf::Stretch,
        "start" | "flex-start" => AlignSelf::Start,
        "end" | "flex-end" => AlignSelf::End,
        "center" => AlignSelf::Center,
        "self-start" => start(),
        "self-end" => end(),
        "left" if parent == Direction::Ltr => AlignSelf::Start,
        "right" if parent == Direction::Rtl => AlignSelf::Start,
        "left" | "right" => AlignSelf::End,
        "baseline" => AlignSelf::Baseline,
        _ => return Err("alignment-keyword"),
    })
}

pub fn grid_item(style: &Computed<'_>, parent: &Computed<'_>) -> Result<GridItemStyle, Missing> {
    if !grid(parent.style.display)
        || style.style.display == Display::None
        || matches!(style.style.position, Position::Absolute | Position::Fixed)
    {
        return Ok(GridItemStyle::default());
    }
    let value = if style.justify_self == "auto" {
        parent.justify_items
    } else {
        style.justify_self
    };
    let justify_self = if value == "normal" {
        AlignSelf::Auto
    } else {
        grid_alignment(
            value,
            parent.style.writing.direction,
            style.style.writing.direction,
        )?
    };
    let [column, row] = style.grid_placement;
    Ok(GridItemStyle {
        placement: [
            grid_placement(column, parent.style.grid.columns.len())?,
            grid_placement(row, parent.style.grid.rows.len())?,
        ],
        justify_self,
        ..Default::default()
    })
}

pub struct Computed<'a> {
    pub style: BoxStyle,
    pub text: TextStyle,
    justify_items: &'a str,
    justify_self: &'a str,
    grid_placement: [&'a str; 2],
}

pub fn compute<'a>(
    css: &'a str,
    parent: Option<&Computed<'_>>,
    table: &mut CalcTable,
) -> Result<Computed<'a>, Missing> {
    let mut s = BoxStyle {
        display: Display::Block,
        ..Default::default()
    };
    let mut t = TextStyle::default();
    if let Some(p) = parent {
        s.writing = p.style.writing;
        t = p.text.clone();
    }
    let mut widths = [3.; 4];
    let mut painted = [false; 4];
    let mut columns = [false; 2];
    let mut justify_items = "normal";
    let mut justify_self = "auto";
    let mut grid_placement = ["auto"; 2];
    for declaration in css.split(';').filter(|d| !d.is_empty()) {
        let (name, v) = declaration
            .split_once(':')
            .expect("malformed CSS declaration");
        match name {
            "display" => {
                s.display = match v {
                    "block" => Display::Block,
                    "inline" => Display::Inline,
                    "inline-block" => Display::InlineBlock,
                    "flex" => Display::Flex,
                    "inline-flex" => Display::InlineFlex,
                    "grid" => Display::Grid,
                    "inline-grid" => Display::InlineGrid,
                    "contents" => Display::Contents,
                    "none" => Display::None,
                    "table" | "inline-table" => return Err("table"),
                    "flow-root" if parent.is_none() => Display::Block,
                    "flow-root" => return Err("flow-root"),
                    _ => panic!("unrecognized display {v}"),
                }
            }
            "width" | "height" => s.size[usize::from(name == "height")] = length(v, table)?,
            "min-width" | "min-height" => {
                s.min_size[usize::from(name == "min-height")] = length(v, table)?
            }
            "max-width" | "max-height" => {
                s.max_size[usize::from(name == "max-height")] = length(v, table)?
            }
            "position" => {
                s.position = match v {
                    "relative" => Position::Relative,
                    "static" => Position::Static,
                    "absolute" => Position::Absolute,
                    "fixed" => Position::Fixed,
                    "sticky" => return Err("sticky"),
                    _ => panic!("position {v}"),
                }
            }
            "box-sizing" => {
                s.box_sizing =
                    keyword!(v,BoxSizing,"border-box"=>BorderBox,"content-box"=>ContentBox)
            }
            "direction" => s.writing.direction = keyword!(v,Direction,"ltr"=>Ltr,"rtl"=>Rtl),
            "aspect-ratio" => {
                let v = v.trim_start_matches("auto").trim();
                s.aspect_ratio = if v.is_empty() {
                    None
                } else {
                    let (w, h) = v.split_once('/').unwrap_or((v, "1"));
                    Some(number(w.trim()) / number(h.trim())).filter(|r| r.is_finite() && *r > 0.)
                };
            }
            "flex-direction" => {
                s.flex_direction = keyword!(v,FlexDirection,"row"=>Row,"row-reverse"=>RowReverse,"column"=>Column,"column-reverse"=>ColumnReverse)
            }
            "flex-wrap" => {
                s.flex_wrap =
                    keyword!(v,FlexWrap,"wrap"=>Wrap,"nowrap"=>Nowrap,"wrap-reverse"=>WrapReverse)
            }
            "flex-grow" => s.flex_grow = number(v),
            "flex-shrink" => s.flex_shrink = number(v),
            "flex-basis" => s.flex_basis = length(v, table)?,
            "order" => s.order = v.parse().unwrap(),
            "justify-content" => {
                s.justify_content = keyword!(v,JustifyContent,"normal"=>Normal,"stretch"=>Stretch,"start"=>Start,"end"=>End,"center"=>Center,"flex-start"=>FlexStart,"flex-end"=>FlexEnd,"space-around"=>SpaceAround,"space-evenly"=>SpaceEvenly,"space-between"=>SpaceBetween)
            }
            "align-content" => {
                s.align_content = keyword!(v,AlignContent,"normal"=>Normal,"stretch"=>Stretch,"start"=>Start,"end"=>End,"center"=>Center,"flex-start"=>FlexStart,"flex-end"=>FlexEnd,"space-around"=>SpaceAround,"space-evenly"=>SpaceEvenly,"space-between"=>SpaceBetween,"baseline"=>Baseline)
            }
            "align-items" => {
                s.align_items = keyword!(v,AlignItems,"normal"=>Normal,"stretch"=>Stretch,"start"=>Start,"end"=>End,"center"=>Center,"flex-start"=>FlexStart,"flex-end"=>FlexEnd,"baseline"=>Baseline)
            }
            "align-self" => {
                s.align_self = keyword!(v,AlignSelf,"auto"=>Auto,"normal"=>Normal,"stretch"=>Stretch,"start"=>Start,"end"=>End,"center"=>Center,"flex-start"=>FlexStart,"flex-end"=>FlexEnd,"baseline"=>Baseline)
            }
            "justify-items" => justify_items = v,
            "justify-self" => justify_self = v,
            "grid-template-columns" => s.grid.columns = tracks(v, table)?,
            "grid-template-rows" => s.grid.rows = tracks(v, table)?,
            "grid-column" | "grid-row" => grid_placement[usize::from(name == "grid-row")] = v,
            "gap" => s.gap = [length(v, table)?; 2],
            "column-gap" | "row-gap" => s.gap[usize::from(name == "row-gap")] = length(v, table)?,
            "overflow" | "overflow-x" | "overflow-y" => {
                let o = keyword!(v,Overflow,"visible"=>Visible,"hidden"=>Hidden,"scroll"=>Scroll,"auto"=>Auto,"clip"=>Clip);
                if name != "overflow-y" {
                    s.overflow[0] = o;
                }
                if name != "overflow-x" {
                    s.overflow[1] = o;
                }
            }
            "border-width" => widths = [number(v); 4],
            "border-style" => painted = [!matches!(v, "none" | "hidden"); 4],
            "padding" => s.padding = [length(v, table)?; 4],
            "margin" => s.margin = [length(v, table)?; 4],
            "font-size" => t.font.size = number(v),
            "line-height" => {
                t.line_height = match v {
                    "normal" => None,
                    _ if v.ends_with("px") => Some(unit(number(v))),
                    _ => Some(unit(number(v) * t.font.size)),
                }
            }
            "white-space" => {
                t.white_space = keyword!(v,WhiteSpace,"normal"=>Normal,"nowrap"=>Nowrap,"pre"=>Pre,"pre-wrap"=>PreWrap,"pre-line"=>PreLine,"break-spaces"=>BreakSpaces)
            }
            "overflow-wrap" => {
                t.overflow_wrap = keyword!(v,OverflowWrap,"normal"=>Normal,"anywhere"=>Anywhere,"break-word"=>BreakWord)
            }
            "column-count" | "column-width" => {
                columns[usize::from(name == "column-width")] = !matches!(v, "auto" | "0")
            }
            "column-fill" => (),
            "background-color" | "z-index" | "opacity" | "isolation" => (),
            // The kernel case reader passes none of these rows to layout.
            "translate" | "transform" | "scale" | "filter" | "backdrop-filter" | "rotate" => (),
            _ if name.starts_with("border-radius-") => (),
            _ if name.starts_with("padding-") => {
                s.padding[side(&name[8..]).unwrap()] = length(v, table)?
            }
            _ if name.starts_with("margin-") => {
                s.margin[side(&name[7..]).unwrap()] = length(v, table)?
            }
            _ if name.starts_with("border-width-") => {
                widths[side(&name[13..]).unwrap()] = number(v)
            }
            _ if name.starts_with("border-style-") => {
                painted[side(&name[13..]).unwrap()] = !matches!(v, "none" | "hidden")
            }
            _ if side(name).is_some() => s.inset[side(name).unwrap()] = length(v, table)?,
            // These constrain fragmentation only. A column count or width already
            // refuses that context, wherever it occurs in the case tree.
            "break-before" | "break-after" | "break-inside" | "widows" | "orphans" => (),
            "line-clamp" if v == "0" => (),
            "line-clamp" => return Err("line-clamp"),
            "zoom" => return Err("zoom"),
            _ => panic!("unmapped CSS declaration {declaration}"),
        }
    }
    if s.display == Display::Block && columns.into_iter().any(|active| active) {
        return Err("multicol");
    }
    if matches!(s.display, Display::Block | Display::InlineBlock) && justify_items != "normal" {
        return Err("justify-items-from-style");
    }
    if parent.is_some_and(|p| matches!(p.style.display, Display::Block | Display::InlineBlock))
        && !matches!(justify_self, "auto" | "normal")
    {
        return Err("justify-self-from-style");
    }
    if s.grid.columns.len() > MAX_GRID_TRACKS || s.grid.rows.len() > MAX_GRID_TRACKS {
        return Err("grid-track-limit");
    }
    let [x, y] = s.overflow;
    let computed = |axis, other| match (axis, other) {
        (_, Overflow::Visible | Overflow::Clip) => axis,
        (Overflow::Visible, _) => Overflow::Auto,
        (Overflow::Clip, _) => Overflow::Hidden,
        _ => axis,
    };
    s.overflow = [computed(x, y), computed(y, x)];
    let [top, right, bottom, left] =
        std::array::from_fn(|i| unit(if painted[i] { widths[i] } else { 0. }));
    s.border = LayoutSides {
        top,
        right,
        bottom,
        left,
    };
    Ok(Computed {
        style: s,
        text: t,
        justify_items,
        justify_self,
        grid_placement,
    })
}
