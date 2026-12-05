//! Development-only compiler & style-trace helpers on [`Collecting`].
#![cfg(feature = "development")]

use crate::collecting::Collecting;
use crate::door::Origin;
use crate::links::{CollectionLinks, SelectedCollection};
use exact_core_engine::{monospace_host, CoreEngine, DevState, DEFAULT_VIEWPORT};
use exact_engine_api::Node;
use exact_plan::collection::{Admission, CollectionPlan};
use exact_style::StyleRead;
use exact_style_api::StyleTrace;

/// Development entries on [`Collecting`] that need the compiler.
pub trait Development: Sized {
    fn compiled(
        app: &contract::CompiledCollection,
        session: u64,
        origin: Origin,
    ) -> Result<Self, String>;

    fn compiled_selected(
        app: &contract::CompiledCollection,
        session: u64,
        origin: Origin,
        selection: SelectedCollection,
    ) -> Result<Self, String>;

    fn style_trace(&mut self, node: Node, property: &str) -> Result<StyleTrace, String>;
}

impl Development for Collecting {
    fn compiled(
        app: &contract::CompiledCollection,
        session: u64,
        origin: Origin,
    ) -> Result<Self, String> {
        let plan = CollectionPlan::decode_extended(&app.envelope, Admission::Open)
            .map_err(|error| error.to_string())?;
        let selection = CollectionLinks::for_plan(plan.declaration()).select(plan)?;
        Self::compiled_selected(app, session, origin, selection)
    }

    fn compiled_selected(
        app: &contract::CompiledCollection,
        session: u64,
        origin: Origin,
        selection: SelectedCollection,
    ) -> Result<Self, String> {
        let directory = app.directory.clone();
        Collecting::opened_selected(selection, session, DEFAULT_VIEWPORT, origin, |plan, _| {
            let mut engine = CoreEngine::new(plan, session, monospace_host(DEFAULT_VIEWPORT))?;
            engine.attach_development(DevState {
                app_dir: Some(directory),
                ..DevState::default()
            });
            Ok(engine)
        })
    }

    fn style_trace(&mut self, node: Node, property: &str) -> Result<StyleTrace, String> {
        let app = self
            .core()
            .dev_state()
            .and_then(|d| d.app_dir.clone())
            .ok_or("attach development directory before tracing collection styles")?;
        let path = app.join("app.contract");
        let again = contract::compile_path_collection_mapped(&path).map_err(|e| e.to_string())?;
        let plan_bytes = self.core().plan().encode();
        if Collecting::running_plan(&again.envelope)?.encode() != plan_bytes {
            return Err("the app's source changed since launch; restart the session".into());
        }
        let table = again.map.selection_table(&plan_bytes, &app)?;
        self.core_mut().style_trace_from(node, property, &table)
    }
}
