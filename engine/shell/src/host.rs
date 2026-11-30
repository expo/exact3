use crate::*;
use exact_engine_host as host;
use exact_scene::Facts;
pub const DEFAULT_VIEWPORT: Viewport = Viewport {
    width: 390.,
    height: 844.,
    font: 17.,
};
impl Shell {
    /// The optional links selected by a delivered plan, before construction.
    pub fn required_links(bytes: &[u8]) -> Result<Links, String> {
        Ok(Links::required(&decoded(bytes)?))
    }

    /// The construction refusals, shared with the semantic census.
    pub fn refused_class(plan: &Plan) -> Option<&'static str> {
        if !plan.timers.is_empty() || !plan.sequences.is_empty() {
            Some("timers and sequences")
        } else if plan.slots.iter().any(|s| s.persist) {
            Some("persistent store")
        } else if !plan.modules.is_empty() {
            Some("module binding")
        } else if plan
            .nodes
            .iter()
            .any(|n| n.node_type == exact_kernel::NodeType::List as u8)
        {
            Some("windowed lists")
        } else if plan
            .nodes
            .iter()
            .any(|n| n.node_type == exact_kernel::NodeType::Canvas as u8)
        {
            Some("canvas")
        } else if !plan.keyframes.is_empty() {
            Some("keyframes")
        } else {
            None
        }
    }

    pub fn from_plan(
        plan: &[u8],
        session: u64,
        platform: Box<dyn Platform>,
        viewport: Viewport,
        links: exact_runner::RunnerLinks,
    ) -> Result<Self, String> {
        let plan = decoded(plan)?;
        links.check(&plan)?;
        if let Some(class) = Self::refused_class(&plan) {
            return Err(format!(
                "shell does not implement {class}; supply an engine that implements that class"
            ));
        }
        Self::planned(
            plan,
            session,
            Box::new(|name, _| Err(format!("bind source {name}"))),
            links.format,
            links.router,
            Some(platform.into()),
            viewport,
        )
    }
    pub(crate) fn facts(&self) -> Facts<'_> {
        Facts {
            visits: &self.visits,
            routes: &self.routes,
            ..Facts::default()
        }
    }
    pub(crate) fn layout(&mut self) -> Result<(), String> {
        if self
            .kernel
            .set_root_font_size(self.viewport.font)
            .map_err(|e| e.to_string())?
        {
            self.kernel
                .apply(0, self.turns.len() as u64 + 1, &[])
                .map_err(|e| e.to_string())?;
        }
        for root in self.kernel.roots() {
            let offer = exact_kernel::Offer::definite(self.viewport.width, self.viewport.height);
            if self
                .kernel
                .needs_layout(root, offer)
                .map_err(|e| e.to_string())?
            {
                self.kernel
                    .compute_layout(root, offer)
                    .map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }
    pub(crate) fn input(&mut self, event: Event) -> Verdict {
        let cause = Cause::Event(event.clone());
        let event = match event {
            Event::Shown {
                revision,
                generation,
                input,
            } => self
                .host
                .shown(revision, generation, *input, &self.kernel, &self.facts())
                .map(Some),
            Event::Observed { record, value } => {
                let facts = Facts {
                    visits: &self.visits,
                    routes: &self.routes,
                    ..Facts::default()
                };
                self.host.observed(record, &value, &self.kernel, &facts)
            }
            event => Ok(Some(event)),
        };
        match event {
            Ok(Some(event)) => self.turn(cause, |me, state, tree, router| {
                me.event(state, router, tree, &event)
            }),
            result => {
                let verdict = result.err().unwrap_or(Verdict::Accepted);
                self.state.memo.begin();
                self.inputs.push(None);
                self.turns.push(Turn {
                    index: self.turns.len() as u64,
                    cause,
                    reads: vec![],
                    writes: vec![],
                    verdict,
                    released: vec![],
                    cancelled: vec![],
                    url: self.url.clone(),
                    arrival: None,
                });
                verdict
            }
        }
    }
    pub(crate) fn resized(&mut self, viewport: Viewport) -> Verdict {
        while self.run() != Verdict::Idle {}
        if !host::valid(viewport) {
            return Verdict::AppRefused;
        }
        let previous = self.viewport;
        self.viewport = viewport;
        match self.layout() {
            Ok(()) => Verdict::Accepted,
            Err(_) => {
                self.viewport = previous;
                let _ = self.kernel.set_root_font_size(previous.font);
                Verdict::AppRefused
            }
        }
    }
    pub(crate) fn revision(&mut self) -> Result<Option<Revision>, String> {
        if self.tree.is_none() || self.host.in_flight() {
            return Ok(None);
        }
        self.layout()?;
        let facts = Facts {
            visits: &self.visits,
            routes: &self.routes,
            ..Facts::default()
        };
        self.host.next(&self.kernel, &facts)
    }
}

/// Decode a delivered plan. A collection envelope is refused by name before anything is
/// built: the shell has no collection port (LLP 1172.026.006 §8).
fn decoded(bytes: &[u8]) -> Result<Plan, String> {
    use exact_plan::collection::{Admission, CollectionPlan, Error};
    Plan::decode(bytes).map_err(
        |error| match CollectionPlan::decode(bytes, Admission::NoPort) {
            Err(refusal @ Error::Collection { .. }) => format!("the shell engine: {refusal}"),
            _ => error.to_string(),
        },
    )
}
