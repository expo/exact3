//! Collection entries emitted from the plan's declaration.
use super::*;
use records::origin::EditLink;

pub(super) type CheckWindow =
    fn(&records::source::Plan, records::CollectionId, &[records::Presented]) -> bool;
pub(super) type ReadPlan =
    fn(&[u8], Admission) -> Result<CollectionPlan, exact_plan::collection::Error>;

pub(super) struct Ranked {
    pub(super) check_window: CheckWindow,
    pub(super) prepare: fn(
        &records::Collection<'_>,
        u32,
    ) -> Result<records::source::Plan, records::source::PlanRefusal>,
    pub(super) convert: served::ConvertRows,
}

pub(super) struct Projected {
    pub(super) runner: &'static ProjectedOrderLinks,
    interim: EditLink,
}

/// The optional entries a product with a collection can reach.
#[derive(Clone, Copy)]
pub struct CollectionLinks {
    pub(super) read_plan: ReadPlan,
    pub(super) decode_mapped: Option<served::DecodeMapped>,
    pub(super) window: Option<&'static WindowLinks>,
    pub(super) ranked: Option<&'static Ranked>,
    pub(super) projected: Option<&'static Projected>,
}

/// An admitted collection plan paired with the entries checked against its declaration.
pub struct SelectedCollection {
    pub(super) plan: CollectionPlan,
    pub(super) links: CollectionLinks,
}

impl SelectedCollection {
    /// The plan used to build the catalog and open the engine.
    pub fn plan(&self) -> &CollectionPlan {
        &self.plan
    }
}

impl std::borrow::Borrow<CollectionPlan> for SelectedCollection {
    fn borrow(&self) -> &CollectionPlan {
        self.plan()
    }
}

impl exact_plan::collection::SelectCollection for CollectionLinks {
    type Checked = SelectedCollection;

    fn select(self, plan: CollectionPlan) -> Result<Self::Checked, String> {
        CollectionLinks::select(self, plan)
    }
}

impl CollectionLinks {
    /// The entries for ordinary origin and flat served collections.
    pub const FLAT: Self = Self {
        read_plan: CollectionPlan::decode_flat,
        decode_mapped: None,
        window: None,
        ranked: None,
        projected: None,
    };

    /// Select the decoder of a reply with mapped fields.
    pub const fn with_mapped_fields(mut self) -> Self {
        self.read_plan = CollectionPlan::decode_served_extended;
        self.decode_mapped = Some(served::Served::decode_mapped);
        self
    }

    /// Select checked projection of a two-field window.
    pub const fn with_composite_window(mut self) -> Self {
        self.read_plan = CollectionPlan::decode_served_extended;
        self.window = Some(&WindowLinks::EXTENDED);
        self
    }

    /// Select checked projection and port validation of a served-position window.
    pub const fn with_served_order(mut self) -> Self {
        self.ranked = Some(&Ranked {
            check_window: records::source::Plan::served_window,
            prepare: records::source::Plan::with_served_position,
            convert: |plan, rows| plan.convert(rows),
        });
        self.with_composite_window()
    }

    /// Select the fold, window checks, and store edit for a projected origin order.
    pub const fn with_projected_order(mut self) -> Self {
        self.read_plan = CollectionPlan::decode;
        self.projected = Some(&Projected {
            runner: &ProjectedOrderLinks::PROJECTED,
            interim: EditLink::PROJECTED,
        });
        self
    }

    /// The entry for a host opening the interim store with these collection links.
    pub fn interim_edit(self) -> Option<EditLink> {
        self.projected.map(|links| links.interim)
    }

    /// Decode the collection envelope with this product's reader.
    pub fn decode(
        self,
        envelope: &[u8],
        admission: Admission,
    ) -> Result<CollectionPlan, exact_plan::collection::Error> {
        (self.read_plan)(envelope, admission)
    }

    /// Pair an admitted plan with its product links, refusing a mismatched selection.
    pub fn select(self, plan: CollectionPlan) -> Result<SelectedCollection, String> {
        self.check(plan.declaration())?;
        Ok(SelectedCollection { plan, links: self })
    }

    /// Whether a host should select its store's projected-order entries.
    pub const fn has_projected_order(self) -> bool {
        self.projected.is_some()
    }

    /// A development host resolves entries as it loads each admitted plan.
    pub fn for_plan(declaration: &Declaration) -> Self {
        if declaration.has_projected_order() {
            return Self::FLAT.with_projected_order();
        }
        let links = if declaration.has_mapped_fields() {
            Self::FLAT.with_mapped_fields()
        } else {
            Self::FLAT
        };
        if declaration.is_in_served_order() {
            links.with_served_order()
        } else if declaration.has_composite_key() {
            links.with_composite_window()
        } else {
            links
        }
    }

    pub(super) fn check(self, declaration: &Declaration) -> Result<(), String> {
        let served_order = declaration.is_in_served_order();
        if self.decode_mapped.is_some() != declaration.has_mapped_fields()
            || self.window.is_some() != (declaration.has_composite_key() || served_order)
            || self.ranked.is_some() != served_order
            || self.has_projected_order() != declaration.has_projected_order()
        {
            return Err(format!(
                "collection {:?}: regenerate its product links from the admitted plan",
                declaration.name
            ));
        }
        Ok(())
    }
}
