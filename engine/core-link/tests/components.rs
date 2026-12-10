//! Native `#![no_std]` Core execution tests for Format-6 `component_defs`/`component_uses`
//! (`LLP 1243.002` D2).

use exact_core::layout_seam::Constraints;
use exact_core_plan::{StyleColumn, COMPONENTS, DECODE_COMPONENTS};
use exact_plan::{ActionsId, Plan};

#[test]
fn native_core_components_match_inline_and_decouple_decoder_from_execution() {
    // 1. apps/hello: zero component decoder, zero component execution.
    let hello = contract::compile("component App\n  view\n    text \"hello\"\n").unwrap();
    let hello_links = exact_core_link::emit(&hello).unwrap();
    assert!(!hello.uses_components_format());
    assert!(hello.component_defs.is_empty());
    assert!(hello_links.contains("property_mask: 0,"), "{hello_links}");

    // 2. Typed-route plan with 0 component defs: DECODE_COMPONENTS set, COMPONENTS unset.
    let routed = contract::compile(
        "routes nav\n  home \"/\" Home\n  item \"/item/:id: uint\" Item\ncomponent App\n  view\n    column\n      outlet\ncomponent Home\n  view\n    text \"home\"\ncomponent Item\n  props\n    id: number\n  view\n    text `${id}`\n",
    )
    .unwrap();
    assert!(routed.uses_components_format());
    assert!(routed.component_defs.is_empty());
    let routed_bytes = routed.encode();
    assert!(Plan::decode_linked(&routed_bytes, None).is_err());
    assert!(
        Plan::decode_linked(&routed_bytes, Some(exact_plan::ComponentPlanLink::LINKED)).is_ok()
    );
    let routed_links = exact_core_link::emit(&routed).unwrap();
    let mask_line = routed_links
        .lines()
        .find(|l| l.trim_start().starts_with("property_mask:"))
        .expect("property_mask line");
    let mask: u32 = mask_line
        .split(':')
        .nth(1)
        .unwrap()
        .trim()
        .trim_end_matches(',')
        .parse()
        .unwrap();
    assert_ne!(mask & DECODE_COMPONENTS, 0, "typed route must link decoder");
    assert_eq!(
        mask & COMPONENTS,
        0,
        "0-def typed route must not link component execution"
    );

    // 3. Compiled-once component plan: native Core execution matches inline expansion.
    let make_src = |uses: usize| {
        let mut s = String::from(
            "component App\n  state flipped = false\n  action toggle\n    flipped = !flipped\n  view\n    column\n",
        );
        for i in 0..uses {
            let label = if i % 2 == 0 { "even" } else { "odd" };
            s.push_str(&format!("      Badge(label=\"{label}\", active=flipped)\n"));
        }
        s.push_str(
            "component Badge\n  props\n    label: string\n    active: bool\n  derive caption = active ? `${label}!` : label\n  view\n    row\n      text caption\n      if active\n        text \"on\"\n",
        );
        s
    };
    let src4 = make_src(4);
    let src40 = make_src(40);
    let compiled4 = contract::compile(&src4).unwrap();
    let inline4 = contract::compile_inline(&src4).unwrap();
    assert_eq!(compiled4.component_defs.len(), 1);
    assert_eq!(compiled4.component_uses.len(), 4);

    // Unlinked COMPONENTS must be refused by admission.
    let mut no_comp_links = exact_core_link::dynamic(StyleColumn::Web);
    no_comp_links.property_mask &= !COMPONENTS;
    let err = no_comp_links
        .admit(&compiled4)
        .unwrap()
        .require_supported()
        .expect_err("unlinked COMPONENTS must be refused");
    assert!(err.contains("components.unlinked"), "{err}");

    // Match-arm count in exact-core-link stays constant across 4 vs. 40 uses!
    let compiled40 = contract::compile(&src40).unwrap();
    assert_eq!(compiled40.component_uses.len(), 40);
    let links4 = exact_core_link::emit(&compiled4).unwrap();
    let links40 = exact_core_link::emit(&compiled40).unwrap();
    let arms4 = links4.matches(" => Ok((&[").count();
    let arms40 = links40.matches(" => Ok((&[").count();
    assert_eq!(
        arms4, arms40,
        "core-link body match arms must stay constant in use count (4 uses: {arms4}, 40 uses: {arms40})"
    );

    // Boot both compiled and inline in exact-core-plan and compare published tree text in document order.
    let texts = |s: &exact_core_plan::Session| {
        let reader = s.reader();
        let mut children: std::collections::BTreeMap<
            Option<exact_core::SlotId>,
            Vec<exact_core::SlotId>,
        > = std::collections::BTreeMap::new();
        let mut by_id = std::collections::BTreeMap::new();
        for at in 0.. {
            let Some(n) = reader.node_at(at) else { break };
            let parent = s.core().layout_output(n.id).and_then(|o| o.parent);
            children.entry(parent).or_default().push(n.id);
            by_id.insert(n.id, n.text.with_str(str::to_owned));
        }
        fn walk(
            s: &exact_core_plan::Session,
            id: exact_core::SlotId,
            children: &std::collections::BTreeMap<
                Option<exact_core::SlotId>,
                Vec<exact_core::SlotId>,
            >,
            by_id: &std::collections::BTreeMap<exact_core::SlotId, String>,
            out: &mut Vec<String>,
        ) {
            if let Some(t) = by_id.get(&id) {
                if !t.is_empty() {
                    out.push(t.clone());
                }
            }
            if let Some(col) = s.core().collection(id) {
                for child in col.iter() {
                    walk(s, child, children, by_id, out);
                }
            } else if let Some(kids) = children.get(&Some(id)) {
                for &child in kids {
                    walk(s, child, children, by_id, out);
                }
            }
        }
        let mut out = Vec::new();
        for &root in children.get(&None).map_or(&[][..], Vec::as_slice) {
            walk(s, root, &children, &by_id, &mut out);
        }
        out
    };
    let mut s_comp = exact_core_link::boot(
        compiled4.clone(),
        1,
        Constraints::new(400 * 64, 600 * 64),
        StyleColumn::Web,
    )
    .unwrap();
    let mut s_inl = exact_core_link::boot(
        inline4.clone(),
        2,
        Constraints::new(400 * 64, 600 * 64),
        StyleColumn::Web,
    )
    .unwrap();
    assert_eq!(texts(&s_comp), texts(&s_inl), "boot texts must match");
    assert_eq!(texts(&s_comp), vec!["even", "odd", "even", "odd"]);

    s_comp.action(ActionsId(0), &[]).unwrap();
    s_inl.action(ActionsId(0), &[]).unwrap();
    assert_eq!(
        texts(&s_comp),
        texts(&s_inl),
        "post-toggle texts must match"
    );
    assert_eq!(
        texts(&s_comp),
        vec!["even!", "on", "odd!", "on", "even!", "on", "odd!", "on"]
    );

    // W1 seed: swapping prop arguments on use 0 breaks parity with inline.
    let pair_src = "component App\n  view\n    column\n      Pair(a=\"alpha\", b=\"beta\")\n      Pair(a=\"gamma\", b=\"delta\")\ncomponent Pair\n  props\n    a: string\n    b: string\n  view\n    row\n      text a\n      text b\n";
    let mut pair_c = contract::compile(pair_src).unwrap();
    let r = pair_c.component_uses[0].args;
    pair_c.args.swap(r.start as usize, r.start as usize + 1);
    let s_seeded = exact_core_link::boot(
        pair_c,
        3,
        Constraints::new(400 * 64, 600 * 64),
        StyleColumn::Web,
    )
    .unwrap();
    assert_eq!(texts(&s_seeded), vec!["beta", "alpha", "gamma", "delta"]);
}
