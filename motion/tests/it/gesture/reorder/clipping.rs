use super::*;
use exact_motion::gesture::reorder::REORDER_OVERLAY_NODE;

#[test]
fn clipped_group_target_uses_the_visible_edge_and_actual_document() {
    for (first_y, scroll, late_shift) in [
        (None, 20., 0.),
        (Some(0.), 0., 0.),
        (Some(12.), 0., 0.),
        (Some(67.5), -6., 0.),
        (Some(67.5), -6., 8.),
    ] {
        let empty = first_y.is_some();
        let mut engine = Engine::new();
        let mut rt = GestureRuntime::new();
        let reorder = rt.reorder_mut();
        let (source, handles) = make_list(
            10,
            "todo",
            Some("board"),
            0.,
            100.,
            140.,
            200.,
            0.,
            1,
            0..1,
            50.,
            100,
            200,
            &["a"],
        );
        let count = if empty { 0 } else { 5 };
        let (mut target, _) = make_list(
            11,
            "done",
            Some("board"),
            160.,
            100.,
            140.,
            200.,
            scroll,
            count,
            0..count,
            50.,
            110,
            210,
            &["b", "c", "d", "e", "f"],
        );
        // Move the first slot during the drag, including a withdrawal to zero.
        if empty {
            target.first_y = 40.;
        }
        target.top_clip = 80.;
        target.viewport_origin[1] += target.top_clip;
        target.viewport_size[1] -= target.top_clip;
        reorder.sync_lists(
            vec![source.clone(), target.clone()],
            handles.clone(),
            &mut engine,
            0.,
        );
        reorder.step_pointer_root(
            1,
            PointerPhase::Down,
            70.,
            125.,
            0.,
            &[200],
            8.,
            &mut engine,
        );
        reorder.step_pointer_root(
            1,
            PointerPhase::Move,
            230.,
            155.,
            0.05,
            &[],
            8.,
            &mut engine,
        );
        assert_eq!(reorder.lifted_visual(&engine).unwrap().target_list_node, 10);
        reorder.step_pointer_root(
            1,
            PointerPhase::Move,
            230.,
            190.,
            0.08,
            &[],
            8.,
            &mut engine,
        );
        let vis = reorder.lifted_visual(&engine).unwrap();
        assert_eq!(vis.target_list_node, 11);
        if empty {
            assert!(reorder.autoscroll_hint().is_none());
            assert_eq!(vis.target_before_key, None);
        } else {
            let hint = reorder.autoscroll_hint().unwrap();
            assert_eq!(hint.list_node, 11);
            assert!(hint.velocity_dp_s < 0.);
            assert_eq!(vis.target_before_key.as_deref(), Some("d"));
        }
        if let Some(y) = first_y {
            target.first_y = y;
            reorder.sync_lists(
                vec![source.clone(), target.clone()],
                handles,
                &mut engine,
                0.09,
            );
        }
        let (_, events) =
            reorder.step_pointer_root(1, PointerPhase::Up, 230., 190., 0.1, &[], 8., &mut engine);
        assert_eq!(commits(&events).len(), 1);
        let landing = engine
            .target(REORDER_OVERLAY_NODE, Property::Translate)
            .unwrap();
        // Both lists start at 100. A populated target selects the third slot.
        assert_eq!(landing.y, first_y.unwrap_or(100.) - scroll);
        if let Some(y) = first_y {
            // A later measurement can move the slot while the spring is running.
            let y = y + late_shift;
            let mut source = source;
            source.total_count = 0;
            source.content_extent = 0.;
            source.slots.clear();
            target.first_y = 0.;
            target.total_count = 1;
            target.content_extent = y + 50.;
            target.slots.push(ReorderSlot {
                row_node: 110,
                logical_index: 0,
                key: "a".into(),
                y,
                height: 50.,
            });
            reorder.sync_lists(vec![source, target], vec![], &mut engine, 0.13);
            let mounted = engine
                .target(REORDER_OVERLAY_NODE, Property::Translate)
                .unwrap();
            assert_eq!(mounted.y, y - scroll);
        }
    }
}
