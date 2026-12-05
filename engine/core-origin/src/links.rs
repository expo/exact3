//! Link-by-use collection entries selected for `engine/core` products (LLP 1210.003 D1, P9).

use exact_collection_api::origin::EditLink;
use exact_plan::collection::{Admission, CollectionPlan, Error as PlanError, SelectCollection};
use std::borrow::Borrow;

type ReadPlan = fn(&[u8], Admission) -> Result<CollectionPlan, PlanError>;

/// Optional collection link entries reached by an `engine/core` product.
#[derive(Clone, Copy, Debug)]
pub struct CollectionLinks {
    read_plan: ReadPlan,
    mapped_fields: bool,
    composite_window: bool,
    served_order: bool,
    projected_order: bool,
}

/// An admitted collection plan paired with its checked `engine/core` link entries.
pub struct SelectedCollection {
    plan: CollectionPlan,
    links: CollectionLinks,
}

impl SelectedCollection {
    pub fn plan(&self) -> &CollectionPlan {
        &self.plan
    }

    pub fn links(&self) -> CollectionLinks {
        self.links
    }
}

impl Borrow<CollectionPlan> for SelectedCollection {
    fn borrow(&self) -> &CollectionPlan {
        self.plan()
    }
}

impl SelectCollection for CollectionLinks {
    type Checked = SelectedCollection;

    fn select(self, plan: CollectionPlan) -> Result<Self::Checked, String> {
        CollectionLinks::select(self, plan)
    }
}

impl CollectionLinks {
    /// Ordinary origin and flat served collections.
    pub const FLAT: Self = Self {
        read_plan: CollectionPlan::decode_flat,
        mapped_fields: false,
        composite_window: false,
        served_order: false,
        projected_order: false,
    };

    pub const fn with_mapped_fields(mut self) -> Self {
        self.read_plan = CollectionPlan::decode_served_extended;
        self.mapped_fields = true;
        self
    }

    pub const fn with_composite_window(mut self) -> Self {
        self.read_plan = CollectionPlan::decode_served_extended;
        self.composite_window = true;
        self
    }

    pub const fn with_served_order(mut self) -> Self {
        self.served_order = true;
        self.with_composite_window()
    }

    pub const fn with_projected_order(mut self) -> Self {
        self.read_plan = CollectionPlan::decode;
        self.projected_order = true;
        self
    }

    pub const fn has_mapped_fields(self) -> bool {
        self.mapped_fields
    }

    pub const fn has_composite_window(self) -> bool {
        self.composite_window
    }

    pub const fn has_served_order(self) -> bool {
        self.served_order
    }

    pub const fn has_projected_order(self) -> bool {
        self.projected_order
    }

    pub fn edit_link(self) -> Option<EditLink> {
        self.projected_order.then_some(EditLink::PROJECTED)
    }

    pub fn decode(
        self,
        envelope: &[u8],
        admission: Admission,
    ) -> Result<CollectionPlan, PlanError> {
        (self.read_plan)(envelope, admission)
    }

    /// Resolve collection links from an admitted declaration (for development hosts).
    pub fn for_plan(decl: &exact_plan::collection::Declaration) -> Self {
        if decl.projected_order().is_some() {
            return Self::FLAT.with_projected_order();
        }
        let links = if decl.has_mapped_fields() {
            Self::FLAT.with_mapped_fields()
        } else {
            Self::FLAT
        };
        if decl.is_in_served_order() {
            links.with_served_order()
        } else if decl.has_composite_key() {
            links.with_composite_window()
        } else {
            links
        }
    }

    pub fn select(self, plan: CollectionPlan) -> Result<SelectedCollection, String> {
        let decl = plan.declaration();
        let served_order = decl.is_in_served_order();
        if self.mapped_fields != decl.has_mapped_fields()
            || self.composite_window != (decl.has_composite_key() || served_order)
            || self.served_order != served_order
            || self.projected_order != decl.projected_order().is_some()
        {
            return Err(format!(
                "collection {:?}: regenerate its product links from the admitted plan",
                decl.name
            ));
        }
        Ok(SelectedCollection { plan, links: self })
    }
}
