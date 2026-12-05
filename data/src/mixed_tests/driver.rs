use exact_engine_api::host_seams::{
    Answer, DataError, DataSource, Dispatch, InFlight, Outcome, Request, Store, Target,
};
use exact_plan::Value;

pub(super) struct RequestOut {
    pub ticket: u64,
    pub target: String,
    pub request: Request,
}

pub(super) struct Pending {
    ticket: u64,
    target_idx: usize,
    source: &'static str,
    args: Vec<Value>,
    request: Request,
}

pub(super) struct TestDriver<D: DataSource> {
    data: D,
    store: Store,
    resources: Vec<(&'static str, Value)>,
    pending: Vec<Pending>,
    outbox: Vec<RequestOut>,
    next_ticket: u64,
}

impl<D: DataSource> TestDriver<D> {
    pub(super) fn new(data: D, targets: &[&'static str]) -> Self {
        let store = Store::new(data.grants(), []);
        let resources = targets
            .iter()
            .map(|&name| (name, Value::str("baked")))
            .collect();
        Self {
            data,
            store,
            resources,
            pending: Vec::new(),
            outbox: Vec::new(),
            next_ticket: 1,
        }
    }

    fn start(&mut self, target_idx: usize, source: &'static str, args: Vec<Value>) {
        let target = Target::Resource(target_idx);
        let replaced =
            if let Some(pos) = self.pending.iter().position(|p| p.target_idx == target_idx) {
                Some(self.pending.remove(pos))
            } else {
                None
            };
        match self
            .data
            .answer_for(target, &mut self.store, source, &args)
            .unwrap()
        {
            Answer::Now(v) => self.resources[target_idx].1 = v,
            Answer::Later(request) => {
                let ticket = self.next_ticket;
                self.next_ticket += 1;
                let target_name = self.resources[target_idx].0.to_string();
                self.outbox.push(RequestOut {
                    ticket,
                    target: target_name,
                    request: request.clone(),
                });
                self.pending.push(Pending {
                    ticket,
                    target_idx,
                    source,
                    args,
                    request,
                });
            }
        }
        if replaced.is_some() {
            let in_flight: Vec<InFlight<'_>> = self
                .pending
                .iter()
                .map(|p| InFlight {
                    target: Target::Resource(p.target_idx),
                    source: p.source,
                    args: &p.args,
                    fetch: p.request.fetch,
                    continuation: p.request.continuation,
                })
                .collect();
            self.data.forgotten(&self.store, &in_flight);
        }
    }

    pub(super) fn act(&mut self, name: &str, args: Vec<Value>) -> Result<(), String> {
        match name {
            "both" => {
                self.start(0, "yield", vec![]);
                self.start(1, "yield", vec![]);
            }
            "typed" => self.start(0, "yield", args),
            "again" => self.start(0, "yield", vec![]),
            other => return Err(format!("unknown action {other}")),
        }
        Ok(())
    }

    pub(super) fn take_requests(&mut self) -> Vec<RequestOut> {
        std::mem::take(&mut self.outbox)
    }

    pub(super) fn dispatch_work(&mut self, token: u64) -> Dispatch {
        self.data.dispatch(token, &self.store)
    }

    pub(super) fn release_work(&mut self) -> Vec<(u64, Dispatch)> {
        self.data.release(&self.store)
    }

    pub(super) fn fulfill(
        &mut self,
        ticket: u64,
        outcome: Outcome,
    ) -> Result<Option<()>, DataError> {
        let Some(pos) = self.pending.iter().position(|p| p.ticket == ticket) else {
            return Ok(None);
        };
        let old = self.pending.remove(pos);
        match self.data.parse_for(
            Target::Resource(old.target_idx),
            &mut self.store,
            old.source,
            &old.args,
            outcome,
        )? {
            Answer::Now(v) => self.resources[old.target_idx].1 = v,
            Answer::Later(request) => {
                let next_ticket = self.next_ticket;
                self.next_ticket += 1;
                let target = self.resources[old.target_idx].0.to_string();
                self.outbox.push(RequestOut {
                    ticket: next_ticket,
                    target,
                    request: request.clone(),
                });
                self.pending.push(Pending {
                    ticket: next_ticket,
                    target_idx: old.target_idx,
                    source: old.source,
                    args: old.args,
                    request,
                });
            }
        }
        Ok(Some(()))
    }

    pub(super) fn pending(&self) -> &[Pending] {
        &self.pending
    }

    pub(super) fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    pub(super) fn resource(&self, name: &str) -> Option<&Value> {
        self.resources
            .iter()
            .find(|(n, _)| *n == name)
            .map(|(_, v)| v)
    }

    pub(super) fn data(&self) -> &D {
        &self.data
    }
}
