//! The VM stays on the worker while an imported operation awaits the UI.
//! Each inner operation retains its outer engine capability for cancellation.
use super::{Answers, Batch, CoreEngine, Engine, Request, Runtime, Ticket};
use crate::app_modules::Nested;
use exact_js_ibex::LocalCall;
use std::{collections::BTreeMap, sync::mpsc};

pub(super) struct Dispatch {
    pub(super) capability: Ticket,
    pub(super) request: exact_js_ibex::LocalRequest,
}

pub(super) struct Completion {
    ticket: u64,
    id: u64,
    result: Option<Result<Vec<u8>, String>>,
}

impl Dispatch {
    pub(super) fn bind(self, worker: mpsc::Sender<Request>) -> Nested<Ticket> {
        let ticket = CoreEngine::info(&self.capability).ticket;
        let id = self.request.id;
        Nested {
            capability: self.capability,
            request: self.request,
            complete: Box::new(move |result| {
                let _ = worker.send(Request::Complete(Completion { ticket, id, result }));
            }),
        }
    }
}

pub(super) struct Jobs {
    live: BTreeMap<u64, (Ticket, LocalCall)>,
    dispatch: mpsc::Sender<Dispatch>,
}

impl Jobs {
    pub(super) fn new(dispatch: mpsc::Sender<Dispatch>) -> Self {
        Self {
            live: BTreeMap::new(),
            dispatch,
        }
    }

    pub(super) fn start(&mut self, runtime: &mut Runtime, batch: Batch) -> Answers {
        let mut answers = Vec::new();
        for call in batch {
            #[cfg(exact_mac_store)]
            if env!("EXACT_MAC_STORE_SOURCES")
                .lines()
                .any(|n| n == call.source)
            {
                answers.push((call.capability, runtime.call(&call.source, &call.args)));
                continue;
            }
            let Some(ibex) = runtime.ibex.as_ref().ok().and_then(|vm| vm.carrier()) else {
                answers.push((
                    call.capability,
                    Runtime::unavailable("app worker did not start"),
                ));
                continue;
            };
            let job = ibex.start_local_call(&call.source, &call.args);
            self.resume(call.capability, job, &mut answers);
        }
        answers
    }

    pub(super) fn complete(&mut self, done: Completion) -> Answers {
        let mut answers = Vec::new();
        let Some((capability, mut job)) = self.live.remove(&done.ticket) else {
            return answers;
        };
        if done
            .result
            .is_some_and(|result| job.complete(done.id, result).is_ok())
        {
            self.resume(capability, job, &mut answers);
        } else {
            answers.push((capability, Runtime::unavailable("module call retired")));
        }
        answers
    }

    fn resume(&mut self, capability: Ticket, mut job: LocalCall, answers: &mut Answers) {
        if let Some(reply) = job.take_reply() {
            answers.push((capability, reply));
            return;
        }
        let ticket = CoreEngine::info(&capability).ticket;
        for request in job.take_requests() {
            if self
                .dispatch
                .send(Dispatch {
                    capability: capability.clone(),
                    request,
                })
                .is_err()
            {
                return;
            }
        }
        self.live.insert(ticket, (capability, job));
    }
}
