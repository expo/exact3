//! A scroll the two engines judge by different rules (LLP 1190 C10), a named difference of
//! `engine/core-plan/tests/awaited.tsv`.
//!
//! The core judges a scroll by the selected tab's stack and its top. The current engine
//! numbers the visits of every retained tab in one order and covers all but the last of an
//! outlet (`scene/src/live_input.rs`, `entry_coverage`), whichever tab is selected. Where a
//! scroller's visit is the top of the one and not of the other, one engine takes the
//! scroll and the other drops it. The witness reads the two rules of the router the
//! current engine holds and requires each engine's answer to be its own rule's, and the
//! position the one that takes it settles to be the one its own scene gives. Everything
//! else of the turn is compared as on any turn.
use super::*;

pub(crate) const SCROLL: &str = "session.difference.tabbed-scroll";

/// The plans whose turns and whose census probe may show it.
pub(crate) const PLANS: [&str; 2] = [
    "web-fixture/turn-startup/64/app",
    "web-fixture/turn-startup/8/app",
];

/// The router an engine holds: the selected tab, and each tab's visits in order.
#[derive(Clone, Debug)]
pub(crate) struct Visits {
    pub tab: String,
    pub tabs: Vec<(String, Vec<u64>)>,
}

impl Visits {
    /// A committed router's value: its tab, its tabs and its next visit, each tab its name
    /// and its stack, each visit its number first.
    pub fn of(router: &exact_plan::Items) -> Option<Self> {
        let record = |value: &exact_plan::Value| match value {
            exact_plan::Value::Record(items) | exact_plan::Value::List(items) => {
                Some(items.clone())
            }
            _ => None,
        };
        let text = |value: &exact_plan::Value| value.as_str().map(str::to_owned);
        let tabs = record(&router[1])?;
        let tabs = tabs.iter().map(|tab| {
            let tab = record(tab)?;
            let stack = record(&tab[1])?;
            let visit = |entry: &exact_plan::Value| match record(entry)?[0] {
                exact_plan::Value::Number(id) => Some(id as u64),
                _ => None,
            };
            let visits = stack.iter().map(visit).collect::<Option<_>>()?;
            Some((text(&tab[0])?, visits))
        });
        Some(Self {
            tab: text(&router[0])?,
            tabs: tabs.collect::<Option<_>>()?,
        })
    }

    /// Whether each engine takes a scroll under the visit: by the top of the selected
    /// stack, where the tab is a declared one, and by the last of every tab's visits.
    fn take(&self, visit: u64, declared: bool) -> Option<[bool; 2]> {
        let last = self.tabs.iter().rev().find_map(|(_, stack)| stack.last())?;
        let selected = self.tabs.iter().find(|(name, _)| *name == self.tab)?;
        let top = if declared { selected.1.last()? } else { last };
        Some([visit == *top, visit == *last])
    }
}

/// One scroll the two rules answer unlike.
#[derive(Clone, Debug)]
pub(crate) struct Scroll {
    visit: u64,
    takes: [bool; 2],
    /// The scroller as each host's scene numbers it, and where that scene puts its end, in
    /// points: nothing while a revision is held, which the engine has laid out past.
    nodes: [u32; 2],
    maximum: Option<[f64; 2]>,
    motion: ScrollMotion,
}

/// A position an engine settled past the revision its host holds: the engine, the scroller
/// and how far it scrolls. The next scene the host holds must say the same, which the turn
/// comparison reads: no revision is held where a scroll is compared alone.
#[allow(dead_code)]
#[derive(Clone, Copy, Debug)]
pub(crate) struct Claim {
    side: usize,
    node: u32,
    maximum: f64,
}

impl Claim {
    /// The scenes the two hosts hold now give each claim its end.
    pub fn stand(claims: &[Self], scenes: [&Snapshot; 2]) -> Result<(), String> {
        let found = |claim: &Claim| match scenes[claim.side].item(claim.node) {
            Some(_) => maximum(scenes[claim.side], claim.node),
            None => f64::NAN,
        };
        match claims.iter().find(|claim| found(claim) != claim.maximum) {
            Some(claim) => Err(format!(
                "{SCROLL}: {claim:?}, the scene gives {:?}",
                found(claim)
            )),
            None => Ok(()),
        }
    }
}

/// The visit whose entry holds a node of a host's scene.
fn visit(scene: &Snapshot, node: u32) -> Option<u64> {
    let entries = scene.entries();
    let of = |node: u32| {
        let held = entries.iter().find(|(entry, _)| entry.node == node)?;
        Some(held.0.visit)
    };
    let mut above = std::iter::successors(Some(node), |node| scene.parent(*node));
    above.find_map(of)
}

/// How far a scroller of a host's scene scrolls: the lowest edge of what it holds, past the
/// port it shows.
fn maximum(scene: &Snapshot, node: u32) -> f64 {
    let Some(port) = scene.row::<exact_scene::ClipRect>(node) else {
        return 0.;
    };
    let edge = |child: &u32| {
        let n = scene.item(*child).expect("a listed child").node;
        f64::from(n.y) + f64::from(n.height)
    };
    let held = scene.item(node).expect("a scroller");
    let extent = held.children.iter().map(edge).fold(0., f64::max);
    (extent - f64::from(port.0.y) - f64::from(port.0.height)).max(0.)
}

impl Scroll {
    /// What a scroll of a node, as each host's scene numbers it, meets: nothing where the
    /// two rules answer alike, or why they cannot be read.
    pub fn read<A: Engine, B: Engine>(
        core: (&Host<A>, u32),
        interim: (&Host<B>, u32),
        motion: ScrollMotion,
        held: bool,
    ) -> Result<Option<Self>, String> {
        // The native catalogue presents the selected stack, and both engines read it.
        if cfg!(exact_native) {
            return Ok(None);
        }
        let visits = [
            visit(&core.0.scene, core.1),
            visit(&interim.0.scene, interim.1),
        ];
        let [Some(of), Some(other)] = visits else {
            return Ok(None);
        };
        if of != other {
            return Err(format!("the scroller is under the visits {visits:?}"));
        }
        let Some(router) = (interim.0.visits)(&interim.0.engine) else {
            return Ok(None);
        };
        let declared = interim.0.tabs.contains(&router.tab);
        let takes = router
            .take(of, declared)
            .ok_or("a router without a visit")?;
        if takes[0] == takes[1] {
            return Ok(None);
        }
        let outlets: std::collections::BTreeSet<u32> = (interim.0.scene.entries().iter())
            .filter(|(entry, _)| entry.node != 0)
            .map(|(entry, _)| entry.outlet)
            .collect();
        if outlets.len() != 1 {
            return Err(format!("the visits stand in {} outlets", outlets.len()));
        }
        Ok(Some(Self {
            visit: of,
            takes,
            nodes: [core.1, interim.1],
            maximum: (!held).then(|| {
                let core = maximum(&core.0.scene, core.1);
                [core, maximum(&interim.0.scene, interim.1)]
            }),
            motion,
        }))
    }

    /// The verdicts the two rules give, the core's and the current engine's.
    pub fn computed(&self) -> [(Verdict, Verdict); 2] {
        self.takes.map(|takes| match takes {
            true => (Verdict::Queued, Verdict::Accepted),
            false => (Verdict::Queued, Verdict::Dropped),
        })
    }

    /// The verdicts are the two rules'.
    pub fn verdicts(
        &self,
        core: (Verdict, Verdict),
        interim: (Verdict, Verdict),
    ) -> Result<(), String> {
        let computed = self.computed();
        if [core, interim] != computed {
            return Err(format!(
                "{SCROLL}: under visit {} core {core:?} and current {interim:?}, computed {:?} and {:?}",
                self.visit, computed[0], computed[1]
            ));
        }
        Ok(())
    }

    /// The journals hold the one scroll, each as its rule and its scene compute it, and the
    /// core's then reads as the current engine's does. What an engine settled past the
    /// revision its host holds is a claim.
    pub fn journal(
        &self,
        left: &mut [Turn],
        right: &[Turn],
    ) -> Result<(String, Vec<Claim>), String> {
        let ([a], [b]) = (&mut *left, right) else {
            let (a, b) = (left.len(), right.len());
            return Err(format!("{SCROLL}: {a} and {b} turns"));
        };
        let (mut claims, mut details) = (Vec::new(), Vec::new());
        for (side, turn) in [&*a, b].into_iter().enumerate() {
            let verdict = match self.takes[side] {
                true => Verdict::Accepted,
                false => Verdict::Dropped,
            };
            let Cause::Event(Event::Scroll { position, .. }) = &turn.cause else {
                return Err(format!("{SCROLL}: the turn is {:?}", turn.cause));
            };
            let maximum = match (self.maximum, position) {
                (Some(maximum), _) => maximum[side],
                (None, Some(position)) => position.maximum,
                (None, None) => f64::NAN,
            };
            let offset = match self.motion {
                ScrollMotion::Start => 0.,
                ScrollMotion::End => maximum,
                ScrollMotion::By(_) => f64::NAN,
                ScrollMotion::Offset(at) => at.clamp(0., maximum.max(0.)),
            };
            let settled = self.takes[side].then_some(ScrollPosition { offset, maximum });
            if (*position, turn.verdict) != (settled, verdict) || !turn.writes.is_empty() {
                return Err(format!(
                    "{SCROLL}: engine {side} settled {position:?}, {:?} with {} writes, computed {settled:?}, {verdict:?}",
                    turn.verdict,
                    turn.writes.len(),
                ));
            }
            if let (None, true) = (self.maximum, self.takes[side]) {
                let node = self.nodes[side];
                claims.push(Claim {
                    side,
                    node,
                    maximum,
                });
            }
            details.push(format!("{verdict:?} at {settled:?}"));
        }
        let [core, current] = details.try_into().expect("two engines");
        (a.verdict, a.cause) = (b.verdict, b.cause.clone());
        let detail = format!(
            "{SCROLL}: under visit {} core {core}, current {current}",
            self.visit
        );
        Ok((detail, claims))
    }
}
