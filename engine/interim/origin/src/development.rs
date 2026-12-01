//! What a development host builds and reads on a [`Collecting`] engine: an app compiled
//! with its source map, the inner interim engine read without moving it, and the entries
//! that take `&mut` on that engine. Each entry ends as [`Collecting`]'s own dispatch ends a
//! turn: it publishes what the turn left owed.

use super::*;
use exact_engine_interim::{Place, DEFAULT_VIEWPORT};
use exact_style::StyleRead;
use exact_style_api::StyleTrace;

impl Collecting {
    /// Open an app compiled with its development source map, through `Calling::compiled`
    /// as an ordinary development app opens: the default viewport, every link, the kernel's
    /// monospace measure, and the map and declarations of the plan the engine runs, named
    /// against the app's directory, so its records and lookups name the app's sources.
    pub fn compiled(
        app: &contract::CompiledCollection,
        session: u64,
        origin: Origin,
    ) -> Result<Self, String> {
        let directory = app.directory.clone();
        // Every link is selected, so no link check reads the collection plan.
        let inner = |plan, _: &CollectionPlan| {
            let compiled = exact_engine_interim::Compiled::mapped(plan, &app.map, directory)?;
            Calling::compiled(&compiled, session)
        };
        Self::opened(&app.envelope, session, DEFAULT_VIEWPORT, origin, inner)
    }

    /// The interim engine this one runs, for a development host's reads; reading it moves
    /// nothing.
    pub fn interim(&self) -> &Interim<OriginSource> {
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
    /// then publish what its turn left owed.
    pub fn deliver_recorded(
        &mut self,
        capability: &Capability,
        reply: Reply,
        admitted: impl FnOnce(&Reply),
    ) -> Result<Verdict, Verdict> {
        let delivered = self.engine.deliver_recorded(capability, reply, admitted);
        delivered.map(|verdict| self.publish_due(verdict))
    }

    /// The style trace of `property` on `node`, its origins read from the app compiled again
    /// through the collection entry, then what it left owed. A source changed since launch
    /// is refused: its origins would name other rows.
    pub fn style_trace(&mut self, node: Node, property: &str) -> Result<StyleTrace, String> {
        let table = self.engine.read_development(|_, plan, app| {
            let path = app.join("app.contract");
            let again =
                contract::compile_path_collection_mapped(&path).map_err(|e| e.to_string())?;
            let opened = CollectionPlan::decode(&again.envelope, Admission::Open)
                .map_err(|e| e.to_string())?;
            let mut fresh = Plan::decode(&opened.plan().encode()).map_err(|e| e.to_string())?;
            feed_window(&mut fresh, opened.declaration())?;
            if fresh.encode() != plan.encode() {
                return Err("the app's source changed since launch; restart the session".into());
            }
            again.map.selection_table(&plan.encode(), app)
        });
        let trace = table.and_then(|table| {
            StyleRead::style_trace_from(&mut *self.engine, node, property, &table)
        });
        self.publish_due(Verdict::Accepted);
        trace
    }

    /// Where plan node `id` (kind 0) or region `id` (kind 2) is written, as the inner
    /// engine places it, then what it left owed.
    pub fn located(&mut self, kind: u8, id: u64) -> Option<Place> {
        let place = self.engine.located(kind, id);
        self.publish_due(Verdict::Accepted);
        place
    }
}
