//! An opted-in hostless session's TypeScript carrier (LLP 1172.005 E20).
#![forbid(unsafe_code)]

use exact_engine_api::{CallFailure, CallFailureKind, Reply};
use exact_engine_carrier::{Answered, Asked, Heard};
use exact_js_api::EngineConfig;
use exact_js_ibex::IbexAppCarrier;
use exact_js_ibex_compile::{compile_bundle, BundleInput};
use exact_js_ts_build::{build_with_output, BuildMode, BuildRequest, Tools};
use exact_plan::Plan;
use exact_session::{AppCarriers, Hosts, Started};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

mod deadline;
use deadline::Deadline;

#[derive(Clone)]
pub struct Options {
    pub mode: BuildMode,
    pub config: EngineConfig,
    /// Time from the first ask to a verified bundle and its compiled bytecode.
    pub bundle_timeout: Duration,
    pub counts: Counts,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            mode: BuildMode::Development {
                skip_typecheck: false,
            },
            config: EngineConfig::default(),
            bundle_timeout: Duration::from_secs(30),
            counts: Counts::default(),
        }
    }
}

#[derive(Clone, Default)]
pub struct Counts {
    #[cfg(debug_assertions)]
    work: Arc<std::sync::Mutex<Work>>,
}

#[cfg(debug_assertions)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Work {
    pub threads: usize,
    pub joined: usize,
    pub bundles: usize,
    pub runtimes: usize,
    pub asked: usize,
    pub invoked: usize,
    pub answered: usize,
}

#[cfg(debug_assertions)]
impl Counts {
    pub fn read(&self) -> Work {
        *self.work.lock().unwrap()
    }

    fn count(&self, changed: impl FnOnce(&mut Work)) {
        changed(&mut self.work.lock().unwrap());
    }
}

/// Open an app with the carrier selected by its implementation file.
pub fn start_app(
    dir: &Path,
    app: &Path,
    hosts: Hosts,
    options: Options,
) -> Result<Started, String> {
    start_collection_app(dir, app, hosts, options)
}

/// Open an ordinary app on a host that links no collection writer.
pub fn start_module_app(
    dir: &Path,
    app: &Path,
    hosts: Hosts,
    options: Options,
) -> Result<Started, String> {
    exact_session::start_app_verifying(dir, app, hosts, app_carriers(options), None)
}

/// Open an app on the collection host, which can run app sources alongside the writer.
pub fn start_collection_app(
    dir: &Path,
    app: &Path,
    hosts: Hosts,
    options: Options,
) -> Result<Started, String> {
    let carriers = app_carriers(options).with_collection_module();
    exact_session::start_app_verifying(dir, app, hosts, carriers, None)
}

/// A development host's Rust and TypeScript carriers.
pub fn app_carriers(options: Options) -> AppCarriers {
    AppCarriers::with_module(exact_session::built_carrier(), move |app, plan, hear| {
        let terminal = hear.clone();
        let mut carrier = Carrier::start(app, plan, options, hear.clone(), move |why| {
            terminal(Heard::Ended(why));
        })?;
        Ok(move |asked| {
            if let Err(why) = carrier.ask(asked) {
                hear(Heard::Ended(why));
            }
        })
    })
}

/// The session's end of one ordered, typed channel to its module thread.
pub struct Carrier {
    send: Option<mpsc::Sender<Asked>>,
    closing: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    #[cfg(debug_assertions)]
    counts: Counts,
}

impl Carrier {
    /// `lost` reports worker failure independently of the answer observer.
    pub fn start(
        app: &Path,
        plan: Vec<u8>,
        options: Options,
        hear: Arc<dyn Fn(Heard) + Send + Sync>,
        lost: impl FnOnce(String) + Send + 'static,
    ) -> Result<Self, String> {
        if options.config.runaway_timeout_ms == 0 {
            return Err("app.ts requires a runaway backstop. Set a positive timeout.".into());
        }
        if options.bundle_timeout.is_zero() {
            return Err("app.ts requires a bundle deadline. Set a positive bundle timeout.".into());
        }
        if options.mode == BuildMode::Release
            && !(options.config.freeze_intrinsics && options.config.disable_eval)
        {
            return Err(
                "app.ts release requires freeze_intrinsics and disable_eval. Enable both options."
                    .into(),
            );
        }
        let app = app.to_owned();
        let (send, receive) = mpsc::channel::<Asked>();
        let closing = Arc::new(AtomicBool::new(false));
        let stopping = closing.clone();
        #[cfg(debug_assertions)]
        let counts = options.counts.clone();
        let thread = thread::Builder::new()
            .name("exact-app-module".into())
            .spawn(move || {
                let mut execution = None;
                for asked in &receive {
                    if stopping.load(Ordering::Acquire) {
                        break;
                    }
                    let outcome = catch_unwind(AssertUnwindSafe(|| {
                        let ready = execution
                            .get_or_insert_with(|| Execution::prepare(&app, &plan, &options));
                        if stopping.load(Ordering::Acquire) {
                            return;
                        }
                        let reply = match ready {
                            Ok(execution) => execution.run(&asked, &options),
                            Err(why) => why.reply(&asked.source),
                        };
                        #[cfg(debug_assertions)]
                        options.counts.count(|work| work.answered += 1);
                        hear(Heard::Answered(Answered { key: asked.key, reply }));
                    }));
                    if outcome.is_err() {
                        lost(format!(
                            "the app.ts module thread panicked while answering {}. Reopen the session.",
                            asked.source
                        ));
                        break;
                    }
                }
            })
            .map_err(|why| format!("start app.ts's module thread: {why}"))?;
        #[cfg(debug_assertions)]
        counts.count(|work| work.threads += 1);
        Ok(Self {
            send: Some(send),
            closing,
            thread: Some(thread),
            #[cfg(debug_assertions)]
            counts,
        })
    }

    /// Post a call for separate delivery by its owner.
    pub fn ask(&mut self, asked: Asked) -> Result<(), String> {
        let closed = || "The app.ts module thread closed. Reopen the session.".to_owned();
        self.send
            .as_ref()
            .ok_or_else(closed)?
            .send(asked)
            .map_err(|_| closed())?;
        #[cfg(debug_assertions)]
        self.counts.count(|work| work.asked += 1);
        Ok(())
    }
}

enum BuildFailure {
    Deadline(Duration),
    Invalid(String),
}

impl BuildFailure {
    fn reply(&self, source: &str) -> Reply {
        let message = match self {
            Self::Deadline(limit) => format!(
                "[js:bundle-timeout] {source}: app.ts bundle build exceeded {} ms. Check the compiler or increase the bundle timeout.",
                limit.as_millis()
            ),
            Self::Invalid(why) => format!("{source}: {why}"),
        };
        Reply::Called(Err(CallFailure {
            kind: CallFailureKind::Unavailable,
            message,
        }))
    }
}

impl Drop for Carrier {
    fn drop(&mut self) {
        self.closing.store(true, Ordering::Release);
        drop(self.send.take());
        if let Some(thread) = self
            .thread
            .take()
            .filter(|worker| worker.thread().id() != thread::current().id())
        {
            let _ = thread.join();
            #[cfg(debug_assertions)]
            self.counts.count(|work| work.joined += 1);
        }
    }
}

struct Execution {
    carrier: IbexAppCarrier,
}

impl Execution {
    fn prepare(app: &Path, plan: &[u8], options: &Options) -> Result<Self, BuildFailure> {
        #[cfg(debug_assertions)]
        options.counts.count(|work| work.bundles += 1);
        let deadline = Deadline::new(options.bundle_timeout);
        let result = Self::build(app, plan, options, &deadline);
        if deadline.expired() {
            return Err(BuildFailure::Deadline(options.bundle_timeout));
        }
        result.map_err(BuildFailure::Invalid)
    }

    fn build(
        app: &Path,
        plan: &[u8],
        options: &Options,
        deadline: &Deadline,
    ) -> Result<Self, String> {
        let plan = Plan::decode(plan).map_err(|e| e.to_string())?;
        let expected_sources: Vec<String> = plan
            .sources
            .iter()
            .map(|row| plan.str(row.name))
            .filter(|name| {
                !exact_plan::host_owned_source(name)
                    && plan.module_named(name).is_none()
                    && plan.fetch_named(name).is_none()
            })
            .map(str::to_owned)
            .collect();
        let dts = contract::typescript(&plan)?;
        let tools = Tools::resolve().map_err(|why| why.to_string())?;
        let output = |command: &mut std::process::Command| deadline.output(command);
        let bundle = build_with_output(
            &tools,
            &BuildRequest {
                app_dir: app,
                entry_file: "app.ts",
                contract_dts: &dts,
                expected_sources: &expected_sources,
                dep_root: None,
                grants: Default::default(),
                mode: options.mode,
            },
            &output,
        )
        .map_err(|why| why.to_string())?;
        let export = bundle
            .bundle_mjs
            .export()
            .ok_or("app.ts has no verified exports. Export the app's sources.")?;
        let input = BundleInput::admit(&bundle.bundle_mjs, export.range.clone(), &export.bindings)
            .map_err(|why| why.to_string())?;
        let bytecode = compile_bundle("app.bundle.mjs", &input, bundle.manifest.export_range)
            .map_err(|why| why.to_string())?;
        let carrier = IbexAppCarrier::from_plan(plan, bytecode.bytes, options.config.clone())?;
        #[cfg(debug_assertions)]
        let carrier = {
            let mut carrier = carrier;
            if matches!(options.mode, BuildMode::Development { .. }) {
                carrier.engine_mut().record_diagnostics(|source, warning| {
                    use std::io::Write;
                    let _ = writeln!(std::io::stderr().lock(), "app.ts {source}: {warning}");
                });
            }
            carrier
        };
        #[cfg(debug_assertions)]
        options.counts.count(|work| work.runtimes += 1);
        Ok(Self { carrier })
    }

    fn run(&mut self, asked: &Asked, options: &Options) -> Reply {
        let before = self.carrier.retire_replacements();
        let res = self.carrier.invoke_bytes(&asked.source, &asked.args);
        let replaced = self.carrier.retire_replacements() - before;
        #[cfg(not(debug_assertions))]
        let _ = (options, replaced);
        #[cfg(debug_assertions)]
        {
            let invoked = !matches!(
                res,
                Err(exact_js_api::RuntimeFault::UnknownExport { .. }
                    | exact_js_api::RuntimeFault::BadArguments { .. })
            );
            options.counts.count(|work| {
                work.runtimes += replaced;
                work.invoked += usize::from(invoked);
            });
        }
        Reply::Called(
            res.map(|(bytes, _)| bytes)
                .map_err(|why| why.to_call_failure(&asked.source)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_bundle_selects_app_exports_beside_host_account_sources() {
        if Tools::resolve().is_err() {
            return;
        }
        let app = tempfile::tempdir().unwrap();
        std::fs::write(
            app.path().join("app.ts"),
            "export const appSource = () => ({state: 'local'});\n",
        )
        .unwrap();
        let plan = contract::compile(
            "shape Account\n  state: string\ncomponent App\n  resource account = exactAccount() as shape Account\n  resource own = appSource() as shape Account\n  view\n    text account.state + own.state\n",
        )
        .unwrap()
        .encode();
        for mode in [
            BuildMode::Release,
            BuildMode::Development {
                skip_typecheck: false,
            },
        ] {
            let options = Options {
                mode,
                ..Options::default()
            };
            let deadline = Deadline::new(options.bundle_timeout);
            let execution = Execution::build(app.path(), &plan, &options, &deadline).unwrap();
            assert_eq!(
                execution.carrier.source_names().collect::<Vec<_>>(),
                ["appSource"]
            );
        }
    }
}
