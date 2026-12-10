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
    pruned_before: u64,
    pruned_before_at: u64,
    pruned_tail: Option<(u64, u64)>,
    forgotten_merged: u64,
    #[cfg(test)]
    pub(crate) seed_skip_prune_refused: bool,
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
            pruned_before: 0,
            pruned_before_at: 0,
            pruned_tail: None,
            forgotten_merged: 0,
            #[cfg(test)]
            seed_skip_prune_refused: false,
            turn_count,
        }
    }
    /// Number of currently retained loader refusal records (bounded in $O(1)$ after `forget_turns`).
    pub fn retained_refused_len(&self) -> usize {
        self.refused.len()
    }
    #[inline]
    fn total_pruned(&self) -> u64 {
        self.pruned_before + self.pruned_tail.map_or(0, |(_, n)| n)
    }
    #[inline]
    fn pruned_at_or_before(&self, eng_idx: u64) -> u64 {
        let mut n = if self.pruned_before != 0 && eng_idx >= self.pruned_before_at {
            self.pruned_before
        } else {
            0
        };
        if let Some((tail_at, tail_count)) = self.pruned_tail {
            if eng_idx >= tail_at {
                n += tail_count;
            }
        }
        n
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
                index: at + self.total_pruned() + self.refused.len() as u64,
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
        let effective_from = from.max(self.forgotten_merged);
        let earlier_total = self.refusals_before_total(effective_from);
        let eng_from = effective_from.saturating_sub(earlier_total);
        let mut turns = self.engine.turns(eng_from);
        for turn in &mut turns {
            turn.index += self.pruned_at_or_before(turn.index)
                + self.refused.partition_point(|(at, _)| *at <= turn.index) as u64;
        }
        // Only filter out engine turns strictly older than `effective_from` once we have a newer
        // retained record (either a later engine turn or a retained refusal), preserving the
        // keep-newest rule even on engines with no-op `forget_turns`.
        let local_start = self
            .refused
            .partition_point(|(_, turn)| turn.index < effective_from);
        let has_refused = local_start < self.refused.len();
        if turns.len() > 1 || has_refused {
            turns.retain(|t| t.index >= effective_from);
        }
        turns.extend(
            self.refused[local_start..]
                .iter()
                .map(|(_, turn)| turn.clone()),
        );
        turns.sort_by_key(|turn| turn.index);
        turns
    }
    fn next_turn_index(&self) -> u64 {
        self.turn_count.count(&self.engine) + self.total_pruned() + self.refused.len() as u64
    }
    fn forget_turns(&mut self, before: u64) {
        let total = self.next_turn_index();
        if total == 0 {
            return;
        }
        let earlier_before = self.refusals_before_total(before);
        let engine_before = before.saturating_sub(earlier_before);
        self.engine.forget_turns(engine_before);
        #[cfg(test)]
        if self.seed_skip_prune_refused {
            return;
        }
        let eng_count = self.turn_count.count(&self.engine);
        let oldest_eng = if eng_count > 0 {
            engine_before.min(eng_count - 1)
        } else {
            0
        };
        if let Some((tail_at, tail_count)) = self.pruned_tail {
            if eng_count > 0 && tail_at <= oldest_eng {
                self.pruned_before += tail_count;
                self.pruned_before_at = self.pruned_before_at.max(tail_at);
                self.pruned_tail = None;
            }
        }
        let keep_from = before.min(total - 1);
        let cutoff = keep_from.saturating_sub(1);
        let mut drop_n = 0usize;
        let mut max_pruned_next = self.forgotten_merged;
        for (at, turn) in &self.refused {
            if turn.index >= cutoff {
                break;
            }
            if eng_count > 0 && *at <= oldest_eng {
                self.pruned_before += 1;
                self.pruned_before_at = self.pruned_before_at.max(*at);
            } else {
                match self.pruned_tail {
                    None => self.pruned_tail = Some((*at, 1)),
                    Some((tail_at, tail_count)) if tail_at == *at => {
                        self.pruned_tail = Some((tail_at, tail_count + 1));
                    }
                    Some(_) => break,
                }
            }
            max_pruned_next = max_pruned_next.max(turn.index + 1);
            drop_n += 1;
        }
        if drop_n != 0 {
            self.refused.drain(..drop_n);
            self.forgotten_merged = max_pruned_next;
            if self.refused.capacity() > 8 && self.refused.len() <= 2 {
                self.refused.shrink_to(4);
            }
        }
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
    fn refusals_before_total(&self, index: u64) -> u64 {
        self.total_pruned() + self.refused.partition_point(|(_, turn)| turn.index < index) as u64
    }
}
