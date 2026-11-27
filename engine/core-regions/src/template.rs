//! Identify a keyed text contribution from plan rows before selecting its link.
use super::{Region, TextArm};

use exact_plan::{BindingsId, NodesId, Plan, RegionKind};
pub enum Property {
    Text,
    TestId,
}
pub struct Template {
    arms: Vec<Option<(BindingsId, Option<BindingsId>)>>,
}
impl Template {
    pub fn read(
        p: &Plan,
        node: impl Fn(u8) -> Option<&'static str>,
        property: impl Fn(&exact_plan::BindingsRow) -> Option<Property>,
    ) -> Result<Self, &'static str> {
        let [r] = p.regions.as_slice() else {
            return Err("regions.multiple-or-nested");
        };
        let parent = r.parent.ok_or("regions.container")?;
        if r.arm.is_some() || r.arms.len as usize != p.arms.len() {
            return Err("regions.multiple-or-nested");
        }
        if !matches!(
            (r.kind, r.arms.len),
            (RegionKind::When, 1 | 2) | (RegionKind::Each, 1)
        ) {
            return Err("regions.arm-shape");
        }
        let root = p.node(parent);
        if node(root.node_type) != Some("View")
            || root.arm.is_some()
            || root.parent.is_some()
            || !root.bindings.is_empty()
        {
            return Err("regions.container");
        }
        let mut arms = vec![None; r.arms.len as usize];
        for (i, n) in p.nodes.iter().enumerate() {
            if NodesId(i as u32) == parent {
                continue;
            }
            let arm = n.arm.ok_or("regions.siblings")?;
            if n.parent.is_some() || node(n.node_type) != Some("Text") {
                return Err("regions.arm-shape");
            }
            let mut text = None;
            let mut test_id = None;
            for id in n.bindings.iter() {
                match property(&p.binding(id)) {
                    Some(Property::Text) if text.is_none() => text = Some(id),
                    Some(Property::TestId) if test_id.is_none() => test_id = Some(id),
                    _ => return Err("regions.arm-bindings"),
                }
            }
            if arms[arm.0 as usize]
                .replace((text.ok_or("regions.arm-bindings")?, test_id))
                .is_some()
            {
                return Err("regions.arm-shape");
            }
        }
        Ok(Self { arms })
    }
    pub fn lower(
        self,
        p: &Plan,
        lower: fn(&[u8]) -> Result<Vec<exact_core_eval::Step>, String>,
    ) -> Result<Region, String> {
        let r = &p.regions[0];
        let expr = |b| lower(p.code(p.binding(b).expr));
        let arms = self
            .arms
            .into_iter()
            .map(|arm| {
                arm.map(|(t, id)| {
                    Ok::<_, String>(TextArm {
                        text: expr(t)?,
                        test_id: id.map(expr).transpose()?,
                    })
                })
                .transpose()
            })
            .collect::<Result<_, _>>()?;
        Ok(Region {
            subject: lower(p.code(r.subject))?,
            key: (r.kind == RegionKind::Each)
                .then(|| lower(p.code(r.key)))
                .transpose()?,
            arms,
        })
    }
}
