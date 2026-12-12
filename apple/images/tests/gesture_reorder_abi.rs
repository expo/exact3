#![cfg(exact_native)]

use core::ffi::c_void;
use exact_apple_images::snapshot as img_snapshot;
use exact_apple_session::gestures;
use exact_scene as scene;

struct SyncState {
    queries: Vec<u32>,
    handles: Vec<(u32, bool)>,
}

extern "C" fn query_list(ctx: *mut c_void, list_node: u32, out7: *mut f64) -> bool {
    let state = unsafe { &mut *ctx.cast::<SyncState>() };
    state.queries.push(list_node);
    let geom = unsafe { core::slice::from_raw_parts_mut(out7, 7) };
    geom.copy_from_slice(&[0.0, 100.0, 320.0, 200.0, 0.0, 0.0, 100.0]);
    true
}

extern "C" fn collect_handle(ctx: *mut c_void, handle_node: u32, disabled: bool) {
    let state = unsafe { &mut *ctx.cast::<SyncState>() };
    state.handles.push((handle_node, disabled));
}

extern "C" fn collect_commit(
    ctx: *mut c_void,
    node: u64,
    wire_kind: u32,
    ptr: *const u8,
    len: usize,
) {
    let out = unsafe { &mut *ctx.cast::<Vec<(u64, u32, String)>>() };
    let payload = if len == 0 {
        String::new()
    } else {
        String::from_utf8_lossy(unsafe { core::slice::from_raw_parts(ptr, len) }).into_owned()
    };
    out.push((node, wire_kind, payload));
}

fn image_only_revision(producer: &mut scene::Producer) -> scene::Revision {
    let mut tables = scene::Tables {
        roots: vec![1],
        ..Default::default()
    };
    tables.items.push(scene::Item {
        node: scene::Node {
            node: 1,
            generation: 1,
            kind: scene::Kind::Image as u32,
            width: 48.0,
            height: 48.0,
            ..Default::default()
        },
        children: vec![],
    });
    tables.sides.images.insert(
        1,
        (
            scene::ImageSource {
                node: 1,
                kind: 1,
                ..Default::default()
            },
            "symbol:star".into(),
        ),
    );
    let rev = producer.walked(tables).unwrap().unwrap();
    producer
        .acknowledge(&scene::Acknowledgement::new(
            rev.header.session,
            rev.header.revision,
            rev.header.generation,
        ))
        .unwrap();
    rev
}

fn image_and_reorder_revision(producer: &mut scene::Producer) -> scene::Revision {
    let mut tables = scene::Tables {
        roots: vec![100],
        ..Default::default()
    };
    tables.items.push(scene::Item {
        node: scene::Node {
            node: 100,
            generation: 1,
            kind: scene::Kind::Box as u32,
            width: 320.0,
            height: 200.0,
            ..Default::default()
        },
        children: vec![10, 101, 102, 103],
    });
    tables.items.push(scene::Item {
        node: scene::Node {
            node: 10,
            generation: 1,
            kind: scene::Kind::Image as u32,
            width: 24.0,
            height: 24.0,
            ..Default::default()
        },
        children: vec![],
    });
    tables.sides.images.insert(
        10,
        (
            scene::ImageSource {
                node: 10,
                kind: 1,
                ..Default::default()
            },
            "symbol:photo".into(),
        ),
    );
    for (node, y, height, handle) in [
        (101, 0.0, 50.0, 201),
        (102, 50.0, 50.0, 202),
        (103, 100.0, 0.0, 203),
    ] {
        tables.items.push(scene::Item {
            node: scene::Node {
                node,
                generation: 1,
                kind: scene::Kind::Box as u32,
                y,
                width: 320.0,
                height,
                ..Default::default()
            },
            children: vec![handle],
        });
        tables.items.push(scene::Item {
            node: scene::Node {
                node: handle,
                generation: 1,
                kind: scene::Kind::Box as u32,
                width: 24.0,
                height: 24.0,
                ..Default::default()
            },
            children: vec![],
        });
    }
    tables.sides.reorders.insert(
        100,
        (
            scene::Reorder {
                node: 100,
                role: 0,
                parent_list: 0,
                row_node: 0,
                flags: 0,
                index: 2,
                id_len: 5,
                ..Default::default()
            },
            "tasksboard".into(),
        ),
    );
    for (node, idx, key) in [
        (101u32, 0, "alpha"),
        (102, 1, "beta"),
        (103, 2, "collapsed"),
    ] {
        tables.sides.reorders.insert(
            u64::from(node),
            (
                scene::Reorder {
                    node,
                    role: 1,
                    parent_list: 100,
                    row_node: node,
                    flags: 0,
                    index: idx,
                    id_len: 0,
                    ..Default::default()
                },
                key.into(),
            ),
        );
    }
    for (handle, row_node, flags) in [(201u32, 101, 0), (202, 102, 1)] {
        tables.sides.reorders.insert(
            u64::from(handle),
            (
                scene::Reorder {
                    node: handle,
                    role: 2,
                    parent_list: 100,
                    row_node,
                    flags,
                    index: 0,
                    id_len: 0,
                    ..Default::default()
                },
                String::new(),
            ),
        );
    }
    let rev = producer.walked(tables).unwrap().unwrap();
    producer
        .acknowledge(&scene::Acknowledgement::new(
            rev.header.session,
            rev.header.revision,
            rev.header.generation,
        ))
        .unwrap();
    rev
}

#[test]
fn image_snapshot_reorder_sync_cross_crate_abi_empty_and_populated() {
    assert_ne!(
        core::mem::size_of::<img_snapshot::Held>(),
        core::mem::size_of::<exact_apple_session::Held>(),
        "image and session snapshots have distinct layouts and must not be cast across crates"
    );

    let mut producer = scene::Producer::new(1, 1).unwrap();
    let empty_rev = image_only_revision(&mut producer);
    let populated_rev = image_and_reorder_revision(&mut producer);
    let cleared_rev = image_only_revision(&mut producer);

    unsafe {
        let snap = img_snapshot::exact_snapshot_create();
        let gesture = gestures::exact_gesture_session_create();
        assert!(!snap.is_null() && !gesture.is_null());

        // 1. Empty reorder scene with populated ImageSource side table must short-circuit cleanly.
        assert!(img_snapshot::exact_snapshot_apply(
            snap,
            (&empty_rev as *const scene::Revision).cast(),
        ));
        let mut state = SyncState {
            queries: Vec::new(),
            handles: Vec::new(),
        };
        assert!(!gestures::exact_gesture_reorder_sync_snapshot(
            gesture,
            snap,
            Some(img_snapshot::exact_snapshot_visit_reorders),
            0.0,
            (&raw mut state).cast(),
            Some(query_list),
            Some(collect_handle),
        ));
        assert!(state.queries.is_empty());
        assert!(state.handles.is_empty());

        // Null visitor returns false without dereferencing snapshot_raw.
        assert!(!gestures::exact_gesture_reorder_sync_snapshot(
            gesture,
            snap,
            None,
            0.0,
            (&raw mut state).cast(),
            Some(query_list),
            Some(collect_handle),
        ));

        // 2. Non-empty reorder scene on exact-apple-images snapshot syncs lists, skips 0-height
        //    rows, emits enabled/disabled handles, and drives drag + commit cleanly.
        assert!(img_snapshot::exact_snapshot_apply(
            snap,
            (&populated_rev as *const scene::Revision).cast(),
        ));
        assert!(!gestures::exact_gesture_reorder_sync_snapshot(
            gesture,
            snap,
            Some(img_snapshot::exact_snapshot_visit_reorders),
            0.0,
            (&raw mut state).cast(),
            Some(query_list),
            Some(collect_handle),
        ));
        assert_eq!(state.queries, vec![100]);
        assert_eq!(state.handles, vec![(201, false), (202, true)]);

        let avail_201 = gestures::exact_gesture_reorder_available_actions(
            gesture,
            201,
            core::ptr::null_mut(),
            None,
        );
        assert_eq!(avail_201, 0b10, "top enabled row can move down");
        let avail_202 = gestures::exact_gesture_reorder_available_actions(
            gesture,
            202,
            core::ptr::null_mut(),
            None,
        );
        assert_eq!(avail_202, 0, "disabled handle exposes no actions");

        let hit = [201u64];
        let down = gestures::exact_gesture_reorder_step_pointer(
            gesture,
            1,
            0,
            20.0,
            125.0,
            0.0,
            hit.as_ptr(),
            hit.len(),
        );
        assert_eq!(down, 0b010);
        let drag = gestures::exact_gesture_reorder_step_pointer(
            gesture,
            1,
            1,
            20.0,
            190.0,
            0.05,
            core::ptr::null(),
            0,
        );
        assert_eq!(drag & 0b111, 0b111);
        let _ = gestures::exact_gesture_reorder_step_pointer(
            gesture,
            1,
            2,
            20.0,
            190.0,
            0.10,
            core::ptr::null(),
            0,
        );
        let mut commits: Vec<(u64, u32, String)> = Vec::new();
        assert_eq!(
            gestures::exact_gesture_take_commits(
                gesture,
                (&raw mut commits).cast(),
                Some(collect_commit),
            ),
            1
        );
        assert_eq!(commits[0].0, 100);
        assert_eq!(commits[0].1, 17);
        assert_eq!(commits[0].2, r#"["alpha",null,"tasks","tasks"]"#);

        // 3. Clearing reorders via a subsequent empty image snapshot retires prior lists.
        gestures::exact_gesture_reorder_reject_hold(gesture, 0.15);
        assert!(img_snapshot::exact_snapshot_apply(
            snap,
            (&cleared_rev as *const scene::Revision).cast(),
        ));
        state.queries.clear();
        state.handles.clear();
        let _ = gestures::exact_gesture_reorder_sync_snapshot(
            gesture,
            snap,
            Some(img_snapshot::exact_snapshot_visit_reorders),
            2.0,
            (&raw mut state).cast(),
            Some(query_list),
            Some(collect_handle),
        );
        assert!(state.queries.is_empty());
        assert!(state.handles.is_empty());
        assert_eq!(
            gestures::exact_gesture_reorder_available_actions(
                gesture,
                201,
                core::ptr::null_mut(),
                None,
            ),
            0
        );

        gestures::exact_gesture_session_free(gesture);
        img_snapshot::exact_snapshot_free(snap);
    }
}
