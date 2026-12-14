//! Runtime-only precompiled `.ibc` app carrier shared by core, Apple, and Android sessions
//! (`LLP 1208` S1, P9, P12).
//!
//! Every [`IbexAppCarrier`] instance owns its decoded [`Plan`], verified `.ibc` bytecode,
//! declared source signatures, and [`IbexEngine`] with zero process-wide mutable state and
//! zero compile-time/Oxc dependencies.

use crate::{verify_ibc_bytes, IbexEngine};
use exact_engine_api::{Call, CallFailure, CallFailureKind, Reply};
use exact_js_api::{BytecodeFormat, CallSignature, CompiledModule, EngineConfig, RuntimeFault};
use exact_js_value::PlanShapes;
use exact_plan::{Plan, TypesId};
use std::collections::BTreeMap;
use std::sync::mpsc;
use std::thread::{self, JoinHandle};

struct SourceSpec {
    params: Vec<TypesId>,
    signature: CallSignature,
}

/// Session-owned precompiled `.ibc` carrier answering typed [`Plan`] app calls.
pub struct IbexAppCarrier {
    plan: Plan,
    bytecode: CompiledModule,
    sources: BTreeMap<String, SourceSpec>,
    engine: IbexEngine,
    retire_replacements: usize,
}

impl IbexAppCarrier {
    /// Open a carrier from encoded `plan_bytes` and precompiled `ibc_bytes`.
    pub fn from_bytes(
        plan_bytes: &[u8],
        ibc_bytes: Vec<u8>,
        config: EngineConfig,
    ) -> Result<Self, String> {
        let plan = Plan::decode(plan_bytes).map_err(|e| format!("decode app plan: {e}"))?;
        Self::from_plan(plan, ibc_bytes, config)
    }

    /// Open a carrier from a decoded [`Plan`] and precompiled `ibc_bytes`.
    pub fn from_plan(plan: Plan, ibc_bytes: Vec<u8>, config: EngineConfig) -> Result<Self, String> {
        verify_ibc_bytes(&ibc_bytes).map_err(|e| e.to_string())?;
        let mut sources = BTreeMap::new();
        let mut shapes = PlanShapes::new(&plan);
        for row in &plan.sources {
            let name = plan.str(row.name);
            if exact_plan::host_owned_source(name)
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
                .map(|&ty| shapes.shape(ty))
                .collect::<Result<Vec<_>, _>>()?;
            let result = Some(shapes.shape(row.ty)?);
            sources.insert(
                name.to_owned(),
                SourceSpec {
                    params,
                    signature: CallSignature { args, result },
                },
            );
        }
        let engine = IbexEngine::new(config).map_err(|e| e.to_string())?;
        let bytecode = CompiledModule {
            name: "app.ibc".into(),
            format: BytecodeFormat::Ibex,
            bytes: ibc_bytes,
        };
        Ok(Self {
            plan,
            bytecode,
            sources,
            engine,
            retire_replacements: 0,
        })
    }

    /// Verify bytecode structure, plan source shapes, and that `ibc_bytes` exports every
    /// callable app-source symbol required by `plan`.
    pub fn verify_plan_exports(plan: &Plan, ibc_bytes: &[u8]) -> Result<(), String> {
        let mut carrier =
            Self::from_plan(plan.clone(), ibc_bytes.to_vec(), EngineConfig::default())?;
        let names: Vec<String> = carrier.sources.keys().cloned().collect();
        carrier
            .engine
            .verify_callable_exports(&carrier.bytecode, &names)
            .map_err(|e| e.to_string())
    }

    /// Number of times a retired runtime was replaced before an invocation.
    pub fn retire_replacements(&self) -> usize {
        self.retire_replacements
    }

    /// Borrow the underlying [`IbexEngine`].
    pub fn engine(&self) -> &IbexEngine {
        &self.engine
    }

    /// Mutably borrow the underlying [`IbexEngine`] (e.g. to configure clock or diagnostics).
    pub fn engine_mut(&mut self) -> &mut IbexEngine {
        &mut self.engine
    }

    /// Names of declared app sources served by this carrier.
    pub fn source_names(&self) -> impl Iterator<Item = &str> {
        self.sources.keys().map(String::as_str)
    }

    /// Enable the turn-host slot before loading a realm. Ordinary calls leave the slot empty.
    pub fn with_turn_host(mut self) -> Self {
        self.engine = self.engine.with_turn_host();
        self
    }

    /// Bind synchronous services for one typed call. The host enforces its operation grants.
    pub fn invoke_bytes_with_host(
        &mut self,
        source_name: &str,
        args_bytes: &[u8],
        host: std::rc::Rc<std::cell::RefCell<dyn crate::TurnHost>>,
    ) -> Result<(Vec<u8>, bool), RuntimeFault> {
        let binding = self
            .engine
            .turn_host
            .as_ref()
            .ok_or_else(|| RuntimeFault::BadArguments {
                detail: "Create the app carrier with with_turn_host() before supplying services."
                    .into(),
            })?;
        let _bound = binding.bind(host);
        self.invoke_bytes(source_name, args_bytes)
    }

    /// Execute one app source call from canonical encoded `exact_plan::Value::List` bytes.
    /// Returns `(reply_bytes, replaced_retired_runtime)`.
    pub fn invoke_bytes(
        &mut self,
        source_name: &str,
        args_bytes: &[u8],
    ) -> Result<(Vec<u8>, bool), RuntimeFault> {
        let source = self
            .sources
            .get(source_name)
            .ok_or_else(|| RuntimeFault::UnknownExport {
                name: source_name.to_owned(),
            })?;
        crate::wire::validate_plan_args_bytes(args_bytes, &self.plan, &source.params)?;
        let replaced = self.engine.replace_retired_runtime();
        if replaced {
            self.retire_replacements += 1;
        }
        // A shape failure reaches the session door as an invalid plan value so it spends the ticket.
        let outcome = self.engine.exec_rooted(
            &self.bytecode,
            source_name,
            crate::ArgsInput::ValidatedBytes(args_bytes),
            Some(&source.signature),
            |_| Ok(Vec::new()),
            None,
        )?;
        Ok((outcome.value_bytes, replaced))
    }

    /// Answer an app source call as an [`exact_engine_api::Reply`].
    pub fn call_reply(&mut self, source: &str, args_bytes: &[u8]) -> Reply {
        Reply::Called(
            self.invoke_bytes(source, args_bytes)
                .map(|(bytes, _)| bytes)
                .map_err(|fault| fault.to_call_failure(source)),
        )
    }

    /// Answer an [`exact_engine_api::Call`] directly as a [`Reply`].
    pub fn answer<C>(&mut self, call: &Call<C>) -> Reply {
        self.call_reply(&call.source, &call.args)
    }
}

type WorkerRequest = (String, Vec<u8>, mpsc::SyncSender<Reply>);

/// Session-owned off-UI-thread worker running an [`IbexAppCarrier`] on a dedicated thread.
pub struct IbexCarrierWorker {
    send: Option<mpsc::Sender<WorkerRequest>>,
    thread: Option<JoinHandle<()>>,
}

impl IbexCarrierWorker {
    /// Start a dedicated worker thread running precompiled `ibc_bytes` against `plan_bytes`.
    pub fn start(
        plan_bytes: Vec<u8>,
        ibc_bytes: Vec<u8>,
        config: EngineConfig,
        thread_name: &str,
    ) -> Result<Self, String> {
        let (send, recv) = mpsc::channel::<WorkerRequest>();
        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<(), String>>(1);
        let thread = thread::Builder::new()
            .name(thread_name.into())
            .spawn(move || {
                let res = IbexAppCarrier::from_bytes(&plan_bytes, ibc_bytes, config);
                let _ = ready_tx.send(res.as_ref().map(|_| ()).map_err(Clone::clone));
                if let Ok(mut carrier) = res {
                    for (source, args, reply_tx) in recv {
                        let _ = reply_tx.send(carrier.call_reply(&source, &args));
                    }
                }
            })
            .map_err(|e| format!("start ibex worker: {e}"))?;
        let started = ready_rx
            .recv()
            .map_err(|_| "ibex worker exited during startup".to_string())
            .and_then(|r| r);
        if let Err(err) = started {
            let _ = thread.join();
            return Err(err);
        }
        Ok(Self {
            send: Some(send),
            thread: Some(thread),
        })
    }

    /// Execute one app call on the carrier worker thread.
    pub fn call(&self, source: String, args: Vec<u8>) -> Reply {
        let closed = || {
            Reply::Called(Err(CallFailure {
                kind: CallFailureKind::Unavailable,
                message: "ibex carrier worker closed".into(),
            }))
        };
        let (reply_tx, reply_rx) = mpsc::sync_channel(1);
        match self.send.as_ref() {
            Some(tx) if tx.send((source, args, reply_tx)).is_ok() => {
                reply_rx.recv().unwrap_or_else(|_| closed())
            }
            _ => closed(),
        }
    }
}

impl Drop for IbexCarrierWorker {
    fn drop(&mut self) {
        drop(self.send.take());
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}
