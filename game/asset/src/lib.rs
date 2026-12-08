//! Pictures and sounds from files (LLP 1183.006): what a game links of them.
//!
//! - **Handles** ([`Picture`], [`Sound`]): the hash of a path under the game's
//!   `assets/` directory, typed, eight bytes in a world. A game declares them with
//!   [`assets!`], and the bake checks each against the files (B2).
//! - **Records** ([`record`]): a fixed header and a body, read by a few lines
//!   written for them, never by the general codec (B3).
//! - **The catalogue** ([`Catalogue`]): fixed-width rows sorted by handle, read by
//!   binary search (B6).
//! - **Arrival** ([`Arrival`], [`Shelf`]): a host's records of the `start` group,
//!   checked and written into their layers, and what a producer resolves a
//!   handle with (B7, B8).
//! - **Facts** ([`Facts`]): what a tick may know of an asset, asked for where it is
//!   declared, supplied as content by digest (B1).
//!
//! A tool writes what this crate reads: the writers are beside their readers, so
//! each layout is stated once.

#![forbid(unsafe_code)]

pub mod animation;
mod arrival;
pub mod bundle;
pub mod catalogue;
mod facts;
pub mod model;
pub mod model_picture;
pub mod record;
pub mod skeleton;

pub use arrival::{Arrival, Found, Missed, Owned, Placed, Shelf, Target, KEPT, START};
pub use bundle::{AssetBundle, AssetFamily, FamilyMetrics, ASSET_BUNDLE_MAGIC};
pub use catalogue::{Catalogue, Cells, Entry, Place};
pub use facts::{resolve, Fact, Facts, FACT_NAMES};
pub use record::{Rect, Refused, Sampling};

/// The most decoded bytes one picture may hold: the bake's 16,384-pixel square
/// ceiling. Catalogue admission applies it before arrival reserves a row.
pub const PICTURE_BYTES: u64 = 1 << 30;

/// Declares a game's assets once, beside its identity:
///
/// ```ignore
/// assets! {
///     pub KEEPER: Picture = "art/keeper.png", facts(frames);
///     pub THUD: Sound = "sfx/thud.wav";
///     pub BEEP: Sound = code "beep";
/// }
/// ```
///
/// Each line is a constant handle. `code "name"` names a sound the game makes in
/// code, so the bake can refuse a file whose hash is its. The expansion also
/// holds `ASSETS`, every declaration with its file and line, which the export
/// gives the description (`Description::declare`); a delivery build holds none
/// of it.
pub use exact_game_derive::assets;

use exact_game_core::data::fnv1a;
use exact_game_core::{components, Data, Registration, RollKey};

components! {
    resources: [Facts],
}

/// A picture: the hash of its path under `assets/`, as a key's id is the hash of
/// its path (LLP 1183.004 K4). It rolls as its path does.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Data)]
#[data(name = "exact.asset.picture")]
pub struct Picture(pub u64);

/// A sound: the hash of its path under `assets/`, or of the name a game made it
/// under in code. Its id is the audio crate's `SoundId::named` of the same text:
/// one id space.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Data)]
#[data(name = "exact.asset.sound")]
pub struct Sound(pub u64);

/// A rigid model's path hash. The bake checks the file and its picture references.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Data)]
#[data(name = "exact.asset.model")]
pub struct Model(pub u64);

impl Model {
    pub const fn named(path: &str) -> Self {
        Self(fnv1a(path.as_bytes()))
    }
}

impl RollKey for Model {
    fn words(&self) -> [u64; 2] {
        path_words(self.0)
    }
}

impl Asset for Model {
    const KIND: Kind = Kind::Model;
}

impl Picture {
    pub const fn named(path: &str) -> Picture {
        Picture(fnv1a(path.as_bytes()))
    }
}

/// A picture its producer keeps whole as its own texture (LLP 1183.006 B4): a
/// tile atlas or a glyph set's image, baked with `tiles` or `glyphs` beside it.
/// A sprite does not draw it: the bake refuses a [`Picture`] that names such a
/// file, and a `Texture` that names any other, each with its file and line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Texture(pub u64);

impl Texture {
    pub const fn named(path: &str) -> Texture {
        Texture(fnv1a(path.as_bytes()))
    }
}

/// A named rectangle of a picture (LLP 1183.006 B3), declared in `assets!` as
/// its picture's path, `#` and its name:
///
/// ```ignore
/// assets! {
///     pub SIGN_BOARD: Rectangle = "art/sign.png#board";
/// }
/// ```
///
/// The bake refuses a name that is no rectangle of its picture, naming the
/// nearest. At run time it is its picture's handle and its name's key, never a
/// string; a producer finds the rectangle by the key in the catalogue.
///
/// It is data a game's Rust holds: a component or a table's row may hold one,
/// and a save keeps the picture's handle and the key. Scene and table text do
/// not name one as `path#name`: a handle written there is a picture's or a
/// sound's. A rectangle renamed is a missing one: the bake refuses a
/// declaration that names the old name, and a saved one draws its
/// placeholder, with a development warning naming its picture.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Data)]
#[data(name = "exact.asset.rectangle")]
pub struct Rectangle {
    pub picture: Picture,
    pub key: u32,
}

/// The bit a frame that names a rectangle by its key carries ([`Rectangle::frame`]).
pub const NAMED: u32 = 1 << 31;

/// A rectangle name's key: the low 31 bits of its hash. The bake refuses two
/// names of one picture with one key.
pub const fn key(name: u64) -> u32 {
    name as u32 & !NAMED
}

impl Rectangle {
    /// The rectangle `path` names, `<picture path>#<name>`.
    ///
    /// # Panics
    /// Where `path` has no `#` (at compile time, in `assets!`).
    pub const fn named(path: &str) -> Rectangle {
        let bytes = path.as_bytes();
        let mut at = bytes.len();
        while at > 0 && bytes[at - 1] != b'#' {
            at -= 1;
        }
        assert!(at > 0, "a rectangle is written `<picture path>#<name>`");
        let (picture, name) = bytes.split_at(at);
        let (picture, _) = picture.split_at(at - 1);
        Rectangle {
            picture: Picture(fnv1a(picture)),
            key: key(fnv1a(name)),
        }
    }

    /// The frame a sprite shows it by: its key, with [`NAMED`] set.
    pub const fn frame(self) -> u32 {
        NAMED | self.key
    }
}

impl Sound {
    pub const fn named(path: &str) -> Sound {
        Sound(fnv1a(path.as_bytes()))
    }
}

/// The words a path rolls as: a `&str` key's kind and its hash.
const fn path_words(hash: u64) -> [u64; 2] {
    [3, hash]
}

impl RollKey for Picture {
    fn words(&self) -> [u64; 2] {
        path_words(self.0)
    }
}

impl RollKey for Sound {
    fn words(&self) -> [u64; 2] {
        path_words(self.0)
    }
}

/// What a handle names: its kind in a declaration, a record and the catalogue.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Picture = 1,
    Sound = 2,
    /// A named rectangle of a picture: a declaration's kind, never a row's.
    Rectangle = 3,
    /// A picture a producer keeps as its own texture: a declaration's kind,
    /// never a row's (its row is a picture's).
    Texture = 4,
    Model = 5,
    /// A model's mip chain, internal to the catalogue; never a declaration.
    ModelPicture = 6,
}

/// A handle type `assets!` accepts.
pub trait Asset {
    const KIND: Kind;
}

impl Asset for Picture {
    const KIND: Kind = Kind::Picture;
}

impl Asset for Sound {
    const KIND: Kind = Kind::Sound;
}

impl Asset for Rectangle {
    const KIND: Kind = Kind::Rectangle;
}

impl Asset for Texture {
    const KIND: Kind = Kind::Texture;
}

/// Adds this crate's list and the supplied [`Facts`] to a registration: a world
/// is then made with the facts' digest (`Sim::new_with`).
pub fn register(registration: Registration) -> Registration {
    registration.list(list()).supplied::<Facts>(resolve)
}
