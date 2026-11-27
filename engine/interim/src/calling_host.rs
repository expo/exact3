use super::*;

impl<S: Answering> Calling<S> {
    /// The latest engine turn, without reading the retained journal.
    pub fn latest_turn(&self) -> Option<&RetainedTurn<S>> {
        self.turns.last()
    }

    /// The retained turns from `from`, borrowed by the development call listener.
    pub fn call_turns(&self, from: u64) -> &[RetainedTurn<S>] {
        self.turns.get(from as usize..).unwrap_or_default()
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
        let platform: std::rc::Rc<dyn StyledPlatform> = platform.into();
        let plan = Plan::decode(plan).map_err(|e| e.to_string())?;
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
