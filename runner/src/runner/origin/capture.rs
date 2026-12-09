//! Runner capture bridge delegating to [`exact_origin_state::OriginState::capture_with`].

use super::*;
use crate::vm::{Env, Outcome, Trap};
use exact_plan::SlotsId;

impl<D: DataSource> Runner<D> {
    /// Capture an action's write points. `STAMPED` also prepares each added or put row's
    /// write stamp; the plain capture compiles none of it.
    pub(super) fn capture<const STAMPED: bool>(
        &self,
        action: ActionsId,
        body: &[u8],
        env: &Env<'_>,
        allowed: &[u32],
    ) -> Result<Outcome, Trap> {
        let Some(state) = self.origin() else {
            return vm::eval(body, env, allowed);
        };
        if state.markers(action).is_none() {
            return vm::eval(body, env, allowed);
        }
        let mut outcome = None;
        let extra = state.capture_with::<STAMPED, Trap>(
            &self.plan,
            action,
            body.len(),
            &self.slots,
            |offsets, at_write| {
                let mut eval_arg = |arg_code: exact_plan::Code,
                                    overrides: &[(SlotsId, Value)],
                                    locals: &[Value]| {
                    let code = self.plan.code(arg_code);
                    if overrides.is_empty() {
                        vm::marked::eval_argument(code, env, locals)
                    } else {
                        let mut slots = env.slots.to_vec();
                        for (slot, val) in overrides {
                            slots[slot.0 as usize] = val.clone();
                        }
                        let snapshot = Env {
                            slots: &slots,
                            ..*env
                        };
                        vm::marked::eval_argument(code, &snapshot, locals)
                    }
                };
                let evaluated = vm::marked::eval_marked(
                    body,
                    env,
                    allowed,
                    offsets,
                    |at, locals, binds_id| at_write(at, locals, binds_id, &mut eval_arg),
                )?;
                outcome = Some(evaluated);
                Ok(())
            },
            |pc, capability| Trap::MissingCapability { pc, capability },
        )?;
        let mut outcome = outcome.expect("eval_body ran");
        for (slot, value) in extra {
            outcome.writes.push((slot.0, value));
        }
        Ok(outcome)
    }
}
