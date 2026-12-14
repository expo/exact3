//! The browser's shell over one session (LLP 1183 D10, D11): bytes in and out,
//! refusal codes, the wasm panic receipt and the one session an instance admits.
//! The world, its renderer, its views and its clock are the session's.
#![deny(unsafe_code)]
mod bridge;
#[doc(hidden)]
pub mod devices;
mod exports;
#[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
mod reload;
#[cfg(not(target_arch = "wasm32"))]
pub mod schema;
pub use bridge::{bridge_holding, bridge_messages, Bridge, HostRecord};
#[cfg(any(target_arch = "wasm32", test))]
#[doc(hidden)]
pub mod panic;

use core::{data, Game, Identity, InputEvent, Sim, ViewId};
use exact_game_session::Seed::{TimeTruncated, Unguarded};
pub use exact_game_session::{core, Entry, Reader, Renderer, Unread, KEPT};
use exact_game_session::{refusal, Origin, Refusal, CAP};
pub use exact_game_session::{DeliverySeed, Seed};
pub use exact_gpu_device::Capabilities;
use exact_gpu_device::{Command, Frame};

/// Supplies the game's drawing capabilities before the renderer first reads it.
pub trait WebGame: Game {
    fn producers(renderer: &mut Renderer);
    /// Constructs the page's renderer before its other producers are added.
    fn renderer(capabilities: Capabilities, generation: u32, lifetime: u64) -> Renderer {
        Renderer::single(capabilities, generation, lifetime)
    }
    /// The digests of the game's logic and simulation content (LLP 1183.000 F7),
    /// which its saves carry and a load checks: the identity its crate states,
    /// which its window's `main` gives too. There is no default, so two games
    /// never share one by leaving it out.
    fn identity() -> Identity;
    /// Optional game-specific inspection, as a JSON object; never changes the world.
    fn inspect(_: &Sim) -> String {
        "{}".into()
    }
}

type DeferredApply =
    fn(&mut exact_game_session::Session<()>, Box<dyn std::any::Any>) -> Result<(), Refusal>;
type Deferred = Box<dyn FnOnce(&mut exact_game_session::Session<()>) -> Result<(), Refusal>>;
enum QueuedKind {
    Input(InputEvent),
    Deferred(Deferred),
}
struct Queued {
    at_ms: f64,
    kind: QueuedKind,
}

/// One session and its byte buffers. All input and output allocations belong here.
/// The host serializes calls; the ring consumes or owns a frame before returning.
pub struct Session {
    pub bytes: Vec<u8>,
    pub output: Vec<u8>,
    pub message: String,
    /// The last refusal's code; empty after a call that was not refused.
    #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
    pub code: &'static str,
    #[cfg(all(target_arch = "wasm32", not(debug_assertions)))]
    refusal: Vec<u8>,
    session: exact_game_session::Session<()>,
    inspect: fn(&Sim) -> String,
    arena: u32,
    staged: bool,
    pending_stamp: Option<f64>,
    queued: Vec<Queued>,
    clamped: u64,
}

#[cfg(target_arch = "wasm32")]
const _: () = {
    use exact_game_session::{Session as GameSession, ViewStorage};
    const fn storage_bytes<V: ViewStorage>(_: fn(&Session) -> &GameSession<V>) -> usize {
        std::mem::size_of::<V>()
    }
    assert!(storage_bytes(|browser| &browser.session) == 0);
};

impl Session {
    /// Allocates an empty session; `make` admits arguments and the seed.
    pub fn new(generation: u32, identity: u64) -> Self {
        Self {
            bytes: vec![],
            output: vec![],
            message: String::new(),
            #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
            code: "",
            #[cfg(all(target_arch = "wasm32", not(debug_assertions)))]
            refusal: vec![],
            session: exact_game_session::Session::new_single(generation, identity),
            inspect: |_| "{}".into(),
            arena: 0,
            staged: false,
            pending_stamp: None,
            queued: vec![],
            clamped: 0,
        }
    }

    /// Records the host-negotiated GPU capability bitmask before `make`.
    #[inline]
    pub fn set_capabilities(&mut self, bits: u32) {
        self.session.set_capabilities(Capabilities(bits));
    }

    /// Sets the rebased worker-clock capture timestamp (ms) for the next live
    /// input or device event; nonfinite values clear any pending timestamp.
    #[inline]
    pub fn stamp(&mut self, at: f64) {
        self.pending_stamp = at.is_finite().then_some(at);
    }

    /// Late live inputs clamped to the next open tick (LLP 1221.000 D3.2).
    #[inline]
    pub fn clamped(&self) -> u64 {
        self.clamped
    }

    #[doc(hidden)]
    pub fn take_stamp(&mut self) -> Option<f64> {
        self.pending_stamp.take()
    }

    #[doc(hidden)]
    pub fn enqueue_deferred<T: 'static>(&mut self, at_ms: f64, data: T, apply: DeferredApply) {
        self.defer(at_ms, Box::new(move |sh| apply(sh, Box::new(data))));
    }

    fn defer(&mut self, at_ms: f64, apply: Deferred) {
        self.queued.push(Queued {
            at_ms,
            kind: QueuedKind::Deferred(apply),
        });
        self.session.wake();
    }

    fn deliver_item(&mut self, kind: QueuedKind) -> Result<(), Refusal> {
        match kind {
            QueuedKind::Input(mut event) => {
                if let Some(next) = self.session.next_tick() {
                    event.at = next;
                }
                self.session.input(event)
            }
            QueuedKind::Deferred(apply) => apply(&mut self.session),
        }
    }

    fn take_queued(&mut self) -> std::vec::IntoIter<Queued> {
        for i in 1..self.queued.len() {
            let mut j = i;
            while j > 0 && self.queued[j - 1].at_ms > self.queued[j].at_ms {
                self.queued.swap(j - 1, j);
                j -= 1;
            }
        }
        std::mem::take(&mut self.queued).into_iter()
    }

    #[doc(hidden)]
    pub fn flush_queued(&mut self) -> Result<(), Refusal> {
        if self.queued.is_empty() {
            return Ok(());
        }
        let mut items = self.take_queued();
        let done = items.try_for_each(|item| self.deliver_item(item.kind));
        self.queued.extend(items);
        done
    }

    /// Installs a baked look part for the compiled description, without a tick.
    #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
    pub fn looks<A: core::authoring::Authored>(&mut self, description: u64) -> u32 {
        let done = core::LookPart::decode(&self.bytes)
            .map_err(refusal::decode_error)
            .and_then(|part| self.session.install_look_part::<A>(description, &part));
        self.code(done)
    }

    /// The session this shell holds.
    #[doc(hidden)]
    pub fn shared(&mut self) -> &mut exact_game_session::Session<()> {
        &mut self.session
    }

    /// What a call of a capability's part of the shell did, as [`Session::code`]
    /// gives it: its refusal kept for the host to read.
    #[doc(hidden)]
    pub fn done(&mut self, done: Result<(), exact_game_session::Refusal>) -> u32 {
        self.code(done)
    }

    /// Bytes exported for the last refusal: UTF-8 in development, typed wire data in
    /// delivery, where a session a panic stopped reads its code: a panic that aborts
    /// at once runs no hook and returns from no call.
    #[inline]
    pub fn message_bytes(&self) -> &[u8] {
        #[cfg(all(target_arch = "wasm32", not(debug_assertions)))]
        if self.session.poisoned() {
            return [&b"E0001"[..], b"E0003"][usize::from(cfg!(panic = "immediate-abort"))];
        }
        #[cfg(all(target_arch = "wasm32", not(debug_assertions)))]
        return &self.refusal;
        #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
        self.message.as_bytes()
    }

    /// What a call did, as a code: 0 done, 1 refused, 2 poisoned; a refusal is
    /// kept for the host to read.
    #[inline(never)]
    fn code(&mut self, done: Result<(), Refusal>) -> u32 {
        let code = match &done {
            Ok(()) => 0,
            Err(_) if self.session.poisoned() => 2,
            Err(_) => 1,
        };
        #[cfg(all(target_arch = "wasm32", not(debug_assertions)))]
        match done {
            Ok(()) => self.refusal.clear(),
            Err(refused) => refused.write_into(&mut self.refusal),
        }
        #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
        {
            let refused = done.err();
            self.code = refused.as_ref().map_or("", |r| r.code);
            self.message = refused.map(|r| r.sentence).unwrap_or_default();
        }
        code
    }

    /// Reserves host input bytes; allocation failure leaves the old input intact.
    #[inline]
    pub fn allocate(&mut self, len: u32) -> *mut u8 {
        let more = (len as usize).saturating_sub(self.bytes.len());
        let done = self.session.healthy().and_then(|()| {
            let reserved = self.bytes.try_reserve(more);
            reserved.map_err(|_| refusal::alloc_failed())
        });
        if self.code(done) != 0 {
            return std::ptr::null_mut();
        }
        self.bytes.resize(len as usize, 0);
        self.bytes.as_mut_ptr()
    }

    /// Reads canonical game arguments followed by a little-endian u64 seed. The
    /// game's identity is asked for under the session's guard.
    #[inline]
    pub fn make<G: WebGame>(&mut self) -> u32 {
        let bytes = &self.bytes;
        let capabilities = self.session.capabilities();
        let done = self.session.make_with(
            || {
                let at = bytes.len().checked_sub(8);
                let at = at.ok_or_else(refusal::missing_seed)?;
                let seed = u64::from_le_bytes(bytes[at..].try_into().expect("eight bytes"));
                let args = bytes[..at].to_vec();
                Ok(Origin::of::<G>(G::identity(), args, seed, G::producers))
            },
            |generation, lifetime| G::renderer(capabilities, generation, lifetime),
        );
        if done.is_ok() {
            self.inspect = G::inspect;
            self.queued.clear();
            self.pending_stamp = None;
        }
        self.code(done)
    }

    /// Adds the input bytes to the source the world's supplied content resolves
    /// from (LLP 1183.004 K19) and leaves their digest in the output, as a
    /// little-endian `u64`, or refuses a world whose game registers no content.
    #[inline]
    pub fn supply(&mut self) -> u32 {
        let bytes = &self.bytes;
        let done = self.session.read(|sim| {
            let source = sim.content().ok_or_else(refusal::no_content);
            source.map(|source| source.add(bytes.as_slice()))
        });
        let done = done.and_then(|d| d.map(|digest| self.put(&digest.to_le_bytes())));
        self.code(done)
    }

    /// [`Session::make`] for a game that supplies content: its input is the
    /// content its new history starts from, then its arguments and seed
    /// (`exact_game_session::Origin::supplied`). The page fetches the content
    /// beside its wasm and passes it here.
    #[inline]
    pub fn make_supplied<G: WebGame>(&mut self) -> u32 {
        let bytes = &self.bytes;
        let capabilities = self.session.capabilities();
        let done = self.session.make_with(
            || {
                let at = bytes.len().checked_sub(8);
                let at = at.ok_or_else(refusal::missing_seed)?;
                let seed = u64::from_le_bytes(bytes[at..].try_into().expect("eight bytes"));
                let args = bytes[..at].to_vec();
                let identity = G::identity();
                Ok(Origin::supplied::<G>(identity, args, seed, G::producers))
            },
            |generation, lifetime| G::renderer(capabilities, generation, lifetime),
        );
        if done.is_ok() {
            self.inspect = G::inspect;
            self.queued.clear();
            self.pending_stamp = None;
        }
        self.code(done)
    }

    /// Leaves the target's pixels in the output, as two little-endian `u32`s.
    fn sized(&mut self, done: Result<[u32; 2], Refusal>) -> u32 {
        let done = done.map(|[w, h]| self.put(&(u64::from(h) << 32 | u64::from(w)).to_le_bytes()));
        self.code(done)
    }

    /// Replaces the output with `bytes`.
    fn put(&mut self, bytes: &[u8]) {
        self.output.clear();
        self.output.extend_from_slice(bytes);
    }

    /// Attaches view zero of `width` by `height` CSS pixels at the device pixel
    /// ratio `scale`; its target is the rounded product, whose pixels it leaves
    /// in the output.
    #[inline]
    pub fn attach(&mut self, id: u32, width: f32, height: f32, scale: f32) -> u32 {
        let done = match id {
            0 => self
                .session
                .attach_single(ViewId(id), [width, height], scale),
            _ => self.session.healthy().and(Err(refusal::one_view())),
        };
        self.sized(done)
    }

    /// Resizes the view and retires its old target in submission order; leaves
    /// the new target's pixels in the output.
    #[inline]
    pub fn resize(&mut self, id: u32, width: f32, height: f32, scale: f32) -> u32 {
        let done = self.session.resize(ViewId(id), [width, height], scale);
        self.sized(done)
    }

    /// Detaches a view, returning its retirement frame for submission.
    #[inline]
    pub fn detach(&mut self, id: u32) -> u32 {
        let done = self
            .session
            .detach(ViewId(id))
            .map(|frame| self.encode(frame, false));
        self.code(done)
    }

    /// Admits exactly one core event; malformed or past events are refused.
    #[inline]
    pub fn input(&mut self) -> u32 {
        let stamp = self.pending_stamp.take();
        let event = self.session.healthy().and_then(|()| {
            let event = data::decode::<InputEvent>(&self.bytes);
            event.map_err(|e| refusal::bad_input(refusal::decode_error(e)))
        });
        let done = event.and_then(|event| match stamp {
            Some(at_ms) if self.session.sim().is_some() => {
                self.queued.push(Queued {
                    at_ms,
                    kind: QueuedKind::Input(event),
                });
                self.session.wake();
                Ok(())
            }
            _ => self.session.input(event),
        });
        self.code(done)
    }

    /// Advances logical time only, then delivers; no clock or GPU is read.
    #[inline]
    pub fn advance(&mut self, n: u64) -> u32 {
        let done = self.flush_queued().and_then(|()| self.session.advance(n));
        self.code(done)
    }

    /// Reads the live clock at `now` milliseconds and runs the ticks due. Leaves
    /// in the output a byte (one: draw; two: the clock rests after this turn), the
    /// phase to draw at and the ticks run.
    #[inline]
    pub fn live(&mut self, now: f64) -> u32 {
        let valid = self
            .session
            .healthy()
            .and_then(|()| match now.is_finite() && now >= 0.0 {
                true => {
                    let now = [now, now.trunc()][usize::from(self.session.seeded(TimeTruncated))];
                    Ok((now, (now * 1e6 + 0.5) as u64))
                }
                false => Err(refusal::invalid_time()),
            });
        let done = valid
            .and_then(|(began_ms, now_ns)| self.live_placed(began_ms, now_ns))
            .map(|turn| {
                let waiting =
                    !self.queued.is_empty() && !self.session.sim().is_some_and(Sim::is_paused);
                let rest = self.session.rest(waiting);
                let mut out = [u8::from(turn.draw) | u8::from(rest) << 1; 9];
                out[1..5].copy_from_slice(&turn.phase.to_le_bytes());
                out[5..].copy_from_slice(&(turn.ticks as u32).to_le_bytes());
                self.put(&out);
            });
        self.code(done)
    }

    fn live_placed(
        &mut self,
        began_ms: f64,
        now_ns: u64,
    ) -> Result<exact_game_session::Turn, Refusal> {
        if self.queued.is_empty() {
            return self.session.live(now_ns);
        }
        let (ticks, phase, arriving) = self.session.live_due(now_ns)?;
        if arriving || ticks == 0 {
            return self.session.live_turn(0, phase);
        }
        let hz = std::num::NonZeroU32::new(self.session.clock().hz().max(1)).expect("nonzero");
        let k = ticks.min(u64::from(u8::MAX)) as u8;
        let mut items = self.take_queued();
        let mut ran = 0u64;
        for offset in 1..=k {
            while let Some(item) = items.as_slice().first() {
                let age_ns = ((began_ms - item.at_ms).max(0.0) * 1e6 + 0.5) as u64;
                let placed = exact_game_host::place(
                    exact_game_host::HostTime(age_ns),
                    hz,
                    k,
                    exact_game_host::HostTime(0),
                )
                .expect("k > 0");
                if placed.offset != offset {
                    break;
                }
                self.clamped += u64::from(placed.clamped);
                let item = items.next().expect("peeked");
                if let Err(why) = self.deliver_item(item.kind) {
                    self.queued.extend(items);
                    return Err(why);
                }
            }
            if let Err(why) = self.session.advance(1) {
                self.queued.extend(items);
                return Err(why);
            }
            ran += 1;
            if self.session.sim().is_some_and(Sim::is_paused) {
                break;
            }
        }
        self.queued.extend(items);
        self.session.live_turn(ran, phase)
    }

    /// Stops the live clock (one), so the time since its last reading is not
    /// played (suspension, a change of clock), and wakes it (two), so the world
    /// does not rest until a tick runs.
    #[inline]
    pub fn clock(&mut self, how: u32) -> u32 {
        let done = self.session.healthy().and_then(|()| {
            if how & 1 != 0 {
                self.flush_queued()?;
                self.session.stop();
            }
            if how & 2 != 0 {
                self.session.wake();
            }
            Ok(())
        });
        self.code(done)
    }

    /// Makes a reader of the session's deliveries (LLP 1183.000 F2).
    #[inline]
    pub fn reader(&mut self) -> Reader {
        self.session.reader()
    }
    /// Hands `reader` the world and what it has not read; refuses a reader
    /// another session made.
    #[inline]
    pub fn take(&mut self, reader: &Reader, f: &mut dyn FnMut(&Sim, Unread<'_>)) -> u32 {
        let done = self.session.take(reader, f);
        self.code(done)
    }
    #[doc(hidden)]
    pub fn seed_delivery(&mut self, seed: DeliverySeed) {
        self.session.seed_delivery(seed);
    }
    /// A check's rollback: holds confirmation and keeps a checkpoint to go back
    /// to. Only a check build exports this and the two after it.
    #[inline]
    pub fn hold(&mut self) -> u32 {
        let done = self.session.hold();
        self.code(done)
    }
    /// Goes back to the held checkpoint and presents it.
    #[inline]
    pub fn rewind(&mut self) -> u32 {
        self.queued.clear();
        self.pending_stamp = None;
        let done = self.session.rewind();
        self.code(done)
    }
    /// Confirms every tick run, and delivers what that confirmed.
    #[inline]
    pub fn confirm(&mut self) -> u32 {
        let done = self.session.confirm();
        self.code(done)
    }

    /// Leaves `frame` encoded in the output, for the binding to submit: in the
    /// live form when `live`, which is read only in the worker that made it.
    #[doc(hidden)]
    pub fn encode(&mut self, frame: Frame, live: bool) {
        use Command::*;
        self.arena = frame.bytes.len() as u32;
        self.staged = frame.commands.iter().any(|c| {
            matches!(
                c,
                CreateBuffer(..)
                    | CreateTexture(..)
                    | CreateMipTexture(..)
                    | CreateTextureView(..)
                    | CreateTextureViewMip { .. }
                    | CreateSampler(..)
                    | CreateAnisotropicSampler(..)
                    | CreateShaderModule(..)
                    | CreateBindGroupLayout(..)
                    | CreateBindGroup { .. }
                    | CreatePipelineLayout(..)
                    | CreateRenderPipeline(..)
                    | CreateComputePipeline(..)
            )
        });
        if live {
            frame.encode_live(&mut self.output);
        } else {
            self.output = exact_gpu_device::encode(&frame);
        }
    }

    /// Encodes what was made since the last frame, then the frame, for the binding
    /// to consume or own before it returns.
    #[inline]
    pub fn frame(&mut self, id: u32, phase: f32) -> u32 {
        let done = self.session.frame(ViewId(id), phase);
        let done = done.map(|(frame, _)| self.encode(frame, cfg!(target_arch = "wasm32")));
        self.code(done)
    }
    /// Encodes a frame with a caller-supplied post-render hook before wire encoding,
    /// leaving `0` bytes of overhead on callers that use [`Self::frame`].
    #[inline]
    pub fn frame_with(
        &mut self,
        id: u32,
        phase: f32,
        mut post: impl FnMut(&mut exact_game_session::Session<()>, &mut Frame) -> Result<(), Refusal>,
    ) -> u32 {
        let done = self
            .session
            .frame(ViewId(id), phase)
            .and_then(|(mut frame, _)| {
                post(&mut self.session, &mut frame)?;
                Ok(frame)
            });
        let done = done.map(|frame| self.encode(frame, cfg!(target_arch = "wasm32")));
        self.code(done)
    }
    /// Reports the renderer's rectangles and visible colour counts, without advancing.
    #[inline]
    pub fn report(&mut self, id: u32, phase: f32) -> u32 {
        let done = self.session.report_bytes(ViewId(id), phase);
        let done = done.map(|bytes| self.output = bytes);
        self.code(done)
    }
    /// Returns the simulation hash as hexadecimal UTF-8 bytes.
    #[inline]
    pub fn hash(&mut self) -> u32 {
        let done = self.session.hash();
        let done = done.map(|hash| self.output = data::hex16(hash).into_bytes());
        self.code(done)
    }
    /// Returns canonical save bytes; refuses a poisoned session.
    #[inline]
    pub fn save(&mut self) -> u32 {
        let done = self
            .flush_queued()
            .and_then(|()| self.session.save())
            .map(|bytes| self.output = bytes);
        self.code(done)
    }
    /// Loads a save of the game the session made, then refreshes the renderer and
    /// every view.
    #[inline]
    pub fn load(&mut self) -> u32 {
        self.pending_stamp = None;
        let done = self.session.load(&self.bytes);
        self.finish_load(done)
    }
    /// [`Session::load`] of a game that supplies content: it resolves from the
    /// source of the world it replaces, which follows the save.
    #[inline]
    pub fn load_supplied(&mut self) -> u32 {
        self.pending_stamp = None;
        let with = self.session.with_content(&self.bytes);
        let done = self.session.load(&with);
        self.finish_load(done)
    }

    // A refused load leaves the old world waiting for its queued releases.
    #[inline]
    fn finish_load(&mut self, done: Result<(), Refusal>) -> u32 {
        let status = self.code(done);
        if status == 0 {
            self.queued.clear();
        }
        status
    }

    /// Rebuilds all device resources after the ring recovers a lost generation.
    #[inline]
    pub fn rebuild(&mut self, generation: u32) -> u32 {
        let done = self.session.rebuild(generation);
        self.code(done)
    }
    /// The read-only state used by a host: the tick, the hash, the cap on ticks a
    /// reading of the clock runs, and the game's inspection, which runs under the
    /// session's guard.
    #[inline]
    pub fn state(&mut self) -> u32 {
        let inspect = self.inspect;
        let state = |sim: &Sim| {
            let (tick, hash, game) = (sim.tick().0, sim.hash(), inspect(sim));
            data::text(&[
                "{\"tick\":",
                &data::decimal(tick),
                ",\"hash\":\"",
                &data::hex16(hash),
                "\",\"cap\":",
                &data::decimal(CAP),
                ",\"game\":",
                &game,
                "}",
            ])
        };
        let done = match self.session.seeded(Unguarded) {
            true => self
                .session
                .healthy()
                .map(|()| state(self.session.sim().expect("made"))),
            false => self.session.read(state),
        };
        let done = done.map(|text| self.output = text.into());
        self.code(done)
    }
    /// One means draw, zero means rest, two means refused; never polls a device.
    pub fn wants_frame(&self, id: u32) -> u32 {
        self.session.wants_frame(ViewId(id)).map_or(2, u32::from)
    }
    #[inline]
    pub fn panicked(&self) -> bool {
        self.session.poisoned()
    }
    /// The world, to read, for a reader's part of the shell; none before `make` or once poisoned.
    #[inline]
    pub fn world(&self) -> Option<&Sim> {
        self.session.sim()
    }
    /// The tick the next advance admits. Refused sessions return the u64 sentinel.
    #[inline]
    pub fn next_tick(&self) -> u64 {
        self.session.next_tick().map_or(u64::MAX, |t| t.0)
    }
    #[inline]
    pub fn arena_len(&self) -> u32 {
        self.arena
    }
    #[inline]
    pub fn staged(&self) -> u32 {
        self.staged as u32
    }
}

/// The scenario crate, for the proof's hooks alone (`proof_exports!`).
#[cfg(exact_architecture)]
#[doc(hidden)]
pub use exact_game_scenario as scenario;
