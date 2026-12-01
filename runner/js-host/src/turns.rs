//! One realm and its host, driven a turn at a time (LLP 1189 §5.12): the
//! seam a data source holds. Before each turn the realm is given the turn's
//! time, recorded as a session input (H2); after a turn that retires the
//! realm, the host lets go of everything it held for it (H5). It is written
//! against [`JsRealm`] alone, so any engine behind the interface runs it.
use super::ModuleHost;
use exact_js_vm_api::{
    CallOutcome, Failure, JsRealm, Limits, Refusal, SessionInput, Shape, TurnOutcome, Value,
};

/// A clock input given to the realm, with the turn it was given before:
/// one entry of the session's record of time.
#[derive(Clone, Debug, PartialEq)]
pub struct Clocked {
    /// The turn, counted from the first this driver ran.
    pub turn: u64,
    /// What the realm returned to record.
    pub input: SessionInput,
}

/// A realm, its host and the clock inputs given to it, in order.
pub struct ModuleTurns<R: JsRealm> {
    /// The module's realm.
    pub realm: R,
    /// Its host.
    pub host: ModuleHost,
    record: Vec<Clocked>,
    /// The turns run.
    turn: u64,
}

impl<R: JsRealm> ModuleTurns<R> {
    /// `realm`, loaded, with `host`.
    pub fn new(realm: R, host: ModuleHost) -> Self {
        Self {
            realm,
            host,
            record: Vec::new(),
            turn: 0,
        }
    }

    /// Give the realm the time `now`, raised to the last time given, and
    /// record it with the turn about to run when it moved.
    fn time(&mut self, now: i64) -> Result<(), Refusal> {
        let now = self.host.clock(now);
        let input = self.realm.set_clock_ms(now)?;
        if self.record.last().map(|c| &c.input) != Some(&input) {
            let turn = self.turn;
            self.record.push(Clocked { turn, input });
        }
        Ok(())
    }

    /// Start `export` at the runner's time `now`.
    pub fn start_call(
        &mut self,
        now: i64,
        export: &str,
        args: &[Value],
        shapes: &[Shape],
        answer: &Shape,
    ) -> CallOutcome {
        if let Err(refusal) = self.time(now) {
            return CallOutcome::Settled(Err(refusal.into()));
        }
        let out = self
            .realm
            .start_call(export, args, shapes, answer, &mut self.host);
        self.turn += 1;
        self.after_turn();
        out
    }

    /// Deliver the host's next completion in a turn of its own, at the
    /// completion's time; `None` when none is ready. The time is given
    /// before the completion is taken, so a time the realm refuses leaves
    /// the completion with the host for a later step.
    pub fn step(&mut self) -> Option<TurnOutcome> {
        let (time, _) = self.host.peek()?;
        if let Err(refusal) = self.time(time) {
            return Some(TurnOutcome {
                failed: Some(Failure::Refused(refusal)),
                ..Default::default()
            });
        }
        let (_, request, completion) = self.host.next()?;
        let generation = self.realm.generation();
        let out = self
            .realm
            .deliver(generation, request, completion, &mut self.host);
        self.turn += 1;
        self.after_turn();
        Some(out)
    }

    fn after_turn(&mut self) {
        if self.realm.is_retired() {
            self.host.retire();
        }
    }

    /// The clock inputs given so far, each with its turn, for the
    /// session's record.
    pub fn record(&self) -> &[Clocked] {
        &self.record
    }

    /// The turns run so far.
    pub fn turns(&self) -> u64 {
        self.turn
    }

    /// A fork at this turn boundary: the realm with a fresh generation, and
    /// the host as it is.
    pub fn fork(&self) -> Result<Self, Refusal> {
        let snapshot = self.realm.snapshot()?;
        Ok(Self {
            realm: R::fork(&snapshot)?,
            host: self.host.clone(),
            record: self.record.clone(),
            turn: self.turn,
        })
    }

    /// The realm reopened in this session from its encoded image at this
    /// turn boundary, with the host as it is.
    pub fn restore(&self, limits: Limits) -> Result<Self, Refusal> {
        let image = R::encode_snapshot(&self.realm.snapshot()?);
        Ok(Self {
            realm: self.realm.restore_in_session(&image, limits, None)?,
            host: self.host.clone(),
            record: self.record.clone(),
            turn: self.turn,
        })
    }
}
