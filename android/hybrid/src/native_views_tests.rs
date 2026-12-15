use super::{decode_native_views_tail, rev_touches_native_view_paths, NATIVE_VIEW_TAIL_MAGIC};
use crate::{FixedMeasure, Session};
use exact_engine_api::{SafeAreaInsets, Viewport};
use exact_scene::{Authored, Header, Kind, NativeViewData, Node, Removal, Revision, Table};

fn compile_map_plan() -> Vec<u8> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let unique = format!(
        "exact-android-nv-unit-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    );
    let app = std::env::temp_dir().join(unique);
    let _ = std::fs::remove_dir_all(&app);
    std::fs::create_dir_all(&app).expect("mkdir temp app");
    std::fs::write(
        app.join("app.json"),
        r#"{"name":"MapUnit","app":{"id":"dev.exact.mapunit","name":"MapUnit"},"modules":["map-box"]}"#,
    )
    .expect("write app.json");
    std::fs::write(
        app.join("app.contract"),
        "component App:\n  view:\n    column width=\"100%\" height=\"100%\":\n      map-box city=\"sf\" width=200 height=120 testId=\"nv\"\n",
    )
    .expect("write app.contract");
    let compiled = contract::compile_path(&app.join("app.contract"));
    let _ = std::fs::remove_dir_all(&app);
    compiled.expect("compile contract").encode()
}

/// Read `(wire_kind_if_encoded, optional_EXNV_tail)` for `target_id` from an encoded delta buffer.
fn inspect_delta_for_node(
    delta: &[u8],
    target_id: u32,
) -> (Option<u8>, Option<super::NativeViewTail>) {
    let mut off = 13usize; // u64 rev + u32 gen + u8 whole
    for _ in 0..3 {
        // roots, removed, renewed
        let n = u32::from_le_bytes(delta[off..off + 4].try_into().unwrap()) as usize;
        off += 4 + n * 4;
    }
    let node_count = u32::from_le_bytes(delta[off..off + 4].try_into().unwrap()) as usize;
    off += 4;
    let mut target_kind = None;
    for _ in 0..node_count {
        let id = u32::from_le_bytes(delta[off..off + 4].try_into().unwrap());
        off += 4;
        let mask = delta[off];
        off += 1;
        if mask & crate::delta::MASK_GEOM != 0 {
            let kind = delta[off + 4];
            if id == target_id {
                target_kind = Some(kind);
            }
            off += 31;
        }
        if mask & crate::delta::MASK_PAINT != 0 {
            off += 52;
        }
        if mask & crate::delta::MASK_TEXT_STYLE != 0 {
            off += 23;
        }
        if mask & crate::delta::MASK_CLIP != 0 {
            off += 17;
        }
        if mask & crate::delta::MASK_SCROLL != 0 {
            off += 16;
        }
        if mask & crate::delta::MASK_CHILDREN != 0 {
            let n = u32::from_le_bytes(delta[off..off + 4].try_into().unwrap()) as usize;
            off += 4 + n * 4;
        }
        if mask & crate::delta::MASK_TEXT_STR != 0 {
            let n = u32::from_le_bytes(delta[off..off + 4].try_into().unwrap()) as usize;
            off += 4 + n;
        }
        if mask & crate::delta::MASK_META_STR != 0 {
            for _ in 0..4 {
                let n = u32::from_le_bytes(delta[off..off + 4].try_into().unwrap()) as usize;
                off += 4 + n;
            }
            let has_hints = delta[off];
            off += 1;
            if has_hints == 1 {
                off += 8;
            }
        }
    }
    let magic = NATIVE_VIEW_TAIL_MAGIC.to_le_bytes();
    let tail = delta
        .windows(4)
        .rposition(|w| w == magic)
        .and_then(|pos| decode_native_views_tail(&delta[pos..]));
    (target_kind, tail)
}

fn make_incremental_rev(snap: &exact_scene::Snapshot) -> Revision {
    let mut rev = Revision::default();
    rev.children.extend_from_slice(snap.roots());
    rev.header = Header {
        schema: snap.header.schema,
        session: snap.header.session,
        revision: snap.header.revision + 1,
        base: snap.header.revision,
        generation: snap.header.generation,
        whole: 0,
        roots: rev.children.len() as u32,
        ..Header::default()
    };
    rev
}

#[test]
fn payload_only_retirement_and_remount_keep_wire_kind_and_exnv_in_lockstep() {
    let plan = compile_map_plan();
    let mut session = Session::boot(
        &plan,
        1,
        Viewport {
            width: 390.0,
            height: 844.0,
            font: 16.0,
        },
        SafeAreaInsets::default(),
        FixedMeasure,
    )
    .expect("boot native-view session");
    let d0 = session
        .take_and_acknowledge_delta()
        .expect("initial delta")
        .to_vec();
    let nv_id = *session
        .live_native_views
        .iter()
        .next()
        .expect("initial live native view");
    let (k0, t0) = inspect_delta_for_node(&d0, nv_id);
    assert_eq!(k0, Some(9), "live native view starts with KIND_NATIVE_VIEW");
    assert_eq!(t0.as_ref().map(|t| t.upserts.len()), Some(1));

    // 1. Incremental payload-only retirement (empty NativeViewData string) while Node stays Kind::NativeView.
    let mut rev_empty = make_incremental_rev(&session.snapshot);
    rev_empty.native_views.push(NativeViewData {
        node: nv_id,
        payload_offset: 0,
        payload_count: 0,
    });
    session
        .snapshot
        .apply(&rev_empty)
        .expect("apply empty payload");
    assert_eq!(
        session.snapshot.item(nv_id).unwrap().node.kind,
        Kind::NativeView as u32
    );
    session.encode_delta(&rev_empty, &[], false);
    let (k_ret, t_ret) = inspect_delta_for_node(&session.delta_buf, nv_id);
    assert_eq!(
        k_ret,
        Some(0),
        "empty-payload retirement must force MASK_GEOM and demote wire_kind to KIND_BOX (0)"
    );
    let t_ret = t_ret.expect("EXNV removal tail");
    assert_eq!(t_ret.removals, vec![nv_id]);
    assert!(t_ret.upserts.is_empty());

    // 2. Whole recovery of the retired state must also encode wire_kind = 0 and omit EXNV.
    let rev_num = session.snapshot.header.revision;
    let gen_num = session.snapshot.header.generation;
    session.encode_whole_from_snapshot(rev_num, gen_num);
    let (k_whole, t_whole) = inspect_delta_for_node(&session.delta_buf, nv_id);
    assert_eq!(
        k_whole,
        Some(0),
        "whole recovery keeps retired node demoted to KIND_BOX"
    );
    assert!(
        t_whole.is_none(),
        "whole recovery with no live native views omits EXNV"
    );

    // 3. Incremental remount (restoring non-empty NativeViewData without touching Table::Node).
    let mut rev_remount = make_incremental_rev(&session.snapshot);
    let payload = b"map-box\0{\"city\":\"nyc\"}";
    rev_remount.utf8.extend_from_slice(payload);
    rev_remount.native_views.push(NativeViewData {
        node: nv_id,
        payload_offset: 0,
        payload_count: payload.len() as u32,
    });
    session
        .snapshot
        .apply(&rev_remount)
        .expect("apply remount payload");
    session.encode_delta(&rev_remount, &[], false);
    let (k_remount, t_remount) = inspect_delta_for_node(&session.delta_buf, nv_id);
    assert_eq!(
        k_remount,
        Some(9),
        "incremental remount must force MASK_GEOM and restore wire_kind = KIND_NATIVE_VIEW (9)"
    );
    let t_remount = t_remount.expect("EXNV remount tail");
    assert!(t_remount.removals.is_empty());
    assert_eq!(t_remount.upserts.len(), 1);
    assert_eq!(t_remount.upserts[0].node, nv_id);
    assert_eq!(t_remount.upserts[0].tag, "map-box");

    // 4. Incremental Table::NativeViewData row removal (Node unchanged) also demotes wire_kind to 0.
    let mut rev_rm = make_incremental_rev(&session.snapshot);
    rev_rm.removals.push(Removal {
        key: nv_id as u64,
        table: Table::NativeViewData as u32,
    });
    session
        .snapshot
        .apply(&rev_rm)
        .expect("apply NativeViewData row removal");
    session.encode_delta(&rev_rm, &[], false);
    let (k_rm, t_rm) = inspect_delta_for_node(&session.delta_buf, nv_id);
    assert_eq!(k_rm, Some(0), "row removal must demote wire_kind to 0");
    assert_eq!(t_rm.expect("EXNV row removal tail").removals, vec![nv_id]);
}

#[test]
fn rev_touches_native_view_paths_ignores_unrelated_edits() {
    let plan = compile_map_plan();
    let mut session = Session::boot(
        &plan,
        1,
        Viewport {
            width: 390.0,
            height: 844.0,
            font: 16.0,
        },
        SafeAreaInsets::default(),
        FixedMeasure,
    )
    .expect("session");
    let _ = session.take_and_acknowledge_delta().expect("initial delta");
    let nv_id = *session
        .live_native_views
        .iter()
        .next()
        .expect("live native view id");
    let parent_id = session.snapshot.parent(nv_id).expect("native view parent");

    // Unrelated node and authored edits outside the native-view ancestor path return false.
    let mut rev_unrelated = make_incremental_rev(&session.snapshot);
    rev_unrelated.nodes.push(Node {
        node: 9999,
        kind: Kind::Text as u32,
        ..Default::default()
    });
    rev_unrelated.roles.push(Authored {
        node: 9999,
        ..Default::default()
    });
    rev_unrelated.removals.push(Removal {
        key: 9999,
        table: Table::Text as u32,
    });
    rev_unrelated.removals.push(Removal {
        key: 9999,
        table: Table::Node as u32,
    });
    assert!(
        !rev_touches_native_view_paths(
            &session.snapshot,
            &session.live_native_views,
            &session.live_native_view_flags,
            &rev_unrelated
        ),
        "unrelated node, authored, and removal edits must skip native-view path scan"
    );

    // Props-only NativeViewData update on an already-live native view skips path scan.
    let mut rev_props_only = make_incremental_rev(&session.snapshot);
    rev_props_only.native_views.push(NativeViewData {
        node: nv_id,
        ..Default::default()
    });
    assert!(
        !rev_touches_native_view_paths(
            &session.snapshot,
            &session.live_native_views,
            &session.live_native_view_flags,
            &rev_props_only
        ),
        "props-only NativeViewData update on live native view must skip path scan"
    );

    // Ancestor removal returns true.
    let mut rev_anc_rm = make_incremental_rev(&session.snapshot);
    rev_anc_rm.removals.push(Removal {
        key: parent_id as u64,
        table: Table::Authored as u32,
    });
    assert!(
        rev_touches_native_view_paths(
            &session.snapshot,
            &session.live_native_views,
            &session.live_native_view_flags,
            &rev_anc_rm
        ),
        "ancestor authored removal must trigger native-view path scan"
    );

    // Ancestor authored edit returns true.
    let mut rev_anc_authored = make_incremental_rev(&session.snapshot);
    rev_anc_authored.roles.push(Authored {
        node: parent_id,
        ..Default::default()
    });
    assert!(
        rev_touches_native_view_paths(
            &session.snapshot,
            &session.live_native_views,
            &session.live_native_view_flags,
            &rev_anc_authored
        ),
        "ancestor authored edit must trigger native-view path scan"
    );

    // Newly appearing NativeView node returns true even if not in live_native_view_flags yet.
    let mut rev_new_nv = make_incremental_rev(&session.snapshot);
    rev_new_nv.nodes.push(Node {
        node: 8888,
        kind: Kind::NativeView as u32,
        ..Default::default()
    });
    assert!(
        rev_touches_native_view_paths(
            &session.snapshot,
            &session.live_native_views,
            &session.live_native_view_flags,
            &rev_new_nv
        ),
        "new NativeView node must trigger native-view path scan"
    );
}
