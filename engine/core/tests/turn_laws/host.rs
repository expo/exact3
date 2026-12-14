//! The turn laws' judge (LLP 1190 C5.1): a model host that starts from a full read and
//! applies each revision it takes through the revision's encoded bytes, and a fresh full
//! read of the session in the same record. The host keeps every field the bytes write and
//! the fresh read derives each from the session's settled state; after a take and an
//! acknowledgement the two are equal. Each paint is built by the rule a host that carries
//! no colour role publishes it by, and a revision that rule refuses is refused whole, so
//! the judge never holds a border that rule refuses and a read that holds one equals no
//! host.
use super::super::engine::{
    layout_seam::{Extended, LayoutOutput},
    scene_delta::{ReaderProjection, StringProperty},
    style_ir::{named::LeadingKind, BorderPaint, TypographyRows},
    CoreSession,
};
use alloc::{collections::BTreeMap, format, string::String, vec, vec::Vec};
use exact_kernel_style::{BorderStyle as B, Color, ColorValue, StyleProps};

/// Each side's painted width in points as bits and its light and dark colour, as a host
/// paints them, `None` where nothing is painted, or the refusal of a side whose colour is a
/// role.
pub type Paint = Result<Option<[(u32, u32, u32); 4]>, &'static str>;

/// What a host is given of a laid-out node: every field a record's layout writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame {
    /// The parent's slot and generation.
    pub parent: Option<(u32, u32)>,
    pub rect: [i32; 4],
    pub baseline: i32,
    /// The font size in points as bits: the precise size where the record has one.
    pub font: u32,
    /// The font size's word as the bytes carry it: layout units, or the precise size's bits.
    pub word: u32,
    pub color: u32,
    pub direction: u8,
    pub display: u8,
    /// The presentation's flags, alignment, appearance with the relative bit above it, and
    /// weight, where the record carries a presentation.
    pub presentation: Option<(u8, u8, u8, u16)>,
    /// Which of the font start's weight and leading were said, its weight and leading.
    pub start: Option<(u8, u16, u32)>,
    /// The face's mask, family, slant and numeric form and the dark ink, where the record
    /// carries a face or an ink beyond one colour.
    pub face: Option<(u8, u16, u8, u8, u32)>,
    /// The frame and baseline in points as bits, precise where the record carries them.
    pub points: [u32; 5],
    /// The first line's baseline in points as bits.
    #[cfg(exact_typography)]
    pub first_line: u32,
    /// The resolved border, where a side is painted.
    pub border: Option<BorderPaint>,
    pub paint: Paint,
    pub typography: TypographyRows,
    pub interactive: Option<bool>,
    pub scrollbar_width: u8,
    /// The scroll bounds, where the record carries them.
    pub bounds: Option<[i32; 7]>,
    /// The scroll port, left, top, width and height in points as bits, and the furthest
    /// offsets as bits.
    pub clip: ([u32; 4], [u64; 2]),
}

/// What a host is given of one node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Given {
    pub generation: u32,
    pub text: String,
    pub role: Option<u32>,
    pub level: Option<u32>,
    pub strings: Vec<Option<String>>,
    pub frame: Option<Frame>,
}

/// Every node a host holds, the root's order and each parent's, each child by its slot and
/// generation.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Scene {
    pub nodes: BTreeMap<u32, Given>,
    pub root: Vec<u32>,
    pub children: BTreeMap<u32, Vec<(u32, u32)>>,
}

const STRINGS: [StringProperty; 13] = [
    StringProperty::TestId,
    StringProperty::SemanticTag,
    StringProperty::NavigationKey,
    StringProperty::NavigationBack,
    StringProperty::Label,
    StringProperty::Value,
    StringProperty::RoleTokens,
    StringProperty::NavigationBar,
    StringProperty::NavigationScroll,
    StringProperty::Id,
    StringProperty::ImageSource,
    StringProperty::Href,
    StringProperty::Placeholder,
];

/// The border a host paints from a computed style, resolved as the kernel resolves it:
/// each painted side's width and colour, and the sides whose colour is a role.
fn resolved(style: &super::super::engine::style_ir::ComputedStyle) -> Option<BorderPaint> {
    let widths = style.painted_border();
    if widths == [0.; 4] {
        return None;
    }
    let mut source = StyleProps::default();
    let styles = style
        .border_style
        .map(|k| [B::None, B::Hidden, B::Solid, B::Inset, B::Dotted, B::Dashed][usize::from(k)]);
    [
        source.border_style_top,
        source.border_style_right,
        source.border_style_bottom,
        source.border_style_left,
    ] = styles;
    let current = if style.text.colour() && !style.text.role_ink() {
        let [light, dark] = style.text.ink(style.color, style.dark);
        ColorValue::LightDark(Color(light), Color(dark))
    } else {
        source.text_color
    };
    let mut paint = BorderPaint::default();
    for (i, c) in source.border_colors(current).into_iter().enumerate() {
        if widths[i] == 0. {
            continue;
        }
        paint.widths[i] = widths[i].to_bits();
        match c {
            ColorValue::Fixed(c) => paint.colours[i] = (c.0, c.0),
            ColorValue::LightDark(l, d) => paint.colours[i] = (l.0, d.0),
            _ => paint.roles |= 1 << i,
        }
    }
    Some(paint)
}

/// The bits a record states a named start's leading by.
fn leading(kind: LeadingKind) -> u8 {
    match kind {
        LeadingKind::Fallback => 0,
        LeadingKind::Shorthand => 2,
        LeadingKind::Number => 2 | 4,
        LeadingKind::Points => 2 | 8,
        LeadingKind::Normal => 2 | 16,
    }
}

/// The paint a product host builds from a border, by the rule it publishes one by.
fn painted(border: Option<BorderPaint>) -> Paint {
    let sides = border.unwrap_or_default().sides()?;
    Ok(sides.map(|s| s.map(|(w, light, dark)| (w.to_bits(), light, dark))))
}

/// Each node's settled record, as the next revision would compose it, by slot.
pub type Records = Vec<(u32, Option<LayoutOutput>, Option<Extended>)>;

/// The settled record of each node the reader holds: what the head compares.
pub fn records(s: &CoreSession) -> Records {
    let reader: ReaderProjection = s.reader();
    (0..reader.len())
        .map(|i| reader.node_at(i).unwrap().id)
        .map(|id| (id.slot, s.layout_output(id), s.layout_extended(id)))
        .collect()
}

/// A fresh full read: each node the reader holds, its frame and paint read from the
/// session's settled layout and computed style, and its clip from the scroll port.
pub fn read(s: &CoreSession) -> Scene {
    let reader: ReaderProjection = s.reader();
    let mut scene = Scene::default();
    for i in 0..reader.len() {
        let n = reader.node_at(i).unwrap();
        let frame = s.layout_output(n.id).map(|l| {
            let port = s.scroll_port(n.id).unwrap();
            let style = s.computed_style(n.id);
            let border = style.as_deref().and_then(resolved);
            let text = l.text;
            let shown = text != Default::default() || l.relative || l.appearance != 0;
            let ink = u8::from(text.role_ink()) << 3 | u8::from(text.paired_ink()) << 4;
            let face = text.face;
            let mask = u8::from(face.family != 0)
                | u8::from(face.slant != 0) << 1
                | u8::from(face.numeric != 0) << 2
                | ink;
            let flags = u8::from(text.font())
                | u8::from(text.colour()) << 1
                | u8::from(text.directed()) << 2
                | u8::from(text.own_weight()) << 3
                | u8::from(text.start != Default::default()) << 4
                | u8::from(text.size(0).to_bits() != 0) << 5
                | u8::from(text.aligned()) << 6
                | u8::from(mask != 0) << 7;
            let appearance = l.appearance | u8::from(l.relative) << 2;
            let start = text.start;
            Frame {
                parent: l.parent.map(|p| (p.slot, p.generation)),
                rect: [l.rect.x, l.rect.y, l.rect.width, l.rect.height],
                baseline: l.baseline,
                font: text.size(l.font_size).to_bits(),
                word: match text.size(0).to_bits() {
                    0 => l.font_size as u32,
                    precise => precise,
                },
                color: l.color,
                direction: l.direction as u8,
                display: l.display as u8,
                presentation: shown.then_some((flags, text.alignment, appearance, text.weight)),
                start: (shown && start != Default::default()).then_some((
                    u8::from(start.weight_said) | leading(start.leading_kind),
                    start.weight,
                    start.leading,
                )),
                face: (shown && mask != 0).then(|| {
                    let dark = if mask & 16 != 0 { l.dark } else { 0 };
                    (mask, face.family, face.slant, face.numeric, dark)
                }),
                points: l.points().map(f32::to_bits),
                #[cfg(exact_typography)]
                first_line: l.first_line(),
                border,
                paint: painted(border),
                typography: style
                    .as_ref()
                    .map_or_else(Default::default, |s| s.typography()),
                interactive: style.as_ref().and_then(|s| s.interactive()),
                scrollbar_width: s.layout_extended(n.id).map_or(0, |e| e.scrollbar_width),
                bounds: s.layout_extended(n.id).and_then(|e| e.scroll).map(|b| {
                    [
                        b.left,
                        b.top,
                        b.width,
                        b.height,
                        b.overflow_width,
                        b.overflow_height,
                        b.overflow_bottom,
                    ]
                }),
                clip: (
                    [port.left, port.top, port.width, port.height].map(f32::to_bits),
                    [port.horizontal_maximum, port.maximum].map(f64::to_bits),
                ),
            }
        });
        if frame.is_none_or(|f| f.parent.is_none()) {
            scene.root.push(n.id.slot);
        }
        let order = reader.child_order(n.id);
        if order.len() != 0 {
            let order = (0..order.len()).map(|i| order.get(i).unwrap());
            let order = order.map(|c| (c.slot, c.generation));
            scene.children.insert(n.id.slot, order.collect());
        }
        let strings = STRINGS.map(|p| n.properties.owned(p).unwrap());
        scene.nodes.insert(
            n.id.slot,
            Given {
                generation: n.id.generation,
                text: n.text.try_string().unwrap(),
                role: n.properties.role(),
                level: n.properties.heading_level(),
                strings: strings.into(),
                frame,
            },
        );
    }
    scene
}

/// One field a revision's bytes write: its record's tag, its name and where its bytes lie.
/// The reader names every byte it consumes, so the fields of a revision tile its bytes.
#[derive(Clone, Copy, Debug)]
pub struct Span {
    pub tag: u8,
    pub field: &'static str,
    pub at: usize,
    pub len: usize,
}

struct Bytes<'a> {
    data: &'a [u8],
    at: usize,
    tag: u8,
    spans: Vec<Span>,
}
impl<'a> Bytes<'a> {
    fn take(&mut self, field: &'static str, len: usize) -> Result<&'a [u8], String> {
        if self.data.len() < len {
            let early = len - self.data.len();
            return Err(format!("the delta ends {early} bytes early"));
        }
        let (head, tail) = self.data.split_at(len);
        let (tag, at) = (self.tag, self.at);
        self.spans.push(Span {
            tag,
            field,
            at,
            len,
        });
        (self.data, self.at) = (tail, at + len);
        Ok(head)
    }
    fn words<const N: usize>(&mut self, field: &'static str) -> Result<[u32; N], String> {
        let bytes = self.take(field, 4 * N)?;
        Ok(core::array::from_fn(|i| {
            u32::from_le_bytes(bytes[4 * i..4 * i + 4].try_into().unwrap())
        }))
    }
    fn u32(&mut self, field: &'static str) -> Result<u32, String> {
        Ok(self.words::<1>(field)?[0])
    }
    fn i32(&mut self, field: &'static str) -> Result<i32, String> {
        Ok(self.u32(field)? as i32)
    }
    fn u16(&mut self, field: &'static str) -> Result<u16, String> {
        Ok(u16::from_le_bytes(self.take(field, 2)?.try_into().unwrap()))
    }
    fn u8(&mut self, field: &'static str) -> Result<u8, String> {
        Ok(self.take(field, 1)?[0])
    }
    fn text(&mut self, field: &'static str, len: usize) -> Result<String, String> {
        let bytes = self.take(field, len)?.to_vec();
        String::from_utf8(bytes).map_err(|_| format!("the {field} is not UTF-8"))
    }
}

fn points(units: i32) -> f32 {
    units as f32 / 64.
}

/// One record's layout, every field it writes.
fn frame(r: &mut Bytes<'_>, raw: u8) -> Result<Frame, String> {
    let parent = (r.u32("parent")?, r.u32("parent generation")?);
    if parent.0 == u32::MAX && parent.1 != 0 {
        return Err(format!("a root's parent names generation {}", parent.1));
    }
    let rect = [r.i32("x")?, r.i32("y")?, r.i32("width")?, r.i32("height")?];
    let (baseline, font, color) = (r.i32("baseline")?, r.i32("font")?, r.u32("colour")?);
    let (direction, display) = (r.u8("direction")?, r.u8("display")?);
    let (mut presentation, mut start, mut face) = (None, None, None);
    if raw & 0x40 != 0 {
        let flags = r.u8("flags")?;
        let (alignment, appearance) = (r.u8("alignment")?, r.u8("appearance")?);
        presentation = Some((flags, alignment, appearance, r.u16("weight")?));
        if flags & 16 != 0 {
            let said = r.u8("said")?;
            start = Some((said, r.u16("start weight")?, r.u32("leading")?));
        }
        if flags & 128 != 0 {
            let mask = r.u8("face")?;
            let family = if mask & 1 != 0 { r.u16("family")? } else { 0 };
            let slant = if mask & 2 != 0 { r.u8("slant")? } else { 0 };
            let numeric = if mask & 4 != 0 { r.u8("numeric")? } else { 0 };
            let dark = if mask & 16 != 0 { r.u32("dark")? } else { 0 };
            face = Some((mask, family, slant, numeric, dark));
        }
    }
    let fixed = [rect[0], rect[1], rect[2], rect[3], baseline].map(|v| points(v).to_bits());
    let geometry = match raw & 0x20 != 0 {
        true => r.words::<5>("precise frame")?,
        false => fixed,
    };
    #[cfg(exact_typography)]
    let first_line = r.u32("first line")?;
    let (mut border, mut bounds) = (None, None);
    let mut typography = TypographyRows::default();
    let mut interactive = None;
    let mut scrollbar_width = 0;
    if raw & 0x10 != 0 {
        let extended = r.u8("extended")?;
        scrollbar_width = extended >> 4;
        if extended == 0 || scrollbar_width > 2 {
            return Err(format!("an extended byte {extended:#x}"));
        }
        if extended & 1 != 0 {
            let widths = r.words::<4>("widths")?;
            let c = r.words::<8>("colours")?;
            let colours = [(c[0], c[1]), (c[2], c[3]), (c[4], c[5]), (c[6], c[7])];
            let roles = r.u8("roles")?;
            border = Some(BorderPaint {
                widths,
                colours,
                roles,
            });
        }
        if extended & 2 != 0 {
            bounds = Some(r.words::<7>("bounds")?.map(|v| v as i32));
        }
        if extended & 4 != 0 {
            [typography.spacing, typography.clamp] = r.words::<2>("spacing and clamp")?;
            typography.whitespace = r.u8("whitespace")?;
            typography.overflow = r.u8("overflow")?;
            typography.decoration = r.u8("decoration")?;
        }
        if extended & 8 != 0 {
            interactive = Some(match r.u8("pointer events")? {
                0 => false,
                1 => true,
                byte => return Err(format!("invalid pointer events byte {byte}")),
            });
        }
    }
    let precise_size = presentation.is_some_and(|p| p.0 & 32 != 0);
    Ok(Frame {
        parent: (parent.0 != u32::MAX).then_some(parent),
        rect,
        baseline,
        font: if precise_size {
            font as u32
        } else {
            points(font).to_bits()
        },
        word: font as u32,
        color,
        direction,
        display,
        presentation,
        start,
        face,
        points: geometry,
        #[cfg(exact_typography)]
        first_line,
        border,
        paint: painted(border),
        typography,
        interactive,
        scrollbar_width,
        bounds,
        clip: clip(rect, bounds),
    })
}

/// The clip a host derives from a frame and the scroll bounds a record carries, as the
/// session's scroll port is derived from its row.
fn clip(rect: [i32; 4], bounds: Option<[i32; 7]>) -> ([u32; 4], [u64; 2]) {
    let [left, top, width, height, overflow_width, overflow_height, _] =
        bounds.unwrap_or([0, 0, rect[2], rect[3], rect[2], rect[3], rect[3]]);
    let horizontal = (f64::from(overflow_width) / 64. - f64::from(width) / 64.).max(0.);
    let maximum = (f64::from(overflow_height) / 64. - f64::from(height) / 64.).max(0.);
    (
        [left, top, width, height].map(|v| points(v).to_bits()),
        [horizontal, maximum].map(f64::to_bits),
    )
}

/// Whether a scene holds a paint a product host's publication refuses.
pub fn refused(scene: &Scene) -> Option<u32> {
    let refuses = |n: &Given| n.frame.is_some_and(|f| f.paint.is_err());
    scene
        .nodes
        .iter()
        .find(|(_, n)| refuses(n))
        .map(|(s, _)| *s)
}

impl Scene {
    /// Apply one encoded revision and return the fields its bytes write. A record this host
    /// cannot apply, or a paint a product host's publication refuses, refuses the revision
    /// whole and leaves the host as it was.
    pub fn apply(&mut self, bytes: &[u8]) -> Result<Vec<Span>, String> {
        let mut next = self.clone();
        let spans = next.decode(bytes)?;
        *self = next;
        Ok(spans)
    }
    fn decode(&mut self, bytes: &[u8]) -> Result<Vec<Span>, String> {
        let mut r = Bytes {
            data: bytes,
            at: 0,
            tag: 0,
            spans: vec![],
        };
        // The generation of each node this revision removes: its splices may still name it.
        let mut removed = BTreeMap::new();
        while let Some(&raw) = r.data.first() {
            r.tag = raw & 0x0f;
            r.u8("tag")?;
            let tag = raw & 0x0f;
            if tag == 9 {
                if raw != 9 {
                    return Err(format!("a child splice tagged {raw:#x}"));
                }
                let (parent, generation) = (r.u32("parent")?, r.u32("parent generation")?);
                let held = self.nodes.get(&parent).map(|n| n.generation);
                if held.or(removed.get(&parent).copied()) != Some(generation) {
                    return Err(format!("a child splice names {parent} at {generation}"));
                }
                let index = r.u32("index")? as usize;
                let (remove, count) = (r.u32("removed")? as usize, r.u32("count")?);
                let mut inserted = vec![];
                for _ in 0..count {
                    inserted.push((r.u32("child")?, r.u32("child generation")?));
                }
                let list = self.children.entry(parent).or_default();
                if index + remove > list.len() {
                    return Err(format!("a child splice past the end of {parent}"));
                }
                list.splice(index..index + remove, inserted);
                if list.is_empty() {
                    self.children.remove(&parent);
                }
                continue;
            }
            let (slot, generation) = (r.u32("slot")?, r.u32("generation")?);
            // Created, removed or updated; whether a layout record follows; whether the
            // record carries a root index.
            let (kind, layout, splice) = match tag {
                1 => (0, false, true),
                4 => (0, true, true),
                6 => (0, false, false),
                7 => (0, true, false),
                2 => (1, false, false),
                5 => (1, true, false),
                10 => (
                    1,
                    self.nodes.get(&slot).is_some_and(|n| n.frame.is_some()),
                    true,
                ),
                3 => (2, false, true),
                8 => (2, false, false),
                _ => return Err(format!("record tag {tag}")),
            };
            // Only a layout says what follows it, and a removal carries no fields.
            if !layout && raw & 0x70 != 0 || kind == 2 && raw & 0x80 != 0 {
                return Err(format!("record {slot} tagged {raw:#x}"));
            }
            if kind == 2 {
                if self.nodes.remove(&slot).map(|n| n.generation) != Some(generation) {
                    return Err(format!("removal of absent node {slot}"));
                }
                removed.insert(slot, generation);
                if splice {
                    let index = r.u32("root index")? as usize;
                    if self.root.get(index) != Some(&slot) {
                        return Err(format!("node {slot} is not at root index {index}"));
                    }
                    self.root.remove(index);
                }
                continue;
            }
            let len = r.u32("text length")? as usize;
            let text = r.text("text", len)?;
            let frame = match layout {
                true => Some(frame(&mut r, raw)?),
                false => None,
            };
            let (mut role, mut level, mut strings) = (None, None, vec![None; 13]);
            if raw & 0x80 != 0 {
                let mask = r.u16("mask")?;
                if mask & !0x7fff != 0 {
                    return Err(format!("a property mask {mask:#x}"));
                }
                if mask & 1 != 0 {
                    role = Some(r.u32("role")?);
                }
                if mask & 2 != 0 {
                    level = Some(r.u32("level")?);
                }
                for (bit, string) in strings.iter_mut().enumerate() {
                    if mask & (4 << bit) != 0 {
                        let len = r.u32("string length")? as usize;
                        *string = Some(r.text("string", len)?);
                    }
                }
            }
            let given = Given {
                generation,
                text,
                role,
                level,
                strings,
                frame,
            };
            if kind == 0 {
                if self.nodes.insert(slot, given).is_some() {
                    return Err(format!("node {slot} created twice"));
                }
            } else {
                match self.nodes.get_mut(&slot) {
                    Some(n) if n.generation == generation => *n = given,
                    _ => return Err(format!("update of absent node {slot}")),
                }
            }
            if splice {
                let index = r.u32("root index")? as usize;
                if index > self.root.len() {
                    return Err(format!("node {slot} placed past the root's end"));
                }
                self.root.insert(index, slot);
            }
        }
        if let Some(slot) = refused(self) {
            return Err(format!("publication refuses node {slot}'s paint"));
        }
        Ok(r.spans)
    }
}

/// Each field a revision's bytes write, by its record's tag and its name: how many of its
/// bits were altered, and how many of those alterations the judge saw.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Altered(pub BTreeMap<(u8, &'static str), (usize, usize)>);
impl core::fmt::Debug for Altered {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{} fields", self.0.len())
    }
}

/// Alter each bit of each field `bytes` write, one at a time, and apply the altered revision
/// to `held`, which the bytes as written bring to `read`: the judge sees each alteration if
/// it refuses the revision or the host it leaves differs from `read`.
pub fn alter(held: &Scene, bytes: &[u8], read: &Scene, altered: &mut Altered) {
    let spans = held.clone().decode(bytes).unwrap();
    let mut copy = bytes.to_vec();
    for span in spans {
        let count = altered.0.entry((span.tag, span.field)).or_default();
        for at in span.at..span.at + span.len {
            for bit in 0..8 {
                copy[at] ^= 1 << bit;
                let mut host = held.clone();
                let seen = host.decode(&copy).is_err() || difference(&host, read).is_some();
                copy[at] ^= 1 << bit;
                *count = (count.0 + 1, count.1 + usize::from(seen));
            }
        }
    }
}

/// The first node whose record differs between two scenes, or the order that differs. A
/// scene that holds a paint publication refuses equals none.
pub fn difference(host: &Scene, read: &Scene) -> Option<String> {
    for (name, scene) in [("the host", host), ("a read", read)] {
        if let Some(slot) = refused(scene) {
            return Some(format!(
                "{name} holds node {slot}, whose paint publication refuses"
            ));
        }
    }
    for (slot, n) in &read.nodes {
        match host.nodes.get(slot) {
            Some(h) if h == n => {}
            h => {
                return Some(format!(
                    "node {slot}: the host holds {h:?}, a read gives {n:?}"
                ))
            }
        }
    }
    if let Some(slot) = host.nodes.keys().find(|s| !read.nodes.contains_key(s)) {
        return Some(format!("the host holds node {slot}, which a read does not"));
    }
    if host.root != read.root {
        return Some(format!(
            "the root's order {:?}, not {:?}",
            host.root, read.root
        ));
    }
    // A removed parent's order is emptied by the splices of the revision that removes it.
    let (h, r) = (&host.children, &read.children);
    (h != r).then(|| format!("child orders {h:?}, not {r:?}"))
}
