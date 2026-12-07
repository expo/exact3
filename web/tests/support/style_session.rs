#![allow(dead_code)]
use exact_engine_api::*;
use exact_kernel::{Kernel, PropId};
use exact_plan::{Plan, Value};
use exact_runner::{DataError, DataSource, Event as RunnerEvent, Runner};
use exact_style::{SelectionTable, StyleRead};
use exact_style_api::StyleTrace;
use std::collections::VecDeque;
use std::path::{Path, PathBuf};

pub struct Declared;
impl DataSource for Declared {
    fn query(&mut self, name: &str, _: &[Value]) -> Result<Value, DataError> {
        Err(DataError::UnknownSource(name.into()))
    }
}

pub struct StyleSession {
    app: PathBuf,
    plan: Plan,
    runner: Option<Runner<Declared>>,
    producer: exact_scene::Producer,
    queue: VecDeque<Event>,
    url: String,
    dirty: bool,
}

impl StyleSession {
    pub fn new(contract_path: &Path, session: u64) -> Result<Self, String> {
        let plan = contract::compile_path(contract_path).map_err(|e| e.to_string())?;
        let app = contract_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        let producer = exact_scene::Producer::new(session, 1).map_err(|e| format!("{e:?}"))?;
        Ok(Self {
            app,
            plan,
            runner: None,
            producer,
            queue: VecDeque::new(),
            url: String::new(),
            dirty: false,
        })
    }

    pub fn read_development<T>(
        &self,
        read: impl FnOnce(&Runner<Declared>, &Plan, &Path) -> Result<T, String>,
    ) -> Result<T, String> {
        let runner = self.runner.as_ref().ok_or("session is not open")?;
        read(runner, &self.plan, &self.app)
    }
}

impl StyleRead for StyleSession {
    fn style_trace(&mut self, node: Node, property: &str) -> Result<StyleTrace, String> {
        self.read_development(|runner, plan, app| {
            let (source_plan, map) = contract::compile_path_mapped(&app.join("app.contract"))
                .map_err(|e| e.to_string())?;
            let bytes = map.selection_table(&source_plan.encode(), app)?;
            let table = SelectionTable::read(&bytes, &plan.encode())
                .map_err(|e| format!("{e}; reopen before reading origins"))?;
            exact_style::read_trace(runner, plan, node, property, &table)
        })
    }

    fn style_trace_from(
        &mut self,
        node: Node,
        property: &str,
        bytes: &[u8],
    ) -> Result<StyleTrace, String> {
        self.read_development(|runner, plan, _| {
            let table = SelectionTable::read(bytes, &plan.encode())?;
            exact_style::read_trace(runner, plan, node, property, &table)
        })
    }
}

impl Engine for StyleSession {
    type Capability = CapabilityInfo;

    fn info(c: &CapabilityInfo) -> CapabilityInfo {
        c.clone()
    }

    fn post(&mut self, event: Event) -> Verdict {
        self.queue.push_back(event);
        Verdict::Queued
    }

    fn run(&mut self) -> Verdict {
        let Some(event) = self.queue.pop_front() else {
            return Verdict::Idle;
        };
        let Some(runner) = self.runner.as_mut() else {
            return Verdict::Ended;
        };
        let res = match event {
            Event::Press { node } => runner.dispatch(node, RunnerEvent::Press),
            Event::Text { node, text } => runner.dispatch(
                node,
                RunnerEvent::Input(exact_runner::ControlValue::Text(text)),
            ),
            _ => return Verdict::Dropped,
        };
        match res {
            Ok(_) => {
                self.dirty = true;
                Verdict::Accepted
            }
            Err(_) => Verdict::CommitRefused,
        }
    }

    fn sync(&mut self, question: Question) -> Result<Answered, Verdict> {
        while !self.queue.is_empty() {
            let v = self.run();
            if v == Verdict::Ended {
                return Err(v);
            }
        }
        let runner = self.runner.as_ref().ok_or(Verdict::Ended)?;
        match question {
            Question::Find { test_id } => {
                let node = runner
                    .kernel()
                    .find_by_test_id(&test_id)
                    .into_iter()
                    .filter_map(|key| runner.kernel().node_by_key(key))
                    .find(|n| !runner.inactive(n.id))
                    .map(|n| n.id);
                Ok(Answered::Node(node))
            }
            Question::Text { node } => {
                fn collect(n: exact_kernel::NodeRef<'_>, out: &mut Vec<String>) {
                    if let Some(t) = n.props.str(PropId::Text).filter(|s| !s.is_empty()) {
                        out.push(t.to_owned());
                    }
                    for child in n.child_nodes() {
                        collect(child, out);
                    }
                }
                let Some(n) = runner.kernel().node(node) else {
                    return Ok(Answered::Texts(vec![]));
                };
                let mut texts = vec![];
                collect(n, &mut texts);
                Ok(Answered::Texts(texts))
            }
            _ => Err(Verdict::AppRefused),
        }
    }

    fn deliver(&mut self, _: &CapabilityInfo, _: Reply) -> Verdict {
        Verdict::Consumed
    }

    fn take_work(&mut self) -> Vec<Work<CapabilityInfo>> {
        vec![]
    }

    fn take_cancelled(&mut self) -> Vec<Ticket> {
        vec![]
    }

    fn resize(&mut self, _: Viewport) -> Verdict {
        Verdict::Accepted
    }

    fn acknowledge(&mut self, shown: Acknowledgement) -> Verdict {
        match self.producer.acknowledge(&shown) {
            Ok(()) => Verdict::Accepted,
            Err(_) => Verdict::OutOfOrder,
        }
    }

    fn refuse(&mut self, _: Acknowledgement) -> Verdict {
        Verdict::Accepted
    }

    fn take_revision(&mut self) -> Result<Option<Revision>, String> {
        if !self.dirty {
            return Ok(None);
        }
        let runner = self.runner.as_ref().ok_or("session is not open")?;
        let rev = self
            .producer
            .publish(runner.kernel(), &exact_scene::Facts::default())
            .map_err(|e| format!("{e:?}"))?;
        self.dirty = false;
        Ok(rev)
    }

    fn open(&mut self, url: &str) -> Result<String, Refusal> {
        let runner = Runner::boot(
            self.plan.clone(),
            Declared,
            Kernel::with_monospace(),
            exact_runner::Viewport::default(),
            url,
        )
        .map_err(|e| Refusal {
            reason: exact_location::Reason::Table,
            detail: format!("{e:?}"),
            fix: "check contract",
        })?;
        self.runner = Some(runner);
        self.url = url.to_owned();
        self.dirty = true;
        Ok(self.url.clone())
    }

    fn url(&self) -> String {
        self.url.clone()
    }

    fn turns(&self, _: u64) -> Vec<Turn> {
        vec![]
    }
}
