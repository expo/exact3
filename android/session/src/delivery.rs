//! Opt-in signed OTA delivery and crash-rollback host bridge for Android sessions
//! (LLP 1172.014 E1, E3, E4, E5; LLP 1193 D1; P9, P12).
//!
//! Linked only under `--features delivery`; runs all file/crypto/update operations
//! on a dedicated session-owned off-UI worker thread with zero process-wide state.
//! The host is `Send + Sync`: any thread may call it, and each call waits only on the
//! worker. The crash marker is written through a shared slot without the worker.

use crate::App;
pub use exact_delivery::host::{
    BootstrapTrust, CrashMarkerSlot, HostConfig, HostSession, SignedUpdateBundle,
    SignedUpdateMetadata,
};
use exact_delivery::{decode_hex, ActiveRelease, BootId, PriorTermination, ReleaseId};
use std::fs::File;
use std::io::BufReader;
use std::path::PathBuf;
use std::sync::{mpsc, Arc};
use std::thread::{self, JoinHandle};

/// A clock activation calls once, on the worker, after verifying the candidate and its recovery.
type Clock = Box<dyn FnOnce() -> Option<u64> + Send>;

enum Command {
    Status(mpsc::Sender<String>),
    ActiveRelease(mpsc::Sender<ActiveRelease>),
    BootId(mpsc::Sender<Option<BootId>>),
    OpenAsset(String, mpsc::Sender<Result<Vec<u8>, String>>),
    OpenAssets(Vec<String>, mpsc::Sender<Result<Vec<Vec<u8>>, String>>),
    MarkFirstPixel(u64, mpsc::Sender<Result<(), String>>),
    MarkHealthy(u64, mpsc::Sender<Result<(), String>>),
    MarkAbnormalExit(u64, mpsc::Sender<Result<(), String>>),
    MarkCleanExit(mpsc::Sender<Result<(), String>>),
    ReportUnhealthy(String, u64, mpsc::Sender<Result<ActiveRelease, String>>),
    Suspend(mpsc::Sender<Result<(), String>>),
    Resume(mpsc::Sender<Result<(), String>>),
    Abandon(mpsc::Sender<()>),
    StageMetadata(Vec<u8>, u64, mpsc::Sender<Result<String, String>>),
    StageBlobFile(
        ReleaseId,
        [u8; 32],
        PathBuf,
        mpsc::Sender<Result<(), String>>,
    ),
    Activate(ReleaseId, Clock, mpsc::Sender<Result<(), String>>),
    ApplyUpdate(Vec<u8>, u64, Clock, mpsc::Sender<Result<ReleaseId, String>>),
    WorkerThreadId(mpsc::Sender<thread::ThreadId>),
    Shutdown,
}

/// Session-owned off-UI-thread Android delivery worker wrapping [`HostSession`].
pub struct AndroidDeliveryHost {
    tx: mpsc::Sender<Command>,
    marker: CrashMarkerSlot,
    worker: Option<JoinHandle<()>>,
}

impl App {
    /// Opens a session-owned off-UI [`AndroidDeliveryHost`] from JSON config, resolving
    /// relative `store_root` paths inside this app's `files_dir`.
    pub fn open_delivery(&self, config_json: &[u8]) -> Result<AndroidDeliveryHost, String> {
        self.open_delivery_with_prior(config_json, PriorTermination::Unknown)
    }

    /// Opens an [`AndroidDeliveryHost`] carrying the host's classification of the prior exit.
    pub fn open_delivery_with_prior(
        &self,
        config_json: &[u8],
        prior: PriorTermination,
    ) -> Result<AndroidDeliveryHost, String> {
        let base_dir = self.files_dir().to_path_buf();
        let config_bytes = config_json.to_vec();
        AndroidDeliveryHost::spawn(move || {
            HostSession::launch_json_in(&config_bytes, &base_dir, prior).map_err(|e| e.to_string())
        })
    }

    /// Opens an [`AndroidDeliveryHost`] from the unified author-facing `delivery.json` bootstrap.
    pub fn open_delivery_bootstrap(
        &self,
        bootstrap_json: &[u8],
        embedded_dir: PathBuf,
        embedded_assets_json: &[u8],
        prior: PriorTermination,
    ) -> Result<AndroidDeliveryHost, String> {
        let store_root = self.files_dir().join("exact-delivery");
        let bs = bootstrap_json.to_vec();
        let ea = embedded_assets_json.to_vec();
        AndroidDeliveryHost::spawn(move || {
            HostSession::launch_bootstrap_assets_json(&bs, store_root, embedded_dir, &ea, prior)
                .map_err(|e| e.to_string())
        })
    }

    /// Constructs a new [`App`] whose baked plan bytes come from the verified active delivery
    /// generation so Android sessions execute activated OTA plans (and fall back on rollback).
    pub fn open_active_delivery_app(
        &self,
        host: &AndroidDeliveryHost,
        plan_asset: &str,
    ) -> Result<Arc<App>, String> {
        host.open_app(
            plan_asset,
            self.files_dir().to_path_buf(),
            self.cache_dir().to_path_buf(),
        )
    }
}

impl AndroidDeliveryHost {
    fn spawn(
        init: impl FnOnce() -> Result<HostSession, String> + Send + 'static,
    ) -> Result<Self, String> {
        let (tx, rx) = mpsc::channel::<Command>();
        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<CrashMarkerSlot, String>>(1);

        let worker = thread::Builder::new()
            .name("exact-android-delivery".into())
            .spawn(move || {
                // The slot is the session's own and is handed over before the host is
                // returned, so a crash right after opening finds the armed marker.
                let mut session = match init() {
                    Ok(session) => {
                        let _ = ready_tx.send(Ok(session.crash_marker_slot()));
                        session
                    }
                    Err(e) => {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                };
                while let Ok(cmd) = rx.recv() {
                    if !serve(&mut session, cmd) {
                        break;
                    }
                }
            })
            .map_err(|e| format!("spawn Android delivery worker: {e}"))?;

        let marker = ready_rx
            .recv()
            .map_err(|_| "Android delivery worker terminated during startup".to_string())??;

        Ok(Self {
            tx,
            marker,
            worker: Some(worker),
        })
    }

    fn call<T>(&self, build: impl FnOnce(mpsc::Sender<T>) -> Command) -> Result<T, String> {
        let (tx, rx) = mpsc::channel();
        self.tx
            .send(build(tx))
            .map_err(|_| "Android delivery worker is closed".to_string())?;
        rx.recv()
            .map_err(|_| "Android delivery worker dropped reply".to_string())
    }

    pub fn worker_thread_id(&self) -> Result<thread::ThreadId, String> {
        self.call(Command::WorkerThreadId)
    }

    pub fn status_json(&self) -> String {
        self.call(Command::Status).unwrap_or_default()
    }

    pub fn active_release(&self) -> ActiveRelease {
        self.call(Command::ActiveRelease)
            .unwrap_or(ActiveRelease::Embedded)
    }

    pub fn boot_id(&self) -> Option<BootId> {
        self.call(Command::BootId).ok().flatten()
    }

    pub fn open_asset(&self, name: &str) -> Result<Vec<u8>, String> {
        self.call(|tx| Command::OpenAsset(name.to_string(), tx))?
    }

    /// Reads every named asset atomically from the active pinned delivery generation in one
    /// worker turn, preventing mid-read demotion from splitting `plan` and `app.ibc` across
    /// generations (`LLP 1172.014`, `LLP 1208.001` D4).
    pub fn open_assets(&self, names: &[&str]) -> Result<Vec<Vec<u8>>, String> {
        let names = names.iter().map(|&n| n.to_string()).collect();
        self.call(|tx| Command::OpenAssets(names, tx))?
    }

    /// Reads the active delivery generation's plan, verifies it fail-closed via
    /// `ota_verify` (`LLP 1229.003` D2.1), and constructs an [`App`] so Android sessions
    /// boot directly from the activated OTA release.
    pub fn open_app(
        &self,
        plan_asset: &str,
        files_dir: PathBuf,
        cache_dir: PathBuf,
    ) -> Result<Arc<App>, String> {
        self.open_app_with(
            plan_asset,
            files_dir,
            cache_dir,
            exact_core_plan::PlanCodec::DYNAMIC,
        )
    }

    /// Reads the active delivery generation's plan and verifies it fail-closed through
    /// `codec.ota_verify` (failing closed if wired to a baked AOT codec).
    pub fn open_app_with(
        &self,
        plan_asset: &str,
        files_dir: PathBuf,
        cache_dir: PathBuf,
        codec: exact_core_plan::PlanCodec,
    ) -> Result<Arc<App>, String> {
        let plan_bytes = self.open_asset(plan_asset)?;
        crate::app_create_ota_with(&plan_bytes, files_dir, cache_dir, codec)
    }

    /// Reads `(plan_asset, ibc_asset)` atomically from the single pinned active generation and
    /// opens an [`App`] beside the verified `.ibc` bytes; fails closed if either asset is absent
    /// so a staged OTA plan is never paired with embedded `.ibc` bytecode.
    pub fn open_app_and_ibc(
        &self,
        plan_asset: &str,
        ibc_asset: &str,
        files_dir: PathBuf,
        cache_dir: PathBuf,
    ) -> Result<(Arc<App>, Vec<u8>), String> {
        let mut assets = self.open_assets(&[plan_asset, ibc_asset])?;
        let ibc_bytes = assets.pop().ok_or("missing ibc asset")?;
        let plan_bytes = assets.pop().ok_or("missing plan asset")?;
        let app = crate::app_create(&plan_bytes, files_dir, cache_dir)?;
        Ok((app, ibc_bytes))
    }

    /// Opens an off-UI [`crate::ibex_carrier::AndroidIbexWorker`] from `(plan_asset, ibc_asset)`
    /// read atomically from the active pinned delivery generation.
    #[cfg(feature = "ibex-carrier")]
    pub fn open_ibex_worker(
        &self,
        plan_asset: &str,
        ibc_asset: &str,
        config: exact_js_api::EngineConfig,
    ) -> Result<crate::ibex_carrier::AndroidIbexWorker, String> {
        let mut assets = self.open_assets(&[plan_asset, ibc_asset])?;
        let ibc_bytes = assets.pop().ok_or("missing ibc asset")?;
        let plan_bytes = assets.pop().ok_or("missing plan asset")?;
        let worker = exact_js_ibex::IbexCarrierWorker::start(
            plan_bytes,
            ibc_bytes,
            config,
            "exact-android-ibex",
        )?;
        Ok(crate::ibex_carrier::AndroidIbexWorker::from_worker(worker))
    }

    pub fn mark_first_pixel(&self, now_ms: u64) -> Result<(), String> {
        self.call(|tx| Command::MarkFirstPixel(now_ms, tx))?
    }

    pub fn mark_healthy(&self, now_ms: u64) -> Result<(), String> {
        self.call(|tx| Command::MarkHealthy(now_ms, tx))?
    }

    pub fn mark_abnormal_exit(&self, now_ms: u64) -> Result<(), String> {
        self.call(|tx| Command::MarkAbnormalExit(now_ms, tx))?
    }

    pub fn mark_clean_exit(&self) -> Result<(), String> {
        self.call(Command::MarkCleanExit)?
    }

    /// Writes the session's crash marker from any thread without waiting on the worker.
    pub fn mark_crash_marker(&self, now_ms: u64) -> bool {
        self.marker.mark(now_ms)
    }

    /// A clone of the session's crash-marker slot for a fault handler; it stays valid after
    /// this host is dropped.
    pub fn crash_marker_slot(&self) -> CrashMarkerSlot {
        self.marker.clone()
    }

    pub fn report_unhealthy(&self, reason: &str, now_ms: u64) -> Result<ActiveRelease, String> {
        self.call(|tx| Command::ReportUnhealthy(reason.to_string(), now_ms, tx))?
    }

    pub fn suspend(&self) -> Result<(), String> {
        self.call(Command::Suspend)?
    }

    pub fn resume(&self) -> Result<(), String> {
        self.call(Command::Resume)?
    }

    pub fn abandon(&self) -> Result<(), String> {
        self.call(Command::Abandon)
    }

    pub fn stage_metadata_json(
        &self,
        metadata_json: &[u8],
        now_secs: u64,
    ) -> Result<String, String> {
        self.call(|tx| Command::StageMetadata(metadata_json.to_vec(), now_secs, tx))?
    }

    /// Streams one declared missing blob from a downloaded file, verifying its signed length
    /// and SHA-256 as it reads; the caller deletes the file afterwards.
    pub fn stage_blob_file(
        &self,
        sequence: u64,
        manifest_sha256_hex: &str,
        digest_hex: &str,
        path: PathBuf,
    ) -> Result<(), String> {
        let manifest_sha256 = decode_hex(manifest_sha256_hex)
            .ok_or_else(|| "invalid manifest_sha256 hex".to_string())?;
        let digest = decode_hex(digest_hex).ok_or_else(|| "invalid blob digest hex".to_string())?;
        let id = ReleaseId {
            sequence,
            manifest_sha256,
        };
        self.call(|tx| Command::StageBlobFile(id, digest, path, tx))?
    }

    /// Activates against the host clock, read on the worker after verification.
    pub fn activate(&self, sequence: u64, manifest_sha256_hex: &str) -> Result<(), String> {
        self.activate_with_clock(sequence, manifest_sha256_hex, host_clock)
    }

    /// [`Self::activate`] against `now`, which activation calls once, on the worker, after it
    /// has verified the candidate and its recovery.
    pub fn activate_with_clock(
        &self,
        sequence: u64,
        manifest_sha256_hex: &str,
        now: impl FnOnce() -> Option<u64> + Send + 'static,
    ) -> Result<(), String> {
        let manifest_sha256 = decode_hex(manifest_sha256_hex)
            .ok_or_else(|| "invalid manifest_sha256 hex".to_string())?;
        let id = ReleaseId {
            sequence,
            manifest_sha256,
        };
        self.call(|tx| Command::Activate(id, Box::new(now), tx))?
    }

    pub fn apply_update_json(
        &self,
        bundle_json: &[u8],
        now_unix_secs: u64,
    ) -> Result<ReleaseId, String> {
        self.apply_update_json_with_clock(bundle_json, now_unix_secs, host_clock)
    }

    /// [`Self::apply_update_json`] activating against `now`, which activation calls once, on
    /// the worker, after it has verified the candidate and its recovery.
    pub fn apply_update_json_with_clock(
        &self,
        bundle_json: &[u8],
        now_unix_secs: u64,
        now: impl FnOnce() -> Option<u64> + Send + 'static,
    ) -> Result<ReleaseId, String> {
        let bundle = bundle_json.to_vec();
        self.call(|tx| Command::ApplyUpdate(bundle, now_unix_secs, Box::new(now), tx))?
    }
}

impl Drop for AndroidDeliveryHost {
    fn drop(&mut self) {
        let _ = self.tx.send(Command::Shutdown);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// The device's wall clock. Activation reads it after verifying the candidate and its
/// recovery, so metadata that expires while they are verified is refused.
fn host_clock() -> Option<u64> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .map(|time| time.as_secs())
        .filter(|&secs| secs > 0)
}

/// Runs one command on the worker; `false` ends the worker.
fn serve(session: &mut HostSession, cmd: Command) -> bool {
    let text = |error: exact_delivery::Error| error.to_string();
    match cmd {
        Command::Status(reply) => drop(reply.send(session.status_json())),
        Command::ActiveRelease(reply) => drop(reply.send(session.active_release())),
        Command::BootId(reply) => drop(reply.send(session.boot_id())),
        Command::OpenAsset(name, reply) => {
            drop(reply.send(session.open_asset(&name).map_err(text)));
        }
        Command::OpenAssets(names, reply) => {
            let opened = names
                .iter()
                .map(|name| session.open_asset(name).map_err(text))
                .collect::<Result<Vec<_>, _>>();
            drop(reply.send(opened));
        }
        Command::MarkFirstPixel(now_ms, reply) => {
            drop(reply.send(session.mark_first_pixel(now_ms).map_err(text)));
        }
        Command::MarkHealthy(now_ms, reply) => {
            drop(reply.send(session.mark_healthy(now_ms).map_err(text)));
        }
        Command::MarkAbnormalExit(now_ms, reply) => {
            drop(reply.send(session.mark_abnormal_exit(now_ms).map_err(text)));
        }
        Command::MarkCleanExit(reply) => drop(reply.send(session.mark_clean_exit().map_err(text))),
        Command::ReportUnhealthy(reason, now_ms, reply) => {
            drop(reply.send(session.report_unhealthy(&reason, now_ms).map_err(text)));
        }
        Command::Suspend(reply) => drop(reply.send(session.suspend().map_err(text))),
        Command::Resume(reply) => drop(reply.send(session.resume().map_err(text))),
        Command::Abandon(reply) => {
            session.abandon();
            let _ = reply.send(());
        }
        Command::StageMetadata(bytes, now_secs, reply) => {
            let staged = session.stage_metadata_reply_json(&bytes, now_secs);
            drop(reply.send(staged.map_err(text)));
        }
        Command::StageBlobFile(id, digest, path, reply) => {
            let staged = File::open(&path)
                .map_err(|e| format!("open downloaded blob {}: {e}", path.display()))
                .and_then(|file| {
                    let reader = BufReader::with_capacity(64 * 1024, file);
                    session.stage_blob_reader(id, digest, reader).map_err(text)
                });
            drop(reply.send(staged));
        }
        Command::Activate(id, now, reply) => {
            let activated = session.activate(id, now);
            drop(reply.send(activated.map_err(text)));
        }
        Command::ApplyUpdate(bytes, now_secs, now, reply) => {
            let applied = session.stage_and_activate_json(&bytes, now_secs, now);
            drop(reply.send(applied.map_err(text)));
        }
        Command::WorkerThreadId(reply) => drop(reply.send(thread::current().id())),
        Command::Shutdown => return false,
    }
    true
}
