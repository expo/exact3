//! Standalone TypeScript + Contract TUI runtime (`exact-tui-stub`) combining
//! `exact-terminal` (`CoreEngine` + `exact-scene` + `host/terminal`) with embedded
//! `ibex-standalone` (`ibex3` LLP 0016.001).

#[cfg(all(unix, feature = "dev-reload"))]
pub mod dev_driver;
#[cfg(all(unix, feature = "dev-reload"))]
pub mod ipc;
#[cfg(feature = "dev-reload")]
pub mod kernel_override;
pub mod reload;
pub mod serve_js;
#[cfg(all(unix, feature = "builder"))]
pub mod supervisor;
pub mod surface_js;
mod wake;
pub mod wire;
pub mod worker;

#[cfg(all(unix, feature = "dev-reload"))]
pub use dev_driver::DevReloadDriver;
#[cfg(feature = "dev-reload")]
pub use kernel_override::VmRasterKernelOverride;
pub use reload::{
    FailureOrigin, KernelMetricsEntry, KernelMetricsRegistry, KernelOverrideSnapshot, OverlayMode,
    ReloadDiagnostic, ReloadPhase, ReloadResult, ReloadStatus, WorkerReloadEvent,
    current_stub_profile,
};
pub use worker::{AotBootSpec, TsWorkerBridge, WorkerConfig, wait_for_async_settle};
