//! One fault transport for tests, drives and verification (LLP 1172.000 E16).
use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;

#[derive(Clone, Debug)]
pub enum Action {
    Answer(Reply),
    Unreachable,
    Dropped {
        status: u16,
        headers: Vec<(String, String)>,
    },
    Pass,
}
#[derive(Clone, Debug)]
pub struct Row {
    pub prefix: String,
    pub method: Option<String>,
    pub action: Action,
    pub after: Time,
    pub park: bool,
    pub times: Option<u32>,
}
struct Entry {
    row: Row,
    left: Option<u32>,
    hits: u32,
    armed: bool,
}
struct Pending {
    exchange: Exchange,
    row: usize,
    due: Time,
    reply: Reply,
}
#[derive(Default)]
pub struct Faults {
    rows: Vec<Entry>,
    pending: Vec<Pending>,
    started: Vec<Work<Exchange>>,
    aborted: Vec<Exchange>,
    now: Time,
    #[cfg(test)]
    pub(crate) release_parked: bool,
    #[cfg(test)]
    pub(crate) wrong_answer: bool,
}
#[derive(Default, Debug)]
pub struct Settled {
    pub completed: Vec<(Exchange, Reply)>,
    /// Row index and token for each answer that remains parked.
    pub parked: Vec<(usize, Exchange)>,
}
impl Faults {
    pub fn new(rows: Vec<Row>) -> Result<Self, String> {
        let mut this = Self::default();
        for row in rows {
            if row.prefix.is_empty() {
                return Err("fault prefix is empty: supply a URL prefix".into());
            }
            if row.times == Some(0) {
                return Err("fault times is zero: supply a positive count".into());
            }
            this.rows
                .retain(|e| e.row.prefix != row.prefix || e.row.method != row.method);
            this.rows.push(Entry {
                left: row.times,
                row,
                hits: 0,
                armed: true,
            });
        }
        Ok(this)
    }
    fn parked(&self, row: usize) -> bool {
        let park = self.rows[row].row.park;
        #[cfg(test)]
        let park = park && !self.release_parked;
        park
    }
    pub fn clock(&mut self, now: Time) {
        self.now = now;
    }
    pub fn pass(&mut self, prefix: &str) -> bool {
        let mut found = false;
        for entry in self.rows.iter_mut().filter(|e| e.row.prefix == prefix) {
            entry.armed = false;
            found = true;
        }
        found
    }
    pub fn hits(&self) -> Vec<u32> {
        self.rows.iter().map(|e| e.hits).collect()
    }
    pub fn take_started(&mut self) -> Vec<Work<Exchange>> {
        rust_core::mem::take(&mut self.started)
    }
    pub fn take_aborted(&mut self) -> Vec<Exchange> {
        rust_core::mem::take(&mut self.aborted)
    }
    /// Complete only what is due at `now`; a parked answer never advances the clock.
    pub fn settle(&mut self, now: Time) -> Settled {
        self.now = now;
        let mut result = Settled::default();
        let mut waiting = vec![];
        for p in rust_core::mem::take(&mut self.pending) {
            if let Some(failed) = p.exchange.failure() {
                result.completed.push((p.exchange, failed));
            } else if !p.exchange.live() {
                continue;
            } else if self.parked(p.row) {
                result.parked.push((p.row, p.exchange.clone()));
                waiting.push(p);
            } else if p.due <= now {
                let reply = p.reply;
                #[cfg(test)]
                let reply = if self.wrong_answer {
                    Reply::Failed {
                        kind: exact_engine_api::FailureKind::Network,
                        message: "seeded wrong answer".into(),
                    }
                } else {
                    reply
                };
                result.completed.push((p.exchange, reply));
            } else {
                waiting.push(p);
            }
        }
        self.pending = waiting;
        result
    }
    /// Explicit release ignores `after`: the test chooses when a parked reply arrives.
    pub fn release(&mut self, exchange: &Exchange) -> Result<(Exchange, Reply), String> {
        let i = self
            .pending
            .iter()
            .position(|p| p.exchange.same(exchange) && self.rows[p.row].row.park)
            .ok_or("exchange is not parked: select a token reported by settle")?;
        if !exchange.live() {
            return Err("exchange ended: issue a new request".into());
        }
        let p = self.pending.remove(i);
        Ok((p.exchange, p.reply))
    }
    pub(crate) fn forget(&mut self, exchange: &Exchange) {
        self.pending.retain(|p| !p.exchange.same(exchange));
    }
}
impl Transport for Faults {
    fn start(&mut self, exchange: Exchange, request: &Request) {
        self.started.push(Work {
            capability: exchange.clone(),
            target: request.target.clone(),
            method: request.method.clone(),
            url: request.url.clone(),
            headers: request.headers.clone(),
            body: request.body.clone(),
            forced: request.forced,
            cacheable: request.cacheable,
        });
        let selected = self
            .rows
            .iter_mut()
            .enumerate()
            .filter(|(_, e)| {
                e.armed
                    && e.left != Some(0)
                    && request.url.starts_with(&e.row.prefix)
                    && e.row.method.as_ref().is_none_or(|m| m == &request.method)
            })
            .max_by_key(|(_, e)| e.row.prefix.len());
        let Some((row, e)) = selected else {
            return;
        };
        e.hits += 1;
        e.left = e.left.map(|n| n - 1);
        let reply = match &e.row.action {
            Action::Pass => return,
            Action::Answer(reply) => reply.clone(),
            Action::Unreachable => Reply::Failed { kind: exact_engine_api::FailureKind::Network, message: format!("unreachable server: {}; retry when reachable", request.url) },
            Action::Dropped { status, headers } => Reply::Failed { kind: exact_engine_api::FailureKind::Network, message: format!("connection dropped after headers: status {status}, headers {headers:?}; retry the exchange") },
        };
        self.pending.push(Pending {
            exchange,
            row,
            due: self.now.saturating_add(e.row.after),
            reply,
        });
    }
    fn abort(&mut self, exchange: &Exchange) {
        self.forget(exchange);
        self.started.retain(|w| !w.capability.same(exchange));
        self.aborted.push(exchange.clone());
    }
}
