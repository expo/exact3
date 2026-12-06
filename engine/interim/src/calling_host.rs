use super::*;

impl<S: Answering> Calling<S> {
    /// Finish the selected engine's due work before reading a synchronous answer.
    #[doc(hidden)]
    pub fn sync_after_inputs(
        &mut self,
        question: Question,
        settle: impl FnOnce(&mut Interim<S>),
    ) -> Result<Answered, Verdict> {
        let drained = self.drain_posted(Interim::input_event);
        settle(self);
        drained?;
        self.answer_sync(question)
    }

    /// The newest record. Forgetting keeps it available.
    pub fn latest_turn(&self) -> Option<posted::RecordedTurn<S>> {
        self.last_record().map(|turn| self.export_turn(turn))
    }

    /// The newest record's index.
    pub fn latest_turn_index(&self) -> Option<u64> {
        self.last_record().map(|turn| turn.index)
    }

    /// The newest turn's cause, without encoding its writes.
    #[doc(hidden)]
    pub fn latest_turn_cause(&self) -> Option<&Cause<Firing<S>>> {
        self.last_record().map(|turn| &turn.cause)
    }

    /// Each kept record at or after `from`: its index, cause and verdict.
    pub fn call_turn_heads(&self, from: u64) -> impl Iterator<Item = TurnHead<'_, S>> + '_ {
        self.turns_from(from).map(|turn| TurnHead {
            index: turn.index,
            cause: &turn.cause,
            verdict: turn.verdict,
        })
    }

    /// Export turns starting at `from` or the oldest record still kept.
    pub fn call_turns(&self, from: u64) -> impl Iterator<Item = posted::RecordedTurn<S>> + '_ {
        self.turns_from(from).map(|turn| self.export_turn(turn))
    }

    /// Construct the calling engine with the host's resolved-run and paragraph measurer.
    /// The host selects the input handler from its plan, as for the regular constructor.
    #[inline(always)]
    pub fn from_styled_plan_inputs<const INPUTS: bool>(
        plan: &[u8],
        session: u64,
        platform: Box<dyn StyledPlatform>,
        viewport: Viewport,
        links: impl Into<Linked>,
    ) -> Result<Self, String> {
        Self::from_styled_plan_selected::<INPUTS>(
            plan,
            session,
            platform,
            viewport,
            SelectedLinks::for_answers(links.into()),
        )
    }

    /// Construct the calling engine from the product's typed registry.
    #[inline(always)]
    pub fn from_styled_plan_selected<const INPUTS: bool>(
        plan: &[u8],
        session: u64,
        platform: Box<dyn StyledPlatform>,
        viewport: Viewport,
        links: SelectedLinks<S>,
    ) -> Result<Self, String> {
        let plan = links.decode_plan(plan)?;
        Self::from_styled_program::<INPUTS>(plan.into(), session, platform, viewport, links)
    }

    /// [`Self::from_styled_plan_selected`] of a plan an origin admitted, with
    /// the account classification requirement its admission computed: the
    /// boot reads it and computes none ([`exact_runner::Program::admitted`]).
    #[inline(always)]
    pub fn from_styled_plan_admitted<const INPUTS: bool>(
        plan: &[u8],
        needs_account_classification: bool,
        session: u64,
        platform: Box<dyn StyledPlatform>,
        viewport: Viewport,
        links: SelectedLinks<S>,
    ) -> Result<Self, String> {
        let plan = links.decode_plan(plan)?;
        let program = exact_runner::Program::admitted(plan, needs_account_classification);
        Self::from_styled_program::<INPUTS>(program, session, platform, viewport, links)
    }

    #[inline(always)]
    fn from_styled_program<const INPUTS: bool>(
        plan: exact_runner::Program,
        session: u64,
        platform: Box<dyn StyledPlatform>,
        viewport: Viewport,
        links: SelectedLinks<S>,
    ) -> Result<Self, String> {
        let platform: std::rc::Rc<dyn StyledPlatform> = platform.into();
        Interim::planned(
            plan,
            session,
            Box::new(move || Box::new(host::StyledMeasure(platform.clone()))),
            viewport,
            links,
            Interim::select_input::<INPUTS>(Interim::host_input::<INPUTS>()),
        )
        .map(Self)
    }

    /// Construct the calling engine with an unstyled measurer and the selected input handler.
    #[inline(always)]
    pub fn from_plan_inputs<const INPUTS: bool>(
        plan: &[u8],
        session: u64,
        platform: Box<dyn Platform>,
        viewport: Viewport,
        links: impl Into<Linked>,
    ) -> Result<Self, String> {
        Self::from_plan_selected::<INPUTS>(
            plan,
            session,
            platform,
            viewport,
            SelectedLinks::for_answers(links.into()),
        )
    }

    /// Construct the calling engine from the product's typed registry.
    #[inline(always)]
    pub fn from_plan_selected<const INPUTS: bool>(
        plan: &[u8],
        session: u64,
        platform: Box<dyn Platform>,
        viewport: Viewport,
        links: SelectedLinks<S>,
    ) -> Result<Self, String> {
        Interim::calling_with_input(
            plan,
            session,
            platform,
            viewport,
            links,
            Interim::select_input::<INPUTS>(Interim::host_input::<INPUTS>()),
        )
        .map(Self)
    }
}
