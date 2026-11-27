//! Canvas inputs owned by the engine's asynchronous drawer.
use super::super::{DataSource, Runner, RunnerError, RunnerSelection, Seed};
use crate::SurfaceUpdate;
use exact_kernel::Kernel;
use exact_plan::Plan;
use std::collections::BTreeSet;

pub(in crate::runner) struct Selected {
    drawers: BTreeSet<String>,
    updates: Vec<SurfaceUpdate>,
    #[cfg(exact_native)]
    cancel: bool,
    #[cfg(all(exact_native, debug_assertions))]
    handler_sites: std::cell::Cell<usize>,
}

impl Selected {
    pub(in crate::runner) fn from_seed(seed: Seed<'_>) -> Option<Self> {
        let Seed::CanvasDraws(drawers) = seed else {
            return None;
        };
        Some(Self {
            drawers: drawers.clone(),
            updates: Vec::new(),
            #[cfg(exact_native)]
            cancel: false,
            #[cfg(all(exact_native, debug_assertions))]
            handler_sites: Default::default(),
        })
    }

    pub(super) fn partition(&mut self, updates: Vec<SurfaceUpdate>) -> Vec<SurfaceUpdate> {
        let mut gpu = Vec::new();
        for update in updates {
            if self.drawers.contains(&update.name) {
                self.updates.push(update);
            } else {
                gpu.push(update);
            }
        }
        gpu
    }
}

impl<D: DataSource> Runner<D> {
    /// Boot with the external drawer roster selected by the host, so the first mount
    /// and later updates go to the same owner. The remainder goes to the GPU consumer.
    pub fn boot_with_canvas_draws(
        links: impl Into<RunnerSelection<D>>,
        plan: Plan,
        data: D,
        kernel: Kernel,
        viewport: crate::Viewport,
        url: &str,
        drawers: &BTreeSet<String>,
    ) -> Result<Self, RunnerError> {
        let mut links = links.into();
        links.links.canvas = None;
        Self::boot_inner(
            links,
            plan,
            data,
            kernel,
            Seed::CanvasDraws(drawers),
            Vec::new(),
            Default::default(),
            viewport,
            url,
        )
    }

    /// Drain only the selected 2D drawer's committed surface updates.
    pub fn take_draw_surface_updates(&mut self) -> Vec<SurfaceUpdate> {
        self.selected_draws
            .as_mut()
            .map_or_else(Vec::new, |draws| std::mem::take(&mut draws.updates))
    }

    #[cfg(all(exact_native, debug_assertions))]
    pub(in crate::runner) fn count_canvas_handler_site(&self) {
        if let Some(draws) = &self.selected_draws {
            draws.handler_sites.update(|visits| visits + 1);
        }
    }

    /// The runner's actual site visits while enumerating native handlers.
    #[cfg(all(exact_native, debug_assertions))]
    pub fn canvas_native_handler_sites(&self) -> usize {
        self.selected_draws
            .as_ref()
            .map_or(0, |draws| draws.handler_sites.get())
    }

    /// Dispatch a native cancellation under the selected drawing engine's commit gate.
    #[cfg(exact_native)]
    pub fn dispatch_canvas_cancel(
        &mut self,
        view: exact_kernel::ViewId,
    ) -> Result<exact_kernel::CommitReceipt, RunnerError> {
        let Some(draws) = &mut self.selected_draws else {
            return Err(RunnerError::InvalidValue {
                event: "cancel",
                reason: "select the canvas drawer roster before dispatching a canvas cancel".into(),
            });
        };
        draws.cancel = true;
        let asked = self.asked().clone();
        let scrolls = self.into_view.len();
        let result = self.dispatch(view, super::super::Event::Cancel);
        self.selected_draws
            .as_mut()
            .expect("selected drawers")
            .cancel = false;
        if result.is_err() {
            self.restore_canvas_asked(asked);
            self.into_view.truncate(scrolls);
        }
        result
    }

    #[cfg(exact_native)]
    pub(in crate::runner) fn check_canvas_cancel(
        &mut self,
        from: usize,
    ) -> Result<(), RunnerError> {
        let guarded = self
            .selected_draws
            .as_mut()
            .is_some_and(|draws| std::mem::take(&mut draws.cancel));
        if guarded {
            if let Some(command) = self.commands[from..]
                .iter()
                .find(|c| c.name != "preventDefault")
            {
                return Err(RunnerError::InvalidValue {
                    event: "cancel",
                    reason: format!(
                        "native cancel command `{}` needs a platform carrier; remove it or implement that carrier",
                        command.name
                    ),
                });
            }
        }
        Ok(())
    }
}
