//! W1 seeded failures and round-trip invariants for the Format-7 pre-order
//! `view` stream (`LLP 1228.002` D4.1 / S1).

use exact_plan::builder::PlanBuilder;
use exact_plan::{
    ArmsRow, NodesId, Plan, PlanError, PlanView, RegionKind, RegionsId, RegionsRow, Rows, Value,
    ViewChild, ViewKind, ViewRow, MAX_SITE_DEPTH,
};

fn base_plan_with_when() -> Plan {
    let mut b = PlanBuilder::new(0, 1);
    let root = b.node(0, None, None, 0, &[], &[], None);
    let _child = b.node(1, Some(root), None, 0, &[], &[], None);
    let cond = b.constant(&Value::Bool(true));
    let unit = b.constant(&Value::Unit);
    let (_reg, arms) = b.region(RegionKind::When, Some(root), None, 1, cond, unit, 2);
    let _then_node = b.node(1, None, Some(arms[0]), 0, &[], &[], None);
    b.finish().expect("base plan valid")
}

fn base_plan_with_each() -> Plan {
    let mut b = PlanBuilder::new(0, 1);
    let root = b.node(0, None, None, 0, &[], &[], None);
    let empty = b.constant(&Value::list(Vec::new()));
    let unit = b.constant(&Value::Unit);
    let (_reg, arms) = b.region(RegionKind::Each, Some(root), None, 0, empty, unit, 1);
    let _row = b.node(1, None, Some(arms[0]), 0, &[], &[], None);
    b.finish().expect("each plan valid")
}

#[test]
fn preorder_view_round_trips_through_encode_decode_and_plan_view() {
    let plan = base_plan_with_when();
    let encoded = plan.encode();
    let decoded = Plan::decode(&encoded).expect("Format-7 view decodes and validates");
    assert_eq!(decoded, plan);

    let view = PlanView::new(&decoded);
    assert_eq!(view.roots(), &[ViewChild::Node(NodesId(0))]);
    assert_eq!(
        view.root_node_children(NodesId(0)),
        &[ViewChild::Node(NodesId(1)), ViewChild::Region(RegionsId(0)),]
    );
    let arms = view.region_arms(RegionsId(0));
    assert_eq!(arms.len(), 2);
    assert_eq!(view.node_parent(NodesId(1)), Some(NodesId(0)));
    assert_eq!(view.node_arm(NodesId(1)), None);
    assert_eq!(view.node_parent(NodesId(2)), None);
    assert_eq!(view.node_arm(NodesId(2)), Some(arms[0]));
    assert_eq!(view.layout_parent(&decoded, NodesId(2)), Some(NodesId(0)));
}

#[test]
fn seeded_crossing_or_non_increasing_subtree_end_is_refused() {
    let mut non_increasing = base_plan_with_when();
    non_increasing.view.to_mut()[0].subtree_end = 0;
    assert!(matches!(
        non_increasing.validate(),
        Err(PlanError::BadReference {
            table: "view",
            row: 0,
            field: "subtree_end",
        })
    ));

    let mut oob = base_plan_with_when();
    let len = oob.view.len() as u32;
    oob.view.to_mut()[0].subtree_end = len + 1;
    assert!(matches!(
        oob.validate(),
        Err(PlanError::BadReference {
            table: "view",
            row: 0,
            field: "subtree_end",
        })
    ));

    // Seed a child whose `subtree_end` crosses past its parent's `subtree_end`.
    let mut crossing = base_plan_with_when();
    let mut rows: Vec<ViewRow> = crossing.view.iter().collect();
    // Root node [0..6], child node at 1 [1..2], region at 2 [2..6]: shrink child's
    // enclosing region [2..5] while arm at 3 claims subtree_end = 6.
    let reg_idx = rows
        .iter()
        .position(|r| r.kind == ViewKind::Region)
        .expect("region entry");
    rows[reg_idx].subtree_end = (reg_idx + 2) as u32;
    rows[reg_idx + 1].subtree_end = (reg_idx + 3) as u32;
    crossing.view = Rows::from(rows);
    assert!(matches!(
        crossing.validate(),
        Err(PlanError::BadReference {
            table: "view",
            field: "subtree_end",
            ..
        })
    ));
}

#[test]
fn seeded_unreferenced_or_duplicate_node_row_is_refused() {
    // Orphan NodesRow absent from `view`.
    let mut orphan = base_plan_with_when();
    let extra = orphan.node(NodesId(1));
    orphan.nodes.to_mut().push(extra);
    assert!(matches!(
        orphan.validate(),
        Err(PlanError::BadReference {
            table: "nodes",
            row: 3,
            field: "view",
        })
    ));

    // Duplicate NodesRow referenced twice in `view`.
    let mut dup = base_plan_with_when();
    let mut rows: Vec<ViewRow> = dup.view.iter().collect();
    let end = rows.len() as u32 + 1;
    rows[0].subtree_end = end;
    rows.push(ViewRow {
        kind: ViewKind::Node,
        payload: 1,
        subtree_end: end,
    });
    dup.view = Rows::from(rows);
    assert!(matches!(
        dup.validate(),
        Err(PlanError::BadReference {
            table: "view",
            field: "payload",
            ..
        })
    ));
}

#[test]
fn seeded_arm_outside_region_and_slot_fill_outside_component_use_are_refused() {
    // Arm placed at root outside any Region.
    let mut arm_at_root = base_plan_with_when();
    arm_at_root.arms.push(ArmsRow {
        region: RegionsId(0),
    });
    let new_arm = arm_at_root.arms.len() as u32 - 1;
    let end = arm_at_root.view.len() as u32 + 1;
    arm_at_root.view.to_mut().push(ViewRow {
        kind: ViewKind::Arm,
        payload: new_arm,
        subtree_end: end,
    });
    assert!(matches!(
        arm_at_root.validate(),
        Err(PlanError::BadReference {
            table: "view",
            field: "kind",
            ..
        })
    ));

    // SlotFill placed directly under Node (outside ComponentUse).
    let mut bad_fill = base_plan_with_when();
    let mut rows: Vec<ViewRow> = bad_fill.view.iter().collect();
    let end = rows.len() as u32 + 1;
    rows[0].subtree_end = end;
    rows.push(ViewRow {
        kind: ViewKind::SlotFill,
        payload: 0,
        subtree_end: end,
    });
    bad_fill.view = Rows::from(rows);
    assert!(matches!(
        bad_fill.validate(),
        Err(PlanError::BadReference {
            table: "view",
            field: "kind",
            ..
        })
    ));
}

#[test]
fn seeded_each_with_two_arms_and_when_with_zero_or_three_arms_are_refused() {
    // Each with 2 arms -> RegionArms.
    let mut each_two = base_plan_with_each();
    each_two.arms.push(ArmsRow {
        region: RegionsId(0),
    });
    let new_arm = each_two.arms.len() as u32 - 1;
    let mut rows: Vec<ViewRow> = each_two.view.iter().collect();
    let new_end = rows.len() as u32 + 1;
    rows[0].subtree_end = new_end;
    rows[1].subtree_end = new_end;
    rows.push(ViewRow {
        kind: ViewKind::Arm,
        payload: new_arm,
        subtree_end: new_end,
    });
    each_two.view = Rows::from(rows);
    assert!(matches!(
        each_two.validate(),
        Err(PlanError::RegionArms {
            region: 0,
            kind: RegionKind::Each,
            arms: 2,
        })
    ));

    // When with 0 arms -> RegionArms.
    let mut when_zero = base_plan_with_when();
    when_zero.regions.push(RegionsRow {
        kind: RegionKind::When,
        subject: when_zero.regions[0].subject,
        key: when_zero.regions[0].key,
    });
    let new_reg = when_zero.regions.len() as u32 - 1;
    let end = when_zero.view.len() as u32 + 1;
    when_zero.view.to_mut().push(ViewRow {
        kind: ViewKind::Region,
        payload: new_reg,
        subtree_end: end,
    });
    assert!(matches!(
        when_zero.validate(),
        Err(PlanError::RegionArms {
            region: 1,
            kind: RegionKind::When,
            arms: 0,
        })
    ));

    // When with 3 arms -> RegionArms.
    let mut when_three = base_plan_with_when();
    when_three.arms.push(ArmsRow {
        region: RegionsId(0),
    });
    let third_arm = when_three.arms.len() as u32 - 1;
    let mut rows: Vec<ViewRow> = when_three.view.iter().collect();
    let new_end = rows.len() as u32 + 1;
    rows[0].subtree_end = new_end;
    let reg_idx = rows
        .iter()
        .position(|r| r.kind == ViewKind::Region)
        .expect("region");
    rows[reg_idx].subtree_end = new_end;
    rows.push(ViewRow {
        kind: ViewKind::Arm,
        payload: third_arm,
        subtree_end: new_end,
    });
    when_three.view = Rows::from(rows);
    assert!(matches!(
        when_three.validate(),
        Err(PlanError::RegionArms {
            region: 0,
            kind: RegionKind::When,
            arms: 3,
        })
    ));
}

#[test]
fn seeded_view_exceeding_max_site_depth_is_refused() {
    let build = |depth: usize| {
        let mut b = PlanBuilder::new(0, 1);
        let mut parent = None;
        for _ in 0..depth {
            parent = Some(b.node(0, parent, None, 0, &[], &[], None));
        }
        b.finish()
    };
    assert!(build(MAX_SITE_DEPTH).is_ok());
    assert!(matches!(
        build(MAX_SITE_DEPTH + 1),
        Err(PlanError::SiteTooDeep { table: "nodes", .. })
    ));
}
