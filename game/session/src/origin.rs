//! Where a session's world comes from ([`Origin`]): game identity, encoded arguments,
//! seed, producers, and erased construction/load/adoption hooks.

use crate::core::data;
use crate::core::{Game, Identity, Sim};
use crate::{refusal, Refusal, Renderer};

#[cfg(not(target_arch = "wasm32"))]
use crate::Session;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) type NativeNew = fn(Box<dyn std::any::Any>, u64, Identity) -> Result<Sim, Refusal>;
/// A native start's producer registration, retained until the session is made.
#[cfg(not(target_arch = "wasm32"))]
#[doc(hidden)]
pub type NativeProducers = std::sync::Arc<dyn Fn(&mut Renderer) + Send + Sync>;

#[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
pub(crate) type AdoptHook =
    fn(
        &[u8],
        Identity,
        Option<&crate::core::Content>,
    ) -> Result<(Sim, crate::core::AdoptOutcome), crate::core::AdoptRefusal>;

/// Where a world comes from: the game's identity (the digests of its logic and its
/// simulation content, LLP 1183.000 F7), its arguments in the core's encoding, its
/// seed, and the game's own functions, so one session serves every game.
pub struct Origin {
    pub identity: Identity,
    pub args: Vec<u8>,
    pub seed: u64,
    pub(crate) new: fn(&[u8], u64, Identity) -> Result<Sim, Refusal>,
    pub(crate) load: fn(&[u8]) -> Result<Sim, Refusal>,
    /// Erased save-first adoption hook (never runs `setup`, `LLP 1229` D4 Slice 1).
    #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
    pub(crate) adopt: AdoptHook,
    /// The save in the form `load` reads, which a native host stores whole.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) whole: fn(&Session, Vec<u8>) -> Vec<u8>,
    pub(crate) accepts: Option<fn(&Sim, Identity, Identity) -> bool>,
    pub(crate) producers: fn(&mut Renderer),
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) typed: Option<Box<dyn std::any::Any>>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) typed_new: Option<NativeNew>,
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) native_producers: Option<NativeProducers>,
}

impl Origin {
    /// Game `G` from `args` in the core's encoding, drawn by what `producers` adds.
    pub fn of<G: Game>(
        identity: Identity,
        args: Vec<u8>,
        seed: u64,
        producers: fn(&mut Renderer),
    ) -> Origin {
        Origin {
            identity,
            args,
            seed,
            new: |args, seed, identity| {
                let args = data::decode::<G::Args>(args)
                    .map_err(|e| refusal::bad_args(refusal::decode_error(e)))?;
                Sim::new::<G>(args, seed, identity).map_err(refusal::sim_error)
            },
            accepts: None,
            load: |bytes| {
                Sim::load::<G>(bytes).map_err(|e| refusal::load_failed(refusal::load_error(e)))
            },
            #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
            adopt: Sim::adopt_save::<G>,
            #[cfg(not(target_arch = "wasm32"))]
            whole: |_, save| save,
            producers,
            #[cfg(not(target_arch = "wasm32"))]
            typed: None,
            #[cfg(not(target_arch = "wasm32"))]
            typed_new: None,
            #[cfg(not(target_arch = "wasm32"))]
            native_producers: None,
        }
    }

    /// Game `G`, which supplies content (LLP 1183.004 K19). A new history's
    /// `args` are the content it starts from, then its arguments in the core's
    /// encoding; a save to load is followed by the content it may name and that
    /// content's length as a `u32`. The content is a count, and for each a key
    /// (a resource, for a start) and its bytes as a length and the bytes.
    pub fn supplied<G: Game>(
        identity: Identity,
        args: Vec<u8>,
        seed: u64,
        producers: fn(&mut Renderer),
    ) -> Origin {
        let mut origin = Origin::of::<G>(identity, args, seed, producers);
        origin.new = |bytes, seed, identity| {
            let (source, starts, args) = supplied(bytes)?;
            let args = data::decode::<G::Args>(args)
                .map_err(|e| refusal::bad_args(refusal::decode_error(e)))?;
            Sim::new_with::<G>(args, seed, identity, &source, &starts).map_err(refusal::sim_error)
        };
        origin.load = |bytes| {
            let refused = |e| refusal::load_failed(refusal::load_error(e));
            let (save, source) = split_supplied_blob(bytes)?;
            Sim::load_with::<G>(save, &source).map_err(refused)
        };
        #[cfg(not(target_arch = "wasm32"))]
        {
            origin.whole = |session, save| session.with_content(&save);
        }
        origin
    }
}

/// Content ahead of a supplying game's arguments or save ([`Origin::supplied`]):
/// the source holding it, each key with its digest, and the bytes after it.
type Supplied<'a> = (crate::core::Content, Vec<(u64, u64)>, &'a [u8]);

pub(crate) fn supplied(bytes: &[u8]) -> Result<Supplied<'_>, Refusal> {
    let refused = |e| refusal::bad_args(refusal::decode_error(e));
    let (source, mut keys) = (crate::core::Content::default(), Vec::new());
    let mut r = data::Reader::new(bytes);
    for _ in 0..r.count().map_err(refused)? {
        let key = r.u64().map_err(refused)?;
        keys.push((key, source.add(r.bytes().map_err(refused)?)));
    }
    Ok((source, keys, r.rest()))
}

fn split_supplied_blob(bytes: &[u8]) -> Result<(&[u8], crate::core::Content), Refusal> {
    let refused = |e| refusal::load_failed(refusal::load_error(e));
    let at = bytes.len().saturating_sub(4);
    let n = bytes[at..].try_into().map_or(0, u32::from_le_bytes) as usize;
    let save = at
        .checked_sub(n)
        .ok_or(exact_game_core::LoadError::NotASave)
        .map_err(refused)?;
    let (source, _, _) = supplied(&bytes[save..at])?;
    Ok((&bytes[..save], source))
}

/// Splits a blob written by [`crate::Session::with_content`] (`[save][content_table][u32_len]`)
/// into its bare `EXACT3GS` save slice and optional [`crate::core::Content`] source.
///
/// If `bytes` is already a bare `EXACT3GS` save (without a trailing content table), returns
/// `(bytes, None)`.
#[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
pub fn split_with_content(bytes: &[u8]) -> Result<(&[u8], Option<crate::core::Content>), Refusal> {
    if Sim::inspect(bytes).is_ok() {
        return Ok((bytes, None));
    }
    let (save, source) = split_supplied_blob(bytes)?;
    Ok((save, Some(source)))
}
