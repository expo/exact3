use crate::{
    capsule::{schema, shapes},
    cause, fault,
    keeper::Keeper,
    refusal, Capsule, Error, Recorder,
};
use exact_game_core::{
    Checkpoint, Content, Delivery, Game, Identity, LoadError, Outbound, Policy, Sim, Tick,
};
/// Playback keeps a validated checkpoint at every boundary on its spacing, which starts at
/// the first multiple of the capsule's hash interval at or above these 64 ticks (under 128),
/// until it holds [`CHECKPOINT_CAP`].
pub const CHECKPOINT_INTERVAL: u64 = 64;
/// The most checkpoints playback keeps. When it would keep one more, the spacing doubles
/// and each checkpoint off a multiple of it is released; the start's is always kept, and a
/// saved checkpoint a seek loads is kept only on the spacing. The spacing is a multiple of
/// the hash interval, so every multiple of it is a boundary playback validates. Memory is
/// bounded however far playback runs, and no two kept checkpoints are further apart than
/// the larger of the first spacing and a thirty-second of the ticks played, which a backward
/// seek plays fewer ticks than.
pub const CHECKPOINT_CAP: usize = 64;
#[derive(Default)]
pub(crate) struct OpenOptions {
    pub source: Option<Content>,
    pub starts: Vec<(u64, u64)>,
    #[cfg(test)]
    pub fault: crate::Fault,
    #[cfg(test)]
    pub shape_fault: u8,
    /// Counts the checkpoints opening a replay opens.
    #[cfg(test)]
    pub opens: Option<std::rc::Rc<std::cell::Cell<u64>>>,
}

/// Runs a capsule's recorded input without trusting its recorded hashes and
/// records the observed run. A divergence search can compare the two capsules.
pub fn replay_recording<G: Game>(capsule: &Capsule, identity: Identity) -> Result<Capsule, Error> {
    let mut replay = Replay::open::<G>(capsule, identity)?;
    let mut recorder = Recorder::start(&replay.sim, 1)?;
    while replay.sim.tick() < capsule.end_tick() {
        let record = capsule.record(replay.sim.tick());
        for frame in record.frames {
            for event in frame.events() {
                replay.sim.input(event.clone()).map_err(cause::call)?;
            }
        }
        replay.step_tick()?;
        recorder.observe(&replay.sim)?;
    }
    recorder.finish()
}

/// Playback owns its mutations. A backward seek opens a new history; a new
/// Delivery receives captured, undelivered output once, including earlier ticks.
pub struct Replay {
    pub(crate) capsule: Capsule,
    sim: Sim,
    /// Kept checkpoints, on a spacing that is a multiple of the hash interval.
    keeper: Keeper,
    load: fn(&[u8], Option<&Content>) -> Result<Sim, LoadError>,
    source: Option<Content>,
    pub(crate) ticks_stepped: u64,
    pub(crate) ticks_folded: u64,
    halted: Option<Error>,
    good: Checkpoint,
    #[cfg(test)]
    pub(crate) fault: crate::Fault,
}
impl Replay {
    /// Refuses the running build's identity, schema, input shape, chance or rate
    /// mismatch, and every invalid argument payload, before loading any state.
    pub fn open<G: Game>(capsule: &Capsule, identity: Identity) -> Result<Self, Error> {
        Self::open_options::<G>(capsule, identity, OpenOptions::default())
    }
    /// Opens a supplied recording with a retained source for checkpoint reloads.
    /// Refuses missing content; `starts` applies only to a recording without a starting save.
    pub fn open_with<G: Game>(
        capsule: &Capsule,
        identity: Identity,
        source: &Content,
        starts: &[(u64, u64)],
    ) -> Result<Self, Error> {
        Self::open_options::<G>(
            capsule,
            identity,
            OpenOptions {
                source: Some(source.clone()),
                starts: starts.to_vec(),
                #[cfg(test)]
                fault: crate::Fault::None,
                #[cfg(test)]
                shape_fault: 0,
                #[cfg(test)]
                opens: None,
            },
        )
    }
    pub(crate) fn open_options<G: Game>(
        capsule: &Capsule,
        identity: Identity,
        _options: OpenOptions,
    ) -> Result<Self, Error> {
        capsule.validate(&crate::codec::CodecOptions::default())?;
        let h = &capsule.header;
        let d = Sim::describe::<G>();
        if h.identity != identity && !fault!(_options, IgnoreIdentity) {
            return Err(refusal::identity());
        }
        if h.schema != schema(&d) && !fault!(_options, IgnoreSchema) {
            return Err(refusal::schema());
        }
        if !fault!(_options, IgnoreShapes) {
            #[cfg(test)]
            let mode = _options.shape_fault;
            #[cfg(not(test))]
            let mode = 0;
            input_shapes(&h.input_shapes, &d.input_shapes, &shapes(&d), mode)?;
        }
        if h.chance != d.chance && !fault!(_options, IgnoreChance) {
            return Err(refusal::chance());
        }
        if h.tick_rate != d.tick_rate && !fault!(_options, IgnoreRate) {
            return Err(refusal::rate());
        }
        let args = exact_game_data::decode::<G::Args>(&h.initial_arguments)
            .map_err(|e| refusal::malformed(cause::decode(e)))?;
        for bytes in capsule
            .starting_save
            .iter()
            .chain(capsule.checkpoints.iter().map(|(_, bytes)| bytes))
        {
            let saved = Sim::inspect(bytes).map_err(load)?;
            if saved.identity != identity && !fault!(_options, IgnoreIdentity) {
                return Err(refusal::checkpoint_identity());
            }
            if (schema(&saved.description) != h.schema && !fault!(_options, IgnoreSchema))
                || (saved.description.tick_rate != h.tick_rate && !fault!(_options, IgnoreRate))
            {
                return Err(refusal::checkpoint_schema());
            }
            if saved.tick == h.start_tick
                && saved.arguments != h.initial_arguments
                && !fault!(_options, IgnoreStartingArguments)
            {
                return Err(refusal::starting_arguments());
            }
            if saved.seed != h.seed || saved.tick < h.start_tick || saved.tick > h.end_tick {
                return Err(refusal::checkpoint_seed());
            }
        }
        if fault!(_options, DefaultSetup) {
            let _ = Sim::new::<G>(G::Args::default(), h.seed, identity).map_err(registration)?;
        }
        let load = |bytes: &[u8], source: Option<&Content>| match source {
            Some(source) => Sim::load_with::<G>(bytes, source),
            None => Sim::load::<G>(bytes),
        };
        let mut sim = match &capsule.starting_save {
            Some(bytes) => load(bytes, _options.source.as_ref()).map_err(self::load)?,
            None => match &_options.source {
                Some(source) => {
                    Sim::new_with::<G>(args, h.seed, identity, source, &_options.starts)
                }
                None => Sim::new::<G>(args, h.seed, identity),
            }
            .map_err(registration)?,
        };
        if sim.tick() != h.start_tick {
            return Err(refusal::starting_tick());
        }
        let spacing = if fault!(_options, UnalignedSpacing) {
            CHECKPOINT_INTERVAL
        } else {
            CHECKPOINT_INTERVAL.div_ceil(h.hash_every) * h.hash_every
        };
        let keeper = Keeper::new(sim.tick(), sim.checkpoint(), spacing, CHECKPOINT_CAP);
        let good = sim.checkpoint();
        // Each record's events are admitted alone, as if queued at the start: one probe,
        // restored to the start after each record that queued any.
        let mut probe: Option<(Sim, Checkpoint)> = None;
        for r in capsule.records.iter().filter(|r| !r.frames.is_empty()) {
            if fault!(_options, OpenPerRecord) {
                probe = None;
            }
            let (probe, start) = probe.get_or_insert_with(|| {
                #[cfg(test)]
                if let Some(opens) = &_options.opens {
                    opens.set(opens.get() + 1);
                }
                let mut probe = good.open();
                let start = probe.checkpoint();
                (probe, start)
            });
            for f in &r.frames {
                f.validate()?;
                for e in f.events() {
                    if !fault!(_options, AcceptArguments) {
                        probe.input(e.clone()).map_err(|e| {
                            refusal::frame_input(f.name(), r.tick.0, cause::refused(e))
                        })?;
                    }
                }
            }
            probe.restore(start).map_err(cause::call)?;
        }

        Ok(Self {
            capsule: capsule.clone(),
            sim,
            keeper,
            load,
            source: _options.source,
            ticks_stepped: 0,
            ticks_folded: 0,
            halted: None,
            good,
            #[cfg(test)]
            fault: crate::Fault::None,
        })
    }
    pub fn sim(&self) -> &Sim {
        &self.sim
    }
    pub fn deliver(
        &mut self,
        delivery: &mut Delivery,
        policy: Policy,
    ) -> Result<Vec<Outbound>, Error> {
        if let Some(e) = &self.halted {
            return Err(e.clone());
        }
        self.sim.deliver(delivery, policy).map_err(cause::call)
    }
    fn bounds(&self, target: Tick) -> Result<(), Error> {
        if target < self.capsule.header.start_tick || target > self.capsule.end_tick() {
            return Err(refusal::outside(target.0));
        }
        Ok(())
    }
    pub fn step_to(&mut self, target: Tick) -> Result<(), Error> {
        if let Some(e) = &self.halted {
            return Err(e.clone());
        }
        // A boundary hook can panic after the world advances its clock.
        let mut attempted = self.sim.tick();
        if fault!(self, AllowPanic) {
            return self.step_inner(target, &mut attempted);
        }
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            self.step_inner(target, &mut attempted)
        })) {
            Ok(result) => {
                if let Err(e) = &result {
                    if !fault!(self, ForgetFailure) {
                        self.halted = Some(e.clone());
                    }
                }
                result
            }
            Err(_) => {
                let e = refusal::callback_panicked(attempted.0);
                if !fault!(self, KeepPoison) {
                    self.sim = self.good.open();
                }
                self.halted = Some(e.clone());
                Err(e)
            }
        }
    }
    fn step_inner(&mut self, target: Tick, attempted: &mut Tick) -> Result<(), Error> {
        self.bounds(target)?;
        if target < self.sim.tick() {
            return Err(refusal::before_playback());
        }
        while self.sim.tick() < target {
            *attempted = self.sim.tick();
            let r = self.capsule.record(*attempted);
            for f in &r.frames {
                for e in f.events() {
                    self.sim.input(e.clone()).map_err(cause::call)?;
                }
            }
            self.step_tick()?;
            if r.hash.is_some_and(|h| h != self.sim.hash())
                || r.emitted.is_some_and(|h| h != self.sim.emitted_digest())
            {
                return Err(refusal::hash_differs(r.tick.0));
            }
            if r.hash.is_some() {
                self.good = self.sim.checkpoint();
            }
            if r.hash.is_some() {
                self.keeper.thins = !fault!(self, KeepReplayCheckpoints);
                let (tick, sim) = (self.sim.tick(), &mut self.sim);
                self.keeper.offer(tick, || sim.checkpoint());
            }
        }
        Ok(())
    }
    /// A recorded tick must run: a pause without a resume cannot reach the end.
    fn step_tick(&mut self) -> Result<(), Error> {
        let tick = self.sim.tick();
        self.sim.step(1);
        self.ticks_stepped += 1;
        if self.sim.tick() == tick {
            let error = refusal::stalled(tick.0, self.capsule.end_tick().0);
            self.halted = Some(error.clone());
            if fault!(self, RetryStalledPlayback) {
                self.sim.step(1);
                self.ticks_stepped += 1;
            }
            return Err(error);
        }
        Ok(())
    }
    /// Plays the capsule to its end, then the events it carries for the end tick, which did
    /// not finish where it was recorded (`Recorder::crashed`), and that tick: a capsule a
    /// panic left reaches the same panic, refused as E0980.
    pub fn step_pending(&mut self) -> Result<(), Error> {
        self.step_to(self.capsule.end_tick())?;
        for e in &self.capsule.pending {
            self.sim.input(e.clone()).map_err(cause::call)?;
        }
        let tick = self.sim.tick().0;
        let step = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.sim.step(1)));
        step.map_err(|_| {
            self.sim = self.good.open();
            let e = refusal::callback_panicked(tick);
            self.halted = Some(e.clone());
            e
        })
    }
    /// Forward seek plays continuously. Backward seek starts a new history from
    /// the nearest retained or recorded checkpoint, retaining its pending output.
    pub fn seek(&mut self, target: Tick) -> Result<(), Error> {
        self.bounds(target)?;
        if self.halted.is_some() || target < self.sim.tick() {
            self.restore_nearest(target)?;
        }
        self.step_to(target)
    }
    fn restore_nearest(&mut self, target: Tick) -> Result<(), Error> {
        let kept = self.keeper.before(target).0;
        let saved = &self.capsule.checkpoints;
        let saved = saved
            .get(at_or_before(saved, target))
            .filter(|(t, _)| *t > kept);
        if let Some((tick, bytes)) = saved {
            let mut loaded = (self.load)(bytes, self.source.as_ref()).map_err(load)?;
            let r = self.capsule.record(Tick(tick.0 - 1));
            if r.hash != Some(loaded.hash()) || r.emitted != Some(loaded.emitted_digest()) {
                return Err(refusal::checkpoint_hash());
            }
            if self.keeper.due(*tick) || fault!(self, SavedOffSpacing) {
                let checkpoint = loaded.checkpoint();
                self.keeper.thins = !fault!(self, KeepReplayCheckpoints);
                match self.keeper.find(*tick) {
                    Ok(at) => self.keeper.list[at].1 = checkpoint,
                    Err(at) => self.keeper.keep(at, *tick, checkpoint),
                }
            }
            self.sim = loaded;
        } else {
            self.sim = self.keeper.before(target).1.open();
        }
        self.good = self.sim.checkpoint();
        self.halted = None;
        if fault!(self, DropPending) {
            let mut delivery = Delivery::new(self.sim.lifetime());
            self.sim
                .deliver(&mut delivery, Policy::Live)
                .map_err(cause::call)?;
        }
        Ok(())
    }
    pub(crate) fn save_at(&mut self, target: Tick) -> Result<Vec<u8>, Error> {
        self.bounds(target)?;
        if fault!(self, SearchFromStart) {
            self.sim = self.keeper.list[0].1.open();
        } else {
            self.restore_nearest(target)?;
        }
        self.step_to(target)?;
        Ok(self.sim.save())
    }
    #[cfg(test)]
    pub(crate) fn kept_checkpoints(&self) -> Vec<Tick> {
        self.keeper.list.iter().map(|(t, _)| *t).collect()
    }
    /// A new history with captured output; refuses takeover while playback is halted.
    pub fn take_over(mut self) -> Result<Sim, Error> {
        if let Some(e) = self.halted {
            return Err(e);
        }
        Ok(self.sim.checkpoint().open())
    }
}

fn load(e: LoadError) -> Error {
    refusal::load(cause::load(e))
}
fn registration(e: exact_game_core::SimError) -> Error {
    refusal::registration(cause::sim(e))
}

/// The index of the last of a tick-ordered list at or before `target`, or `usize::MAX`
/// where none is (so `get` finds nothing).
fn at_or_before<T>(list: &[(Tick, T)], target: Tick) -> usize {
    list.partition_point(|(t, _)| *t <= target).wrapping_sub(1)
}

/// A capsule's input contract against this build's (its input `shape`, and `current`, its
/// input metadata, `capsule::shapes`): the
/// declared inputs' shapes in their declared order; each variant by its tag, in declared
/// order, and by its fingerprint, which a delivery keeps where it holds no names. A name is
/// compared only where both sides hold one. Metadata written before fingerprints opens only
/// where both sides hold every name. A refusal names the first input that differs by its id
/// or fingerprint, and by its name where a side holds it.
pub(crate) fn input_shapes(
    recorded: &[u8],
    shape: &exact_game_core::data::Shape,
    current: &[u8],
    _mode: u8,
) -> Result<(), Error> {
    use crate::events::Inputs;
    use exact_game_core::data::{variant_id, Field, Shape};
    /// An input: its id, and its name where this build holds one.
    type At<'a> = (u64, &'a str);
    fn malformed(e: exact_game_core::data::DecodeError) -> Error {
        refusal::shapes_malformed(cause::decode(e))
    }
    fn changed((id, name): At<'_>) -> Error {
        match name {
            "" => refusal::shape_changed_id(id),
            _ => refusal::shape_changed(id, name.to_owned()),
        }
    }
    fn fields(a: &[Field], b: &[Field], at: At<'_>) -> Result<(), Error> {
        if a.len() != b.len() || a.iter().zip(b).any(|(a, b)| a.tag != b.tag) {
            return Err(changed(at));
        }
        for (a, b) in a.iter().zip(b) {
            same(&a.shape, &b.shape, at)?;
        }
        Ok(())
    }
    fn same(a: &Shape, b: &Shape, at: At<'_>) -> Result<(), Error> {
        match (a, b) {
            (Shape::Record(a), Shape::Record(b)) if a.id == b.id => {
                fields(&a.fields, &b.fields, (b.id, b.name))
            }
            (Shape::Enum(a), Shape::Enum(b)) if a.id == b.id => {
                for v in &a.variants {
                    let id = variant_id(a.id, v.tag);
                    let current = b.variants.iter().find(|c| c.tag == v.tag);
                    let current = current.ok_or_else(|| refusal::shape_variant_id(id))?;
                    fields(&v.fields, &current.fields, (id, current.name))?;
                }
                Ok(())
            }
            (Shape::Seq(a, _), Shape::Seq(b, _)) | (Shape::Option(a), Shape::Option(b)) => {
                same(a, b, at)
            }
            (Shape::Array(a, n), Shape::Array(b, m)) if n == m => same(a, b, at),
            _ if a == b => Ok(()),
            _ => Err(changed(at)),
        }
    }
    let saved = Inputs::read(recorded, malformed)?;
    #[cfg(test)]
    if _mode == 1 && recorded != current {
        return Err(changed((0, "input codec")));
    }
    let now = Inputs::read(current, malformed)?;
    // The seeds: names compared where one side holds none (3), fingerprints not compared (4).
    let either = |name: &str| name.is_empty() && _mode != 3;
    for (id, variants) in &saved.enums {
        let declared = now.enums.iter().find(|(e, _)| e == id).map(|(_, v)| &v[..]);
        let declared = declared.unwrap_or_default();
        let mut after = None;
        for v in variants {
            let input = variant_id(*id, v.tag);
            let Some(at) = declared.iter().position(|n| n.tag == v.tag) else {
                return Err(match v.name.as_str() {
                    "" => refusal::shape_variant_id(input),
                    name => refusal::shape_variant(input, name.to_owned()),
                });
            };
            let n = &declared[at];
            if after.is_some_and(|before| at < before) {
                return Err(changed((input, &n.name)));
            }
            after = Some(at);
            if v.print != 0 && n.print != 0 {
                if v.print != n.print && _mode != 4 {
                    let by_print = declared.iter().find(|d| d.print == v.print);
                    let name = match v.name.as_str() {
                        "" => by_print.map_or("", |d| d.name.as_str()),
                        name => name,
                    };
                    return Err(match name {
                        "" => refusal::input_print_id(v.print, v.tag),
                        _ => refusal::input_print(name.to_owned(), v.print, v.tag),
                    });
                }
            } else if v.name.is_empty() || n.name.is_empty() {
                return Err(refusal::unprinted());
            }
            if !(n.name == v.name || either(&n.name) || either(&v.name)) {
                return Err(changed((input, &v.name)));
            }
        }
    }
    #[cfg(test)]
    if _mode == 2 {
        return saved
            .shape
            .evolved(shape, 0, &mut Default::default())
            .map_err(|e| refusal::malformed(cause::decode(e)));
    }
    let at = match shape {
        Shape::Record(r) => (r.id, r.name),
        _ => (0, ""),
    };
    same(&saved.shape, shape, at)
}

#[cfg(test)]
mod content_shapes {
    use super::*;
    use exact_game_core::data::Shape;
    fn mutate(shape: &mut Shape, reorder: bool) {
        match shape {
            Shape::Record(r) => {
                if reorder && r.name.ends_with("Ray") {
                    r.fields.swap(0, 1);
                }
                for f in &mut r.fields {
                    mutate(&mut f.shape, reorder);
                }
            }
            Shape::Enum(e) => {
                if !reorder {
                    e.variants.retain(|v| v.name != "Content");
                }
                for v in &mut e.variants {
                    for f in &mut v.fields {
                        mutate(&mut f.shape, reorder);
                    }
                }
            }
            Shape::Seq(s, _) | Shape::Array(s, _) | Shape::Option(s) => mutate(s, reorder),
            _ => {}
        }
    }
    /// A fixture's bytes. It is kept as hexadecimal text: the tree holds no file with a NUL.
    fn unhex(text: &str) -> Vec<u8> {
        let digits: Vec<u8> = text.bytes().filter(u8::is_ascii_hexdigit).collect();
        let byte =
            |pair: &[u8]| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap();
        digits.chunks(2).map(byte).collect()
    }
    fn acceptance(reorder: bool, shape_fault: u8) -> bool {
        let mut capsule = Capsule::decode(&unhex(include_str!(
            "../tests/fixtures/legacy-input.capsule.hex"
        )))
        .unwrap();
        if reorder {
            let mut shape = Sim::describe::<super::legacy_content::Legacy>().input_shapes;
            mutate(&mut shape, true);
            capsule.header.input_shapes = crate::events::metadata(&shape);
            capsule.original = None;
            capsule = Capsule::decode(&capsule.encode()).unwrap();
        }
        let result = Replay::open_options::<super::legacy_content::Legacy>(
            &capsule,
            Identity::default(),
            OpenOptions {
                shape_fault,
                ..Default::default()
            },
        );
        match (reorder, result) {
            (false, Ok(mut replay)) => {
                replay.step_to(Tick(3)).unwrap();
                Some(replay.sim().hash()) == capsule.records.last().unwrap().hash
            }
            (true, Err(error)) => {
                let text = error.to_string();
                text.contains("Ray") && text.contains("use the recorded build")
            }
            _ => false,
        }
    }
    #[test]
    fn variant_growth_plays_and_record_reordering_is_refused() {
        assert!(acceptance(false, 0));
        assert!(acceptance(true, 0));
    }
    #[cfg(debug_assertions)]
    #[test]
    fn seeded_shape_comparisons_are_refused() {
        assert!(
            !acceptance(false, 1),
            "byte comparison accepted variant growth"
        );
        assert!(
            !acceptance(true, 2),
            "evolution rejected the reordered payload"
        );
    }
}

#[cfg(test)]
#[path = "../tests/legacy_content.rs"]
pub(crate) mod legacy_content;

#[cfg(test)]
#[path = "../tests/supplied.rs"]
mod supplied;
