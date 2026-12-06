use super::*;
use exact_engine_api::{InsetViewport, SafeAreaInsets};

impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u32>
    CoreEngine<DATA, EDITS, ROUTES, SELECT>
where
    Self: DataPath,
{
    pub(super) fn resize_viewport<const WITH_INSETS: bool>(
        &mut self,
        viewport: Viewport,
        insets: Option<[i32; 4]>,
    ) -> Verdict {
        if !WITH_INSETS {
            self.drain();
            self.resize_refused = None;
        }
        let (next, body) = match sample(viewport) {
            Ok(Some(sample)) => sample,
            Ok(None) => return Verdict::AppRefused,
            Err(key) => {
                self.resize_refused = Some(key);
                return Verdict::AppRefused;
            }
        };
        let points = [viewport.width, viewport.height];
        let viewport_changed = next != self.viewport
            || body != self.body
            || self.viewport_points.is_some_and(|old| points != old);
        let insets = if WITH_INSETS {
            insets.filter(|value| *value != self.insets)
        } else {
            None
        };
        let linked = self
            .links
            .styles
            .is_some_and(|style| style.insets.is_some());
        if !viewport_changed && insets.is_none() {
            return Verdict::Idle;
        }

        if WITH_INSETS {
            self.drain();
        }
        let mut published = false;
        if let Some(session) = &mut self.session {
            let epoch = session.reader().epoch();
            let resized = if let Some(values) = insets.filter(|_| linked) {
                session.resize_sample_using(&self.sites.roots, next, body, points, |turn| {
                    turn.set_safe_area(values)
                })
            } else if viewport_changed {
                session.resize_sample(&self.sites.roots, next, body, points)
            } else {
                Ok(())
            };
            if let Err(error) = resized {
                let exact_core_plan::ActionError::Core(e) = error else {
                    return Verdict::AppRefused;
                };
                if let CoreVerdict::Refused(RefusalCause::Fault(CoreFault::LayoutRefused(key))) = e
                {
                    self.resize_refused = Some(key);
                }
                return Verdict::CommitRefused;
            }
            published = epoch != session.reader().epoch();
            let width_changed =
                ROUTES && routing::width_class(next) != routing::width_class(self.viewport);
            if width_changed {
                routing::reproject::<DATA, ROUTES, SELECT>(
                    &self.plan,
                    session,
                    next,
                    &mut self.url,
                    &mut self.entries,
                    &self.covered,
                );
            }
            if viewport_changed || published || width_changed {
                if DATA && self.viewport_points.is_some() {
                    self.work_events();
                }
                self.publication.changed(width_changed);
            }
        }
        self.viewport_points = self.viewport_points.map(|_| points);
        self.viewport = next;
        self.body = body;
        if let Some(values) = insets {
            self.insets = values;
        }
        if viewport_changed || published || self.session.is_none() {
            Verdict::Accepted
        } else {
            Verdict::Idle
        }
    }

    /// Whether the plan declares `viewport-fit="cover"`.
    #[cfg(exact_native)]
    pub fn viewport_cover(&self) -> bool {
        if self.scene.snapshot().header.revision > 0 {
            let snapshot = self.scene.snapshot();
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
        self.resize_refused = None;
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
