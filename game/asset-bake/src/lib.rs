//! The bake's asset part (LLP 1183.006 B2, B4, B8): it reads a game's `assets/`
//! directory and the description its logic build exported, checks every name
//! against the files, decodes each PNG and WAV it names, lays out and places each
//! picture, and writes one record a file, the catalogue, the facts asked for and
//! a ledger. A native tool: no game links it, and `scene-check` runs it.
//!
//! [`bake`] is a function of its inputs: the same files, settings and tool give
//! the same bytes from any directory and on any machine. [`Memo`] holds what an
//! earlier bake made, keyed by the digest of each file's bytes, its settings and
//! its kind's version, so a bake after one file changed decodes one file.

#![forbid(unsafe_code)]
#![allow(clippy::result_large_err)]

mod aseprite;
pub mod astc;
mod bake;
pub mod compress;
mod disk;
pub mod facts;
pub mod gltf;
mod gltf_accessor;
mod gltf_animation;
mod gltf_document;
mod gltf_json;
mod gltf_motion;
pub mod inflate;
pub mod layout;
pub mod model_picture;
pub mod png;
pub mod settings;
pub mod wav;

pub use bake::{bake, Baked, Inputs, Made, Memo, Named, Work};
pub use disk::{bake_dir, prepare_dir, write_dir, write_dir_between, Prepared, Report};
use std::fmt;

/// A refusal, before it is placed in a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fault {
    /// `A-missing`, `A-kind`, `A-collision`, `A-setting`, `A-fact`, `A-decode`,
    /// `A-layout`, `A-budget`, `A-syntax`, `A-rect`.
    pub id: &'static str,
    pub message: String,
    pub nearest: Option<String>,
    pub fix: String,
}

impl Fault {
    pub(crate) fn new(id: &'static str, message: String, fix: &str) -> Fault {
        let (nearest, fix) = (None, fix.into());
        Fault {
            id,
            message,
            nearest,
            fix,
        }
    }

    pub(crate) fn nearest(mut self, nearest: Option<String>) -> Fault {
        if let Some(n) = &nearest {
            self.fix = format!("write `{n}`");
        }
        self.nearest = nearest;
        self
    }

    pub(crate) fn at(self, file: impl Into<String>, line: u32) -> Refusal {
        let file = file.into();
        Refusal {
            file,
            line,
            fault: self,
        }
    }
}

/// A refusal in a file: the file, the line (zero for the file as a whole) and
/// what is refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub file: String,
    pub line: u32,
    pub fault: Fault,
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let fault = &self.fault;
        write!(
            f,
            "{}:{}: {}: {}",
            self.file, self.line, fault.id, fault.message
        )?;
        if let Some(n) = &fault.nearest {
            write!(f, "\n  nearest  `{n}`")?;
        }
        write!(f, "\n  fix  {}", fault.fix)
    }
}

/// The nearest of `known` to `word`: the least edit distance, at most a third of
/// the word's length and at least two, ties broken by name order.
pub fn nearest<'a>(word: &str, known: impl Iterator<Item = &'a str>) -> Option<String> {
    let bound = (word.chars().count() / 3).max(2);
    let mut best: Option<(usize, &str)> = None;
    for k in known {
        let d = distance(word, k);
        if d <= bound && best.is_none_or(|(bd, bk)| (d, k) < (bd, bk)) {
            best = Some((d, k));
        }
    }
    best.map(|(_, k)| k.to_string())
}

fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for j in 0..b.len() {
            let here = row[j + 1];
            row[j + 1] = (prev + usize::from(ca != b[j]))
                .min(row[j] + 1)
                .min(here + 1);
            prev = here;
        }
    }
    row[b.len()]
}

/// A behaviour broken on purpose, for the check that must refuse it. Only a
/// development build plants one.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Seed {
    /// Every file decoded, whatever the memo holds.
    DecodeAll,
    /// The directory the files are in written into each record.
    RootInRecord,
    /// Each picture's record digest written into its facts.
    DigestInFacts,
    /// No colour copied into transparent texels.
    NoBleed,
    /// No border around a linear picture's rectangles.
    NoBorder,
    /// Groups packed into one another's layers.
    GroupsShareLayers,
    /// Checksums (CRC, Adler) not compared.
    ChecksumsUnchecked,
    /// A zero width or height taken.
    ZeroDimension,
    /// A sixteen-bit sample cut to its high byte, not rounded.
    SixteenTruncated,
    /// A declared or named path not looked for among the files.
    MissingUnchecked,
    /// A declaration's kind not compared with its file's.
    KindUnchecked,
    /// No two names' ids compared.
    IdsUnchecked,
    /// Code sounds' names left out of the collision check.
    CodeSoundsIgnored,
    /// No nearest name offered.
    NearestNone,
    /// No delivered budget compared.
    BudgetUnchecked,
    /// No pool compared with its groups' layers or its limit.
    PoolUnchecked,
    /// No picture compared with a layer's size.
    LayerUnchecked,
    /// The facts of a path declared twice: the first declaration's alone.
    FirstFactsRow,
    /// Each rectangle bled in the picture it is cut from, not in its own slot.
    BleedInSource,
    /// A record on disk or in the memo taken because it is there.
    RecordTrusted,
    /// A layout's sheet held before it is compared with its layer.
    RefusedAfterHeld,
    /// A bled colour left out where it is not among the colours of a picture
    /// of at most 256.
    PaletteHeld,
    /// Every temporary file named `<path>.part`, and no lock taken.
    SharedPart,
    /// No lock taken on the output directory.
    Unlocked,
    /// A temporary file a killed bake left kept.
    LeftoversKept,
    /// One entry of the asset input directory reports an error.
    WalkEntryError,
    /// One entry reports an error while old temporary files are removed.
    CleanupEntryError,
    /// A rectangle's name not looked for among its picture's.
    RectUnchecked,
    /// A linear picture's border set around the file alone, its rectangles
    /// side by side within it.
    BorderAroundFile,
    /// A handle's kind not compared with whether its picture is kept whole.
    WholeUnchecked,
    /// A picture kept whole charged to the ledger once, whatever its keepers.
    KeepersOnce,
}

/// The seed a bake runs with: none, outside a development build.
#[derive(Clone, Copy, Default)]
pub struct Seeds(#[cfg(debug_assertions)] Option<Seed>);

impl Seeds {
    /// A bake with `seed` planted.
    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub fn seeded(seed: Seed) -> Seeds {
        Seeds(Some(seed))
    }

    pub(crate) fn has(self, _seed: Seed) -> bool {
        #[cfg(debug_assertions)]
        return self.0 == Some(_seed);
        #[cfg(not(debug_assertions))]
        false
    }
}
