//! Opt-in precompiled `.ibc` app-call carrier driver for [`CoreEngine`] (`LLP 1208` S1).
//!
//! Runtime-only (zero `ibex-compile`/Oxc) and session-owned (zero global state; P9, P12).

use crate::CoreEngine;
use exact_engine_api::{Calls, Verdict};
use exact_js_api::EngineConfig;
pub use exact_js_ibex::IbexAppCarrier;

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
pub fn drive_ibex_calls<const EDITS: bool, const ROUTES: bool, const SELECT: u32>(
    engine: &mut CoreEngine<true, EDITS, ROUTES, SELECT>,
    carrier: &mut IbexAppCarrier,
) -> Vec<Verdict> {
    let mut verdicts = Vec::new();
    for _ in 0..MAX_CALL_ROUNDS {
        let calls = engine.take_calls();
        if calls.is_empty() {
            break;
        }
        for call in calls {
            let reply = carrier.answer(&call);
            verdicts.push(engine.deliver_reply(&call.capability, reply));
        }
    }
    verdicts
}
