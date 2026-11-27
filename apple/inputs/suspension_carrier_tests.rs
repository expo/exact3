#[path = "suspension_reply_fixture_tests.rs"]
mod fixture;

use crate::{captured, transport};
use exact_engine_api::*;
use exact_engine_interim::{Interim, Lifecycle, DEFAULT_VIEWPORT};
use fixture::{foreign_reply, held_reply, links, measure, request, Measure};
use std::ffi::c_void;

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

type Take = unsafe extern "C" fn(*mut c_void) -> *mut c_void;
type Ack = unsafe extern "C" fn(*mut c_void, *const Acknowledgement) -> bool;

#[cfg(all(not(feature = "captured-carrier"), not(exact_apple_canvas)))]
#[test]
fn requests_use_the_source_of_the_archive_allocator() {
    use std::any::TypeId;

    assert_eq!(
        TypeId::of::<crate::ArchiveRegistry>(),
        TypeId::of::<exact_apple_session::links::Registry<captured::both::Source>>(),
        "the requests writer and allocator must agree under --no-default-features"
    );
}

unsafe fn show(raw: *mut c_void, take: Take, ack: Ack) {
    let revision = take(raw);
    assert!(!revision.is_null());
    let h = *exact_apple_session::exact_revision_header(revision);
    exact_apple_session::exact_revision_release(revision);
    assert!(ack(
        raw,
        &Acknowledgement::new(h.session, h.revision, h.generation)
    ));
}

#[test]
fn captured_carrier_refuses_a_foreign_ticket_without_spending_the_owners_ticket() {
    use captured::both::*;
    let bytes = request(false);
    let make = |id, links| unsafe {
        let raw = plain(
            bytes.as_ptr(),
            bytes.len(),
            id,
            100.,
            100.,
            17.,
            Some(measure),
            links,
        );
        show(raw, exact_session_take, exact_session_acknowledge);
        raw
    };
    unsafe {
        let links = captured::exact_links_create();
        transport::requests::exact_links_requests(links);
        let owner = make(7, links);
        let other = make(8, fixture::raw_links::<Source>(&bytes));
        foreign_reply(
            owner,
            other,
            exact_clock_shown_carrier_poll,
            exact_clock_shown_carrier_deliver,
            transport::exact_carrier_response,
            transport::exact_carrier_body,
            transport::exact_carrier_release,
        );
        exact_session_free(other);
        exact_session_free(owner);
    }
}

#[cfg(not(feature = "captured-carrier"))]
#[test]
fn transport_refuses_a_foreign_ticket_without_spending_the_owners_ticket() {
    use exact_apple_session::*;
    let bytes = request(false);
    let make = |id| unsafe {
        let raw = exact_session_create(
            bytes.as_ptr(),
            bytes.len(),
            id,
            100.,
            100.,
            17.,
            Some(measure),
            fixture::raw_links::<exact_engine_interim::Declared>(&bytes),
        );
        show(raw, exact_session_take, exact_session_acknowledge);
        raw
    };
    unsafe {
        let owner = make(7);
        let other = make(8);
        foreign_reply(
            owner,
            other,
            transport::exact_carrier_poll,
            transport::exact_carrier_deliver,
            transport::exact_carrier_response,
            transport::exact_carrier_body,
            transport::exact_carrier_release,
        );
        exact_session_free(other);
        exact_session_free(owner);
    }
}

fn present(engine: &mut impl Engine) {
    let h = engine.take_revision().unwrap().unwrap().header;
    let ack = Acknowledgement::new(h.session, h.revision, h.generation);
    assert_eq!(engine.acknowledge(ack), Verdict::Accepted);
}

#[test]
fn transport_keeps_a_suspended_reply_until_resume() {
    let bytes = request(false);
    let engine = Interim::from_plan_inputs::<false>(
        &bytes,
        7,
        Box::new(Measure),
        DEFAULT_VIEWPORT,
        links(&bytes),
    )
    .unwrap();
    held_reply(Lifecycle::select(engine), present);
}

#[test]
fn captured_carrier_keeps_a_suspended_reply_until_resume() {
    let bytes = request(false);
    let engine = captured::both::E::from_plan_inputs::<false>(
        &bytes,
        7,
        Box::new(Measure),
        DEFAULT_VIEWPORT,
        links(&bytes),
    )
    .unwrap();
    held_reply(Lifecycle::select(engine), present);
}
