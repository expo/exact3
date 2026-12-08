use super::*;
pub use exact_engine_api::DEFAULT_VIEWPORT;
use std::rc::Rc;
/// An app compiled once: its plan and its development source map, from which
/// [`Interim::compiled`] builds each engine without compiling, as a walk's forks are
/// (LLP 1172.025 A8).
pub struct Compiled {
    directory: PathBuf,
    plan: Plan,
    sites: TableSites,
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
        Self::with_refusal_in(&mut contract::CompileCtx::default(), app, refuse)
    }

    /// Compile under explicit overlays with the calling host's source diagnostic renderer.
    pub fn with_refusal_in(
        ctx: &mut contract::CompileCtx,
        app: &Path,
        refuse: impl FnOnce(contract::CompileError) -> String,
    ) -> Result<Self, String> {
        let (plan, map) = ctx.compile_path_mapped(app).map_err(refuse)?;
        Self::from_map(app, plan, &map)
    }

    /// Keep declaration provenance for checks, without recording caller locations.
    pub fn for_verification(app: &Path) -> Result<Self, String> {
        Self::verification_with_refusal(app, |error| error.to_string())
    }

    /// Keep verification sites and let the host classify compiler refusals.
    pub fn verification_with_refusal(
        app: &Path,
        refuse: impl FnOnce(contract::CompileError) -> String,
    ) -> Result<Self, String> {
        Self::verification_with_refusal_in(&mut contract::CompileCtx::default(), app, refuse)
    }

    /// Keep verification sites under explicit overlays and let the host classify compiler refusals.
    pub fn verification_with_refusal_in(
        ctx: &mut contract::CompileCtx,
        app: &Path,
        refuse: impl FnOnce(contract::CompileError) -> String,
    ) -> Result<Self, String> {
        let (plan, map) = ctx.compile_path_for_verification(app).map_err(refuse)?;
        Self::from_map(app, plan, &map)
    }

    fn from_map(app: &Path, plan: Plan, map: &contract::SourceMap) -> Result<Self, String> {
        let directory = app
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .canonicalize()
            .map_err(|e| e.to_string())?;
        Self::mapped(plan, map, directory)
    }
    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    /// An app compiled elsewhere: `plan` with the source `map` and its capture mode,
    /// named against the app's canonical `directory`. A product that never calls
    /// this generic entry compiles none of it.
    pub fn mapped<D: Into<PathBuf>>(
        plan: Plan,
        map: &contract::SourceMap,
        directory: D,
    ) -> Result<Self, String> {
        let bytes = plan.encode();
        let declarations = record::declarations(&map.declarations_json()?);
        let sites = TableSites::mapped(map, &bytes)?;
        Ok(Self {
            directory: directory.into(),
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

    /// Compile `app` under explicit overlays and build an [`Interim`] engine.
    pub fn new_in(
        ctx: &mut contract::CompileCtx,
        app: &Path,
        session: u64,
    ) -> Result<Self, String> {
        Self::compiled(
            &Compiled::with_refusal_in(ctx, app, |e| e.to_string())?,
            session,
        )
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
        engine.map = Some(Box::new(app.sites.clone()));
        engine.edit = Some(if app.sites.locations.uses.is_some() {
            edit::<S, true>
        } else {
            edit::<S, false>
        });
        Ok(engine)
    }
    /// Replace only the design publication of the running plan. Node and code sites stay valid.
    /// The runner refuses a structural change before touching state or pending work.
    pub fn replace_design_plan(&mut self, bytes: &[u8]) -> Result<(), String> {
        let plan = self.links.decode_plan(bytes).map_err(|e| e.to_string())?;
        self.runner
            .as_mut()
            .ok_or("open the app before editing")?
            .replace_design_plan(plan.clone())
            .map_err(|e| format!("{e:?}"))?;
        self.plan = plan.into();
        self.finish_host_commit(true);
        Ok(())
    }
    /// Install the delivered plan's development table; release callers omit this operation.
    pub fn development_sites(&mut self, bytes: &[u8]) -> Result<(), String> {
        let table = contract::SourceMap::read_development_table(bytes, &self.plan.encode())?;
        self.map = Some(Box::new(TableSites::new(table, None)));
        Ok(())
    }
}

#[derive(Clone)]
struct TableSites {
    locations: Rc<Locations>,
    #[cfg(debug_assertions)]
    visits: std::cell::Cell<usize>,
}

struct Locations {
    table: contract::DevelopmentTable,
    uses: Option<contract::ComponentLocations>,
}

impl TableSites {
    fn new(table: contract::DevelopmentTable, uses: Option<contract::ComponentLocations>) -> Self {
        Self {
            locations: Rc::new(Locations { table, uses }),
            #[cfg(debug_assertions)]
            visits: Default::default(),
        }
    }

    fn mapped(map: &contract::SourceMap, bytes: &[u8]) -> Result<Self, String> {
        let (table, uses) = if map.captures_callers() {
            (
                map.development_table_with_uses(bytes, false)?,
                Some(map.component_locations()?),
            )
        } else {
            (map.verification_table(bytes)?, None)
        };
        Ok(Self::new(
            contract::SourceMap::read_development_table(&table, bytes)?,
            uses,
        ))
    }
}

impl DevelopmentSites for TableSites {
    fn table(&self) -> Option<&contract::DevelopmentTable> {
        Some(&self.locations.table)
    }

    fn component_locations(&self) -> Option<&contract::ComponentLocations> {
        self.locations.uses.as_ref()
    }

    #[cfg(debug_assertions)]
    fn visits(&self) -> Option<&std::cell::Cell<usize>> {
        Some(&self.visits)
    }

    fn at(&self, at: At, files: &mut Vec<PathBuf>) -> Option<Source> {
        let site = match at {
            At::Write(pc) => self.locations.table.get(1, pc),
            At::Node(node) => self.locations.table.get(0, node as u64),
            At::ComponentUse(id) => {
                if let Some(uses) = &self.locations.uses {
                    let (path, range) = uses.get(id)?;
                    return Some(location(path, range, files));
                }
                self.locations.table.component_use(id)
            }
        }?;
        Some(location(Path::new(&site.path), site.range, files))
    }

    fn detail(
        &self,
        detail: Detail,
        old: Vec<Option<record::KeptValue>>,
    ) -> Box<dyn record::StoredDetail> {
        Box::new(record::KeptDetail::new(detail, old))
    }
}

fn location(path: &Path, [start, end]: [u32; 2], files: &mut Vec<PathBuf>) -> Source {
    let index = files
        .iter()
        .position(|file| file == path)
        .unwrap_or(files.len());
    if index == files.len() {
        files.push(path.into());
    }
    Source {
        file: index as u32,
        start,
        end,
    }
}

fn edit<S: Answering, const DEVELOPMENT: bool>(
    me: &mut Interim<S>,
    name: String,
    value: String,
) -> Result<Answered, Verdict> {
    let entry = me.app.join("app.contract");
    let publish = |plan: Plan, map: contract::SourceMap| {
        let bytes = plan.encode();
        let sites = TableSites::mapped(&map, &bytes)?;
        me.replace_design_plan(&bytes)?;
        me.map = Some(Box::new(sites));
        Ok(())
    };
    let edit = if DEVELOPMENT {
        contract::forma_params::edit_design_token(&entry, &name, &value, publish)
    } else {
        contract::edit_design_token_for_verification(&entry, &name, &value, publish)
    }
    .map_err(|_| Verdict::AppRefused)?;
    Ok(Answered::Texts(edit.changed_lines()))
}
pub(super) enum At {
    Write(u64),
    Node(usize),
    ComponentUse(exact_plan::ComponentUsesId),
}
pub(super) type Sites = dyn DevelopmentSites;

#[cfg(test)]
pub(super) fn development_map(
    lookup: impl Fn(At, &mut Vec<PathBuf>) -> Option<Source> + 'static,
) -> Box<Sites> {
    Box::new(lookup)
}

pub(super) trait DevelopmentSites {
    fn table(&self) -> Option<&contract::DevelopmentTable>;
    fn component_locations(&self) -> Option<&contract::ComponentLocations>;
    #[cfg(debug_assertions)]
    fn visits(&self) -> Option<&std::cell::Cell<usize>>;
    fn at(&self, at: At, files: &mut Vec<PathBuf>) -> Option<Source>;
    fn detail(
        &self,
        detail: Detail,
        old: Vec<Option<record::KeptValue>>,
    ) -> Box<dyn record::StoredDetail>;
}

#[cfg(test)]
impl<F: Fn(At, &mut Vec<PathBuf>) -> Option<Source>> DevelopmentSites for F {
    fn table(&self) -> Option<&contract::DevelopmentTable> {
        None
    }

    fn component_locations(&self) -> Option<&contract::ComponentLocations> {
        None
    }

    #[cfg(debug_assertions)]
    fn visits(&self) -> Option<&std::cell::Cell<usize>> {
        None
    }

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
            fetched(name) || exact_plan::host_owned_source(name)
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

#[cfg(test)]
mod use_location_tests {
    use super::*;

    #[test]
    fn caller_locations_are_development_only_and_inspection_survives_the_source_drop() {
        for count in [50, 400] {
            let app = tempfile::tempdir().unwrap();
            let entry = app.path().join("app.contract");
            let mut source = "component App\n  view\n    column\n".to_owned();
            for i in 0..count {
                source += &format!("      Badge(id=\"badge-{i}\")\n");
            }
            source += "component Badge\n  props\n    id: string\n  view\n    text id testId=id\n";
            std::fs::write(&entry, &source).unwrap();
            let (plan, map) = contract::compile_path_mapped(&entry).unwrap();
            assert_eq!(map.component_use_count(), count);
            assert_eq!(map.caller_record_count(), 2 * count);
            let start = std::time::Instant::now();
            let (verification_plan, verification_map) =
                contract::compile_path_for_verification(&entry).unwrap();
            assert_eq!(verification_plan.encode(), plan.encode());
            assert_eq!(verification_map.caller_record_count(), 0);
            let verification = Compiled::for_verification(&entry).unwrap();
            let mut engine = Interim::compiled(&verification, 1).unwrap();
            let (table, _) = engine.development_locations().unwrap();
            assert_eq!(table.contract_revision(), None);
            engine.open("/").unwrap();
            assert_eq!(
                engine
                    .scene()
                    .iter()
                    .filter(|node| node.use_id.is_some())
                    .count(),
                count
            );
            eprintln!(
                "{count} verification uses: 0 caller records through open ({:?})",
                start.elapsed()
            );
            let start = std::time::Instant::now();
            let compiled = Compiled::mapped(plan, &map, app.path()).unwrap();
            let mut engine = Interim::compiled(&compiled, 1).unwrap();
            let (table, _) = engine.development_locations().unwrap();
            assert!(table.contract_revision().is_some());
            engine.open("/").unwrap();
            drop(map);
            std::fs::remove_file(&entry).unwrap();
            assert!(engine.at.files.is_empty());
            let Answered::Node(Some(last)) = engine
                .sync(Question::Find {
                    test_id: format!("badge-{}", count - 1),
                })
                .unwrap()
            else {
                panic!("the final badge is absent")
            };
            let opened = start.elapsed();
            let start = std::time::Instant::now();
            let location = engine.site(last).unwrap().instance.unwrap().source;
            assert_eq!(engine.at.files, [PathBuf::from("app.contract")]);
            let expected = format!("Badge(id=\"badge-{}\")", count - 1);
            assert_eq!(
                &source[location.start as usize..location.end as usize],
                expected
            );
            assert_eq!(
                engine.site(last).unwrap().instance.unwrap().source,
                location
            );
            eprintln!(
                "{count} uses: 0 caller files after open ({opened:?}), one file after lookup ({:?})",
                start.elapsed()
            );
        }
    }
}

#[cfg(test)]
mod account_tests {
    use super::*;

    #[test]
    fn account_sources_are_host_work_and_refused_before_interim_dispatch() {
        let plan = contract::compile(
            "shape Account\n  state: string\ncomponent App\n  resource account = exactAccount() as shape Account\n  resource own = appSource() as shape Account\n  view\n    text account.state + own.state\n",
        )
        .unwrap();
        assert_eq!(Interim::app_sources(&plan.encode()).unwrap(), ["appSource"]);
        let refused = Interim::<Declared>::planned(
            plan,
            1,
            Box::new(|| panic!("refused plans must not ask the host to measure")),
            DEFAULT_VIEWPORT,
            SelectedLinks::for_answers(Links::ALL.into()),
            Interim::<Declared>::select_input::<true>(Interim::<Declared>::input),
        )
        .err()
        .unwrap();
        assert!(
            refused.contains("cannot answer `exactAccount`"),
            "{refused}"
        );
    }

    #[test]
    fn precompiled_account_work_without_source_signatures_is_refused() {
        struct Host;
        impl Platform for Host {
            fn measure(&self, _: &str, _: f32, _: f32) -> Metrics {
                panic!("a refused plan must not reach the platform")
            }
        }
        for (used, source) in [
            ("exactAccount", "shape Account\n  state: string\ncomponent App\n  resource account = exactAccount() as shape Account\n  view\n    text account.state\n"),
            ("exactSignIn", "shape Attempt\n  ok: bool\ncomponent App\n  mutation attempt as shape Attempt\n  action signIn\n    send attempt = exactSignIn()\n  view\n    button \"Sign\" press=signIn\n"),
        ] {
            let mut plan = contract::compile(source).unwrap();
            assert!(!plan.sources.is_empty());
            plan.sources.clear();
            let bytes = plan.encode();
            assert!(Plan::decode(&bytes).unwrap().sources.is_empty());
            let refused = Interim::from_plan(&bytes, 1, Box::new(Host), DEFAULT_VIEWPORT, Links::ALL)
                .err().expect("the executable source requires an account host");
            assert!(refused.contains(&format!("cannot answer `{used}`")), "{refused}");
        }
    }
}
