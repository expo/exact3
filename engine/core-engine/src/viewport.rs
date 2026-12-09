use super::*;
use exact_engine_api::{InsetViewport, SafeAreaInsets};

impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u32>
    CoreEngine<DATA, EDITS, ROUTES, SELECT>
where
    Self: DataPath,
{
    #[cfg(not(exact_core_no_std))]
    pub(super) fn resize_recorded_viewport(
        &mut self,
        viewport: Viewport,
        recorded: Option<Arrival>,
    ) -> (Verdict, Option<Arrival>) {
        if recorded.is_some_and(|at| {
            !at.ms().is_finite() || at.ms() < 0. || at.ms() > exact_core_plan::MAX_CLOCK
        }) {
            return (Verdict::AppRefused, None);
        }
        let (verdict, arrival) = self.resize_viewport_at::<false, true>(viewport, None, recorded);
        let verdict = if verdict == Verdict::Idle {
            Verdict::Accepted
        } else {
            verdict
        };
        (
            verdict,
            (verdict == Verdict::Accepted).then_some(arrival).flatten(),
        )
    }

    pub(super) fn resize_viewport<const WITH_INSETS: bool>(
        &mut self,
        viewport: Viewport,
        insets: Option<[i32; 4]>,
    ) -> Verdict {
        self.resize_viewport_at::<WITH_INSETS, true>(viewport, insets, None)
            .0
    }

    #[cfg(not(exact_core_no_std))]
    pub(super) fn resize_viewport_posted(&mut self, viewport: Viewport) -> Verdict {
        let result = self
            .resize_viewport_at::<false, false>(viewport, None, None)
            .0;
        if result == Verdict::Idle {
            Verdict::Accepted
        } else {
            result
        }
    }

    fn resize_viewport_at<const WITH_INSETS: bool, const DRAIN: bool>(
        &mut self,
        viewport: Viewport,
        insets: Option<[i32; 4]>,
        recorded: Option<Arrival>,
    ) -> (Verdict, Option<Arrival>) {
        if !WITH_INSETS {
            if DRAIN {
                self.drain();
            }
            self.log.resize_refused = None;
        }
        let (next, body) = match sample(viewport) {
            Ok(Some(sample)) => sample,
            Ok(None) => return (Verdict::AppRefused, None),
            Err(key) => {
                self.log.resize_refused = Some(key);
                return (Verdict::AppRefused, None);
            }
        };
        let points = [viewport.width, viewport.height];
        let viewport_changed = next != self.window.viewport
            || body != self.window.body
            || self.window.points.is_some_and(|old| points != old);
        let insets = if WITH_INSETS {
            insets.filter(|value| *value != self.window.insets)
        } else {
            None
        };
        let linked = self
            .links
            .styles
            .is_some_and(|style| style.insets.is_some());
        if !viewport_changed && insets.is_none() && recorded.is_none() {
            return (Verdict::Idle, None);
        }

        if WITH_INSETS && DRAIN {
            self.drain();
        }
        let mut published = false;
        #[cfg(all(
            feature = "development",
            not(exact_core_no_std),
            not(exact_core_product)
        ))]
        if let Some(dev) = &mut self.inspect.dev {
            dev.viewport = viewport;
        }
        #[cfg(not(exact_core_no_std))]
        let live_now = match recorded {
            Some(at) => Some(at.ms()),
            None => self.read_live_now(),
        };
        if let Some(session) = &mut self.session {
            #[cfg(not(exact_core_no_std))]
            if let Some(now) = live_now {
                let by = (now - session.now()).max(0.);
                if by > 0. {
                    let _ = session.advance(by);
                }
                session.set_change_key(Some(now));
            }
            let epoch = session.reader().epoch();
            let resized = if let Some(values) = insets.filter(|_| linked) {
                session.resize_sample_using(&self.view.sites.roots, next, body, points, |turn| {
                    turn.set_safe_area(values)
                })
            } else if viewport_changed {
                session.resize_sample(&self.view.sites.roots, next, body, points)
            } else {
                Ok(())
            };
            #[cfg(not(exact_core_no_std))]
            session.set_change_key(None);
            if let Err(error) = resized {
                let exact_core_plan::ActionError::Core(e) = error else {
                    return (Verdict::AppRefused, None);
                };
                if let CoreVerdict::Refused(RefusalCause::Fault(CoreFault::LayoutRefused(key))) = e
                {
                    self.log.resize_refused = Some(key);
                }
                return (Verdict::CommitRefused, None);
            }
            published = epoch != session.reader().epoch();
            let width_changed = ROUTES
                && (routing::width_class(next) != routing::width_class(self.window.viewport)
                    || routing::split_thresholds_crossed(&self.plan, self.window.viewport, next));
            if width_changed {
                routing::reproject::<DATA, ROUTES, SELECT>(
                    &self.plan,
                    session,
                    self.window.split_geometry_at(next),
                    &mut self.url,
                    &mut self.view.entries,
                    &self.view.covered,
                );
            }
            if viewport_changed || published || width_changed {
                if DATA && self.window.points.is_some() {
                    self.work_events();
                    #[cfg(not(exact_core_no_std))]
                    self.retire_clock_arm();
                }
                self.view.status.changed(width_changed);
            }
        }
        self.window.points = self.window.points.map(|_| points);
        self.window.viewport = next;
        self.window.body = body;
        if let Some(values) = insets {
            self.window.insets = values;
        }
        #[cfg(not(exact_core_no_std))]
        let arrival = recorded.or_else(|| live_now.and_then(|t| Arrival::try_from(t).ok()));
        #[cfg(exact_core_no_std)]
        let arrival = {
            let _ = recorded;
            None
        };
        if viewport_changed || published || self.session.is_none() || recorded.is_some() {
            (Verdict::Accepted, arrival)
        } else {
            (Verdict::Idle, None)
        }
    }

    /// Whether the plan declares `viewport-fit="cover"`.
    #[cfg(exact_native)]
    pub fn viewport_cover(&self) -> bool {
        if self.view.scene.snapshot().header.revision > 0 {
            let snapshot = self.view.scene.snapshot();
            for node in snapshot.all_reading_order() {
                if let Some((row, _)) = snapshot.row::<exact_scene::ViewportFit>(node) {
                    return row.cover != 0;
                }
            }
            return false;
        }
        self.plan.bindings.iter().any(|b| {
            b.kind == exact_plan::BindingKind::Prop
                && b.id == exact_core_plan::vocab::PropId::ViewportFit as u16
                && exact_core_plan::literal_value(&self.plan, &b)
                    .and_then(|v| v.as_str().map(|s| s == "cover"))
                    .unwrap_or(false)
        })
    }

    /// Monotonic layout pass stamp for host diagnostics.
    pub fn viewport_layout_pass(&self) -> u64 {
        self.session
            .as_ref()
            .map_or(0, |session| session.reader().epoch())
    }
}

impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u32> InsetViewport
    for CoreEngine<DATA, EDITS, ROUTES, SELECT>
where
    Self: DataPath,
{
    fn resize_with_insets(&mut self, viewport: Viewport, insets: SafeAreaInsets) -> Verdict {
        self.log.resize_refused = None;
        let mut values = [0; 4];
        for (out, points) in
            values
                .iter_mut()
                .zip([insets.top, insets.right, insets.bottom, insets.left])
        {
            #[cfg(not(exact_core_no_std))]
            let units = (f64::from(points) * 64.).round();
            #[cfg(exact_core_no_std)]
            let units = libm::round(f64::from(points) * 64.);
            if points < 0. || !(0. ..=f64::from(i32::MAX)).contains(&units) {
                return Verdict::AppRefused;
            }
            *out = units as i32;
        }
        self.resize_viewport::<true>(viewport, Some(values))
    }
}

#[cfg(all(not(exact_core_no_std), not(exact_core_product)))]
use exact_kernel::{text::Paragraph, AxisOffer, TextMeasureRequest, TextRun, TextStyle};
#[cfg(all(not(exact_core_no_std), exact_core_product))]
use exact_schema::text::{AxisOffer, Paragraph, TextMeasureRequest, TextRun, TextStyle};

/// The run style of a measured text before its own rows: the kernel's initial run style,
/// written out because building it from the style rows links the whole row table.
#[cfg(not(exact_core_no_std))]
pub(super) fn measure_style() -> TextStyle {
    TextStyle {
        font_size: 16.,
        font_weight: 400,
        font_style: Default::default(),
        font_stretch: 100.,
        font_variations: Default::default(),
        font_optical_sizing: Default::default(),
        font_family: 0,
        line_height: None,
        letter_spacing: 0.,
        font_variant_numeric: 0,
        font_variant_ligatures: 0,
        font_features: Default::default(),
        bold_text: false,
    }
}

/// The paragraph of a measured text before its own rows: the kernel's initial paragraph,
/// with `strut` as its strut.
#[cfg(not(exact_core_no_std))]
pub(super) fn measure_paragraph(strut: TextStyle) -> Paragraph {
    Paragraph {
        markup: Default::default(),
        strut,
        direction: Default::default(),
        text_align: exact_schema::TextAlign::Left,
        line_clamp: 0,
        text_overflow: Default::default(),
        overflow_wrap: Default::default(),
        white_space: Default::default(),
        text_wrap_style: Default::default(),
        text_indent: 0.,
        hyphens: Default::default(),
        text_box_trim: Default::default(),
        text_box_edge: Default::default(),
    }
}

#[cfg(not(exact_core_no_std))]
pub(super) fn field_white_space(
    field: bool,
    authored: exact_schema::WhiteSpace,
) -> exact_schema::WhiteSpace {
    if field && !authored.preserves() {
        exact_schema::WhiteSpace::PreWrap
    } else {
        authored
    }
}

/// The kernel's request for one run of resolved text: the size, effective weight and line
/// height the core resolved, on the default style.
#[cfg(not(exact_core_no_std))]
pub(super) fn measure_points(
    platform: Box<dyn exact_scene::text::StyledPlatform>,
) -> exact_core::layout_seam::MeasurePoints {
    let base = measure_style();
    let plain = measure_paragraph(base);
    alloc::rc::Rc::new(move |r: &exact_core::layout_seam::TextRequest<'_>| {
        let style = TextStyle {
            font_size: r.size,
            font_weight: r.weight,
            font_style: exact_schema::FontStyle::from_wire(r.face.slant).unwrap_or_default(),
            font_family: r.face.family,
            font_variant_numeric: r.face.numeric,
            line_height: r.leading,
            letter_spacing: f32::from_bits(r.typography.spacing),
            ..base
        };
        let direction = match r.direction {
            exact_core_plan::Direction::Ltr => exact_schema::Direction::Ltr,
            exact_core_plan::Direction::Rtl => exact_schema::Direction::Rtl,
        };
        let alignment = r
            .alignment
            .checked_sub(1)
            .and_then(exact_schema::TextAlign::from_wire)
            .unwrap_or(exact_schema::TextAlign::Start);
        let hyphens = r
            .typography
            .hyphens
            .checked_sub(1)
            .and_then(exact_schema::Hyphens::from_wire)
            .unwrap_or_default();
        let single_run;
        let multi_runs;
        let runs: &[TextRun<'_>] = if r.runs.is_empty() {
            let shown = hyphens.shown(alloc::borrow::Cow::Borrowed(r.text));
            single_run = [TextRun::new(shown, style)];
            &single_run
        } else {
            multi_runs = r
                .runs
                .iter()
                .map(|run| {
                    let run_style = TextStyle {
                        font_size: run.size,
                        font_weight: run.weight,
                        font_style: exact_schema::FontStyle::from_wire(run.face.slant)
                            .unwrap_or_default(),
                        font_family: run.face.family,
                        font_variant_numeric: run.face.numeric,
                        line_height: run.leading.or(r.leading),
                        letter_spacing: run.letter_spacing,
                        ..base
                    };
                    TextRun::new(
                        hyphens.shown(alloc::borrow::Cow::Borrowed(run.text)),
                        run_style,
                    )
                })
                .collect::<alloc::vec::Vec<_>>();
            &multi_runs
        };
        let m = platform.measure(&TextMeasureRequest {
            runs,
            paragraph: Paragraph {
                strut: style,
                direction,
                text_align: alignment.physical(direction),
                line_clamp: r.typography.clamp,
                text_overflow: if r.typography.overflow != 0 {
                    exact_schema::TextOverflow::from_wire(r.typography.overflow).unwrap_or_default()
                } else if r.text_overflow == 1 {
                    exact_schema::TextOverflow::Ellipsis
                } else {
                    plain.text_overflow
                },
                overflow_wrap: exact_schema::OverflowWrap::from_wire(r.typography.overflow_wrap)
                    .unwrap_or_default(),
                text_wrap_style: exact_schema::TextWrapStyle::from_wire(
                    r.typography.text_wrap_style,
                )
                .unwrap_or_default(),
                hyphens,
                white_space: field_white_space(
                    r.field,
                    if r.typography.whitespace != 0 {
                        exact_schema::WhiteSpace::from_wire(r.typography.whitespace)
                            .unwrap_or_default()
                    } else {
                        match r.white_space {
                            1 => exact_schema::WhiteSpace::Nowrap,
                            2 => exact_schema::WhiteSpace::Pre,
                            3 => exact_schema::WhiteSpace::PreWrap,
                            4 => exact_schema::WhiteSpace::PreLine,
                            _ => plain.white_space,
                        }
                    },
                ),
                ..plain
            },
            width: if r.min_content {
                AxisOffer::MinContent
            } else if r.width.is_finite() {
                AxisOffer::Definite(r.width)
            } else {
                AxisOffer::MaxContent
            },
            height: AxisOffer::MaxContent,
            exclusions: &[],
            atoms: Default::default(),
        });
        [m.width, m.height, m.baseline]
    })
}

#[cfg(exact_core_no_std)]
pub(super) fn measure_points(
    platform: Box<dyn exact_scene::text::StyledPlatform>,
) -> exact_core::layout_seam::MeasurePoints {
    use exact_scene::text::{AxisOffer, Measurement, ResolvedStyle, TextRun};
    alloc::rc::Rc::new(move |r: &exact_core::layout_seam::TextRequest<'_>| {
        let single_run;
        let multi_runs;
        let runs: &[TextRun<'_>] = if r.runs.is_empty() {
            single_run = [TextRun::new(r.text, ResolvedStyle { font_size: r.size })];
            &single_run
        } else {
            multi_runs = r
                .runs
                .iter()
                .map(|run| {
                    TextRun::new(
                        run.text,
                        ResolvedStyle {
                            font_size: run.size,
                        },
                    )
                })
                .collect::<alloc::vec::Vec<_>>();
            &multi_runs
        };
        let m = platform.measure(&Measurement {
            runs,
            width: if r.min_content {
                AxisOffer::MinContent
            } else if r.width.is_finite() {
                AxisOffer::Definite(r.width)
            } else {
                AxisOffer::MaxContent
            },
        });
        [m.width, m.height, m.baseline]
    })
}

/// The room a turn list keeps after a host forgets turns: what it holds, and at least as
/// many as a list that has held one turn has room for, so a list a backlog grew gives the
/// backlog's room back and one a host empties turn by turn reallocates nothing.
pub(super) fn release_room<T>(list: &mut Vec<T>) {
    const KEPT: usize = 4;
    if list.capacity() > KEPT.max(list.len()) * 4 {
        list.shrink_to(KEPT);
    }
}

/// A layout refused by a solver, as a host reads it: the refusal's public name and what
/// the author does about it.
pub(super) fn layout_refusal(key: LayoutRefusalKey) -> Refusal {
    Refusal {
        reason: Reason::Table,
        detail: key.key().into(),
        fix: key.fix(),
    }
}

/// One release queue polled after another is empty.
pub(super) fn after(
    first: Option<LayoutRetirement>,
    then: Option<LayoutRetirement>,
) -> Option<LayoutRetirement> {
    match (first, then) {
        (Some(mut first), Some(mut then)) => Some(Box::new(move || first() && then())),
        (first, then) => first.or(then),
    }
}

/// A host's sample as the session takes it: its viewport and its body font. `None` is a
/// viewport that is not representable or a body of zero; a body outside the range of
/// a font size is the range's refusal.
pub(super) fn sample(v: Viewport) -> Result<Option<(Constraints, BodyFont)>, LayoutRefusalKey> {
    let Some(space) = Constraints::from_points(v.width, v.height) else {
        return Ok(None);
    };
    match BodyFont::at(v.font) {
        Ok(body) => Ok(body.map(|body| (space, body))),
        Err(CoreFault::LayoutRefused(key)) => Err(key),
        Err(_) => Ok(None),
    }
}

#[cfg(exact_tier2_text)]
pub(super) enum Tier2DriverHook {
    Override(
        alloc::boxed::Box<
            dyn FnMut() -> alloc::boxed::Box<dyn exact_core::layout_seam::LayoutDriver>,
        >,
    ),
    Attach(alloc::boxed::Box<dyn FnMut() -> exact_core::layout_seam::ShaperAttachHook>),
}

#[cfg(exact_tier2_text)]
impl Tier2DriverHook {
    pub(super) fn apply(&mut self, inputs: &mut SessionInputs) {
        match self {
            Self::Override(make) => inputs.driver_instance = Some(make()),
            Self::Attach(make) => inputs.shaper_attach = Some(make()),
        }
    }
}

impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u32>
    crate::CoreEngine<DATA, EDITS, ROUTES, SELECT>
{
    /// Install a per-session Tier-2 layout driver factory and opaque host handle
    /// (for example the session's font catalogue) used when opening this engine
    /// under dynamic links.
    #[cfg(exact_tier2_text)]
    pub fn set_tier2_layout_factory(
        &mut self,
        factory: alloc::boxed::Box<
            dyn FnMut() -> alloc::boxed::Box<dyn exact_core::layout_seam::LayoutDriver>,
        >,
        host_handle: alloc::boxed::Box<dyn core::any::Any>,
    ) {
        self.host.tier2_driver = Some(Tier2DriverHook::Override(factory));
        self.host.tier2_handle = Some(host_handle);
    }

    /// Install a per-session Tier-2 late-bound shaper attachment hook and opaque host
    /// handle for generated Tier-2 products whose `links.layout` is `driver_*_tier2`
    /// (`LLP 1236.000` D1, `P9`).
    #[cfg(exact_tier2_text)]
    pub fn set_tier2_shaper_attach(
        &mut self,
        attach: alloc::boxed::Box<dyn FnMut() -> exact_core::layout_seam::ShaperAttachHook>,
        host_handle: alloc::boxed::Box<dyn core::any::Any>,
    ) {
        self.host.tier2_driver = Some(Tier2DriverHook::Attach(attach));
        self.host.tier2_handle = Some(host_handle);
    }

    /// Borrow the session-local Tier-2 host handle installed by the platform adapter.
    #[cfg(exact_tier2_text)]
    pub fn tier2_host_handle(&self) -> Option<&dyn core::any::Any> {
        self.host.tier2_handle.as_deref()
    }

    #[cfg(exact_tier2_text)]
    pub fn set_layout_env_revision(&mut self, rev: u64) {
        if let Some(session) = self.session.as_mut() {
            session.set_layout_env_revision(rev);
            self.view.status.force_whole_projection();
        }
    }
    #[cfg(not(exact_tier2_text))]
    pub fn set_layout_env_revision(&mut self, rev: u64) {
        if let Some(session) = self.session.as_mut() {
            session.set_layout_env_revision(rev);
        }
    }

    /// The work counted at the loops that can grow with a table: zero in a release build
    /// and before boot.
    pub fn table_work(&self) -> Option<exact_core::table_work::TableCounters> {
        Some(self.session.as_ref()?.core().table_work().read())
    }

    /// The session's development work counters: zero in a release build and before boot.
    pub fn work(&self) -> Option<crate::Counters> {
        let core = self.session.as_ref()?.core();
        Some((
            core.counters(),
            core.layout_counters(),
            core.demand_counters(),
        ))
    }
}

#[cfg(all(test, not(exact_core_no_std)))]
mod tests {
    use super::measure_points;
    use exact_core::layout_seam::{OwnedTextRun, TextRequest, TextRunSpan};
    use exact_core::style_ir::{TextFace, TypographyRows};
    use exact_scene::text::{Measurement, StyledPlatform};
    use exact_scene::Metrics;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[derive(Default)]
    struct Recorded {
        runs: Vec<(String, f32, u16, f32)>,
    }

    struct SpyPlatform(Rc<RefCell<Recorded>>);

    impl StyledPlatform for SpyPlatform {
        fn measure(&self, request: &Measurement<'_>) -> Metrics {
            let mut rec = self.0.borrow_mut();
            rec.runs.clear();
            let mut width = 0.0f32;
            let mut max_size = 0.0f32;
            for run in request.runs {
                rec.runs.push((
                    run.text.to_string(),
                    run.style.font_size,
                    run.style.font_weight,
                    run.style.letter_spacing,
                ));
                width += run.text.len() as f32 * run.style.font_size * 0.5;
                max_size = max_size.max(run.style.font_size);
            }
            Metrics {
                width,
                height: max_size * 1.2,
                baseline: max_size,
            }
        }
    }

    #[test]
    fn measure_points_forwards_multi_run_styled_spans_to_styled_platform() {
        let log = Rc::new(RefCell::new(Recorded::default()));
        let f = measure_points(Box::new(SpyPlatform(Rc::clone(&log))));

        // Single-run request uses zero-alloc single run path.
        let single = TextRequest {
            text: "Hello",
            runs: &[],
            size: 16.0,
            weight: 400,
            direction: exact_core_plan::Direction::Ltr,
            alignment: 0,
            field: false,
            white_space: 0,
            text_overflow: 0,
            face: TextFace::default(),
            typography: TypographyRows::default(),
            leading: None,
            width: f32::INFINITY,
            min_content: false,
        };
        let [w_single, _, _] = f(&single);
        assert_eq!(w_single, 40.0);
        assert_eq!(log.borrow().runs, vec![("Hello".into(), 16.0, 400, 0.0)]);

        // Multi-run request projects each distinct styled run to StyledPlatform.
        let owned = [
            OwnedTextRun {
                text: "Bold ".into(),
                size: 24.0,
                weight: 700,
                face: TextFace::default(),
                leading: None,
                letter_spacing: 1.5,
                ..Default::default()
            },
            OwnedTextRun {
                text: "plain".into(),
                size: 12.0,
                weight: 400,
                face: TextFace::default(),
                leading: Some(18.0),
                letter_spacing: 0.0,
                ..Default::default()
            },
        ];
        let spans: Vec<TextRunSpan<'_>> = owned
            .iter()
            .map(|r| TextRunSpan {
                text: r.text.as_str(),
                size: r.size,
                weight: r.weight,
                face: r.face,
                leading: r.leading,
                letter_spacing: r.letter_spacing,
                color_rgba: r.color_rgba,
                decorations: r.decorations,
            })
            .collect();
        let multi = TextRequest {
            runs: &spans,
            ..single
        };
        let [w_multi, h_multi, _] = f(&multi);
        assert_eq!(w_multi, 5.0 * 12.0 + 5.0 * 6.0);
        assert!((h_multi - 24.0 * 1.2).abs() < 1e-4);
        assert_eq!(
            log.borrow().runs,
            vec![
                ("Bold ".into(), 24.0, 700, 1.5),
                ("plain".into(), 12.0, 400, 0.0),
            ]
        );
    }
}
