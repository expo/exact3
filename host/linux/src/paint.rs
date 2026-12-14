//! The scene painted into a frame (LLP 1231 D3). One walk over the applied snapshot and
//! its companion: it holds no tree of its own and asks the engine nothing (P12).
//!
//! What an author wrote is painted as written. What a control leaves unsaid is drawn
//! plainly, as a small display's own interface draws it: black ink on a white ground, a
//! one pixel frame, and the control the keys are on shown with ink and ground swapped.

use crate::font;
use crate::frame::{faded, inner, Clip, Frame, Picture, Radii, Rect, SQUARE};
use exact_core_engine::{TerminalCompanion, TerminalNodeMeta};
use exact_scene::text::WhiteSpace;
use exact_scene::{flag, state, Authored, ClipRect, Font, Heading, Kind, Paint, PaintOrder};
use exact_scene::{Snapshot, Text, TextColour, TextStyle};
use std::collections::HashMap;

/// The display's ground and ink, and the pair a disabled control is drawn in.
pub const GROUND: u32 = 0xffff_ffff;
pub const INK: u32 = 0x0000_00ff;
pub const DISABLED_GROUND: u32 = 0xcccc_ccff;
pub const DISABLED_INK: u32 = 0x9999_99ff;
/// The wash an open dialog puts over what is behind it.
pub const SCRIM: u32 = 0xffff_ffbf;
/// The corner a control's own frame is drawn with, and the gap inside a field's frame.
const CONTROL_RADII: Radii = [(3, 3); 4];
const FIELD_PAD: i32 = 3;

/// A node that a key can reach, where the frame shows it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Control {
    pub node: u32,
    /// Its whole box at the scroll offsets painted, which may reach outside `clip`.
    pub rect: Rect,
    /// What its clipping ancestors let through.
    pub clip: Rect,
}

/// A scrolling box: its port on the display, and its content's height and painted offset.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scroller {
    pub node: u32,
    pub port: Rect,
    pub content: f32,
    pub offset: f32,
}

/// One painted frame, with what input is aimed at while it is shown.
#[derive(Clone, Debug)]
pub struct Painted {
    pub frame: Frame,
    /// Every pressable, editable or focusable node shown that is not inert, enabled or
    /// not, in paint order: a later one is above an earlier one.
    pub controls: Vec<Control>,
    pub scrollers: Vec<Scroller>,
    /// How many scene nodes the walk painted or passed through.
    pub visited: usize,
}

/// What a frame is painted from: one applied revision and the host's presentation state.
pub struct View<'a> {
    pub snapshot: &'a Snapshot,
    pub companion: &'a TerminalCompanion,
    /// Each scroller's offset down its content, in pixels.
    pub scroll: &'a HashMap<u32, f32>,
    /// The control the keys are on, where that is shown.
    pub focus: Option<u32>,
    /// The field that takes each key as it is typed: its caret is drawn.
    pub caret: Option<u32>,
    /// A field's text as last typed, until the engine publishes it.
    pub typed: &'a HashMap<u32, String>,
    /// The picture the app last gave for each image source.
    pub pictures: &'a HashMap<String, Picture>,
    pub size: (u32, u32),
}

/// What a subtree inherits from above it.
#[derive(Clone, Copy)]
struct Inherited {
    origin: (f32, f32),
    clip: Clip,
    ink: u32,
    alpha: u32,
}

pub fn paint(view: &View<'_>) -> Painted {
    paint_with(view, &mut |_, _, _| false)
}

/// Offer a face to the platform at its final position before drawing its fallback.
pub(crate) fn paint_with(
    view: &View<'_>,
    native: &mut impl FnMut(u32, Kind, Rect) -> bool,
) -> Painted {
    let mut out = Painted {
        frame: Frame::new(view.size.0, view.size.1, GROUND),
        controls: Vec::new(),
        scrollers: Vec::new(),
        visited: 0,
    };
    let bounds = out.frame.bounds();
    let whole = Inherited {
        origin: (0.0, 0.0),
        clip: Clip::to(bounds),
        ink: INK,
        alpha: 255,
    };
    for &root in view.snapshot.roots() {
        node(view, &mut out, root, whole, false, native);
    }
    for dialog in open_dialogs(view) {
        let Some(record) = view.snapshot.item(dialog).map(|item| item.node) else {
            continue;
        };
        // What is behind an open dialog takes no input while it is open.
        out.controls.clear();
        out.scrollers.clear();
        out.frame.fill(bounds, SQUARE, whole.clip, SCRIM);
        // The dialog is centred on the display, wherever layout left its box.
        let centre = |side: u32, length: f32| ((side as f32 - length) / 2.0).max(0.0).round();
        let origin = (
            centre(view.size.0, record.width) - record.x,
            centre(view.size.1, record.height) - record.y,
        );
        node(
            view,
            &mut out,
            dialog,
            Inherited { origin, ..whole },
            true,
            native,
        );
    }
    out
}

/// The open dialogs' nodes, in the order they were opened.
fn open_dialogs(view: &View<'_>) -> Vec<u32> {
    let named = |id: &String| {
        let mut nodes = view.companion.nodes.iter();
        nodes
            .find(|(_, m)| m.id.as_ref() == Some(id))
            .map(|(&node, _)| node)
    };
    view.companion
        .open_modals
        .iter()
        .filter_map(named)
        .collect()
}

fn is_dialog(meta: Option<&TerminalNodeMeta>) -> bool {
    meta.is_some_and(|m| m.semantic_tag.as_deref() == Some("dialog"))
}

fn node(
    view: &View<'_>,
    out: &mut Painted,
    id: u32,
    from: Inherited,
    in_dialog: bool,
    native: &mut impl FnMut(u32, Kind, Rect) -> bool,
) {
    let snapshot = view.snapshot;
    let Some(item) = snapshot.item(id) else {
        return;
    };
    let meta = view.companion.nodes.get(&id);
    // A covered entry is under the one shown; a dialog is painted when open, above the rest.
    if snapshot.navigation_covered(id) || (!in_dialog && is_dialog(meta)) {
        return;
    }
    out.visited += 1;
    let record = item.node;
    let origin = (from.origin.0 + record.x, from.origin.1 + record.y);
    let rect = Rect::snap(origin.0, origin.1, record.width, record.height);
    let alpha =
        (from.alpha as f32 * meta.map_or(1.0, |m| m.opacity.clamp(0.0, 1.0))).round() as u32;
    let kind = Kind::of(record.kind).unwrap_or(Kind::Box);
    let own_ink = snapshot
        .row::<TextColour>(id)
        .map(|(colour, _)| colour.light);
    let ink = own_ink.unwrap_or(from.ink);
    // The corners of the node's own shape, and its padding edge if it has a border.
    let (mut radii, mut padding) = (SQUARE, (rect, SQUARE));
    if let Some((paint, _)) = snapshot.row::<Paint>(id) {
        radii = corners(paint);
        padding = boxed(&mut out.frame, paint, rect, radii, from.clip, alpha);
    }
    let source = meta.and_then(|m| m.image_source.as_deref());
    if let Some(picture) = source.and_then(|source| view.pictures.get(source)) {
        out.frame.picture(picture, rect, from.clip);
    }
    let delegated = native(id, kind, rect);
    if kind.drawn_by_role() && !delegated {
        let disabled = record.flags & flag::DISABLED != 0;
        radii = face(view, out, id, kind, rect, from.clip, alpha, disabled);
    } else if kind == Kind::Text && !delegated {
        if let Some((_, text)) = snapshot.row::<Text>(id) {
            lines(
                view,
                &mut out.frame,
                id,
                text,
                rect,
                from.clip,
                faded(ink, alpha),
            );
        }
    }
    let reachable = flag::PRESSABLE | flag::EDITABLE | flag::FOCUSABLE;
    if record.flags & reachable != 0 && !snapshot.inert(id) {
        out.controls.push(Control {
            node: id,
            rect,
            clip: from.clip.rect,
        });
    }
    if !kind.drawn_by_role() {
        let mut below = Inherited {
            origin,
            ink,
            alpha,
            ..from
        };
        if let Some((clip, _)) = snapshot.row::<ClipRect>(id) {
            let port = Rect::snap(
                origin.0 + clip.x,
                origin.1 + clip.y,
                clip.width,
                clip.height,
            );
            below.clip = from.clip.within(port);
            // Rounded corners clip at the padding edge they round.
            if padding.1 != SQUARE {
                below.clip.round = Some(padding);
            }
        }
        if record.flags & flag::SCROLLS != 0 {
            let content = meta.and_then(|m| m.content_bottom).unwrap_or(record.height);
            let most = (content - record.height).max(0.0);
            let offset = view
                .scroll
                .get(&id)
                .copied()
                .unwrap_or(0.0)
                .clamp(0.0, most);
            out.scrollers.push(Scroller {
                node: id,
                port: rect.intersect(from.clip.rect),
                content,
                offset,
            });
            below.origin.1 -= offset.round();
        }
        let mut children = item.children.clone();
        children.sort_by_key(|&c| {
            snapshot
                .row::<PaintOrder>(c)
                .map_or(0, |(order, _)| order.rank)
        });
        for child in children {
            node(view, out, child, below, in_dialog, native);
        }
    }
    if view.focus == Some(id) {
        out.frame.invert(rect, radii, from.clip);
    }
}

fn corners(paint: &Paint) -> Radii {
    [
        (paint.top_left_x, paint.top_left_y),
        (paint.top_right_x, paint.top_right_y),
        (paint.bottom_right_x, paint.bottom_right_y),
        (paint.bottom_left_x, paint.bottom_left_y),
    ]
    .map(|(rx, ry)| (rx.round() as i32, ry.round() as i32))
}

/// An authored background and border. Returns the box's padding edge.
fn boxed(
    frame: &mut Frame,
    paint: &Paint,
    rect: Rect,
    radii: Radii,
    clip: Clip,
    alpha: u32,
) -> (Rect, Radii) {
    frame.fill(rect, radii, clip, faded(paint.background_light, alpha));
    let widths = [paint.top, paint.right, paint.bottom, paint.left].map(|w| w.round() as i32);
    if widths != [0; 4] {
        let colours = [
            paint.top_light,
            paint.right_light,
            paint.bottom_light,
            paint.left_light,
        ]
        .map(|colour| faded(colour, alpha));
        frame.border(rect, radii, widths, colours, clip);
    }
    inner(rect, radii, widths)
}

/// A control the scene leaves to its host, drawn plainly (above). Returns the
/// corners its shape has.
#[allow(clippy::too_many_arguments)]
fn face(
    view: &View<'_>,
    out: &mut Painted,
    id: u32,
    kind: Kind,
    rect: Rect,
    clip: Clip,
    alpha: u32,
    disabled: bool,
) -> Radii {
    let (ground, ink) = match disabled {
        true => (DISABLED_GROUND, DISABLED_INK),
        false => (GROUND, INK),
    };
    let (ground, ink) = (faded(ground, alpha), faded(ink, alpha));
    let frame = &mut out.frame;
    let middle = rect.y + (rect.h - font::LINE as i32) / 2;
    match kind {
        Kind::Progress => {
            frame.fill(rect, SQUARE, clip, ground);
            frame.border(rect, SQUARE, [1; 4], [ink; 4], clip);
            let authored = view.snapshot.row::<Authored>(id).map(|(row, _)| *row);
            if let Some(row) = authored.filter(|row| row.state & state::VALUED != 0) {
                let inside = rect.inset([2; 4]);
                let done = i64::from(inside.w) * i64::from(row.value.min(1_000_000)) / 1_000_000;
                let bar = Rect {
                    w: done as i32,
                    ..inside
                };
                frame.fill(bar, SQUARE, clip, ink);
            }
            SQUARE
        }
        Kind::Field => {
            frame.fill(rect, SQUARE, clip, ground);
            frame.border(rect, SQUARE, [1; 4], [ink; 4], clip);
            let meta = view.companion.nodes.get(&id);
            let value = field_value(view.snapshot, view.companion, view.typed, id);
            let placeholder = meta.and_then(|m| m.placeholder.as_deref()).unwrap_or("");
            let (shown, colour) = match (value.is_empty(), meta.is_some_and(|m| m.secure)) {
                (true, _) => (placeholder.to_string(), faded(DISABLED_INK, alpha)),
                (false, true) => ("*".repeat(value.chars().count()), ink),
                (false, false) => (value.to_string(), ink),
            };
            let within = rect.inset([1, 1 + FIELD_PAD, 1, 1 + FIELD_PAD]);
            let inside = clip.within(within);
            // The caret is at the text's end, which a text too long for the field is
            // moved left to show.
            let end = match value.is_empty() {
                true => 0,
                false => font::width(&shown) as i32 + 1,
            };
            let caret = view.caret == Some(id);
            let left = within.x - (end + 1 - within.w).max(0) * i32::from(caret);
            frame.text(&shown, left, middle, 1, inside, colour);
            if caret {
                let bar = Rect {
                    x: left + end,
                    y: middle + 1,
                    w: 1,
                    h: font::LINE as i32 - 2,
                };
                frame.fill(bar, SQUARE, inside, ink);
            }
            SQUARE
        }
        _ => {
            let radii = CONTROL_RADII;
            frame.fill(rect, radii, clip, ground);
            frame.border(rect, radii, [1; 4], [ink; 4], clip);
            let label = label(view.snapshot, id);
            let left = rect.x + (rect.w - font::width(&label) as i32) / 2;
            frame.text(&label, left, middle, 1, clip.within(rect), ink);
            radii
        }
    }
}

/// A field's text: what was last typed into it, until the engine publishes its value.
pub(crate) fn field_value<'a>(
    snapshot: &'a Snapshot,
    companion: &'a TerminalCompanion,
    typed: &'a HashMap<u32, String>,
    field: u32,
) -> &'a str {
    let held = snapshot.row::<Text>(field).map(|(_, text)| text.as_str());
    let published = companion.nodes.get(&field).and_then(|m| m.value.as_deref());
    let typed = typed.get(&field).map(String::as_str);
    typed.or(published).or(held).unwrap_or("")
}

/// The text a control's face shows: the text nodes under it, in reading order.
pub fn label(snapshot: &Snapshot, control: u32) -> String {
    let (mut texts, mut stack) = (Vec::new(), vec![control]);
    while let Some(id) = stack.pop() {
        if let Some((_, text)) = snapshot.row::<Text>(id) {
            texts.push(text.as_str());
        }
        if let Some(item) = snapshot.item(id) {
            stack.extend(item.children.iter().rev().copied());
        }
    }
    texts.join(" ")
}

/// A text node's lines, broken as layout measured them.
fn lines(
    view: &View<'_>,
    frame: &mut Frame,
    id: u32,
    text: &str,
    rect: Rect,
    clip: Clip,
    ink: u32,
) {
    let snapshot = view.snapshot;
    let size = snapshot.row::<Font>(id).map(|(font, _)| font.size);
    let size = size.or(snapshot.row::<Heading>(id).map(|(heading, _)| heading.size));
    let scale = font::scale(size.unwrap_or(font::SIZE));
    let white_space = match view.companion.nodes.get(&id).map_or(0, |m| m.white_space) {
        1 => WhiteSpace::Nowrap,
        2 => WhiteSpace::Pre,
        3 => WhiteSpace::PreWrap,
        4 => WhiteSpace::PreLine,
        _ => WhiteSpace::Normal,
    };
    let alignment = snapshot
        .row::<TextStyle>(id)
        .map_or(0, |(style, _)| style.alignment);
    let limit = rect.w.max(0) as u32 / scale;
    for (index, line) in font::wrap(text, Some(limit), white_space)
        .iter()
        .enumerate()
    {
        let spare = rect.w - (font::width(line.trim_end()) * scale) as i32;
        let left = match alignment {
            1 => rect.x + spare.max(0) / 2,
            2 => rect.x + spare.max(0),
            _ => rect.x,
        };
        let top = rect.y + (index as u32 * font::LINE * scale) as i32;
        frame.text(line, left, top, scale, clip, ink);
    }
}
