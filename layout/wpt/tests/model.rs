use crate::{
    ahem::{Ahem, Font, GlyphMetric},
    document::{default_display, metadata, Child, Document},
    parity,
    values::{self, LineHeight, Units},
    VIEWPORT,
};
use exact_layout::*;
use std::collections::BTreeMap;

#[derive(Clone, Copy)]
struct FontStyle {
    ahem: bool,
    monospace: bool,
    absolute_size: bool,
    size: f32,
    weight: u16,
    line_height: LineHeight,
}

impl FontStyle {
    fn ready(self, doc: &Document<'_>) -> bool {
        self.ahem && self.weight == 400 && doc.loads_ahem
    }
}

impl Default for FontStyle {
    fn default() -> Self {
        Self {
            ahem: false,
            monospace: false,
            absolute_size: false,
            size: 16.,
            weight: 400,
            line_height: LineHeight::Normal,
        }
    }
}

struct Resolved {
    css: String,
    reading: String,
    font: FontStyle,
    display: Display,
    direction: Direction,
    float: FloatSide,
    clear: ClearSide,
    text_align: TextAlign,
    bidi: UnicodeBidi,
    hidden: bool,
    positioned: bool,
    flex_item_keywords: FlexItemKeywords,
    grid_areas: Option<Vec<String>>,
    grid_line_names: [Option<exact_layout_grid::GridLineNames>; 2],
    grid_placement_raw: [[String; 2]; 2],
    inner_auto_overflow: [bool; 2],
}

pub struct Case {
    tree: SimpleTree,
    pub nodes: Vec<NodeKey>,
    pub hidden: Vec<bool>,
    /// Each element's computed style as the browser reads CSS, for the reading replay.
    pub reading: Vec<String>,
    /// The root or the body is right-to-left, so the viewport can scroll leftward.
    pub rtl: bool,
    /// Inner boxes using `overflow: auto` that must not overflow their scrollport.
    pub auto_overflow: Vec<(NodeKey, [bool; 2])>,
    shaper: Ahem,
    pub area: &'static str,
}

fn display_from(value: &str) -> Display {
    match value {
        "none" => Display::None,
        "block" => Display::Block,
        "inline" => Display::Inline,
        "inline-block" => Display::InlineBlock,
        "flex" => Display::Flex,
        "inline-flex" => Display::InlineFlex,
        "grid" => Display::Grid,
        "inline-grid" => Display::InlineGrid,
        "contents" => Display::Contents,
        _ => unreachable!(),
    }
}

pub fn display_name(display: Display) -> &'static str {
    match display {
        Display::None => "none",
        Display::Block => "block",
        Display::Inline => "inline",
        Display::InlineBlock => "inline-block",
        Display::Flex => "flex",
        Display::InlineFlex => "inline-flex",
        Display::Grid => "grid",
        Display::InlineGrid => "inline-grid",
        Display::Contents => "contents",
        _ => unreachable!(),
    }
}

fn blockify(display: Display) -> Display {
    match display {
        Display::Inline | Display::InlineBlock => Display::Block,
        Display::InlineFlex => Display::Flex,
        Display::InlineGrid => Display::Grid,
        other => other,
    }
}

fn flex(display: Display) -> bool {
    matches!(display, Display::Flex | Display::InlineFlex)
}
fn grid(display: Display) -> bool {
    matches!(display, Display::Grid | Display::InlineGrid)
}
fn atomic(display: Display) -> bool {
    flex(display) || grid(display)
}
fn inline(display: Display) -> bool {
    matches!(
        display,
        Display::Inline | Display::InlineBlock | Display::InlineFlex | Display::InlineGrid
    )
}

// HTML rendering §15.3.6, in the order font size and block margin.
fn heading(name: &str) -> Option<(f32, f32)> {
    Some(match name {
        "h1" => (2., 0.67),
        "h2" => (1.5, 0.83),
        "h3" => (1.17, 1.),
        "h4" => (1., 1.33),
        "h5" => (0.83, 1.67),
        "h6" => (0.67, 2.33),
        _ => return None,
    })
}

/// The style adapter's declarations, written as the browser parses them.
/// Every element states every property the converter models, so no user-agent
/// default or author sheet supplies a value the converter did not use.
fn browser_css(css: &str) -> String {
    let mut out = String::new();
    for declaration in css.split(';').filter(|d| !d.is_empty()) {
        let (name, value) = declaration.split_once(':').expect("adapter declaration");
        let name = match name
            .strip_prefix("border-")
            .and_then(|rest| rest.split_once('-'))
        {
            Some((kind @ ("width" | "style"), side)) => format!("border-{side}-{kind}"),
            _ => name.to_owned(),
        };
        let value = match (name.as_str(), value) {
            ("font-size", size) => format!("{size}px"),
            ("max-width" | "max-height", "auto") => "none".into(),
            _ => value.to_owned(),
        };
        out.push_str(&format!("{name}:{value};"));
    }
    out
}

fn overflow_name(value: Overflow) -> &'static str {
    match value {
        Overflow::Hidden => "hidden",
        Overflow::Clip => "clip",
        Overflow::Auto => "auto",
        _ => "visible",
    }
}

fn float_name(value: FloatSide) -> &'static str {
    match value {
        FloatSide::Left => "left",
        FloatSide::Right => "right",
        FloatSide::InlineStart => "inline-start",
        FloatSide::InlineEnd => "inline-end",
        _ => "none",
    }
}

fn clear_name(value: ClearSide) -> &'static str {
    match value {
        ClearSide::Left => "left",
        ClearSide::Right => "right",
        ClearSide::Both => "both",
        ClearSide::InlineStart => "inline-start",
        ClearSide::InlineEnd => "inline-end",
        _ => "none",
    }
}

fn align_name(value: TextAlign) -> &'static str {
    match value {
        TextAlign::End => "end",
        TextAlign::Left => "left",
        TextAlign::Right => "right",
        TextAlign::Center => "center",
        TextAlign::Justify => "justify",
        _ => "start",
    }
}

fn bidi_name(value: UnicodeBidi) -> &'static str {
    match value {
        UnicodeBidi::Embed => "embed",
        UnicodeBidi::Isolate => "isolate",
        UnicodeBidi::BidiOverride => "bidi-override",
        UnicodeBidi::IsolateOverride => "isolate-override",
        UnicodeBidi::Plaintext => "plaintext",
        _ => "normal",
    }
}

fn intrinsic_keyword(value: &str) -> Option<IntrinsicSizeKeyword> {
    match value {
        "min-content" => Some(IntrinsicSizeKeyword::MinContent),
        "max-content" => Some(IntrinsicSizeKeyword::MaxContent),
        "fit-content" => Some(IntrinsicSizeKeyword::FitContent),
        _ => None,
    }
}

fn keyword_css(kw: IntrinsicSizeKeyword) -> &'static str {
    match kw {
        IntrinsicSizeKeyword::MinContent => "min-content",
        IntrinsicSizeKeyword::MaxContent => "max-content",
        IntrinsicSizeKeyword::FitContent => "fit-content",
    }
}

fn parse_grid_line_value(
    value: &str,
    names: Option<&exact_layout_grid::GridLineNames>,
    end: bool,
) -> Result<GridLine, String> {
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
            .ok_or_else(|| "grid-line".to_owned());
    }
    if let Ok(line) = value.parse::<i32>() {
        return (line != 0)
            .then_some(GridLine::Line(line))
            .ok_or_else(|| "grid-line".to_owned());
    }
    names
        .ok_or_else(|| "grid-line".to_owned())?
        .resolve_edge(value, end)
        .map_err(str::to_owned)
}

fn compute(doc: &Document<'_>) -> Result<Vec<Resolved>, String> {
    let mut styles: Vec<Resolved> = vec![];
    let mut root_overflow = [Overflow::Visible; 2];
    for (index, cascade) in doc.cascades().enumerate() {
        let cascade = cascade?;
        let element = &doc.elements[index];
        let name = element.name.as_str();
        let parent = element.parent.map(|id| &styles[id]);
        let direction = match cascade
            .get("direction")
            .or_else(|| element.attrs.get("dir").map(String::as_str))
        {
            Some("ltr") => Direction::Ltr,
            Some("rtl") => Direction::Rtl,
            _ => parent.map_or(Direction::Ltr, |style| style.direction),
        };
        let rules = cascade.physical(direction == Direction::Rtl);
        if name == "br" && !rules.is_empty() {
            return Err("br style".into());
        }
        let get = |key: &str| rules.get(key).map(String::as_str);
        let inherited = parent.map_or(FontStyle::default(), |style| style.font);
        let family = get("font-family").or(matches!(name, "pre" | "code").then_some("monospace"));
        let ahem = family.map_or(inherited.ahem, values::ahem_family);
        let monospace = family.map_or(inherited.monospace, |value| value == "monospace");
        let heading = heading(name);
        let weight = match get("font-weight") {
            Some("bold" | "700") => 700,
            Some("normal" | "400") => 400,
            _ if heading.is_some() => 700,
            _ => inherited.weight,
        };
        let initial_rem = styles.first().map_or(16., |root| root.font.size);
        let authored_size = get("font-size");
        let absolute_size = inherited.absolute_size
            || authored_size.is_some_and(|v| v.ends_with("px") || v.ends_with("rem") || v == "0");
        let size = match authored_size {
            Some(value) => values::font_size(
                value,
                Units {
                    em: inherited.size,
                    rem: initial_rem,
                    ahem: inherited.ready(doc),
                },
            )?,
            None => inherited.size * heading.map_or(1., |(size, _)| size),
        };
        // The browser profile uses 16px proportional and 13px fixed defaults.
        let size = match (absolute_size, inherited.monospace, monospace) {
            (false, false, true) => size * (13. / 16.),
            (false, true, false) => size * (16. / 13.),
            _ => size,
        };
        let units = Units {
            em: size,
            rem: if index == 0 { size } else { initial_rem },
            ahem: ahem && weight == 400 && doc.loads_ahem,
        };
        let line_height = get("line-height")
            .map(|v| LineHeight::compute(v, units))
            .transpose()?
            .unwrap_or(inherited.line_height);
        let font = FontStyle {
            ahem,
            monospace,
            absolute_size,
            size,
            weight,
            line_height,
        };
        let mut display = get("display")
            .map(display_from)
            .unwrap_or_else(|| default_display(name).expect("admitted element"));
        if metadata(name) && display != Display::None {
            return Err("visible metadata element".into());
        }
        let positioned = matches!(get("position"), Some("fixed" | "absolute"));
        let float = match get("float") {
            Some("left") => FloatSide::Left,
            Some("right") => FloatSide::Right,
            Some("inline-start") => FloatSide::InlineStart,
            Some("inline-end") => FloatSide::InlineEnd,
            _ => FloatSide::None,
        };
        let clear = match get("clear") {
            Some("left") => ClearSide::Left,
            Some("right") => ClearSide::Right,
            Some("both") => ClearSide::Both,
            Some("inline-start") => ClearSide::InlineStart,
            Some("inline-end") => ClearSide::InlineEnd,
            _ => ClearSide::None,
        };
        let formatting_parent = element.parent;
        let atomic_parent = formatting_parent.is_some_and(|id| atomic(styles[id].display));
        let float = if positioned || atomic_parent {
            FloatSide::None
        } else {
            float
        };
        let clear = if atomic_parent {
            ClearSide::None
        } else {
            clear
        };
        if index == 0 || positioned || atomic_parent || float != FloatSide::None {
            display = blockify(display);
        }
        if display == Display::Contents {
            return Err("display contents".into());
        }
        if name == "body" && !matches!(display, Display::Block | Display::None) {
            return Err("body box".into());
        }
        let bidi = match get("unicode-bidi") {
            Some("normal") => UnicodeBidi::Normal,
            Some("embed") => UnicodeBidi::Embed,
            Some("isolate") => UnicodeBidi::Isolate,
            Some("bidi-override") => UnicodeBidi::BidiOverride,
            Some("isolate-override") => UnicodeBidi::IsolateOverride,
            Some("plaintext") => UnicodeBidi::Plaintext,
            _ if element.attrs.contains_key("dir")
                || (default_display(name) == Some(Display::Block)
                    && !matches!(name, "html" | "body")) =>
            {
                UnicodeBidi::Isolate
            }
            _ => UnicodeBidi::Normal,
        };
        let text_align = match get("text-align") {
            Some("start") => TextAlign::Start,
            Some("end") => TextAlign::End,
            Some("left") => TextAlign::Left,
            Some("right") => TextAlign::Right,
            Some("center") => TextAlign::Center,
            Some("justify") => TextAlign::Justify,
            _ => parent.map_or(TextAlign::Start, |style| style.text_align),
        };
        let hidden = display == Display::None || parent.is_some_and(|p| p.hidden);
        let mut css = String::new();
        let mut emit = |name: &str, value: &str| {
            css.push_str(name);
            css.push(':');
            css.push_str(value);
            css.push(';');
        };
        emit("display", display_name(display));
        emit("font-size", &size.to_string());
        emit("line-height", &font.line_height.css(font.size)?);
        emit(
            "direction",
            if direction == Direction::Ltr {
                "ltr"
            } else {
                "rtl"
            },
        );
        if matches!(name, "body" | "p" | "figure" | "pre") || heading.is_some() {
            for (index, side) in ["top", "right", "bottom", "left"].into_iter().enumerate() {
                let key = format!("margin-{side}");
                if !rules.contains_key(&key) {
                    let value = match name {
                        "body" => "8px".into(),
                        "figure" if index % 2 == 1 => "40px".into(),
                        _ if index % 2 == 0 => {
                            format!("{}px", size * heading.map_or(1., |(_, margin)| margin))
                        }
                        _ => "0px".into(),
                    };
                    emit(&key, &value);
                }
            }
        }
        if name == "pre" && get("white-space").is_none() {
            emit("white-space", "pre");
        }
        let mut overflow = [Overflow::Visible; 2];
        let mut flex_item_keywords = FlexItemKeywords::default();
        let mut grid_areas: Option<Vec<String>> = None;
        let mut grid_placement_raw = [
            ["auto".to_owned(), "auto".to_owned()],
            ["auto".to_owned(), "auto".to_owned()],
        ];
        let mut reading_extras = String::new();
        let mut scrollbar_gutter_stable = false;
        let mut scrollbar_width_none = false;
        let flex_parent = formatting_parent.is_some_and(|id| flex(styles[id].display));
        let grid_parent = formatting_parent.is_some_and(|id| grid(styles[id].display));
        let in_flow_flex_item = flex_parent && !positioned && display != Display::None;
        let flex_column = matches!(get("flex-direction"), Some("column" | "column-reverse"));
        for (name, value) in &rules {
            match name.as_str() {
                "display" | "direction" | "writing-mode" | "font-family" | "font-size"
                | "font-weight" | "line-height" | "float" | "clear" | "text-align"
                | "background" | "background-color" | "color" | "outline" | "outline-offset"
                | "unicode-bidi" | "z-index" => continue,
                "scrollbar-gutter" => {
                    scrollbar_gutter_stable = value == "stable";
                    continue;
                }
                "scrollbar-width" => {
                    scrollbar_width_none = value == "none";
                    if value == "thin" {
                        return Err("scrollbar geometry".into());
                    }
                    continue;
                }
                "grid-template-areas" => {
                    let rows = values::parse_grid_template_areas(value)
                        .ok_or_else(|| "value grid-template-areas".to_owned())?;
                    if !rows.is_empty() {
                        grid_areas = Some(rows);
                    }
                    continue;
                }
                "overflow-x" | "overflow-y" => {
                    overflow[usize::from(name == "overflow-y")] = match value.as_str() {
                        "hidden" => Overflow::Hidden,
                        "clip" => Overflow::Clip,
                        "auto" => Overflow::Auto,
                        _ => Overflow::Visible,
                    };
                    continue;
                }
                "justify-items" if !grid(display) => {
                    if value != "normal" && !flex(display) {
                        return Err("property justify-items".into());
                    }
                    continue;
                }
                "justify-self" if !grid_parent => {
                    if !matches!(value.as_str(), "auto" | "normal") && (!flex_parent || positioned)
                    {
                        return Err("property justify-self".into());
                    }
                    continue;
                }
                "width" | "height" | "flex-basis" => {
                    if let Some(kw) = intrinsic_keyword(value) {
                        if !in_flow_flex_item {
                            return Err(format!("value {name}"));
                        }
                        match name.as_str() {
                            "width" => flex_item_keywords.set_preferred(0, Some(kw)),
                            "height" => flex_item_keywords.set_preferred(1, Some(kw)),
                            "flex-basis" => flex_item_keywords.set_basis(Some(kw)),
                            _ => unreachable!(),
                        }
                        reading_extras.push_str(&format!("{name}:{};", keyword_css(kw)));
                        continue;
                    }
                }
                "grid-column-start" | "grid-column-end" | "grid-row-start" | "grid-row-end" => {
                    let axis = usize::from(name.starts_with("grid-row"));
                    let side = usize::from(name.ends_with("-end"));
                    grid_placement_raw[axis][side] = value.clone();
                    reading_extras.push_str(&format!("{name}:{value};"));
                    continue;
                }
                _ => (),
            }
            if name.starts_with("border-") && name.ends_with("-color") {
                continue;
            }
            let grid_alignment = (matches!(name.as_str(), "justify-self" | "align-self")
                && grid_parent)
                || (matches!(name.as_str(), "justify-items" | "align-items") && grid(display));
            let canonical = match name.as_str() {
                "grid-template-rows"
                | "grid-template-columns"
                | "grid-auto-rows"
                | "grid-auto-columns" => units.tracks(value)?,
                "row-gap" | "column-gap" if value == "normal" => "0px".into(),
                "max-width" | "max-height" if value == "none" => "auto".into(),
                "justify-content" | "align-content" | "align-items" | "align-self"
                | "justify-self" | "justify-items"
                    if grid_alignment =>
                {
                    value
                        .strip_prefix("first ")
                        .filter(|v| *v == "baseline")
                        .unwrap_or(value)
                        .to_owned()
                }
                "justify-content" | "align-content" | "align-items" | "align-self"
                | "justify-items" | "justify-self" => {
                    let value = value
                        .strip_prefix("first ")
                        .filter(|v| *v == "baseline")
                        .unwrap_or(value);
                    let position = value.strip_prefix("unsafe ").unwrap_or(value);
                    if position.starts_with("safe ") {
                        return Err(format!("value {name}"));
                    }
                    match name.as_str() {
                        "justify-content"
                            if flex(display) && matches!(position, "left" | "right") =>
                        {
                            if flex_column {
                                "start".to_owned()
                            } else {
                                let is_start = (position == "left") ^ (direction == Direction::Rtl);
                                if is_start { "start" } else { "end" }.to_owned()
                            }
                        }
                        "justify-content"
                            if grid(display) && matches!(position, "left" | "right") =>
                        {
                            let is_start = (position == "left") ^ (direction == Direction::Rtl);
                            if is_start { "start" } else { "end" }.to_owned()
                        }
                        "align-items"
                            if flex(display) && matches!(position, "self-start" | "self-end") =>
                        {
                            position.to_owned()
                        }
                        "align-self"
                            if flex_parent && matches!(position, "self-start" | "self-end") =>
                        {
                            position.to_owned()
                        }
                        _ if matches!(position, "self-start" | "self-end" | "left" | "right") => {
                            return Err(format!("value {name}"));
                        }
                        _ => position.to_owned(),
                    }
                }
                "flex-grow" | "flex-shrink" | "order" | "aspect-ratio" => value.clone(),
                "top" | "right" | "bottom" | "left" => units.translate_length(value, true)?,
                _ if name.starts_with("margin-") => units.translate_length(value, true)?,
                _ => units.translate(value)?,
            };
            let canonical_name = match name
                .strip_prefix("border-")
                .and_then(|rest| rest.rsplit_once('-'))
            {
                Some((side, kind)) => format!("border-{kind}-{side}"),
                None => name.clone(),
            };
            emit(&canonical_name, &canonical);
        }
        if scrollbar_gutter_stable && !scrollbar_width_none {
            return Err("scrollbar geometry".into());
        }
        let mut inner_auto_overflow = [false; 2];
        if name == "html" {
            root_overflow = overflow;
        } else if name != "body" || root_overflow != [Overflow::Visible; 2] {
            let computed = Overflow::computed_pair(overflow);
            if computed[0] == Overflow::Auto || computed[1] == Overflow::Auto {
                inner_auto_overflow =
                    [computed[0] == Overflow::Auto, computed[1] == Overflow::Auto];
            }
            if computed[0] == computed[1] {
                match computed[0] {
                    Overflow::Hidden => emit("overflow", "hidden"),
                    Overflow::Clip => emit("overflow", "clip"),
                    Overflow::Auto => emit("overflow", "auto"),
                    _ => (),
                }
            } else {
                emit("overflow-x", overflow_name(computed[0]));
                emit("overflow-y", overflow_name(computed[1]));
            }
        }
        if name == "body" && overflow != [Overflow::Visible; 2] && display == Display::None {
            return Err("scrollbar geometry".into());
        }
        let mut reading = browser_css(&css);
        if name == "html" || (name == "body" && root_overflow == [Overflow::Visible; 2]) {
            // The viewport takes this overflow; the browser propagates it the same way.
            for (axis, value) in ["overflow-x", "overflow-y"].into_iter().zip(overflow) {
                reading.push_str(&format!("{axis}:{};", overflow_name(value)));
            }
        }
        if let Some(rows) = &grid_areas {
            reading.push_str("grid-template-areas:");
            for (i, row) in rows.iter().enumerate() {
                if i > 0 {
                    reading.push(' ');
                }
                reading.push('"');
                reading.push_str(row);
                reading.push('"');
            }
            reading.push(';');
        }
        if scrollbar_gutter_stable {
            reading.push_str("scrollbar-gutter:stable;");
        }
        if scrollbar_width_none {
            reading.push_str("scrollbar-width:none;");
        }
        reading.push_str(&reading_extras);
        reading.push_str(&format!(
            "font-family:Ahem;font-weight:{};float:{};clear:{};text-align:{};unicode-bidi:{};",
            font.weight,
            float_name(float),
            clear_name(clear),
            align_name(text_align),
            bidi_name(bidi),
        ));
        styles.push(Resolved {
            css,
            reading,
            font,
            display,
            direction,
            float,
            clear,
            text_align,
            bidi,
            hidden,
            positioned,
            flex_item_keywords,
            grid_areas,
            grid_line_names: [None, None],
            grid_placement_raw,
            inner_auto_overflow,
        });
    }
    Ok(styles)
}

pub fn convert(doc: &Document<'_>, font: &Font<'_>) -> Result<Case, String> {
    let mut styles = compute(doc)?;
    let mut tree = SimpleTree::default();
    let mut computed: Vec<parity::Computed> = Vec::new();
    for index in 0..styles.len() {
        let parent_id = doc.elements[index].parent;
        let parent = parent_id.map(|id| &computed[id]);
        let mut style = parity::compute(&styles[index].css, parent, &mut tree.calc)
            .map_err(|reason| format!("style adapter {reason}"))?;
        if doc.inline_call
            && matches!(doc.elements[index].name.as_str(), "html" | "body")
            && !matches!(
                style.text.white_space,
                WhiteSpace::Normal | WhiteSpace::Nowrap
            )
        {
            return Err("script with trailing preserved whitespace".into());
        }
        if index == 0
            && (style.style.margin != [LengthValue::Px(0.); 4]
                || style.style.inset != [LengthValue::Auto; 4]
                || styles[index].positioned
                || styles[index].float != FloatSide::None
                || styles[index].display != Display::Block)
        {
            return Err("root placement".into());
        }
        style.style.float = styles[index].float;
        style.style.clear = styles[index].clear;
        style.style.flex_item_keywords = styles[index].flex_item_keywords;
        style.text.font.weight = styles[index].font.weight;
        style.text.font.font = FontId(index.try_into().unwrap());
        style.text.text_align = styles[index].text_align;
        style.text.unicode_bidi = styles[index].bidi;

        // Named lines from explicit templates + `grid-template-areas`.
        let mut line_names: [Option<exact_layout_grid::GridLineNames>; 2] = [None, None];
        for decl in styles[index].css.split(';').filter(|d| !d.is_empty()) {
            if let Some((k, v)) = decl.split_once(':') {
                if matches!(k, "grid-template-columns" | "grid-template-rows")
                    && v.contains(['[', ']'])
                {
                    let axis = usize::from(k == "grid-template-rows");
                    if let Ok((_, lines)) = exact_layout_grid::GridLineNames::split_template(v) {
                        line_names[axis] = Some(lines);
                    }
                }
            }
        }
        if let Some(rows) = &styles[index].grid_areas {
            let refs: Vec<&str> = rows.iter().map(String::as_str).collect();
            let [area_rows, area_cols] =
                exact_layout_grid::GridLineNames::from_areas(&refs).map_err(str::to_owned)?;
            let [row_count, col_count] = exact_layout_grid::GridLineNames::area_tracks(&refs);
            for (axis, (area_names, area_count)) in [(area_cols, col_count), (area_rows, row_count)]
                .into_iter()
                .enumerate()
            {
                match &mut line_names[axis] {
                    Some(existing) => existing.merge(&area_names),
                    None => line_names[axis] = Some(area_names),
                }
                let explicit = if axis == 0 {
                    &mut style.style.grid.columns
                } else {
                    &mut style.style.grid.rows
                };
                if area_count > explicit.len() {
                    if style.style.grid_container.auto_repeat[axis].is_some() {
                        return Err("grid-template-areas".into());
                    }
                    let auto_tracks = &mut style.style.grid_container.auto_tracks[axis];
                    let extra = area_count - explicit.len();
                    if auto_tracks.is_empty() {
                        explicit.resize(area_count, GridTrackSize::Auto);
                    } else {
                        for i in 0..extra {
                            explicit.push(auto_tracks[i % auto_tracks.len()].clone());
                        }
                        let shift = extra % auto_tracks.len();
                        auto_tracks.rotate_left(shift);
                    }
                }
            }
        }
        styles[index].grid_line_names = line_names;

        if let Some(pid) = parent_id.filter(|&pid| grid(styles[pid].display)) {
            for axis in 0..2 {
                let names = styles[pid].grid_line_names[axis].as_ref();
                let start = parse_grid_line_value(
                    &styles[index].grid_placement_raw[axis][0],
                    names,
                    false,
                )?;
                let end =
                    parse_grid_line_value(&styles[index].grid_placement_raw[axis][1], names, true)?;
                style.style.grid_item.placement[axis] = [start, end];
            }
        }
        computed.push(style);
    }
    let mut nodes = vec![NodeKey::default(); styles.len()];
    let mut glyphs = BTreeMap::new();
    let mut add = Build {
        doc,
        styles: &styles,
        computed: &computed,
        font,
        glyphs: &mut glyphs,
        tree: &mut tree,
        nodes: &mut nodes,
    };
    add.node(0, None)?;
    let winning_area =
        |f: fn(&Resolved) -> bool| styles.iter().any(|style| !style.hidden && f(style));
    let area = if winning_area(|s| s.positioned) {
        "positioned"
    } else if winning_area(|s| self::grid(s.display)) {
        "grid"
    } else if winning_area(|s| flex(s.display)) {
        "flex"
    } else {
        "block"
    };
    let sizes = styles.iter().map(|style| style.font.size).collect();
    let hidden = styles.iter().map(|style| style.hidden).collect();
    let reading = styles.iter().map(|style| style.reading.clone()).collect();
    let rtl = styles.iter().enumerate().any(|(index, style)| {
        matches!(doc.elements[index].name.as_str(), "html" | "body")
            && style.direction == Direction::Rtl
    });
    let auto_overflow = styles
        .iter()
        .enumerate()
        .filter(|(_, style)| {
            !style.hidden && (style.inner_auto_overflow[0] || style.inner_auto_overflow[1])
        })
        .map(|(i, style)| (nodes[i], style.inner_auto_overflow))
        .collect();
    Ok(Case {
        tree,
        nodes,
        hidden,
        reading,
        rtl,
        auto_overflow,
        area,
        shaper: Ahem::new(sizes, glyphs),
    })
}

struct Build<'a, 'doc, 'font> {
    doc: &'a Document<'doc>,
    styles: &'a [Resolved],
    computed: &'a [parity::Computed],
    font: &'a Font<'font>,
    glyphs: &'a mut BTreeMap<char, GlyphMetric>,
    tree: &'a mut SimpleTree,
    nodes: &'a mut [NodeKey],
}

fn css_whitespace(text: &str) -> bool {
    text.bytes()
        .all(|c| matches!(c, b' ' | b'\n' | b'\t' | b'\r'))
}

fn break_run(run: &str) -> bool {
    let bytes = run.as_bytes();
    bytes.first().is_some_and(u8::is_ascii_alphabetic)
        && bytes.last().is_some_and(u8::is_ascii_alphabetic)
        && bytes
            .iter()
            .all(|ch| ch.is_ascii_alphabetic() || *ch == b' ')
}

impl Build<'_, '_, '_> {
    fn subtree_has_text(&self, index: usize) -> bool {
        if self.styles[index].hidden {
            return false;
        }
        self.doc.elements[index]
            .children
            .iter()
            .any(|child| match child {
                Child::Text(t) => !css_whitespace(t),
                Child::Element(id) => self.subtree_has_text(*id),
            })
    }

    fn inline_neighbor<'a>(&self, children: impl Iterator<Item = &'a Child>) -> bool {
        children
            .filter_map(|child| match child {
                Child::Text(text) => (!css_whitespace(text)).then_some(true),
                Child::Element(id) => {
                    let style = &self.styles[*id];
                    (!style.hidden && !style.positioned && style.float == FloatSide::None)
                        .then_some(inline(style.display))
                }
            })
            .next()
            .unwrap_or(false)
    }

    fn break_text(
        &mut self,
        children: &[Child],
        key: NodeKey,
        style: &Resolved,
        white_space: WhiteSpace,
    ) -> Result<Option<String>, String> {
        let is_break = |id: usize| self.doc.elements[id].name == "br";
        if !children
            .iter()
            .any(|child| matches!(child, Child::Element(id) if is_break(*id)))
        {
            return Ok(None);
        }
        if !matches!(style.display, Display::Block | Display::InlineBlock)
            || style.direction != Direction::Ltr
            || white_space != WhiteSpace::Normal
        {
            return Err("br context".into());
        }
        let mut text = String::new();
        let mut needs_text = true;
        const OUTER_SPACE: [char; 4] = [' ', '\n', '\r', '\t'];
        for (i, child) in children.iter().enumerate() {
            match child {
                Child::Text(run) if needs_text => {
                    let mut run = run.as_str();
                    if i == 0 {
                        run = run.trim_start_matches(OUTER_SPACE);
                    }
                    if i + 1 == children.len() {
                        run = run.trim_end_matches(OUTER_SPACE);
                    }
                    if !break_run(run) {
                        return Err("br context".into());
                    }
                    text.push_str(run);
                }
                Child::Element(id) if !needs_text && is_break(*id) => {
                    // The text engine consumes a forced-break item at U+2028.
                    // The DOM element stays selectable and admits no box observations.
                    text.push('\u{2028}');
                    self.nodes[*id] = self.tree.insert(
                        Some(key),
                        BoxStyle {
                            display: Display::None,
                            ..Default::default()
                        },
                    );
                }
                _ => return Err("br context".into()),
            }
            needs_text = !needs_text;
        }
        if needs_text {
            return Err("br context".into());
        }
        Ok(Some(text))
    }

    fn node(&mut self, index: usize, parent: Option<NodeKey>) -> Result<(), String> {
        let node = &self.doc.elements[index];
        let style = &self.styles[index];
        let computed = &self.computed[index];
        let key = self.tree.insert(parent, computed.style.clone());
        self.nodes[index] = key;
        self.tree.set_text_style(key, computed.text.clone());
        let maintained_space = matches!(
            computed.text.white_space,
            WhiteSpace::Pre | WhiteSpace::PreWrap | WhiteSpace::PreLine | WhiteSpace::BreakSpaces
        );
        let verified_font = style.font.ready(self.doc);
        // An in-flow inline box takes part in its line with its own font's
        // metrics, even when it is empty.
        if !style.hidden && !verified_font && style.display == Display::Inline {
            return Err("font".into());
        }
        if !style.hidden && !verified_font && !atomic(style.display) {
            let line_height_zero = matches!(
                style.font.line_height,
                LineHeight::Factor(n) | LineHeight::Px(n) if n == 0.
            );
            let mut has_inline_atom = false;
            let mut has_inline_box = false;
            let mut atom_dominates = true;
            for child in &node.children {
                if let Child::Element(id) = child {
                    let cs = &self.styles[*id];
                    if !cs.hidden
                        && !cs.positioned
                        && cs.float == FloatSide::None
                        && inline(cs.display)
                    {
                        if cs.display == Display::Inline {
                            has_inline_box = true;
                        } else {
                            has_inline_atom = true;
                            if !(cs.font.ready(self.doc) && cs.font.size >= style.font.size) {
                                atom_dominates = false;
                            }
                        }
                    }
                }
            }
            if has_inline_box {
                return Err("font".into());
            }
            if has_inline_atom && !line_height_zero {
                let has_visible_text = node.children.iter().any(|child| {
                    matches!(child, Child::Text(t) if !css_whitespace(t) || maintained_space)
                });
                if has_visible_text {
                    return Err("font".into());
                }
                if !atom_dominates {
                    // Atomic-inline boxes with no sibling text still get a line strut
                    // from their parent unless every inline atom has a dominant Ahem
                    // font or there are no text nodes in the entire document's checked
                    // line. Refuse unless the parent line-box height cannot affect layout
                    // or an Ahem atomic inline dominates the strut.
                    let all_atoms_no_text = node.children.iter().all(|child| match child {
                        Child::Text(t) => css_whitespace(t) && !maintained_space,
                        Child::Element(id) => !self.subtree_has_text(*id),
                    });
                    if !all_atoms_no_text {
                        return Err("font".into());
                    }
                }
            }
        }
        let mut children = Vec::new();
        for child in &node.children {
            match child {
                Child::Element(id) if self.styles[*id].hidden => self.node(*id, Some(key))?,
                Child::Element(id) => children.push(Child::Element(*id)),
                Child::Text(text) if !style.hidden => match children.last_mut() {
                    Some(Child::Text(run)) => run.push_str(text),
                    _ => children.push(Child::Text(text.clone())),
                },
                Child::Text(_) => (),
            }
        }
        if let Some(text) = self.break_text(&children, key, style, computed.text.white_space)? {
            children = vec![Child::Text(text)];
        }
        let rendered_children = children
            .iter()
            .any(|child| matches!(child, Child::Element(_)));
        for (child_index, child) in children.iter().enumerate() {
            match child {
                Child::Element(id) => self.node(*id, Some(key))?,
                Child::Text(text) => {
                    let collapsible = css_whitespace(text) && !maintained_space;
                    if (atomic(style.display) && css_whitespace(text))
                        || (collapsible
                            && style.display != Display::Inline
                            && (!self.inline_neighbor(children[..child_index].iter().rev())
                                || !self.inline_neighbor(children[child_index + 1..].iter())))
                    {
                        continue;
                    }
                    if !verified_font {
                        return Err("font".into());
                    }
                    let synthetic_hyphen = text.contains('\u{ad}').then_some('\u{2010}');
                    for ch in text.chars().chain([' ']).chain(synthetic_hyphen) {
                        if self.glyphs.contains_key(&ch) {
                            continue;
                        }
                        let Some(glyph) = self.font.glyph(ch) else {
                            return Err("font missing glyph".into());
                        };
                        self.glyphs.insert(ch, glyph);
                    }
                    let owner = if rendered_children || atomic(style.display) {
                        let anon = self.tree.insert(
                            Some(key),
                            BoxStyle {
                                display: if atomic(style.display) {
                                    Display::Block
                                } else {
                                    Display::Inline
                                },
                                writing: computed.style.writing,
                                ..Default::default()
                            },
                        );
                        self.tree.set_text_style(anon, computed.text.clone());
                        anon
                    } else {
                        key
                    };
                    self.tree.set_text(owner, text.clone());
                }
            }
        }
        Ok(())
    }
}

pub struct LaidOut {
    pub job: LayoutSession,
    pub root: FragmentId,
}

impl Case {
    pub fn tree(&self) -> &SimpleTree {
        &self.tree
    }

    pub fn run(self) -> Result<LaidOut, LayoutRefusal> {
        let mut registry = SolverRegistry::new(exact_layout_block::block_factory);
        exact_layout_flex::register_flex(&mut registry);
        exact_layout_grid::register_grid(&mut registry);
        let metrics = self.shaper.clone();
        let registry = registry.with_configured_factory(move |question| match question.solver {
            Solver::Block => Some(Ok(Box::new(
                exact_layout_block::BlockFrame::new(&question.kind)
                    .with_font_services(Box::new(metrics.clone())),
            ))),
            _ => None,
        });
        let root = self.nodes[0];
        let mut shaper = self.shaper;
        let releases = LayoutReleases::default();
        let mut job = releases.into_job(1, 1, self.tree, registry);
        let mut space = ConstraintSpace::root(
            VIEWPORT.map(|px| Available::Definite(parity::unit(px))),
            EnvRevision(1),
        );
        space.writing = job.tree().style(root).writing;
        let solver = match job.tree().style(root).display {
            Display::Flex => Solver::Flex,
            Display::Grid => Solver::Grid,
            _ => Solver::Block,
        };
        job.start(root, space, solver)?;
        for _ in 0..100_000 {
            match job.step(&mut Budget::new(4096)) {
                Poll::Done(accepted) => {
                    return Ok(LaidOut {
                        job,
                        root: accepted.root,
                    })
                }
                Poll::NeedsShaping(batch) => {
                    for (ticket, input) in batch.requests {
                        job.deliver_shaping(ticket, Ok(shaper.shape(&input.request())))
                            .unwrap();
                    }
                }
                Poll::Yielded => (),
                Poll::Refused(reason) => return Err(reason),
            }
        }
        panic!("layout did not finish within 100000 steps")
    }
}
