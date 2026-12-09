//! Terminal-only atomic `Plan` live reload for `CoreEngine` (LLP 1211.003 D3).
//!
//! Linked only when a terminal host calls these methods; adds zero fields to `CoreEngine`
//! and zero bytes to non-terminal mobile and web builds (P9).

use super::*;
use exact_core_plan::{CarryReport, PlanRef, TerminalCarry};
use exact_plan::Value;

impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u32>
    CoreEngine<DATA, EDITS, ROUTES, SELECT>
where
    Self: DataPath,
{
    /// Open a newly constructed terminal `CoreEngine` with an initial [`TerminalSurfaceSample`]
    /// seeded before derives and resource questions run (eliminating spurious default-args boot
    /// calls in `Mode::Inline`), returning the captured root slot initializers.
    pub fn open_terminal_with_surface(
        &mut self,
        url: &str,
        surface: TerminalSurfaceSample,
    ) -> Result<Vec<Option<Value>>, String> {
        let carry = TerminalCarry {
            old_plan: self.plan.clone(),
            root_slots: Vec::new(),
            open_modals: Vec::new(),
            settled_resources: Vec::new(),
            surface,
        };
        let (boot_inits, _) = self.open_with_terminal_carry(url, &carry)?;
        Ok(boot_inits)
    }

    /// Force-refresh all mounted resources backed by `sources` (or all non-runner-owned
    /// resources when `sources` is empty) without requiring a dummy `terminal.seq` argument.
    pub fn refresh_terminal_sources(&mut self, sources: &[&str]) -> Result<bool, String> {
        let Some(session) = self.session.as_mut() else {
            return Ok(false);
        };
        let changed = session
            .refresh_terminal_sources(sources)
            .map_err(|e| format!("terminal source refresh failed: {e:?}"))?;
        if changed {
            self.publication.changed(false);
        }
        Ok(changed)
    }

    /// Stage a fresh terminal `CoreEngine` for `new_plan` with session id `next_id`,
    /// carrying runtime-mutated root slots (checking `types_compatible` and `boot_inits`),
    /// route URL (falling back to `"/"` if removed), open modals, synchronous surface sample,
    /// and settled resource values. Leaves `self` untouched on any refusal (P13).
    pub fn reload_terminal_plan(
        &self,
        new_plan: Plan,
        next_id: u64,
        boot_inits: &[Option<Value>],
        surface: TerminalSurfaceSample,
    ) -> Result<(Self, Vec<Option<Value>>, CarryReport), String> {
        let carry = self
            .session
            .as_ref()
            .map(|s| s.extract_terminal_carry(boot_inits, surface.clone()))
            .unwrap_or_else(|| TerminalCarry {
                old_plan: self.plan.clone(),
                root_slots: Vec::new(),
                open_modals: Vec::new(),
                settled_resources: Vec::new(),
                surface,
            });
        let mut staged = self.construct_terminal_sibling(new_plan, next_id)?;
        let current_url = if self.url.is_empty() { "/" } else { &self.url };
        let (new_inits, mut report) = match staged.open_with_terminal_carry(current_url, &carry) {
            Ok(ok) => ok,
            Err(_) if current_url != "/" => {
                let mut fallback =
                    self.construct_terminal_sibling((*staged.plan).clone(), next_id)?;
                let (inits, mut rep) = fallback.open_with_terminal_carry("/", &carry)?;
                rep.route_reset = true;
                staged = fallback;
                (inits, rep)
            }
            Err(err) => return Err(err),
        };
        if staged.url != current_url && current_url != "/" {
            report.route_reset = true;
        }
        Ok((staged, new_inits, report))
    }

    /// Drain all currently live ticket IDs so a terminal host can retire them cleanly via
    /// `CallHandler::on_cancelled` when swapping engines (P14).
    pub fn drain_terminal_live_tickets(&self) -> Vec<Ticket> {
        self.session
            .as_ref()
            .map(|s| s.drain_live_tickets())
            .unwrap_or_default()
    }

    fn construct_terminal_sibling(&self, plan: Plan, id: u64) -> Result<Self, String> {
        let shared = PlanRef::new(plan);
        let plan_ref = &*shared;
        let links = self.links;
        let admitted = Admitted::<DATA, SELECT>::new(shared.clone(), links)?;
        let used = admitted.used();
        if links.routes.is_some() && plan_ref.router.is_some() {
            exact_core_route::canonical_url(plan_ref, None).map_err(|e| e.to_string())?;
        }
        let mut epoch = reply_authority::ReplyEpoch::default();
        let generation = epoch.construction(id).stamp.scene_generation()?;
        let scene = Scene::new(id, generation)?;
        #[cfg(not(exact_native))]
        let scene = match EDITS || ROUTES {
            true => scene.fold_behind(),
            false => scene,
        };
        let choices = SELECT & links.property_mask;
        if ROUTES && choices & exact_core_plan::TABS == 0 && exact_core_plan::tabs(plan_ref) != 0 {
            return Err("routes.tab: regenerate the product links with its tabs".into());
        }
        Ok(Self {
            plan: shared.clone(),
            #[cfg(not(exact_core_no_std))]
            origin: None,
            #[cfg(not(exact_core_no_std))]
            receiver: submit::Receiver::new(epoch.clone()),
            #[cfg(not(exact_core_no_std))]
            development_sites: None,
            #[cfg(all(
                feature = "development",
                not(exact_core_no_std),
                not(exact_core_product)
            ))]
            dev: None,
            reply_epoch: (DATA && exact_core_plan::uses_data(plan_ref, used)).then_some(epoch),
            viewport_points: self.viewport_points,
            viewport: self.viewport,
            dual_screen: self.dual_screen,
            hinge: self.hinge,
            rooted: self.rooted,
            webpage_origin: self.webpage_origin.clone(),
            window_intents: Vec::new(),
            surface_messages: Vec::new(),
            #[cfg(not(exact_core_no_std))]
            app: self.app.clone(),
            #[cfg(not(exact_core_no_std))]
            seen_auth_epoch: self.seen_auth_epoch,
            #[cfg(not(exact_core_no_std))]
            is_primary_window: self.is_primary_window,
            insets: self.insets,
            host_facts: self.host_facts.clone(),
            body: self.body,
            links,
            measure: self.measure.clone(),
            column: self.column,
            session: None,
            closed: None,
            url: String::new(),
            queue: VecDeque::new(),
            turns: Vec::new(),
            forgotten: 0,
            refused: Vec::new(),
            resize_refused: None,
            clock: None,
            boot_clock: 0.,
            #[cfg(not(exact_core_no_std))]
            clock_arm: clock_arm::ClockArm::default(),
            scene,
            generation,
            sites: publication::Sites::new(shared.clone(), used, links)?,
            admitted,
            numbers: Default::default(),
            last: None,
            entries: Default::default(),
            covered: Default::default(),
            #[cfg(exact_tier2_text)]
            layout_driver_override: None,
            #[cfg(exact_tier2_text)]
            tier2_host_handle: None,
            #[cfg(exact_native)]
            covered_headers: Default::default(),
            publication: Default::default(),
            #[cfg(exact_native)]
            held: (0, 0),
            #[cfg(exact_native)]
            native_decision: exact_scene::NativeDecision::default(),
            #[cfg(exact_native)]
            key_receiver_installed: false,
            #[cfg(all(exact_native, not(exact_core_no_std)))]
            dialogs: dialogs::DialogState::default(),
            #[cfg(not(exact_core_no_std))]
            image_intrinsics: Default::default(),
            #[cfg(not(exact_core_no_std))]
            platform_dark: self.platform_dark,
            #[cfg(not(exact_core_no_std))]
            call_refusals: Default::default(),
            #[cfg(not(exact_core_no_std))]
            keep_finished: Default::default(),
            #[cfg(not(exact_core_no_std))]
            settled_calls: Default::default(),
            #[cfg(not(exact_core_no_std))]
            ticket_visits: Default::default(),
            #[cfg(test)]
            seed: Seed::None,
            #[cfg(test)]
            check: None,
            #[cfg(all(test, not(exact_native)))]
            entries_read: Default::default(),
            #[cfg(all(test, not(exact_native)))]
            declarations_read: Default::default(),
            #[cfg(test)]
            coverage: Default::default(),
        })
    }

    fn open_with_terminal_carry(
        &mut self,
        url: &str,
        carry: &TerminalCarry,
    ) -> Result<(Vec<Option<Value>>, CarryReport), String> {
        let routed = ROUTES && self.plan.router.is_some();
        let canonical = match (routed, url) {
            (true, _) => exact_core_route::canonical_url(&self.plan, Some(url))
                .map_err(|r| format!("{r:?}"))?,
            (false, "/") => url.into(),
            _ => return Err(format!("open / for a plan without routes (got {url})")),
        };
        let mut inputs = SessionInputs::with_column(self.scene.session(), self.column)
            .expect("kernel font column");
        inputs.measure = Some(self.measure.clone());
        inputs.body = self.body;
        inputs.viewport_points = self.viewport_points;
        inputs.insets = self.insets;
        let (mut session, boot_inits, report) =
            self.admitted
                .boot_terminal_with_carry(inputs, self.viewport, &canonical, 0., carry)?;
        let Some((canonical, entries)) = routing::projection::<DATA, ROUTES, SELECT>(
            &self.plan,
            &session,
            self.viewport,
            self.dual_screen,
            self.hinge,
        ) else {
            self.closed = after(self.closed.take(), session.take_layout_retirement());
            return Err(format!(
                "{canonical} launches at a location the table refuses"
            ));
        };
        let writes = journal::initial_writes(&self.plan, &session);
        self.entries = entries;
        self.session = Some(session);
        self.url = canonical.clone();
        self.publication.changed(false);
        self.record(Cause::Open(canonical), Verdict::Accepted, writes);
        Ok((boot_inits, report))
    }
}
