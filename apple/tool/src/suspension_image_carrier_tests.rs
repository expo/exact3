use super::suspension_reply_fixture as fixture;
use exact_apple_images::captured::both::Source;
use exact_apple_images::captured::both::E;
use exact_engine_api::*;
use exact_engine_images::ImageScene;
use fixture::{foreign_reply, held_reply, links, measure, raw_links, request, Measure};
use std::ffi::c_void;

const DEFAULT_VIEWPORT: Viewport = Viewport {
    width: 390.,
    height: 844.,
    font: 17.,
};

extern "C" {
    fn exact_clock_shown_carrier_poll(
        raw: *mut c_void,
        context: *mut c_void,
        start: extern "C" fn(*mut c_void, *mut c_void),
        abort: extern "C" fn(*mut c_void, u64),
    );
    fn exact_clock_shown_carrier_deliver(
        raw: *mut c_void,
        request: *const c_void,
        reply: *mut c_void,
        len: *mut usize,
    ) -> *const u8;
}

#[test]
fn image_companion_refuses_a_foreign_ticket_without_spending_the_owners_ticket() {
    use exact_apple_images::*;
    let bytes = request(true);
    let make = |id| unsafe {
        let raw = exact_images_create(
            bytes.as_ptr(),
            bytes.len(),
            id,
            100.,
            100.,
            17.,
            Some(measure),
            raw_links::<Source>(&bytes),
        );
        assert!(!raw.is_null());
        let revision = exact_images_take(raw);
        assert!(!revision.is_null());
        let h = *revision::exact_revision_header(revision);
        revision::exact_revision_release(revision);
        assert!(exact_images_acknowledge(
            raw,
            &Acknowledgement::new(h.session, h.revision, h.generation)
        ));
        raw
    };
    unsafe {
        let owner = make(7);
        let other = make(8);
        // The image exports compose with the captured carrier by lending its
        // Session<Calling<_>> prefix, as the generated Swift aliases do.
        foreign_reply(
            owner,
            other,
            exact_clock_shown_carrier_poll,
            exact_clock_shown_carrier_deliver,
            transport::exact_carrier_response,
            transport::exact_carrier_body,
            transport::exact_carrier_release,
        );
        exact_images_free(other);
        exact_images_free(owner);
    }
}

#[test]
fn image_companion_keeps_a_suspended_reply_until_resume() {
    let bytes = request(true);
    let core = E::from_plan_inputs::<false>(
        &bytes,
        7,
        Box::new(Measure),
        DEFAULT_VIEWPORT,
        links(&bytes),
    )
    .unwrap();
    let engine = ImageScene::new(7)
        .unwrap()
        .with_lifecycle(core, None)
        .unwrap();
    held_reply(engine, |engine| {
        let h = engine.take_publication().unwrap().unwrap().header;
        let ack = Acknowledgement::new(h.session, h.revision, h.generation);
        assert_eq!(engine.acknowledge(ack), Verdict::Accepted);
    });
}
