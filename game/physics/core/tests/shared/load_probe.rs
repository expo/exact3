use super::*;
#[derive(Default, Debug, Clone, Copy, PartialEq)]
pub(crate) enum Condition {
    #[default]
    Actual,
    Differential,
    Soft,
    Hard,
}

#[derive(Default)]
pub(crate) struct LoadProbe {
    pub(crate) condition: Condition,
    pub(super) residual_bias: Option<f32>,
    pub(crate) pair: Option<[u32; 2]>,
    pub(crate) hard: Option<bool>,
    pub(super) free_depth: f32,
    pub(super) drifts: Vec<f32>,
}

impl LoadProbe {
    pub(crate) fn clear_tick(&mut self) {
        self.hard = None;
        self.free_depth = 0.;
        self.drifts.clear();
    }

    pub(crate) fn before_drift(&mut self, bodies: &mut [crate::Body], h: f32) {
        if let Some(bias) = self.residual_bias {
            for body in bodies.iter_mut().filter(|body| body.dynamic()) {
                body.v.y = body.v.y.max(bias);
            }
        }
        let Some(keys) = self.pair else { return };
        let [Some(a), Some(b)] = keys.map(|k| bodies.iter().find(|b| b.id.index == k)) else {
            return;
        };
        let travel = h * (a.v.y - b.v.y);
        self.drifts.push(travel);
        self.free_depth = self.free_depth.max(1. - (b.p.y - a.p.y) + travel);
    }

    pub(crate) fn hard_support(
        &self,
        dynamic: bool,
        h: f32,
        inverse: [f32; 2],
        impulse: f32,
        remaining: f32,
    ) -> bool {
        match self.condition {
            Condition::Actual => unreachable!(),
            Condition::Soft => false,
            Condition::Hard => true,
            Condition::Differential => {
                let travel = h * (impulse * (inverse[0] - inverse[1]).abs());
                DIMENSION == 3 && dynamic && travel > 0. && travel >= remaining
            }
        }
    }
}

#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub(crate) enum SupportFault {
    #[default]
    None,
    NeverQuiet,
    KeepVelocity,
    ExtraDrift,
    LooseFloor,
    LooseSpacing,
    ClampSupport,
    PublishSupport,
    ResetOnClamp,
    /// Every swept response is published as an impact.
    EveryResponse,
    /// A step past `max_impacts` keeps the last impacts in canonical order.
    KeepLastImpacts,
    /// Emits pending observation changes before a cold rebuild completes.
    #[allow(dead_code)]
    PublishMidRebuild,
    /// Drops `Phase::Began` events from cold-rebuild reconciliation.
    #[allow(dead_code)]
    DropBeganReconcile,
    /// Leaves an ended baseline pair in `TouchingSet` when cold rebuild finishes.
    #[allow(dead_code)]
    LeakBaselineTouching,
    /// Keeps removed manifold impulse rows in `ManifoldImpulses3D`.
    #[allow(dead_code)]
    LeakRemovedImpulses,
    /// Keeps ended pairs in `TouchingSet` after emitting `Phase::Ended`.
    #[allow(dead_code)]
    LeakEndedTouching,
    /// Swaps two equal-time swept impacts so the higher-key strike sorts first.
    #[allow(dead_code)]
    InvertImpactTieBreak,
}

impl SupportFault {
    pub(crate) fn depth(self, both_dynamic: bool, depth: f32, slop: f32) -> f32 {
        if (self == Self::LooseFloor && !both_dynamic)
            || (self == Self::LooseSpacing && both_dynamic)
        {
            4. * slop
        } else {
            depth
        }
    }
}
