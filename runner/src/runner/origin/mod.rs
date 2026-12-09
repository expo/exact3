//! The selected origin collection's runner bridge over [`exact_origin_state`].

use super::*;
use crate::vm::{Env, Outcome, Trap};
#[cfg(test)]
use exact_plan::collection::Declaration;
#[cfg(test)]
use exact_plan::SlotsId;
use std::cell::RefCell;

mod answers;
mod capture;
mod projection;

#[cfg(test)]
#[path = "paged_tests.rs"]
mod paged_tests;

#[cfg(test)]
pub(crate) use exact_origin_state::PageSeed;
pub use exact_origin_state::{
    notebook_write_stamps, DrawRefusal, Draws, Field, Head, Op, OriginAnswer, OriginCounts,
    OriginState, OriginWork, PageLinks, PageWindow, Point, PortRefusal, ProjectedOrderLinks,
    RecordedDraw, WindowLinks, MAX_POINTS, MAX_WINDOW, RECOVERY, WINDOW_LEAD,
};
#[doc(hidden)]
pub use projection::ReplyStatus;
pub(crate) use projection::{ProjectionReads, ReplyInputs};

type ActionEntry<D> = fn(&Runner<D>, ActionsId, &[u8], &Env<'_>, &[u32]) -> Result<Outcome, Trap>;

/// The entries a source with an origin collection selects via [`RunnerSelection::with_origin_hooks`].
#[doc(hidden)]
pub struct OriginHooks<D: DataSource> {
    action: fn(&D) -> CaptureEntry<D>,
    state: fn(&D) -> Option<&OriginState>,
    state_mut: fn(&mut D) -> Option<&mut OriginState>,
    pub(super) check_boot: fn(RunnerLinks, &crate::Program) -> Result<(), String>,
    pub(super) router_requirements: fn(&Plan) -> super::links::Required,
}

impl<D: DataSource> Clone for OriginHooks<D> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<D: DataSource> Copy for OriginHooks<D> {}

impl<D: DataSource> OriginHooks<D> {
    /// The runner's entries over the source's collection state, once installed, and the
    /// capture `action` reads from the source.
    #[inline]
    pub fn new(
        action: fn(&D) -> CaptureEntry<D>,
        state: fn(&D) -> Option<&OriginState>,
        state_mut: fn(&mut D) -> Option<&mut OriginState>,
    ) -> Self {
        Self {
            action,
            state,
            state_mut,
            check_boot: super::links::check_origin::<D>,
            router_requirements: super::links::origin_router_requirements::<D>,
        }
    }
}

/// The capture a source holds as its action entry: the plain one, or the one that also
/// prepares Notebook's increasing write stamps.
pub struct CaptureEntry<D: DataSource>(ActionEntry<D>);

impl<D: DataSource> CaptureEntry<D> {
    /// Capture write points and admit them as the collection's order places them.
    pub const PLAIN: Self = Self(Runner::<D>::capture::<false>);
    /// [`Self::PLAIN`], each added or put row stamped above the window's leading row.
    pub const STAMPED: Self = Self(Runner::<D>::capture::<true>);
}

impl<D: DataSource> Clone for CaptureEntry<D> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<D: DataSource> Copy for CaptureEntry<D> {}

impl<D: DataSource> Default for CaptureEntry<D> {
    fn default() -> Self {
        Self::PLAIN
    }
}

impl<D: DataSource> Runner<D> {
    /// Evaluate an action body: through the selected collection's capture when `origin_hooks`
    /// is set, else directly through `eval`.
    #[inline(always)]
    pub(super) fn eval_action<E>(
        &self,
        eval: E,
        action: ActionsId,
        body: exact_plan::Code,
        env: &Env<'_>,
        allowed: &[u32],
    ) -> Result<Outcome, Trap>
    where
        E: FnOnce(&[u8], &Env<'_>, &[u32]) -> Result<Outcome, Trap>,
    {
        match self.origin_hooks {
            Some(hooks) => {
                ((hooks.action)(&self.data).0)(self, action, self.plan.code(body), env, allowed)
            }
            None => eval(self.plan.code(body), env, allowed),
        }
    }

    /// The code units `action` runs, in the order it runs them: its `body`, then the
    /// argument of each write marker in it.
    #[inline(always)]
    pub(super) fn action_units<'a>(
        plan: &'a Plan,
        data: &'a D,
        origin_hooks: Option<OriginHooks<D>>,
        action: ActionsId,
        body: exact_plan::Code,
    ) -> impl Iterator<Item = &'a [u8]> + 'a {
        let marked = origin_hooks
            .and_then(|hooks| (hooks.state)(data))
            .and_then(|state| Some((state, state.marker_sites(action)?)));
        let arguments = marked.into_iter().flat_map(move |(state, sites)| {
            (sites.iter()).map(move |&at| plan.code(state.declaration().sites[at].argument))
        });
        std::iter::once(plan.code(body)).chain(arguments)
    }

    /// Every `measure` in the code units `action` runs ([`Self::action_units`]), answered
    /// before it runs.
    #[inline(always)]
    pub(super) fn measure_ahead(
        &mut self,
        links: &crate::geometry::GeometryLinks,
        action: ActionsId,
        body: exact_plan::Code,
    ) -> crate::geometry::Measured {
        match self.origin_hooks {
            Some(hooks) => links.ahead_units(
                &self.plan,
                Self::action_units(&self.plan, &self.data, Some(hooks), action, body),
                &mut self.kernel,
                &self.scrolled,
            ),
            None => links.ahead(
                &self.plan,
                self.plan.code(body),
                &mut self.kernel,
                &self.scrolled,
            ),
        }
    }

    fn origin(&self) -> Option<&OriginState> {
        self.origin_hooks
            .and_then(|hooks| (hooks.state)(&self.data))
    }

    fn origin_mut(&mut self) -> Option<&mut OriginState> {
        self.origin_hooks
            .and_then(|hooks| (hooks.state_mut)(&mut self.data))
    }

    /// Status fields a refused collection projection waits on.
    #[doc(hidden)]
    pub fn origin_reply_status(&self) -> Option<&ReplyStatus> {
        self.origin()?.reply_status_ref::<ReplyStatus>()
    }

    /// The end of a public turn, called by the selected engine once the turn's record is written.
    #[doc(hidden)]
    pub fn origin_turn_ended(&mut self, accepted: bool, wrote: bool) -> bool {
        let Some(state) = self
            .origin_hooks
            .and_then(|hooks| (hooks.state_mut)(&mut self.data))
        else {
            return false;
        };
        let mut logs = Vec::new();
        let due = state.turn_ended_pure(&self.plan, accepted, wrote, &mut logs);
        for line in logs {
            self.log(line);
        }
        due
    }

    /// Publish what is owed, as a public turn of its own after an accepted one.
    #[doc(hidden)]
    pub fn origin_publish(&mut self) -> Result<CommitReceipt, RunnerError> {
        let result = self.publish_owed("collection projection published", None, true);
        let stood = result
            .as_ref()
            .map_or_else(RunnerError::committed, |_| true);
        self.arm_next(stood);
        result
    }
}
