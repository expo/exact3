//! Class 5 (Debugging & defect repair) and Class 6 (Native integration & visual editing) tasks (T09–T12).

use super::{BakeoffTask, RuntimeCheck, TaskClass};

const STUDIO_FORMA: &str = "\
forma app

theme
  accent = #2563eb  scheme=fixed
  danger = #dc2626  scheme=fixed
  card.bg = #ffffff  scheme=fixed
";

pub fn tasks() -> Vec<BakeoffTask> {
    vec![
        // T09: Class 5 — Debugging & defect repair (task 1)
        BakeoffTask {
            id: "T09_repair_read_after_assign",
            class: TaskClass::DebuggingAndDefectRepair,
            title: "Repair seeded Q9 action-snapshot read-after-assign defect",
            brief: "Diagnose and repair an action that increments counter `total` and then computes `runningDouble` and `auditLabel` from the updated total. Fix using Exact's settled Q9 pre-assign `let` binding (no `old(...)`).",
            contract_src: "\
component LedgerCounter
  state total = 0
  state runningDouble = 0
  state auditLabel = \"0\"
  action increment
    let next = total + 1
    total = next
    runningDouble = next * 2
    auditLabel = `Count ${next} (2x=${next * 2})`
  view
    column gap=8 padding=\"12px\"
      text auditLabel testId=\"audit\"
      button \"Increment\" press=increment testId=\"inc\"
",
            tsx_src: "\
component LedgerCounter() {
  state total = 0;
  state runningDouble = 0;
  state auditLabel = \"0\";
  action increment() {
    let next = total + 1;
    total = next;
    runningDouble = next * 2;
    auditLabel = `Count ${next} (2x=${next * 2})`;
  }
  return (
    <column gap={8} padding=\"12px\">
      <text testId=\"audit\">{auditLabel}</text>
      <button onPress={increment} testId=\"inc\">Increment</button>
    </column>
  );
}
",
            seeded_fault_contract: "\
component LedgerCounter
  state total = 0
  state runningDouble = 0
  action increment
    total = total + 1
    runningDouble = total * 2
  view
    button \"Increment\" press=increment
",
            seeded_fault_tsx: "\
component LedgerCounter() {
  state total = 0;
  state runningDouble = 0;
  action increment() {
    total = total + 1;
    runningDouble = total * 2;
  }
  return (<button onPress={increment}>Increment</button>);
}
",
            expected_contract_fault_id: "analyze-read-after-assign",
            expected_tsx_fault_id: "analyze-read-after-assign",
            forma_src: STUDIO_FORMA,
            forma_token: "danger",
            forma_new_value: "#b91c1c",
            max_plan_bytes: 8_192,
            runtime_check: RuntimeCheck::BootRoot,
        },
        // T10: Class 5 — Debugging & defect repair (task 2)
        BakeoffTask {
            id: "T10_repair_focus_and_race",
            class: TaskClass::DebuggingAndDefectRepair,
            title: "Repair async entity-switch stale-reply race via screen-owned resource",
            brief: "Diagnose a stale-reply and retained-draft race when navigating between /docs/1 and /docs/2, and repair it by moving local draft state and the getDoc resource into a route-screen component DocEditor so entity replace atomically retires both.",
            contract_src: "\
shape Doc
  id: string
  heading: string

source getDoc(id: string) as shape Doc
  url \"https://docs.example/docs/{id}\"

routes nav
  index \"/\"
  doc \"/docs/:id\"

component DocsShell
  view
    column
      if top(nav).name == \"doc\"
        DocEditor(id=top(nav).params.id)

component DocEditor
  props
    id: string
  state draft = \"\"
  resource doc = getDoc(id) as shape Doc
  action setDraft(v: string)
    draft = v
  view
    column gap=8
      text `${doc.heading}|${draft}` testId=\"doc-summary\"
      input value=draft input=setDraft aria-label=\"Draft\" testId=\"doc-draft\"
",
            tsx_src: "\
shape Doc {
  id: string;
  heading: string;
}

source getDoc(id: string): Doc {
  url \"https://docs.example/docs/{id}\";
}

routes nav {
  index \"/\";
  doc \"/docs/:id\";
}

component DocsShell() {
  return (
    <column>
      {top(nav).name === \"doc\" && (
        <DocEditor id={top(nav).params.id} />
      )}
    </column>
  );
}

component DocEditor(id: string) {
  state draft = \"\";
  resource doc = getDoc(id) as Doc;
  action setDraft(v: string) {
    draft = v;
  }
  return (
    <column gap={8}>
      <text testId=\"doc-summary\">{`${doc.heading}|${draft}`}</text>
      <input value={draft} onInput={setDraft} aria-label=\"Draft\" testId=\"doc-draft\" />
    </column>
  );
}
",
            seeded_fault_contract: "\
component DocsShell
  view
    column
      button press=missingAction
",
            seeded_fault_tsx: "\
component DocsShell() {
  state xs = [\"a\", \"b\"];
  return (<column>{xs.map((x) => (<text>{x}</text>))}</column>);
}
",
            expected_contract_fault_id: "type-unknown-name",
            expected_tsx_fault_id: "tsx-each-missing-key",
            forma_src: STUDIO_FORMA,
            forma_token: "accent",
            forma_new_value: "#0284c7",
            max_plan_bytes: 16_384,
            runtime_check: RuntimeCheck::EntityReplace {
                initial_url: "/docs/1",
                replace_url: "/docs/2",
                first_id: "1",
                second_id: "2",
                input_test_id: "doc-draft",
            },
        },
        // T11: Class 6 — Native integration & visual editing (task 1)
        BakeoffTask {
            id: "T11_native_door_haptics",
            class: TaskClass::NativeIntegrationAndVisualEdit,
            title: "Wire native haptic feedback action gated by modules/door double schema",
            brief: "Wire a UI action that tracks haptic pulse invocations and pairs with a native package schema validated through modules/door Binding::Double (capability grant, typed intensity range 1..=100, and clean completion).",
            contract_src: "\
component HapticsDemo
  state pulses = 0
  state lastIntensity = 50
  derive status = `Pulses: ${pulses} (intensity ${lastIntensity})`
  action pulseLight
    let next = pulses + 1
    pulses = next
    lastIntensity = 35
  action pulseStrong
    let next = pulses + 1
    pulses = next
    lastIntensity = 85
  view
    column gap=10 padding=\"16px\"
      h1 \"Native Haptics\" testId=\"haptics-title\"
      text status testId=\"haptics-status\"
      row gap=8
        button \"Light tap\" press=pulseLight testId=\"btn-light\"
        button \"Strong tap\" press=pulseStrong testId=\"btn-strong\"
",
            tsx_src: "\
component HapticsDemo() {
  state pulses = 0;
  state lastIntensity = 50;
  derive status = `Pulses: ${pulses} (intensity ${lastIntensity})`;

  action pulseLight() {
    let next = pulses + 1;
    pulses = next;
    lastIntensity = 35;
  }
  action pulseStrong() {
    let next = pulses + 1;
    pulses = next;
    lastIntensity = 85;
  }

  return (
    <column gap={10} padding=\"16px\">
      <h1 testId=\"haptics-title\">Native Haptics</h1>
      <text testId=\"haptics-status\">{status}</text>
      <row gap={8}>
        <button onPress={pulseLight} testId=\"btn-light\">Light tap</button>
        <button onPress={pulseStrong} testId=\"btn-strong\">Strong tap</button>
      </row>
    </column>
  );
}
",
            seeded_fault_contract: "\
component HapticsDemo
  action pulse
    unknownNativeCmd(42)
  view
    button \"Pulse\" press=pulse
",
            seeded_fault_tsx: "\
component HapticsDemo() {
  state x = window.navigator;
  return (<text>{x}</text>);
}
",
            expected_contract_fault_id: "type-unknown-command",
            expected_tsx_fault_id: "tsx-no-ambient-global",
            forma_src: STUDIO_FORMA,
            forma_token: "accent",
            forma_new_value: "#7c3aed",
            max_plan_bytes: 10_240,
            runtime_check: RuntimeCheck::NativeDoorDouble,
        },
        // T12: Class 6 — Native integration & visual editing (task 2)
        BakeoffTask {
            id: "T12_forma_visual_edit",
            class: TaskClass::NativeIntegrationAndVisualEdit,
            title: "Targeted Exact Studio / Forma visual edit with P19 call-site round-trip",
            brief: "Build a multi-instance Chip row component whose second call site resolves distinct P19 call-site provenance alongside a Forma design token edit (Op::SetToken + byte-exact undo inverse).",
            contract_src: "\
component StudioSurface
  view
    column gap=8 padding=\"16px\"
      Chip(label=\"Primary\", tone=\"accent\")
      Chip(label=\"Secondary\", tone=\"neutral\")

component Chip
  props
    label: string
    tone: string
  state active = false
  derive swatch = tone == \"accent\" ? \"#2563eb\" : \"#374151\"
  action toggle
    active = !active
  view
    row gap=6 padding=\"6px 12px\" border-radius=12 background-color=\"#1e293b\"
      text `${label}[${swatch}]:${active ? \"on\" : \"off\"}` color=\"#ffffff\" testId=\"chip-label\"
      button \"Toggle\" press=toggle testId=\"toggle\" width=76
",
            tsx_src: "\
component StudioSurface() {
  return (
    <column gap={8} padding=\"16px\">
      <Chip label=\"Primary\" tone=\"accent\" />
      <Chip label=\"Secondary\" tone=\"neutral\" />
    </column>
  );
}

component Chip(label: string, tone: string) {
  state active = false;
  derive swatch = tone === \"accent\" ? \"#2563eb\" : \"#374151\";
  action toggle() {
    active = !active;
  }
  return (
    <row gap={6} padding=\"6px 12px\" borderRadius={12} backgroundColor=\"#1e293b\">
      <text color=\"#ffffff\" testId=\"chip-label\">{`${label}[${swatch}]:${active ? \"on\" : \"off\"}`}</text>
      <button onPress={toggle} testId=\"toggle\" width={76}>Toggle</button>
    </row>
  );
}
",
            seeded_fault_contract: "\
component StudioSurface
  view
    column
      Chip(label=\"Primary\", tone=\"accent\", bogus=1)
component Chip
  props
    label: string
    tone: string
  view
    text label
",
            seeded_fault_tsx: "\
component StudioSurface() {
  return (<column><Chip {...dynamicProps} /></column>);
}
component Chip(label: string, tone: string) {
  return (<text>{label}</text>);
}
",
            expected_contract_fault_id: "type-unknown-prop",
            expected_tsx_fault_id: "tsx-no-dynamic-spread",
            forma_src: STUDIO_FORMA,
            forma_token: "card.bg",
            forma_new_value: "#f8fafc",
            max_plan_bytes: 12_288,
            runtime_check: RuntimeCheck::CompiledComponentToggle {
                defs: 1,
                uses: 2,
                target_use: 1,
                slot_name: "active",
            },
        },
    ]
}
