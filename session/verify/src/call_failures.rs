//! Probe the app-call reply family's failures through the same door as the carrier.
use crate::failure_replay::Candidate;
use crate::requests::{refused_after_delivery, Target};
use crate::walk::{self, Context, Inspect, Seen};
use crate::world::{same_call, CallReleases, World};
use crate::{facts, Seed};
use exact_engine_api::{Call, CallFailureKind, Engine};
use exact_session::test_driver::Failure;
use exact_session::{Carries, Provenance, Resolved};

const OUTCOMES: [CallFailureKind; 3] =
    [CallFailureKind::UnknownSource, CallFailureKind::BadArguments, CallFailureKind::Unavailable];

#[derive(Default)]
pub struct Checks {
    pub releases: u64,
    pub outcomes: u64,
    pub cancelled: u64,
    pub candidates: Vec<Candidate>,
    pub gap: Option<String>,
    #[cfg(test)]
    pub work: (u64, u64, u64),
}

impl Checks {
    pub fn check<E, M>(
        &mut self,
        seen: &Seen,
        calls: &CallReleases<E::Capability>,
        make: &M,
        world: &mut World,
        ctx: &Context<'_>,
        seed: Option<Seed>,
    ) where
        E: Engine + Carries + Provenance + Resolved + Inspect,
        M: Fn() -> Result<E, String>,
    {
        let cancelled = if seed == Some(Seed::CallSkipsLaterCancelled) {
            &calls.cancelled
        } else {
            &calls.cancelled_at_release
        };
        for &ticket in &calls.latest {
            if cancelled.contains(&ticket) {
                self.cancelled += 1;
                continue;
            }
            self.releases += 1;
            let call = &calls.all[&ticket];
            let Some(target) = Target::of(ctx.plan, &call.target) else {
                self.gap.get_or_insert_with(|| {
                    format!(
                        "app call {} has no declared failure target {}",
                        call.source, call.target
                    )
                });
                continue;
            };
            let outcomes = OUTCOMES.into_iter();
            #[cfg(test)]
            let outcomes = outcomes.chain(
                (seed == Some(Seed::CallExtraFailure)).then_some(CallFailureKind::Unavailable),
            );
            for kind in outcomes {
                let at = format!(
                    "app call {} ({}) ticket {ticket} with {kind:?} after {}",
                    call.source,
                    call.target,
                    facts::joined(&seen.path)
                );
                let run = || -> Result<Option<(Target, u64)>, String> {
                    let mut engine = make()?;
                    let mut released = walk::drive_calls(
                        &mut engine,
                        world,
                        &seen.path,
                        CallReleases::stop_at(ticket),
                    )??;
                    let actual =
                        released.calls.all.get(&ticket).ok_or("the call did not replay")?;
                    if !same_call(call, actual) || released.calls.cancelled.contains(&ticket) {
                        return Err("the replay did not leave the same call live".into());
                    }
                    #[cfg(test)]
                    {
                        self.work.0 += 1;
                        self.work.1 += seen.path.len() as u64;
                    }
                    let target = target.at_release(&engine, &actual.target);
                    let before = engine.turns(0).len() as u64;
                    let verdict =
                        engine.deliver(&actual.capability, Failure::Call(kind).reply(&call.source));
                    world.settle(&mut engine, &mut released)?;
                    #[cfg(test)]
                    {
                        self.work.2 += released.calls.answered;
                    }
                    if !verdict.delivered()
                        || engine.turns(before).iter().any(|t| refused_after_delivery(t, ticket))
                    {
                        return Err(format!("failure delivery was {verdict:?}"));
                    }
                    self.outcomes += 1;
                    if seed == Some(Seed::RequestSkipsPresentation)
                        || engine.failure_read(target, ctx.schema)?
                    {
                        Ok(None)
                    } else {
                        Ok(Some((target, walk::observe(&mut engine, released.key(), ctx)?.key)))
                    }
                };
                match ctx.probe(&at, run).and_then(|result| result) {
                    Ok(None) => {}
                    Ok(Some((failed, key))) => {
                        let Call { capability, source, target, args } = call.clone();
                        let work = Candidate::call(&Call {
                            capability: E::info(&capability),
                            source,
                            target,
                            args,
                        });
                        self.candidates.push(Candidate {
                            target: failed,
                            path: seen.path.clone(),
                            base: seen.observed.key,
                            key,
                            kind: Failure::Call(kind),
                            work,
                        });
                    }
                    Err(why) => {
                        self.gap.get_or_insert_with(|| format!("{at}: {why}"));
                    }
                }
            }
        }
    }
}
