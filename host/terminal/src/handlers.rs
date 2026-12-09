//! Call and HTTP handler traits for `host/terminal` (LLP 1211, LLP 1211.002, LLP 1211.003).

use crate::surface::{PresentAck, SurfaceGeometry, SurfaceStore, TerminalCapabilities};
use exact_core_engine::Capability;
use exact_engine_api::{Call, FailureKind, Reply, Ticket};
use exact_plan::{Plan, Value};

/// Synchronous or async host-backed app call handler wired to `CoreEngine::released_calls()`.
pub trait CallHandler {
    fn call(&mut self, source: &str, args: &[Value]) -> Result<Value, String>;

    /// Optional explicit hardware cursor cell `(col, row)` (e.g. modal editors).
    fn cursor_override(&self) -> Option<(usize, usize)> {
        None
    }

    /// Whether the handler requested clean host exit (e.g. `:q` / `:wq`).
    fn should_quit(&self) -> bool {
        false
    }

    /// Notify the handler when the terminal viewport size changes.
    fn on_resize(&mut self, _cols: usize, _rows: usize) {}

    /// Whether background work produced a new snapshot needing a synchronous `seq` bump.
    fn poll_changed(&mut self) -> bool {
        false
    }

    /// Optional live in-memory RGBA frame for an `<image src="...">` node.
    fn live_image(&mut self, _src: &str) -> Option<crate::image::Decoded> {
        None
    }

    /// Preferred interactive poll interval in milliseconds (default 50 ms).
    fn poll_interval_ms(&self) -> u64 {
        50
    }

    /// Optional hot-reloaded terminal plan ready to swap into the running host
    /// without losing `CallHandler` session state.
    fn take_hot_reload(&mut self) -> Option<Plan> {
        None
    }

    /// When `true`, `Host::settle` dispatches calls asynchronously via [`Self::dispatch_async`]
    /// and delivers completed replies via [`Self::drain_replies`] without blocking the TTY loop.
    fn is_async(&self) -> bool {
        false
    }

    /// Enqueue an async `Call<Capability>` for off-thread execution (used when `is_async()`).
    fn dispatch_async(&mut self, _call: Call<Capability>) {}

    /// Retire cancelled tickets reported by `CoreEngine::take_cancelled` or reload commit (P14).
    fn on_cancelled(&mut self, _tickets: &[Ticket]) {}

    /// Drain completed async `(Capability, Reply)` pairs ready to deliver to `CoreEngine`.
    fn drain_replies(&mut self) -> Vec<(Capability, Reply)> {
        Vec::new()
    }

    /// Drain requested source invalidations (`Some(vec![])` refreshes all non-runner sources).
    fn take_refresh_sources(&mut self) -> Option<Vec<String>> {
        None
    }

    /// Optional Unix self-pipe wake fd polled alongside stdin by `run_interactive`.
    #[cfg(unix)]
    fn wake_fd(&self) -> Option<std::os::fd::RawFd> {
        None
    }

    /// Drain pending wake bytes after `poll()` wakes on `wake_fd()`.
    fn clear_wake(&mut self) {}

    /// Whether async worker replies or source invalidations are currently pending.
    fn has_engine_work(&self) -> bool {
        false
    }

    /// Optional retained cell/pixel [`SurfaceStore`] (`LLP 1211.002`).
    fn surfaces(&self) -> Option<&SurfaceStore> {
        None
    }

    /// Notify the handler when terminal capabilities (`colors`, `graphics`, `cell_px`, `dark`) change.
    fn on_capabilities_changed(&mut self, _caps: TerminalCapabilities) {}

    /// Notify the handler when mounted surface inner rectangles or `mount_gen` change.
    fn on_surfaces_changed(&mut self, _changed: &[(String, SurfaceGeometry)]) {}

    /// Notify the handler after retained surface frames have been flushed to the terminal.
    fn on_surfaces_presented(&mut self, _acks: &[(String, PresentAck)]) {}
}

impl CallHandler for () {
    fn call(&mut self, source: &str, _args: &[Value]) -> Result<Value, String> {
        Err(format!("unhandled call `{source}`"))
    }
}

/// Optional HTTP handler wired to `CoreEngine::take_work()` so both fixture-backed tests
/// (`apps/notes/data/`) and live HTTP tools share one door.
pub trait HttpHandler {
    fn fetch(&mut self, method: &str, url: &str, body: Option<&str>) -> Reply;
}

impl HttpHandler for () {
    fn fetch(&mut self, _method: &str, url: &str, _body: Option<&str>) -> Reply {
        Reply::Failed {
            kind: FailureKind::Refused,
            message: format!("no HTTP executor configured for {url}"),
        }
    }
}

/// Map-backed fixture HTTP handler for deterministic headless tests and demos.
#[derive(Default, Clone)]
pub struct FixtureHttp {
    pub routes: Vec<(String, String, u16, String)>,
    pub requests: Vec<(String, String, Option<String>)>,
}

impl FixtureHttp {
    pub fn on(&mut self, method: &str, url: &str, status: u16, body: impl Into<String>) {
        self.routes.push((
            method.to_ascii_uppercase(),
            url.to_string(),
            status,
            body.into(),
        ));
    }
}

impl HttpHandler for FixtureHttp {
    fn fetch(&mut self, method: &str, url: &str, body: Option<&str>) -> Reply {
        self.requests.push((
            method.to_string(),
            url.to_string(),
            body.map(str::to_string),
        ));
        let m = method.to_ascii_uppercase();
        if let Some((_, _, status, resp)) = self
            .routes
            .iter()
            .rev()
            .find(|(rm, ru, _, _)| *rm == m && ru == url)
        {
            Reply::Response {
                status: *status,
                headers: vec![("content-type".into(), "application/json".into())],
                body: resp.as_bytes().to_vec(),
            }
        } else {
            Reply::Response {
                status: 404,
                headers: Vec::new(),
                body: format!("{{\"error\":\"no fixture for {m} {url}\"}}").into_bytes(),
            }
        }
    }
}
