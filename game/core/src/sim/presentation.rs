use super::*;

impl Sim {
    /// Audits per-column CoW copy amplification and sparse occupancy (LLP 1183.020 P2).
    pub fn copy_audit(&self) -> CopyAudit {
        let columns = self.column_stats();
        let mut findings = Vec::new();
        for stat in &columns {
            if stat.page_rows == 512 && stat.pages_copied > 0 && stat.copy_amplification() >= 8.0 {
                if let Some(projected) = stat.projected_64_row_bytes() {
                    if stat.bytes_copied >= projected.saturating_mul(2) {
                        findings.push(CopyFinding::HighCopyAmplification {
                            component: stat.name,
                            bytes_copied: stat.bytes_copied,
                            projected_64_row_bytes: projected,
                            amplification: stat.copy_amplification(),
                        });
                    }
                }
            }
            if stat.allocated_pages >= 4
                && stat.live_rows > 0
                && stat.occupancy() < 0.125
                && stat.row_bytes >= 16
            {
                findings.push(CopyFinding::SparseColumn {
                    component: stat.name,
                    live_rows: stat.live_rows,
                    allocated_pages: stat.allocated_pages,
                    occupancy: stat.occupancy(),
                    row_bytes: stat.row_bytes,
                });
            }
        }
        CopyAudit { columns, findings }
    }

    /// Runs the game's `present`: the scopes whose inputs changed since the last
    /// present, and every scope after a load, a restore, or an interrupted present.
    /// An interruption leaves the published looks unchanged and retries whole.
    pub fn present(&mut self, settings: &Settings) -> PresentReport {
        #[cfg(debug_assertions)]
        if settings.prove_present {
            return self.present_all(settings).unwrap_or_else(|e| panic!("{e}"));
        }
        self.present_once(settings)
    }

    fn present_once(&mut self, settings: &Settings) -> PresentReport {
        self.whole();
        let read = Read {
            world: &self.world,
            epochs: &self.epochs,
            recorder: None,
        };
        let report = present::present(
            read,
            &mut self.looks,
            &mut self.scopes,
            settings,
            self.calls.present,
            None,
        );
        #[cfg(debug_assertions)]
        crate::warn::after_present(self, &report);
        report
    }

    /// Presents, then runs every scope into a store of its own and compares. A
    /// difference is a scope that read something it did not declare.
    pub fn present_all(&mut self, settings: &Settings) -> Result<PresentReport, PresentMismatch> {
        let (mut looks, mut scopes) = (self.looks.clone(), self.scopes.clone());
        scopes.settings = None;
        #[cfg(debug_assertions)]
        scopes.faults.set(0);
        #[cfg(all(test, debug_assertions))]
        {
            if self.scopes.faults.get() & (1 << crate::PresentFault::RepackProof as u32) != 0 {
                looks.repack_proof();
            }
            assert!(
                self.looks.storage_matches(&looks),
                "proof clone preserves storage"
            );
        }
        let breaks = self.world.breaks.borrow().clone();
        let report = self.present_once(settings);
        present::present(
            self.read(),
            &mut looks,
            &mut scopes,
            settings,
            self.calls.present,
            Some(breaks),
        );
        match self.looks.first_unlike(&looks) {
            None => Ok(report),
            Some((owner, id)) => {
                let look = self
                    .world
                    .schema
                    .name(id)
                    .map_or(format!("{id:#018x}"), str::to_owned);
                Err(PresentMismatch { owner, look })
            }
        }
    }

    /// Runs the game's `view` for one view, replacing that view's overlay and its
    /// camera. It reads the simulation, so a reader called after each present
    /// runs it there ([`Sim::advance_with`]). A panic as the overlay is replaced
    /// (a look's comparison) leaves it part-way, and the view's next run starts
    /// it over: a consumer of its looks starts over with it.
    pub fn view(&self, view: &mut View, settings: &Settings) -> ViewReport {
        self.whole();
        view.attach(self);
        self.run_view(view, settings, true)
    }

    /// Initializes a view on attachment before advancing, without stepping its rig.
    pub fn prepare_view(&self, view: &mut View, settings: &Settings) {
        self.whole();
        if view.attach(self) {
            self.run_view(view, settings, false);
        }
    }

    fn run_view(&self, view: &mut View, settings: &Settings, step: bool) -> ViewReport {
        let mut tick = view.tick();
        #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
        {
            tick.bake = self.scopes.bake;
        }
        #[cfg(not(all(target_arch = "wasm32", not(debug_assertions))))]
        {
            tick.look_rows = self.scopes.look_rows.as_deref();
        }
        let read_only = self.world.store.read_only();
        (self.calls.view)(&self.read(), &mut tick);
        let run = tick.finish(&self.read(), settings, step);
        drop(read_only);
        let work = self.world.store.work();
        let forget = work.fault(Fault::CameraForgetsBefore);
        view.apply(run, forget, work.fault(Fault::ViewKeepsLooks))
    }

    /// The looks `present` declared.
    pub fn looks(&self) -> &Looks {
        &self.looks
    }

    /// The revision the last present read up to.
    #[cfg(debug_assertions)]
    pub(crate) fn presented(&self) -> crate::Revision {
        self.scopes.since()
    }
}
