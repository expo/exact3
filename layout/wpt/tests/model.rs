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
pub struct FontStyle {
    pub ahem: bool,
    pub size: f32,
    pub weight: u16,
    line_height: LineHeight,
}

impl Default for FontStyle {
    fn default() -> Self {
        Self {
            ahem: false,
            size: 16.,
            weight: 400,
            line_height: LineHeight::Normal,
        }
    }
}

struct Resolved {
    css: String,
    font: FontStyle,
    display: Display,
    direction: Direction,
    float: FloatSide,
    clear: ClearSide,
    text_align: TextAlign,
    bidi: UnicodeBidi,
    hidden: bool,
    positioned: bool,
}

pub struct Case {
    tree: SimpleTree,
    pub nodes: Vec<NodeKey>,
    pub hidden: Vec<bool>,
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

fn compute(doc: &Document<'_>) -> Result<Vec<Resolved>, String> {
    let mut styles: Vec<Resolved> = vec![];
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
        let ahem = get("font-family").map_or(inherited.ahem, values::ahem_family);
        let weight = match get("font-weight") {
            Some("bold" | "700") => 700,
            Some("normal" | "400") => 400,
            _ => inherited.weight,
        };
        let initial_rem = styles.first().map_or(16., |root| root.font.size);
        let size = match get("font-size") {
            Some(value) => values::font_size(
                value,
                Units {
                    em: inherited.size,
                    rem: initial_rem,
                },
            )?,
            None => inherited.size,
        };
        let units = Units {
            em: size,
            rem: if index == 0 { size } else { initial_rem },
        };
        let line_height = get("line-height")
            .map(|v| LineHeight::compute(v, units))
            .transpose()?
            .unwrap_or(inherited.line_height);
        let font = FontStyle {
            ahem,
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
        if name == "body" || name == "p" || name == "figure" {
            for (index, side) in ["top", "right", "bottom", "left"].into_iter().enumerate() {
                let key = format!("margin-{side}");
                if !rules.contains_key(&key) {
                    let value = match name {
                        "body" => "8px".into(),
                        "figure" if index % 2 == 1 => "40px".into(),
                        _ if index % 2 == 0 => format!("{size}px"),
                        _ => "0px".into(),
                    };
                    emit(&key, &value);
                }
            }
        }
        let mut overflow = [Overflow::Visible; 2];
        for (name, value) in &rules {
            match name.as_str() {
                "display" | "direction" | "writing-mode" | "font-family" | "font-size"
                | "font-weight" | "line-height" | "float" | "clear" | "text-align"
                | "background" | "background-color" | "color" | "outline" | "outline-offset"
                | "unicode-bidi" => continue,
                "overflow-x" | "overflow-y" => {
                    overflow[usize::from(name == "overflow-y")] = match value.as_str() {
                        "hidden" => Overflow::Hidden,
                        "clip" => Overflow::Clip,
                        _ => Overflow::Visible,
                    };
                }
                "justify-items" if !grid(display) => {
                    if value != "normal" && !flex(display) {
                        return Err("property justify-items".into());
                    }
                    continue;
                }
                "justify-self" if !formatting_parent.is_some_and(|id| grid(styles[id].display)) => {
                    if !matches!(value.as_str(), "auto" | "normal")
                        && (!formatting_parent.is_some_and(|id| flex(styles[id].display))
                            || positioned)
                    {
                        return Err("property justify-self".into());
                    }
                    continue;
                }
                _ => (),
            }
            if name.starts_with("border-") && name.ends_with("-color") {
                continue;
            }
            let grid_parent = formatting_parent.is_some_and(|id| grid(styles[id].display));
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
                    value.clone()
                }
                "justify-content" | "align-content" | "align-items" | "align-self"
                | "justify-items" | "justify-self" => {
                    let position = value.strip_prefix("unsafe ").unwrap_or(value);
                    if position.starts_with("safe ")
                        || matches!(position, "self-start" | "self-end" | "left" | "right")
                    {
                        return Err(format!("value {name}"));
                    }
                    position.to_owned()
                }
                "flex-grow" | "flex-shrink" | "order" | "aspect-ratio" => value.clone(),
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
        if overflow[0] != overflow[1]
            || (matches!(name, "html" | "body") && overflow[0] != Overflow::Visible)
        {
            return Err("scrollbar geometry".into());
        }
        styles.push(Resolved {
            css,
            font,
            display,
            direction,
            float,
            clear,
            text_align,
            bidi,
            hidden,
            positioned,
        });
    }
    Ok(styles)
}

pub fn convert(doc: &Document<'_>, font: &Font<'_>) -> Result<Case, String> {
    let styles = compute(doc)?;
    let mut tree = SimpleTree::default();
    let mut computed: Vec<parity::Computed> = Vec::new();
    for (index, input) in styles.iter().enumerate() {
        let parent = doc.elements[index].parent.map(|id| &computed[id]);
        let mut style = parity::compute(&input.css, parent, &mut tree.calc)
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
                || input.positioned
                || input.float != FloatSide::None
                || input.display != Display::Block)
        {
            return Err("root placement".into());
        }
        style.style.float = input.float;
        style.style.clear = input.clear;
        style.text.font.weight = input.font.weight;
        style.text.font.font = FontId(index.try_into().unwrap());
        style.text.text_align = input.text_align;
        style.text.unicode_bidi = input.bidi;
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
    Ok(Case {
        tree,
        nodes,
        hidden,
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
        let verified_font = style.font.ahem && style.font.weight == 400 && self.doc.loads_ahem;
        if !style.hidden && !verified_font && !atomic(style.display)
            && node.children.iter().any(|child| matches!(child, Child::Element(id)
                if !self.styles[*id].hidden && !self.styles[*id].positioned
                    && self.styles[*id].float == FloatSide::None && inline(self.styles[*id].display)))
        {
            return Err("font".into());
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
    pub job: LayoutJob,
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
        let mut job = LayoutJob::new(1, 1, self.tree, registry);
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
