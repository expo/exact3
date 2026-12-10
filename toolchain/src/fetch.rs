use crate::{hex, http, io, local, refuse, release, Result, LIMIT};
use release::{blob_path, observe, HEAD_FILE, HEAD_LIMIT, RECORD_LIMIT};
use rustix::fs::CWD;
use std::{
    fs::File,
    path::{Path, PathBuf},
    sync::{mpsc, Arc},
    thread,
    time::{Duration, Instant},
};

pub(crate) enum Origin<'a> {
    Directory(Directory),
    Url(Download<'a>),
}

/// Production builds allow HTTPS with platform roots (macOS `SSL_CERT_FILE`
/// replaces the Keychain store for that run; `SSL_CERT_DIR` is Linux-only).
/// Debug builds may also enable literal loopback HTTP and a test CA bundle.
#[derive(Clone, Copy, Debug)]
struct TransportPolicy {
    allow_loopback_http: bool,
    allow_dev_ca_bundle: bool,
}

impl TransportPolicy {
    fn current() -> Self {
        Self {
            allow_loopback_http: cfg!(debug_assertions),
            allow_dev_ca_bundle: cfg!(debug_assertions),
        }
    }

    fn dev_ca_bundle(self) -> Option<PathBuf> {
        if !self.allow_dev_ca_bundle {
            return None;
        }
        std::env::var_os("EXACT_TOOLCHAIN_CA_BUNDLE")
            .or_else(|| std::env::var_os("CURL_CA_BUNDLE"))
            .map(PathBuf::from)
    }
}

impl<'a> Origin<'a> {
    pub(crate) fn open(
        path: &'a Path,
        directory_code: &'static str,
        deadline: Deadline,
        airgapped: bool,
    ) -> Result<Self> {
        if let Some(url) = path.to_str().filter(|url| local::located(url)) {
            return Download::new(url, deadline, TransportPolicy::current()).map(Self::Url);
        }
        local::require_origin(path, airgapped)?;
        let path = path.to_owned();
        let root = deadline.run("origin directory", move || {
            local::directory(CWD, &path).map_err(|error| refuse(directory_code, error.reason))
        })?;
        Ok(Self::Directory(Directory {
            root: Arc::new(root),
            deadline,
        }))
    }

    pub(crate) fn head(&self) -> Result<Vec<u8>> {
        let path = Path::new(HEAD_FILE);
        let unavailable = "toolchain.offline";
        match self {
            Self::Directory(directory) => directory.read(HEAD_FILE, move |root| {
                release::read_at(root, path, HEAD_LIMIT, "head", unavailable)
            }),
            Self::Url(url) => url.get(
                path,
                HEAD_LIMIT,
                "head",
                unavailable,
                "toolchain.head-invalid",
            ),
        }
    }

    /// Reads an optional trust metadata file under `trust/` (LLP 1193 D1 bridge).
    /// Returns `Ok(None)` ONLY on confirmed absence (local `ENOENT` or HTTP `404`);
    /// permission errors, HTTP 403/500, redirects, timeouts, and I/O errors fail closed.
    pub(crate) fn optional_trust(&self, relative: &str, limit: u64) -> Result<Option<Vec<u8>>> {
        let rel = PathBuf::from("trust").join(relative);
        match self {
            Self::Directory(directory) => {
                let label = rel.to_string_lossy().into_owned();
                let root = directory.root.clone();
                directory.deadline.run(&label, move || {
                    local::read_confined_optional(&root, &rel, limit, "toolchain.trust-invalid")
                })
            }
            Self::Url(url) => url.get_optional(
                &rel,
                limit,
                "trust",
                "toolchain.trust-unavailable",
                "toolchain.trust-invalid",
            ),
        }
    }

    /// Reads an immutable hash-addressed catalog history page `catalog/<sha256>.txt`
    /// (LLP 1242 D5). Returns `Ok(None)` only on confirmed absence.
    pub(crate) fn optional_catalog_page(
        &self,
        sha256: &str,
        limit: u64,
    ) -> Result<Option<Vec<u8>>> {
        if !hex(sha256, 64) {
            return Err(refuse(
                "toolchain.trust-invalid",
                "catalog page digest must be 64 lowercase hex digits",
            ));
        }
        let rel = PathBuf::from("catalog").join(format!("{sha256}.txt"));
        match self {
            Self::Directory(directory) => {
                let label = rel.to_string_lossy().into_owned();
                let root = directory.root.clone();
                directory.deadline.run(&label, move || {
                    local::read_confined_optional(&root, &rel, limit, "toolchain.trust-invalid")
                })
            }
            Self::Url(url) => url.get_optional(
                &rel,
                limit,
                "catalog",
                "toolchain.trust-unavailable",
                "toolchain.trust-invalid",
            ),
        }
    }

    pub(crate) fn record(&self, path: &Path) -> Result<Vec<u8>> {
        match self {
            Self::Directory(directory) => {
                let object = format!("commits/{}", path.display());
                let path = path.to_owned();
                directory.read(&object, move |root| release::read_record(root, &path))
            }
            Self::Url(url) => url.get(
                &Path::new("commits").join(path),
                RECORD_LIMIT,
                "record",
                "toolchain.record-invalid",
                "toolchain.record-invalid",
            ),
        }
    }

    pub(crate) fn archive(&self, hash: &str, size: Option<u64>) -> Result<Vec<u8>> {
        if !hex(hash, 64) {
            return Err(refuse(
                "toolchain.hash-mismatch",
                "expected a lowercase SHA-256 hash",
            ));
        }
        let path = blob_path(hash);
        match self {
            Self::Directory(directory) => {
                let hash = hash.to_owned();
                directory.read(&path.to_string_lossy(), move |root| {
                    release::read_blob(root, &hash, size)
                })
            }
            Self::Url(url) => {
                let bounds = if size.is_some() {
                    "toolchain.archive-size"
                } else {
                    "toolchain.archive-truncated"
                };
                let bytes = url.get(
                    &path,
                    size.unwrap_or(LIMIT),
                    "archive",
                    "toolchain.archive-unavailable",
                    bounds,
                )?;
                if size.is_some_and(|size| size != bytes.len() as u64) {
                    return Err(refuse(bounds, "restore the archive with its recorded size"));
                }
                Ok(bytes)
            }
        }
    }
}

pub(crate) struct Directory {
    root: Arc<File>,
    deadline: Deadline,
}

impl Directory {
    fn read(
        &self,
        object: &str,
        read: impl FnOnce(&File) -> Result<Vec<u8>> + Send + 'static,
    ) -> Result<Vec<u8>> {
        let root = self.root.clone();
        self.deadline.run(object, move || read(&root))
    }
}

pub(crate) struct Download<'a> {
    base: &'a str,
    deadline: Deadline,
    policy: TransportPolicy,
}

const MAX_TIME_MS: u64 = 60_000;

#[derive(Clone, Copy)]
pub(crate) struct Deadline(pub(crate) Instant);

impl Deadline {
    pub(crate) fn new() -> Result<Self> {
        let timeout = std::env::var_os("EXACT_TOOLCHAIN_FETCH_TIMEOUT_MS");
        let millis = match timeout {
            None => MAX_TIME_MS,
            Some(value) => value
                .to_str()
                .and_then(|v| v.parse().ok())
                .filter(|n| (1..=MAX_TIME_MS).contains(n))
                .ok_or_else(|| {
                    refuse(
                        "toolchain.origin-timeout-config",
                        "set EXACT_TOOLCHAIN_FETCH_TIMEOUT_MS to 1 through 60000, or unset it",
                    )
                })?,
        };
        Ok(Self(Instant::now() + Duration::from_millis(millis)))
    }

    fn expired(object: &str) -> crate::Refusal {
        refuse("toolchain.origin-timeout", format!(
            "{object}: retry with an origin that can serve the requested object within the fetch deadline"
        ))
    }

    pub(crate) fn remaining(self, object: &str) -> Result<Duration> {
        self.0
            .checked_duration_since(Instant::now())
            .ok_or_else(|| Self::expired(object))
    }

    // A filesystem syscall can wait even on a regular file opened with O_NONBLOCK.
    // A timed-out reader owns only read handles and can finish without the operation.
    pub(crate) fn run<T: Send + 'static>(
        self,
        object: &str,
        read: impl FnOnce() -> Result<T> + Send + 'static,
    ) -> Result<T> {
        self.remaining(object)?;
        let (send, receive) = mpsc::sync_channel(1);
        thread::Builder::new()
            .spawn(move || {
                let _ = send.send(read());
            })
            .map_err(|e| io(format!("{object}: no reader ({e}); retry")))?;
        let read = receive
            .recv_timeout(self.remaining(object)?)
            .map_err(|error| match error {
                mpsc::RecvTimeoutError::Timeout => Self::expired(object),
                mpsc::RecvTimeoutError::Disconnected => io(format!(
                    "{object}: the reader stopped without a result; retry"
                )),
            })?;
        self.remaining(object)?;
        read
    }
}

impl<'a> Download<'a> {
    fn new(base: &'a str, deadline: Deadline, policy: TransportPolicy) -> Result<Self> {
        http::validate_origin_url(base, policy.allow_loopback_http)?;
        Ok(Self {
            base: base.trim_end_matches('/'),
            deadline,
            policy,
        })
    }

    fn get(
        &self,
        path: &Path,
        limit: u64,
        kind: &str,
        unavailable: &'static str,
        bounds: &'static str,
    ) -> Result<Vec<u8>> {
        let object = path.to_string_lossy().into_owned();
        let left = self.deadline.remaining(&object)?;
        let url = format!("{}/{}", self.base, path.display());
        let dev_ca = self.policy.dev_ca_bundle();
        // Run HTTP directly with `ureq`'s global + connect + recv timeouts so a
        // deadline closes the socket; a CA bundle is read under the same deadline.
        let bytes = http::get_bounded(
            &url,
            &object,
            limit,
            left,
            unavailable,
            bounds,
            self.policy.allow_loopback_http,
            dev_ca.as_deref(),
        )?;
        self.deadline.remaining(&object)?;
        observe("read", kind, bytes.len());
        Ok(bytes)
    }

    fn get_optional(
        &self,
        path: &Path,
        limit: u64,
        kind: &str,
        unavailable: &'static str,
        bounds: &'static str,
    ) -> Result<Option<Vec<u8>>> {
        let object = path.to_string_lossy().into_owned();
        let left = self.deadline.remaining(&object)?;
        let url = format!("{}/{}", self.base, path.display());
        let dev_ca = self.policy.dev_ca_bundle();
        let maybe = http::get_bounded_optional(
            &url,
            &object,
            limit,
            left,
            unavailable,
            bounds,
            self.policy.allow_loopback_http,
            dev_ca.as_deref(),
        )?;
        self.deadline.remaining(&object)?;
        if let Some(bytes) = &maybe {
            observe("read", kind, bytes.len());
        }
        Ok(maybe)
    }
}
