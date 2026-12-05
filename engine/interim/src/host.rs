use super::*;
use exact_kernel::Offer;
impl<S: Answering> Interim<S> {
    pub(super) fn layout(&mut self) -> Result<(), String> {
        let result = self.layout_input();
        self.effects(None);
        result
    }
    pub(super) fn layout_input(&mut self) -> Result<(), String> {
        let Some(runner) = self.runner.as_mut() else {
            return Ok(());
        };
        let previous = runner.viewport();
        let viewport = runner.set_viewport(self.viewport.width as f64, self.viewport.height as f64);
        let viewport_committed = matches!(&viewport, Ok(Some(_)));
        let viewport_ok = viewport.is_ok();
        let result = viewport.and_then(|_| runner.set_root_font_size(self.viewport.font as f64));
        if viewport_ok && result.is_err() {
            let _ = runner.set_viewport(previous.width, previous.height);
        }
        self.retire_after_commit(viewport_committed || matches!(&result, Ok(Some(_))));
        result.map_err(|e| format!("{e:?}"))?;
        let runner = self.runner.as_mut().expect("layout has a runner");
        #[cfg(exact_native)]
        let runner = {
            let _ = runner;
            #[cfg(debug_assertions)]
            count(&self.at.scroll_work, 4);
            self.native_blocks()?;
            self.runner.as_mut().expect("native layout has a runner")
        };
        #[cfg(debug_assertions)]
        count(&self.at.scroll_work, 0);
        #[cfg(exact_native)]
        {
            layout_roots(
                runner,
                self.viewport,
                true,
                #[cfg(debug_assertions)]
                &self.at.scroll_work,
            )
            .map(drop)
        }
        #[cfg(not(exact_native))]
        {
            let (roots, kernel) = runner.layout_inputs();
            for &root in roots {
                let v = self.viewport;
                let offer = Offer::definite(v.width, v.height);
                #[cfg(debug_assertions)]
                count(&self.at.scroll_work, 1);
                if kernel
                    .needs_layout(root, offer)
                    .map_err(|e| e.to_string())?
                {
                    #[cfg(debug_assertions)]
                    count(&self.at.scroll_work, 2);
                    kernel
                        .compute_layout(root, offer)
                        .map_err(|e| e.to_string())?;
                }
            }
            Ok(())
        }
    }
    pub(super) fn finish_host_commit(&mut self, committed: bool) {
        self.retire_after_commit(committed);
        if committed {
            self.effects(None);
        }
    }

    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub fn binding_stamp_checks(&self) -> usize {
        self.scene.binding_stamp_checks()
    }

    #[inline(always)]
    pub(super) fn publication_layout(&mut self) -> Result<(), String> {
        // The selected drawing engine collects layout effects before pumping its drawers.
        #[cfg(all(exact_canvas_draw, exact_app_calls))]
        if self.draw_surfaces.is_some() {
            return self.layout_input();
        }
        self.layout()
    }
}

impl<S: Answering> Interim<S> {
    pub(super) fn scroll_layout_input(
        &mut self,
        cache: &mut input::ScrollLayout,
    ) -> Result<(), String> {
        #[cfg(not(exact_native))]
        let _ = cache;
        #[cfg(exact_native)]
        if let Some(runner) = &mut self.runner {
            let viewport = self.viewport;
            let stamp = (runner.kernel().layout_stamp(), viewport);
            if cache.0 == Some(stamp)
                && layout_roots(
                    runner,
                    viewport,
                    false,
                    #[cfg(debug_assertions)]
                    &self.at.scroll_work,
                )?
            {
                #[cfg(debug_assertions)]
                count(&self.at.scroll_work, 0);
                return Ok(());
            }
        }
        self.layout_input()?;
        #[cfg(exact_native)]
        if let Some(runner) = &self.runner {
            cache.0 = Some((runner.kernel().layout_stamp(), self.viewport));
        }
        Ok(())
    }

    /// Finish a selected report's layout before reading its scene.
    #[doc(hidden)]
    pub fn image_report_scene<R>(
        &mut self,
        read: impl FnOnce(&Kernel, &Self) -> R,
    ) -> Result<R, String> {
        let mut layout = self.report_layout();
        let result = self.scroll_layout_input(&mut layout);
        self.effects(None);
        result?;
        #[cfg(exact_native)]
        self.keep_report_layout(layout);
        self.image_read(|kernel, _, _| read(kernel, self))
            .ok_or_else(|| "open the image app before taking its scene".into())
    }

    /// Opt this session's lists into row rebinding (LLP 1078) once the host resets
    /// per-view state for renewed images and scroll views.
    pub fn set_row_reuse(&mut self, on: bool) {
        self.at.row_reuse = on;
        if let Some(runner) = &mut self.runner {
            runner.set_row_reuse(on);
        }
    }

    /// Live image and scroll views renewed by row rebinding since the previous read.
    pub fn take_renewed_views(&mut self) -> Vec<Node> {
        let Some(runner) = &self.runner else {
            return Vec::new();
        };
        let kernel = runner.kernel();
        let epoch = kernel.epoch();
        if self.at.renewed_epoch == epoch {
            return Vec::new();
        }
        let prev = self.at.renewed_epoch;
        self.at.renewed_epoch = epoch;
        let Some(receipts) = kernel.receipts_since(prev) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for r in receipts {
            for key in r.renewed {
                if let Some(n) = kernel.node_by_key(key) {
                    if matches!(
                        n.node_type,
                        exact_kernel::NodeType::Image | exact_kernel::NodeType::ScrollView
                    ) {
                        out.push(n.id);
                    }
                }
            }
        }
        out
    }

    /// Safe scroll-offset interval over which active drag/deceleration frames
    /// need not wake the engine (LLP 1172.002 E1/E2).
    pub fn scroll_quiet_interval(&self, node: Node) -> Option<(f64, f64)> {
        let runner = self.runner.as_ref()?;
        let kind = runner.kernel().node(node)?.node_type;
        match kind {
            exact_kernel::NodeType::List => runner.collection_quiet_interval(node),
            exact_kernel::NodeType::ScrollView if !runner.has_scroll_handler(node) => {
                Some((f64::NEG_INFINITY, f64::INFINITY))
            }
            _ => None,
        }
    }

    /// Mark whether subsequent scroll reports originate from active user scrolling or
    /// momentum so off-screen overscan work is bounded per frame and filled at rest.
    pub fn set_scroll_interactive(&mut self, active: bool) {
        #[cfg(exact_native)]
        if active {
            self.at
                .scrolls
                .get_or_insert_with(Default::default)
                .interactive = true;
        } else if let Some(state) = &mut self.at.scrolls {
            state.interactive = false;
        }
        #[cfg(not(exact_native))]
        {
            self.at.scrolls.interactive = active;
        }
    }

    pub(super) fn scroll_fill(
        &self,
        delta: f64,
        port_main: f64,
        step: usize,
    ) -> exact_runner::CollectionFill {
        #[cfg(exact_native)]
        let interactive = self.at.scrolls.as_ref().is_some_and(|s| s.interactive);
        #[cfg(not(exact_native))]
        let interactive = self.at.scrolls.interactive;
        if !interactive || port_main <= 0.0 {
            return exact_runner::CollectionFill::default();
        }
        let jump = delta.abs() >= port_main * 1.5;
        let velocity = if delta > 0.0 {
            1e-3
        } else if delta < 0.0 {
            -1e-3
        } else {
            0.0
        };
        exact_runner::CollectionFill {
            velocity,
            limit: Some(if step == 0 && !jump { 1 } else { 0 }),
            lean: jump,
            ..exact_runner::CollectionFill::default()
        }
    }
}

pub(super) fn shown<S: Answering>(
    engine: &Interim<S>,
    runner: &Runner<S>,
    revision: u64,
    generation: u32,
    input: Event,
) -> Result<Event, Verdict> {
    with_input_facts(runner, engine.at.scene_facts(), |facts| {
        engine
            .scene
            .shown(revision, generation, input, runner.kernel(), facts)
    })
}

// A document continuation can change the live tree before its receipt exists.
#[cold]
pub(super) fn invalidate_unfinished_input<S: Answering>(
    scene: &mut host::Host,
    plan: &Plan,
    runner: Option<&Runner<S>>,
) {
    use exact_plan::{Opcode, StrId};
    let reorder = runner.is_some_and(|r| r.kernel().has_prop(exact_kernel::PropId::ReorderFor));
    let seeks = plan.actions.iter().any(|action| {
        exact_runner::vm::instructions(plan.code(action.body)).any(|ins| {
            ins.is_ok_and(|ins| {
                ins.op == Opcode::Command && plan.str(StrId(ins.args[0] as u32)) == "scrollIntoView"
            })
        })
    });
    if reorder || seeks {
        scene.forget_input_stamp();
    }
}

pub(super) fn retain_input<S: Answering>(
    scene: &mut host::Host,
    runner: &Runner<S>,
    facts: &Facts,
) {
    with_input_facts(runner, *facts, |facts| {
        scene.retain_with(runner.kernel(), facts);
    });
}

#[inline(always)]
pub(super) fn with_input_facts<S: Answering, R>(
    _runner: &Runner<S>,
    facts: Facts<'_>,
    read: impl FnOnce(&Facts<'_>) -> R,
) -> R {
    #[cfg(exact_native)]
    let facts = Facts {
        pressed: Some(&|node| {
            _runner
                .handlers_of(node)
                .contains(&exact_plan::EventKind::Press)
        }),
        ..facts
    };
    read(&facts)
}

#[cfg(exact_native)]
#[inline(never)]
fn layout_roots<S: Answering>(
    runner: &mut Runner<S>,
    viewport: Viewport,
    apply: bool,
    #[cfg(debug_assertions)] work: &std::cell::Cell<[usize; 5]>,
) -> Result<bool, String> {
    let offer = Offer::definite(viewport.width, viewport.height);
    let mut clean = true;
    let (roots, kernel) = runner.layout_inputs();
    for &root in roots {
        #[cfg(debug_assertions)]
        count(work, 1);
        if kernel
            .needs_layout(root, offer)
            .map_err(|e| e.to_string())?
        {
            if apply {
                #[cfg(debug_assertions)]
                count(work, 2);
                kernel
                    .compute_layout(root, offer)
                    .map_err(|e| e.to_string())?;
            } else {
                clean = false;
            }
        }
    }
    Ok(clean)
}

#[cfg(debug_assertions)]
pub(super) fn count(work: &std::cell::Cell<[usize; 5]>, column: usize) {
    let mut counts = work.get();
    counts[column] += 1;
    work.set(counts);
}

impl<S: Answering> Interim<S> {
    /// A refused resize leaves the session as it was. The native check refuses a tree inside
    /// the runner's commit, so nothing it refused was kept; only where a commit stood before a
    /// later step refused (the root font, layout) is the runner's tree answered again at the
    /// previous viewport and laid out there, and a failure of that is journaled.
    pub(super) fn apply_resize(&mut self, viewport: Viewport) -> Verdict {
        let previous = self.viewport;
        let epoch = self.runner.as_ref().map(|r| r.kernel().epoch());
        self.viewport = viewport;
        let Err(refused) = self.layout() else {
            return Verdict::Accepted;
        };
        self.viewport = previous;
        if self.runner.as_ref().map(|r| r.kernel().epoch()) == epoch {
            return Verdict::AppRefused;
        }
        #[cfg(test)]
        if self.resize_seed_keeps_tree() {
            return Verdict::AppRefused;
        }
        if let Err(failed) = self.layout() {
            if let Some(runner) = self.runner.as_mut() {
                runner.log(format!(
                    "a resize refused ({refused}) left the tree it committed: answering the previous viewport again failed: {failed}"
                ));
            }
        }
        Verdict::AppRefused
    }

    /// The seed that keeps a refused resize's tree, restoring the viewport alone.
    #[cfg(test)]
    fn resize_seed_keeps_tree(&self) -> bool {
        #[cfg(exact_native)]
        return self.native_given.seed == native::CoverSeed::KeepTree;
        #[cfg(not(exact_native))]
        false
    }

    pub(super) fn resize_at_recorded_key(
        &mut self,
        viewport: Viewport,
        recorded: Option<Arrival>,
    ) -> (Verdict, Option<Arrival>) {
        let key = recorded.map(Arrival::ms);
        if !host::valid(viewport)
            || key.is_some_and(|ms| !S::Clock::SELECTED || ms > exact_runner::MAX_CLOCK_MS)
        {
            return (Verdict::AppRefused, None);
        }
        let observation = if S::Clock::SELECTED && (viewport != self.viewport || key.is_some()) {
            self.runner
                .as_mut()
                .and_then(|runner| runner.begin_live_input(key, key))
        } else {
            None
        };
        let Some((ms, finish)) = observation else {
            return if key.is_some() {
                (Verdict::AppRefused, None)
            } else {
                (self.apply_resize(viewport), None)
            };
        };
        let previous = self.viewport;
        let verdict = if key.is_some_and(|at| at != ms) {
            Verdict::AppRefused
        } else {
            self.apply_resize(viewport)
        };
        let accepted = verdict == Verdict::Accepted;
        finish(
            self.runner
                .as_mut()
                .expect("sampled resize has an open runner"),
            accepted,
        );
        if !accepted {
            self.viewport = previous;
        }
        let arrival = accepted.then(|| Arrival::try_from(ms).expect("valid resize sample"));
        (verdict, arrival)
    }
}
