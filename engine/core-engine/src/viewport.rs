use super::*;
use exact_engine_api::{
    ContentOwnerId, EnvViewport, InsetViewport, OwnerSample, SafeAreaInsets, ViewportSample,
};

/// Layout policy declared by the document's first interactive-widget binding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeyboardPolicy {
    ResizeContent,
    ResizeVisual,
    Overlay,
}

fn to_core_segment(s: exact_engine_api::SegmentRect) -> exact_core::layout_seam::SegmentRect {
    exact_core::layout_seam::SegmentRect {
        x: s.x,
        y: s.y,
        width: s.width,
        height: s.height,
    }
}

fn to_core_fold(f: exact_engine_api::ViewportFold) -> exact_core::layout_seam::ViewportFold {
    exact_core::layout_seam::ViewportFold {
        posture: f.posture,
        cols: f.cols,
        rows: f.rows,
        separating: f.separating,
        hinge_x: f.hinge_x,
        hinge_w: f.hinge_w,
        hinge_y: f.hinge_y,
        hinge_h: f.hinge_h,
        segment_count: f.segment_count,
        segments: [
            to_core_segment(f.segments[0]),
            to_core_segment(f.segments[1]),
            to_core_segment(f.segments[2]),
            to_core_segment(f.segments[3]),
        ],
    }
}

fn to_core_regions(r: exact_engine_api::LayoutRegions) -> exact_core::layout_seam::LayoutRegions {
    exact_core::layout_seam::LayoutRegions {
        present: r.present,
        edges: r.edges,
    }
}

pub(super) fn to_core_env(sample: &ViewportSample) -> exact_core::layout_seam::LayoutEnv {
    exact_core::layout_seam::LayoutEnv {
        safe_area: [
            sample.safe_area.top,
            sample.safe_area.right,
            sample.safe_area.bottom,
            sample.safe_area.left,
        ],
        viewport: [sample.width, sample.height],
        regions: to_core_regions(sample.regions),
        fold: to_core_fold(sample.fold),
        keyboard_height: sample.keyboard_height,
        keyboard_gap: 0.,
    }
}

pub(super) fn from_core_fold(
    f: exact_core::layout_seam::ViewportFold,
) -> exact_engine_api::ViewportFold {
    let seg = |s: exact_core::layout_seam::SegmentRect| exact_engine_api::SegmentRect {
        x: s.x,
        y: s.y,
        width: s.width,
        height: s.height,
    };
    exact_engine_api::ViewportFold {
        posture: f.posture,
        cols: f.cols,
        rows: f.rows,
        separating: f.separating,
        hinge_x: f.hinge_x,
        hinge_w: f.hinge_w,
        hinge_y: f.hinge_y,
        hinge_h: f.hinge_h,
        segment_count: f.segment_count,
        segments: [
            seg(f.segments[0]),
            seg(f.segments[1]),
            seg(f.segments[2]),
            seg(f.segments[3]),
        ],
    }
}

pub(super) fn from_core_env(env: &exact_core::layout_seam::LayoutEnv, font: f32) -> ViewportSample {
    ViewportSample {
        width: env.viewport[0],
        height: env.viewport[1],
        font,
        safe_area: SafeAreaInsets {
            top: env.safe_area[0],
            right: env.safe_area[1],
            bottom: env.safe_area[2],
            left: env.safe_area[3],
        },
        regions: exact_engine_api::LayoutRegions {
            present: env.regions.present,
            edges: env.regions.edges,
        },
        keyboard_height: env.keyboard_height,
        fold: from_core_fold(env.fold),
    }
}

impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u32>
    CoreEngine<DATA, EDITS, ROUTES, SELECT>
where
    Self: DataPath,
{
    /// Supply a mounted route's allocation, or withdraw it to resume projected sizing.
    pub fn update_owner(&mut self, owner: ContentOwnerId, report: Option<OwnerSample>) -> Verdict {
        let next = if let Some(sample) = report {
            if sample.cover > 1 {
                return Verdict::AppRefused;
            }
            let a = sample.safe_area;
            let Some(block) = exact_core_plan::OwnerBlock::from_points(
                sample.width,
                sample.height,
                [a.top, a.right, a.bottom, a.left],
                sample.cover == 1,
            ) else {
                return Verdict::AppRefused;
            };
            Some(block)
        } else {
            None
        };
        self.drain();
        let Some(session) = &mut self.session else {
            return Verdict::Idle;
        };
        let Some(slot) = session.shown_target(&self.view.numbers, owner.node, owner.generation)
        else {
            return Verdict::AppRefused;
        };
        let reader = session.reader();
        let Some(row) = reader.get(slot) else {
            return Verdict::AppRefused;
        };
        if row.layout.and_then(|l| l.parent).is_none()
            || !matches!(
                row.properties
                    .owned(exact_core::scene_delta::StringProperty::NavigationKey),
                Ok(Some(_))
            )
        {
            return Verdict::AppRefused;
        }
        let epoch = reader.epoch();
        let modal_route = self
            .view
            .scene
            .snapshot()
            .rows::<exact_scene::Entry>()
            .values()
            .find(|(entry, _)| entry.node == owner.node && entry.modal_group != 0)
            .map(|(entry, _)| entry.route);
        match session.update_owner(slot, next, modal_route) {
            Ok(true) if session.reader().epoch() != epoch => {
                self.view.status.changed(false);
                Verdict::Accepted
            }
            Ok(_) => Verdict::Idle,
            Err(_) => Verdict::CommitRefused,
        }
    }

    pub fn keyboard_policy(&self) -> Option<KeyboardPolicy> {
        let binding = self.plan.bindings.iter().find(|b| {
            b.kind == exact_plan::BindingKind::Prop
                && b.id == exact_core_plan::vocab::PropId::InteractiveWidget as u16
        })?;
        match exact_core_plan::literal_value(&self.plan, &binding)?.as_str()? {
            "resizes-content" => Some(KeyboardPolicy::ResizeContent),
            "resizes-visual" => Some(KeyboardPolicy::ResizeVisual),
            "overlays-content" => Some(KeyboardPolicy::Overlay),
            _ => None,
        }
    }

    fn published_scroll(&self, revision: u64, node: u32) -> Option<exact_core::SlotId> {
        if self.view.status.dirty() || self.view.status.recovering() || revision == 0 {
            return None;
        }
        let snapshot = self.view.scene.snapshot();
        let item = snapshot.item(node)?;
        if snapshot.header.revision != revision || item.node.flags & exact_scene::flag::SCROLLS == 0
        {
            return None;
        }
        let session = self.session.as_ref()?;
        session.shown_target(&self.view.numbers, node, item.node.generation)
    }

    /// Only the part paid by the matching document inset can offset native clearance.
    pub fn scroll_padding(&self, revision: u64, node: u32) -> Option<SafeAreaInsets> {
        let slot = self.published_scroll(revision, node)?;
        let style = self.session.as_ref()?.core().computed_style(slot)?;
        let padding = style.window_inset_padding();
        let safe = self.window.layout_env().safe_area;
        let credit = |edge: usize| (padding[edge] as f32 / 64.).min(safe[edge]);
        Some(SafeAreaInsets {
            top: credit(0),
            right: credit(1),
            bottom: credit(2),
            left: credit(3),
        })
    }

    /// Query only a scroll port in the published scene, including a revision being applied.
    pub fn scroll_terms(&self, revision: u64, node: u32) -> Option<exact_engine_api::ScrollTerms> {
        let slot = self.published_scroll(revision, node)?;
        let session = self.session.as_ref()?;
        let env = self.window.layout_env();
        let document = exact_core_plan::OwnerBlock::from_points(
            env.viewport[0],
            env.viewport[1],
            env.safe_area,
            true,
        )?;
        let (overlap, reach, gap) = session.port_observation(slot, Some(document))?;
        let mut keyboard = SafeAreaInsets::default();
        if env.keyboard_height > 0. && self.keyboard_policy() == Some(KeyboardPolicy::ResizeVisual)
        {
            keyboard.bottom = (env.keyboard_height - gap as f32 / 64.).max(0.);
        }
        let points = |edges: [i32; 4]| {
            let [top, right, bottom, left] = edges.map(|v| v as f32 / 64.);
            SafeAreaInsets {
                top,
                right,
                bottom,
                left,
            }
        };
        Some(exact_engine_api::ScrollTerms {
            reach: points(reach),
            overlap: points(overlap),
            keyboard,
        })
    }

    /// Current local observation for a mounted box under a reported route.
    pub fn local_safe_area(&self, target: ContentOwnerId) -> Option<SafeAreaInsets> {
        let session = self.session.as_ref()?;
        let slot = session.shown_target(&self.view.numbers, target.node, target.generation)?;
        let [top, right, bottom, left] = session.local_safe_area(slot)?.map(|v| v as f32 / 64.);
        Some(SafeAreaInsets {
            top,
            right,
            bottom,
            left,
        })
    }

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
        let prev_dev_viewport = self.inspect.dev.as_ref().map(|d| d.viewport);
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
            } else if viewport_changed && linked && self.window.env.is_some() {
                let mut core_env = self.window.layout_env();
                core_env.viewport = points;
                session.resize_sample_using(&self.view.sites.roots, next, body, points, |turn| {
                    turn.set_layout_env(core_env)
                })
            } else if viewport_changed {
                session.resize_sample(&self.view.sites.roots, next, body, points)
            } else {
                Ok(())
            };
            #[cfg(not(exact_core_no_std))]
            session.set_change_key(None);
            if let Err(error) = resized {
                #[cfg(all(
                    feature = "development",
                    not(exact_core_no_std),
                    not(exact_core_product)
                ))]
                if let (Some(dev), Some(prev)) = (&mut self.inspect.dev, prev_dev_viewport) {
                    dev.viewport = prev;
                }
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
        if let Some(boxed) = self.window.env.as_deref_mut() {
            boxed.env.viewport = points;
            boxed.font = viewport.font;
            if let Some(values) = insets {
                boxed.env.safe_area = [
                    values[0] as f32 / 64.0,
                    values[1] as f32 / 64.0,
                    values[2] as f32 / 64.0,
                    values[3] as f32 / 64.0,
                ];
            }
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

    /// Atomically apply a complete [`ViewportSample`] (size, font, safe area, regions,
    /// keyboard height, and canonical [`exact_engine_api::ViewportFold`]) in one staged turn,
    /// rolling back all copies (`LayoutEnv`, `exactViewport()`, and split geometry) on refusal
    /// (`LLP 1245.000` S1).
    pub fn resize_with_sample(&mut self, sample_in: ViewportSample) -> Verdict {
        let gap = self
            .window
            .env
            .as_deref()
            .map_or(0., |b| b.env.keyboard_gap);
        self.resize_placed(sample_in, gap)
    }

    /// Commit the host measurement and the clearance already supplied by placement together.
    pub fn resize_placed(&mut self, sample_in: ViewportSample, gap: f32) -> Verdict {
        self.log.resize_refused = None;
        if !gap.is_finite() || gap < 0. || sample_in.validate().is_err() {
            return Verdict::AppRefused;
        }
        let viewport = sample_in.viewport();
        let (next, body) = match sample(viewport) {
            Ok(Some(pair)) => pair,
            Ok(None) => return Verdict::AppRefused,
            Err(key) => {
                self.log.resize_refused = Some(key);
                return Verdict::AppRefused;
            }
        };
        let mut core_env = to_core_env(&sample_in);
        core_env.keyboard_gap = gap.min(sample_in.keyboard_height);
        let Some(next_insets) = core_env.safe_area_units() else {
            return Verdict::AppRefused;
        };
        let prev_env = self.window.layout_env();
        let points = [sample_in.width, sample_in.height];
        let viewport_changed = next != self.window.viewport
            || body != self.window.body
            || self.window.points.is_some_and(|old| points != old);
        let env_changed = core_env != prev_env || next_insets != self.window.insets;
        let next_split_geom = routing::viewport_geometry_from_fold(next, &core_env.fold);
        let prev_split_geom = self.window.split_geometry();
        let split_changed = ROUTES
            && (next_split_geom != prev_split_geom
                || routing::width_class(next) != routing::width_class(self.window.viewport)
                || routing::split_thresholds_crossed(&self.plan, self.window.viewport, next));
        if !viewport_changed && !env_changed && !split_changed {
            return Verdict::Idle;
        }
        self.drain();
        let linked_env = self
            .links
            .styles
            .is_some_and(|style| style.insets.is_some());
        let mut published = false;
        #[cfg(all(
            feature = "development",
            not(exact_core_no_std),
            not(exact_core_product)
        ))]
        let prev_dev_viewport = self.inspect.dev.as_ref().map(|d| d.viewport);
        #[cfg(all(
            feature = "development",
            not(exact_core_no_std),
            not(exact_core_product)
        ))]
        if let Some(dev) = &mut self.inspect.dev {
            dev.viewport = viewport;
        }
        #[cfg(not(exact_core_no_std))]
        let live_now = self.read_live_now();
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
            let vp_sample = exact_core_plan::viewport_data::Sample::from_env(&core_env);
            let resized = session.resize_env_sample(
                &self.view.sites.roots,
                next,
                body,
                vp_sample,
                linked_env.then_some(core_env),
                ROUTES.then_some(next_split_geom),
            );
            #[cfg(not(exact_core_no_std))]
            session.set_change_key(None);
            if let Err(error) = resized {
                #[cfg(all(
                    feature = "development",
                    not(exact_core_no_std),
                    not(exact_core_product)
                ))]
                if let (Some(dev), Some(prev)) = (&mut self.inspect.dev, prev_dev_viewport) {
                    dev.viewport = prev;
                }
                let exact_core_plan::ActionError::Core(e) = error else {
                    return Verdict::AppRefused;
                };
                if let CoreVerdict::Refused(RefusalCause::Fault(CoreFault::LayoutRefused(key))) = e
                {
                    self.log.resize_refused = Some(key);
                }
                return Verdict::CommitRefused;
            }
            published = epoch != session.reader().epoch();
            if split_changed {
                routing::reproject::<DATA, ROUTES, SELECT>(
                    &self.plan,
                    session,
                    next_split_geom,
                    &mut self.url,
                    &mut self.view.entries,
                    &self.view.covered,
                );
            }
            if viewport_changed || published || split_changed {
                if DATA && self.window.points.is_some() {
                    self.work_events();
                    #[cfg(not(exact_core_no_std))]
                    self.retire_clock_arm();
                }
                self.view.status.changed(split_changed);
            }
        }
        self.window.points = self.window.points.map(|_| points);
        self.window.viewport = next;
        self.window.body = body;
        self.window.insets = next_insets;
        let default_fold = exact_core::layout_seam::ViewportFold::continuous();
        if core_env.regions.present
            || core_env.fold != default_fold
            || core_env.keyboard_height != 0.0
            || self.window.env.is_some()
        {
            self.window.env = Some(Box::new(state::BoxedEnv {
                env: core_env,
                font: sample_in.font,
            }));
        }
        if viewport_changed || published || split_changed || self.session.is_none() {
            Verdict::Accepted
        } else {
            Verdict::Idle
        }
    }

    /// Return the current committed [`ViewportSample`] held by this engine (`LLP 1245.000` S1).
    pub fn viewport_sample(&self) -> ViewportSample {
        let env = self.window.layout_env();
        from_core_env(&env, self.window.font_points())
    }

    /// Return the current committed canonical [`exact_engine_api::ViewportFold`].
    pub fn viewport_fold(&self) -> exact_engine_api::ViewportFold {
        from_core_fold(self.window.fold())
    }

    /// Whether the plan declares `viewport-fit="cover"`.
    #[cfg(exact_native)]
    pub fn viewport_cover(&self) -> bool {
        if self.view.scene.snapshot().header.revision > 0 {
            let snapshot = self.view.scene.snapshot();
            if snapshot.rows::<exact_scene::ViewportFit>().is_empty() {
                return false;
            }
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

impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u32> EnvViewport
    for CoreEngine<DATA, EDITS, ROUTES, SELECT>
where
    Self: DataPath,
{
    fn resize_with_sample(&mut self, sample: ViewportSample) -> Verdict {
        CoreEngine::resize_with_sample(self, sample)
    }
}

impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u32> InsetViewport
    for CoreEngine<DATA, EDITS, ROUTES, SELECT>
where
    Self: DataPath,
{
    fn resize_with_insets(&mut self, viewport: Viewport, insets: SafeAreaInsets) -> Verdict {
        if self.window.env.is_some() {
            let mut next = self.viewport_sample();
            next.width = viewport.width;
            next.height = viewport.height;
            next.font = viewport.font;
            next.safe_area = insets;
            return self.resize_with_sample(next);
        }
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

/// The run style of a measured text before its own rows: the kernel's initial run style,
/// written out because building it from the style rows links the whole row table.
#[cfg(not(exact_core_no_std))]
pub(super) fn measure_style() -> exact_schema::TextStyle {
    exact_schema::TextStyle::initial()
}

/// The paragraph of a measured text before its own rows: the kernel's initial paragraph,
/// with `strut` as its strut.
#[cfg(not(exact_core_no_std))]
pub(super) fn measure_paragraph(strut: exact_schema::TextStyle) -> exact_schema::Paragraph {
    exact_schema::Paragraph::initial(strut)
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
    use exact_schema::{
        AxisOffer, Direction, FontStyle, Hyphens, OverflowWrap, Paragraph, TextAlign,
        TextMeasureRequest, TextOverflow, TextRun, TextStyle, TextWrapStyle, WhiteSpace,
    };
    let base = measure_style();
    let plain = measure_paragraph(base);
    alloc::rc::Rc::new(move |r: &exact_core::layout_seam::TextRequest<'_>| {
        let style = TextStyle {
            font_size: r.size,
            font_weight: r.weight,
            font_style: FontStyle::from_wire(r.face.slant).unwrap_or_default(),
            font_family: r.face.family,
            font_variant_numeric: r.face.numeric,
            line_height: r.leading,
            letter_spacing: f32::from_bits(r.typography.spacing),
            ..base
        };
        let direction = match r.direction {
            exact_core_plan::Direction::Ltr => Direction::Ltr,
            exact_core_plan::Direction::Rtl => Direction::Rtl,
        };
        let alignment = r
            .alignment
            .checked_sub(1)
            .and_then(TextAlign::from_wire)
            .unwrap_or(TextAlign::Start);
        let hyphens = r
            .typography
            .hyphens
            .checked_sub(1)
            .and_then(Hyphens::from_wire)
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
                        font_style: FontStyle::from_wire(run.face.slant).unwrap_or_default(),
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
                    TextOverflow::from_wire(r.typography.overflow).unwrap_or_default()
                } else if r.text_overflow == 1 {
                    TextOverflow::Ellipsis
                } else {
                    plain.text_overflow
                },
                overflow_wrap: OverflowWrap::from_wire(r.typography.overflow_wrap)
                    .unwrap_or_default(),
                text_wrap_style: TextWrapStyle::from_wire(r.typography.text_wrap_style)
                    .unwrap_or_default(),
                hyphens,
                white_space: field_white_space(
                    r.field,
                    if r.typography.whitespace != 0 {
                        WhiteSpace::from_wire(r.typography.whitespace).unwrap_or_default()
                    } else {
                        match r.white_space {
                            1 => WhiteSpace::Nowrap,
                            2 => WhiteSpace::Pre,
                            3 => WhiteSpace::PreWrap,
                            4 => WhiteSpace::PreLine,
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
