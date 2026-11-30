//! The one stream of audio commands, the functions that make it from what a
//! simulation hands its host, and the producer that numbers it.
//!
//! The stream belongs to one history of a simulation (its lifetime): a new
//! simulation, a load, an opened checkpoint, a backward seek or a takeover begins
//! another. Each command has a sequence within its history, so a command pushed
//! twice is taken once. A command is stamped with a tick and a sample offset; one
//! that reaches the mixer after its tick was rendered starts at the mixer's cursor
//! and is reported late, with its lateness in samples ([`crate::Late`]).

use crate::refusal::{self, raise};
use crate::{BusId, Fault, Gain, Listener, Play, SoundId, Voice, PLAY};
use exact_game_core::data::Hasher;
use exact_game_core::math::{Pose, Vec3};
use exact_game_core::{
    Change, Component, CueKey, Data, Entity, Looks, Outbound, Owner, Read, Revision, Tick, Track,
    WorldPose,
};

/// What a voice is keyed by: its look's owner. An instance's key is the hash of its
/// scope and its key's bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Data)]
pub enum VoiceKey {
    Entity(Entity),
    Instance(u64),
}

/// What a voice plays and how, as its look declares it, and where its source is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VoiceState {
    pub sound: SoundId,
    pub bus: BusId,
    /// From 0 up to 256 at every point, as a cue's gain is.
    pub gain: Track<f32>,
    /// From 0 up to 256 at every point.
    pub pitch: Track<f32>,
    /// The owner's world translation. `None` is heard without a place.
    pub place: Option<Vec3>,
}

/// What a command does.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AudioKind {
    /// Starts a one-shot.
    Play { key: CueKey, play: Play },
    /// Starts a voice. A voice of the key that plays the same sound continues.
    Start { key: VoiceKey, voice: VoiceState },
    /// Changes a voice. A change of sound starts it again.
    Change { key: VoiceKey, voice: VoiceState },
    /// Stops a voice: its envelope releases.
    Stop { key: VoiceKey },
    /// The look store started over, as presented after this tick: after a restore
    /// (presented before any tick runs again) or a reader that fell behind. What was
    /// presented for a later tick is void: a look command queued for one is dropped
    /// when this is pushed, and a voice that started after this tick stops at once,
    /// unfaded, so what follows is what a run without it renders. The voices started
    /// or changed at this instant after it are every voice; any other is released.
    /// One-shots are untouched: they come from confirmed ticks.
    Rebuild,
    /// Sets a bus's gain, reached across one tick.
    BusGain { bus: BusId, gain: Gain },
    /// Sets where the listener is. Its rotation is finite; the mixer normalizes it.
    Listener {
        position: Vec3,
        rotation: exact_game_core::math::Quat,
    },
    /// Every sound fades out here: a suspension.
    Silence,
    /// Begins the batch's history at this tick, as the first command of its first
    /// batch. Every sound of the history before fades out at the mixer's cursor, and
    /// the history's ticks are counted from there at the batch's tick rate.
    History,
}

/// One command, at an instant: `offset` samples after the start of the tick `at`.
/// An offset is less than its tick's length in samples.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AudioCommand {
    pub at: Tick,
    pub offset: u32,
    pub kind: AudioKind,
}

impl AudioCommand {
    /// A command at the start of a tick.
    pub fn at(at: Tick, kind: AudioKind) -> AudioCommand {
        AudioCommand {
            at,
            offset: 0,
            kind,
        }
    }
}

/// A run of one history's stream: what is encoded, sent and pushed. Its commands'
/// sequences are `first`, `first + 1`, and so on, and their ticks are of `hz` ticks
/// a second at `rate` frames a second.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Batch {
    /// The history, by a number its producer gives it: greater than every history's
    /// before it on the same mixer.
    pub history: u64,
    pub rate: u32,
    pub hz: u32,
    pub first: u64,
    pub commands: Vec<AudioCommand>,
}

/// The first sample of a tick, counted from the start of tick zero at `hz` ticks
/// and `rate` frames a second: rounded down, so a tick's length depends on the tick
/// and the two rates alone.
pub(crate) fn first_sample(tick: u128, rate: u32, hz: u32) -> u128 {
    div_u32(tick * rate as u128, hz)
}

/// `n / d`, as `u128` division gives it, by three 64-bit divisions, each of a
/// remainder under `d` and 32 more bits: the mixer's divisors here are 32 bits,
/// and the module links no 128-bit division routine.
pub(crate) fn div_u32(n: u128, d: u32) -> u128 {
    let d = u64::from(d);
    let (high, low) = ((n >> 64) as u64, n as u64);
    let middle = ((high % d) << 32) | (low >> 32);
    let last = ((middle % d) << 32) | (low & 0xffff_ffff);
    (u128::from(high / d) << 64) | u128::from(((middle / d) << 32) | (last / d))
}

/// `n / d` rounded up, as `u128::div_ceil` gives it, a bit at a time: run once as
/// a voice starts, for a divisor too wide for [`div_u32`].
pub(crate) fn div_ceil_u64(mut n: u128, d: u64) -> u128 {
    let (d, mut quotient, mut remainder) = (u128::from(d), 0u128, 0u128);
    for _ in 0..128 {
        remainder = (remainder << 1) | (n >> 127);
        n <<= 1;
        quotient <<= 1;
        if remainder >= d {
            remainder -= d;
            quotient |= 1;
        }
    }
    quotient + u128::from(remainder != 0)
}

/// A tick's length in samples.
pub(crate) fn tick_length(tick: Tick, rate: u32, hz: u32) -> u128 {
    let tick = tick.0 as u128;
    first_sample(tick + 1, rate, hz) - first_sample(tick, rate, hz)
}

/// The producer's side of one history's stream: it numbers commands in the order
/// they are made, and remembers which voices on entities it last placed. A batch
/// the mixer refused is handed back ([`Stream::retry`]), so the stream goes on.
#[derive(Clone, Debug)]
pub struct Stream {
    history: u64,
    rate: u32,
    hz: u32,
    next: u64,
    begins: Option<Tick>,
    placed: Vec<Entity>,
    /// The last batch's first sequence, and each entity it placed or unplaced with
    /// whether it was placed before.
    last: u64,
    undo: Vec<(Entity, bool)>,
    seed: Option<Fault>,
}

impl Stream {
    /// A history that begins at a tick. Its first batch begins with
    /// [`AudioKind::History`].
    pub fn begin(history: u64, at: Tick, rate: u32, hz: u32) -> Stream {
        Stream {
            history,
            rate,
            hz,
            next: 0,
            begins: Some(at),
            placed: Vec::new(),
            last: 0,
            undo: Vec::new(),
            seed: None,
        }
    }

    /// The next batch: these commands, numbered after the last batch's.
    pub fn batch(&mut self, commands: impl IntoIterator<Item = AudioCommand>) -> Batch {
        self.last = self.next;
        self.undo.clear();
        let history = self.begins.take();
        let history = history.map(|at| AudioCommand::at(at, AudioKind::History));
        let commands: Vec<AudioCommand> = history.into_iter().chain(commands).collect();
        for command in &commands {
            match command.kind {
                AudioKind::Start { key, voice } | AudioKind::Change { key, voice } => {
                    self.place(key, voice.place.is_some())
                }
                AudioKind::Stop { key } => self.place(key, false),
                AudioKind::Rebuild => self.undo.extend(self.placed.drain(..).map(|e| (e, true))),
                _ => {}
            }
        }
        let first = self.next;
        self.next += commands.len() as u64;
        Batch {
            history: self.history,
            rate: self.rate,
            hz: self.hz,
            first,
            commands,
        }
    }

    /// The last batch, which the mixer refused, handed back: `instead` in place of its
    /// commands, numbered from where it began (after `History` again, if it began
    /// the history), and the places it made undone, as if it had never been made.
    /// Nothing taken before it is sent again. Its work is the refused batch's.
    ///
    /// # Panics
    /// When `refused` is not the last batch the stream made.
    pub fn retry(
        &mut self,
        refused: &Batch,
        instead: impl IntoIterator<Item = AudioCommand>,
    ) -> Batch {
        let end = refused.first + refused.commands.len() as u64;
        let last = (refused.history, refused.first, end) == (self.history, self.last, self.next);
        assert!(last, "retry a refused batch before making the next");
        if self.seed != Some(Fault::RetryKeepsNumbers) {
            self.next = refused.first;
            self.begins = (refused.first == 0).then(|| refused.commands[0].at);
        }
        let undo = std::mem::take(&mut self.undo).into_iter().rev();
        if self.seed != Some(Fault::RetryKeepsPlaces) {
            undo.for_each(|(entity, was)| self.place(VoiceKey::Entity(entity), was));
        }
        self.batch(instead)
    }

    #[doc(hidden)]
    #[cfg(debug_assertions)]
    pub fn seeded(self, seed: Fault) -> Stream {
        let seed = Some(seed);
        Stream { seed, ..self }
    }

    fn place(&mut self, key: VoiceKey, placed: bool) {
        let VoiceKey::Entity(entity) = key else {
            return;
        };
        match (self.placed.binary_search(&entity), placed) {
            (Err(i), true) => self.placed.insert(i, entity),
            (Ok(i), false) => drop(self.placed.remove(i)),
            _ => return,
        }
        self.undo.push((entity, !placed));
    }

    /// The entities whose voices the stream last placed, in order.
    pub fn placed(&self) -> &[Entity] {
        &self.placed
    }
}

/// The functions that make the stream. Each is a function of its inputs alone.
pub struct Commands;

impl Commands {
    /// A one-shot's start for each [`PLAY`] cue delivered or replayed, at the start
    /// of the cue's tick.
    ///
    /// # Panics
    /// When a [`PLAY`] cue does not hold a [`Play`].
    pub fn from_delivery<'a>(
        delivered: impl IntoIterator<Item = &'a Outbound>,
    ) -> Vec<AudioCommand> {
        let cues = delivered.into_iter().filter_map(|out| match out {
            Outbound::Cue(cue) | Outbound::Replayed(cue) => Some(cue),
            Outbound::Message(_) => None,
        });
        let plays = cues.filter(|cue| cue.key.kind == PLAY.id).map(|cue| {
            let play = cue
                .value::<Play>()
                .unwrap_or_else(|e| raise(refusal::cue_not_play(PLAY.name, refusal::at(&e))));
            let kind = AudioKind::Play { key: cue.key, play };
            AudioCommand::at(cue.key.tick, kind)
        });
        plays.collect()
    }

    /// The commands for the voices whose looks presents after the serial `since`
    /// added, changed or removed, in that order, and for the listener when one did,
    /// stamped at the last tick run. A store that starts over is restated whole
    /// after a [`AudioKind::Rebuild`], with the listener. A voice on an entity is
    /// placed at its world pose. Its work is the rows that changed, and every row
    /// there is when a listener changed (the look store has no index by look).
    ///
    /// A host that restores presents before it runs a tick again, and makes its
    /// commands from that present, so the rebuild is at the tick it went back to.
    ///
    /// # Panics
    /// When a [`Listener`] is declared on an instance, or on two entities.
    pub fn from_looks(looks: &Looks, since: u64, read: &Read) -> Vec<AudioCommand> {
        changed(looks, since, read, None, &mut 0)
    }

    /// A change for each voice and listener whose entity's world pose was marked
    /// after the revision `since`; for each voice the stream placed
    /// ([`Stream::placed`]) whose entity has no world pose now, which is heard
    /// unplaced from then on; and for the listener when its entity's pose was taken
    /// off, which hears from the origin. Stamped at the last tick run. Its work is
    /// the poses marked, read once, and the voices placed.
    pub fn from_poses(
        looks: &Looks,
        since: Revision,
        read: &Read,
        placed: &[Entity],
    ) -> Vec<AudioCommand> {
        poses(looks, since, read, placed, (None, &mut 0))
    }

    /// As [`Commands::from_looks`] then [`Commands::from_poses`], broken by a seeded
    /// failure, with the rows each half inspected.
    #[doc(hidden)]
    #[cfg(debug_assertions)]
    pub fn seeded(
        (looks, since, read): (&Looks, u64, &Read),
        (revision, placed): (Revision, &[Entity]),
        seed: Option<Fault>,
    ) -> (Vec<AudioCommand>, [u64; 2]) {
        let mut inspected = [0; 2];
        let mut made = changed(looks, since, read, seed, &mut inspected[0]);
        made.extend(poses(
            looks,
            revision,
            read,
            placed,
            (seed, &mut inspected[1]),
        ));
        (made, inspected)
    }
}

fn poses(
    looks: &Looks,
    since: Revision,
    read: &Read,
    placed: &[Entity],
    (seed, inspected): (Option<Fault>, &mut u64),
) -> Vec<AudioCommand> {
    let at = last_tick(read);
    let mut out = Vec::new();
    let voice = |entity: Entity, out: &mut Vec<AudioCommand>| {
        if let Some(voice) = looks.get::<Voice>(entity) {
            let owner = Owner::Entity(entity);
            let (key, voice) = (VoiceKey::Entity(entity), state(voice, &owner, read));
            out.push(AudioCommand::at(at, AudioKind::Change { key, voice }));
        }
    };
    // A listener that lost its pose is stated after the voices, as the origin.
    let mut lost = false;
    for (entity, present) in read.poses_marked(since) {
        *inspected += 1;
        let Some(entity) = entity else {
            continue;
        };
        if present {
            voice(entity, &mut out);
        }
        let listens = match seed {
            Some(Fault::ListenerByScan) if !present => {
                the_listener(looks, seed, inspected) == Some(entity)
            }
            _ => looks.get::<Listener>(entity).is_some(),
        };
        match (listens, present) {
            (true, true) => out.push(AudioCommand::at(at, hears(Some(entity), read))),
            (true, false) => lost |= seed != Some(Fault::KeepLostListener),
            _ => {}
        }
    }
    if seed != Some(Fault::KeepLostPose) {
        let lost = placed.iter().filter(|e| !read.has::<WorldPose>(**e));
        lost.for_each(|entity| voice(*entity, &mut out));
    }
    if lost {
        out.push(AudioCommand::at(at, hears(None, read)));
    }
    out
}

/// The last tick run: what a present after it shows.
fn last_tick(read: &Read) -> Tick {
    Tick(read.tick().0.saturating_sub(1))
}

fn state(voice: &Voice, owner: &Owner, read: &Read) -> VoiceState {
    let place = match owner {
        Owner::Entity(entity) => read
            .get::<WorldPose>(*entity)
            .map(|p| read.admit_world_pose(*entity, &p).translation),
        Owner::Instance { .. } => None,
    };
    VoiceState {
        sound: voice.sound,
        bus: voice.bus,
        gain: voice.gain,
        pitch: voice.pitch,
        place,
    }
}

/// Where the listener is: its entity's world pose, or the origin when no entity
/// hears or it has no pose.
fn hears(listener: Option<Entity>, read: &Read) -> AudioKind {
    let pose = listener.and_then(|e| {
        read.get::<WorldPose>(e)
            .map(|p| read.admit_world_pose(e, &p))
    });
    let pose = pose.unwrap_or(Pose::IDENTITY);
    AudioKind::Listener {
        position: pose.translation,
        rotation: pose.rotation,
    }
}

/// The one entity that declares a [`Listener`], refusing an instance or a second.
/// Every row there is was added by a present after serial zero, so the changes
/// since then name every row; those removed since are passed over.
fn the_listener(looks: &Looks, seed: Option<Fault>, inspected: &mut u64) -> Option<Entity> {
    let mut found: Option<Entity> = None;
    for change in looks.changes(0) {
        *inspected += 1;
        if change.look() != Listener::ID || looks.row::<Listener>(change.owner()).is_none() {
            continue;
        }
        let Owner::Entity(entity) = change.owner() else {
            raise(refusal::listener_on_instance());
        };
        match found {
            Some(other) if other != *entity && seed != Some(Fault::SecondListener) => {
                let (a, b) = (other.index, other.generation);
                raise(refusal::two_listeners(
                    a,
                    b,
                    entity.index,
                    entity.generation,
                ))
            }
            _ => found = found.or(Some(*entity)),
        }
    }
    found
}

fn changed(
    looks: &Looks,
    since: u64,
    read: &Read,
    seed: Option<Fault>,
    inspected: &mut u64,
) -> Vec<AudioCommand> {
    let at = last_tick(read);
    let outlives = seed == Some(Fault::VoiceOutlivesScope);
    let over = looks.starts_over(since) && !outlives;
    let mut out = Vec::new();
    if over {
        out.push(AudioCommand::at(at, AudioKind::Rebuild));
    }
    let mut listener = over && seed != Some(Fault::ForgetListener);
    for change in looks.changes(since) {
        *inspected += 1;
        let owner = change.owner();
        let kind = match (change.look(), change.change()) {
            (Voice::ID, Change::Removed) if outlives => continue,
            (Voice::ID, Change::Removed) => AudioKind::Stop {
                key: VoiceKey::of(owner),
            },
            (Voice::ID, added_or_changed) => {
                // A row a later present removed has no value: its removal follows.
                let Some((voice, _)) = looks.row::<Voice>(owner) else {
                    continue;
                };
                let (key, voice) = (VoiceKey::of(owner), state(voice, owner, read));
                match added_or_changed {
                    Change::Added => AudioKind::Start { key, voice },
                    _ => AudioKind::Change { key, voice },
                }
            }
            (Listener::ID, _) => {
                listener = true;
                continue;
            }
            _ => continue,
        };
        out.push(AudioCommand::at(at, kind));
    }
    if listener {
        let entity = the_listener(looks, seed, inspected);
        out.insert(over as usize, AudioCommand::at(at, hears(entity, read)));
    }
    if seed == Some(Fault::RestateVoices) {
        for (owner, voice) in looks.instances::<Voice>() {
            *inspected += 1;
            let (key, voice) = (VoiceKey::of(owner), state(voice, owner, read));
            out.push(AudioCommand::at(at, AudioKind::Change { key, voice }));
        }
    }
    out
}

impl VoiceKey {
    /// The key of a look's owner.
    pub fn of(owner: &Owner) -> VoiceKey {
        match owner {
            Owner::Entity(entity) => VoiceKey::Entity(*entity),
            Owner::Instance { scope, key } => {
                let mut hash = Hasher::new();
                hash.u64(scope.0 as u64);
                hash.u64(scope.1 as u64);
                hash.bytes(key);
                VoiceKey::Instance(hash.finish())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{div_ceil_u64, div_u32};

    /// Numerators at every width and divisors at the edges of their widths.
    fn cases() -> Vec<(u128, u64)> {
        let mut n = vec![0, 1, 2, u128::MAX, u128::MAX - 1, 1 << 64, (1 << 64) - 1];
        n.extend((0..128).map(|bit| 1u128 << bit));
        n.extend((0..128).map(|bit| (1u128 << bit) - 1));
        let mut x = 0x9e37_79b9_7f4a_7c15_f39c_c060_5ced_c834u128;
        for _ in 0..512 {
            x = x
                .wrapping_mul(0x2360_ed05_1fc6_5da4_4385_df64_9fcc_f645)
                .wrapping_add(1);
            n.extend([x, x >> 32, x >> 64, x >> 96]);
        }
        let mut d = vec![
            1,
            2,
            3,
            10,
            44_100,
            48_000,
            60,
            1 << 31,
            u32::MAX as u64 - 1,
        ];
        d.extend([
            u32::MAX as u64,
            1 << 32,
            (1 << 32) + 1,
            u64::MAX - 1,
            u64::MAX,
        ]);
        d.extend(n.iter().map(|&n| n as u64).filter(|&d| d != 0).take(64));
        n.iter()
            .flat_map(|&n| d.iter().map(move |&d| (n, d)))
            .collect()
    }

    /// The first case where `ours` gives other than `reference`.
    fn first_difference(
        ours: impl Fn(u128, u64) -> Option<u128>,
        reference: impl Fn(u128, u64) -> Option<u128>,
    ) -> Option<(u128, u64)> {
        cases()
            .into_iter()
            .find(|&(n, d)| ours(n, d) != reference(n, d))
    }

    fn narrow(d: u64) -> Option<u32> {
        u32::try_from(d).ok()
    }

    #[test]
    fn div_u32_is_u128_division() {
        let ours = |n, d| narrow(d).map(|d| div_u32(n, d));
        let reference = |n: u128, d| narrow(d).map(|d| n / u128::from(d));
        assert_eq!(first_difference(ours, reference), None);
    }

    #[test]
    fn div_ceil_u64_is_u128_division_rounded_up() {
        let ours = |n, d| Some(div_ceil_u64(n, d));
        let reference = |n: u128, d| Some(n.div_ceil(u128::from(d)));
        assert_eq!(first_difference(ours, reference), None);
    }

    #[test]
    #[cfg(debug_assertions)]
    fn seeded_div_u32_without_its_middle_remainder_is_refused() {
        let dropped = |n: u128, d: u32| {
            let d = u64::from(d);
            let (high, low) = ((n >> 64) as u64, n as u64);
            let middle = low >> 32;
            let last = ((middle % d) << 32) | (low & 0xffff_ffff);
            (u128::from(high / d) << 64) | u128::from(((middle / d) << 32) | (last / d))
        };
        let ours = |n, d| narrow(d).map(|d| dropped(n, d));
        let reference = |n: u128, d| narrow(d).map(|d| n / u128::from(d));
        assert!(first_difference(ours, reference).is_some());
    }

    #[test]
    #[cfg(debug_assertions)]
    fn seeded_div_ceil_u64_rounding_down_is_refused() {
        let ours = |n, d| Some(div_ceil_u64(n, d) - u128::from(n % u128::from(d) != 0));
        let reference = |n: u128, d| Some(n.div_ceil(u128::from(d)));
        assert!(first_difference(ours, reference).is_some());
    }
}
