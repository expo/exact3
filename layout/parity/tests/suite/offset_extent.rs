//! A relatively positioned leaf keeps its flow space (CSS 2 §9.4.3).
//! An absolute leaf can move by its start margin (CSS 2 §§10.3.7, 10.6.4).
//! The scroll getter of each page reads the union in CSS Overflow 3 §2.2.
use super::attribution::{self, Attribution, Browser, Drawn, Measured, Reading};
use super::scroll_size;
use super::{departures, extent_edge::property, Case, Node};
use std::collections::{HashMap, HashSet};

type Boxes = HashMap<u32, Measured>;

pub(super) fn endpoint(initial: f64, series: &[f64]) -> Option<f64> {
    if series.len() != 129 || series[0] != initial - 1. || series[64] != initial {
        return None;
    }
    let step = series[65..].iter().position(|&s| s == initial + 1.)? + 1;
    let end = initial + 0.5 - step as f64 / 64.;
    let units = scroll_size::units(end)?;
    series
        .iter()
        .zip(-64..=64)
        .all(|(&s, u)| {
            let read = scroll_size::Recorded::Getter(s as i64);
            s.fract() == 0.
                && scroll_size::judge(scroll_size::Site::OffsetEnd, read, units + u, None).scroll
                    == scroll_size::Scroll::Agrees
        })
        .then_some(end)
}

struct Leaf<'a> {
    node: &'a Node,
    index: usize,
    ancestors: HashSet<u32>,
    axis: usize,
    owner: u32,
}

impl Leaf<'_> {
    fn page(&self, source: &Case, units: i32) -> Option<String> {
        let start = ["left", "top"][self.axis];
        let end = ["right", "bottom"][self.axis];
        let shift = f64::from(units) / 64.;
        let css = &self.node.css;
        let change = match property(css, "position") {
            Some("absolute") => {
                let name = ["margin-left", "margin-top"][self.axis];
                let margin = property(css, name).unwrap_or("0px");
                if margin == "auto" {
                    return None;
                }
                format!(";{name}:calc({margin} + {shift}px)")
            }
            None | Some("static" | "relative")
                if [start, end]
                    .iter()
                    .all(|side| matches!(property(css, side), None | Some("auto"))) =>
            {
                format!(";position:relative;{start}:{shift}px")
            }
            _ => return None,
        };
        let mut case = attribution::clone_case(source);
        case.nodes[self.index].css.push_str(&change);
        Some(departures::page(&case))
    }

    fn getter(&self, before: &Boxes, after: &Boxes, units: i32) -> Option<f64> {
        let shift = f64::from(units) / 64.;
        if after.len() != before.len() {
            return None;
        }
        for (&id, old) in before {
            let got = after.get(&id)?;
            let mut expected = old.clone();
            if id == self.node.id {
                expected.frame.as_mut()?[self.axis] += shift;
                if let Some(local) = &mut expected.offset {
                    local[self.axis] += shift;
                }
            }
            if self.ancestors.contains(&id) {
                expected.scroll[self.axis] = got.scroll[self.axis];
            }
            if expected != *got {
                return None;
            }
        }
        Some(after[&self.owner].scroll[self.axis])
    }

    fn measure(
        &self,
        browser: &mut Browser,
        d: &Drawn,
        before: &Boxes,
    ) -> Result<Option<f64>, String> {
        let initial = before[&self.owner].scroll[self.axis];
        let mut pages = Vec::new();
        for units in [-64, 0, 64] {
            let Some(page) = self.page(&d.case, units) else {
                return Ok(None);
            };
            pages.push(page);
        }
        let ends = browser.measure(&pages)?;
        if ends
            .iter()
            .zip([-64, 0, 64])
            .any(|(b, u)| self.getter(before, b, u) != Some(initial + f64::from(u) / 64.))
        {
            return Ok(None);
        }
        // At -1 px the getter must fall: a stationary contribution in the
        // original rounding window would prevent that fall. Locate the
        // upward rounding boundary with the whole series of layout units.
        let mut series = vec![initial - 1.];
        for start in [-63, -31, 1, 33] {
            let last = (start + 31).min(63);
            let pages = (start..=last)
                .map(|u| self.page(&d.case, u).unwrap())
                .collect::<Vec<_>>();
            for (b, u) in browser.measure(&pages)?.iter().zip(start..=last) {
                let Some(getter) = self.getter(before, b, u) else {
                    return Ok(None);
                };
                series.push(getter);
            }
        }
        series.push(initial + 1.);
        Ok(endpoint(initial, &series))
    }
}

pub(super) fn observe(
    browser: &mut Browser,
    d: &Drawn,
    before: &Boxes,
    result: &mut Attribution,
) -> Result<(), String> {
    let Some((owner, axis)) = attribution::pending_extent(d, result) else {
        return Ok(());
    };
    let Some(frame) = before[&owner].frame.filter(|_| before[&owner].rects == 1) else {
        return Ok(());
    };
    let [start, end] = [[3, 1], [0, 2]][axis];
    let b = &before[&owner];
    if b.scroll[axis] <= frame[axis + 2] - b.border[start] - b.border[end] {
        return Ok(());
    }
    let parents: HashMap<_, _> = d.case.nodes.iter().map(|n| (n.id, n.parent)).collect();
    let containers: HashSet<_> = parents.values().flatten().copied().collect();
    for (index, n) in d.case.nodes.iter().enumerate() {
        if containers.contains(&n.id) || before[&n.id].rects != 1 {
            continue;
        }
        let ancestors: HashSet<_> = std::iter::successors(n.parent, |id| parents[id]).collect();
        if !ancestors.contains(&owner) {
            continue;
        }
        let leaf = Leaf {
            node: n,
            index,
            ancestors,
            axis,
            owner,
        };
        if let Some(end) = leaf.measure(browser, d, before)? {
            let why = format!(
                "positive scroll end from signed one-pixel offsets of #{}; getter {}",
                n.id, b.scroll[axis]
            );
            if attribution::distinguish_extent(d, result, owner, axis, end, Reading::Exact, why) {
                break;
            }
        }
    }
    Ok(())
}

#[test]
fn the_negative_control_excludes_a_stationary_scroll_end() {
    let fraction = 198.21875_f64;
    let getters: Vec<_> = (-64..=64)
        .map(|u| (fraction + f64::from(u) / 64.).round())
        .collect();
    assert_eq!(endpoint(198., &getters), Some(fraction));
    let stationary: Vec<_> = getters.iter().map(|&v| v.max(198.)).collect();
    assert_eq!(endpoint(198., &stationary), None);
    let mut broken = getters;
    broken[100] = 196.;
    assert_eq!(endpoint(198., &broken), None);
}
