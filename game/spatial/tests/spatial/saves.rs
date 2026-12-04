//! Check 5: the index is never in a save or a hash.

use super::history::{drift_setup, drift_tick, moving, Asking, Drifting};
use super::*;

/// [`Asking`]'s world, never asked.
struct Silent;

impl Game for Silent {
    type Args = Drifting;
    fn registration() -> Registration {
        Asking::registration()
    }
    fn setup(w: &mut World, d: &Drifting) {
        drift_setup(w, d);
    }
    fn tick(w: &mut World, _: &Input, d: &Drifting) {
        drift_tick(w, d);
    }
}

/// [`Silent`]'s world, without the index registered.
struct Bare;

impl Game for Bare {
    type Args = Drifting;
    fn registration() -> Registration {
        Registration::new().list(moving::list())
    }
    fn setup(w: &mut World, d: &Drifting) {
        drift_setup(w, d);
    }
    fn tick(w: &mut World, _: &Input, d: &Drifting) {
        drift_tick(w, d);
    }
}

/// Runs two simulations side by side, asking the first between ticks too, and
/// compares their hashes and save bytes after setup and after every tick.
fn alike(a: &mut Sim, b: &mut Sim, d: &Drifting, ask: bool, what: &str) -> Check {
    for t in 0..12 {
        if ask {
            a.edit(|w| drop(super::history::survey(w, d)));
        }
        ensure!(a.hash() == b.hash(), "the hashes {what} differ at tick {t}");
        ensure!(a.save() == b.save(), "the saves {what} differ at tick {t}");
        a.step(1);
        b.step(1);
    }
    Ok(())
}

/// A world asked in its ticks and between them, and the same world never asked,
/// hash and save alike at every tick.
fn asked_or_not(seeds: &[Seed]) -> Check {
    let d = Drifting::new(1_000, true, true);
    let mut asked = Sim::new::<Asking>(d, 4, Identity::default()).map_err(text)?;
    inject(&mut asked, seeds);
    let mut silent = Sim::new::<Silent>(d, 4, Identity::default()).map_err(text)?;
    alike(
        &mut asked,
        &mut silent,
        &d,
        true,
        "of a world asked and one never asked",
    )
}

#[test]
fn asking_changes_no_hash_and_no_save() {
    asked_or_not(&[]).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_an_index_in_the_save_is_refused() {
    refused(
        asked_or_not(&[Seed::SavesIndex]),
        "of a world asked and one never asked differ",
    );
}

/// [`Bare`]'s world with the index's components registered, and not the index.
struct Listed;

impl Game for Listed {
    type Args = Drifting;
    fn registration() -> Registration {
        Registration::new()
            .list(moving::list())
            .list(spatial::list())
    }
    fn setup(w: &mut World, d: &Drifting) {
        drift_setup(w, d);
    }
    fn tick(w: &mut World, _: &Input, d: &Drifting) {
        drift_tick(w, d);
    }
}

/// A world with no extent, with the index registered and asked, hashes as the
/// same world without the index, and saves as the same world with the index's
/// components and without the index: the index adds nothing to either. A save
/// lists the components a game registers, whether or not a row holds one, so
/// the save of a world without them lists two fewer.
fn registered_or_not(seeds: &[Seed]) -> Check {
    let d = Drifting::new(1_000, true, false);
    let mut asked = Sim::new::<Asking>(d, 4, Identity::default()).map_err(text)?;
    inject(&mut asked, seeds);
    let mut bare = Sim::new::<Bare>(d, 4, Identity::default()).map_err(text)?;
    let mut listed = Sim::new::<Listed>(d, 4, Identity::default()).map_err(text)?;
    for t in 0..12 {
        asked.edit(|w| drop(super::history::survey(w, &d)));
        ensure!(
            asked.hash() == bare.hash(),
            "the hashes of a world with the index and one without differ at tick {t}"
        );
        ensure!(
            asked.save() == listed.save(),
            "the saves of a world with the index and one with its components alone differ at tick {t}"
        );
        for sim in [&mut asked, &mut bare, &mut listed] {
            sim.step(1);
        }
    }
    Ok(())
}

#[test]
fn registering_the_index_changes_no_hash_and_no_save() {
    registered_or_not(&[]).unwrap();
}

#[cfg(debug_assertions)]
#[test]
fn seeded_an_index_in_the_save_of_a_world_without_one_is_refused() {
    refused(
        registered_or_not(&[Seed::SavesIndex]),
        "the hashes of a world with the index and one without differ",
    );
}

/// A world of turned boxes, points and layers, asked each tick, registered with
/// the grid `G`.
struct Plain<G>(std::marker::PhantomData<G>);

impl<G: Grid> Game for Plain<G> {
    type Args = ();
    fn registration() -> Registration {
        spatial::register::<G>(Registration::new())
    }
    fn setup(w: &mut World, _: &()) {
        for i in 0..40u32 {
            let pose = Pose {
                translation: Vec3::new(i as f32 * 1.5, (i % 7) as f32, -(i as f32) * 0.25),
                rotation: Quat::from_axis_angle(Vec3::Z, i as f32 * 0.1),
                ..Pose::IDENTITY
            };
            let half = Vec3::splat((i % 3) as f32 * 0.5);
            let e = w.spawn((Transform(pose), Extent { half }));
            if i % 4 == 0 {
                w.insert(e, Layers(i % 5));
            }
        }
    }
    fn tick(w: &mut World, _: &Input, _: &()) {
        let _ = spatial::of(w).within(Vec3::ZERO, 6.0, Filter::layers(1));
    }
}

/// The length and FNV-1a digest of [`Plain`]'s save after three ticks, with the
/// spatial crate's default registration, as it was before offsets existed.
const PLAIN_SAVE: (usize, u64) = (2_190, 0x176a_c0c6_5107_2946);

/// A world that uses no offset saves the bytes it saved before there were
/// offsets: no schema entry and no column for them.
fn plain<G: Grid>() -> Check {
    let mut sim = Sim::new::<Plain<G>>((), 1, Identity::default()).map_err(text)?;
    sim.step(3);
    let bytes = sim.save();
    let saved = (bytes.len(), data::fnv1a(&bytes));
    ensure!(
        saved == PLAIN_SAVE,
        "the save of a world that uses no offset is {} bytes of digest {:#018x}, not {} bytes \
         of {:#018x}",
        saved.0,
        saved.1,
        PLAIN_SAVE.0,
        PLAIN_SAVE.1
    );
    Ok(())
}

/// The grid `Plain` is registered with.
struct Four;

impl Grid for Four {
    const CELL: f32 = 4.0;
    const COARSE: u32 = 8;
}

/// [`Four`], registering offsets: the default list as it would be with the
/// offset in it.
struct FourOffsets;

impl Grid for FourOffsets {
    const CELL: f32 = 4.0;
    const COARSE: u32 = 8;
    const OFFSETS: bool = true;
}

#[test]
fn a_world_that_uses_no_offset_saves_the_bytes_it_did() {
    plain::<Four>().unwrap();
}

#[test]
fn seeded_the_offset_in_the_default_list_is_refused() {
    refused(
        plain::<FourOffsets>(),
        "the save of a world that uses no offset",
    );
}
