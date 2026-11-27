//! A window's pictures from files (LLP 1183.006 B6, B7): the facts a world starts
//! from, the catalogue and each record of `start`, read from the directory the
//! bake wrote, a record by its digest. The session checks each and writes it over
//! the turns that follow; a refusal names the record's handle, and in a
//! development build its file.

use crate::{Seed, Start};
use exact_game_asset::{Arrival, Facts, Missed, Shelf};
use exact_game_core::{data, Component, Game};
use exact_game_render_core::Renderer;
use exact_game_session::{Origin, Refusal, Session};
use std::path::Path;

pub(crate) fn make<G: Game>(
    session: &mut Session,
    start: &Start<G>,
    baked: &Path,
    add: fn(&mut Renderer, &Shelf),
    seed: Option<Seed>,
) -> Result<(), String> {
    let read = |name: &str| {
        let path = baked.join(name);
        let fix = "fix: bake the game's assets into this directory (`scene-check … --assets`)";
        std::fs::read(&path).map_err(|e| format!("{}: {e}; {fix}", path.display()))
    };
    let mut content = data::Writer::new();
    content.u32(1);
    content.u64(Facts::ID);
    content.bytes(&read("facts")?);
    content.raw(&data::encode(start.args()));
    let (identity, at, producers) = start.parts();
    let (args, producers) = (content.into_bytes(), producers.clone());
    let origin = || Ok(Origin::supplied::<G>(identity, args, at, |_| {}).drawn_by(producers));
    session.make(origin)?;
    let itself = cfg!(debug_assertions) && seed == Some(Seed::DecodesItself);
    let arrive = [exact_game_2d::arrive, decodes_itself][usize::from(itself)];
    session.shelve(read("catalogue")?, add, arrive)?;
    let named = |refused: Refusal| named(baked, refused.into());
    for digest in session.wanted().map_err(named)? {
        let Ok(bytes) = read(&format!("records/{digest:016x}")) else {
            return Err(named(session.absent()));
        };
        session.record(digest, bytes).map_err(named)?;
    }
    Ok(())
}

/// A refusal of a record, and in a development build the file it was baked from
/// (`catalogue.paths`).
fn named(baked: &Path, refused: String) -> String {
    if !cfg!(debug_assertions) {
        return refused;
    }
    let paths = std::fs::read_to_string(baked.join("catalogue.paths")).unwrap_or_default();
    let file = paths
        .lines()
        .find(|l| l.len() > 17 && refused.contains(&l[..16]));
    match file {
        Some(line) => format!("{refused} (assets/{})", &line[17..]),
        None => refused,
    }
}

/// A host that hands the device pixels a platform decoder made of the file,
/// alpha multiplied in, not the record's: the seed law 2 refuses.
fn decodes_itself(renderer: &mut Renderer, arrival: &mut Arrival) -> Result<bool, Missed> {
    arrival.step(&mut |target, rect, rows| {
        let mut rows = rows.to_vec();
        for p in rows.chunks_exact_mut(4) {
            (0..3).for_each(|c| p[c] = (u16::from(p[c]) * u16::from(p[3]) / 255) as u8);
        }
        exact_game_2d::write_rows(renderer, target, rect, &rows);
    })
}
