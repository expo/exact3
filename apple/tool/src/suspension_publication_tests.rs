use exact_apple_images::{
    captured::both::{exact_session_resize, Source, E},
    exact_images_acknowledge, exact_images_create, exact_images_free, exact_images_take, revision,
};
use exact_engine_api::*;
use exact_engine_images::ImageScene;

use super::suspension_reply_fixture::{links, measure, raw_links, Measure};

const DEFAULT_VIEWPORT: Viewport = Viewport {
    width: 390.,
    height: 844.,
    font: 17.,
};

#[test]
fn image_publisher_settles_the_same_committed_revision_while_suspended() {
    let source = r#"component App
  view
    column width="100%" testId="root"
      image "picture.png" width=20 height=20
"#;
    let bytes = contract::compile(source).unwrap().encode();
    let viewport = DEFAULT_VIEWPORT;
    let width = viewport.width + 31.;
    let shown_by_apple = unsafe {
        let raw = exact_images_create(
            bytes.as_ptr(),
            bytes.len(),
            7,
            viewport.width,
            viewport.height,
            viewport.font,
            Some(measure),
            raw_links::<Source>(&bytes),
        );
        assert!(!raw.is_null());
        let show = || {
            let revision = exact_images_take(raw);
            assert!(!revision.is_null());
            let h = *revision::exact_revision_header(revision);
            revision::exact_revision_release(revision);
            let ack = Acknowledgement::new(h.session, h.revision, h.generation);
            assert!(exact_images_acknowledge(raw, &ack));
            h.revision
        };
        assert_eq!(show(), 1);
        assert!(exact_session_resize(
            raw,
            width,
            viewport.height,
            viewport.font
        ));
        let next = show();
        assert!(exact_images_take(raw).is_null());
        exact_images_free(raw);
        next
    };

    let core = E::from_plan_inputs::<false>(&bytes, 7, Box::new(Measure), viewport, links(&bytes))
        .unwrap();
    let mut engine = ImageScene::new(7)
        .unwrap()
        .with_lifecycle(core, None)
        .unwrap();
    engine.open("/").unwrap();
    assert_eq!(
        engine.post_session_activity(SessionActivity::Suspended),
        Verdict::OutOfOrder
    );
    assert!(engine.session_records().is_empty());
    let initial = engine.take_publication().unwrap().unwrap().header;
    assert_eq!(
        engine.acknowledge(Acknowledgement::new(
            initial.session,
            initial.revision,
            initial.generation
        )),
        Verdict::Accepted
    );

    assert_eq!(
        engine.resize(Viewport { width, ..viewport }),
        Verdict::Accepted
    );
    assert_eq!(
        engine.post_session_activity(SessionActivity::Suspended),
        Verdict::Accepted
    );
    let before = engine.turns(0);
    let records = engine.session_records().to_vec();
    let held = engine.take_publication().unwrap().unwrap().header;
    assert_eq!(held.revision, shown_by_apple);
    assert_eq!(
        engine.acknowledge(Acknowledgement::new(
            held.session,
            held.revision,
            held.generation
        )),
        Verdict::Accepted
    );
    assert_eq!(engine.turns(0), before);
    assert_eq!(engine.session_records(), records);
    assert!(engine.take_publication().unwrap().is_none());
    assert!(engine.take_work().is_empty());
}
