//! Opt-in runtime-only `ibex3` app carrier for Android sessions (`LLP 1208` S1, P9, P12).
//!
//! Runs precompiled `app.ibc` calls off the Android UI thread with zero compiler / Oxc crates
//! and zero process-wide mutable state.

use crate::App;
use exact_engine_api::Reply;
use exact_js_api::EngineConfig;
pub use exact_js_ibex::{IbexAppCarrier, IbexCarrierWorker};
use std::sync::Arc;

impl App {
    /// Open a session-owned [`IbexAppCarrier`] from this app's baked plan and precompiled `.ibc`.
    pub fn open_ibex_carrier(
        &self,
        ibc_bytes: Vec<u8>,
        config: EngineConfig,
    ) -> Result<IbexAppCarrier, String> {
        IbexAppCarrier::from_bytes(&self.bytes, ibc_bytes, config)
    }
}

/// Off-UI-thread `ibex3` carrier worker owned by one Android session.
pub struct AndroidIbexWorker(IbexCarrierWorker);

impl AndroidIbexWorker {
    /// Start a dedicated worker thread running precompiled `ibc_bytes` for `app`.
    pub fn start(app: &Arc<App>, ibc_bytes: Vec<u8>, config: EngineConfig) -> Result<Self, String> {
        IbexCarrierWorker::start(app.bytes.to_vec(), ibc_bytes, config, "exact-android-ibex")
            .map(Self)
    }

    #[cfg(feature = "delivery")]
    pub(crate) fn from_worker(worker: IbexCarrierWorker) -> Self {
        Self(worker)
    }

    /// Execute one app call on the carrier worker thread.
    pub fn call(&self, source: String, args: Vec<u8>) -> Reply {
        self.0.call(source, args)
    }
}
