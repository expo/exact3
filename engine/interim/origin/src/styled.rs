//! The origin engine whose text the host's styled platform measures, over the product's typed
//! registry.
use super::*;
use exact_engine_interim::SelectedLinks;

impl Collecting {
    /// [`Collecting::new_selected`] with the host's styled measurer, as
    /// [`Calling::from_styled_plan_selected`] constructs: the same check of the links on the
    /// collection plan first. Inlined into the host, so its constant links decide the
    /// runner's and the collection's entries where they are formed.
    #[inline(always)]
    pub fn from_styled_selected<const INPUTS: bool>(
        envelope: &[u8],
        session: u64,
        platform: Box<dyn StyledPlatform>,
        viewport: Viewport,
        links: SelectedLinks<OriginSource>,
        collection: CollectionLinks,
        origin: Origin,
    ) -> Result<Self, String> {
        let plan = collection
            .decode(envelope, Admission::Open)
            .map_err(|e| e.to_string())?;
        let selection = collection.select(plan)?;
        Self::from_styled_selection::<INPUTS>(selection, session, platform, viewport, links, origin)
    }

    /// Open with a checked durable startup selection and the host's styled measurer.
    #[inline(always)]
    pub fn from_styled_selection<const INPUTS: bool>(
        selection: SelectedCollection,
        session: u64,
        platform: Box<dyn StyledPlatform>,
        viewport: Viewport,
        links: SelectedLinks<OriginSource>,
        origin: Origin,
    ) -> Result<Self, String> {
        let inner = |plan: Plan, opened: &CollectionPlan| {
            // The inner plan's check reads no write argument: the collection plan's reads each.
            links.check(opened)?;
            // The window feed adds no resource, fetch or send: the boot reads the requirement
            // the admission computed for `opened`.
            Calling::from_styled_plan_admitted::<INPUTS>(
                &plan.encode(),
                opened.needs_account_classification(),
                session,
                platform,
                viewport,
                links,
            )
        };
        Self::opened_selected(selection, session, viewport, origin, inner)
    }
}

#[cfg(test)]
#[path = "styled_tests.rs"]
mod tests;
