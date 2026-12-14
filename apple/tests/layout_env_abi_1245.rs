//! Headless C-ABI verification for `exact_session_resize_with_sample` and
//! `exact_session_column_rects` (`LLP 1245.000` S1, W1).

use core::ffi::c_void;
use core::mem::{align_of, offset_of, size_of};
use core::ptr;
use exact_apple_session::{
    exact_revision_release, exact_session_acknowledge, exact_session_column_rects,
    exact_session_create, exact_session_error, exact_session_free,
    exact_session_resize_with_sample, exact_session_take, exact_snapshot_apply,
    exact_snapshot_create, exact_snapshot_free, exact_snapshot_node, exact_snapshot_text,
    ColumnRectC, Session,
};
use exact_engine_api::{
    Answered, Engine, LayoutRegions, Question, SafeAreaInsets, SegmentRect, ViewportFold,
    ViewportSample,
};
use exact_scene::{Acknowledgement, Metrics};

unsafe extern "C" fn fixed_measure(
    _bytes: *const u8,
    len: usize,
    size: f32,
    width: f32,
    out: *mut Metrics,
) {
    let w = (len as f32 * size * 0.5).min(width);
    *out = Metrics::new(w, size * 1.2, size * 0.8);
}

#[test]
fn c_abi_struct_layouts_match_session_h_1245() {
    assert_eq!(
        (size_of::<SafeAreaInsets>(), align_of::<SafeAreaInsets>()),
        (16, 4)
    );
    assert_eq!(
        (size_of::<SegmentRect>(), align_of::<SegmentRect>()),
        (16, 4)
    );

    assert_eq!(
        (size_of::<ViewportFold>(), align_of::<ViewportFold>()),
        (88, 4)
    );
    assert_eq!(offset_of!(ViewportFold, posture), 0);
    assert_eq!(offset_of!(ViewportFold, cols), 1);
    assert_eq!(offset_of!(ViewportFold, rows), 2);
    assert_eq!(offset_of!(ViewportFold, separating), 3);
    assert_eq!(offset_of!(ViewportFold, hinge_x), 4);
    assert_eq!(offset_of!(ViewportFold, hinge_w), 8);
    assert_eq!(offset_of!(ViewportFold, hinge_y), 12);
    assert_eq!(offset_of!(ViewportFold, hinge_h), 16);
    assert_eq!(offset_of!(ViewportFold, segment_count), 20);
    assert_eq!(offset_of!(ViewportFold, segments), 24);

    assert_eq!(
        (size_of::<LayoutRegions>(), align_of::<LayoutRegions>()),
        (84, 4)
    );
    assert_eq!(offset_of!(LayoutRegions, present), 0);
    assert_eq!(offset_of!(LayoutRegions, edges), 4);

    assert_eq!(
        (size_of::<ViewportSample>(), align_of::<ViewportSample>()),
        (208, 4)
    );
    assert_eq!(offset_of!(ViewportSample, width), 0);
    assert_eq!(offset_of!(ViewportSample, height), 4);
    assert_eq!(offset_of!(ViewportSample, font), 8);
    assert_eq!(offset_of!(ViewportSample, safe_area), 12);
    assert_eq!(offset_of!(ViewportSample, regions), 28);
    assert_eq!(offset_of!(ViewportSample, display_scale), 112);
    assert_eq!(offset_of!(ViewportSample, keyboard_height), 116);
    assert_eq!(offset_of!(ViewportSample, fold), 120);

    assert_eq!(
        (size_of::<ColumnRectC>(), align_of::<ColumnRectC>()),
        (16, 4)
    );
    assert_eq!(offset_of!(ColumnRectC, column), 0);
    assert_eq!(offset_of!(ColumnRectC, x_px), 4);
    assert_eq!(offset_of!(ColumnRectC, width_px), 8);
    assert_eq!(offset_of!(ColumnRectC, visible), 12);
}

unsafe fn sync_take(session: *mut c_void, snap: *mut c_void) -> bool {
    let rev = exact_session_take(session);
    if rev.is_null() {
        return false;
    }
    let header = *exact_apple_session::exact_revision_header(rev);
    assert!(exact_snapshot_apply(snap, rev));
    let ack = Acknowledgement::new(header.session, header.revision, header.generation);
    assert!(exact_session_acknowledge(session, &ack));
    exact_revision_release(rev);
    true
}

unsafe fn find_node(session: *mut c_void, test_id: &str) -> u32 {
    let s = &mut *session.cast::<Session>();
    let Answered::Node(Some(id)) = s
        .engine()
        .unwrap()
        .sync(Question::Find {
            test_id: test_id.into(),
        })
        .unwrap()
    else {
        panic!("missing node `{test_id}`");
    };
    id
}

unsafe fn read_text(snap: *mut c_void, node: u32) -> String {
    let mut len = 0usize;
    let ptr = exact_snapshot_text(snap, node, &mut len);
    assert!(!ptr.is_null());
    String::from_utf8_lossy(core::slice::from_raw_parts(ptr, len)).into_owned()
}

fn duo_fold() -> ViewportFold {
    ViewportFold {
        posture: 1,
        cols: 2,
        rows: 1,
        separating: true,
        hinge_x: 455.5,
        hinge_w: 40.0,
        hinge_y: 0.0,
        hinge_h: 0.0,
        segment_count: 2,
        segments: [
            SegmentRect::new(0.0, 0.0, 455.5, 669.0),
            SegmentRect::new(495.5, 0.0, 455.5, 669.0),
            SegmentRect::default(),
            SegmentRect::default(),
        ],
    }
}

#[test]
fn resize_with_sample_c_abi_applies_fractional_segments_regions_and_rolls_back_on_refusal_1245() {
    let src = r##"
routes nav:
  inbox "/" split Inbox width=240 minWidth=600 empty=Empty:
    item "/item/:id: uint" Item
  notfound NotFound

type Segment = {
  x: number,
  y: number,
  width: number,
  height: number,
}

type Viewport = {
  width: number,
  height: number,
  devicePosture: string,
  horizontalViewportSegments: number,
  verticalViewportSegments: number,
  safeAreaTop: number,
  keyboardHeight: number,
  segments: Segment[],
}

component App:
  resource vp = exactViewport() as shape Viewport
  view:
    main width="100%" height="100%" position="relative":
      view testId="list" width="env(viewport-segment-width 0 0)" padding-top="env(-exact-layout-margins-inset-top)" height=60 box-sizing="border-box":
        view testId="inner" height="-exact-hairline"
      view testId="detail"
        position="absolute"
        left="env(viewport-segment-left 1 0)"
        top=0
        width="env(viewport-segment-width 1 0)"
        height=40
      text `${vp.devicePosture}:${vp.horizontalViewportSegments}x${vp.verticalViewportSegments}:${vp.segments.length}:${vp.safeAreaTop}:${vp.keyboardHeight}` testId="facts"
      outlet

component Inbox:
  view:
    column position="absolute" inset=0:
      text "Inbox"

component Empty:
  view:
    column position="absolute" inset=0:
      text "Empty"

component Item:
  props:
    id: number
  view:
    column position="absolute" inset=0:
      text `${id}`

component NotFound:
  props:
    url: string
  view:
    text url
"##;
    let plan = contract::compile(src).unwrap().encode();
    unsafe {
        let mut session = Session::boot_core(
            &plan,
            42,
            exact_engine_api::Viewport {
                width: 951.0,
                height: 669.0,
                font: 16.0,
            },
            Box::new(exact_apple_session::PlatformMeasure(fixed_measure)),
            true,
        )
        .expect("core session boots");
        let session = (&mut session as *mut Session).cast::<c_void>();
        let snap = exact_snapshot_create();
        assert!(sync_take(session, snap));

        // 1. Null sample pointer is refused fail-closed (-1).
        assert_eq!(exact_session_resize_with_sample(session, ptr::null()), -1);
        let mut err_len = 0usize;
        let err_ptr = exact_session_error(session, &mut err_len);
        assert!(!err_ptr.is_null() && err_len > 0);

        // 2. Regions fallback: present == false uses safe_area.top = 18.
        let mut s = ViewportSample::from_viewport(exact_engine_api::Viewport {
            width: 951.0,
            height: 669.0,
            font: 16.0,
        });
        s.display_scale = 2.0;
        s.safe_area.top = 18.0;
        s.regions = LayoutRegions::none();
        assert_eq!(exact_session_resize_with_sample(session, &s), 1);
        assert!(sync_take(session, snap));
        let inner = find_node(session, "inner");
        assert_eq!((*exact_snapshot_node(snap, inner)).y, 18.0);
        assert_eq!((*exact_snapshot_node(snap, inner)).height, 0.5);

        // 3. Atomic Duo fold + explicit regions + keyboard height at identical 951x669 size.
        let mut duo = s;
        duo.keyboard_height = 291.0;
        duo.regions = LayoutRegions::some([
            [10.0, 0.0, 0.0, 0.0],
            [27.0, 0.0, 0.0, 0.0], // LayoutMargins top = 27
            [28.0, 0.0, 0.0, 0.0],
            [30.0, 0.0, 0.0, 0.0],
            [31.0, 0.0, 0.0, 0.0],
        ]);
        duo.fold = duo_fold();
        assert_eq!(exact_session_resize_with_sample(session, &duo), 1);
        assert!(sync_take(session, snap));

        let list = find_node(session, "list");
        let detail = find_node(session, "detail");
        let facts = find_node(session, "facts");
        assert_eq!((*exact_snapshot_node(snap, list)).width, 455.5);
        assert_eq!((*exact_snapshot_node(snap, inner)).y, 27.0);
        assert_eq!((*exact_snapshot_node(snap, detail)).x, 495.5);
        assert_eq!((*exact_snapshot_node(snap, detail)).width, 455.5);
        assert_eq!(read_text(snap, facts), "folded:2x1:2:18:291");

        // Column rects reflect canonical Duo hinge split.
        let mut cols = [ColumnRectC::default(); 4];
        let count = exact_session_column_rects(session, cols.as_mut_ptr(), cols.len());
        assert_eq!(count, 2);
        assert_eq!(cols[0].x_px, 0);
        assert_eq!(cols[0].width_px, 456);
        assert!(cols[0].visible);
        assert_eq!(cols[1].x_px, 496);
        assert_eq!(cols[1].width_px, 455);
        assert!(cols[1].visible);

        // 4. Repeat identical sample -> Idle (0) with no revision.
        assert_eq!(exact_session_resize_with_sample(session, &duo), 0);
        assert!(!sync_take(session, snap));

        // 5. Invalid fold (1x1 with non-zero segment_count) is refused (-1) and leaves Duo state intact.
        let mut bad = duo;
        bad.fold = ViewportFold {
            cols: 1,
            rows: 1,
            segment_count: 1,
            ..ViewportFold::continuous()
        };
        assert_eq!(exact_session_resize_with_sample(session, &bad), -1);
        assert!(!sync_take(session, snap));
        // Re-sending `duo` is still Idle (proof the invalid fold did not mutate state).
        assert_eq!(exact_session_resize_with_sample(session, &duo), 0);

        // 6. Fold-only refresh back to flat continuous restores continuous posture and 951pt width.
        let mut flat = duo;
        flat.fold = ViewportFold::continuous();
        flat.regions = LayoutRegions::none();
        assert_eq!(exact_session_resize_with_sample(session, &flat), 1);
        assert!(sync_take(session, snap));
        assert_eq!((*exact_snapshot_node(snap, list)).width, 951.0);
        assert_eq!((*exact_snapshot_node(snap, inner)).y, 18.0);
        assert_eq!((*exact_snapshot_node(snap, inner)).height, 0.5);
        assert_eq!(read_text(snap, facts), "continuous:1x1:0:18:291");

        exact_snapshot_free(snap);
    }
}

#[test]
fn resize_with_sample_c_abi_works_via_exact_session_create_for_non_split_env_app_1245() {
    let src = r#"
type Viewport = {
  devicePosture: string,
  horizontalViewportSegments: number,
}

component App:
  resource vp = exactViewport() as shape Viewport
  view:
    view testId="box" width="env(viewport-segment-width 0 0)" height=40:
      text `${vp.devicePosture}:${vp.horizontalViewportSegments}` testId="label"
"#;
    let plan = contract::compile(src).unwrap().encode();
    unsafe {
        let session = exact_session_create(
            plan.as_ptr(),
            plan.len(),
            99,
            951.0,
            669.0,
            16.0,
            Some(fixed_measure),
            ptr::null_mut(),
        );
        assert!(!session.is_null());
        let snap = exact_snapshot_create();
        assert!(sync_take(session, snap));

        let mut duo = ViewportSample::from_viewport(exact_engine_api::Viewport {
            width: 951.0,
            height: 669.0,
            font: 16.0,
        });
        duo.fold = duo_fold();
        assert_eq!(exact_session_resize_with_sample(session, &duo), 1);
        assert!(sync_take(session, snap));
        let box_id = find_node(session, "box");
        let label_id = find_node(session, "label");
        assert_eq!((*exact_snapshot_node(snap, box_id)).width, 455.5);
        assert_eq!(read_text(snap, label_id), "folded:2");

        exact_snapshot_free(snap);
        exact_session_free(session);
    }
}
