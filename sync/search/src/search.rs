//! The search: every sequence of the world's events from a fresh store, breadth first, each
//! state reached once (states are hashed), every predicate judged after every step. A
//! refused step is reported with the shortest history that reaches it, replayed as the calls
//! and events a person can repeat.

use crate::judge::Refusal;
use crate::world::{Event, Menu, Stage, World};
use exact_sync_api::Core;
use std::collections::HashSet;
use std::time::{Duration, Instant};

#[derive(Debug)]
pub struct Found {
    pub depth: usize,
    pub refusal: Refusal,
    pub history: Vec<Event>,
    /// The history replayed, one line per step, the refused step last.
    pub replay: String,
}

#[derive(Debug)]
pub struct Outcome {
    /// The deepest level every state of which was expanded.
    pub depth: usize,
    pub states: usize,
    pub steps: usize,
    pub found: Option<Found>,
    pub elapsed: Duration,
    /// The union of `World::coverage` over the states reached.
    pub coverage: u64,
    pub new_calls: NewCalls,
}

pub(crate) mod identity;
use identity::{Identity, Nodes};

#[derive(Clone, Copy, Debug, Default)]
pub struct NewCalls {
    pub uncertified: usize,
    pub fenced: usize,
    pub edit: usize,
    /// Calls answered too large, in act, dismiss, edit order.
    pub too_large: [usize; 3],
}

/// Breadth first to `max_depth`, or until `budget` runs out at the end of a level. A level
/// is kept as node numbers only; each world is rebuilt by replaying the events from the root,
/// sharing the replay of common prefixes. The visited set holds eight interned IDs per
/// state, plus the tables of distinct component values.
pub fn search<C: Core>(menu: &Menu, max_depth: usize, budget: Option<Duration>) -> Outcome {
    let start = Instant::now();
    let root: World<C> = World::new(menu);
    let mut identity = Identity::default();
    let mut seen = HashSet::from([identity.key(&root)]);
    let mut nodes = Nodes::default();
    nodes.push(u32::MAX, Event::Restart);
    let mut level: Vec<u32> = vec![0];
    // The worlds along the path last rebuilt, the root first.
    let mut cache: Vec<(u32, World<C>)> = vec![(0, root)];
    let mut steps = 0;
    let mut depth = 0;
    let mut coverage = 0u64;
    let mut new_calls = NewCalls::default();
    let mut progressed = HashSet::new();
    let mut observed = HashSet::new();
    while depth < max_depth && !level.is_empty() {
        if let Some(b) = budget {
            if start.elapsed() > b {
                break;
            }
        }
        let mut next = Vec::new();
        for &at in &level {
            let mut path = vec![at];
            while *path.last().unwrap() != 0 {
                path.push(nodes.get(*path.last().unwrap()).0);
            }
            path.reverse();
            let common = cache
                .iter()
                .zip(&path)
                .take_while(|((a, _), b)| a == *b)
                .count();
            cache.truncate(common);
            for &n in &path[common..] {
                let w = cache
                    .last()
                    .unwrap()
                    .1
                    .transition(menu, nodes.get(n).1, &mut None);
                let w = w
                    .expect("a recorded event is enabled")
                    .expect("a recorded event was judged");
                cache.push((n, w));
            }
            let w = &cache.last().unwrap().1;
            for ev in w.events(menu) {
                // The transition's checks, then the state's, once for each state.
                let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    w.transition(menu, ev, &mut None).map(|r| {
                        r.and_then(|w2| {
                            if menu.oversized_edit.is_some() {
                                let kind = match ev {
                                    Event::Act { .. } => Some(0),
                                    Event::DismissOversized(_) => Some(1),
                                    Event::EditOversized => Some(2),
                                    _ => None,
                                };
                                if let Some(kind) = kind {
                                    if w2
                                        .port()
                                        .attempt
                                        .is_some_and(|a| a.refused && Some(a) != w.port().attempt)
                                    {
                                        new_calls.too_large[kind] += 1;
                                    }
                                }
                            }
                            if matches!(ev, Event::Probe(_) | Event::OpenNewOther) {
                                return Ok(None);
                            }
                            let key = identity.key(&w2);
                            if seen.contains(&key) {
                                return Ok(None);
                            }
                            w2.judge_state_with(menu, observed.insert(key.observations()), || {
                                progressed.insert(key.progress())
                            })
                            .map(|()| Some((key, w2.coverage_missing(menu, !coverage))))
                        })
                    })
                }));
                let r = r.unwrap_or_else(|p| {
                    let msg = p
                        .downcast_ref::<String>()
                        .cloned()
                        .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
                        .unwrap_or_default();
                    Some(Err(Refusal {
                        promise: "panic",
                        sentence: "a step function that panics answers nothing",
                        detail: msg,
                    }))
                });
                let Some(r) = r else { continue };
                steps += 1;
                match ev {
                    Event::Probe(_) if w.stage() == Stage::Fenced => new_calls.fenced += 1,
                    Event::Probe(_) => new_calls.uncertified += 1,
                    Event::Edit(_) => new_calls.edit += 1,
                    _ => {}
                }
                match r {
                    Err(refusal) => {
                        let mut history = vec![ev];
                        let mut i = at;
                        while i != 0 {
                            history.push(nodes.get(i).1);
                            i = nodes.get(i).0;
                        }
                        history.reverse();
                        let replay = replay::<C>(menu, &history);
                        return Outcome {
                            depth,
                            states: seen.len(),
                            steps,
                            found: Some(Found {
                                depth: depth + 1,
                                refusal,
                                history,
                                replay,
                            }),
                            elapsed: start.elapsed(),
                            coverage,
                            new_calls,
                        };
                    }
                    Ok(None) => {}
                    Ok(Some((key, cov))) => {
                        seen.insert(key);
                        coverage |= cov;
                        next.push(nodes.push(at, ev));
                    }
                }
            }
        }
        level = next;
        depth += 1;
        if menu.print_progress {
            eprintln!(
                "depth {depth}: {} states, {} steps, {} new, {:.1?}",
                seen.len(),
                steps,
                level.len(),
                start.elapsed()
            );
        }
    }
    Outcome {
        depth,
        states: seen.len(),
        steps,
        found: None,
        elapsed: start.elapsed(),
        coverage,
        new_calls,
    }
}

/// Replays a history from a fresh store, describing each step.
pub fn replay<C: Core>(menu: &Menu, history: &[Event]) -> String {
    let mut w: World<C> = World::new(menu);
    let mut out = String::new();
    for (k, ev) in history.iter().enumerate() {
        let mut log = Some(String::new());
        let r =
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| w.step(menu, *ev, &mut log)));
        let line = log.unwrap_or_default();
        let r = r.unwrap_or_else(|_| {
            Some(Err(Refusal {
                promise: "panic",
                sentence: "a step function that panics answers nothing",
                detail: "panicked".into(),
            }))
        });
        out.push_str(&format!(
            "{:>2}. {}",
            k + 1,
            if line.is_empty() {
                format!("{ev:?}\n")
            } else {
                line
            }
        ));
        if !out.ends_with('\n') {
            out.push('\n');
        }
        match r {
            Some(Ok(w2)) => w = w2,
            Some(Err(e)) => {
                out.push_str(&format!(
                    "    REFUSED by {}: {}\n    {}\n",
                    e.promise, e.detail, e.sentence
                ));
                break;
            }
            None => {
                out.push_str("    (not enabled)\n");
                break;
            }
        }
    }
    out
}

impl std::fmt::Display for Outcome {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        writeln!(
            f,
            "depth {} complete, {} states, {} steps, {:.1?}",
            self.depth, self.states, self.steps, self.elapsed
        )?;
        writeln!(
            f,
            "  Calls added: {} uncertified, {} lost authority, {} device-only edits",
            self.new_calls.uncertified, self.new_calls.fenced, self.new_calls.edit
        )?;
        if self.new_calls.too_large != [0; 3] {
            writeln!(
                f,
                "  Too large (act, dismiss, edit): {:?}",
                self.new_calls.too_large
            )?;
        }
        for (i, what) in crate::world::COVERAGE.iter().enumerate() {
            writeln!(
                f,
                "  [{}] {what}",
                if self.coverage >> i & 1 == 1 {
                    "x"
                } else {
                    " "
                }
            )?;
        }
        if let Some(x) = &self.found {
            writeln!(
                f,
                "REFUSED at depth {} by {}:\n  {}\n  {}\nshortest history:\n{}",
                x.depth, x.refusal.promise, x.refusal.detail, x.refusal.sentence, x.replay
            )?;
        }
        Ok(())
    }
}
