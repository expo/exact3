//! A refusal belongs to the recorded turn. An action keeps the evaluator's diagnostic,
//! including the operand and byte offset when the fault came from its body.
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use exact_core_plan::{ActionError, ReadSite, Trap};
use exact_plan::{ActionsId, Plan};

#[derive(Debug)]
pub struct ActionRefusal {
    pub action: Option<ActionsId>,
    pub error: ActionError,
    pub retry: bool,
    #[cfg(feature = "development")]
    pub detail: Option<String>,
}

impl ActionRefusal {
    pub(super) fn new(action: Option<ActionsId>, error: ActionError, retry: bool) -> Self {
        #[cfg(feature = "development")]
        let detail = matches!(error, ActionError::RouterRefused)
            .then(crate::routing::take_router_refusal)
            .flatten();
        Self {
            action,
            error,
            retry,
            #[cfg(feature = "development")]
            detail,
        }
    }

    /// Format the recorded failure only when the host asks to display it.
    pub fn message(&self, plan: &Plan) -> String {
        if self.retry {
            return self.action.map_or_else(
                || "The waiting send remains due. Retry when a turn can be reserved.".into(),
                |id| {
                    format!(
                        "Continuation `{}` remains due. Retry when a turn can be reserved.",
                        plan.str(plan.action(id).name)
                    )
                },
            );
        }
        #[cfg(feature = "development")]
        if let Some(detail) = &self.detail {
            return detail.clone();
        }
        let detail = match &self.error {
            ActionError::Trap(trap @ Trap::Reader { .. }) => return trap.message(plan),
            ActionError::Trap(trap) => trap.message(plan),
            ActionError::NonFiniteValue { name } | ActionError::NonFiniteDerive { name } => {
                return format!("NonFiniteValue {{ name: {name:?} }}")
            }
            ActionError::SlotType { slot } => format!("the write to `{slot}` has the wrong type"),
            ActionError::ArgumentType { param, .. } => {
                format!("argument `{param}` has the wrong type")
            }
            ActionError::RouterRefused => "the router it writes is refused".into(),
            error => format!("{error:?}"),
        };
        match self.action.and_then(|id| plan.actions.get(id.0 as usize)) {
            Some(row) => format!("Action `{}` refused because {detail}", plan.str(row.name)),
            None => detail,
        }
    }
}

#[derive(Debug)]
pub(super) enum Reason {
    Named(&'static str),
    Message(#[cfg_attr(not(feature = "development"), allow(dead_code))] String),
    Action(ActionRefusal),
}

impl Reason {
    pub(super) fn delivery(
        action: Option<ActionsId>,
        error: ActionError,
    ) -> (Self, exact_engine_api::Verdict) {
        use exact_core::{CoreFault, CoreVerdict, RefusalCause};
        use exact_engine_api::Verdict;
        if let ActionError::Core(CoreVerdict::Refused(RefusalCause::Fault(
            CoreFault::LayoutRefused(key),
        ))) = &error
        {
            return (Self::Named(key.key()), Verdict::CommitRefused);
        }
        let retry = matches!(
            error,
            ActionError::Core(CoreVerdict::ResourceExhausted | CoreVerdict::Door(_))
        );
        (
            Self::Action(ActionRefusal::new(action, error, retry)),
            if retry {
                Verdict::Delayed
            } else {
                Verdict::CommitRefused
            },
        )
    }

    pub(super) fn key<const SELECT: u32>(&self) -> &'static str {
        if const { SELECT & exact_core_plan::WINDOWS != 0 } {
            if let Self::Action(ActionRefusal {
                error: ActionError::Trap(trap),
                ..
            }) = self
            {
                if let Some(constraint) = trap.constraint() {
                    return constraint;
                }
            }
        }
        match self {
            Self::Named(key) => key,
            Self::Message(_) => "reply.refused",
            Self::Action(action) if action.retry => "action.retry",
            Self::Action(action) => match action.error {
                ActionError::Trap(exact_core_plan::Trap::NonFiniteSourceArgument { .. }) => {
                    "action.source-argument"
                }
                ActionError::Trap(Trap::Reader { site, .. }) => match site {
                    ReadSite::Derive(_) => "derive.trap",
                    ReadSite::Resource(_) => "resource.trap",
                    ReadSite::Region(_) => "region.trap",
                    ReadSite::Binding(_) => "binding.trap",
                },
                ActionError::Trap(_) => "action.trap",
                ActionError::SlotType { .. } => "action.slot-type",
                ActionError::NonFiniteValue { .. } => "action.non-finite-value",
                ActionError::NonFiniteDerive { .. } => "action.non-finite-derive",
                ActionError::StringTooLong { .. } => "action.string-too-long",
                ActionError::Arity { .. } | ActionError::ArgumentType { .. } => "action.arguments",
                ActionError::Event(_) => "action.event",
                // A solver's refusal crosses the seam under its name (LLP 1190).
                ActionError::Core(exact_core::CoreVerdict::Refused(
                    exact_core::RefusalCause::Fault(exact_core::CoreFault::LayoutRefused(key)),
                )) => key.key(),
                _ => "action.refused",
            },
        }
    }
}
