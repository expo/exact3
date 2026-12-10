//! The design server's retention build: the pipeline as any build runs it, stopped once the
//! design's retention and synthetic tokens are known (`contract_lower::StopMode::RetentionOnly`),
//! and, on a build whose Contract the design cannot have moved, the types and expansion of the
//! last one kept ([`Kept`]) in place of checking them again.

use crate::cx::CompileCx;
use contract_lower::{LowerCapture, StopMode};
use contract_syntax::{Expanded, File};
use contract_types::{strings::Strings, Types};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// What a build's types and expansion are computed from, and them: the
/// loaded program with what the loader reads of the designs cleared, its
/// strings, whether it was checked mapped.
#[derive(Clone)]
pub struct Kept {
    file: File,
    strings: Option<Arc<Strings>>,
    mapped: bool,
    types: Types,
    expanded: Expanded,
    scan: Option<contract_lower::DesignScan>,
}

/// What [`retention_build`] found.
pub struct Retained {
    /// The plan's retention (D7): none when the build stopped before its
    /// design.
    pub retention: Option<exact_forma::Retention>,
    /// The app's synthetic tokens (D3), each its expression and whether a
    /// colour row writes it.
    pub candidates: Vec<(String, bool)>,
    /// This build's types and expansion, for the next.
    pub kept: Option<Kept>,
    /// Whether `kept` was reused, not checked again.
    pub reused: bool,
    /// Under `EXACT_FORMA_RETENTION_VERIFY` (a test's): the reused types
    /// or expansion were not what checking again gives, and the fresh ones
    /// were used.
    pub stale: bool,
    /// The style rows whose values are literal, which the design server's
    /// write check judges again (`contract_lower::rows`).
    pub rows: Vec<contract_lower::rows::Row>,
    /// Each source's path, by source id: where a row is.
    pub paths: Vec<PathBuf>,
    /// What those rows leave to the build.
    pub left: contract_lower::rows::Left,
}

/// How far [`check_path_reusing`] lowers a proposed design.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Stop {
    /// Before the view's first element: the refusals that precede every
    /// element's, the surfaces' arguments not checked.
    View,
    /// The whole build, to its first refusal.
    Refusal,
}

/// Per-build retention state carried explicitly on [`CompileCx`] (`LLP 1243.003` D1, `P12`).
pub(crate) struct RetentionState {
    pub(crate) offered: Option<Kept>,
    pub(crate) keep: bool,
    pub(crate) kept: Option<Kept>,
    pub(crate) reused: bool,
    pub(crate) stale: bool,
    pub(crate) paths: Vec<PathBuf>,
    pub(crate) stop: StopMode,
    pub(crate) offered_scan: Option<contract_lower::DesignScan>,
    pub(crate) capture: LowerCapture,
}

impl RetentionState {
    pub(crate) fn new(offered: Option<Kept>, stop: StopMode) -> Self {
        Self {
            offered,
            keep: true,
            kept: None,
            reused: false,
            stale: false,
            paths: Vec::new(),
            stop,
            offered_scan: None,
            capture: LowerCapture::default(),
        }
    }

    pub(crate) fn reuse(
        &mut self,
        file: &File,
        strings: &Option<Arc<Strings>>,
        mapped: bool,
    ) -> Option<(Types, Expanded)> {
        let offered = self.offered.take()?;
        // A design that doesn't parse is a doubt, whatever the loader made of
        // it: checked again (condition (c)).
        let parses = file
            .design
            .iter()
            .chain(&file.package_designs)
            .all(|d| exact_forma::parse(&d.text).is_ok());
        let same = parses
            && offered.mapped == mapped
            && offered.strings == *strings
            && offered.file == cleared(file);
        if !same {
            // Declined, it stays offered: a write check keeps it.
            self.offered = Some(offered);
            return None;
        }
        self.reused = true;
        self.offered_scan = offered.scan;
        Some((offered.types, offered.expanded))
    }

    pub(crate) fn keep(
        &mut self,
        file: &File,
        strings: &Option<Arc<Strings>>,
        mapped: bool,
        checked: contract_types::Checked<'_>,
    ) {
        if self.keep {
            self.kept = Some(Kept {
                file: cleared(file),
                strings: strings.clone(),
                mapped,
                types: checked.types,
                expanded: checked.expanded,
                scan: self.capture.design_scan.take(),
            });
        }
    }

    pub(crate) fn verify(
        &mut self,
        fresh: (&Types, &Expanded),
        reused: (&Types, &Expanded),
    ) -> bool {
        let same = format!("{:?}", fresh.0) == format!("{:?}", reused.0) && fresh.1 == reused.1;
        if !same {
            self.stale = true;
            self.offered_scan = None;
        }
        same
    }

    pub(crate) fn refused_fresh(&mut self) {
        self.stale = true;
    }

    pub(crate) fn keep_paths(&mut self, paths: &[PathBuf]) {
        if self.keep {
            self.paths = paths.to_vec();
        }
    }
}

/// `file` as types and expansion read it: the designs, which only lowering
/// reads, cleared (what the loader derives from them into the views, a
/// motion token's value, stays and is compared).
fn cleared(file: &File) -> File {
    File {
        design: None,
        package_designs: Vec::new(),
        ..file.clone()
    }
}

/// Build the app at `path` as far as its design's retention, reusing
/// `offered`'s types and expansion where the loaded program, its strings
/// and how it is checked are what they were computed from; else checking
/// them as any build does.
pub fn retention_build(path: &Path, offered: Option<Kept>) -> Retained {
    let mut cx = CompileCx::empty();
    retention_build_in(&mut cx, path, offered)
}

pub(crate) fn retention_build_in(
    cx: &mut CompileCx<'_>,
    path: &Path,
    offered: Option<Kept>,
) -> Retained {
    let prev = cx
        .retention
        .replace(RetentionState::new(offered, StopMode::RetentionOnly));
    let _ = crate::compile_path_all_in(cx, path, false);
    let state = cx.retention.take().expect("retention state set for build");
    cx.retention = prev;
    Retained {
        retention: state.capture.retention,
        candidates: state.capture.synthetic_candidates,
        kept: state.kept,
        reused: state.reused,
        stale: state.stale,
        rows: state.capture.rows,
        paths: state.paths,
        left: state.capture.left,
    }
}

/// What [`check_path_reusing`] found.
pub struct Check {
    /// The build's first refusal, as far as it lowered.
    pub first: Option<crate::CompileError>,
    /// Whether the sources loaded to the program `kept` held (a design's
    /// motion tokens are written into it), whose work was reused.
    pub reused: bool,
}

/// The first refusal of the build of `path`, lowered as far as `stop`
/// says, reusing `kept`'s types, expansion and design scan where the
/// sources load to the program they were computed from (a design that
/// writes other motion values into it is checked again). `kept` is left
/// holding that program's work.
pub fn check_path_reusing(path: &Path, kept: &mut Option<Kept>, stop: Stop) -> Check {
    let mut cx = CompileCx::empty();
    check_path_reusing_in(&mut cx, path, kept, stop)
}

pub(crate) fn check_path_reusing_in(
    cx: &mut CompileCx<'_>,
    path: &Path,
    kept: &mut Option<Kept>,
    stop: Stop,
) -> Check {
    let stop_mode = match stop {
        Stop::View => StopMode::BeforeView,
        Stop::Refusal => StopMode::FirstRefusal,
    };
    let prev = cx
        .retention
        .replace(RetentionState::new(kept.take(), stop_mode));
    let result = (|| {
        let src = crate::read_source_in(cx, path).map_err(|e| vec![e])?;
        let surfaces = stop == Stop::Refusal;
        crate::compile_path_checked_in(
            cx,
            path,
            &src,
            false,
            surfaces,
            contract_lower::Profile::Web,
        )
    })();
    let state = cx.retention.take().expect("retention state set for check");
    cx.retention = prev;
    *kept = match state.reused {
        true => state.kept,
        false => state.offered,
    };
    Check {
        first: result.err().and_then(|all| all.into_iter().next()),
        reused: state.reused,
    }
}

/// Whether reused types and expansion are to be checked against fresh ones
/// (`EXACT_FORMA_RETENTION_VERIFY`, enabled by tests), so that a pass that comes to
/// read the design fails a test instead of going stale.
pub(crate) fn verifying() -> bool {
    std::env::var_os("EXACT_FORMA_RETENTION_VERIFY").is_some()
}
