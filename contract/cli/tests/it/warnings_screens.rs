//! Screen swaps that should use routes.

use super::warnings::warned;

const SCREEN: &str = "lower-screen-by-state";

/// The line `needle` is on, from 1.
fn line_of(src: &str, needle: &str) -> u32 {
    let at = src
        .find(needle)
        .unwrap_or_else(|| panic!("{needle}\n{src}"));
    src[..at].matches('\n').count() as u32 + 1
}

/// recipe-finder's page: its screens chosen in `choice`, inside one
/// `scroll` under a bar laid out by hand, with no `header` (LLP 1116.005).
fn finder(choice: &str) -> String {
    let choice: String = choice.lines().map(|l| format!("        {l}\n")).collect();
    format!(
        "type Meal = {{\n  id: string,\n  name: string,\n}}\ncomponent App\n  state query = \"\"\n  state chosen = []\n  state shared = \"\"\n  state tab = \"all\"\n  state open2 = false\n  resource meals = searchMeals(query) as shape Meal[] else empty()\n  resource viewport = exactViewport() as shape Meal else empty()\n  derive showingDetail = chosen.length > 0\n  action edit(v: string)\n    query = v\n  action open(m: Meal)\n    chosen = [m]\n  action back\n    chosen = []\n  action share(m: Meal)\n    shared = m.name\n  action pick(t: string)\n    tab = t\n    chosen = []\n  action toggle\n    open2 = !open2\n  view\n    column height=\"100%\" display=\"flex\" flex-direction=\"column\"\n      row padding=16\n        text \"Recipe Finder\" font-weight=700\n      scroll flex=1 min-height=0\n{choice}"
    )
}

/// The detail: Back, its heading deep in its layout, one more control.
const DETAIL: &str = "  column gap=16\n    button press=back testId=\"back\"\n      text \"Back to recipes\"\n    row gap=16\n      column\n        text m.name role=\"heading\" aria-level=1\n    button press=share(m) testId=\"share\"\n      text \"Share\"\n";
/// The list: its heading, a search field and rows that open the detail.
const LIST: &str = "  column gap=16\n    text \"What sounds good today?\" role=\"heading\" aria-level=1\n    input value=query input=edit type=\"search\" aria-label=\"Search\"\n    for m in meals key=m.id\n      button press=open(m) testId=`meal-${m.id}`\n        text m.name\n";

#[test]
fn screens_swapped_by_state_without_routes_are_named_with_the_repair() {
    // recipe-finder: Back left the app, a reload lost the recipe.
    let when = format!(
        "if showingDetail\n  for m in chosen key=m.id\n{}else\n{LIST}",
        DETAIL
            .replace("\n  ", "\n    ")
            .replacen("  column", "    column", 1)
    );
    let src = finder(&when);
    assert_eq!(
        warned(&src),
        [(SCREEN.to_string(), line_of(&src, "if showingDetail"))]
    );
    let (_, warnings) = contract::compile_warned(&src);
    let m = &warnings[0].message;
    assert!(
        m.starts_with("this `if` swaps the page between screens by state")
            && m.contains("the browser's Back leaves the app, a reload loses the place and no screen can be linked")
            && m.contains("`routes` with a path for each, `push` to open one")
            && m.contains("`contract vocab screen`"),
        "{m}"
    );
    // The same screens through a `match` on the chosen option, and as a
    // chain with no last `else`, after a loading arm (flashcards).
    let matched = finder(&format!(
        "match first(chosen)\n  case some(m)\n{}  case none\n{}",
        DETAIL
            .replace("\n  ", "\n    ")
            .replacen("  column", "    column", 1),
        LIST.replace("\n  ", "\n    ")
            .replacen("  column", "    column", 1)
    ));
    assert_eq!(
        warned(&matched),
        [(SCREEN.to_string(), line_of(&matched, "match first"))]
    );
    let chain = finder(&format!("if pending(meals)\n  progress aria-label=\"Loading\"\nelif chosen.length == 0\n{LIST}elif chosen.length > 0\n  for m in chosen key=m.id\n{}", DETAIL.replace("\n  ", "\n    ").replacen("  column", "    column", 1)));
    assert_eq!(
        warned(&chain),
        [(SCREEN.to_string(), line_of(&chain, "if pending"))]
    );
    // event-rsvp's: a create form and an event's detail in one pane, the
    // form's Cancel the press that leaves it.
    let rsvp = "type Event = {\n  id: string,\n  title: string,\n}\ncomponent App:\n  state selected = \"1\"\n  state creating = false\n  state title = \"\"\n  state answer = \"\"\n  resource events = loadEvents() as shape Event[] else empty()\n  action newEvent:\n    creating = true\n  action back:\n    selected = \"\"\n    creating = false\n  action editTitle(v: string):\n    title = v\n  action create:\n    creating = false\n  action rsvp(r: string):\n    answer = r\n  view:\n    main height=\"100%\" display=\"flex\" flex-direction=\"column\":\n      row padding=16:\n        text \"gather\"\n        button press=newEvent testId=\"new-event\":\n          text \"Create event\"\n      scroll flex=1 min-height=0:\n        column flex=1 min-width=0 gap=18 testId=\"detail-pane\":\n          if creating:\n            column gap=22:\n              column gap=8:\n                text \"A new reason to get together.\" role=\"heading\" aria-level=2\n              input value=title input=editTitle aria-label=\"Event title\"\n              row gap=10:\n                button press=create testId=\"create-save\":\n                  text \"Create event\"\n                button press=back testId=\"create-cancel\":\n                  text \"Cancel\"\n          else:\n            for e in events.filter(x => x.id == selected) key=e.id:\n              column gap=24:\n                column gap=10:\n                  text e.title role=\"heading\" aria-level=2\n                row role=\"radiogroup\" aria-label=\"Your RSVP\":\n                  button role=\"radio\" aria-checked=(answer == \"going\") press=rsvp(\"going\"):\n                    text \"Going\"\n                  button role=\"radio\" aria-checked=(answer == \"maybe\") press=rsvp(\"maybe\"):\n                    text \"Maybe\"\n";
    assert_eq!(
        warned(rsvp),
        [
            (SCREEN.to_string(), line_of(rsvp, "if creating")),
            (
                "lower-termination-bound".into(),
                line_of(rsvp, "for e in events.filter")
            ),
        ]
    );
}

#[test]
fn routes_tabs_loading_empty_disclosure_and_overlays_are_not_named() {
    let detail = DETAIL
        .replace("\n  ", "\n    ")
        .replacen("  column", "    column", 1);
    let swap = format!("if showingDetail\n  for m in chosen key=m.id\n{detail}else\n{LIST}");
    for (case, choice) in [
        // Tabs: a state a `tab` reads its selection from.
        ("tabs", format!("row role=\"tablist\"\n  button role=\"tab\" aria-selected=(tab == \"all\") press=pick(\"all\")\n    text \"All\"\n  button role=\"tab\" aria-selected=(tab != \"all\") press=pick(\"saved\")\n    text \"Saved\"\nif tab == \"all\"\n{LIST}else\n{}", LIST.replace("What sounds good today?", "Saved"))),
        // A loading or error view: keyed on a resource.
        ("loading", format!("if pending(meals)\n  for m in meals key=m.id\n{detail}else\n{LIST}")),
        ("responsive", format!("if viewport.name == \"wide\"\n{LIST}else\n{LIST}")),
        // An empty state: one control.
        ("empty", format!("if chosen.length == 0\n  column\n    text \"Nothing chosen yet\" role=\"heading\"\n    button press=edit(\"\")\n      text \"Search\"\nelse\n{LIST}")),
        // Disclosure: an arm with no heading.
        ("disclosure", format!("if open2\n{LIST}else\n  button press=toggle\n    text \"Show the recipes\"\n  button press=edit(\"\")\n    text \"Clear\"")),
        // A swap no press inside it moves (the bar outside does).
        ("unmoved", format!("if showingDetail\n  for m in chosen key=m.id\n{}else\n{}", detail.replace("press=back", "press=share(m)"), LIST.replace("press=open(m)", "press=share(m)"))),
        // Inside a row, a dialog or a popover: theirs.
        ("row", format!("for n in meals key=n.id\n  {}", swap.replace('\n', "\n  "))),
        ("dialog", format!("dialog id=\"d\" closedby=\"any\"\n  {}", swap.replace('\n', "\n  "))),
        ("popover", format!("column id=\"p\" popover=\"auto\"\n  {}", swap.replace('\n', "\n  "))),
    ] {
        let src = finder(&choice);
        // The row case walks `chosen` in each meal's row: `lower-row-lookup`'s, not this one's.
        let named: Vec<_> = warned(&src)
            .into_iter()
            .filter(|(id, _)| id != "lower-row-lookup")
            .collect();
        assert_eq!(named, [], "{case}\n{src}");
    }
    // A kept setting: a `persist` state.
    let kept = finder(
        &format!("if tab == \"all\"\n  for m in chosen key=m.id\n{detail}else\n{LIST}")
            .replace("press=back", "press=pick(\"x\")"),
    )
    .replace("state tab = \"all\"", "state tab = \"all\" persist");
    assert_eq!(warned(&kept), []);
}

fn siblings(first: &str, second: &str) -> String {
    finder(&format!("if {first}\n{LIST}if {second}\n{LIST}"))
        .replace("  derive showingDetail", "  derive wide = viewport.name == \"wide\"\n  derive phoneDetail = showingDetail\n  derive mixed = wide || pending(meals)\n  derive mixedState = wide || open2\n  derive showingDetail")
}

#[test]
fn complementary_sibling_screens_are_named_once_at_the_first_if() {
    for (first, second) in [
        ("showingDetail", "!showingDetail"),
        ("!showingDetail", "showingDetail"),
        ("!showingDetail", "!!showingDetail"),
        ("chosen.length == 0", "chosen.length != 0"),
        ("wide || !phoneDetail", "wide || phoneDetail"),
        ("!phoneDetail || wide", "wide || phoneDetail"),
        (
            "viewport.name == \"wide\" || showingDetail",
            "viewport.name == \"wide\" || !showingDetail",
        ),
    ] {
        let src = siblings(first, second);
        assert_eq!(
            warned(&src),
            [(SCREEN.to_string(), line_of(&src, &format!("if {first}")))],
            "{first} / {second}"
        );
    }
}

#[test]
fn unrelated_responsive_and_loading_siblings_stay_quiet() {
    for (first, second) in [
        ("showingDetail", "open2"),
        ("wide", "!wide"),
        ("wide || showingDetail", "!wide || !showingDetail"),
        (
            "viewport.name == \"wide\" || showingDetail",
            "viewport.name == \"narrow\" || !showingDetail",
        ),
        ("mixed || showingDetail", "mixed || !showingDetail"),
        (
            "mixedState || showingDetail",
            "mixedState || !showingDetail",
        ),
        ("pending(meals)", "!pending(meals)"),
        (
            "pending(meals) || showingDetail",
            "!(pending(meals) || showingDetail)",
        ),
        ("wide || pending(meals)", "wide || !pending(meals)"),
    ] {
        let src = siblings(first, second);
        assert_eq!(warned(&src), [], "{first} / {second}");
    }
}

#[test]
fn sibling_swaps_keep_the_screen_exemptions_and_outermost_warning() {
    let pair = format!("if showingDetail\n{LIST}if !showingDetail\n{LIST}");
    for choice in [
        format!(
            "dialog id=\"d\" closedby=\"any\"\n  {}",
            pair.replace('\n', "\n  ")
        ),
        format!("column role=\"tabpanel\"\n  {}", pair.replace('\n', "\n  ")),
        format!("if showingDetail\n{LIST}if !showingDetail\n  text \"Empty\""),
        pair.replace("press=open(m)", "press=share(m)"),
    ] {
        assert_eq!(warned(&finder(&choice)), []);
    }
    let kept = siblings("tab == \"all\"", "tab != \"all\"")
        .replace("state tab = \"all\"", "state tab = \"all\" persist")
        .replace("press=open(m)", "press=pick(\"saved\")");
    assert_eq!(warned(&kept), []);
    let selected = format!(
        "button role=\"radio\" aria-checked=showingDetail press=back\n  text \"Detail\"\n{pair}"
    );
    assert_eq!(warned(&finder(&selected)), []);

    let nested = pair.lines().map(|l| format!("  {l}\n")).collect::<String>();
    for choice in [
        format!("if showingDetail\n{nested}if !showingDetail\n{nested}"),
        format!("if showingDetail\n{nested}else\n{nested}"),
    ] {
        let src = finder(&choice);
        assert_eq!(
            warned(&src),
            [(SCREEN.to_string(), line_of(&src, "if showingDetail"))]
        );
    }
}

#[test]
fn responsive_chain_with_a_disclosure_stays_quiet() {
    let search = LIST.replace("press=open(m)", "press=toggle");
    let src = finder(&format!(
        "if viewport.name == \"wide\"\n{search}elif open2\n  button press=toggle\n    text \"Close\"\nelse\n{search}"
    ));
    assert_eq!(warned(&src), []);
}

#[test]
fn persisted_state_in_a_viewport_arm_does_not_hide_a_later_screen_swap() {
    let detail = DETAIL
        .replace("\n  ", "\n    ")
        .replacen("  column", "    column", 1);
    let src = finder(&format!(
        "if viewport.name == \"wide\" && hidden\n  text \"Hidden\"\nelif showingDetail\n  for m in chosen key=m.id\n{detail}elif !showingDetail\n{LIST}"
    ))
    .replace("  state open2", "  state hidden = false persist\n  state open2");
    assert_eq!(
        warned(&src),
        [(SCREEN.to_string(), line_of(&src, "if viewport"))]
    );
}

#[test]
fn sibling_comparisons_accept_option_and_list_operands() {
    let cases = [
        ("selected == some(id)", "selected != some(id)"),
        ("chosen == []", "chosen != []"),
        (
            "chosen.length == (open2 ? 0 : 1)",
            "chosen.length != (open2 ? 0 : 1)",
        ),
    ];
    let results: Vec<_> = cases
        .iter()
        .map(|(first, second)| {
            let src = siblings(first, second)
                .replace(
                    "  state chosen",
                    "  state selected = some(\"x\")\n  state id = \"x\"\n  state chosen",
                )
                .replace(
                    "    chosen = [m]",
                    "    chosen = [m]\n    selected = some(m.id)",
                );
            (
                warned(&src),
                vec![(SCREEN.to_string(), line_of(&src, &format!("if {first}")))],
            )
        })
        .collect();
    for ((actual, expected), case) in results.iter().zip(cases) {
        assert_eq!(actual, expected, "{case:?}");
    }
}

/// A page named by one state, its arms without a heading, as 's classifieds app did:
/// `page == "browse"`, `"detail"`, `"form"`.
fn pages(choice: &str) -> String {
    let choice: String = choice.lines().map(|l| format!("      {l}\n")).collect();
    format!(
        "component App\n  state page = \"browse\"\n  state draft = \"\"\n  action go(p: string)\n    page = p\n  action edit(v: string)\n    draft = v\n  view\n    column height=\"100%\"\n{choice}"
    )
}

const BROWSE: &str = "  column\n    button press=go(\"detail\") testId=\"open\"\n      text \"Chair\"\n    button press=go(\"form\") testId=\"sell\"\n      text \"Sell\"\n";
const ITEM: &str = "  column\n    button press=go(\"browse\") testId=\"back\"\n      text \"Back to finds\"\n    button press=edit(\"hi\") testId=\"message\"\n      text \"Message seller\"\n";
const FORM: &str = "  column\n    input value=draft input=edit aria-label=\"Title\"\n    button press=go(\"browse\") testId=\"save\"\n      text \"Publish\"\n";

#[test]
fn pages_named_by_one_state_are_named_without_headings_and_when_kept() {
    // An `else if` chain, as classifieds wrote it.
    let chain = pages(&format!(
        "if page == \"browse\"\n{BROWSE}elif page == \"detail\"\n{ITEM}elif page == \"form\"\n{FORM}"
    ));
    assert_eq!(
        warned(&chain),
        [(SCREEN.to_string(), line_of(&chain, "if page == \"browse\""))]
    );
    // Sibling `if`s, the state kept across launches and arms also gated on the
    // width or another state, as the training and notes apps wrote them: named once.
    let siblings = pages(&format!(
        "if wide || page == \"browse\"\n{BROWSE}text \"between\"\nif page == \"detail\" && draft == \"\"\n{ITEM}if page == \"form\"\n{FORM}"
    ))
    .replace("state page = \"browse\"", "state page = \"browse\" persist\n  state wide = false");
    assert_eq!(
        warned(&siblings),
        [(SCREEN.to_string(), line_of(&siblings, "if wide || page"))]
    );
    // Two pages are judged as any swap: no heading, no warning.
    let two = pages(&format!(
        "if page == \"browse\"\n{BROWSE}elif page == \"detail\"\n{ITEM}"
    ));
    assert_eq!(warned(&two), []);
}

#[test]
fn a_swap_inside_a_route_is_named_and_the_routes_are_not() {
    // 's issue tracker: its detail chosen by `selected` inside the one route.
    let detail = DETAIL
        .replace("\n  ", "\n    ")
        .replacen("  column", "    column", 1);
    let swap = format!("if showingDetail\n  for m in chosen key=m.id\n{detail}else\n{LIST}");
    let list = LIST
        .replace("\n  ", "\n    ")
        .replacen("  column", "    column", 1);
    let stack = |home: &str| {
        let home: String = home.lines().map(|l| format!("    {l}\n")).collect();
        finder(&format!(
            "for e in stack(nav) key=e.id\n  if e.name == \"home\"\n{home}  if e.name == \"add\"\n{list}"
        ))
        .replacen("type Meal = {", "routes nav\n  home \"/\"\n    add \"/add\"\ntype Meal = {", 1)
    };
    let routed = stack(&swap);
    assert_eq!(
        warned(&routed),
        [(SCREEN.to_string(), line_of(&routed, "if showingDetail"))]
    );
    // A routed app's swap outside the stack is named too.
    let top = finder(&swap).replacen(
        "type Meal = {",
        "routes nav\n  home \"/\"\ntype Meal = {",
        1,
    );
    assert_eq!(
        warned(&top),
        [(SCREEN.to_string(), line_of(&top, "if showingDetail"))]
    );
    // Screens that are routes: quiet.
    assert_eq!(warned(&stack(LIST)), []);
}

#[test]
fn one_slot_wrapped_two_ways_by_state_is_one_screen() {
    // Caltrain's sky: the same content inside an aurora canvas or a plain
    // scroll, its toggle inside the content. Routed, so the wrapper's `if`
    // is walked inside the route.
    let frame = |plain: &str| {
        format!(
            "routes nav\n  home \"/\"\ncomponent App\n  state sky = true\n  state query = \"\"\n  action toggle\n    sky = !sky\n  action edit(v: string)\n    query = v\n  view\n    main\n      for e in stack(nav) key=e.id\n        if e.name == \"home\"\n          Frame(on=sky)\n            column\n              text \"Departures\" role=\"heading\" aria-level=1\n              input value=query input=edit aria-label=\"Search\"\n              button press=toggle testId=\"sky\"\n                text \"Sky\"\ncomponent Frame\n  props\n    on: bool\n  slot\n  view\n    if on\n      column testId=\"sky\" height=\"100%\"\n        scroll height=\"100%\"\n          children\n    else\n      scroll height=\"100%\"\n{plain}        children\n"
        )
    };
    assert_eq!(warned(&frame("")), []);
    // An arm with a screen of its own besides the slot is still a swap.
    let own = frame("        text \"Plain\" role=\"heading\" aria-level=1\n");
    assert_eq!(warned(&own), [(SCREEN.to_string(), line_of(&own, "if on"))]);
}

#[test]
fn top_nav_name_route_switch_is_exempt_from_screen_by_state() {
    let src = r#"routes nav:
  home "/" render=build
  detail "/detail" render=build

component App:
  action goDetail:
    nav = push(nav, "detail")
  action goHome:
    nav = back(nav)
  view:
    main:
      if top(nav).name == "home":
        column:
          h1 "Catalog"
          button press=goDetail:
            text "Open"
          button press=goHome:
            text "Refresh"
      else:
        column:
          h1 "Detail"
          button press=goHome:
            text "Back"
          button press=goDetail:
            text "Again"
"#;
    assert_eq!(warned(src), []);
}
