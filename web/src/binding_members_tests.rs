use super::*;

#[test]
fn seeded_viewport_members_refuse_missing_or_duplicate_hook() {
    assert!(viewport_members(include_str!("binding-members.js")).is_ok());
    assert!(viewport_members("").is_err());
    assert!(viewport_members(&PRUNED_CHILD.repeat(2)).is_err());
}

#[test]
fn seeded_membership_hooks_require_one_read_and_comparison() {
    for flat in [false, true] {
        let source = include_str!("binding-members.js");
        let read = "version()";
        assert!(membership_reader(source, flat, true).is_ok());
        for anchor in [read, MEMBER_EQUAL] {
            for replacement in [String::new(), anchor.repeat(2)] {
                assert!(
                    membership_reader(&source.replace(anchor, &replacement), flat, true).is_err()
                );
            }
        }
    }
}

#[test]
fn seeded_scope_hooks_refuse_missing_and_duplicate_anchors() {
    for rows in [SCOPE_INSTANCE_HOOKS, SCOPE_COMMIT_HOOKS] {
        let source = rows
            .iter()
            .map(|(from, _)| *from)
            .collect::<Vec<_>>()
            .join(";");
        assert!(hooks(&source, rows).is_ok());
        for (from, _) in rows {
            for to in [String::new(), from.repeat(2)] {
                assert!(hooks(&source.replace(from, &to), rows).is_err());
            }
        }
    }
    for marker in [
        "return old.value;",
        "const value=compute();",
        "{inputs,value}",
        "if(!visible)return old?.value||[];",
    ] {
        let mut missing = RUNTIME.replacen(marker, "", 1);
        assert!(scoped_runtime(&missing).is_err());
        missing.push_str(marker);
        missing.push_str(marker);
        assert!(scoped_runtime(&missing).is_err());
    }
}

#[test]
fn cold_region_turns_have_no_instance_scope() {
    let compiled = contract::compile("component App\n  view\n    text \"Hello\"\n").unwrap();
    let mut plan = Plan::new(&compiled);
    plan.facts.binding_graph.set(true);
    plan.facts.cold_region = Some(crate::plan::ColdRegion {
        prelude: String::new(),
        module_url: false,
        has_url: true,
        slots: Vec::new(),
    });
    for covered in [false, true] {
        plan.facts.covered_regions.set(covered);
        let turn = cache_turn(&plan, include_str!("region-turn.js"), true).unwrap();
        assert!(!turn.contains("scopeNew()"));
        assert!(!turn.contains("routeSeen"));
    }
}

#[test]
fn cache_turn_hooks_are_selected_and_each_has_one_anchor() {
    let compiled = contract::compile("component App\n  view\n    text \"Hello\"\n").unwrap();
    let plan = Plan::new(&compiled);
    for template in [include_str!("mutation.js"), include_str!("region-turn.js")] {
        plan.facts.covered_regions.set(false);
        assert!(!cache_turn(&plan, template, false)
            .unwrap()
            .contains("cacheUndo"));
        plan.facts.covered_regions.set(true);
        let journal = cache_turn(&plan, template, false).unwrap();
        assert_eq!(journal.matches("cacheUndo=[];").count(), 1);
        assert_eq!(journal.matches("cacheUndo=null;").count(), 1);
        for marker in ["/*cache.entry*/", "/*cache.begin*/", "/*cache.accept*/"] {
            for replacement in [String::new(), marker.repeat(2)] {
                assert!(cache_turn(&plan, &template.replace(marker, &replacement), false).is_err());
            }
        }
    }
}
