//! App sources for a plan that reaches the account sources (LLP 1172.009 E5): `exactAccount`,
//! `exactSignIn` and `exactSignOut` leave as calls like any app source, and the account
//! link's carrier answers them. The runner asks a host fact again at every settlement, so the
//! first `exactAccount` answer is kept and answers each later ask at once: the carrier opens a
//! new engine whenever the login changes, and this source lives no longer than its engine.
//! Every declared header's credential leaves as a sealed handle, unique to this source, that
//! only the carrier fills: the token never enters the runner, its records or its journal, and
//! a value the runner's store keeps under the same name is never sent. A host links this
//! source only for a plan that declares an account partition.
// `exact-engine-interim` includes this catalogue for its own app sources and never names this
// one.
#![allow(dead_code)]
use super::*;

const ACCOUNT: &str = "exactAccount";

/// [`AppSources`] that also answer the account sources, through the account link's carrier.
pub struct AccountSources {
    calls: AppSources,
    /// The carrier's `exactAccount` answer, once one landed.
    account: Option<Value>,
    /// 32 hexadecimal digits drawn when the source is made.
    seal: String,
}

impl AccountSources {
    /// Why the delivery to `ticket` was refused, when its answer did not fit its call.
    pub fn refusal(&self, ticket: Ticket) -> Option<&str> {
        self.calls.refusal(ticket)
    }

    /// The handle a declared header carries for the credential `name`: `\u{1}`, this
    /// source's seal, the name and `\u{1}`. No argument can forge it, since none knows the
    /// seal.
    pub fn sealed(&self, name: &str) -> String {
        format!("\u{1}{}{name}\u{1}", self.seal)
    }

    /// The seal every handle of this source begins with, after its `\u{1}`.
    pub fn seal(&self) -> &str {
        &self.seal
    }

    /// A source with a fresh seal: two hashes under the standard library's randomly keyed
    /// hasher, whose keys the system's randomness draws and no app can read.
    fn sealed_fresh() -> Self {
        use std::hash::{BuildHasher, Hasher};
        let draw = || {
            let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
            hasher.write_u8(1);
            hasher.finish()
        };
        Self {
            calls: AppSources::default(),
            account: None,
            seal: format!("{:016x}{:016x}", draw(), draw()),
        }
    }
}

impl Default for AccountSources {
    fn default() -> Self {
        Self::sealed_fresh()
    }
}

impl DataSource for AccountSources {
    #[inline(always)]
    fn answers_accounts() -> bool {
        true
    }

    /// Every credential a declared header names leaves sealed, whatever the runner's store
    /// holds under that name: only the carrier fills it, under the login and the grant.
    fn header_secret(&self, _: &Store, name: &str) -> Option<String> {
        Some(self.sealed(name))
    }

    fn query(&mut self, name: &str, args: &[Value]) -> Result<Value, DataError> {
        match (&self.account, name) {
            (Some(account), ACCOUNT) => Ok(account.clone()),
            _ => self.calls.query(name, args),
        }
    }
    fn answer(
        &mut self,
        store: &mut Store,
        source: &str,
        args: &[Value],
    ) -> Result<Answer, DataError> {
        match (&self.account, source) {
            (Some(account), ACCOUNT) => Ok(Answer::Now(account.clone())),
            _ => self.calls.answer(store, source, args),
        }
    }
    fn parse(
        &mut self,
        store: &mut Store,
        source: &str,
        args: &[Value],
        outcome: Outcome,
    ) -> Result<Answer, DataError> {
        self.calls.parse(store, source, args, outcome)
    }
    fn discard(&mut self, token: u64) {
        self.calls.discard(token);
    }
}

impl TicketHistory for AccountSources {
    fn finished_ticket(&mut self, ticket: Ticket, verdict: Verdict) {
        self.calls.finished_ticket(ticket, verdict);
    }
    fn ticket_verdict(&self, ticket: Ticket) -> Option<Verdict> {
        self.calls.ticket_verdict(ticket)
    }
    #[cfg(exact_app_calls)]
    fn keep_finished_tickets(&self) -> bool {
        self.calls.keep_finished_tickets()
    }
    #[cfg(exact_app_calls)]
    fn visit_ticket(&self) {
        self.calls.visit_ticket();
    }
}

impl Answering for AccountSources {
    type Clock = ();
    const CALLS: bool = true;
    fn fresh() -> Self {
        Self::sealed_fresh()
    }
    fn issued(&mut self, out: &RequestOut, capability: &Capability) -> bool {
        self.calls.issued(out, capability)
    }
    fn canonical_source(
        &self,
        ticket_map: &BTreeMap<u64, u64>,
        out: &mut Vec<u8>,
        opaque: &mut Vec<&'static str>,
        boundary_violations: &mut Vec<&'static str>,
    ) {
        self.calls
            .canonical_source(ticket_map, out, opaque, boundary_violations);
    }
    fn released(&mut self) -> Vec<Call<Capability>> {
        self.calls.released()
    }
    fn land(&mut self, plan: &Plan, ticket: Ticket, reply: Reply) -> Result<Outcome, String> {
        let issued = self.calls.issued.get(&ticket);
        let account = issued.is_some_and(|(source, _)| source == ACCOUNT);
        let outcome = self.calls.land(plan, ticket, reply)?;
        if let (true, Some(Ok(value))) = (account, &self.calls.landing) {
            self.account = Some(value.clone());
        }
        Ok(outcome)
    }
    fn wrote(runner: &mut Runner<Self>, verdict: Verdict, writes: &mut Vec<Write>) {
        Self::wrote_from(runner, |source| source, verdict, writes);
    }
}

impl Application for AccountSources {
    fn wrote_from<S: DataSource>(
        runner: &mut Runner<S>,
        application: fn(&mut S) -> &mut Self,
        verdict: Verdict,
        writes: &mut Vec<Write>,
    ) {
        let source = &mut application(runner.data()).calls;
        source.landing = None;
        let targets = std::mem::take(&mut source.landed);
        write_landed(runner, verdict, targets, writes);
    }
}
