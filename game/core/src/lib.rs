//! The engine's core (LLP 1183; LLP 1183.000 F1 to F7): the world a tick sees, what
//! leaves a tick, presentation, views, input by player, and a simulation that is
//! hashed, saved, restored, rolled back and forked with no host.
//!
//! A game is four functions over a [`World`] ([`Game`]), called in the order
//! written; nothing else runs. A [`Sim`] drives one, counting [`Tick`]s:
//!
//! - **`tick`** changes saved state through `&mut World`: entities, components in
//!   three classes ([`Saved`], [`Derived`], [`Look`]), resources, chance by address
//!   ([`World::roll`]), messages and cues ([`World::emit`], [`World::cue`]).
//! - **`present`** derives looks from saved state in scopes that rerun when what
//!   they read changed ([`Present`]). A look is never saved, hashed or seen by a tick.
//!   It is given the world as a [`Read`], which cannot write it.
//! - **`view`** reads what only the host knows, once a view ([`ViewTick`]).
//! - **A `Sim`** steps, hashes, saves and loads, takes checkpoints that share pages,
//!   forks, and hands what left confirmed ticks to whoever hosts it ([`Delivery`]).

//!
//! # What does not compile
//!
//! The boundaries are types (LLP 1183.001 A9). Each refusal below has a twin that
//! differs only by the fix and compiles.
//!
//! A look is written in `present`, and its cause is saved. Inserting one through
//! the world is refused, and the message says so:
//!
//! ```compile_fail,E0277
//! use exact_game_core::*;
//! use exact_game_drift::Tint;
//!
//! fn tick(w: &mut World, entity: Entity) {
//!     w.insert(entity, Tint([1.0, 0.0, 0.0]));
//! }
//! ```
//!
//! ```
//! use exact_game_core::*;
//! use exact_game_drift::{Body, Tint};
//!
//! fn present(w: &Read, p: &mut Present, _: &Settings) {
//!     p.each::<Body>(w, |_, _, out| {
//!         out.look(Tint([1.0, 0.0, 0.0]));
//!     });
//! }
//! ```
//!
//! `present` and `view` are given the world as a [`Read`], which has no way to
//! write. A query with a `&mut` term is refused there, and the message says where
//! the write belongs:
//!
//! ```compile_fail,E0277
//! use exact_game_core::*;
//! use exact_game_drift::Body;
//!
//! fn present(w: &Read, _: &mut Present, _: &Settings) {
//!     for (_, mut body) in w.query::<&mut Body>().iter() {
//!         body.position.x = 0.0;
//!     }
//! }
//! ```
//!
//! ```
//! use exact_game_core::*;
//! use exact_game_drift::Body;
//!
//! fn tick(w: &mut World, _: &Input, _: &()) {
//!     for (_, mut body) in w.query::<&mut Body>().iter() {
//!         body.position.x = 0.0;
//!     }
//! }
//! ```
//!
//! A capability's state is reached through the world a tick is given, and never
//! through a [`Read`]. A capability may keep what it saves behind a `Cell`, which
//! a shared reference can change, so a `present` that reached it could change the
//! hash. What presentation needs of a capability, the capability publishes as
//! derived components, which a `Read` reads:
//!
//! ```compile_fail,E0599
//! use exact_game_core::*;
//!
//! fn present<C: Capability>(w: &Read, _: &mut Present, _: &Settings) {
//!     let _state = w.capability::<C>();
//! }
//! ```
//!
//! ```
//! use exact_game_core::*;
//!
//! fn tick<C: Capability>(w: &mut World, _: &Input, _: &()) {
//!     let _state = w.capability::<C>();
//! }
//! ```
//!
//! What a view reads of its host (a size, a safe area, an anchor) has no encoding,
//! so a saved component cannot hold it. The message names `view` and a typed
//! argument:
//!
//! ```compile_fail,E0277
//! use exact_game_core::*;
//!
//! #[derive(Clone, Copy, Data)]
//! struct Framing {
//!     safe: Insets,
//! }
//! ```
//!
//! ```
//! use exact_game_core::*;
//!
//! #[derive(Clone, Copy, Data)]
//! struct Framing {
//!     columns: u32,
//! }
//! ```
//!
//! A growing container in saved state is copied with every page that holds it, so
//! it is refused unless the field accepts that cost. The message names the field,
//! the fixed-capacity form and the mark:
//!
//! ```compile_fail
//! use exact_game_core::*;
//!
//! #[derive(Clone, Data)]
//! struct Trail {
//!     points: Vec<[f32; 2]>,
//! }
//! ```
//!
//! ```
//! use exact_game_core::data::Seq;
//! use exact_game_core::*;
//!
//! #[derive(Clone, Data)]
//! struct Trail {
//!     #[data(owned)]
//!     points: Vec<[f32; 2]>,
//! }
//!
//! #[derive(Clone, Copy, Data)]
//! struct ShortTrail {
//!     points: Seq<[f32; 2], 8>,
//! }
//! ```

#![deny(unsafe_code)]

// The derive and the list macro name this crate by its path.
extern crate self as exact_game_core;

pub mod authoring;
mod chance;
mod deadlines;
pub mod development;
mod diff;
pub mod engine;
mod hier;
#[cfg(test)]
#[path = "tests/hier.rs"]
mod hier_tests;
mod input;
mod look_read;
#[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
mod look_rows;
mod looks;
#[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
pub use look_rows::{LookPart, LookRows};
mod restarts;
pub use restarts::Restart;
#[cfg(debug_assertions)]
mod order;
mod outbox;
mod pose;
mod present;
pub mod publish;
pub use publish::{Publication, Publish};
mod read;
mod registry;
mod resources;
mod save;
mod scratch;
pub use scratch::Scratch;
#[cfg(debug_assertions)]
pub use scratch::ScratchMismatch;
mod sim;
mod staged;
pub use staged::{Staging, Unstaged};
pub mod sampling;
mod view;
#[cfg(debug_assertions)]
mod warn;
mod watch;
#[cfg(debug_assertions)]
mod why;
mod world;

pub use exact_game_data as data;
pub use exact_game_math as math;

pub use chance::{RollKey, CHANCE_ID};
#[cfg(debug_assertions)]
#[doc(hidden)]
pub use deadlines::DeadlineFault;
pub use deadlines::Keep;
pub use diff::{first_difference, first_difference_shallow, Difference, Section};
pub use exact_game_data::{authored, Data};
#[doc(hidden)]
pub use exact_game_derive::look_bytes;
pub use exact_game_derive::{
    components, development, development_commands, development_only, Data,
};
pub use exact_game_store::{
    Bundle, Class, Component, Counters, Dense, Entity, Fault, Fetch, Iter, Kind, ListId, Listed,
    Mut, Page, Pages, Query, Reads, Ref, Revision, Rows, RowsOwned, Run, Stored, Term,
};
pub use hier::{Children, HierFault, HierWork, LinkRule, ParentRefused, WorldMatrix};
#[cfg(debug_assertions)]
#[doc(hidden)]
pub use input::InputFault;
pub use input::{
    ContactSlot, Inbound, Input, InputEvent, InputKind, PlayerInput, Pointer, PointerPhase, Ray,
};
#[cfg(debug_assertions)]
#[doc(hidden)]
pub use looks::TrackFault;
pub use looks::{Change, Curve, LookChange, Looks, Owner, Phase, Track, TrackValue};

/// A track's sampling as WGSL, for a producer that evaluates tracks in its own
/// shader: [`math::mix`]'s text, then [`sampling`]'s. It is no part of the shader
/// prelude, and a page that does not name it carries none of it.
pub const TRACK_WGSL: &str = math::shader_text!(math::mix::TEXT, sampling::TEXT);
pub use outbox::{Cue, CueKey, CueKind, Delivery, Message, Outbound, Policy};
pub use pose::{list, Transform, WorldPose};
pub use present::{
    GlobalOut, Instance, Key, Out, Present, PresentFault, PresentMismatch, PresentReport,
    PresentSeed, PresentWork, Settings,
};
pub use read::{Read, WorldInstance};
#[cfg(debug_assertions)]
#[doc(hidden)]
pub use registry::ContentFault;
pub use registry::{
    Boundary, By, ByEngine, ByGame, Capability, Cleared, ColumnEntry, Cost, Derived, GameBundle,
    GameQuery, List, Look, LookEntry, Rebuild, Registration, Resource, ResourceEntry, Saved,
    SimError, Writable, WrittenBy,
};
pub use resources::{AnyResource, Res, ResMut};
pub use save::{
    assemble_autosave, compact_save, AutosaveDelta, AutosaveError, AutosaveStats, AutosaveTracker,
    FrozenSnapshot, LoadError, SaveHeader,
};
#[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
pub use save::{AdoptOutcome, AdoptRefusal};
#[cfg(not(target_arch = "wasm32"))]
pub use save::{BackgroundSaver, SaverStatus};
pub use sim::{
    Checkpoint, CopyAudit, CopyFinding, Description, ForkBudget, ForkRefused, Game, Identity,
    InputRecording, Lifetime, Refused, Sim,
};
pub use view::{
    Camera, Insets, KeptView, Lens, Rect, Rig, RigTick, Shot, Size, View, ViewId, ViewReport,
    ViewTick,
};
pub use world::World;

#[cfg(all(debug_assertions, not(doctest)))]
pub use exact_game_store::How;
pub use exact_game_store::{ColumnStats, Rounded};
#[cfg(debug_assertions)]
pub use order::{first_order_dependence, OrderDependence, Script};
#[cfg(debug_assertions)]
pub use warn::{Warning, WarningKind};
#[cfg(all(debug_assertions, not(doctest)))]
pub use watch::{RowChange, WatchId};
#[cfg(debug_assertions)]
pub use why::{Awake, Marked, Running, Waiting};

use data::{DecodeError, Reader, Shape, Writer};

macro_rules! number {
    ($(#[$doc:meta])* $name:ident($of:ident)) => {
        $(#[$doc])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name(pub $of);

        impl data::Data for $name {
            fn encode(&self, w: &mut Writer) {
                self.0.encode(w);
            }
            fn decode(r: &mut Reader) -> Result<Self, DecodeError> {
                $of::decode(r).map(Self)
            }
            fn shape() -> Shape {
                $of::shape()
            }
        }

        impl data::SavedField for $name {
            const INLINE: bool = true;
        }
    };
}

number! {
    /// A count of fixed steps. Every simulation interface counts ticks; time in
    /// milliseconds exists only on hosts.
    Tick(u64)
}

number! {
    /// One of the people playing. Input belongs to a player (LLP 1183.000 F5).
    Player(u8)
}

/// The workspace's README, whose example runs as a doc test.
#[cfg(doctest)]
#[doc = include_str!("../../README.md")]
struct Readme;

#[cfg(all(test, not(debug_assertions)))]
mod release_tool_contract {
    #[test]
    fn development_items_have_no_release_exports() {
        use std::{collections::BTreeSet, fs, path::PathBuf, process::Command};
        let deps = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf();
        let fine = deps.ends_with("out")
            && deps
                .ancestors()
                .nth(3)
                .is_some_and(|p| p.ends_with("build"));
        let rlibs: Vec<PathBuf> = if fine {
            fs::read_dir(deps.parent().unwrap().parent().unwrap())
                .unwrap()
                .flatten()
                .flat_map(|u| {
                    fs::read_dir(u.path().join("out"))
                        .into_iter()
                        .flatten()
                        .flatten()
                })
                .map(|e| e.path())
                .collect()
        } else {
            fs::read_dir(&deps)
                .unwrap()
                .map(|e| e.unwrap().path())
                .collect()
        };
        let library = rlibs
            .into_iter()
            .filter(|p| {
                p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("libexact_game_core-")
                    && p.extension().is_some_and(|e| e == "rlib")
            })
            .max_by_key(|p| p.metadata().unwrap().modified().unwrap())
            .unwrap();
        let mut dep_dirs = BTreeSet::from([library.parent().unwrap().to_path_buf()]);
        if fine {
            let build = deps.ancestors().nth(3).unwrap();
            let mut queue = vec![(
                library.parent().unwrap().parent().unwrap().to_path_buf(),
                "exact_game_core".to_string(),
            )];
            let mut seen = BTreeSet::from([queue[0].0.clone()]);
            while let Some((cur, name)) = queue.pop() {
                let Ok(json) =
                    fs::read_to_string(cur.join("fingerprint").join(format!("lib-{name}.json")))
                else {
                    continue;
                };
                let Some(body) = json
                    .split("\"deps\":[")
                    .nth(1)
                    .and_then(|r| r.split("],\"local\"").next())
                else {
                    continue;
                };
                for item in body.split("],[") {
                    let parts: Vec<&str> = item
                        .trim_matches(|c| c == '[' || c == ']')
                        .split(',')
                        .collect();
                    let (Some(dep), Some(Ok(hash))) =
                        (parts.get(1), parts.get(3).map(|s| s.trim().parse::<u64>()))
                    else {
                        continue;
                    };
                    let dep = dep.trim().trim_matches('"');
                    let wanted: String = hash
                        .to_le_bytes()
                        .iter()
                        .map(|b| format!("{b:02x}"))
                        .collect();
                    let pkg = build.join(dep.replace('_', "-"));
                    if let Some(unit) =
                        fs::read_dir(pkg)
                            .into_iter()
                            .flatten()
                            .flatten()
                            .find_map(|e| {
                                let u = e.path();
                                fs::read_to_string(u.join("fingerprint").join(format!("lib-{dep}")))
                                    .is_ok_and(|h| h.trim() == wanted)
                                    .then_some(u)
                            })
                    {
                        dep_dirs.insert(unit.join("out"));
                        if seen.insert(unit.clone()) {
                            queue.push((unit, dep.to_string()));
                        }
                    }
                }
            }
        }
        let source = deps.join("release_tools_check.rs");
        for item in [
            "Sim",
            "How",
            "Warning",
            "WarningKind",
            "WatchId",
            "RowChange",
            "Awake",
            "Marked",
            "Running",
            "Waiting",
            "Script",
            "OrderDependence",
            "first_order_dependence",
        ] {
            fs::write(&source, format!("use exact_game_core::{item};")).unwrap();
            let mut command = Command::new("rustc");
            command
                .args(["--crate-type=lib", "--edition=2021", "--emit=metadata"])
                .arg(&source)
                .arg("--out-dir")
                .arg(&deps)
                .arg("--extern")
                .arg(format!("exact_game_core={}", library.display()));
            for dir in &dep_dirs {
                command
                    .arg("-L")
                    .arg(format!("dependency={}", dir.display()));
            }
            let output = command.output().unwrap();
            if item == "Sim" {
                assert!(output.status.success());
            } else {
                let error = String::from_utf8_lossy(&output.stderr);
                assert!(
                    !output.status.success()
                        && error.contains("unresolved import")
                        && error.contains(item),
                    "{item}: {error}"
                );
            }
        }
        fs::remove_file(source).unwrap();
    }
}

/// Copies other component rows during `World::for_each_with`.
pub use exact_game_store::OtherRows;

mod paged;
mod paged_index;
#[cfg(debug_assertions)]
pub use paged::MapFault;
pub use paged::{
    prune_dead_entities, EntityMap, PagedDifference, PagedMap, PagedMut, PagedPage, PagedResource,
    PagedVec,
};

mod content;
pub use content::Content;
#[cfg(debug_assertions)]
pub use content::ContentWork;
