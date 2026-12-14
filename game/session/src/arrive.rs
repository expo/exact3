//! Pictures from files arriving (LLP 1183.006 B7, B8). A session given a catalogue
//! ([`Session::shelve`]) runs no tick, presents nothing and refuses a frame until
//! every record of `start` has arrived and the device holds its rows: each
//! `advance` or `live` meanwhile writes one bounded step of rows into the
//! producers, and the host submits [`Session::upload`] after it, which writes rows
//! to the device and draws nothing. Then the world presents at the tick it was made
//! at, with every picture there, and its clock starts. A rebuilt device is written
//! the same way: the session arrives again until the device that will present
//! holds every row. Shelving installs [`step`] as a plain function: a session
//! given no catalogue links none of it.

#[cfg(not(target_arch = "wasm32"))]
use crate::panicked;
use crate::{refusal, Refusal, Session};
use exact_game_asset::model_picture::{Encoding, EncodingSet};
use exact_game_asset::{Arrival, Catalogue, Missed, Shelf};
use exact_game_core::View;
use exact_game_render_core::{Adding, Renderer};
use exact_gpu_device::{Capabilities, Frame};
use std::any::Any;
#[cfg(not(target_arch = "wasm32"))]
use std::panic::{catch_unwind, AssertUnwindSafe};

/// The bytes a step writes unless the session is given another bound: the
/// renderer's own bound a frame.
pub const BOUND: u32 = 1 << 20;

/// One step of an arrival into the producers that draw it (`exact_game_2d::arrive`).
pub type Arrive = fn(&mut Renderer, &mut Arrival) -> Result<bool, Missed>;

struct Arriving {
    arrival: Arrival,
    arrive: Arrive,
    /// Every row of `start` is in the producers.
    written: bool,
}

/// Encodings a host can select when projecting a model catalogue for this device.
pub fn supported_encodings(caps: Capabilities) -> EncodingSet {
    let mut set = EncodingSet::RGBA8;
    if caps.contains(Capabilities::TEXTURE_COMPRESSION_ASTC) {
        set = set.with(Encoding::Astc4x4).with(Encoding::Astc8x8);
    }
    if caps.contains(Capabilities::TEXTURE_COMPRESSION_BC) {
        set = set.with(Encoding::Bc7);
    }
    set
}

fn missed((why, handle): Missed) -> Refusal {
    refusal::asset(handle, why.code(), why.fix())
}

/// The arrival of `start`'s pictures. Refused: a session shelved with
/// [`Session::shelve_with`], whose game is asked through [`Session::arrives`],
/// or shelved not at all.
fn arriving(s: &mut Session<impl crate::ViewStorage>) -> Result<&mut Arriving, Refusal> {
    let a = s.arrive.as_mut().ok_or_else(refusal::unshelved)?;
    a.1.downcast_mut::<Arriving>()
        .ok_or_else(refusal::shelved_with)
}

/// A step of arrival, which stops the clock: rows into the producers until every
/// one is there, then nothing until the device holds them; then the world
/// presents and the clock starts.
pub(crate) fn step(s: &mut Session<impl crate::ViewStorage>) -> Result<(), Refusal> {
    let copied = s.seeded(crate::Seed::OpensAtCopy);
    let renderer = s.renderer.as_mut().expect("shelved with a world");
    let a = s
        .arrive
        .as_mut()
        .and_then(|a| a.1.downcast_mut::<Arriving>());
    let a = a.expect("arriving while shelved");
    if !a.written {
        a.written = (a.arrive)(renderer, &mut a.arrival).map_err(missed)?;
        stated(renderer, &s.views, s.seed)?;
    }
    s.clock.stop();
    if a.written && (!renderer.writing() || copied) {
        (s.arriving, s.nudged) = (false, true);
        s.sync(0);
    }
    Ok(())
}

impl<V: crate::ViewStorage> Session<V> {
    /// Shelves the catalogue of a world's pictures (`make` first): `add` adds the
    /// producers that draw them from the shelf, and `arrive` writes a step of
    /// records into them. Refused: a catalogue the reader refuses, by its code.
    #[inline]
    pub fn shelve(
        &mut self,
        catalogue: Vec<u8>,
        add: fn(&mut Renderer, &Shelf),
        arrive: Arrive,
    ) -> Result<(), Refusal> {
        call!(self, |s| {
            s.ready()?;
            let caps = s.renderer.as_ref().expect("checked ready").capabilities();
            let catalogue = Catalogue::select_encoding(&catalogue, supported_encodings(caps))
                .map_err(|why| refusal::catalogue(why.code(), why.fix()))?;
            let shelf = Shelf::default();
            let arrival = Arrival::begin(&shelf, catalogue, begun(s));
            #[cfg_attr(not(debug_assertions), allow(unused_mut))]
            let mut arrival = arrival.map_err(|why| refusal::catalogue(why.code(), why.fix()))?;
            let renderer = s.renderer.as_mut().expect("checked ready");
            #[cfg(debug_assertions)]
            {
                use exact_game_asset::record::ReadSeed;
                use exact_game_render_core::RenderFault;
                if s.seed == Some(crate::Seed::DigestUnchecked) {
                    arrival.seed(ReadSeed::DigestUnchecked);
                }
                if s.seed == Some(crate::Seed::ChecksEachStep) {
                    arrival.seed(ReadSeed::CheckedEachStep);
                }
                if s.seed == Some(crate::Seed::LayersNotReplayed) {
                    renderer.inject(RenderFault::RebuildAsksNobody);
                }
            }
            add(renderer, &shelf);
            stated(renderer, &s.views, s.seed)?;
            let written = false;
            let arriving = Arriving {
                arrival,
                arrive,
                written,
            };
            s.arrive = Some((step, Box::new(arriving) as Box<dyn Any>));
            s.arriving = true;
            Ok(())
        })
    }

    /// The digests of the records `start` still waits for, in the order they are
    /// written; none once it has arrived, or when no catalogue is shelved.
    /// Refused: a catalogue shelved with [`shelve_with`](Self::shelve_with),
    /// whose game says what it wants through [`arrives`](Self::arrives).
    pub fn wanted(&mut self) -> Result<Vec<u64>, Refusal> {
        if self.arrive.is_none() {
            return Ok(vec![]);
        }
        arriving(self).map(|a| a.arrival.wanted().collect())
    }

    /// Gives the record fetched by `digest`, and wakes the session. Refused: bytes
    /// that do not hash to it, that the reader refuses, or that are not the picture
    /// its catalogue row places, naming the handle and the code.
    #[inline]
    pub fn record(&mut self, digest: u64, bytes: Vec<u8>) -> Result<(), Refusal> {
        call!(self, |s| {
            arriving(s)?.arrival.record(digest, bytes).map_err(missed)?;
            s.nudged = true;
            Ok(())
        })
    }

    /// The refusal of a host that could not fetch a record: it names the first
    /// handle whose record has not come, or that the game arrives its records
    /// itself ([`shelve_with`](Self::shelve_with)).
    pub fn absent(&mut self) -> Refusal {
        match arriving(self).map(|a| a.arrival.missing()) {
            Ok(Some(handle)) => missed((exact_game_asset::Refused::Absent, handle)),
            Ok(None) => refusal::unshelved(),
            Err(refused) => refused,
        }
    }

    /// Whether every record of `start` has arrived and the device holds it, or
    /// none was asked for ([`shelved`](Self::shelved) tells which).
    pub fn arrived(&self) -> bool {
        !self.arriving
    }

    /// Whether a catalogue was shelved: the session keeps its arrival once
    /// `start` has arrived.
    pub fn shelved(&self) -> bool {
        self.arrive.is_some()
    }

    /// The frame that writes the rows a step of arrival gave the producers to the
    /// device, at most the bound, and draws nothing: a host submits it after each
    /// step while `start` arrives (`Renderer::upload`). Empty when no row waits.
    #[inline]
    pub fn upload(&mut self) -> Result<Frame, Refusal> {
        call!(self, |s| {
            s.ready()?;
            let renderer = s.renderer.as_mut().expect("checked ready");
            #[cfg(debug_assertions)]
            if s.seed == Some(crate::Seed::OpensAtCopy) {
                return Ok(Frame {
                    commands: vec![],
                    bytes: vec![],
                });
            }
            Ok(renderer.upload())
        })
    }

    /// The rows arrival decoded, the indices and rectangles its checks of
    /// records' data visited, and the room of the renderer's queue of layer
    /// writes: for a check that arrival's work is bounded.
    #[doc(hidden)]
    pub fn arrival_work(&mut self) -> Option<(u64, u64, usize)> {
        let queue = self.renderer.as_ref()?.layer_queue_capacity();
        let a = arriving(self).ok()?;
        Some((a.arrival.rows, a.arrival.visits, queue))
    }

    /// The bytes a step of arrival and a frame write into layers, at most
    /// (`Renderer::layer_bound`): a shelf's arrival, a game's own included
    /// ([`Arrives::step`]), is given it at each step from the next. A shelf,
    /// of pictures or of the game's ([`shelve_with`](Self::shelve_with)),
    /// begins at the bound set before it, and a picture's row wider than it
    /// is refused by its arrival.
    pub fn layer_bound(&mut self, bytes: u32) -> Result<(), Refusal> {
        call!(self, |s| {
            s.ready()?;
            s.renderer
                .as_mut()
                .expect("checked ready")
                .layer_bound(bytes);
            let shelf = s.arrive.as_mut().map(|a| &mut a.1);
            if let Some(a) = shelf.and_then(|a| a.downcast_mut::<ArrivingWith>()) {
                a.bound = bytes;
            }
            if let Ok(a) = arriving(s) {
                a.arrival.bound(bytes);
            }
            Ok(())
        })
    }
}

/// Refuses a lit view's statement a game's producers made while they were handed
/// the renderer: one the renderer refuses, or one of a view attached unlit.
fn stated(
    renderer: &mut Renderer,
    views: &[View],
    _seed: Option<crate::Seed>,
) -> Result<(), Refusal> {
    renderer.unlit().map_err(refusal::content_error)?;
    #[cfg(debug_assertions)]
    if _seed == Some(crate::Seed::LateLitUnchecked) {
        return Ok(());
    }
    let late = views
        .iter()
        .find(|v| !v.linear_scene() && renderer.lit(v.id()));
    let late = late.map(View::id);
    late.map_or(Ok(()), |id| {
        renderer.unlight(id);
        Err(refusal::lit_late(id.0))
    })
}

/// Records a game arrives by its own rule in place of `start`'s pictures (the
/// groups of its models, `exact_game_3d::ModelArrival`), for
/// [`Session::shelve_with`]: what it waits for, each record given, and a step
/// that writes rows into its producers within a bound.
pub trait Arrives: 'static {
    /// The digests of the records it waits for, in the order they are written.
    fn wanted(&self) -> Vec<u64>;
    /// Gives the record fetched by `digest`. Refused: bytes that do not hash
    /// to it or that its reader refuses, naming the handle.
    fn record(&mut self, digest: u64, bytes: Vec<u8>) -> Result<(), Missed>;
    /// The handle of the first record not given.
    fn missing(&self) -> Option<u64>;
    /// Writes a step of rows into the producers, at most `bound` bytes in all
    /// (the session's [`layer_bound`](Session::layer_bound)): true once every
    /// row the first frame waits for is written.
    fn step(&mut self, renderer: &mut Renderer, bound: u32) -> Result<bool, Missed>;
}

/// A game's own arrival, and what the session keeps beside it.
struct ArrivingWith {
    /// The host's bound a step ([`Session::layer_bound`]): the renderer's when
    /// shelved, until set.
    bound: u32,
    written: bool,
    /// The game's [`Arrives`].
    arrives: Box<dyn Any>,
}

/// A step of a game's own arrival, which stops the clock, as [`step`] is for
/// pictures.
fn step_with<A: Arrives, V: crate::ViewStorage>(s: &mut Session<V>) -> Result<(), Refusal> {
    let copied = s.seeded(crate::Seed::OpensAtCopy);
    let ignored = s.seeded(crate::Seed::BoundIgnored);
    let ticks = s.seeded(crate::Seed::ArrivingTicks);
    let renderer = s.renderer.as_mut().expect("shelved with a world");
    let a = s.arrive.as_mut().and_then(|a| a.1.downcast_mut());
    let a: &mut ArrivingWith = a.expect("arriving while shelved");
    if !a.written {
        let bound = [a.bound, BOUND][usize::from(ignored)];
        let arrives = a.arrives.downcast_mut::<A>().expect("shelved by its game");
        a.written = arrives.step(renderer, bound).map_err(missed)?;
        stated(renderer, &s.views, s.seed)?;
    }
    if ticks {
        s.sim.as_mut().expect("shelved with a world").step(1);
    }
    s.clock.stop();
    if a.written && (!renderer.writing() || copied) {
        (s.arriving, s.nudged) = (false, true);
        s.sync(0);
    }
    Ok(())
}

impl<V: crate::ViewStorage> Session<V> {
    /// Shelves a catalogue whose records the game arrives by its own rule
    /// (`make` first): `add` adds the producers that draw them, given a new
    /// shelf and the catalogue, and makes what arrives them. It is given only
    /// what adds producers: a new generation, and the target format that
    /// changes with one, are the session's to make. The session then
    /// runs no tick and shows no frame until its step says the rows are
    /// written and the device holds them, as for `start`'s pictures ([`shelve`]);
    /// a host gives records through [`arrives`](Self::arrives) and submits
    /// [`upload`](Self::upload) after each step. Refused: what `add` refuses,
    /// before it adds a producer (a catalogue that lacks what the game draws).
    ///
    /// [`shelve`]: Self::shelve
    pub fn shelve_with<A: Arrives>(
        &mut self,
        catalogue: Vec<u8>,
        add: fn(&mut Adding<'_>, &Shelf, &[u8]) -> Result<A, Refusal>,
    ) -> Result<(), Refusal> {
        call!(self, |s| {
            s.ready()?;
            let default = s.seeded(crate::Seed::ShelfBoundDefault);
            let renderer = s.renderer.as_mut().expect("checked ready");
            let catalogue = if catalogue.starts_with(&exact_game_asset::catalogue::MAGIC) {
                Catalogue::select_encoding(&catalogue, supported_encodings(renderer.capabilities()))
                    .map_err(|why| refusal::catalogue(why.code(), why.fix()))?
            } else {
                catalogue
            };
            let bound = [renderer.layer_bound_now(), BOUND][usize::from(default)];
            let arrives = add(&mut Adding::new(renderer), &Shelf::default(), &catalogue)?;
            stated(renderer, &s.views, s.seed)?;
            let arriving = ArrivingWith {
                bound,
                written: false,
                arrives: Box::new(arrives),
            };
            s.arrive = Some((step_with::<A, V>, Box::new(arriving) as Box<dyn Any>));
            s.arriving = true;
            Ok(())
        })
    }

    /// What [`shelve_with`](Self::shelve_with) made, given to `f`, as one call
    /// of the session: a host asks it what it wants and gives it each record.
    /// Refused: a poisoned session, and one shelved otherwise or not at all.
    /// A panic in `f` poisons the session, as in any call.
    pub fn arrives<A: Arrives, T>(&mut self, f: impl FnOnce(&mut A) -> T) -> Result<T, Refusal> {
        #[cfg(debug_assertions)]
        if self.seed == Some(crate::Seed::ArrivesUnguarded) {
            return Ok(f(arrives_of(self)?));
        }
        call!(self, |s| {
            let done = f(arrives_of(s)?);
            s.nudged = true;
            Ok(done)
        })
    }
}

/// The game's arrival a session was shelved with. Refused: a session shelved
/// otherwise, or not at all.
fn arrives_of<A: Arrives>(s: &mut Session<impl crate::ViewStorage>) -> Result<&mut A, Refusal> {
    let a = s
        .arrive
        .as_mut()
        .and_then(|a| a.1.downcast_mut::<ArrivingWith>());
    let a = a.and_then(|a| a.arrives.downcast_mut::<A>());
    a.ok_or_else(refusal::unshelved)
}

/// The bound a shelf of pictures begins its arrival at: the renderer's, as
/// the host set it before shelving.
fn begun(s: &Session<impl crate::ViewStorage>) -> u32 {
    let default = s.seeded(crate::Seed::ShelfBoundDefault);
    let renderer = s.renderer.as_ref().expect("checked ready");
    [renderer.layer_bound_now(), BOUND][usize::from(default)]
}
