//! Compiled-once component helper lookups and validator (`LLP 1243.002` D1).

use super::{
    ActionsId, ComponentDefFramesRow, ComponentDefsId, ComponentUseFramesRow, ComponentUsesId,
    Plan, PlanError, RegionsId,
};
use alloc::collections::BTreeMap;
use alloc::{vec, vec::Vec};

impl Plan {
    /// Whether `region` is a synthetic arm carrier for a component def or a component use's
    /// slot fill (`LLP 1243.002` D1).
    pub fn is_component_region(&self, region: RegionsId) -> bool {
        self.component_defs
            .iter()
            .any(|d| self.arm(d.arm).region == region)
            || self.component_use_frames.iter().any(|uf| {
                uf.slot_arm
                    .is_some_and(|arm| self.arm(arm).region == region)
            })
    }

    /// If `action` is an action-prop placeholder of a framed component def, return `(def, index)`.
    pub fn component_action_prop(&self, action: ActionsId) -> Option<(ComponentDefsId, u32)> {
        self.component_def_frames.iter().find_map(|df| {
            let k = action.0.checked_sub(df.action_props.start)?;
            (k < df.action_props.len).then_some((df.def, k))
        })
    }

    /// Look up the [`ComponentDefFramesRow`] for `def`, if `def` is framed.
    pub fn def_frame(&self, def: ComponentDefsId) -> Option<&ComponentDefFramesRow> {
        self.component_def_frames.iter().find(|df| df.def == def)
    }

    /// Look up the [`ComponentUseFramesRow`] for `use_id`, if any.
    pub fn use_frame(&self, use_id: ComponentUsesId) -> Option<&ComponentUseFramesRow> {
        self.component_use_frames
            .iter()
            .find(|uf| uf.use_id == use_id)
    }

    /// If `derive` is a value-prop placeholder of a compiled component def, return `(def, index)`.
    pub fn component_prop(&self, derive: u32) -> Option<(ComponentDefsId, u32)> {
        self.component_defs.iter().enumerate().find_map(|(i, d)| {
            let k = derive.checked_sub(d.props.start)?;
            (k < d.props.len).then_some((ComponentDefsId(i as u32), k))
        })
    }

    pub(crate) fn validate_components(&self) -> Result<(), PlanError> {
        let bad = |table, row, field| PlanError::BadReference {
            table,
            row: row as u32,
            field,
        };
        for (i, d) in self.component_defs.iter().enumerate() {
            if d.props
                .iter()
                .any(|p| !self.derive(p).unsettled || self.derive(p).owner != Some(d.arm))
            {
                return Err(bad("component_defs", i, "props"));
            }
        }
        // Determine whether this plan uses Slice-B framed component tables (which allow
        // nested DAG `component_uses` up to depth 16 and `component_slots`).
        let framed = self.uses_frames_format();
        for (i, d) in self.component_defs.iter().enumerate() {
            let region = self.region(self.arm(d.arm).region);
            if region.parent.is_some() || region.arm.is_some() {
                return Err(bad("component_defs", i, "arm"));
            }
        }
        // Map carrier region -> ComponentDefsId for O(1) DAG edge collection,
        // and slot_arm region -> owning `component_uses` row so `component_slots`
        // inside a nested use's `slot_arm` walk back up to the enclosing `def`.
        let mut carrier_to_def = BTreeMap::new();
        for (i, d) in self.component_defs.iter().enumerate() {
            carrier_to_def.insert(self.arm(d.arm).region, ComponentDefsId(i as u32));
        }
        let mut slot_region_to_use = BTreeMap::new();
        for (i, uf) in self.component_use_frames.iter().enumerate() {
            if let Some(arm) = uf.slot_arm {
                let region_id = self.arm(arm).region;
                let region = self.region(region_id);
                if region.parent.is_some() || region.arm.is_some() {
                    return Err(bad("component_use_frames", i, "slot_arm"));
                }
                slot_region_to_use.insert(region_id, uf.use_id);
            }
        }
        let mut def_edges: Vec<Vec<usize>> = vec![Vec::new(); self.component_defs.len()];
        for (i, u) in self.component_uses.iter().enumerate() {
            if u.args.len != self.component_def(u.def).props.len {
                return Err(bad("component_uses", i, "args"));
            }
            let (mut node, mut arm) = (u.parent, u.arm);
            let mut enclosing_def = None;
            loop {
                if let Some(n) = node {
                    (node, arm) = (self.node(n).parent, self.node(n).arm);
                } else if let Some(a) = arm {
                    let region = self.arm(a).region;
                    if let Some(&owner_def) = carrier_to_def.get(&region) {
                        if !framed {
                            return Err(bad("component_uses", i, "arm"));
                        }
                        enclosing_def = Some(owner_def);
                        break;
                    }
                    if let Some(&owner_use) = slot_region_to_use.get(&region) {
                        let parent_u = self.component_use(owner_use);
                        (node, arm) = (parent_u.parent, parent_u.arm);
                        continue;
                    }
                    (node, arm) = (self.region(region).parent, self.region(region).arm);
                } else {
                    break;
                }
            }
            if let Some(parent_def) = enclosing_def {
                def_edges[parent_def.0 as usize].push(u.def.0 as usize);
            }
        }
        if framed {
            // 3-color DFS checking acyclicity and max nesting depth <= 16 (`LLP 1243.002` D1).
            let n = self.component_defs.len();
            let mut color = vec![0u8; n];
            let mut depth = vec![0usize; n];
            fn visit_dag(
                u: usize,
                edges: &[Vec<usize>],
                color: &mut [u8],
                depth: &mut [usize],
            ) -> Result<usize, usize> {
                if color[u] == 1 {
                    return Err(u);
                }
                if color[u] == 2 {
                    return Ok(depth[u]);
                }
                color[u] = 1;
                let mut best = 1usize;
                for &v in &edges[u] {
                    let d = visit_dag(v, edges, color, depth)? + 1;
                    if d > 16 {
                        return Err(u);
                    }
                    if d > best {
                        best = d;
                    }
                }
                color[u] = 2;
                depth[u] = best;
                Ok(best)
            }
            for i in 0..n {
                if color[i] == 0 {
                    if let Err(at) = visit_dag(i, &def_edges, &mut color, &mut depth) {
                        return Err(bad("component_defs", at, "arm"));
                    }
                }
            }
            for (i, df) in self.component_def_frames.iter().enumerate() {
                let def_arm = self.component_def(df.def).arm;
                if df.slots.iter().any(|s| self.slot(s).owner != Some(def_arm)) {
                    return Err(bad("component_def_frames", i, "slots"));
                }
            }
            for (i, uf) in self.component_use_frames.iter().enumerate() {
                let u = self.component_use(uf.use_id);
                let expected = self
                    .component_def_frames
                    .iter()
                    .find(|df| df.def == u.def)
                    .map_or(0, |df| df.action_props.len);
                if uf.action_args.len != expected {
                    return Err(bad("component_use_frames", i, "action_args"));
                }
            }
            for (i, sl) in self.component_slots.iter().enumerate() {
                let def_arm = self.component_def(sl.def).arm;
                let def_region = self.arm(def_arm).region;
                let (mut node, mut arm) = (sl.parent, sl.arm);
                let mut inside_def = false;
                loop {
                    if let Some(n) = node {
                        (node, arm) = (self.node(n).parent, self.node(n).arm);
                    } else if let Some(a) = arm {
                        let region = self.arm(a).region;
                        if region == def_region {
                            inside_def = true;
                            break;
                        }
                        if let Some(&owner_use) = slot_region_to_use.get(&region) {
                            let parent_u = self.component_use(owner_use);
                            (node, arm) = (parent_u.parent, parent_u.arm);
                            continue;
                        }
                        (node, arm) = (self.region(region).parent, self.region(region).arm);
                    } else {
                        break;
                    }
                }
                if !inside_def {
                    return Err(bad("component_slots", i, "def"));
                }
            }
        }
        Ok(())
    }
}
