//! Scoped in-memory Contract/Forma overlays and session cache hooks for `sources.rs`.

use contract_syntax::File;
use std::path::{Path, PathBuf};
use std::sync::Arc;

struct DesignOverlay {
    text: Option<(PathBuf, String)>,
    verification_entry: Option<PathBuf>,
    cache: Option<crate::cache::SessionCache>,
}

std::thread_local! {
    /// The staged design, compile context, and active session cache for the current edit.
    static DESIGN_TEXT: std::cell::RefCell<DesignOverlay> = const {
        std::cell::RefCell::new(DesignOverlay {
            text: None,
            verification_entry: None,
            cache: None,
        })
    };
}

/// Temporarily bind `cache` onto the current compile invocation and return it afterward.
pub(crate) fn with_session_cache<R>(
    cache: crate::cache::SessionCache,
    run: impl FnOnce() -> R,
) -> (R, crate::cache::SessionCache) {
    struct Restore(Option<crate::cache::SessionCache>);
    impl Drop for Restore {
        fn drop(&mut self) {
            DESIGN_TEXT.with(|o| o.borrow_mut().cache = self.0.take());
        }
    }
    let prev = DESIGN_TEXT.with(|o| o.borrow_mut().cache.replace(cache));
    let mut restore = Restore(prev);
    let result = run();
    let returned = DESIGN_TEXT
        .with(|o| o.borrow_mut().cache.take())
        .unwrap_or_default();
    let prev_back = restore.0.take();
    DESIGN_TEXT.with(|o| o.borrow_mut().cache = prev_back);
    std::mem::forget(restore);
    (result, returned)
}

pub(crate) fn try_parse_cached(
    path: &Path,
    src: &str,
    source_id: u32,
) -> Option<Result<(File, Arc<contract_syntax::scope::FileRefSummary>), contract_syntax::Partial>> {
    DESIGN_TEXT.with(|o| {
        let mut guard = o.borrow_mut();
        let cache = guard.cache.as_mut()?;
        Some(cache.parse_unit(&path.to_path_buf(), src, source_id))
    })
}

pub(crate) fn intern_cached_data_bytes(
    canonical_path: &Path,
    bytes: Vec<u8>,
) -> Result<Arc<str>, std::string::FromUtf8Error> {
    let cached = DESIGN_TEXT.with(|o| {
        let mut guard = o.borrow_mut();
        let cache = guard.cache.as_mut()?;
        Some(cache.intern_data_bytes(&canonical_path.to_path_buf(), bytes.clone()))
    });
    match cached {
        Some(res) => res,
        None => String::from_utf8(bytes).map(Arc::from),
    }
}

pub(crate) fn with_verification_edit<R>(app: &Path, run: impl FnOnce() -> R) -> R {
    struct Restore(Option<PathBuf>);
    impl Drop for Restore {
        fn drop(&mut self) {
            DESIGN_TEXT.with(|overlay| overlay.borrow_mut().verification_entry = self.0.take());
        }
    }
    let previous = DESIGN_TEXT.with(|overlay| {
        overlay
            .borrow_mut()
            .verification_entry
            .replace(app.to_owned())
    });
    let _restore = Restore(previous);
    run()
}

/// Run `run` as its caller's compile, outside any verification edit.
pub(crate) fn outside_verification_edit<R>(run: impl FnOnce() -> R) -> R {
    struct Restore(Option<PathBuf>);
    impl Drop for Restore {
        fn drop(&mut self) {
            DESIGN_TEXT.with(|overlay| overlay.borrow_mut().verification_entry = self.0.take());
        }
    }
    let _restore =
        Restore(DESIGN_TEXT.with(|overlay| overlay.borrow_mut().verification_entry.take()));
    run()
}

pub(crate) fn is_verification_edit(app: &Path) -> bool {
    DESIGN_TEXT.with(|overlay| overlay.borrow().verification_entry.as_deref() == Some(app))
}

std::thread_local! {
    /// The design server's planned `.contract` texts (LLP 1121 stage 8 D),
    /// compiled in place of the files' while [`with_contract_texts`] runs.
    static CONTRACT_TEXT: std::cell::RefCell<Vec<(PathBuf, String)>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

pub(super) fn held_contract_text(key: &Path) -> Option<String> {
    CONTRACT_TEXT.with(|t| {
        t.borrow()
            .iter()
            .find(|(p, _)| p == key)
            .map(|(_, s)| s.clone())
    })
}

/// Run `f` with each `(path, text)` read as that Contract source, written
/// to no file: a write the server checks before it commits.
pub fn with_contract_texts<R>(texts: Vec<(PathBuf, String)>, f: impl FnOnce() -> R) -> R {
    struct Restore(Vec<(PathBuf, String)>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let before = std::mem::take(&mut self.0);
            CONTRACT_TEXT.with(|t| *t.borrow_mut() = before);
        }
    }
    let keyed = texts
        .into_iter()
        .map(|(p, t)| (p.canonicalize().unwrap_or(p), t))
        .collect();
    let _restore = Restore(CONTRACT_TEXT.with(|t| t.replace(keyed)));
    f()
}

/// The text the server planned for Contract source `path`, if any.
pub(crate) fn contract_text(path: &Path) -> Option<String> {
    let key = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    held_contract_text(&key)
}

/// Run `f` with `text` read as the design at `path`, written to no file: a scrub's preview,
/// which the dev loop compiles and never publishes.
pub fn with_design_text<R>(path: &Path, text: String, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<(PathBuf, String)>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let before = self.0.take();
            DESIGN_TEXT.with(|t| t.borrow_mut().text = before);
        }
    }
    let key = design_key(path);
    let _restore = Restore(DESIGN_TEXT.with(|t| t.borrow_mut().text.replace((key, text))));
    f()
}

pub(super) fn design_key(path: &Path) -> PathBuf {
    path.canonicalize().unwrap_or_else(|_| {
        path.parent()
            .zip(path.file_name())
            .and_then(|(dir, name)| dir.canonicalize().ok().map(|dir| dir.join(name)))
            .unwrap_or_else(|| path.to_owned())
    })
}

pub(crate) fn has_design_overlay(path: &Path) -> bool {
    let key = design_key(path);
    DESIGN_TEXT.with(|texts| texts.borrow().text.as_ref().is_some_and(|(p, _)| *p == key))
}

pub(crate) fn design_text(path: &Path) -> Option<String> {
    let key = design_key(path);
    DESIGN_TEXT.with(|texts| {
        let texts = texts.borrow();
        let (held, text) = texts.text.as_ref()?;
        (*held == key).then(|| text.clone())
    })
}

pub(crate) fn advance_design_text(path: &Path, text: String) {
    let key = design_key(path);
    DESIGN_TEXT.with(|current| {
        let mut current = current.borrow_mut();
        let (_, previous) = current
            .text
            .as_mut()
            .filter(|(path, _)| *path == key)
            .expect("replay holds the current design text");
        *previous = text;
    });
}
