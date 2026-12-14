//! Hostless look reporting, frame-demand queries, and presentation target retirement.

use super::*;
use crate::producer::{Pass, Reported, Seen};

/// What a view would draw, as numbers, with no GPU (LLP 1183.001 A13).
#[derive(Clone, Debug, PartialEq)]
#[non_exhaustive]
pub struct LookReport {
    /// The number of ticks run.
    pub tick: Tick,
    pub phase: f32,
    /// The view's size in pixels.
    pub pixels: [u32; 2],
    pixel_grid: Option<([u32; 2], [u32; 4])>,
    /// Each record the view draws, in the order drawn.
    pub seen: Vec<Seen>,
    /// Particle details indexed by their place in `seen`; absent until a reporting kind asks.
    pub particles: Option<Vec<(usize, crate::report::ParticlePlace)>>,
    /// Owners refused before a draw record was allocated.
    pub rejected: Vec<crate::producer::Rejected>,
    pub capacities: Vec<crate::Capacity>,
    /// Full-screen effects in the order this view runs them.
    pub effects: Vec<EffectReport>,
    pub totals: Totals,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EffectReport {
    pub name: &'static str,
    pub parameters: Vec<ParameterReport>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ParameterReport {
    pub name: &'static str,
    pub stepped: bool,
    pub value: [f32; 4],
}

impl LookReport {
    /// Maps a reported surface rectangle to this view's virtual-pixel grid.
    /// A regular view maps to itself.
    pub fn virtual_rect(&self, rect: [f32; 4]) -> [f32; 4] {
        let Some((virtual_size, viewport)) = self.pixel_grid else {
            return rect;
        };
        let (x, y, width, height) = (
            viewport[0] as f32,
            viewport[1] as f32,
            viewport[2] as f32,
            viewport[3] as f32,
        );
        let (virtual_width, virtual_height) = (virtual_size[0] as f32, virtual_size[1] as f32);
        [
            (rect[0] - x) * virtual_width / width,
            (rect[1] - y) * virtual_height / height,
            (rect[2] - x) * virtual_width / width,
            (rect[3] - y) * virtual_height / height,
        ]
    }
}

/// The totals of a look report.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Totals {
    /// Records the view draws, its overlay's included.
    pub records: u64,
    /// Draws a frame of the view issues, through the schedule reported.
    pub draws: u64,
    pub passes: u64,
    /// Bytes the last sync marked for upload.
    pub bytes_uploaded: u64,
}

impl Renderer {
    /// True when a frame now would differ from the last one drawn for this view:
    /// the view was never drawn, a sync changed what it shows since, rows of layers
    /// wait to be written, or something
    /// was between two ticks and the frame drawn was before the later one. A view
    /// is known by its id, whatever else it shares with another.
    ///
    /// # Panics
    /// As [`Renderer::frame`].
    pub fn wants_frame(&self, sim: &Sim, view: &View) -> bool {
        let (seat, _) = self.seat(sim, view);
        if self.fault(RenderFault::PostAlwaysWantsFrame) && !seat.schedule.is_empty() {
            return true;
        }
        if !sim.is_paused()
            && self.deadlines.iter().any(|&(producer, deadline)| {
                deadline(&*self.slots[producer].producer, view.id())
                    .is_some_and(|end| sim.tick() <= end)
            })
        {
            return true;
        }
        if seat.rig_moving || self.writing() {
            return true;
        }
        let same = |drawn: &Stamp| drawn.settled && drawn.epochs == (self.epoch, seat.epoch);
        !seat.stamp.as_ref().is_some_and(same)
    }

    /// The look report's first stage: what a frame of the view at `phase` would
    /// draw, as numbers, with no GPU. It reads what the shaders read (the pose
    /// buffers' two generations, the records, the payloads and the view's matrix)
    /// and changes nothing. Totals cover the stored schedule. A lit frame can
    /// add depth passes when it fits cameras for this view.
    ///
    /// # Panics
    /// As [`Renderer::frame`].
    pub fn report(&self, sim: &Sim, view: &View, phase: f32) -> LookReport {
        self.count_schedule(sim, view, phase, None)
    }

    /// As [`Renderer::report`], of a frame through the passes given: its totals
    /// count the passes and the draws [`Renderer::frame_scheduled`] issues for
    /// them. Reporting validates geometry but does not validate texture bindings.
    pub fn report_scheduled(
        &self,
        sim: &Sim,
        view: &View,
        phase: f32,
        passes: &[ScheduledPass],
    ) -> LookReport {
        self.count_schedule(sim, view, phase, Some(passes))
    }

    fn count_schedule(
        &self,
        sim: &Sim,
        view: &View,
        phase: f32,
        schedule: Option<&[ScheduledPass]>,
    ) -> LookReport {
        let (seat, facts) = self.seat(sim, view);
        let lit = schedule.is_some() || self.post.is_some_and(|(_, h)| h.filter.is_some());
        let passes = schedule.unwrap_or(match seat.schedule.as_slice() {
            [] => &SCHEDULE,
            passes => passes,
        });
        let phased = lit && self.blended.is_some();
        let id = self.id(view);
        let math = self.view_math(&facts, phase);
        if let Some((pixel, grid)) = self
            .pixel
            .as_ref()
            .zip(facts.pixel.filter(|p| p.integer_scale))
        {
            pixel.check_viewports(grid, passes, facts.pixels, math.matrix());
        }
        let pixel_grid = facts.pixel.map(|_| (math.virtual_size(), math.viewport()));
        let pair = |slot: u32| self.poses.drawn_pair(slot);
        let all = self.fault(RenderFault::PassNamesIgnored);
        let mut report = LookReport {
            tick: sim.tick(),
            phase,
            pixels: facts.pixels,
            pixel_grid,
            seen: Vec::new(),
            particles: None,
            rejected: Vec::new(),
            capacities: Vec::new(),
            effects: Vec::new(),
            totals: Totals {
                passes: passes.len() as u64,
                bytes_uploaded: self.last_sync,
                ..Totals::default()
            },
        };
        let current = [None, Some(id)];
        let scopes = self.scopes(&current);
        for slot in &self.slots {
            for scope in scopes.iter() {
                let records = slot.store.len(*scope);
                if records == 0 && !slot.registered.report_empty {
                    continue;
                }
                report.totals.records += u64::from(records);
                let drawing = if records == 0 { &[] } else { passes };
                for pass in drawing
                    .iter()
                    .filter(|pass| !pass.clear_only && slot.registered.draws(pass, all))
                {
                    let mut counted = Pass {
                        view_id: id,
                        view_pixels: facts.pixels,
                        filter: self.post.and_then(|(_, hooks)| hooks.filter),
                        collected: None,
                        store: &slot.store,
                        scope: *scope,
                        registered: &slot.registered,
                        pass,
                        validate_reads: self.fault(RenderFault::ReportFixedSchedule),
                        unchecked: self.fault(RenderFault::UncheckedAllocation),
                        draws: &mut report.totals.draws,
                    };
                    if let Some(hooks) = self.culling {
                        (hooks.report)(self, slot, &mut counted, math.matrix(), phased);
                    } else if let Some((_, blended)) = self.blended.as_ref().filter(|_| lit) {
                        blended.count(slot, &mut counted);
                    } else {
                        slot.producer.draw(pass.role, &mut counted);
                    }
                }
                let mut reported = Reported {
                    store: &slot.store,
                    scope: *scope,
                    pair: &pair,
                    phase,
                    tick: sim.tick(),
                    producer: slot.registered.name,
                    seen: &mut report.seen,
                    particles: &mut report.particles,
                    rejected: &mut report.rejected,
                    capacities: &mut report.capacities,
                    effects: &mut report.effects,
                };
                let report_math = if slot.registered.passes.as_slice() == ["post.hud"] {
                    ViewMath::screen(facts.pixels, facts.scale, phase)
                } else {
                    math
                };
                slot.producer.report(&report_math, &mut reported);
            }
        }
        report
    }

    /// The frame that destroys what the renderer made for a target a view
    /// replaces, as on a resize: its view of the target's texture and, when no
    /// other target is its size, the depth texture of that size. The view keeps
    /// the attachments its schedules named for its next target. A host submits it
    /// before it destroys the texture, and after the frames drawn to it. A view
    /// last drawn to it wants a frame. A view that is going away retires its last
    /// target with [`Renderer::retire_view_target`] instead.
    pub fn retire(&mut self, target: PresentTarget) -> Frame {
        self.retire_target(target, None, false)
    }

    /// The frame that retires a view for good: what [`Renderer::retire`]
    /// destroys for its last target, and every attachment its schedules named
    /// (their textures and texture views, the groups that sample them), and the
    /// multisampled attachments it drew through that no other view did. A host
    /// submits it after the view's last frame, then calls [`Renderer::forget`].
    pub fn retire_view_target(&mut self, target: PresentTarget, view: ViewId) -> Frame {
        self.retire_target(target, Some(view), true)
    }

    /// Retires a replaced presentation target, keeping the view's schedule; the
    /// multisampled attachments the view drew through at the target's size go
    /// when no other view did.
    #[doc(hidden)]
    pub fn retire_resized_view_target(&mut self, target: PresentTarget, view: ViewId) -> Frame {
        self.retire_target(target, Some(view), false)
    }

    fn retire_target(
        &mut self,
        target: PresentTarget,
        view: Option<ViewId>,
        detach: bool,
    ) -> Frame {
        let mut w = self.writer(0);
        let pixels = self.gpu.retire(&mut w, &target);
        let key = Gpu::key(&target).0;
        let clear = |seat: &mut Seat| {
            if seat.stamp.as_ref().is_some_and(|stamp| stamp.target == key) {
                seat.stamp = None;
            }
        };
        if let Some(view) = view {
            if detach {
                self.gpu.detach_named(&mut w, view.0);
                self.gpu.release_msaa(&mut w, view.0, None);
            } else if pixels.is_some() {
                self.gpu.release_msaa(&mut w, view.0, pixels);
            }
            if let Some(seat) = self.seats.get_mut(ViewKey(view)) {
                clear(seat);
                #[cfg(debug_assertions)]
                {
                    self.counters.target_visits += 1;
                }
            }
        } else {
            #[cfg(debug_assertions)]
            let visits = &mut self.counters.target_visits;
            self.seats.for_each_mut(|_, seat| {
                clear(seat);
                #[cfg(debug_assertions)]
                {
                    *visits += 1;
                }
            });
        }
        Frame {
            commands: w.commands,
            bytes: w.bytes,
        }
    }
}
