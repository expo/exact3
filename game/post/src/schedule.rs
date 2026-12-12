//! Post-chain pass schedule construction, `Producer` dispatch, and optional
//! lit-scene and time-liveness hook tables.

use super::*;

// The boxed producer carries only the draw, schedule and registration its declaration uses.
pub(super) struct RegisteredPost<const MULTI: bool, const LIT: bool>(pub(super) Post);

impl<const MULTI: bool, const LIT: bool> Producer for RegisteredPost<MULTI, LIT> {
    fn step_pipelines(&self) -> Option<&exact_game_render_core::StepPipelines> {
        if MULTI {
            self.0.step_pipelines()
        } else {
            None
        }
    }
    fn scene(&mut self, view: exact_game_core::ViewId, linear: bool) {
        if LIT {
            self.0.scene(view, linear);
        }
    }
    fn sync(&mut self, changes: &Changes<'_>, out: &mut Records<'_>) {
        self.0.sync_with::<LIT>(changes, out);
    }
    fn view_moving(&self, view: exact_game_core::ViewId) -> bool {
        self.0.view_moving(view)
    }
    fn until(&self, view: exact_game_core::ViewId) -> Option<Tick> {
        self.0.time.and_then(|hooks| (hooks.until)(&self.0, view))
    }
    fn forget_view(&mut self, view: exact_game_core::ViewId) {
        self.0.forget_view(view);
    }
    fn report(&self, view: &ViewMath, out: &mut Reported<'_>) {
        self.0.report(view, out);
    }
    fn register(&mut self, r: &mut Registrar<'_>) {
        self.0.register_with::<MULTI, LIT>(r);
    }
    fn schedule(
        &mut self,
        view: exact_game_core::ViewId,
        pixels: [u32; 2],
        reversed: bool,
        skipped: bool,
        has_hud: bool,
    ) -> Option<Vec<ScheduledPass>> {
        self.0
            .schedule_with::<MULTI, LIT>(view, pixels, reversed, skipped, has_hud)
    }
    fn draw(&self, role: Role, pass: &mut Pass<'_>) {
        self.0.draw_with::<MULTI, LIT>(role, pass);
    }
}

impl Producer for Post {
    fn step_pipelines(&self) -> Option<&exact_game_render_core::StepPipelines> {
        self.multi.as_deref()
    }
    #[inline]
    fn into_boxed(self) -> Box<dyn Producer> {
        match self.box_steps.or(self.box_lit) {
            Some(boxed) => boxed(self),
            None => Box::new(RegisteredPost::<false, false>(self)),
        }
    }
    fn register(&mut self, r: &mut Registrar<'_>) {
        match (self.multi.is_some(), self.lit.is_some()) {
            (true, true) => self.register_with::<true, true>(r),
            (true, false) => self.register_with::<true, false>(r),
            (false, true) => self.register_with::<false, true>(r),
            (false, false) => self.register_with::<false, false>(r),
        }
    }
    fn schedule(
        &mut self,
        view: exact_game_core::ViewId,
        pixels: [u32; 2],
        reversed: bool,
        skipped: bool,
        has_hud: bool,
    ) -> Option<Vec<ScheduledPass>> {
        match (self.multi.is_some(), self.lit.is_some()) {
            (true, true) => {
                self.schedule_with::<true, true>(view, pixels, reversed, skipped, has_hud)
            }
            (true, false) => {
                self.schedule_with::<true, false>(view, pixels, reversed, skipped, has_hud)
            }
            (false, true) => {
                self.schedule_with::<false, true>(view, pixels, reversed, skipped, has_hud)
            }
            (false, false) => {
                self.schedule_with::<false, false>(view, pixels, reversed, skipped, has_hud)
            }
        }
    }
    fn draw(&self, role: Role, pass: &mut Pass<'_>) {
        if self.multi.is_some() {
            self.draw_with::<true, true>(role, pass)
        } else {
            self.draw_with::<false, true>(role, pass)
        };
    }
    fn scene(&mut self, view: exact_game_core::ViewId, linear: bool) {
        if let Some(hooks) = self.lit {
            (hooks.scene)(self, view, linear);
        }
    }

    fn sync(&mut self, changes: &Changes<'_>, out: &mut Records<'_>) {
        self.sync_with::<true>(changes, out);
    }
    fn view_moving(&self, view: exact_game_core::ViewId) -> bool {
        self.views
            .get(view.0)
            .is_some_and(|state| state.active.iter().any(|active| active.transitioning))
    }

    fn until(&self, view: exact_game_core::ViewId) -> Option<Tick> {
        self.time.and_then(|hooks| (hooks.until)(self, view))
    }

    fn forget_view(&mut self, view: exact_game_core::ViewId) {
        if let Some(state) = self.views.get_mut(view.0) {
            state.retiring = true;
        }
    }

    fn report(&self, _: &ViewMath, out: &mut Reported<'_>) {
        out.each_effect(|record, payload, phase| {
            self.entries[record.words[0] as usize].report(payload, phase)
        });
    }
}

fn hud_pass() -> ScheduledPass {
    ScheduledPass::color()
        .named("post.hud")
        .screen()
        .color_only()
        .clear(None, false)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn post_schedule<const LIT: bool>(
    count: u32,
    pixels: [u32; 2],
    reversed: bool,
    skipped: bool,
    narrow: bool,
    linear: bool,
    depth: bool,
    has_hud: bool,
    coverage: bool,
) -> Vec<ScheduledPass> {
    const READS: [&[&str]; 3] = [
        &["post.scene", "post.depth"],
        &["post.a", "post.depth"],
        &["post.b", "post.depth"],
    ];
    if count == 0 || skipped {
        return if has_hud {
            vec![ScheduledPass::color(), hud_pass()]
        } else {
            Vec::new()
        };
    }
    let mut passes = Vec::with_capacity(count as usize + 3 + usize::from(has_hud));
    if !LIT || depth {
        passes.push(
            ScheduledPass::depth_only()
                .named("post.depth")
                .target(PassTarget::Depth("post.depth", pixels)),
        );
    }
    let scene = if LIT && linear {
        PassTarget::Linear("post.scene", pixels)
    } else {
        PassTarget::Color("post.scene", pixels)
    };
    let mut colour = ScheduledPass::color().named("post.scene").target(scene);
    if LIT && linear && coverage {
        colour.clear_color = Some([0.; 4]);
    }
    passes.push(colour);
    for n in 0..count as usize {
        // Effect n reads what effect n - 1 wrote, and writes `post.a` or `post.b`
        // in turn; the last writes the view.
        let into = SOURCES[1 + n % 2];
        let pass = ScheduledPass::color()
            .named("post")
            .target(match n + 1 == count as usize {
                true => PassTarget::View,
                false if narrow => PassTarget::Color(into, pixels),
                false => PassTarget::Linear(into, pixels),
            })
            .clear(None, true)
            .reads(if !LIT || depth {
                READS[if n == 0 { 0 } else { 1 + (n - 1) % 2 }]
            } else {
                [&["post.scene"][..], &["post.a"], &["post.b"]]
                    [if n == 0 { 0 } else { 1 + (n - 1) % 2 }]
            })
            .effect(if reversed {
                count - n as u32 - 1
            } else {
                n as u32
            });
        passes.push(pass);
    }
    if LIT && linear {
        passes.push(
            ScheduledPass::color()
                .named("post.encoded")
                .encoded_only()
                .clear(None, false)
                .depth_from(scene),
        );
    }
    if has_hud {
        passes.push(hud_pass());
    }
    passes
}

pub(super) struct LitHooks {
    #[cfg(not(exact_baked_shaders))]
    pub(super) register: fn(&mut [Entry], &mut Registrar<'_>, &mut String, bool),
    #[cfg(exact_baked_shaders)]
    pub(super) register: fn(&mut [Entry], &mut Registrar<'_>),
    pub(super) scene: fn(&mut Post, exact_game_core::ViewId, bool),
    pub(super) sync: fn(&mut ViewState, &[Entry], &mut Records<'_>),
    pub(super) schedule: fn(&ViewState, &[Entry], bool, bool) -> Vec<ScheduledPass>,
}

pub(super) const LIT: LitHooks = LitHooks {
    #[cfg(not(exact_baked_shaders))]
    register: |entries, r, source, copied| {
        let count = entries.len();
        for (number, entry) in entries
            .iter_mut()
            .enumerate()
            .filter(|(_, e)| e.has_colour_only_entry())
        {
            let function = numbered("post_", number, "_effect");
            let variant = count + number;
            source.push_str(&shader_stage::<false>(variant, &function, copied));
            entry.scene_pipelines = Some(effect_pipelines(r, variant, false));
        }
    },
    #[cfg(exact_baked_shaders)]
    register: |entries, r| {
        let count = entries.len();
        for (number, entry) in entries
            .iter_mut()
            .enumerate()
            .filter(|(_, e)| e.has_colour_only_entry())
        {
            let variant = count + number;
            entry.scene_pipelines = Some(effect_pipelines(r, variant, false));
        }
    },
    scene: |post, view, linear| {
        let state = post.state(view);
        if state.linear != linear {
            state.linear = linear;
            state.scheduled = None;
        }
    },
    sync: |state, entries, out| {
        let automatic = state
            .active
            .iter()
            .position(|a| a.owner.ordered_ordinal("exact.post") == Some(u32::MAX));
        if let Some(at) = automatic.filter(|_| !state.linear || state.active.len() > 1) {
            let active = state.active.remove(at);
            out.remove(&active.owner, active.entry as u32);
            out.free_payload(active.payload);
        }
        if state.linear && state.active.is_empty() {
            let entry = entries.iter().position(|e| e.id == ToneMap::ID).unwrap();
            let bytes = encoded(
                &entries[entry].snippet,
                &ToneMap::default(),
                &ToneMap::default(),
            );
            state.active.push(Active {
                owner: Owner::Instance {
                    scope: (u32::MAX, u32::MAX),
                    key: b"\x0a\0\0\0exact.post\xff\xff\xff\xff".as_slice().into(),
                },
                entry,
                payload: out.payload(&bytes),
                bytes,
                transitioning: false,
            });
        }
    },
    schedule: |state, entries, narrow, producer_depth| {
        let (_, pixels, reversed, skipped, has_hud) = state.scheduled.unwrap();
        post_schedule::<true>(
            state.active.len() as u32,
            pixels,
            reversed,
            skipped,
            narrow,
            state.linear,
            !(state.linear || producer_depth)
                || state.active.iter().any(|a| entries[a.entry].depth),
            has_hud,
            state.active.iter().any(|a| entries[a.entry].coverage),
        )
    },
};

pub(super) struct TimeHooks {
    pub(super) register: fn(&mut Registrar<'_>),
    pub(super) until: fn(&Post, exact_game_core::ViewId) -> Option<Tick>,
}

pub(super) const TIME: TimeHooks = TimeHooks {
    register: |r| {
        r.displayed_tick();
        r.deadline();
    },
    until: |post, view| {
        if post.seeded_with(PostSeed::TimeDeadlineDropped) {
            return None;
        }
        let state = post.views.get(view.0)?;
        state
            .active
            .iter()
            .any(|active| post.entries[active.entry].time)
            .then_some(Tick(u64::MAX))
    },
};
