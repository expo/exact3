//! Sparse read-only overlay deltas over an immutable `&exact_plan::Plan`
//! (`LLP 1228.001` D4.1).
//!
//! Web lowering passes (`auth`, `omit_native_hatch_props`, `grouped`,
//! `viewport_pointer`, `omit_unread_viewport`) record sparse deltas into a
//! [`WebOverlay`] without taking `&mut exact_plan::Plan` or calling
//! `Cow::to_mut()` / `Rows::to_mut()`. When no pass records a delta (the fast
//! path for static/typical apps), [`WebOverlay::effective`] borrows the input
//! plan directly with zero cloning.

use exact_plan::{
    build_view_from_upward, ArmsId, ArmsRow, BindingsId, BindingsRow, Code, ComponentUsesId,
    FetchPartsRow, FetchesRow, NodesId, NodesRow, Plan, PlanView, RegionsId, RegionsRow, Rows,
    SitePlacement, StrId,
};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
};

#[derive(Default)]
pub(crate) struct WebOverlay {
    pub(crate) strings: Vec<String>,
    pub(crate) code: Vec<u8>,
    pub(crate) code_u32_patches: BTreeMap<usize, u32>,
    pub(crate) fetches: Vec<FetchesRow>,
    pub(crate) fetch_parts: Vec<FetchPartsRow>,
    pub(crate) binding_overrides: BTreeMap<u32, BindingsRow>,
    pub(crate) removed_bindings: BTreeSet<u32>,
    pub(crate) region_subject_overrides: BTreeMap<u32, Code>,
    pub(crate) extra_regions: Vec<(RegionsRow, SitePlacement, Vec<ArmsId>)>,
    pub(crate) extra_arms: Vec<ArmsRow>,
    pub(crate) moved_arms: BTreeMap<ArmsId, ArmsId>,
    pub(crate) scale_orders: bool,
    pub(crate) derive_body_overrides: BTreeMap<u32, Code>,
    pub(crate) resource_remap: Option<Vec<Option<u32>>>,
}

impl WebOverlay {
    pub(crate) fn is_empty(&self) -> bool {
        self.strings.is_empty()
            && self.code.is_empty()
            && self.code_u32_patches.is_empty()
            && self.fetches.is_empty()
            && self.fetch_parts.is_empty()
            && self.binding_overrides.is_empty()
            && self.removed_bindings.is_empty()
            && self.region_subject_overrides.is_empty()
            && self.extra_regions.is_empty()
            && self.extra_arms.is_empty()
            && self.moved_arms.is_empty()
            && !self.scale_orders
            && self.derive_body_overrides.is_empty()
            && self.resource_remap.is_none()
    }

    pub(crate) fn str<'a>(&'a self, base: &'a Plan, id: StrId) -> &'a str {
        let idx = id.0 as usize;
        if idx < base.strings.len() {
            base.str(id)
        } else {
            &self.strings[idx - base.strings.len()]
        }
    }

    pub(crate) fn intern(&mut self, base: &Plan, text: &str) -> StrId {
        if let Some(i) = base.strings.iter().position(|s| s == text) {
            return StrId(i as u32);
        }
        if let Some(i) = self.strings.iter().position(|s| s == text) {
            return StrId((base.strings.len() + i) as u32);
        }
        let id = (base.strings.len() + self.strings.len()) as u32;
        self.strings.push(text.to_owned());
        StrId(id)
    }

    pub(crate) fn push_code(&mut self, base: &Plan, bytes: &[u8]) -> Code {
        let offset = (base.code.len() + self.code.len()) as u32;
        self.code.extend_from_slice(bytes);
        Code {
            offset,
            len: bytes.len() as u32,
        }
    }

    pub(crate) fn code<'a>(&'a self, base: &'a Plan, c: Code) -> &'a [u8] {
        let start = c.offset as usize;
        let end = start + c.len as usize;
        if end <= base.code.len() {
            &base.code[start..end]
        } else {
            let rel = start - base.code.len();
            &self.code[rel..rel + c.len as usize]
        }
    }

    pub(crate) fn binding(&self, base: &Plan, id: BindingsId) -> BindingsRow {
        self.binding_overrides
            .get(&id.0)
            .copied()
            .unwrap_or_else(|| base.binding(id))
    }

    pub(crate) fn fetch_named(&self, base: &Plan, name: &str) -> bool {
        base.fetch_named(name).is_some()
            || self
                .fetches
                .iter()
                .any(|f| self.str(base, base.sources[f.source.0 as usize].name) == name)
    }

    /// Borrow `base` directly when no deltas were recorded; otherwise produce a
    /// freshly constructed `Plan` merging `base` + `self` without mutating `base`
    /// or calling `to_mut()`.
    pub(crate) fn effective<'a>(&self, base: &'a Plan) -> Cow<'a, Plan> {
        if self.is_empty() {
            return Cow::Borrowed(base);
        }
        Cow::Owned(self.materialize(base))
    }

    pub(crate) fn materialize(&self, base: &Plan) -> Plan {
        let mut plan = base.clone();

        if !self.strings.is_empty() {
            plan.strings.extend(self.strings.iter().cloned());
        }

        if !self.code.is_empty() || !self.code_u32_patches.is_empty() {
            let mut buf = Vec::with_capacity(base.code.len() + self.code.len());
            buf.extend_from_slice(&base.code);
            buf.extend_from_slice(&self.code);
            for (&offset, &val) in &self.code_u32_patches {
                buf[offset..offset + 4].copy_from_slice(&val.to_le_bytes());
            }
            plan.code = Cow::Owned(buf);
        }

        if !self.fetch_parts.is_empty() {
            plan.fetch_parts.extend(self.fetch_parts.iter().cloned());
        }
        if !self.fetches.is_empty() {
            plan.fetches.extend(self.fetches.iter().cloned());
        }

        if !self.binding_overrides.is_empty() || !self.removed_bindings.is_empty() {
            let removed: Vec<u32> = self.removed_bindings.iter().copied().collect();
            let mut bindings = Vec::with_capacity(base.bindings.len() - removed.len());
            for (i, row) in base.bindings.iter().enumerate() {
                let idx = i as u32;
                if self.removed_bindings.contains(&idx) {
                    continue;
                }
                bindings.push(self.binding_overrides.get(&idx).copied().unwrap_or(row));
            }
            plan.bindings = Rows::from(bindings);

            if !removed.is_empty() {
                let remap = |at: u32| at - removed.partition_point(|&index| index < at) as u32;
                let nodes: Vec<NodesRow> = plan
                    .nodes
                    .iter()
                    .map(|mut n| {
                        let start = remap(n.bindings.start);
                        n.bindings.len = remap(n.bindings.start + n.bindings.len) - start;
                        n.bindings.start = start;
                        n
                    })
                    .collect();
                for look in &mut plan.looks {
                    let start = remap(look.bindings.start);
                    look.bindings.len = remap(look.bindings.start + look.bindings.len) - start;
                    look.bindings.start = start;
                }
                plan.nodes = Rows::from(nodes);
            }
        }

        for (&id, &subject) in &self.region_subject_overrides {
            plan.regions[id as usize].subject = subject;
        }
        if !self.extra_regions.is_empty() {
            plan.regions
                .extend(self.extra_regions.iter().map(|(r, _, _)| r.clone()));
        }
        if !self.extra_arms.is_empty() {
            plan.arms.extend(self.extra_arms.iter().cloned());
        }
        if self.scale_orders || !self.extra_regions.is_empty() || !self.moved_arms.is_empty() {
            let view = PlanView::new(base);
            let mut node_sites: Vec<SitePlacement> = (0..base.nodes.len())
                .map(|i| {
                    let id = NodesId(i as u32);
                    SitePlacement {
                        parent: view.node_parent(id),
                        arm: view.node_arm(id),
                        order: view.node_order(id),
                    }
                })
                .collect();
            let mut region_sites: Vec<(SitePlacement, Vec<ArmsId>)> = (0..base.regions.len())
                .map(|i| {
                    let id = RegionsId(i as u32);
                    (
                        SitePlacement {
                            parent: view.region_parent(id),
                            arm: view.region_arm(id),
                            order: view.region_order(id),
                        },
                        view.region_arms(id).to_vec(),
                    )
                })
                .collect();
            let mut use_sites: Vec<SitePlacement> = (0..base.component_uses.len())
                .map(|i| {
                    let id = ComponentUsesId(i as u32);
                    SitePlacement {
                        parent: view.component_use_parent(id),
                        arm: view.component_use_arm(id),
                        order: view.component_use_order(id),
                    }
                })
                .collect();
            if self.scale_orders {
                for p in &mut node_sites {
                    p.order *= 2;
                }
                for (p, _) in &mut region_sites {
                    p.order *= 2;
                }
                for p in &mut use_sites {
                    p.order *= 2;
                }
            }
            for (_, place, arms) in &self.extra_regions {
                region_sites.push((*place, arms.clone()));
            }
            if !self.moved_arms.is_empty() {
                for p in &mut node_sites {
                    if let Some(&next) = p.arm.and_then(|id| self.moved_arms.get(&id)) {
                        p.arm = Some(next);
                    }
                }
                for (p, _) in &mut region_sites {
                    if let Some(&next) = p.arm.and_then(|id| self.moved_arms.get(&id)) {
                        p.arm = Some(next);
                    }
                }
                for p in &mut use_sites {
                    if let Some(&next) = p.arm.and_then(|id| self.moved_arms.get(&id)) {
                        p.arm = Some(next);
                    }
                }
            }
            plan.view = Rows::from(build_view_from_upward(
                &node_sites,
                &region_sites,
                &use_sites,
            ));
        }

        for (&id, &body) in &self.derive_body_overrides {
            plan.derives[id as usize].body = body;
        }

        if let Some(map) = &self.resource_remap {
            let mut kept = Vec::with_capacity(plan.resources.len());
            for (id, mut row) in plan.resources.into_iter().enumerate() {
                if map[id].is_none() {
                    continue;
                }
                if let Some(ph) = &mut row.placeholder {
                    ph.0 = map[ph.0 as usize].expect("placeholder resource retained");
                }
                kept.push(row);
            }
            plan.resources = kept;
            for row in &mut plan.mutation_refreshes {
                row.resource.0 = map[row.resource.0 as usize].expect("refresh resource retained");
            }
        }

        plan
    }
}

pub(crate) fn lower_stage_a<'a>(
    compiled: &'a Plan,
    manifest: &serde_json::Value,
) -> Result<Cow<'a, Plan>, Box<crate::Diagnostic>> {
    let mut overlay = WebOverlay::default();
    crate::admission::auth::lower(compiled, &mut overlay, manifest);
    crate::admission::authored_data(manifest)?;
    crate::admission::omit_native_hatch_props(compiled, &mut overlay);
    crate::grouped::neutral(compiled, &mut overlay);
    Ok(overlay.effective(compiled))
}

pub(crate) fn lower_stage_bc<'a>(
    stage_a: &'a Plan,
    fragment: bool,
    census: &mut crate::census::Census,
) -> (crate::grouped::PointerChecks, Cow<'a, Plan>) {
    let (grouped_pointer, overlay_b) = if !fragment {
        let grouped = crate::grouped::pointer_checks(stage_a);
        let (pointer, overlay) = crate::viewport_pointer::lower(stage_a);
        census.pointer = pointer;
        (grouped, overlay)
    } else {
        (
            crate::grouped::PointerChecks::default(),
            WebOverlay::default(),
        )
    };
    let stage_b = overlay_b.effective(stage_a);
    let overlay_c = crate::resource::sources::omit_unread_viewport(&stage_b);
    let stage_c = match (stage_b, overlay_c.is_empty()) {
        (Cow::Borrowed(base), true) => Cow::Borrowed(base),
        (Cow::Owned(plan), true) => Cow::Owned(plan),
        (stage_b, false) => Cow::Owned(overlay_c.materialize(&stage_b)),
    };
    (grouped_pointer, stage_c)
}
