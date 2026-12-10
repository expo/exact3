use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use exact_engine_api::*;

/// The slice drives the same loader and fault transport as a host.
pub struct Loaded<E: Engine, C = ()> {
    pub engine: E,
    pub loader: Loader<E::Capability>,
    pub faults: faults::Faults,
    now: Time,
    refused: Vec<(u64, Turn)>,
    turn_count: C,
}
impl<E: Engine> Loaded<E> {
    pub fn new(engine: E, faults: faults::Faults, body_ceiling: usize) -> Self {
        Self::with_counter(engine, faults, body_ceiling, ())
    }

    /// Read the absolute count, including turns made by callers that drive the engine directly.
    pub fn with_turn_count<C: Fn(&E) -> usize>(
        engine: E,
        faults: faults::Faults,
        body_ceiling: usize,
        turn_count: C,
    ) -> Loaded<E, C> {
        Loaded::with_counter(engine, faults, body_ceiling, turn_count)
    }
}

impl<E: Engine, C> Loaded<E, C> {
    fn with_counter(engine: E, faults: faults::Faults, body_ceiling: usize, turn_count: C) -> Self {
        Self {
            engine,
            faults,
            loader: Loader::new(body_ceiling),
            now: 0,
            refused: vec![],
            turn_count,
        }
    }
    fn pump(&mut self, already_reported: &mut usize) -> Vec<(Exchange, Verdict)> {
        self.faults.clock(self.now);
        self.loader.state.pump_ready(
            &mut self.engine,
            &mut self.faults,
            self.now,
            already_reported,
        )
    }
    /// Advance the live monotonic clock used by `deliver`, `take_work`, and `take_cancelled`
    /// without ever moving backwards past an explicit `settle(now)` timestamp (`LLP 1240.001` D3).
    pub fn set_now(&mut self, now: Time) {
        if now > self.now {
            self.now = now;
        }
    }
    /// Current monotonic clock timestamp held by this loaded session.
    pub fn now(&self) -> Time {
        self.now
    }
    pub fn settle(&mut self, now: Time) -> faults::Settled {
        self.now = now;
        let mut held = 0;
        self.pump(&mut held);
        loop {
            let settled = self.faults.settle(now);
            if settled.completed.is_empty() {
                return settled;
            }
            for (x, reply) in settled.completed {
                self.loader.complete(&x, reply, now);
            }
            self.pump(&mut held);
        }
    }
}

trait CountTurns<E> {
    fn count(&self, engine: &E) -> u64;
}

impl<E: Engine> CountTurns<E> for () {
    fn count(&self, engine: &E) -> u64 {
        engine.next_turn_index()
    }
}

impl<E, C: Fn(&E) -> usize> CountTurns<E> for C {
    fn count(&self, engine: &E) -> u64 {
        self(engine) as u64
    }
}

impl<E: Engine, C: CountTurns<E>> Engine for Loaded<E, C> {
    type Capability = Exchange;
    fn info(c: &Exchange) -> CapabilityInfo {
        c.info()
    }
    fn post(&mut self, event: Event) -> Verdict {
        self.engine.post(event)
    }
    fn run(&mut self) -> Verdict {
        self.engine.run()
    }
    fn sync(&mut self, question: Question) -> Result<Answered, Verdict> {
        self.engine.sync(question)
    }
    fn resize(&mut self, viewport: Viewport) -> Verdict {
        self.engine.resize(viewport)
    }
    fn refuse(&mut self, shown: exact_engine_api::Acknowledgement) -> Verdict {
        self.engine.refuse(shown)
    }
    fn acknowledge(&mut self, shown: Acknowledgement) -> Verdict {
        self.engine.acknowledge(shown)
    }
    fn completions_held(&self) -> bool {
        self.engine.completions_held()
    }
    fn deliver(&mut self, exchange: &Exchange, reply: Reply) -> Verdict {
        let mut held = 0;
        self.pump(&mut held);
        let queued = self.loader.complete(exchange, reply, self.now);
        if queued != Verdict::Queued {
            let at = self.turn_count.count(&self.engine);
            let turn = Turn {
                index: at + self.refused.len() as u64,
                cause: Cause::Deliver(exchange.info().ticket),
                writes: vec![],
                reads: vec![],
                verdict: queued,
                released: vec![],
                cancelled: vec![],
                url: self.engine.url(),
                arrival: None,
            };
            self.refused.push((at, turn));
            return queued;
        }
        self.faults.forget(exchange);
        self.pump(&mut held)
            .into_iter()
            .find(|(x, _)| x.same(exchange))
            .map_or(Verdict::Ended, |(_, v)| v)
    }
    fn take_work(&mut self) -> Vec<Work<Exchange>> {
        self.pump(&mut 0);
        self.faults.take_started()
    }
    fn take_cancelled(&mut self) -> Vec<Ticket> {
        self.pump(&mut 0);
        self.faults
            .take_aborted()
            .iter()
            .map(|e| e.info().ticket)
            .collect()
    }
    fn take_revision(&mut self) -> Result<Option<Revision>, String> {
        self.engine.take_revision()
    }
    fn open(&mut self, url: &str) -> Result<String, Refusal> {
        self.engine.open(url)
    }
    fn url(&self) -> String {
        self.engine.url()
    }
    fn turns(&self, from: u64) -> Vec<Turn> {
        // A loader refusal is a real boundary observation with no engine call.
        let earlier = self.refusals_before(from);
        let mut turns = self.engine.turns(from - earlier as u64);
        for turn in &mut turns {
            turn.index += self.refused.partition_point(|(at, _)| *at <= turn.index) as u64;
        }
        turns.extend(self.refused[earlier..].iter().map(|(_, turn)| turn.clone()));
        turns.sort_by_key(|turn| turn.index);
        turns
    }
    fn next_turn_index(&self) -> u64 {
        self.turn_count.count(&self.engine) + self.refused.len() as u64
    }
    fn forget_turns(&mut self, before: u64) {
        let earlier = self.refusals_before(before);
        self.engine.forget_turns(before - earlier as u64);
    }
}

impl<E: KeptAnswers, C: CountTurns<E>> KeptAnswers for Loaded<E, C> {
    fn open_kept(&mut self, url: &str, kept: &[u8]) -> Result<String, Refusal> {
        self.engine.open_kept(url, kept)
    }

    fn take_kept(&mut self) -> Option<Vec<u8>> {
        self.engine.take_kept()
    }
}

impl<E: Engine, C> Loaded<E, C> {
    fn refusals_before(&self, index: u64) -> usize {
        self.refused.partition_point(|(_, turn)| turn.index < index)
    }
}
