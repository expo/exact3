//! The engine with one behaviour mutated, through the same checks, each of which refuses it.
use super::*;
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq)]
enum Seed {
    /// A value of another type is accepted.
    AcceptsWrongType,
    /// A cancelled call's late answer is applied to the newest call of its source.
    AppliesLateAnswer,
    /// The engine answers app sources inside its own call, as an inline answer would.
    AnswersInline,
    /// A plan with no app source issues its HTTP work as calls too.
    IssuesForFetch,
}

struct Seeded {
    e: Calling<AppSources>,
    seed: Seed,
    carrier: Rc<RefCell<Carrier>>,
    newest: BTreeMap<String, Capability>,
    sources: BTreeMap<Ticket, String>,
    work: Vec<Work<Capability>>,
}
impl Seeded {
    fn inline(&mut self) {
        while self.seed == Seed::AnswersInline {
            let calls = self.e.take_calls();
            if calls.is_empty() {
                return;
            }
            for call in calls {
                let reply = self.carrier.borrow_mut().answer(&call);
                self.e.deliver(&call.capability, reply);
            }
        }
    }
}
impl Engine for Seeded {
    type Capability = Capability;
    fn info(c: &Capability) -> CapabilityInfo {
        <CoreEngine>::info(c)
    }
    fn post(&mut self, event: Event) -> Verdict {
        self.e.post(event)
    }
    fn run(&mut self) -> Verdict {
        let verdict = self.e.run();
        self.inline();
        verdict
    }
    fn sync(&mut self, question: Question) -> Result<Answered, Verdict> {
        self.e.sync(question)
    }
    fn deliver(&mut self, c: &Capability, reply: Reply) -> Verdict {
        let late = self.seed == Seed::AppliesLateAnswer;
        let verdict = match self.e.deliver(c, reply.clone()) {
            Verdict::ReplyRefused if self.seed == Seed::AcceptsWrongType => Verdict::Accepted,
            Verdict::Cancelled if late => {
                let source = self.sources.get(&<CoreEngine>::info(c).ticket);
                let newest = source.and_then(|s| self.newest.get(s)).cloned();
                newest.map_or(Verdict::Cancelled, |n| self.e.deliver(&n, reply))
            }
            v => v,
        };
        self.inline();
        verdict
    }
    fn take_work(&mut self) -> Vec<Work<Capability>> {
        let mut work = std::mem::take(&mut self.work);
        work.extend(self.e.take_work());
        work
    }
    fn take_cancelled(&mut self) -> Vec<Ticket> {
        self.e.take_cancelled()
    }
    fn resize(&mut self, viewport: Viewport) -> Verdict {
        self.e.resize(viewport)
    }
    fn acknowledge(&mut self, shown: Acknowledgement) -> Verdict {
        self.e.acknowledge(shown)
    }
    fn refuse(&mut self, shown: Acknowledgement) -> Verdict {
        self.e.refuse(shown)
    }
    fn take_revision(&mut self) -> Result<Option<Revision>, String> {
        self.e.take_revision()
    }
    fn open(&mut self, url: &str) -> Result<String, Refusal> {
        let opened = self.e.open(url);
        self.inline();
        opened
    }
    fn url(&self) -> String {
        self.e.url()
    }
    fn turns(&self, from: u64) -> Vec<Turn> {
        self.e.turns(from)
    }
}
impl Calls for Seeded {
    fn take_calls(&mut self) -> Vec<Call<Capability>> {
        let mut calls = self.e.take_calls();
        if self.seed == Seed::IssuesForFetch {
            self.work = self.e.take_work();
            calls.extend(self.work.iter().map(|w| Call {
                capability: w.capability.clone(),
                target: w.target.clone(),
                source: w.url.clone(),
                args: vec![],
            }));
        }
        for call in &calls {
            self.newest
                .insert(call.source.clone(), call.capability.clone());
            let ticket = <CoreEngine>::info(&call.capability).ticket;
            self.sources.insert(ticket, call.source.clone());
        }
        calls
    }
}

fn seeded(app: &str, seed: Seed) -> (Drive<Seeded>, Rc<RefCell<Carrier>>) {
    let carrier = carrier();
    let engine = Seeded {
        e: calling(app),
        seed,
        carrier: carrier.clone(),
        newest: BTreeMap::new(),
        sources: BTreeMap::new(),
        work: vec![],
    };
    (drive(engine, carrier.clone()), carrier)
}

#[test]
fn each_seed_is_refused_by_its_check() {
    let (mut d, _) = seeded("caltrain", Seed::AcceptsWrongType);
    let refused = wrong_type_refused(&mut d).unwrap_err();
    assert!(refused.contains("a wrong type: Accepted"), "{refused}");

    let (mut d, _) = seeded("caltrain", Seed::AppliesLateAnswer);
    let refused = cancelled_and_equal_calls(&mut d).unwrap_err();
    assert!(refused.contains("late answer: Accepted"), "{refused}");

    let (mut d, carrier) = seeded("caltrain", Seed::AnswersInline);
    d.open().unwrap();
    let refused = later_only(&carrier.borrow()).unwrap_err();
    assert!(refused.contains("ran inside an engine call"), "{refused}");

    let (mut d, _) = seeded("notes", Seed::IssuesForFetch);
    let refused = none_without_app_sources(&mut d).unwrap_err();
    assert!(refused.contains("notes issued calls"), "{refused}");
}
