//! What a development host reads on a [`Collecting`] engine, with no compiler: the inner
//! interim engine read without moving it, and the entries that take `&mut` on that engine,
//! none of which lends it to a closure. Each entry ends as [`Collecting`]'s own dispatch ends a turn: it publishes what the turn
//! left owed. Opening from an app compiled with its source map, and what else needs the
//! compiler, is the development package's (`engine/interim/origin/development`).

use super::*;
use exact_engine_interim::Place;
use exact_style_api::StyleTrace;

impl<A: Application> Collecting<A> {
    /// The interim engine this one runs, for a development host's reads; reading it moves
    /// nothing.
    pub fn interim(&self) -> &Interim<OriginSource<A>> {
        &self.engine
    }

    /// Dispatch a development carrier's text as `Interim::type_from_host` does, then
    /// publish what its turns left owed.
    pub fn type_from_host(&mut self, test_id: &str, text: String) -> Result<Option<bool>, Verdict> {
        let typed = self.engine.type_from_host(test_id, text);
        self.publish_due(Verdict::Accepted);
        typed
    }

    /// Deliver an ordinary reply as `Interim::deliver_recorded` does, `admitted` seeing it
    /// at admission so the session's journal records it as an ordinary session's does,
    /// then publish what its turn left owed. A refused reply settles and publishes nothing.
    pub fn deliver_recorded(
        &mut self,
        capability: &Capability,
        reply: Reply,
        admitted: impl FnOnce(&Reply),
    ) -> Result<Verdict, Verdict> {
        self.admit(capability)?;
        self.engine.selected_aborts();
        let delivered = match capability {
            Capability::Engine(capability) => {
                self.engine.deliver_recorded(capability, reply, admitted)
            }
            Capability::Source(capability) => self.admit_served(capability).map(|()| {
                admitted(&reply);
                self.deliver_served(capability, reply)
            }),
        };
        self.engine.selected_aborts();
        Self::publish_owed(&mut self.engine);
        delivered
    }

    /// The style trace `trace` reads on the interim engine this one runs, of `property` on
    /// `node` from the selection table `table`, then what it left owed. `trace` is a
    /// function: it captures nothing it could exchange the lent engine with, and returns only
    /// a trace, so the engine owed the publication is the one checked.
    ///
    /// ```compile_fail,E0308
    /// # use exact_engine_origin::{Collecting, OriginSource};
    /// # use exact_style_api::StyleTrace;
    /// fn detach(engine: &mut Collecting, spare: &mut exact_engine_interim::Interim<OriginSource>) {
    ///     let swap = |lent: &mut _, _: u32, _: &str, _: &[u8]| -> Result<StyleTrace, String> {
    ///         std::mem::swap(lent, spare);
    ///         Err(String::new())
    ///     };
    ///     let _ = engine.style_traced(swap, (0, "", &[]));
    /// }
    /// ```
    pub fn style_traced(
        &mut self,
        trace: fn(&mut Interim<OriginSource<A>>, Node, &str, &[u8]) -> Result<StyleTrace, String>,
        (node, property, table): (Node, &str, &[u8]),
    ) -> Result<StyleTrace, String> {
        let traced = trace(&mut self.engine, node, property, table);
        self.publish_due(Verdict::Accepted);
        traced
    }

    /// Where plan node `id` (kind 0) or region `id` (kind 2) is written, as the inner
    /// engine places it, then what it left owed.
    pub fn located(&mut self, kind: u8, id: u64) -> Option<Place> {
        let place = self.engine.located(kind, id);
        self.publish_due(Verdict::Accepted);
        place
    }
}

impl Collecting {
    /// The plan an engine opened on `envelope` runs: the envelope's plan with the root slot
    /// that holds the presented window.
    pub fn running_plan(envelope: &[u8]) -> Result<Plan, String> {
        let opened = CollectionPlan::decode_with_account(
            envelope,
            Admission::Open,
            CollectionPlan::decode_extended,
        )
        .map_err(|e| e.to_string())?;
        let mut plan = Plan::decode(&opened.plan().encode()).map_err(|e| e.to_string())?;
        feed_window(&mut plan, opened.declaration())?;
        Ok(plan)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn running_plan_opens_the_compiled_account_envelope() {
        let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../contract/tests/fixtures/account/app.contract");
        let compiled = contract::compile_path_collection_mapped(&fixture).unwrap();
        let plan = Collecting::running_plan(&compiled.envelope).unwrap();
        assert_eq!(plan.app_id, compiled.plan.plan().app_id);
        assert!(plan
            .resources
            .iter()
            .any(|r| plan.str(r.source) == "exactAccount"));
        let inner = compiled.plan.plan();
        let declaration = compiled.plan.declaration();
        assert_eq!(plan.slots.len(), inner.slots.len() + 1);
        let window = plan.slots.last().unwrap();
        assert_eq!(plan.str(window.name), declaration.name);
        let region = declaration.region.0 as usize;
        assert_eq!(window.init, inner.regions[region].subject);
        let (subject, _) = plan.read_code(plan.code(plan.regions[region].subject));
        let mut expected = vec![Opcode::LoadSlot as u8];
        expected.extend((inner.slots.len() as u32).to_le_bytes());
        expected.push(Opcode::Return as u8);
        assert_eq!(subject, expected);
    }
}
