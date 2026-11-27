//! Delivery refusals retain their code and arguments without formatting a sentence.
#![allow(unexpected_cfgs)]

pub use exact_game_core::data::refusal::{Argument, Refusal};

#[cfg(any(
    exact_delivery_refusals,
    exact_2d_delivery_refusals,
    all(target_arch = "wasm32", not(debug_assertions))
))]
fn raise(code: &'static str, arguments: Vec<Argument>) -> ! {
    #[cfg(exact_2d_seed_refusal)]
    let arguments = {
        let mut broken = arguments;
        broken.clear();
        broken
    };
    exact_game_core::data::refusal::raise_refusal(Refusal { code, arguments })
}

macro_rules! refusals {
    ($( $name:ident ($($arg:ident : $ty:ty),*) = $code:literal : $message:literal; )*) => {
        $( pub(crate) fn $name($($arg: $ty),*) -> ! {
            let _ = ($(&$arg),*);
            #[cfg(not(any(exact_delivery_refusals, exact_2d_delivery_refusals, all(target_arch = "wasm32", not(debug_assertions)))))]
            panic!($message);
            #[cfg(any(exact_delivery_refusals, exact_2d_delivery_refusals, all(target_arch = "wasm32", not(debug_assertions))))]
            raise($code, vec![$($arg.into()),*]);
        } )*
    };
}

// The web build reads this declaration to emit the same templates and argument names.
refusals! {
    particle(code: &'static str, effect: &'static str, field: &'static str, fix: &'static str) = "E0850": "{code}: effect {effect}, field {field}: {fix}";
    atlas_size(w: u32, h: u32, expected: usize, actual: usize) = "E0200": "an atlas of {w} by {h} pixels is {expected} bytes, and {actual} were given: pass four bytes a pixel";
    atlas_grid(gw: u32, gh: u32, w: u32, h: u32) = "E0201": "a grid of {gw} by {gh} cells does not divide an atlas of {w} by {h} pixels: make each cell a whole number of pixels";
    cell(c: u16, cells: u32) = "E0202": "a sprite shows cell {c} of an atlas of {cells} cells: name a cell the atlas has";
    region(x: u32, y: u32, width: u32, height: u32, aw: u32, ah: u32) = "E0203": "a sprite pixel region ({x}, {y}, {width}x{height}) is empty or outside the {aw}x{ah} atlas: give a non-empty rectangle inside the atlas";
    alpha(name: &'static str) = "E0204": "{name} has alpha below 255 with Blend::Opaque: choose Blend::Alpha";
    circle(r: f32) = "E0205": "Shape::Circle radius ({r}) must be positive";
    ring(r: f32, w: f32) = "E0206": "Shape::Ring radius and width must be positive";
    arc(r: f32, w: f32, from: f32, to: f32) = "E0207": "Shape::Arc requires positive radius and width and finite angles";
    box_corner(x: f32, y: f32, c: f32) = "E0208": "Shape::Box corner exceeds its half extent or is invalid: use a corner within the smaller positive half extent";
    line(x: f32, y: f32, w: f32) = "E0209": "Shape::Line requires finite `to` and positive `width`";
    capsule(x: f32, y: f32, r: f32) = "E0210": "Shape::Capsule requires finite `to` and positive `radius`";
    outline(width: f32) = "E0211": "outline width must be >= 0";
    number(size: f32) = "E0212": "Number size ({size}) must be positive";
    order_y(y: f32) = "E0213": "Order::Y received non-finite y ({y}): keep world positions finite";
    text_length(actual: usize, limit: usize) = "E0280": "Text is {actual} UTF-8 bytes, past its inline bound of {limit}: use a pinned app node for longer text";
    text_size(size: f32) = "E0281": "Text size ({size}) must be positive and finite";
    text_gap(gap: f32) = "E0282": "Text line gap ({gap}) must be finite and at least zero";
    text_set(id: u16) = "E0283": "Text names glyph set {id}, which was not registered: add that set through Sprites::glyph_set";
    glyph_image(id: u16, w: u32, h: u32, actual: usize) = "E0284": "glyph set {id}'s {w} by {h} RGBA image has {actual} bytes: pass four bytes per non-empty pixel";
    glyph_lines(id: u16) = "E0285": "glyph set {id}'s line height must be positive and finite and its baseline finite";
    glyph_duplicate(id: u16) = "E0286": "a character appears twice in glyph set {id}: keep one table row per character";
    glyph_cell(id: u16, character: u32) = "E0287": "glyph set {id}'s cell for character code {character} is empty or outside the glyph image: put the cell inside the glyph image";
    glyph_advance(id: u16, character: u32) = "E0288": "glyph set {id}'s character code {character} advance must be finite and at least zero";
    glyph_offset(id: u16, character: u32) = "E0289": "glyph set {id}'s character code {character} pen offset must be finite";
    glyph_kerning(id: u16) = "E0290": "glyph set {id}'s kerning must be finite, sorted by pair and contain each pair once";
    glyph_replacement(id: u16, character: u32) = "E0291": "glyph set {id}'s replacement character code {character} has no cell: add it to the glyph table";
    glyph_set_id(id: u16) = "E0292": "glyph set id {id} was registered twice: give each set one id";
    pixel_art_twice() = "E0293": "pixel-art rules were stated twice: state them once on Sprites";
    parallax(layer: i32, factor: f32) = "E0294": "layer {layer}'s parallax factor ({factor}) must be finite";
    parallax_twice(layer: i32) = "E0295": "layer {layer}'s parallax factor was stated twice: state it once";
    glyph_set_builtin() = "E0296": "glyph set id 0 is the built-in set: give the game's set a nonzero id";
    glyph_image_limit(id: u16, w: u32, h: u32, limit: u32) = "E0297": "glyph set {id}'s {w} by {h} image exceeds the device's {limit}-pixel texture limit: use a smaller image";
    glyph_atlas_limit(limit: u32) = "E0298": "the combined glyph atlas exceeds the device's {limit}-pixel texture limit: use smaller glyph images";
    layers(count: u32, most: u32, width: u32, height: u32) = "E0299": "sprites asked for {count} layers of {width} by {height} pixels: ask for 1 to {most} layers of a positive size";
    layer(layer: u32, count: u32, width: u32, height: u32) = "E0279": "a sprite shows layer {layer} of {count} layers of {width} by {height} pixels, or a rectangle outside it: ask for layers of its kind (`Sprites::layers`), and name a layer below their count and a non-empty rectangle inside it";
}

#[cfg(all(test, exact_2d_delivery_refusals))]
#[path = "../tests/unit/refusal.rs"]
mod tests;
