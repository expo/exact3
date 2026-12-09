#![allow(dead_code)]
use exact_core_engine::CoreEngine;
use exact_engine_api::*;
use exact_style::StyleRead;
use exact_style_api::StyleTrace;
use std::path::Path;

pub struct StyleSession {
    engine: CoreEngine,
}

impl StyleSession {
    pub fn new(contract_path: &Path, session: u64) -> Result<Self, String> {
        let engine = CoreEngine::from_app(contract_path, session)?;
        Ok(Self { engine })
    }

    pub fn read_development<T>(
        &self,
        read: impl FnOnce(
            &exact_core_engine::DevStyleSnapshot,
            &exact_plan::Plan,
            &Path,
        ) -> Result<T, String>,
    ) -> Result<T, String> {
        let snap = self.engine.style_snapshot()?;
        read(&snap, snap.plan(), Path::new("."))
    }
}

impl StyleRead for StyleSession {
    fn style_trace(&mut self, node: Node, property: &str) -> Result<StyleTrace, String> {
        self.engine.style_trace(node, property)
    }

    fn style_trace_from(
        &mut self,
        node: Node,
        property: &str,
        bytes: &[u8],
    ) -> Result<StyleTrace, String> {
        self.engine.style_trace_from(node, property, bytes)
    }
}

impl Engine for StyleSession {
    type Capability = exact_core_engine::Capability;

    fn info(c: &Self::Capability) -> CapabilityInfo {
        <CoreEngine as Engine>::info(c)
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

    fn deliver(&mut self, c: &Self::Capability, reply: Reply) -> Verdict {
        self.engine.deliver(c, reply)
    }

    fn take_work(&mut self) -> Vec<Work<Self::Capability>> {
        self.engine.take_work()
    }

    fn take_cancelled(&mut self) -> Vec<Ticket> {
        self.engine.take_cancelled()
    }

    fn resize(&mut self, viewport: Viewport) -> Verdict {
        self.engine.resize(viewport)
    }

    fn acknowledge(&mut self, shown: Acknowledgement) -> Verdict {
        self.engine.acknowledge(shown)
    }

    fn refuse(&mut self, shown: Acknowledgement) -> Verdict {
        self.engine.refuse(shown)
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

    fn turns(&self, since: u64) -> Vec<Turn> {
        self.engine.turns(since)
    }
}
