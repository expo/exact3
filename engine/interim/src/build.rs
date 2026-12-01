use super::*;
use std::rc::Rc;
pub const DEFAULT_VIEWPORT: Viewport = Viewport {
    width: 390.,
    height: 844.,
    font: 17.,
};
/// An app compiled once: its plan and its development source map, from which
/// [`Interim::compiled`] builds each engine without compiling, as a walk's forks are
/// (LLP 1172.025 A8).
pub struct Compiled {
    directory: PathBuf,
    plan: Plan,
    sites: Rc<SiteLookup>,
    declarations: record::Declarations,
}
impl Compiled {
    /// Compile `app`, an app's `app.contract`, with its development source map.
    pub fn new(app: &Path) -> Result<Self, String> {
        Self::with_refusal(app, |error| error.to_string())
    }

    /// Compile with the calling host's source diagnostic renderer.
    pub fn with_refusal(
        app: &Path,
        refuse: impl FnOnce(contract::CompileError) -> String,
    ) -> Result<Self, String> {
        let (plan, map) = contract::compile_path_mapped(app).map_err(refuse)?;
        let directory = app
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .canonicalize()
            .map_err(|e| e.to_string())?;
        let bytes = plan.encode();
        let declarations = record::declarations(&map.json(&bytes), &directory);
        let table = map.development_table(&bytes, &directory)?;
        let table = contract::SourceMap::read_development_table(&table, &bytes)?;
        let sites = shared(sites!(table));
        Ok(Self {
            directory,
            plan,
            sites,
            declarations,
        })
    }
    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    /// An app compiled elsewhere: `plan` with the development `map` of its sources, named
    /// against the app's canonical `directory`, as [`Compiled::with_refusal`] makes one. Generic,
    /// so a product that never calls it compiles none of it.
    pub fn mapped<D: Into<PathBuf>>(
        plan: Plan,
        map: &contract::SourceMap,
        directory: D,
    ) -> Result<Self, String> {
        let directory = directory.into();
        let bytes = plan.encode();
        let declarations = record::declarations(&map.json(&bytes), &directory);
        let table = map.development_table(&bytes, &directory)?;
        let table = contract::SourceMap::read_development_table(&table, &bytes)?;
        let sites = shared(sites!(table));
        Ok(Self {
            directory,
            plan,
            sites,
            declarations,
        })
    }
}
impl Interim {
    pub fn new(app: &Path, session: u64) -> Result<Self, String> {
        Self::compiled(&Compiled::new(app)?, session)
    }
    /// Construct from an app compiled once, as [`Interim::new`] does from its source.
    pub fn compiled(app: &Compiled, session: u64) -> Result<Self, String> {
        Self::compiled_with_source(app, session)
    }
}
impl<const CLOCK: bool, const SHOWN: bool> Interim<CapturedInputs<CLOCK, SHOWN>>
where
    CapturedInputs<CLOCK, SHOWN>: Answering,
{
    /// Compile an app for a carrier that records captured inputs.
    pub fn from_captured_app(app: &Path, session: u64) -> Result<Self, String> {
        Self::compiled_with_source(&Compiled::new(app)?, session)
    }
}
#[cfg(exact_native)]
pub(super) fn has_native_navigation(plan: &Plan) -> bool {
    use exact_kernel::PropId::{NavigationBar, NavigationKey, NavigationScroll};
    plan.bindings.iter().any(|binding| {
        binding.kind == exact_plan::BindingKind::Prop
            && [NavigationBar, NavigationKey, NavigationScroll]
                .iter()
                .any(|&id| id as u16 == binding.id)
    })
}

impl<S: Answering> Interim<S> {
    pub(super) fn compiled_with_source(app: &Compiled, session: u64) -> Result<Self, String> {
        let links = Linked::from(Links::ALL);
        let mut engine = Self::planned(
            app.plan.clone(),
            session,
            Box::new(|| Box::new(exact_kernel::MonospaceMeasurer::default())),
            DEFAULT_VIEWPORT,
            SelectedLinks::for_answers(links),
            Self::select_input::<true>(if S::Clock::SELECTED {
                Self::host_input::<true>()
            } else {
                Self::input
            }),
        )?;
        engine.app = app.directory.clone();
        engine.declarations = app.declarations.clone();
        let sites = app.sites.clone();
        engine.map = Some(development_map(move |at, files| sites(at, files)));
        engine.edit = Some(edit::<S>);
        Ok(engine)
    }
    /// Replace only the design publication of the running plan. Node and code sites stay valid.
    /// The runner refuses a structural change before touching state or pending work.
    pub fn replace_design_plan(&mut self, bytes: &[u8]) -> Result<(), String> {
        let plan = Plan::decode(bytes).map_err(|e| e.to_string())?;
        self.runner
            .as_mut()
            .ok_or("open the app before editing")?
            .replace_design_plan(plan.clone())
            .map_err(|e| format!("{e:?}"))?;
        self.plan = plan;
        self.finish_host_commit(true);
        Ok(())
    }
    /// Install the delivered plan's development table; release callers omit this operation.
    pub fn development_sites(&mut self, bytes: &[u8]) -> Result<(), String> {
        let table = contract::SourceMap::read_development_table(bytes, &self.plan.encode())?;
        self.map = Some(development_map(sites!(table)));
        Ok(())
    }
}
/// The lookup of a development table: each site's file, numbered in the order first asked. A
/// macro, since the compiler's table type has no public name; it expands to the closure
/// `development_sites` installs, token for token, so a host that links that builds what it
/// built.
macro_rules! sites {
    ($table:ident) => {
        move |at, files| {
            let (kind, id) = match at {
                At::Write(pc) => (1, pc),
                At::Node(node) => (0, node as u64),
                At::Region(region) => (2, region as u64),
            };
            let site = $table.get(kind, id)?;
            let file = PathBuf::from(&site.path);
            let index = files.iter().position(|f| f == &file).unwrap_or(files.len());
            if index == files.len() {
                files.push(file);
            }
            Some(Source {
                file: index as u32,
                start: site.range[0],
                end: site.range[1],
            })
        }
    };
}
use sites;
/// A lookup shared by every engine built from one [`Compiled`].
fn shared(sites: impl Fn(At, &mut Vec<PathBuf>) -> Option<Source> + 'static) -> Rc<SiteLookup> {
    Rc::new(sites)
}
fn edit<S: Answering>(
    me: &mut Interim<S>,
    name: String,
    value: String,
) -> Result<Answered, Verdict> {
    let edit = contract::forma_params::edit_design_token(
        &me.app.join("app.contract"),
        &name,
        &value,
        |plan, map| {
            let table = map.development_table(&plan.encode(), &me.app)?;
            me.replace_design_plan(&plan.encode())?;
            me.development_sites(&table)?;
            Ok(())
        },
    )
    .map_err(|_| Verdict::AppRefused)?;
    Ok(Answered::Texts(edit.changed_lines()))
}
pub(super) enum At {
    Write(u64),
    Node(usize),
    Region(usize),
}
type SiteLookup = dyn Fn(At, &mut Vec<PathBuf>) -> Option<Source>;
pub(super) type Sites = dyn DevelopmentSites;

pub(super) fn development_map(
    lookup: impl Fn(At, &mut Vec<PathBuf>) -> Option<Source> + 'static,
) -> Box<Sites> {
    Box::new(lookup)
}

pub(super) trait DevelopmentSites {
    fn at(&self, at: At, files: &mut Vec<PathBuf>) -> Option<Source>;
    fn detail(
        &self,
        detail: Detail,
        old: Vec<Option<record::KeptValue>>,
    ) -> Box<dyn record::StoredDetail>;
}

impl<F: Fn(At, &mut Vec<PathBuf>) -> Option<Source>> DevelopmentSites for F {
    fn at(&self, at: At, files: &mut Vec<PathBuf>) -> Option<Source> {
        self(at, files)
    }

    fn detail(
        &self,
        detail: Detail,
        old: Vec<Option<record::KeptValue>>,
    ) -> Box<dyn record::StoredDetail> {
        Box::new(record::KeptDetail::new(detail, old))
    }
}

/// True only when no input, reply or frame can ever make this plan's runner
/// report a due time: a host may link it with no clock receiver.
///
/// Applies to captured interim hosts. A host that independently installs a
/// presence backend or a process work clock must account for its deadlines.
pub fn never_wakes(plan: &Plan) -> bool {
    use exact_kernel::{PropId, StyleId};
    use exact_plan::{BindingKind, MutationMode, Opcode, StrId};

    let fetched = |name| plan.fetch_named(name).is_some();
    let activity_send = |name| matches!(name, "startActivity" | "updateActivity" | "endActivity");
    let quiet_read =
        |name| fetched(name) || (exact_plan::runner_owned_source(name) && !activity_send(name));

    plan.timers.is_empty()
        && plan
            .mutations
            .iter()
            .all(|row| row.then.is_none() && row.mode != MutationMode::Queue)
        && plan.module_events.is_empty()
        && plan.tools.is_empty()
        // Substitutes, native packages and app data can schedule work outside the tables.
        && plan.modules.is_empty()
        && plan.views.is_empty()
        && plan.hatches.is_empty()
        && plan.sources.iter().all(|row| {
            let name = plan.str(row.name);
            fetched(name) || exact_plan::runner_owned_source(name)
        })
        && plan.resources.iter().all(|row| !row.reader && quiet_read(plan.str(row.source)))
        && plan.actions.iter().all(|row| {
            // A resource or Send names its source directly, even without a signature row.
            exact_runner::vm::instructions(plan.code(row.body)).all(|ins| {
                ins.is_ok_and(|ins| {
                    ins.op != Opcode::Send || {
                        let name = plan.str(StrId(ins.args[1] as u32));
                        fetched(name) || activity_send(name)
                    }
                })
            })
        })
        && plan.bindings.iter().all(|row| match row.kind {
            BindingKind::Prop => !matches!(
                PropId::from_wire(row.id),
                Some(PropId::ReorderFor | PropId::Datetime | PropId::Start | PropId::End)
            ),
            BindingKind::Style => !matches!(
                StyleId::from_bit(u32::from(row.id)),
                Some(StyleId::Transition | StyleId::Animation)
            ),
        })
        && plan.sequences.is_empty()
        && !exact_runner::uses::uses_midi(plan)
}
