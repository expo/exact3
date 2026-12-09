//! The 64 MiB a region's rows share (LLP 1190 C10): the site that crosses it is the one a
//! refusal names, in document order, before any later trap.
use super::*;
use exact_core_eval::ReadSite;
use exact_plan::strings::MAX_STRING;
use exact_plan::{ActionsId, NodesId};

fn boot(source: &str, links: crate::Links) -> (Plan, Session) {
    let plan = contract::compile(source).unwrap();
    let mut s = boot_selected(
        &plan,
        1,
        Constraints::new(120 * 64, 250 * 64),
        "/",
        0.,
        links,
    )
    .unwrap();
    drain(&mut s);
    (plan, s)
}

fn drain(s: &mut Session) {
    while let Some(revision) = s.take_revision() {
        s.acknowledge(revision.epoch).unwrap();
    }
}

fn tabbed() -> crate::Links {
    crate::Links {
        regions: Some(crate::TAB_REGIONS),
        columns: Some(&crate::TAB_COLUMNS),
        ..crate::DYNAMIC
    }
}

/// The node whose literal test id is `name`.
fn node(p: &Plan, name: &str) -> NodesId {
    (0..p.nodes.len() as u32)
        .map(NodesId)
        .find(|&n| {
            p.node(n).bindings.iter().any(|id| {
                let b = p.binding(id);
                b.id == exact_schema::PropId::TestId as u16
                    && crate::literal_value(p, &b) == Some(Value::str(name))
            })
        })
        .unwrap()
}

/// The keyed regions in plan order, windows first marked.
fn keyed(p: &Plan) -> Vec<(u32, bool)> {
    let view = exact_plan::PlanView::new(p);
    (p.regions.iter().enumerate())
        .filter(|(_, r)| r.kind == exact_plan::RegionKind::Each)
        .map(|(i, _)| {
            let window = view
                .region_parent(exact_plan::RegionsId(i as u32))
                .is_some_and(|id| crate::lists::enabled(p, id));
            (i as u32, window)
        })
        .collect()
}

fn refused_at(refused: &ActionError) -> Option<(ReadSite, &Trap)> {
    match refused {
        ActionError::Trap(Trap::Reader { site, cause }) => Some((*site, cause)),
        _ => None,
    }
}

fn unchanged(s: &mut Session, epoch: u64) {
    assert_eq!(s.reader().epoch(), epoch);
    assert!(s.take_revision().is_none());
}

/// A binding and a keyed region after a 48 MiB window each cross the shared limit; each
/// refusal names the site that crossed it, not the window's region or the first region.
#[test]
fn a_later_binding_or_region_that_crosses_the_shared_limit_names_itself() {
    let (p, mut s) = boot(
        r#"component App
  state name = ""
  state label = ""
  state tags: string[] = []
  action fill(id: string)
    name = id
  action relabel(id: string)
    label = id
  action tag(id: string)
    tags = [id]
  view
    column
      list virtualized=true estimated-item-height=24 height=96 width=120 testId="window"
        for i in range(2) key=i
          view height=24 testId=name
      column testId="after"
        text label testId="label"
        for t in tags key=t
          view height=1
"#,
        crate::DYNAMIC,
    );
    let regions = keyed(&p);
    let (window, tags) = (regions[0], regions[1]);
    assert_eq!((window.1, tags.1), (true, false));
    s.action(ActionsId(0), &[Value::str(&"n".repeat(24 << 20))])
        .unwrap();
    drain(&mut s);
    let label = p
        .node(node(&p, "label"))
        .bindings
        .iter()
        .find(|&id| p.binding(id).id != exact_schema::PropId::TestId as u16);
    let label = label.unwrap();
    let big = Value::str(&"x".repeat(20 << 20));
    let epoch = s.reader().epoch();
    let refused = s
        .action(ActionsId(1), std::slice::from_ref(&big))
        .unwrap_err();
    let (site, cause) = refused_at(&refused).expect("a site");
    assert_eq!(site, ReadSite::Binding(label), "{refused:?}");
    assert!(matches!(cause, Trap::ValueTooLarge { .. }), "{refused:?}");
    unchanged(&mut s, epoch);
    let refused = s.action(ActionsId(2), &[big]).unwrap_err();
    let (site, cause) = refused_at(&refused).expect("a site");
    assert_eq!(site, ReadSite::Region(tags.0), "{refused:?}");
    assert!(matches!(cause, Trap::ValueTooLarge { .. }), "{refused:?}");
    unchanged(&mut s, epoch);
    s.action(ActionsId(1), &[Value::str("small")]).unwrap();
}

/// A tab panel plan's keyed loop outside its panels: every key is charged to the render's
/// one budget before an item renders. The control turns show each trap stands alone.
#[test]
fn a_gated_keyed_loop_charges_every_key_before_a_later_key_or_body_traps() {
    let loops = [
        "        for i in range(200) key=(i == 199 ? i / divisor : i)\n          view height=1\n",
        "        for i in range(200) key=i\n          column height=1\n            if i == 0\n              for j in [1] key=(j / divisor)\n                view height=1\n",
    ];
    for body in loops {
        let source = format!(
            r#"routes nav
  tab t0 "/"
  tab t1 "/t1"
  notfound
component App
  state on = true
  state big = ""
  state divisor = 1
  action grow(id: string)
    big = id
  action fail(id: string)
    big = id
    divisor = 0
  action zero
    divisor = 0
  action pick(name: string)
    nav = select(nav, name)
  view
    main navigationKey=`${{top(nav).id}}` navigationBack="back" position="relative" width=320 height=480
      row role="tablist"
        button role="tab" aria-controls="panel-t0" press=pick("t0")
          text "T0"
      if on
        text big
{body}      for tab in nav.tabs key=tab.name
        column position="absolute" inset=0 role="tabpanel" id=`panel-${{tab.name}}`
          for entry in tab.stack key=entry.id
            column navigationKey=`${{entry.id}}` position="absolute" inset=0
              text "x"
"#
        );
        let (p, mut s) = boot(&source, tabbed());
        let outer = keyed(&p)[0].0;
        let near = Value::str(&"b".repeat(MAX_STRING - 2_000));
        let epoch = s.reader().epoch();
        let trap = |s: &mut Session, action, args: &[Value]| {
            let refused = s.action(ActionsId(action), args).unwrap_err();
            let (site, cause) = refused_at(&refused).expect("a site");
            (site, cause.clone())
        };
        let (site, cause) = trap(&mut s, 2, &[]);
        assert!(matches!(cause, Trap::NonFiniteKey { .. }), "{cause:?}");
        assert!(matches!(site, ReadSite::Region(_)), "{site:?}");
        unchanged(&mut s, epoch);
        let (site, cause) = trap(&mut s, 0, std::slice::from_ref(&near));
        assert_eq!(site, ReadSite::Region(outer));
        assert!(matches!(cause, Trap::ValueTooLarge { .. }), "{cause:?}");
        unchanged(&mut s, epoch);
        let (site, cause) = trap(&mut s, 1, &[near]);
        assert_eq!(site, ReadSite::Region(outer), "{cause:?}");
        assert!(matches!(cause, Trap::ValueTooLarge { .. }), "{cause:?}");
        unchanged(&mut s, epoch);
    }
}

/// A tab panel plan's keyed loop of one key that both crosses the shared limit and is not
/// finite: the walk charges the key as it is read, before its type is checked, so the turn
/// refuses for its size at the loop, as a whole render refuses it. The control turn shows
/// the key alone is refused as not finite.
#[test]
fn a_gated_key_that_crosses_the_limit_and_is_not_finite_refuses_for_its_size() {
    let source = r#"routes nav
  tab t0 "/"
  tab t1 "/t1"
  notfound
component App
  state on = true
  state big = ""
  state divisor = 1
  action fail(id: string)
    big = id
    divisor = 0
  action zero
    divisor = 0
  action pick(name: string)
    nav = select(nav, name)
  view
    main navigationKey=`${top(nav).id}` navigationBack="back" position="relative" width=320 height=480
      row role="tablist"
        button role="tab" aria-controls="panel-t0" press=pick("t0")
          text "T0"
      if on
        text big
      for j in [1] key=(j / divisor)
        view height=1
      for tab in nav.tabs key=tab.name
        column position="absolute" inset=0 role="tabpanel" id=`panel-${tab.name}`
          for entry in tab.stack key=entry.id
            column navigationKey=`${entry.id}` position="absolute" inset=0
              text "x"
"#;
    let (p, mut s) = boot(source, tabbed());
    let outer = keyed(&p)[0].0;
    let epoch = s.reader().epoch();
    let refused = s.action(ActionsId(1), &[]).unwrap_err();
    let (site, cause) = refused_at(&refused).expect("a site");
    assert_eq!(site, ReadSite::Region(outer), "{refused:?}");
    assert!(matches!(cause, Trap::NonFiniteKey { .. }), "{refused:?}");
    unchanged(&mut s, epoch);
    let near = Value::str(&"b".repeat(MAX_STRING - 20));
    let refused = s.action(ActionsId(0), &[near]).unwrap_err();
    let (site, cause) = refused_at(&refused).expect("a site");
    assert_eq!(site, ReadSite::Region(outer), "{refused:?}");
    assert!(matches!(cause, Trap::ValueTooLarge { .. }), "{refused:?}");
    unchanged(&mut s, epoch);
}

const PORT: &str =
    r#"list listStyle="none" virtualized=true estimated-item-height=24 height=96 width=120"#;

/// A kept row's window replaced by another at a new site, and a group's window closed
/// while another group's grows: the outgoing charges are spent before the incoming ones
/// are made, so a turn that ends under the limit commits.
#[test]
fn an_outgoing_window_is_spent_before_its_replacement_charges() {
    let (_, mut s) = boot(
        &format!(
            r#"component App
  state name = ""
  state other = false
  action fill(id: string)
    name = id
  action swap
    other = not other
  view
    column position="relative"
      for group in [1] key=group
        column position="relative"
          if other
            {PORT} testId="second"
              for i in range(2) key=i
                view height=24 testId=`${{name}}${{i}}`
          else
            {PORT} testId="first"
              for i in range(2) key=i
                view height=24 testId=`${{name}}${{i}}`
"#
        ),
        crate::DYNAMIC,
    );
    s.action(ActionsId(0), &[Value::str(&"n".repeat(20 << 20))])
        .unwrap();
    drain(&mut s);
    assert!(s.target("first").is_some());
    s.action(ActionsId(1), &[]).unwrap();
    drain(&mut s);
    assert!(s.target("first").is_none());
    assert!(s.target("second").is_some());

    let (_, mut s) = boot(
        &format!(
            r#"component App
  state name = ""
  state big = ""
  state open = true
  action fill(id: string)
    name = id
  action shift(id: string)
    open = false
    big = id
  view
    column position="relative"
      for group in [1, 2] key=group
        column position="relative"
          if group == 1
            {PORT} testId="one"
              for i in range(2) key=i
                view height=24 testId=`${{big}}${{i}}`
          if group == 2 and open
            {PORT} testId="two"
              for i in range(2) key=i
                view height=24 testId=`${{name}}${{i}}`
"#
        ),
        crate::DYNAMIC,
    );
    s.action(ActionsId(0), &[Value::str(&"n".repeat(20 << 20))])
        .unwrap();
    drain(&mut s);
    assert!(s.target("two").is_some());
    s.action(ActionsId(1), &[Value::str(&"b".repeat(24 << 20))])
        .unwrap();
    drain(&mut s);
    assert!(s.target("two").is_none());
    assert!(s.target("one").is_some());
}

/// The same turn with the closing window inside a keyed loop kept in its group: the group's
/// update reaches only that nested loop. The 40 MiB window it closes is spent before group
/// one's window grows to 48 MiB, so the turn, which ends under the limit, commits.
#[test]
fn a_window_a_nested_update_closes_is_spent_before_another_grows() {
    let (_, mut s) = boot(
        &format!(
            r#"component App
  state name = ""
  state big = ""
  state open = true
  action fill(id: string)
    name = id
  action shift(id: string)
    open = false
    big = id
  view
    column position="relative"
      for group in [1, 2] key=group
        column position="relative"
          if group == 1
            {PORT} testId="one"
              for i in range(2) key=i
                view height=24 testId=`${{big}}${{i}}`
          column position="relative"
            for inner in [1] key=inner
              column position="relative"
                if group == 2 and open
                  {PORT} testId="two"
                    for i in range(2) key=i
                      view height=24 testId=`${{name}}${{i}}`
"#
        ),
        crate::DYNAMIC,
    );
    s.action(ActionsId(0), &[Value::str(&"n".repeat(20 << 20))])
        .unwrap();
    drain(&mut s);
    assert!(s.target("two").is_some());
    s.action(ActionsId(1), &[Value::str(&"b".repeat(24 << 20))])
        .unwrap();
    drain(&mut s);
    assert!(s.target("two").is_none());
    assert!(s.target("one").is_some());
}

/// A group appended, or the groups reordered, in the turn that breaks a kept window: the
/// refusal is the first in the new document order.
#[test]
fn a_changed_group_order_refuses_at_the_first_window_in_the_new_order() {
    let (p, mut s) = boot(
        &format!(
            r#"component App
  state groups = [1]
  state broken = false
  action grow
    groups = [1, 2]
    broken = true
  view
    column position="relative"
      for group in groups key=group
        column position="relative"
          {PORT} testId=`port-${{group}}`
            for i in range(32) key=(i / ((group == 1 and broken) ? 0 : 1))
              view height=24
          column position="relative"
            for j in [1] key=(j / ((group == 2 and broken) ? 0 : 1))
              view height=24
"#
        ),
        crate::DYNAMIC,
    );
    let window = keyed(&p).into_iter().find(|(_, w)| *w).unwrap().0;
    let epoch = s.reader().epoch();
    let refused = s.action(ActionsId(0), &[]).unwrap_err();
    let (site, cause) = refused_at(&refused).expect("a site");
    assert_eq!(site, ReadSite::Region(window), "{refused:?}");
    assert!(matches!(cause, Trap::NonFiniteKey { .. }), "{refused:?}");
    unchanged(&mut s, epoch);

    let (p, mut s) = boot(
        &format!(
            r#"component App
  state groups = [2, 1]
  state broken = false
  action flip
    groups = [1, 2]
    broken = true
  view
    column position="relative"
      for group in groups key=group
        column position="relative"
          {PORT} testId=`a-${{group}}`
            for i in range(32) key=(i / ((group == 2 and broken) ? 0 : 1))
              view height=24
          {PORT} testId=`b-${{group}}`
            for i in range(32) key=(i / ((group == 1 and broken) ? 0 : 1))
              view height=24
"#
        ),
        crate::DYNAMIC,
    );
    let windows: Vec<u32> = (keyed(&p).into_iter())
        .filter_map(|(r, w)| w.then_some(r))
        .collect();
    let epoch = s.reader().epoch();
    let refused = s.action(ActionsId(0), &[]).unwrap_err();
    let (site, cause) = refused_at(&refused).expect("a site");
    assert_eq!(site, ReadSite::Region(windows[1]), "{refused:?}");
    assert!(matches!(cause, Trap::NonFiniteKey { .. }), "{refused:?}");
    unchanged(&mut s, epoch);
}

/// Three window rows hold 48 MiB; the fourth's test id crosses the limit and its child
/// loop's key is not finite. The crossing refuses first, at the window, both while the
/// window is kept and when it opens.
#[test]
fn a_window_row_crossing_the_limit_refuses_before_its_child_traps() {
    for initial in ["true", "false"] {
        let (p, mut s) = boot(
            &format!(
                r#"component App
  state shown = {initial}
  state name = ""
  state divisor = 1
  action fail(id: string)
    shown = true
    name = id
    divisor = 0
  view
    column
      if shown
        {PORT} testId="window"
          for i in range(4) key=i
            column height=24 testId=name
              if i == 3
                for j in [1] key=(j / divisor)
                  view height=1
"#
            ),
            crate::DYNAMIC,
        );
        let window = keyed(&p).into_iter().find(|(_, w)| *w).unwrap().0;
        let epoch = s.reader().epoch();
        let refused = s
            .action(ActionsId(0), &[Value::str(&"n".repeat(16 << 20))])
            .unwrap_err();
        let (site, cause) = refused_at(&refused).expect("a site");
        assert_eq!(site, ReadSite::Region(window), "{initial}: {refused:?}");
        assert!(
            matches!(cause, Trap::ValueTooLarge { .. }),
            "{initial}: {refused:?}"
        );
        unchanged(&mut s, epoch);
    }
}
