use super::*;

fn missing_edit(insert: bool, shifted: bool, retained: u32) -> (Applied, Key, std::time::Duration) {
    let mut runner = page(0, 4, 0, false, 0);
    let kernel = runner.kernel_mut();
    let tabs = id(kernel, "tabs");
    let [a, b, c, d]: [u32; 4] = tab_ids(kernel).try_into().unwrap();
    let extra = 100_000;
    if retained > 0 {
        let mut ops = Vec::new();
        let mut children = kernel.node(id(kernel, "page")).unwrap().children();
        for i in 0..retained {
            let owner = extra + 2 * i + 1;
            let member = owner + 1;
            ops.extend([
                Op::CreateView { id: owner, node_type: NodeType::View },
                prop(owner, PropId::AccessibilityRole, "tablist"),
                Op::CreateView { id: member, node_type: NodeType::Pressable },
                prop(member, PropId::AccessibilityRole, "tab"),
                Op::SetChildren { id: owner, children: vec![member] },
            ]);
            children.push(owner);
        }
        ops.push(Op::SetChildren { id: id(kernel, "page"), children });
        regressions::apply(kernel, &ops);
    }
    let facts = Facts::default();
    let mut publisher = Publisher::new(7, 1).unwrap();
    let mut applied = Applied::default();
    let before = publisher.publish(kernel, &facts).unwrap().unwrap();
    applied.apply(&before).unwrap();
    publisher.acknowledge(&ack(&before)).unwrap();
    let query = Query::Arrow(key(kernel, a), Arrow::Right, Direction::Ltr);
    assert_eq!(find(&applied, query, |_| true), Ok(Some(Target::Mounted(key(kernel, b)))));
    let mut ops = vec![];
    let order = if insert {
        ops.extend([
            Op::CreateView { id: extra, node_type: NodeType::Pressable },
            prop(extra, PropId::AccessibilityRole, "tab"),
        ]);
        vec![a, extra, b, c, d]
    } else {
        vec![b, a, c, d]
    };
    ops.push(Op::SetChildren { id: tabs, children: order });
    regressions::apply(kernel, &ops);
    let update = publisher.publish(kernel, &facts).unwrap().unwrap();
    let mut damaged = update.clone();
    if shifted {
        let owner = key(kernel, tabs).to_le_bytes();
        let row =
            generated::rows(&update.focus).find(|row| row[0] == 2 && row[8..16] == owner).unwrap();
        assert_eq!(row.len(), 48);
        damaged.focus.truncate(8);
        damaged.focus.extend_from_slice(row);
        damaged.focus[32..36].copy_from_slice(&2u32.to_le_bytes());
        damaged.focus[36..40].copy_from_slice(&2u32.to_le_bytes());
        damaged.focus[40..48].copy_from_slice(&key(kernel, c).to_le_bytes());
        damaged.focus[48..56].copy_from_slice(&key(kernel, d).to_le_bytes());
        damaged.focus[4..8].copy_from_slice(&48u32.to_le_bytes());
    } else {
        assert!(!update.focus.is_empty());
        damaged.focus.clear();
    }
    damaged.focus_extent = damaged.focus.len();

    let prior = find(&applied, query, |_| true);
    #[cfg(debug_assertions)]
    let previous_work = applied.member_work();
    let refusal = applied.apply(&damaged);
    eprintln!("insert={insert}, shifted={shifted}, retained={retained}: {refusal:?}");
    assert!(
        matches!(refusal, Err(ref reason) if reason.contains(if insert {
            "omits an eligible scene child"
        } else {
            "leaves members out of base scene order"
        }) && reason.contains("republish the whole revision")),
        "{refusal:?}"
    );
    assert_eq!(find(&applied, query, |_| true), prior);
    #[cfg(debug_assertions)]
    assert_eq!(applied.member_work(), previous_work);
    let start = Instant::now();
    applied.apply(&update).unwrap();
    let elapsed = start.elapsed();
    let expected = Ok(Some(Target::Mounted(key(kernel, if insert { extra } else { c }))));
    assert_eq!(find(&applied, query, |_| true), expected);
    let mut cold = Applied::default();
    cold.apply(&first(kernel, &facts)).unwrap();
    assert_eq!(find(&cold, query, |_| true), expected);

    publisher.refuse(&ack(&update)).unwrap();
    let whole = publisher.publish(kernel, &facts).unwrap().unwrap();
    assert_ne!(whole.scene.header.whole, 0);
    let mut retry = Applied::default();
    retry.apply(&before).unwrap();
    assert!(retry.apply(&damaged).is_err());
    retry.apply(&whole).unwrap();
    assert_eq!(find(&retry, query, |_| true), expected);
    (applied, key(kernel, id(kernel, "page")), elapsed)
}

#[test]
fn omitted_extension_cannot_leave_reordered_members() {
    missing_edit(false, false, 0);
}

#[test]
fn omitted_extension_cannot_hide_an_eligible_child() {
    missing_edit(true, false, 0);
}

#[test]
fn shifted_splice_cannot_leave_a_stale_prefix() {
    missing_edit(false, true, 0);
}

#[cfg(debug_assertions)]
#[test]
fn seeded_check_of_every_owner_exceeds_the_changed_members_bound() {
    let within_bound = |work: [usize; 3]| {
        if work.into_iter().zip([9, 5, 5]).all(|(actual, limit)| actual <= limit) {
            Ok(())
        } else {
            Err("member validation reaches outside the changed child lists")
        }
    };
    for retained in [8, 64] {
        let (applied, root, elapsed) = missing_edit(true, false, retained);
        let work = applied.member_work();
        assert_eq!(within_bound(work), Ok(()));
        let mut seeded = work;
        for slot in 0..applied.node(root).unwrap().children {
            let child = applied.child(exact_scene_focus::Position { parent: root, slot }).unwrap();
            if let exact_scene_focus::Child::Mounted(key) = child {
                if let Some(group) = applied.node(key).unwrap().composite {
                    seeded[1] += group.len as usize;
                }
            }
        }
        let excess = within_bound(seeded);
        eprintln!("{retained} retained owners: {work:?} in {elapsed:?}; all owners {seeded:?}: {excess:?}");
        assert_eq!(excess, Err("member validation reaches outside the changed child lists"));
    }
}
