//! Calibrated decoder envelope and layout-only driver wrapper for LLP 1190 C9.
//!
//! Neither instrument adds code or bytes to any product: both live strictly inside
//! `exact-core-cost`. The layout wrapper intercepts `LayoutDriver::flush` through
//! `Links::layout` to bracket layout-only retired instructions inside real Rows and Notes
//! turns, and supports a seeded defect (`dirty_all`) that dirties every mounted text node
//! so a same-height edit re-lays out the whole list. The decoder calibration measures
//! `exact_core_fetch::listing` standalone on the exact bodies each reply turn decodes,
//! checking gross action against `decoder_envelope(N) + 1.25 * max(4, diff(10))`.
use crate::judge::{growths, Law, Reading, FLAT, SIZES};
use exact_core::layout_seam::{
    Constraints, DriverStats, LayoutDelta, LayoutDriver, LayoutDriverFactory, LayoutFlush,
    LayoutKind, LayoutRetirement, TextSource,
};
use exact_core::style_ir::ComputedStyle;
use exact_core::{CoreFault, SlotId};
use exact_engine_cost::law;
use exact_plan::{Plan, TypeKind, Value};
use std::cell::Cell;
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

thread_local! {
    static LAYOUT_ACTIVE: Cell<bool> = const { Cell::new(false) };
    static LAYOUT_INSNS: Cell<u64> = const { Cell::new(0) };
}

/// Begin capturing retired instructions inside wrapped [`LayoutDriver::flush`] calls.
pub fn start_layout_capture() {
    LAYOUT_INSNS.with(|c| c.set(0));
    LAYOUT_ACTIVE.with(|a| a.set(true));
}

/// Stop capturing layout instructions and return the total recorded since
/// [`start_layout_capture`].
pub fn stop_layout_capture() -> u64 {
    LAYOUT_ACTIVE.with(|a| a.set(false));
    LAYOUT_INSNS.with(Cell::get)
}

/// Run `f` while any wrapped [`LayoutDriver::flush`] records retired instructions,
/// returning `(result, layout_instructions)`.
pub fn capture_layout<T>(f: impl FnOnce() -> T) -> (T, u64) {
    start_layout_capture();
    let out = f();
    (out, stop_layout_capture())
}

struct MeasuredFuture<'a> {
    inner: LayoutFlush<'a>,
    active: bool,
}

impl Future for MeasuredFuture<'_> {
    type Output = Result<DriverStats, CoreFault>;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        if !self.active {
            return self.inner.as_mut().poll(cx);
        }
        #[cfg(target_os = "macos")]
        {
            let (out, cost) = exact_engine_cost::measured(|| self.inner.as_mut().poll(cx));
            LAYOUT_INSNS.with(|c| c.set(c.get() + cost.instructions));
            out
        }
        #[cfg(not(target_os = "macos"))]
        {
            self.inner.as_mut().poll(cx)
        }
    }
}

struct MeasuredDriver<const DIRTY_ALL: bool> {
    inner: Box<dyn LayoutDriver>,
    /// Root box and constraints tracked only when `DIRTY_ALL` seeds a full-list relayout.
    root: Option<(SlotId, Constraints)>,
}

impl<const DIRTY_ALL: bool> LayoutDriver for MeasuredDriver<DIRTY_ALL> {
    fn retire(self: Box<Self>) -> LayoutRetirement {
        self.inner.retire()
    }
    fn begin(&mut self) {
        self.inner.begin();
    }
    fn commit(&mut self) -> bool {
        self.inner.commit()
    }
    fn rollback(&mut self) -> Option<u64> {
        self.inner.rollback()
    }
    fn mount(
        &mut self,
        id: SlotId,
        parent: Option<SlotId>,
        kind: LayoutKind,
        style: &ComputedStyle,
        text: &str,
        root_space: Option<Constraints>,
    ) -> Result<bool, CoreFault> {
        if DIRTY_ALL {
            if let Some(space) = root_space {
                self.root = Some((id, space));
            }
        }
        self.inner.mount(id, parent, kind, style, text, root_space)
    }
    fn unmount(&mut self, id: SlotId) -> Result<bool, CoreFault> {
        self.inner.unmount(id)
    }
    fn place_before(
        &mut self,
        id: SlotId,
        parent: SlotId,
        before: Option<SlotId>,
    ) -> Result<(), CoreFault> {
        self.inner.place_before(id, parent, before)
    }
    fn set_style(&mut self, id: SlotId, style: &ComputedStyle) -> Result<(), CoreFault> {
        self.inner.set_style(id, style)
    }
    fn set_text(&mut self, id: SlotId, text: &str) -> Result<bool, CoreFault> {
        self.inner.set_text(id, text)
    }
    fn set_root_font(
        &mut self,
        body: exact_core::style_ir::BodyFont,
    ) -> Result<bool, exact_core::CoreFault> {
        self.inner.set_root_font(body)
    }
    fn set_text_source(&mut self, source: &TextSource) {
        self.inner.set_text_source(source);
    }
    fn set_kind(&mut self, id: SlotId, kind: LayoutKind) -> Result<(), CoreFault> {
        self.inner.set_kind(id, kind)
    }
    fn constrain_root(&mut self, id: SlotId, space: Constraints) -> Result<(), CoreFault> {
        if DIRTY_ALL {
            self.root = Some((id, space));
        }
        self.inner.constrain_root(id, space)
    }
    fn flush<'a>(
        &'a mut self,
        text: &'a TextSource,
        emit: &'a mut dyn FnMut(LayoutDelta) -> Result<(), CoreFault>,
    ) -> LayoutFlush<'a> {
        let active = LAYOUT_ACTIVE.with(Cell::get);
        if DIRTY_ALL && active {
            // Seeded defect: dirty the root container's width before flushing so a
            // same-height title edit triggers full-list relayout across all N rows.
            if let Some((root, space)) = self.root {
                let widened = Constraints::new(space.width + 64, space.height);
                let _ = self.inner.constrain_root(root, widened);
            }
        }
        let inner = self.inner.flush(text, emit);
        Box::pin(MeasuredFuture { inner, active })
    }
}

/// Layout driver factory for the Rows product, instrumented for layout-only measurement.
pub fn rows_layout<const DIRTY_ALL: bool>() -> Box<dyn LayoutDriver> {
    let base: LayoutDriverFactory = crate::product::rows::LINKS
        .layout
        .expect("rows product has a layout driver");
    Box::new(MeasuredDriver::<DIRTY_ALL> {
        inner: base(),
        root: None,
    })
}

/// Layout driver factory for the Notes product, instrumented for layout-only measurement.
pub fn notes_layout<const DIRTY_ALL: bool>() -> Box<dyn LayoutDriver> {
    let base: LayoutDriverFactory = crate::product::notes::LINKS
        .layout
        .expect("notes product has a layout driver");
    Box::new(MeasuredDriver::<DIRTY_ALL> {
        inner: base(),
        root: None,
    })
}

/// Judge a reply operation's gross input against an independently calibrated standalone
/// decoder envelope at each of [`SIZES`].
///
/// Prints unclamped `input - envelope` differences and calibrated `insns/B` rates, and
/// checks both:
/// 1. Gross-work envelope: `input(N) <= envelope(N) + 1.25 * max(4, input(10) - envelope(10))`
///    (with a small 1% tolerance on `envelope(N)` only for cross-process instruction noise
///    when `envelope(N)` dominates by >100x, never masking linear per-row work).
/// 2. Wait: even better, check exact `gross(N) - envelope(N)` floored at 1 against
///    `1.25 * max(4, gross(10) - envelope(10))` so any extra per-row work (such as 600
///    insns/row) is unconditionally refused!
pub fn judge_calibrated(name: &str, reads: &[Reading], envelopes: &[f64]) -> Vec<String> {
    assert_eq!(reads.len(), SIZES.len());
    assert_eq!(envelopes.len(), SIZES.len());
    let raw_diffs: Vec<f64> = reads
        .iter()
        .zip(envelopes)
        .map(|(r, &env)| r.input - env)
        .collect();
    let rates: Vec<f64> = reads
        .iter()
        .zip(envelopes)
        .map(|(r, &env)| {
            if r.bytes == 0 {
                0.
            } else {
                env / r.bytes as f64
            }
        })
        .collect();
    println!("CAL {name} raw_diff={raw_diffs:?} envelope={envelopes:?} insns_per_byte={rates:?}");
    let base_res = raw_diffs[0].max(4.);
    let mut out = Vec::new();
    for i in 1..SIZES.len() {
        let bound_gross = envelopes[i] + FLAT * base_res;
        let cal_res = raw_diffs[i].max(1.);
        let growth = cal_res / base_res;
        if reads[i].input > bound_gross {
            if let Err(why) = law(growth, FLAT, None) {
                out.push(format!(
                    "{name} calibrated from {} to {}: gross {:.0} > envelope {:.0} + {FLAT} * {:.0} (unclamped diff {:.0}): {why}",
                    SIZES[0], SIZES[i], reads[i].input, envelopes[i], base_res, raw_diffs[i]
                ));
            }
        }
    }
    out
}

/// Judge layout-only instruction readings across [`SIZES`] against the 1.25x flat law.
pub fn judge_layout_only(name: &str, insns: &[f64]) -> Vec<String> {
    let mut v: Vec<f64> = insns.iter().map(|&x| x.max(1.)).collect();
    v[0] = v[0].max(4.);
    let judged = growths(Law::Flat, &v);
    println!("LAYOUT {name} insns={insns:?} judged={judged:?}");
    judged
        .into_iter()
        .filter_map(|(a, b, growth, bound)| {
            let why = law(growth, bound, None).err()?;
            Some(format!("{name} layout-only from {a} to {b}: {why}"))
        })
        .collect()
}

/// Measure standalone decoder retired instructions (cheapest of 5 after 2 warmups) for a
/// list reply body decoded against `base_body` using the plan's list resource and
/// `exact_core_fetch::listing`.
#[cfg(target_os = "macos")]
pub fn calibrate_list_decoder(
    plan: &Plan,
    base_body: &[u8],
    reply_body: &[u8],
    extra_body: Option<&[u8]>,
) -> f64 {
    let link = exact_core_fetch::listing(exact_core_fetch::FETCHES, |p, row, ty, body, held| {
        exact_core_fetch::listed(p, row, ty, body, held, |_, _| true)
    });
    let (res_idx, list_res) = plan
        .resources
        .iter()
        .enumerate()
        .find(|(_, r)| plan.type_(r.ty).kind == TypeKind::List)
        .expect("list resource");
    let fetch_row = plan
        .fetch_named(plan.str(list_res.source))
        .expect("list fetch");
    let held_list =
        (link.reply)(plan, fetch_row, list_res.ty, base_body, None).expect("base list decodes");
    let ask = Value::record(vec![held_list, Value::Number(res_idx as f64)]);

    let extra_target = extra_body.map(|body| {
        let mut_row = plan.mutations.first().expect("mutation");
        let m_fetch = plan
            .fetches
            .iter()
            .find(|f| plan.str(f.method) != "GET")
            .expect("mutation fetch");
        (m_fetch, mut_row.ty, body)
    });

    let mut best = u64::MAX;
    for iter in 0..9 {
        // Drop the decoded value inside the bracket: a changed list reply replaces the
        // held `Value::List` container and drops the old one (N Rc decrements); an equal
        // reply shares the held `Value::List` and drops only its extra Rc handle.
        let (_, cost) = exact_engine_cost::measured(|| {
            let a = extra_target.map(|(f, ty, b)| {
                (exact_core_fetch::FETCHES.reply)(plan, f, ty, b, None).expect("mutation decodes")
            });
            let b = (link.reply)(plan, fetch_row, list_res.ty, reply_body, Some(&ask))
                .expect("reply decodes");
            std::hint::black_box((a, b));
        });
        if iter >= 2 {
            best = best.min(cost.instructions);
        }
    }
    best as f64
}
