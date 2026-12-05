//! Compiled app bundle for development sessions and verifiers directly over [`CoreEngine`].
use exact_core_engine::{monospace_host, CoreEngine, DEFAULT_VIEWPORT};
use exact_engine_calls::{CallTracker, Calling};
use exact_plan::Plan;
use std::path::{Path, PathBuf};

/// A compiled Contract app together with its source map, development site table,
/// and selection table for style tracing and token editing.
#[derive(Clone)]
pub struct Compiled {
    plan: Plan,
    directory: PathBuf,
    dev_table: Vec<u8>,
    selection_table: Option<Vec<u8>>,
}

impl Compiled {
    /// Compile the Contract app at `path` (usually `<dir>/app.contract`).
    pub fn new(path: &Path) -> Result<Self, String> {
        Self::with_refusal(path, |error| error.to_string())
    }

    /// Compile `path`, rendering any compile error with `refusal`.
    pub fn with_refusal(
        path: &Path,
        mut refusal: impl FnMut(contract::CompileError) -> String,
    ) -> Result<Self, String> {
        let directory = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf();
        let (plan, map) = contract::compile_path_mapped(path).map_err(&mut refusal)?;
        let bytes = plan.encode();
        let dev_table = map.development_table(&bytes, &directory)?;
        let selection_table = map.selection_table(&bytes, &directory).ok();
        Ok(Self {
            plan,
            directory,
            dev_table,
            selection_table,
        })
    }

    /// Borrow the compiled [`Plan`].
    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    /// The app's root directory.
    pub fn directory(&self) -> &Path {
        &self.directory
    }

    /// Construct a [`CoreEngine`] configured with development sites, style-trace
    /// selection tables, and on-disk design-token editing.
    pub fn engine(&self, session: u64) -> Result<CoreEngine, String> {
        let mut engine =
            CoreEngine::new(self.plan.clone(), session, monospace_host(DEFAULT_VIEWPORT))?;
        engine.development_sites(&self.dev_table)?;
        let mut dev = engine.dev_state().cloned().unwrap_or_default();
        dev.app_dir = Some(self.directory.clone());
        dev.selection_table = self.selection_table.clone();
        engine.attach_development(dev);
        let dir = self.directory.clone();
        engine.install_token_editor(Box::new(move |name, value, validate| {
            let edit = contract::forma_params::edit_design_token(
                &dir.join("app.contract"),
                name,
                value,
                |plan, map| {
                    let bytes = plan.encode();
                    let table = map.development_table(&bytes, &dir)?;
                    validate(&bytes, &table)
                },
            )?;
            Ok(edit.changed_lines())
        }));
        Ok(engine)
    }

    /// Construct a [`Calling`] engine over [`CoreEngine`] for an app with app-owned sources.
    pub fn calling<S: Default + CallTracker>(&self, session: u64) -> Result<Calling<S>, String> {
        Ok(Calling::from_engine(self.engine(session)?))
    }

    /// Compile and construct a [`CoreEngine`] in one step.
    pub fn open(path: &Path, session: u64) -> Result<CoreEngine, String> {
        Self::new(path)?.engine(session)
    }

    /// Compile and construct a [`Calling`] engine in one step.
    pub fn open_calling<S: Default + CallTracker>(
        path: &Path,
        session: u64,
    ) -> Result<Calling<S>, String> {
        Self::new(path)?.calling(session)
    }
}
