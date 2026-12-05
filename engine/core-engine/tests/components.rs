//! Phase 1 (LLP 1210.002 D1 & D2) execution tests in `engine/core`:
//! 1. 8x scaling on a 7-variant stateful + interactive component fixture
//!    (compiled-once `component_defs`, linear plan growth, O(1) per-instance updates,
//!    strict local frame isolation, and W1 seeded inline-duplication bound check).
//! 2. Per-use P19 provenance chaining (`call_site_span` + `def_span`) for a second call site.
//! 3. Atomic screen-local state + resource cancellation when replacing `/notes/1` with `/notes/2`
//!    (`OwnerLife::Retired`, `OwnerGone` on late reply, fresh mount for `/notes/2`, and
//!    non-entity query preservation).

use exact_core_engine::{CoreEngine, HostInputs};
use exact_core_plan::components::{DeliveryVerdict, OwnerLife};
use exact_engine_api::{Engine, Metrics, StyledPlatform, Verdict, Viewport};
use exact_kernel::style::metrics::Column;
use exact_plan::launch_set::{Launch, LaunchSet};
use exact_plan::{ComponentUsesId, EventKind, Plan, Value};

struct Measured;

impl StyledPlatform for Measured {
    fn measure(&self, r: &exact_scene::text::Measurement<'_>) -> Metrics {
        let width = match r.width {
            exact_scene::text::AxisOffer::Definite(w) => w,
            exact_scene::text::AxisOffer::MinContent => 0.,
            exact_scene::text::AxisOffer::MaxContent => f32::INFINITY,
        };
        let text: String = r.runs.iter().map(|run| run.text.as_ref()).collect();
        let size = r.runs.first().map_or(16.0, |run| run.style.font_size);
        let advance = size / 2.;
        let wrap = ((width / advance).floor() as usize).max(1);
        let n = text.chars().count();
        let lines = n.max(1).div_ceil(wrap);
        Metrics::new(
            (advance * n.min(wrap) as f32).min(width),
            size * lines as f32,
            size * 0.8,
        )
    }
}

fn host_inputs() -> HostInputs {
    HostInputs {
        viewport: Viewport {
            width: 800.0,
            height: 600.0,
            font: 16.0,
        },
        platform: Box::new(Measured),
        column: Column::Web,
    }
}

/// Build a 7-variant stateful + interactive component fixture with `n` call sites.
fn badge_fixture(n: usize) -> String {
    const VARIANTS: [&str; 7] = [
        "primary",
        "secondary",
        "success",
        "warning",
        "danger",
        "info",
        "muted",
    ];
    let mut s = String::from("component App\n  view\n    column\n");
    for i in 0..n {
        let variant = VARIANTS[i % VARIANTS.len()];
        s.push_str(&format!(
            "      Badge(label=\"Item {i}\", variant=\"{variant}\")\n"
        ));
    }
    s.push_str(
        "\ncomponent Badge\n\
         \x20\x20props\n\
         \x20\x20\x20\x20label: string\n\
         \x20\x20\x20\x20variant: string\n\
         \x20\x20state selected = false\n\
         \x20\x20derive tone = (\n\
         \x20\x20\x20\x20variant == \"primary\" ? \"P\" :\n\
         \x20\x20\x20\x20variant == \"secondary\" ? \"S\" :\n\
         \x20\x20\x20\x20variant == \"success\" ? \"OK\" :\n\
         \x20\x20\x20\x20variant == \"warning\" ? \"W\" :\n\
         \x20\x20\x20\x20variant == \"danger\" ? \"D\" :\n\
         \x20\x20\x20\x20variant == \"info\" ? \"I\" : \"M\")\n\
         \x20\x20derive summary = `${label} [${tone}:${selected ? \"on\" : \"off\"}]`\n\
         \x20\x20action toggle\n\
         \x20\x20\x20\x20selected = !selected\n\
         \x20\x20view\n\
         \x20\x20\x20\x20column\n\
         \x20\x20\x20\x20\x20\x20text summary testId=\"label\"\n\
         \x20\x20\x20\x20\x20\x20button \"Toggle\" press=toggle testId=\"toggle\" width=96\n",
    );
    s
}

#[test]
fn eight_x_scaling_on_seven_variant_stateful_interactive_component() {
    let src_10 = badge_fixture(10);
    let src_80 = badge_fixture(80);

    let plan_10 = Plan::decode(&contract::compile(&src_10).unwrap().encode()).unwrap();
    let plan_80 = Plan::decode(&contract::compile(&src_80).unwrap().encode()).unwrap();

    // 1. Compiled-once invariant: exactly 1 ComponentDef regardless of 8x use scaling.
    assert_eq!(plan_10.component_defs.len(), 1);
    assert_eq!(plan_10.component_uses.len(), 10);
    assert_eq!(plan_80.component_defs.len(), 1);
    assert_eq!(plan_80.component_uses.len(), 80);

    // Frame layout metadata is populated on the single ComponentDef.
    let def = &plan_80.component_defs[0];
    assert_eq!(def.prop_slots, 2);
    assert_eq!(def.local_state_slots.len, 1);
    assert!(def.derive_indices.len >= 2);
    assert_eq!(def.action_indices.len, 1);
    assert!(def.view_root.is_some());

    // 2. Plan byte scaling: linear O(N) across the 8x jump (10 -> 80 uses),
    //    <= 64 B/use structural overhead (excluding each call site's unique label string bytes).
    let bytes_10 = plan_10.encode().len();
    let bytes_80 = plan_80.encode().len();
    let string_bytes = |p: &Plan| -> usize { p.strings.iter().map(|s| 4 + s.len()).sum() };
    let string_delta = string_bytes(&plan_80) - string_bytes(&plan_10);
    let structural_per_use = (bytes_80 - bytes_10 - string_delta) as f64 / 70.0;
    assert!(
        structural_per_use <= 64.0,
        "compiled-once 7-variant stateful component grew by {structural_per_use:.2} structural B/use (bytes_10={bytes_10}, bytes_80={bytes_80}, string_delta={string_delta})"
    );
    assert!(
        bytes_80 < bytes_10 * 4,
        "8x scaling should stay well below 4x total bytes (bytes_10={bytes_10}, bytes_80={bytes_80})"
    );

    // W1 seeded check: inline expansion of the same 7-variant component blows past 64 B/use.
    let inlined_10 = contract::compile_inline(&src_10).unwrap().encode().len();
    let inlined_80 = contract::compile_inline(&src_80).unwrap().encode().len();
    let inline_per_use = (inlined_80 - inlined_10) as f64 / 70.0;
    assert!(
        inline_per_use > 200.0,
        "seeded inline baseline should far exceed compiled-once growth (got {inline_per_use:.2} B/use)"
    );

    // 3. Boot plan_80 directly in engine/core and verify O(1) isolated interaction.
    let mut engine = CoreEngine::new(&plan_80, 1, host_inputs()).unwrap();
    engine.open("/").unwrap();

    let session = engine.session_mut().expect("live session");
    let rt = session.components().expect("component runtime");
    assert_eq!(rt.compiled_def_count(), 1);
    assert_eq!(rt.mounted_instance_count(), 80);

    let key_0 = rt.instance_for_use(ComponentUsesId(0)).unwrap().key.clone();
    let key_37 = rt
        .instance_for_use(ComponentUsesId(37))
        .unwrap()
        .key
        .clone();
    let key_79 = rt
        .instance_for_use(ComponentUsesId(79))
        .unwrap()
        .key
        .clone();
    assert_ne!(key_0, key_37);
    assert_ne!(key_37, key_79);

    let evals_before = rt.evaluation_count();
    let handled = session
        .dispatch_component_event(&key_37, Some("toggle"), EventKind::Press, None)
        .unwrap();
    assert!(handled, "toggle press handler should fire on instance 37");

    let rt = session.components().unwrap();
    // P1 proportionality: toggling 1 of 80 instances evaluates ONLY that 1 instance.
    assert_eq!(rt.evaluation_count() - evals_before, 1);

    // Local frame isolation: instance 37 flipped to selected=true; neighbors untouched.
    assert_eq!(
        rt.instance_slot(&key_37, "selected", &plan_80),
        Some(&Value::Bool(true))
    );
    assert_eq!(
        rt.instance_slot(&key_0, "selected", &plan_80),
        Some(&Value::Bool(false))
    );
    assert_eq!(
        rt.instance_slot(&key_79, "selected", &plan_80),
        Some(&Value::Bool(false))
    );

    let text_37 = rt
        .instance(&key_37)
        .unwrap()
        .rendered
        .iter()
        .find(|n| n.test_id.as_deref() == Some("label"))
        .and_then(|n| n.text.as_deref());
    let text_0 = rt
        .instance(&key_0)
        .unwrap()
        .rendered
        .iter()
        .find(|n| n.test_id.as_deref() == Some("label"))
        .and_then(|n| n.text.as_deref());
    assert_eq!(text_37, Some("Item 37 [OK:on]"));
    assert_eq!(text_0, Some("Item 0 [P:off]"));
}

#[test]
fn per_use_p19_provenance_chains_second_call_site_and_definition_span() {
    // Line numbers are explicit and fixed so call sites 0 and 1 sit on distinct lines.
    let src = "\
component App
  view
    column
      Chip(label=\"First\")
      Chip(label=\"Second\")

component Chip
  props
    label: string
  view
    text label
";
    let plan = Plan::decode(&contract::compile(src).unwrap().encode()).unwrap();
    assert_eq!(plan.component_defs.len(), 1);
    assert_eq!(plan.component_uses.len(), 2);

    let mut engine = CoreEngine::new(&plan, 2, host_inputs()).unwrap();
    engine.open("/").unwrap();
    let session = engine.session().expect("live session");

    let p0 = session
        .component_provenance(ComponentUsesId(0))
        .expect("provenance for call site 0");
    let p1 = session
        .component_provenance(ComponentUsesId(1))
        .expect("provenance for call site 1");

    assert_eq!(p0.component_name, "Chip");
    assert_eq!(p1.component_name, "Chip");
    // Both call sites chain to the exact same component definition span (line 7).
    assert_eq!(p0.def_span, p1.def_span);
    assert_eq!(p0.def_span.line, 7);
    // Call site 0 is on line 4; call site 1 is on line 5 (distinct P19 call-site provenance).
    assert_eq!(p0.call_site_span.line, 4);
    assert_eq!(p1.call_site_span.line, 5);
    assert_ne!(p0.call_site_span, p1.call_site_span);
    assert_ne!(p0.instance_key, p1.instance_key);
}

#[test]
fn atomic_screen_local_state_and_resource_cancellation_on_entity_replace() {
    let src = "\
shape Note
  id: string
  title: string

source getNote(id: string) as shape Note
  url \"https://notes.example/notes/{id}\"

routes nav
  home \"/\"
  note \"/notes/:id\"

component App
  derive activeTab = searchParam(top(nav), \"tab\")
  view
    column
      if top(nav).name == \"note\"
        NoteDetail(id=top(nav).params.id)

component NoteDetail
  props
    id: string
  state draft = \"\"
  resource detail = getNote(id) as shape Note
  action setDraft(next: string)
    draft = next
  view
    column
      text `${detail.title}|${draft}` testId=\"summary\"
      input value=draft input=setDraft testId=\"draft\"
";
    let plan = Plan::decode(&contract::compile(src).unwrap().encode()).unwrap();
    assert_eq!(plan.component_defs.len(), 1);
    assert_eq!(plan.component_uses.len(), 1);
    assert_eq!(plan.resources.len(), 1);
    assert_eq!(plan.resources[0].owner, Some(plan.component_defs[0].arm));

    // Cold launch set includes the matched route screen's owned resource for `/notes/:id`.
    let launch_set = LaunchSet::derive(&plan);
    assert!(
        launch_set.refused.is_empty(),
        "unexpected launch_set refusal: {:?}",
        launch_set.refused
    );
    let detail_row = launch_set
        .rows
        .iter()
        .find(|r| r.resource == "detail")
        .expect("launch_set must include owned route screen resource `detail`");
    assert_eq!(
        detail_row.gate,
        Launch::Eq(
            Box::new(Launch::RouteName),
            Box::new(Launch::Literal(Value::str("note"))),
        )
    );
    assert_eq!(detail_row.args, vec![("id".to_string(), Launch::Param(0))]);

    // 1. Boot directly on `/notes/1`.
    let mut engine = CoreEngine::new(&plan, 3, host_inputs()).unwrap();
    engine.open("/notes/1").unwrap();

    let (visit_1, key_1, ticket_1) = {
        let session = engine.session_mut().expect("live session");
        let reqs = session.take_owned_requests();
        assert_eq!(
            reqs.len(),
            1,
            "mounting /notes/1 must emit one owned resource request"
        );
        assert_eq!(reqs[0].source, "getNote");
        assert_eq!(reqs[0].args, vec![Value::str("1")]);
        let visit_1 = reqs[0].visit_id.expect("route screen carries VisitId");
        let key_1 = reqs[0].instance.clone();
        let ticket_1 = reqs[0].ticket;

        // While getNote("1") is still in flight, edit screen-local `draft` state.
        let handled = session
            .dispatch_component_event(
                &key_1,
                Some("draft"),
                EventKind::Input,
                Some(Value::str("unsaved edit")),
            )
            .unwrap();
        assert!(handled);
        let rt = session.components().unwrap();
        assert_eq!(rt.instance(&key_1).unwrap().life, OwnerLife::Active);
        assert_eq!(
            rt.instance_slot(&key_1, "draft", &plan),
            Some(&Value::str("unsaved edit"))
        );
        assert!(
            rt.instance_resource(&key_1, "detail", &plan)
                .unwrap()
                .pending
        );
        (visit_1, key_1, ticket_1)
    };

    // 2. Entity-changing replace `/notes/1` -> `/notes/2`.
    assert_eq!(engine.replace("/notes/2"), Verdict::Accepted);

    let (visit_2, key_2, ticket_2) = {
        let session = engine.session_mut().expect("live session");

        // Atomic retirement: ticket_1 is cancelled, key_1 is Retired and dropped its local state.
        assert!(
            session.last_cancelled_tickets().contains(&ticket_1),
            "replacing /notes/1 with /notes/2 must cancel in-flight ticket_1"
        );
        {
            let rt = session.components().unwrap();
            let retired = rt.instance(&key_1).expect("retired instance record");
            assert_eq!(retired.life, OwnerLife::Retired);
            assert!(retired.local_slots.is_empty());
            assert!(retired.owned_resources.is_empty());
        }

        // Late reply for `/notes/1`'s cancelled ticket is refused with `OwnerGone`.
        let stale_note = Value::record(vec![Value::str("1"), Value::str("Note One")]);
        assert_eq!(
            session
                .deliver_owned_reply(ticket_1, Ok(stale_note))
                .unwrap(),
            DeliveryVerdict::OwnerGone
        );

        // Fresh `/notes/2` instance is mounted with fresh VisitId, empty `draft`, and fresh request.
        let reqs = session.take_owned_requests();
        assert_eq!(
            reqs.len(),
            1,
            "mounting /notes/2 must emit one fresh owned resource request"
        );
        assert_eq!(reqs[0].source, "getNote");
        assert_eq!(reqs[0].args, vec![Value::str("2")]);
        let visit_2 = reqs[0].visit_id.expect("new route screen carries VisitId");
        let key_2 = reqs[0].instance.clone();
        let ticket_2 = reqs[0].ticket;
        assert_ne!(visit_2, visit_1);
        assert_ne!(key_2, key_1);
        assert!(key_2.mount_incarnation > key_1.mount_incarnation);
        assert_ne!(ticket_2, ticket_1);

        {
            let rt = session.components().unwrap();
            assert_eq!(rt.instance(&key_2).unwrap().life, OwnerLife::Active);
            assert_eq!(
                rt.instance_slot(&key_2, "draft", &plan),
                Some(&Value::str(""))
            );
        }

        // Deliver `/notes/2`'s reply and verify it settles into note 2's view.
        let note_2 = Value::record(vec![Value::str("2"), Value::str("Note Two")]);
        assert_eq!(
            session.deliver_owned_reply(ticket_2, Ok(note_2)).unwrap(),
            DeliveryVerdict::Accepted
        );
        // Edit draft on note 2 so we can verify query-only replace preserves it.
        session
            .dispatch_component_event(
                &key_2,
                Some("draft"),
                EventKind::Input,
                Some(Value::str("keep me")),
            )
            .unwrap();
        let rt = session.components().unwrap();
        assert!(
            !rt.instance_resource(&key_2, "detail", &plan)
                .unwrap()
                .pending
        );
        let summary = rt
            .instance(&key_2)
            .unwrap()
            .rendered
            .iter()
            .find(|n| n.test_id.as_deref() == Some("summary"))
            .and_then(|n| n.text.as_deref());
        assert_eq!(summary, Some("Note Two|keep me"));
        (visit_2, key_2, ticket_2)
    };

    // 3. Query-only replace on the same entity `/notes/2?tab=comments` preserves VisitId & local state.
    assert_eq!(engine.replace("/notes/2?tab=comments"), Verdict::Accepted);
    let session = engine.session_mut().unwrap();
    assert!(session.last_cancelled_tickets().is_empty());
    assert!(session.take_owned_requests().is_empty());
    let rt = session.components().unwrap();
    assert_eq!(rt.instance(&key_2).unwrap().life, OwnerLife::Active);
    assert_eq!(rt.instance(&key_2).unwrap().visit_id, Some(visit_2));
    assert_eq!(
        rt.instance_slot(&key_2, "draft", &plan),
        Some(&Value::str("keep me"))
    );
    let _ = ticket_2;
}

#[test]
fn static_slot_fill_refs_preserve_parent_scoped_nodes_without_closures() {
    let src = "\
component App
  state count = 42
  view
    column
      Card(title=\"Stats\")
        text `Total: ${count}` testId=\"fill-a\"
      Card(title=\"Summary\")
        text `Count: ${count}` testId=\"fill-b\"

component Card
  props
    title: string
  slot
  view
    column
      text title testId=\"heading\"
      children
";
    let plan = Plan::decode(&contract::compile(src).unwrap().encode()).unwrap();
    assert_eq!(plan.component_defs.len(), 1);
    assert_eq!(plan.component_uses.len(), 2);
    assert_eq!(plan.component_slot_fills.len(), 2);
    assert_eq!(plan.component_uses[0].slot_fill_refs.len, 1);
    assert_eq!(plan.component_uses[1].slot_fill_refs.len, 1);

    let mut engine = CoreEngine::new(&plan, 4, host_inputs()).unwrap();
    engine.open("/").unwrap();
    let session = engine.session().expect("live session");
    let rt = session.components().expect("component runtime");
    let inst_0 = rt.instance_for_use(ComponentUsesId(0)).unwrap();
    let inst_1 = rt.instance_for_use(ComponentUsesId(1)).unwrap();
    assert_eq!(inst_0.slot_fills.len(), 1);
    assert_eq!(inst_1.slot_fills.len(), 1);
    assert_eq!(inst_0.slot_fills[0].1, plan.component_slot_fills[0].node);
    assert_eq!(inst_1.slot_fills[0].1, plan.component_slot_fills[1].node);
    assert_ne!(inst_0.slot_fills[0].1, inst_1.slot_fills[0].1);
}
