//! An opted-in hostless session's TypeScript carrier (LLP 1172.005 E20).
#![forbid(unsafe_code)]

use exact_data_actor_api::{DecodeBudget, StatelessCall, StatelessReply, WireMessage};
use exact_engine_api::{CallFailure, CallFailureKind, Reply};
use exact_engine_carrier::{Answered, Asked, Heard};
use exact_js_api::{CallSignature, CompiledModule, EngineConfig, RuntimeFault};
use exact_js_ibex::IbexEngine;
use exact_js_ibex_compile::{compile_bundle, BundleInput};
use exact_js_ts_build::{build_with_output, BuildMode, BuildRequest, Tools};
use exact_js_value::Shape;
use exact_plan::{Plan, TypesId, Value};
use exact_session::{CarrierChannel, Hosts, Started};
use std::collections::BTreeMap;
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
    CarrierChannel::start_app_with(dir, app, hosts, move |app, plan, hear| {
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
    plan: Plan,
    bytecode: CompiledModule,
    sources: BTreeMap<String, Source>,
    engine: IbexEngine,
}

struct Source {
    params: Vec<TypesId>,
    signature: CallSignature,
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
        let mut sources = BTreeMap::new();
        for row in &plan.sources {
            let name = plan.str(row.name);
            if exact_plan::runner_owned_source(name)
                || plan.module_named(name).is_some()
                || plan.fetch_named(name).is_some()
            {
                continue;
            }
            let start = row.params.start as usize;
            let end = start + row.params.len as usize;
            let params: Vec<_> = plan
                .source_params
                .get(start..end)
                .ok_or("app.ts source parameters run past the plan table. Rebuild the app.")?
                .iter()
                .map(|param| param.ty)
                .collect();
            let args = params
                .iter()
                .map(|&ty| Shape::from_plan(&plan, ty))
                .collect::<Result<Vec<_>, _>>()?;
            let result = Some(Shape::from_plan(&plan, row.ty)?);
            let signature = CallSignature { args, result };
            sources.insert(name.to_owned(), Source { params, signature });
        }
        let dts = contract::typescript(&plan)?;
        let tools = Tools::resolve().map_err(|why| why.to_string())?;
        let output = |command: &mut std::process::Command| deadline.output(command);
        let bundle = build_with_output(
            &tools,
            &BuildRequest {
                app_dir: app,
                entry_file: "app.ts",
                contract_dts: &dts,
                expected_sources: &sources.keys().cloned().collect::<Vec<_>>(),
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
        let engine = IbexEngine::new(options.config.clone()).map_err(|why| why.to_string())?;
        #[cfg(debug_assertions)]
        let engine = {
            let mut engine = engine;
            if matches!(options.mode, BuildMode::Development { .. }) {
                engine.record_diagnostics(|source, warning| {
                    use std::io::Write;
                    let _ = writeln!(std::io::stderr().lock(), "app.ts {source}: {warning}");
                });
            }
            engine
        };
        let bytecode = compile_bundle("app.bundle.mjs", &input, bundle.manifest.export_range)
            .map_err(|why| why.to_string())?;
        #[cfg(debug_assertions)]
        options.counts.count(|work| work.runtimes += 1);
        Ok(Self {
            plan,
            bytecode,
            sources,
            engine,
        })
    }

    fn run(&mut self, asked: &Asked, options: &Options) -> Reply {
        let fail = |message: String| {
            Reply::Called(Err(CallFailure {
                kind: CallFailureKind::Unavailable,
                message,
            }))
        };
        let wire_req = WireMessage::StatelessCall(StatelessCall {
            correlation: asked.key,
            grant_id: asked.key,
            export_name: asked.source.clone(),
            args_bytes: asked.args.clone(),
        });
        let encoded_req = match wire_req.encode() {
            Ok(bytes) => bytes,
            Err(err) => return fail(format!("[wire:v2] encode {}: {err:?}", asked.source)),
        };
        let decoded_req = match WireMessage::decode(&encoded_req, &DecodeBudget::default()) {
            Ok(WireMessage::StatelessCall(call)) => call,
            Ok(_) | Err(_) => {
                return fail(format!(
                    "[wire:v2] decode {}: malformed request frame",
                    asked.source
                ));
            }
        };
        let wire_reply =
            match self.invoke(&decoded_req.export_name, &decoded_req.args_bytes, options) {
                Ok(value_bytes) => WireMessage::StatelessReply(StatelessReply {
                    correlation: decoded_req.correlation,
                    ok: true,
                    value_bytes,
                    error_text: String::new(),
                }),
                Err(why) => {
                    let failure = why.to_call_failure(&decoded_req.export_name);
                    WireMessage::StatelessReply(StatelessReply {
                        correlation: decoded_req.correlation,
                        ok: false,
                        value_bytes: Vec::new(),
                        error_text: failure.message,
                    })
                }
            };
        let encoded_reply = match wire_reply.encode() {
            Ok(bytes) => bytes,
            Err(err) => return fail(format!("[wire:v2] encode reply {}: {err:?}", asked.source)),
        };
        match WireMessage::decode(&encoded_reply, &DecodeBudget::default()) {
            Ok(WireMessage::StatelessReply(reply)) if reply.ok => {
                Reply::Called(Ok(reply.value_bytes))
            }
            Ok(WireMessage::StatelessReply(reply)) => fail(reply.error_text),
            Ok(_) => fail(format!(
                "[wire:v2] decode reply {}: unexpected frame kind",
                asked.source
            )),
            Err(err) => fail(format!("[wire:v2] decode reply {}: {err:?}", asked.source)),
        }
    }

    fn invoke(
        &mut self,
        export_name: &str,
        args_bytes: &[u8],
        options: &Options,
    ) -> Result<Vec<u8>, RuntimeFault> {
        let source = self
            .sources
            .get(export_name)
            .ok_or_else(|| RuntimeFault::UnknownExport {
                name: export_name.to_owned(),
            })?;
        let args = match Value::from_bytes(args_bytes) {
            Ok(Value::List(args)) if args.len() == source.params.len() => args,
            _ => {
                return Err(RuntimeFault::BadArguments {
                    detail: format!("pass one plan list with {} arguments", source.params.len()),
                });
            }
        };
        for (index, (arg, ty)) in args.iter().zip(&source.params).enumerate() {
            if !arg.conforms(&self.plan, *ty) {
                return Err(RuntimeFault::BadArguments {
                    detail: format!("argument {} must match its declared plan type", index + 1),
                });
            }
        }
        let replaced = self.engine.replace_retired_runtime();
        #[cfg(not(debug_assertions))]
        let _ = (options, replaced);
        #[cfg(debug_assertions)]
        options.counts.count(|work| {
            work.runtimes += usize::from(replaced);
            work.invoked += 1;
        });
        // A shape failure reaches the door as an invalid plan value so it spends the ticket.
        self.engine
            .call_with_shape_refusal(
                &self.bytecode,
                export_name,
                &args,
                Some(&source.signature),
                |_| Ok(Vec::new()),
            )
            .map(|outcome| outcome.value_bytes)
    }
}
