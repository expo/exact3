//! Every plan region has the site of the declaration that made it, in plan order.
use crate::{CaptureSites, Profile, Sites};
use exact_plan::Plan;

/// A view `match` of four arms is three `When` regions. Its first arm holds an
/// `if`, lowered between the match's first region and its second. `App`, which
/// places `Child`, has an `if` after it.
const FOUR_ARMS: &str = r#"
enum Load {
  Ready
  Failed
  Waiting
  Gone
}
component App {
  state on = true
  view {
    column {
      Child(on=on)
      if on { text("after") }
    }
  }
}
component Child(on: bool) {
  state load: Load = Load.Ready
  view {
    column {
      match load {
        case Ready {
          if on { text("on") } else { text("off") }
        }
        case Failed { text("failed") }
        case Waiting { text("waiting") }
        case Gone { text("gone") }
      }
    }
  }
}
"#;

fn lower(source: &str) -> (Plan, Sites) {
    let file = contract_syntax::parse(source).unwrap();
    let checked = contract_types::check_all(&file, true, crate::tags::style, None).unwrap();
    let analysis = contract_analyze::check(&checked).unwrap();
    let (plan, sites) = crate::lower_all(
        &checked,
        &analysis,
        None,
        CaptureSites::Mapped,
        Profile::Web,
        None,
    )
    .unwrap();
    (plan, sites.unwrap())
}

/// The keyword each region's recorded span starts at, and the component
/// whose instance owns it.
fn declared(source: &str, sites: &Sites) -> Vec<(String, String)> {
    let lines: Vec<&str> = source.lines().collect();
    sites
        .region_spans
        .iter()
        .zip(&sites.regions)
        .map(|((span, _), owner)| {
            let line = lines[span.line as usize - 1];
            let word = line[span.col as usize - 1..]
                .split(|c: char| !c.is_ascii_alphabetic())
                .next()
                .unwrap()
                .to_string();
            let component = sites.instances[*owner as usize].component.clone();
            (word, component)
        })
        .collect()
}

#[test]
fn each_region_of_a_view_match_has_the_match_as_its_site() {
    let (plan, sites) = lower(FOUR_ARMS);
    assert_eq!(plan.regions.len(), 5, "{:?}", plan.regions);
    assert_eq!(
        sites.check_regions(plan.regions.len(), Default::default()),
        Ok(())
    );
    let expected = [
        ("match", "Child"),
        ("if", "Child"),
        ("match", "Child"),
        ("match", "Child"),
        ("if", "App"),
    ]
    .map(|(w, c)| (w.to_string(), c.to_string()));
    assert_eq!(declared(FOUR_ARMS, &sites), expected);
}

/// Selective expansion compiles `Child` once (skipping both uses' bodies)
/// while `App` declares a three-arm `match` after them. Full expansion assigns
/// tag 1 to `Child`'s `if`, whereas selective expansion assigns tag 1 to
/// `App`'s `match`: `Sites` must use the lowered expansion's tag table so
/// both `match` regions belong to `App`, not `Child`.
const SELECTIVE_MATCH: &str = r#"
enum Load {
  Ready
  Failed
  Waiting
}
component App {
  state load: Load = Load.Ready
  view {
    column {
      Child(on=true)
      Child(on=false)
      match load {
        case Ready { text("ready") }
        case Failed { text("failed") }
        case Waiting { text("waiting") }
      }
    }
  }
}
component Child(on: bool) {
  view {
    column {
      if on { text("yes") } else { text("no") }
    }
  }
}
"#;

#[test]
fn selective_expansion_attributes_match_regions_to_the_lowered_expansion() {
    let (plan, sites) = lower(SELECTIVE_MATCH);
    assert_eq!(plan.component_defs.len(), 1, "Child must compile once");
    assert_eq!(
        sites.check_regions(plan.regions.len(), Default::default()),
        Ok(())
    );
    let owners = declared(SELECTIVE_MATCH, &sites);
    let match_owners: Vec<_> = owners
        .iter()
        .filter(|(word, _)| word == "match")
        .map(|(_, component)| component.as_str())
        .collect();
    assert_eq!(match_owners, ["App", "App"], "{owners:?}");
    let if_owners: Vec<_> = owners
        .iter()
        .filter(|(word, _)| word == "if")
        .map(|(_, component)| component.as_str())
        .collect();
    assert_eq!(if_owners, ["Child"], "{owners:?}");
}

/// W1 seed: the sites lowering recorded before every chained match region
/// had its own, plus independent owner-only and span-only omissions so both
/// halves of `check_regions` are protected.
#[test]
fn seed_a_match_region_without_its_site_is_refused() {
    let (plan, sites) = lower(FOUR_ARMS);

    let mut both = sites.clone();
    for _ in 0..2 {
        both.regions.remove(2);
        both.region_spans.remove(2);
    }
    let refused = both
        .check_regions(plan.regions.len(), Default::default())
        .unwrap_err();
    assert_eq!(refused.id, "lower-region-sites");
    assert!(
        refused.message.starts_with(
            "the plan has 5 regions but lowering recorded 3 region owners and 3 region spans"
        ),
        "{}",
        refused.message
    );

    let mut owners_only = sites.clone();
    owners_only.regions.remove(2);
    let refused = owners_only
        .check_regions(plan.regions.len(), Default::default())
        .unwrap_err();
    assert_eq!(refused.id, "lower-region-sites");
    assert!(
        refused.message.starts_with(
            "the plan has 5 regions but lowering recorded 4 region owners and 5 region spans"
        ),
        "{}",
        refused.message
    );

    let mut spans_only = sites;
    spans_only.region_spans.remove(2);
    let refused = spans_only
        .check_regions(plan.regions.len(), Default::default())
        .unwrap_err();
    assert_eq!(refused.id, "lower-region-sites");
    assert!(
        refused.message.starts_with(
            "the plan has 5 regions but lowering recorded 5 region owners and 4 region spans"
        ),
        "{}",
        refused.message
    );
}
