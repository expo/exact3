use super::*;

#[test]
#[ignore = "the scoped order and the applied reader disagree at an entry root"]
fn awaited_presentation_excludes_tabs_outside_the_selected_root() {
    let mut runner = page(0, 2, 0, false, 0);
    let kernel = runner.kernel_mut();
    let tabs = id(kernel, "tabs");
    let [a, b]: [u32; 2] = tab_ids(kernel).try_into().unwrap();
    regressions::apply(
        kernel,
        &[
            prop(tabs, PropId::NavigationBack, "back"),
            prop(a, PropId::NavigationKey, "1"),
            prop(a, PropId::NavigationPresentation, ""),
        ],
    );
    let visits = [(1, "/".to_owned())];
    let mut applied = Applied::default();
    applied.apply(&first(kernel, &Facts { visits: &visits, ..Facts::default() })).unwrap();
    assert_eq!(applied.scope().unwrap().root, key(kernel, a));
    assert_eq!(
        find(&applied, Query::Arrow(key(kernel, a), Arrow::Right, Direction::Ltr), |_| true),
        Ok(None)
    );
    assert_eq!(kernel.role_step_order(a, "ArrowRight", None).unwrap().order[0], b);
    let scoped = kernel.focus_order(a, &[]).offers(FocusQuery::Key(a, "ArrowRight"));
    eprintln!("scoped offers: {scoped:?}");
    assert!(
        scoped == Ok(vec![]),
        "scoped focus order offers a tab outside the selected presentation"
    );
}

#[test]
#[ignore = "native link eligibility differs from NodeRef focusability"]
fn awaited_native_href_view_is_focusable_in_both_readers() {
    let mut runner = boot("component App\n  view\n    column testId=\"link\"\n");
    let kernel = runner.kernel_mut();
    let link = id(kernel, "link");
    regressions::apply(kernel, &[prop(link, PropId::Href, "/destination")]);
    let node = kernel.node(link).unwrap();
    assert_eq!(node.focus_rank(), None);
    let mut publication = first(kernel, &Facts::default());
    let record = publication.scene.nodes.iter_mut().find(|row| row.node == link).unwrap();
    // Use the native scene's link flags in the hostless fixture.
    if node.props.link().is_some() {
        record.flags |= exact_scene::flag::FOCUSABLE | exact_scene::flag::PRESSABLE;
    }
    let mut applied = Applied::default();
    applied.apply(&publication).unwrap();
    assert_eq!(
        find(&applied, Query::First, |_| true),
        Ok(Some(Target::Mounted(key(kernel, link))))
    );
    assert!(node.focusable(), "NodeRef omits a native href view from focus eligibility");
}

#[test]
#[ignore = "the random tree has no mounted image members"]
fn awaited_random_generator_builds_image_members() {
    let mut kernel = random::random_tree();
    let mut allocator = 27;
    let mut rng = random::Random(1);
    for _ in 0..32 {
        if kernel.preorder_where(&kernel.roots(), |_, _| true).into_iter().any(|id| {
            let owner = kernel.node(id).unwrap();
            owner.props.str(PropId::AccessibilityRole) == Some("radiogroup")
                && owner.children().windows(3).any(|children| {
                    let child = |i: usize| kernel.node(children[i]).unwrap();
                    child(0).node_type == NodeType::Image
                        && child(1).is_inline_run()
                        && child(2).node_type == NodeType::Image
                })
        }) {
            return;
        }
        let (_, ops) = random::random_edit(&kernel, &mut rng, &mut allocator);
        regressions::apply(&mut kernel, &ops);
    }
    panic!("the focus generator constructs no images around an inline member");
}

#[test]
#[cfg(debug_assertions)]
#[ignore = "a scope flag edit queries each nested owner"]
fn awaited_scope_flag_edit_skips_unchanged_nested_owners() {
    let mut kernel = Kernel::with_monospace();
    let mut flex = StyleProps::default();
    flex.set_dynamic(StyleId::Display, &StyleValue::Text("flex".into())).unwrap();
    regressions::apply(
        &mut kernel,
        &[
            Op::CreateView { id: 1, node_type: NodeType::View },
            Op::SetStyle { id: 1, patch: Box::new(flex) },
            Op::AttachRoot { id: 1 },
        ],
    );
    random::retained_groups(&mut kernel, 5);
    let mut publisher = Publisher::new(7, 1).unwrap();
    let mut applied = Applied::default();
    let before = publisher.publish(&kernel, &Facts::default()).unwrap().unwrap();
    applied.apply(&before).unwrap();
    publisher.acknowledge(&ack(&before)).unwrap();
    let old_owners = widened::owner_answers(&kernel);
    regressions::apply(&mut kernel, &[prop(1, PropId::Popover, "manual")]);
    let update = publisher.publish(&kernel, &Facts::default()).unwrap().unwrap();
    applied.apply(&update).unwrap();
    assert!(old_owners == widened::owner_answers(&kernel));
    let calls = publisher.group_kernel_calls();
    assert!(calls <= 4, "one scope flag edit queries every nested owner: {calls} calls");
}
