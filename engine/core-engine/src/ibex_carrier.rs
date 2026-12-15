//! Opt-in precompiled `.ibc` app-call carrier driver for [`CoreEngine`] (`LLP 1208` S1).
//!
//! Runtime-only (zero `ibex-compile`/Oxc) and session-owned (zero global state; P9, P12).

use crate::data::DataPath;
use crate::CoreEngine;
use exact_engine_api::Verdict;
use exact_js_api::EngineConfig;
pub use exact_js_ibex::{IbexAppCarrier, LocalCall, LocalRequest};

const MAX_CALL_ROUNDS: usize = 64;

impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u32>
    CoreEngine<DATA, EDITS, ROUTES, SELECT>
{
    /// Open a session-owned [`IbexAppCarrier`] for this engine's compiled plan and precompiled
    /// `app.ibc` bytecode.
    pub fn open_ibex_carrier(
        &self,
        ibc_bytes: Vec<u8>,
        config: EngineConfig,
    ) -> Result<IbexAppCarrier, String> {
        IbexAppCarrier::from_plan((*self.plan).clone(), ibc_bytes, config)
    }
}

/// Drain pending non-HTTP app calls from `engine`, answer each via precompiled `ibex3`
/// bytecode in `carrier`, and deliver every [`exact_engine_api::Reply`] back into `engine`.
pub fn drive_ibex_calls<
    const DATA: bool,
    const EDITS: bool,
    const ROUTES: bool,
    const SELECT: u32,
>(
    engine: &mut CoreEngine<DATA, EDITS, ROUTES, SELECT>,
    carrier: &mut IbexAppCarrier,
) -> Vec<Verdict>
where
    CoreEngine<DATA, EDITS, ROUTES, SELECT>:
        DataPath + exact_engine_api::Engine<Capability = crate::data::Capability>,
{
    drive_ibex_calls_with_fence(engine, carrier).0
}

/// Same as [`drive_ibex_calls`], additionally reporting whether `sync_auth_fence` applied a
/// sibling auth-fence transition so callers can pump follow-up HTTP cancellations and redirects.
pub fn drive_ibex_calls_with_fence<
    const DATA: bool,
    const EDITS: bool,
    const ROUTES: bool,
    const SELECT: u32,
>(
    engine: &mut CoreEngine<DATA, EDITS, ROUTES, SELECT>,
    carrier: &mut IbexAppCarrier,
) -> (Vec<Verdict>, bool)
where
    CoreEngine<DATA, EDITS, ROUTES, SELECT>:
        DataPath + exact_engine_api::Engine<Capability = crate::data::Capability>,
{
    let mut verdicts = Vec::new();
    let mut fenced = false;
    for _ in 0..MAX_CALL_ROUNDS {
        if engine.sync_auth_fence() {
            fenced = true;
        }
        let calls = DataPath::released_calls(engine);
        if calls.is_empty() {
            break;
        }
        for call in calls {
            if engine.sync_auth_fence() {
                fenced = true;
                break;
            }
            if DataPath::check_reply_admitted(engine, &call.capability).is_err() {
                continue;
            }
            let reply = carrier.answer(&call);
            if engine.sync_auth_fence() {
                fenced = true;
                break;
            }
            verdicts.push(exact_engine_api::Engine::deliver(
                engine,
                &call.capability,
                reply,
            ));
        }
    }
    (verdicts, fenced)
}
