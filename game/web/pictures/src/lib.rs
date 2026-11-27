//! A page's part of the web shell for a game that draws pictures from files (LLP
//! 1183.006 B6, B7). Its worker passes `make` the facts as supplied content, under
//! `pictures_facts`'s key, before the game's arguments; then `shelve` takes the
//! catalogue and leaves the digests of the records to fetch; `record` takes each;
//! each `advance` that follows writes a step of them into the producers and
//! `upload` leaves the frame that writes it to the device, which draws nothing;
//! the first frame is shown once the device holds all of `start`. A game that names no picture invokes no [`export!`] and links none of
//! this.
#![forbid(unsafe_code)]
pub use exact_game_asset::Shelf;
use exact_game_web::{Renderer, Session, WebGame};

/// A game that draws pictures from files, from the shelf its page fills.
pub trait Pictured: WebGame {
    /// Adds the producers that draw its pictures from `shelf`
    /// (`Sprites::pictures`).
    fn pictures(renderer: &mut Renderer, shelf: &Shelf);
}

/// Shelves the catalogue in the input for the world made, and leaves in the
/// output the digests of the records to fetch, in order, as little-endian `u64`s.
pub fn shelve<G: Pictured>(s: &mut Session) -> u32 {
    let catalogue = std::mem::take(&mut s.bytes);
    let shared = s.shared();
    // The page's refusal check's seed: a record taken whatever its bytes hash to.
    #[cfg(all(web_seed_digest_unchecked, debug_assertions))]
    {
        shared.seed = Some(exact_game_web::Seed::DigestUnchecked);
    }
    // The seed of the check that a rebuilt device holds `start` before a frame.
    #[cfg(all(web_seed_rebuild_gate_open, debug_assertions))]
    {
        shared.seed = Some(exact_game_web::Seed::RebuildLeavesGateOpen);
    }
    let done = shared.shelve(catalogue, G::pictures, exact_game_2d::arrive);
    let done = done.and_then(|()| shared.wanted()).map(|wanted| {
        s.output.clear();
        wanted.iter().for_each(|d| s.output.extend(d.to_le_bytes()));
    });
    s.done(done)
}

/// Gives the record in the input, fetched by `digest`.
pub fn record(s: &mut Session, digest: u64) -> u32 {
    let bytes = std::mem::take(&mut s.bytes);
    let done = s.shared().record(digest, bytes);
    s.done(done)
}

/// Refuses arrival, naming the first record that has not come: what a page that
/// could not fetch one reports.
pub fn absent(s: &mut Session) -> u32 {
    let shared = s.shared();
    let refused = shared.healthy().and_then(|()| Err(shared.absent()));
    s.done(refused)
}

/// Leaves in the output the frame that writes the rows of the last step of
/// arrival to the device, encoded, which draws nothing (`Session::upload`).
pub fn upload(s: &mut Session) -> u32 {
    let done = s.shared().upload();
    // An upload is submitted as bytes and its digest compared across hosts: the recorded form.
    let done = done.map(|frame| s.encode(frame, false));
    s.done(done)
}

/// Sets the bytes a step of arrival and a frame write into layers: what a
/// development page's check writes `start` in several steps by. A delivery
/// has no such call.
#[cfg(debug_assertions)]
pub fn bound(s: &mut Session, bytes: u32) -> u32 {
    let done = s.shared().layer_bound(bytes);
    s.done(done)
}

/// Exports a pictured game's part of the shell, beside `exact_game_web::export!($game,
/// supplied)`.
#[macro_export]
macro_rules! export {
    ($game:ty) => {
        exact_game_web::calls! {
            shelve(s) -> u32 = $crate::shelve::<$game>(s);
            record(s, digest: u64) -> u32 = $crate::record(s, digest);
            absent(s) -> u32 = $crate::absent(s);
            arrived(s) -> u32 = u32::from(s.shared().arrived());
            upload(s) -> u32 = $crate::upload(s);
            pictures_facts(_s) -> u64 = <exact_game_asset::Facts as exact_game_web::core::Component>::ID;
        }
        #[cfg(debug_assertions)]
        exact_game_web::calls! {
            layer_bound(s, bytes: u32) -> u32 = $crate::bound(s, bytes);
        }
    };
}
