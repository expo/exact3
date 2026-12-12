//! The entry used when a list reports against a publication from the image companion.
use exact_apple_images::Target;
use std::ffi::c_void;

/// # Safety
/// The image session and target are live and exclusive.
#[no_mangle]
pub unsafe extern "C" fn exact_images_scrolled(
    raw: *mut c_void,
    session: u64,
    target: *const Target,
    offset: f64,
) -> bool {
    exact_apple_images::scroll(raw, session, target, offset)
}

#[cfg(all(test, feature = "gestures", exact_native))]
mod reorder_sync_tests {
    use exact_apple_images::{
        exact_images_gesture_reorder_sync_snapshot, exact_images_snapshot_source, revision,
        snapshot,
    };
    use std::{ffi::c_void, ptr, slice};

    type ExactGestureCommitEmit =
        extern "C" fn(ctx: *mut c_void, node: u64, wire_kind: u32, ptr: *const u8, len: usize);

    extern "C" {
        fn exact_gesture_session_create() -> *mut c_void;
        fn exact_gesture_session_free(raw: *mut c_void);
        fn exact_gesture_reorder_available_actions(
            raw: *mut c_void,
            handle_node: u64,
            ctx: *mut c_void,
            emit: Option<extern "C" fn(*mut c_void, u64, *const u8, usize)>,
        ) -> u32;
        fn exact_gesture_reorder_step_action(
            raw: *mut c_void,
            handle_node: u64,
            direction: u32,
            target_list: u64,
            now_s: f64,
        ) -> bool;
        fn exact_gesture_take_commits(
            raw: *mut c_void,
            ctx: *mut c_void,
            emit: Option<ExactGestureCommitEmit>,
        ) -> usize;
    }

    #[derive(Default)]
    struct SyncCapture {
        lists: Vec<u32>,
        handles: Vec<(u32, bool)>,
    }

    extern "C" fn query_list(ctx: *mut c_void, list_node: u32, out7: *mut f64) -> bool {
        let capture = unsafe { &mut *ctx.cast::<SyncCapture>() };
        capture.lists.push(list_node);
        let geom = [0.0f64, 80.0, 358.0, 200.0, 0.0, 0.0, 132.0];
        unsafe { ptr::copy_nonoverlapping(geom.as_ptr(), out7, 7) };
        true
    }

    extern "C" fn emit_handle(ctx: *mut c_void, handle_node: u32, disabled: bool) {
        let capture = unsafe { &mut *ctx.cast::<SyncCapture>() };
        capture.handles.push((handle_node, disabled));
    }

    extern "C" fn collect_commit(
        ctx: *mut c_void,
        node: u64,
        wire_kind: u32,
        bytes: *const u8,
        len: usize,
    ) {
        let out = unsafe { &mut *ctx.cast::<Vec<(u64, u32, String)>>() };
        let payload = if len == 0 {
            String::new()
        } else {
            String::from_utf8_lossy(unsafe { slice::from_raw_parts(bytes, len) }).into_owned()
        };
        out.push((node, wire_kind, payload));
    }

    #[test]
    fn image_companion_snapshot_syncs_reorder_without_layout_confusion() {
        // UTF-8 arena: "symbol:star" (0..11), "tasks" (11..16), "Alpha" (16..21),
        // "Beta" (21..25), "Gamma" (25..30).
        let utf8: Vec<u8> = b"symbol:startasksAlphaBetaGamma".to_vec();
        let utf8_json = utf8.iter().map(u8::to_string).collect::<Vec<_>>().join(",");
        let node = |id: u32,
                    kind: u32,
                    y: f32,
                    h: f32,
                    children_offset: u32,
                    children_count: u32| {
            format!(
                r#"{{"node":{id},"generation":1,"kind":{kind},"flags":0,"x":0.0,"y":{y},"width":320.0,"height":{h},"children_offset":{children_offset},"children_count":{children_count}}}"#
            )
        };
        let nodes = [
            node(1, 0, 0.0, 400.0, 1, 2),
            node(2, 6, 0.0, 24.0, 3, 0),
            node(10, 5, 40.0, 200.0, 3, 3),
            node(11, 0, 0.0, 44.0, 6, 1),
            node(12, 0, 44.0, 44.0, 7, 1),
            node(13, 0, 88.0, 44.0, 8, 1),
            node(21, 0, 0.0, 32.0, 9, 0),
            node(22, 0, 0.0, 32.0, 9, 0),
            node(23, 0, 0.0, 32.0, 9, 0),
        ]
        .join(",");
        let fixture = format!(
            r#"{{
  "header":{{"session":11,"revision":1,"base":0,"tables":0,"schema":37,"generation":1,"whole":1,"roots":1}},
  "nodes":[{nodes}],
  "texts":[],"labels":[],"roles":[],"fonts":[],"slops":[],"entries":[],"sites":[],
  "paints":[],"stacking":[],"colours":[],"clips":[],"headings":[],"typography":[],
  "images":[{{"node":2,"kind":1,"source_offset":0,"source_count":11}}],
  "imagery":[],"fields":[],"dialogs":[],"dialogparts":[],"invocations":[],"effects":[],
  "snapports":[],"snapareas":[],"hrefs":[],"gestures":[],
  "reorders":[
    {{"node":10,"role":0,"parent_list":10,"row_node":0,"flags":0,"index":3,"id_len":5,"text_offset":11,"text_count":5}},
    {{"node":11,"role":1,"parent_list":10,"row_node":11,"flags":0,"index":0,"id_len":0,"text_offset":16,"text_count":5}},
    {{"node":12,"role":1,"parent_list":10,"row_node":12,"flags":0,"index":1,"id_len":0,"text_offset":21,"text_count":4}},
    {{"node":13,"role":1,"parent_list":10,"row_node":13,"flags":0,"index":2,"id_len":0,"text_offset":25,"text_count":5}},
    {{"node":21,"role":2,"parent_list":10,"row_node":11,"flags":0,"index":0,"id_len":0,"text_offset":0,"text_count":0}},
    {{"node":22,"role":2,"parent_list":10,"row_node":12,"flags":0,"index":1,"id_len":0,"text_offset":0,"text_count":0}},
    {{"node":23,"role":2,"parent_list":10,"row_node":13,"flags":0,"index":2,"id_len":0,"text_offset":0,"text_count":0}}
  ],
  "chrome":[],"chrome_items":[],"viewports":[],"covered":[],"videos":[],"native_views":[],
  "materials":[],"tab_bars":[],"tab_bar_accessories":[],"tab_bar_items":[],"shadows":[],
  "transforms":[],"menu_commands":[],"form_controls":[],"shortcuts":[],"context_menus":[],
  "children":[1,2,10,11,12,13,21,22,23],
  "removals":[],
  "utf8":[{utf8_json}]
}}"#
        );

        unsafe {
            let rev = snapshot::exact_revision_fixture(fixture.as_ptr(), fixture.len());
            assert!(
                !rev.is_null(),
                "fixture JSON must decode as exact_scene_images::Revision"
            );
            let snap = snapshot::exact_snapshot_create();
            assert!(!snap.is_null());
            assert!(
                snapshot::exact_snapshot_apply(snap, rev),
                "image+reorder revision must apply cleanly to exact_apple_images::snapshot::Held"
            );
            revision::exact_revision_release(rev);

            let mut src_len = 0usize;
            let src_ptr = exact_images_snapshot_source(snap, 2, &mut src_len);
            let src = std::str::from_utf8(slice::from_raw_parts(src_ptr, src_len)).unwrap();
            assert_eq!(src, "symbol:star");

            let gesture_raw = exact_gesture_session_create();
            assert!(!gesture_raw.is_null());

            let mut capture = SyncCapture::default();
            let active = exact_images_gesture_reorder_sync_snapshot(
                gesture_raw,
                snap,
                0.0,
                (&raw mut capture).cast(),
                Some(query_list),
                Some(emit_handle),
            );
            assert!(!active);
            assert_eq!(capture.lists, vec![10]);
            assert_eq!(capture.handles, vec![(21, false), (22, false), (23, false)]);

            let avail =
                exact_gesture_reorder_available_actions(gesture_raw, 22, ptr::null_mut(), None);
            assert_eq!(avail, 0b11, "middle handle can move both up and down");
            assert!(exact_gesture_reorder_step_action(
                gesture_raw,
                22,
                0,
                0,
                0.1
            ));

            let mut commits: Vec<(u64, u32, String)> = Vec::new();
            let count = exact_gesture_take_commits(
                gesture_raw,
                (&raw mut commits).cast(),
                Some(collect_commit),
            );
            assert_eq!(count, 1);
            assert_eq!(commits[0].0, 10);
            assert_eq!(commits[0].1, 17);
            assert_eq!(commits[0].2, r#"["Beta","Alpha","tasks","tasks"]"#);

            exact_gesture_session_free(gesture_raw);
            snapshot::exact_snapshot_free(snap);
        }
    }
}
