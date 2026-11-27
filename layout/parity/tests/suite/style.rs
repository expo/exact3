use exact_layout::*;
use exact_layout_grid::MAX_GRID_TRACKS;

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
    track_list(v, table, None)
}

fn track_list(
    v: &str,
    table: &mut CalcTable,
    mut auto_repeat: Option<&mut Option<GridAutoRepeat>>,
) -> Result<Vec<GridTrackSize>, Missing> {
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
            let repeated = tracks(list.trim(), table)?;
            let count = count.trim();
            if matches!(count, "auto-fill" | "auto-fit") {
                let slot = auto_repeat.as_deref_mut().ok_or("grid-auto-repeat")?;
                if slot.is_some() || repeated.is_empty() {
                    return Err("grid-auto-repeat");
                }
                *slot = Some(GridAutoRepeat {
                    at: tracks_out.len(),
                    tracks: repeated,
                    fit: count == "auto-fit",
                });
                continue;
            }
            let count = count.parse::<usize>().map_err(|_| "grid-auto-repeat")?;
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
        _ if w.starts_with("fit-content(") => return Err("grid-fit-content-track"),
        _ if w.starts_with("minmax(") => {
            let (lo, hi) = track_pair(&w[7..w.len() - 1])?;
            GridTrackSize::MinMax(Box::new((
                track(lo.trim(), table)?,
                track(hi.trim(), table)?,
            )))
        }
        _ if w.starts_with("min(") => {
            let (a, b) = w[4..w.len() - 1].split_once(',').ok_or("grid-track")?;
            GridTrackSize::MinLength([length(a.trim(), table)?, length(b.trim(), table)?])
        }
        _ if w.ends_with("fr") => GridTrackSize::Fr(number(w.trim_end_matches("fr"))),
        _ => GridTrackSize::Length(length(w, table)?),
    })
}

fn track_pair(value: &str) -> Result<(&str, &str), Missing> {
    let mut depth = 0;
    for (index, ch) in value.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => return Ok((&value[..index], &value[index + 1..])),
            _ => (),
        }
    }
    Err("grid-track")
}

fn side(v: &str) -> Option<usize> {
    ["top", "right", "bottom", "left"]
        .iter()
        .position(|&s| s == v)
}

fn grid(display: Display) -> bool {
    matches!(display, Display::Grid | Display::InlineGrid)
}

fn grid_line(value: &str) -> Result<GridLine, Missing> {
    let value = value.trim();
    if value == "auto" {
        return Ok(GridLine::Auto);
    }
    if let Some(span) = value.strip_prefix("span ") {
        return span
            .parse()
            .ok()
            .filter(|&n| n > 0)
            .map(GridLine::Span)
            .ok_or("grid-placement-from-style");
    }
    value
        .parse()
        .ok()
        .filter(|&n| n != 0)
        .map(GridLine::Line)
        .ok_or("grid-placement-from-style")
}

fn grid_alignment(value: &str) -> Result<GridAlignment, Missing> {
    let safe = value.starts_with("safe ");
    let value = value
        .strip_prefix("safe ")
        .or_else(|| value.strip_prefix("unsafe "))
        .unwrap_or(value);
    let align = match value {
        "self-start" => return Ok(GridAlignment::SelfStart { safe }),
        "self-end" => return Ok(GridAlignment::SelfEnd { safe }),
        "left" => return Ok(GridAlignment::Left { safe }),
        "right" => return Ok(GridAlignment::Right { safe }),
        _ => {
            keyword!(value,AlignSelf,"auto"=>Auto,"normal"=>Normal,"stretch"=>Stretch,"start"=>Start,"end"=>End,"flex-start"=>FlexStart,"flex-end"=>FlexEnd,"center"=>Center,"baseline"=>Baseline)
        }
    };
    Ok(if safe {
        GridAlignment::Safe(align)
    } else {
        GridAlignment::Standard(align)
    })
}

pub struct Computed {
    pub style: BoxStyle,
    pub text: TextStyle,
}

pub fn compute(
    css: &str,
    parent: Option<&Computed>,
    table: &mut CalcTable,
) -> Result<Computed, Missing> {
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
    let mut align_self = "auto";
    let mut align_items = "normal";
    let mut grid_placement = [["auto"; 2]; 2];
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
                    Some(AspectRatio::new(number(w.trim()), number(h.trim())))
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
            "align-items" => align_items = v,
            "align-self" => align_self = v,
            "justify-items" => justify_items = v,
            "justify-self" => justify_self = v,
            "grid-template-columns" | "grid-template-rows" => {
                let axis = usize::from(name == "grid-template-rows");
                let repeat = &mut s.grid_container.auto_repeat[axis];
                *repeat = None;
                let list = track_list(v, table, Some(repeat))?;
                if axis == 0 {
                    s.grid.columns = list;
                } else {
                    s.grid.rows = list;
                }
            }
            "grid-auto-columns" | "grid-auto-rows" => {
                s.grid_container.auto_tracks[usize::from(name == "grid-auto-rows")] =
                    tracks(v, table)?;
            }
            "grid-auto-flow" => {
                s.grid_container.auto_flow = GridAutoFlow::default();
                for word in v.split_whitespace() {
                    match word {
                        "row" => s.grid_container.auto_flow.axis = GridFlowAxis::Row,
                        "column" => s.grid_container.auto_flow.axis = GridFlowAxis::Column,
                        "dense" => s.grid_container.auto_flow.packing = GridPacking::Dense,
                        _ => return Err("grid-auto-flow"),
                    }
                }
            }
            "grid-column" | "grid-row" => {
                let (start, end) = v.split_once('/').unwrap_or((v, "auto"));
                grid_placement[usize::from(name == "grid-row")] = [start, end];
            }
            "grid-column-start" | "grid-column-end" | "grid-row-start" | "grid-row-end" => {
                grid_placement[usize::from(name.starts_with("grid-row"))]
                    [usize::from(name.ends_with("-end"))] = v;
            }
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
            "appearance" if matches!(v, "auto" | "none") => (),
            "zoom" => return Err("zoom"),
            _ => panic!("unmapped CSS declaration {declaration}"),
        }
    }
    let grid_child = parent.is_some_and(|p| grid(p.style.display));
    if grid(s.display) {
        s.grid_container.justify_items = grid_alignment(justify_items)?;
        s.grid_container.align_items = grid_alignment(align_items)?;
    } else {
        s.align_items = keyword!(align_items,AlignItems,"normal"=>Normal,"stretch"=>Stretch,"start"=>Start,"end"=>End,"center"=>Center,"flex-start"=>FlexStart,"flex-end"=>FlexEnd,"baseline"=>Baseline);
    }
    if grid_child {
        s.grid_item.justify_self = grid_alignment(justify_self)?;
        s.grid_item.align_self = grid_alignment(align_self)?;
        for (out, [start, end]) in s.grid_item.placement.iter_mut().zip(grid_placement) {
            *out = [grid_line(start)?, grid_line(end)?];
        }
    } else {
        s.align_self = keyword!(align_self,AlignSelf,"auto"=>Auto,"normal"=>Normal,"stretch"=>Stretch,"start"=>Start,"end"=>End,"center"=>Center,"flex-start"=>FlexStart,"flex-end"=>FlexEnd,"baseline"=>Baseline);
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
    Ok(Computed { style: s, text: t })
}
