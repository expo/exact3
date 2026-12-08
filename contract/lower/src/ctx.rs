//! Session-owned compilation context for `contract_lower` (`P12`: zero `thread_local!`).
//!
//! All per-compile mutable design, theme, icon, package-view, and retention state
//! lives on [`LowerCtx`] and is threaded explicitly through lowering and diagnostics.

use contract_syntax::Span;
use exact_forma as forma;
use std::collections::BTreeMap;

/// Per-compile mutable lowering context (`P12`).
#[derive(Default)]
pub struct LowerCtx {
    /// Design sources noted for `var()` checking during style lowering.
    pub(crate) var_design: Option<crate::var_tokens::Noted>,
    /// Literal rows named by the lowered design.
    pub(crate) rows: Vec<crate::theme::rows::Row>,
    /// Uses left to the build by the row map.
    pub(crate) left: crate::theme::rows::Left,
    /// Stop lowering once retention and synthetic candidates are computed.
    pub retention_only: bool,
    /// Stop lowering after the first refusal.
    pub first_refusal: bool,
    /// Stop lowering before the view's first element.
    pub before_view: bool,
    /// Reusable design-scan state scoped to one build.
    pub(crate) scanning: crate::theme::retained::Scanning,
    /// Package design source ids by band from the active merge.
    pub(crate) package_sources: Vec<u32>,
    /// Token names declared by the active design (base scale shadowing).
    pub(crate) scale_declared: Vec<String>,
    /// Lowest white contrast on `AccentColor` in the active design.
    pub(crate) accent_ink: Option<(f64, bool)>,
    /// Package views declared for this build, by tag.
    pub declared_views: BTreeMap<String, crate::DeclaredView>,
    /// Roles overridden by the active design.
    pub(crate) roles: Vec<(String, Span)>,
    /// Design axes and their values.
    pub(crate) axes: Vec<(String, Vec<String>)>,
    /// Synthetic token candidates computed during design folding.
    pub(crate) candidates: Vec<(String, bool)>,
    /// Length/number/etc. measure tokens and their values across tuples.
    pub(crate) measures: Vec<(String, forma::Kind, Vec<String>)>,
    /// View retention and native-param roots computed for the design server.
    pub(crate) retention: Option<forma::Retention>,
    /// Duration and easing motion tokens.
    pub(crate) motion: Vec<(String, String)>,
    /// Validated component params as tokens.
    pub(crate) params: Vec<crate::params::ParamToken>,
    /// Every component param (including bad kinds) for error display.
    pub(crate) shown: Vec<crate::params::ParamToken>,
    /// Resolved icons and shipped targets.
    pub(crate) icons: (Vec<crate::icons::Resolved>, Vec<crate::icons::Target>),
    /// Used icon names and whether any `symbol:` source was computed.
    pub(crate) icons_used: (Vec<String>, bool),
    /// Declared icon names refused during design validation.
    pub(crate) icons_refused: Vec<String>,
}

impl LowerCtx {
    /// Enable design-scan caching for this compile context.
    pub fn enable_design_scan(&mut self, offered: Option<crate::DesignScan>) {
        self.scanning.keep = true;
        self.scanning.scan = offered;
    }

    /// Replace whether design-scan caching is active, returning the prior setting.
    pub fn set_design_scan_keep(&mut self, keep: bool) -> bool {
        std::mem::replace(&mut self.scanning.keep, keep)
    }

    /// Offer a validated design scan for reuse.
    pub fn offer_design_scan(&mut self, scan: Option<crate::DesignScan>) {
        self.scanning.scan = scan;
    }

    /// Take the design scan produced or reused by this build.
    pub fn take_design_scan(&mut self) -> Option<crate::DesignScan> {
        self.scanning.scan.take()
    }

    /// Take the synthetic token candidates recorded by this build.
    pub fn take_synthetic_candidates(&mut self) -> Vec<(String, bool)> {
        std::mem::take(&mut self.candidates)
    }

    /// Take the retention roots recorded by this build.
    pub fn take_retention(&mut self) -> Option<forma::Retention> {
        self.retention.take()
    }

    /// Take the literal style rows recorded by this build.
    pub fn take_rows(&mut self) -> Vec<crate::theme::rows::Row> {
        std::mem::take(&mut self.rows)
    }

    /// Take the row-map remainder recorded by this build.
    pub fn take_left(&mut self) -> crate::theme::rows::Left {
        std::mem::take(&mut self.left)
    }
}
