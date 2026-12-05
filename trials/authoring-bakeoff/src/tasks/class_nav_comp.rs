//! Class 3 (Multi-screen navigation) and Class 4 (Component reuse & composition) tasks (T05–T08).

use super::{BakeoffTask, RuntimeCheck, TaskClass};

const COMP_FORMA: &str = "\
forma app

theme
  brand = #2563eb  scheme=fixed
  neutral = #374151  scheme=fixed
  surface = #ffffff  scheme=fixed
";

pub fn tasks() -> Vec<BakeoffTask> {
    vec![
        // T05: Class 3 — Multi-screen navigation (task 1)
        BakeoffTask {
            id: "T05_tabbed_workspace",
            class: TaskClass::MultiScreenNavigation,
            title: "Multi-tab workspace with deep-linked detail route and query filter",
            brief: "Build a 3-tab app (home, inbox, settings) with a nested /inbox/:id detail route, search query param filter, deep link support, tab switching actions, and explicit notfound fallback.",
            contract_src: "\
routes nav
  tab home \"/\"
  tab inbox \"/inbox\"
    thread \"/inbox/:id\"
  tab settings \"/settings\"
  notfound

component Workspace
  derive filter = searchParam(top(nav), \"filter\")
  action toHome
    nav = select(nav, \"home\")
  action toInbox
    nav = select(nav, \"inbox\")
  action toSettings
    nav = select(nav, \"settings\")
  action openThread(id: string)
    nav = push(nav, path(\"thread\", id))
  action goBack
    nav = back(nav)
  view
    column gap=8 padding=\"12px\"
      row gap=8 testId=\"tabs\"
        button \"Home\" press=toHome testId=\"tab-home\"
        button \"Inbox\" press=toInbox testId=\"tab-inbox\"
        button \"Settings\" press=toSettings testId=\"tab-settings\"
      if top(nav).name == \"home\"
        text \"Home dashboard\" testId=\"home-view\"
      if top(nav).name == \"inbox\"
        column gap=6 testId=\"inbox-view\"
          text `Filter: ${filter}` testId=\"filter-label\"
          button \"Open Thread 42\" press=openThread(\"42\") testId=\"open-42\"
      if top(nav).name == \"thread\"
        column gap=6 testId=\"thread-view\"
          text `Thread ${top(nav).params.id}` testId=\"thread-id\"
          button \"Back\" press=goBack testId=\"back\"
      if top(nav).name == \"settings\"
        text \"Preferences\" testId=\"settings-view\"
      if top(nav).name == \"notfound\"
        text \"Route not found\" testId=\"notfound-view\"
",
            tsx_src: "\
routes nav {
  tab home \"/\";
  tab inbox \"/inbox\" {
    thread \"/inbox/:id\";
  }
  tab settings \"/settings\";
  notfound;
}

component Workspace() {
  derive filter = searchParam(top(nav), \"filter\");

  action toHome() {
    nav = select(nav, \"home\");
  }
  action toInbox() {
    nav = select(nav, \"inbox\");
  }
  action toSettings() {
    nav = select(nav, \"settings\");
  }
  action openThread(id: string) {
    nav = push(nav, path(\"thread\", id));
  }
  action goBack() {
    nav = back(nav);
  }

  return (
    <column gap={8} padding=\"12px\">
      <row gap={8} testId=\"tabs\">
        <button onPress={toHome} testId=\"tab-home\">Home</button>
        <button onPress={toInbox} testId=\"tab-inbox\">Inbox</button>
        <button onPress={toSettings} testId=\"tab-settings\">Settings</button>
      </row>
      {top(nav).name === \"home\" && (<text testId=\"home-view\">Home dashboard</text>)}
      {top(nav).name === \"inbox\" && (
        <column gap={6} testId=\"inbox-view\">
          <text testId=\"filter-label\">{`Filter: ${filter}`}</text>
          <button onPress={openThread(\"42\")} testId=\"open-42\">Open Thread 42</button>
        </column>
      )}
      {top(nav).name === \"thread\" && (
        <column gap={6} testId=\"thread-view\">
          <text testId=\"thread-id\">{`Thread ${top(nav).params.id}`}</text>
          <button onPress={goBack} testId=\"back\">Back</button>
        </column>
      )}
      {top(nav).name === \"settings\" && (<text testId=\"settings-view\">Preferences</text>)}
      {top(nav).name === \"notfound\" && (<text testId=\"notfound-view\">Route not found</text>)}
    </column>
  );
}
",
            seeded_fault_contract: "\
routes nav
  tab inbox \"/inbox\"
    thread \"/inbox/:id\"
    compose \"/inbox/new\"
  notfound
component Workspace
  view
    text top(nav).name
",
            seeded_fault_tsx: "\
routes nav {
  tab inbox \"/inbox\" {
    thread \"/inbox/:id\";
    compose \"/inbox/new\";
  }
  notfound;
}
component Workspace() {
  return (<text>{top(nav).name}</text>);
}
",
            expected_contract_fault_id: "route-shadowed",
            expected_tsx_fault_id: "route-shadowed",
            forma_src: COMP_FORMA,
            forma_token: "brand",
            forma_new_value: "#1d4ed8",
            max_plan_bytes: 16_384,
            runtime_check: RuntimeCheck::DeepLinkRoute {
                url: "/inbox/42?filter=unread",
                min_routes: 5,
            },
        },
        // T06: Class 3 — Multi-screen navigation (task 2)
        BakeoffTask {
            id: "T06_modal_sheet_guard",
            class: TaskClass::MultiScreenNavigation,
            title: "Modal compose sheet with unsaved-changes back guard",
            brief: "Build a list screen with a modal compose sheet route (/compose) that guards back dismissal when unsaved draft text exists, prompting confirmation before discarding or returning home.",
            contract_src: "\
routes nav
  list \"/\"
    compose \"/compose\"
  notfound

component ComposerApp
  state draft = \"\"
  state confirmDiscard = false
  derive dirty = draft.trim().length > 0
  action openCompose
    nav = push(nav, path(\"compose\"))
  action updateDraft(v: string)
    draft = v
    confirmDiscard = false
  action requestClose
    if dirty and not confirmDiscard
      confirmDiscard = true
    else
      draft = \"\"
      confirmDiscard = false
      nav = go(nav, path(\"list\"))
  action discardNow
    draft = \"\"
    confirmDiscard = false
    nav = go(nav, path(\"list\"))
  view
    column gap=10 padding=\"16px\"
      if top(nav).name == \"list\"
        column gap=8 testId=\"list\"
          h1 \"Messages\" testId=\"list-title\"
          button \"New message\" press=openCompose testId=\"open-compose\"
      if top(nav).name == \"compose\"
        column gap=8 testId=\"compose-sheet\"
          h1 \"Compose\" testId=\"sheet-title\"
          input value=draft input=updateDraft aria-label=\"Message\" testId=\"draft\"
          button \"Close\" press=requestClose testId=\"close\"
          if confirmDiscard
            row gap=8 testId=\"guard-banner\"
              text \"Discard unsaved message?\" testId=\"guard-text\"
              button \"Discard\" press=discardNow testId=\"confirm-discard\"
",
            tsx_src: "\
routes nav {
  list \"/\" {
    sheet compose \"/compose\" backGuarded;
  }
  notfound;
}

component ComposerApp() {
  state draft = \"\";
  state confirmDiscard = false;
  derive dirty = draft.trim().length > 0;

  action openCompose() {
    nav = push(nav, path(\"compose\"));
  }
  action updateDraft(v: string) {
    draft = v;
    confirmDiscard = false;
  }
  action requestClose() {
    if (dirty && !confirmDiscard) {
      confirmDiscard = true;
    } else {
      draft = \"\";
      confirmDiscard = false;
      nav = go(nav, path(\"list\"));
    }
  }
  action discardNow() {
    draft = \"\";
    confirmDiscard = false;
    nav = go(nav, path(\"list\"));
  }

  return (
    <column gap={10} padding=\"16px\">
      {top(nav).name === \"list\" && (
        <column gap={8} testId=\"list\">
          <h1 testId=\"list-title\">Messages</h1>
          <button onPress={openCompose} testId=\"open-compose\">New message</button>
        </column>
      )}
      {top(nav).name === \"compose\" && (
        <column gap={8} testId=\"compose-sheet\">
          <h1 testId=\"sheet-title\">Compose</h1>
          <input value={draft} onInput={updateDraft} aria-label=\"Message\" testId=\"draft\" />
          <button onPress={requestClose} testId=\"close\">Close</button>
          {confirmDiscard && (
            <row gap={8} testId=\"guard-banner\">
              <text testId=\"guard-text\">Discard unsaved message?</text>
              <button onPress={discardNow} testId=\"confirm-discard\">Discard</button>
            </row>
          )}
        </column>
      )}
    </column>
  );
}
",
            seeded_fault_contract: "\
routes nav
  compose \"/compose\"
component ComposerApp
  view
    text top(nav).name
",
            seeded_fault_tsx: "\
routes nav {
  compose \"/compose\";
}
component ComposerApp() {
  return (<text>{top(nav).name}</text>);
}
",
            expected_contract_fault_id: "route-root",
            expected_tsx_fault_id: "route-root",
            forma_src: COMP_FORMA,
            forma_token: "neutral",
            forma_new_value: "#1f2937",
            max_plan_bytes: 16_384,
            runtime_check: RuntimeCheck::DeepLinkRoute {
                url: "/compose",
                min_routes: 3,
            },
        },
        // T07: Class 4 — Component reuse & composition (task 1)
        BakeoffTask {
            id: "T07_design_system_badges",
            class: TaskClass::ComponentReuseAndComposition,
            title: "7-variant stateful interactive design-system Badge matrix",
            brief: "Build a reusable stateful interactive Badge component supporting 7 visual variants (primary, secondary, success, warning, danger, info, muted) with isolated per-instance toggle state compiled once into component_defs.",
            contract_src: "\
component BadgeShowcase
  view
    column gap=6
      Badge(label=\"Build\", variant=\"primary\")
      Badge(label=\"Queue\", variant=\"secondary\")
      Badge(label=\"Checks\", variant=\"success\")
      Badge(label=\"Latency\", variant=\"warning\")
      Badge(label=\"Alerts\", variant=\"danger\")
      Badge(label=\"Audit\", variant=\"info\")
      Badge(label=\"Archive\", variant=\"muted\")

component Badge
  props
    label: string
    variant: string
  state selected = false
  derive tone = variant == \"danger\" ? \"D\" : variant == \"warning\" ? \"W\" : variant == \"success\" ? \"OK\" : variant == \"info\" ? \"I\" : variant == \"primary\" ? \"P\" : variant == \"secondary\" ? \"S\" : \"M\"
  derive caption = `${label} [${tone}:${selected ? \"on\" : \"off\"}]`
  action toggle
    selected = !selected
  view
    row gap=8 padding=\"6px 10px\" border-radius=8 background-color=\"#1d4ed8\"
      text caption color=\"#ffffff\" font-size=13 font-weight=600 testId=\"label\"
      button \"Toggle\" press=toggle testId=\"toggle\" width=84
",
            tsx_src: "\
component BadgeShowcase() {
  return (
    <column gap={6}>
      <Badge label=\"Build\" variant=\"primary\" />
      <Badge label=\"Queue\" variant=\"secondary\" />
      <Badge label=\"Checks\" variant=\"success\" />
      <Badge label=\"Latency\" variant=\"warning\" />
      <Badge label=\"Alerts\" variant=\"danger\" />
      <Badge label=\"Audit\" variant=\"info\" />
      <Badge label=\"Archive\" variant=\"muted\" />
    </column>
  );
}

component Badge(label: string, variant: string) {
  state selected = false;
  derive tone = variant === \"danger\" ? \"D\" : variant === \"warning\" ? \"W\" : variant === \"success\" ? \"OK\" : variant === \"info\" ? \"I\" : variant === \"primary\" ? \"P\" : variant === \"secondary\" ? \"S\" : \"M\";
  derive caption = `${label} [${tone}:${selected ? \"on\" : \"off\"}]`;
  action toggle() {
    selected = !selected;
  }
  return (
    <row gap={8} padding=\"6px 10px\" borderRadius={8} backgroundColor=\"#1d4ed8\">
      <text color=\"#ffffff\" fontSize={13} fontWeight={600} testId=\"label\">{caption}</text>
      <button onPress={toggle} testId=\"toggle\" width={84}>Toggle</button>
    </row>
  );
}
",
            seeded_fault_contract: "\
component BadgeShowcase
  view
    column
      Badge(label=\"Build\")
component Badge
  props
    label: string
    variant: string
  view
    text label
",
            seeded_fault_tsx: "\
component BadgeShowcase() {
  return (<column><Badge label=\"Build\" /></column>);
}
component Badge(label: string, variant: string) {
  return (<text>{label}</text>);
}
",
            expected_contract_fault_id: "syntax-missing-prop",
            expected_tsx_fault_id: "syntax-missing-prop",
            forma_src: COMP_FORMA,
            forma_token: "brand",
            forma_new_value: "#1e40af",
            max_plan_bytes: 12_288,
            runtime_check: RuntimeCheck::CompiledComponentToggle {
                defs: 1,
                uses: 7,
                target_use: 2,
                slot_name: "selected",
            },
        },
        // T08: Class 4 — Component reuse & composition (task 2)
        BakeoffTask {
            id: "T08_slotted_card_shell",
            class: TaskClass::ComponentReuseAndComposition,
            title: "Slotted Card shell with parent-scoped children and themed surface",
            brief: "Build a reusable slotted Card component with a title prop and static slot_fill_refs children, instantiated twice with parent-scoped reactive expressions and themed styling.",
            contract_src: "\
component Dashboard
  state activeUsers = 128
  state pendingJobs = 4
  view
    column gap=12 padding=\"16px\"
      Card(title=\"Traffic\")
        text `Active users: ${activeUsers}` testId=\"fill-traffic\"
      Card(title=\"Queue\")
        text `Pending jobs: ${pendingJobs}` testId=\"fill-queue\"

component Card
  props
    title: string
  slot
  view
    column gap=6 padding=\"12px\" border-radius=10 background-color=\"#f8fafc\"
      text title font-size=15 font-weight=700 testId=\"card-title\"
      children
",
            tsx_src: "\
component Dashboard() {
  state activeUsers = 128;
  state pendingJobs = 4;
  return (
    <column gap={12} padding=\"16px\">
      <Card title=\"Traffic\">
        <text testId=\"fill-traffic\">{`Active users: ${activeUsers}`}</text>
      </Card>
      <Card title=\"Queue\">
        <text testId=\"fill-queue\">{`Pending jobs: ${pendingJobs}`}</text>
      </Card>
    </column>
  );
}

component Card(title: string, children?: Slot) {
  return (
    <column gap={6} padding=\"12px\" borderRadius={10} backgroundColor=\"#f8fafc\">
      <text fontSize={15} fontWeight={700} testId=\"card-title\">{title}</text>
      {children}
    </column>
  );
}
",
            seeded_fault_contract: "\
component Dashboard
  view
    column
      Card(title=\"Traffic\")
        text \"Body\"
component Card
  props
    title: string
  view
    text title
",
            seeded_fault_tsx: "\
component Dashboard() {
  return (<column><Card title=\"Traffic\"><text>Body</text></Card></column>);
}
component Card(title: string) {
  return (<text>{title}</text>);
}
",
            expected_contract_fault_id: "syntax-no-slot",
            expected_tsx_fault_id: "syntax-no-slot",
            forma_src: COMP_FORMA,
            forma_token: "surface",
            forma_new_value: "#f1f5f9",
            max_plan_bytes: 12_288,
            runtime_check: RuntimeCheck::SlottedComponent {
                defs: 1,
                uses: 2,
                slot_fills: 2,
            },
        },
    ]
}
